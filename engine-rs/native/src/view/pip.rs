//! A music video popped out of the window (picture in picture): a small window that stays above the others and shows the
//! video at its own shape, so it can be watched beside other work. The main window is black meanwhile. Its controls appear under the pointer and while the
//! video is paused, as in the system's players: close, back to the app, skip 10 s, play or pause, and the time.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    Bounds, Context, FocusHandle, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, ObjectFit, Render, RenderImage,
    ResizeEdge, Rgba, WeakEntity, Window, WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions, div,
    img, linear_color_stop, linear_gradient, point, px, rgb, rgba, size, svg,
};

use super::App;
use super::mini::clock;

/// The window's usual width; its height follows the video's shape.
const WIDTH: f32 = 480.;
const MIN: (f32, f32) = (320., 180.);
/// The scrubber's inset from the window's sides.
const BAR_INSET: f32 = 12.;

/// What the little window shows besides the picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PipState {
    pub playing: bool,
    /// The video is opening or catching up.
    pub loading: bool,
    pub pos_ms: i64,
    pub len_ms: i64,
    /// The subtitle line due (drawn here; subtitles that are pictures are part of the video).
    pub subtitle: Option<super::mv_local::Shown>,
}

pub(super) struct PipPlayer {
    app: WeakEntity<App>,
    pub frame: Option<Arc<RenderImage>>,
    /// The picture last painted, so its texture is freed once another takes its place.
    painted: Option<Arc<RenderImage>>,
    pub s: PipState,
    focus: FocusHandle,
}

/// The window's size for a video of `frame` pixels (16:9 until there is one).
pub(super) fn window_size(frame: Option<(f32, f32)>) -> (f32, f32) {
    let (w, h) = frame.filter(|f| f.0 > 0. && f.1 > 0.).unwrap_or((16., 9.));
    (WIDTH, (WIDTH * h / w).round().clamp(MIN.1, WIDTH))
}

/// The position for a press at window x `x` along the scrubber of a window `width` wide.
pub(super) fn seek_at(x: f32, width: f32, len_ms: i64) -> i64 {
    let f = ((x - BAR_INSET) / (width - 2. * BAR_INSET).max(1.)).clamp(0., 1.);
    (f * len_ms as f32) as i64
}

fn white(a: f32) -> Rgba {
    Rgba { r: 1., g: 1., b: 1., a }
}

/// Floats the window in Hyprland's lower right corner, above the others (see `float_mini_on_hyprland`).
pub(super) fn float_on_hyprland(w: f32, h: f32) {
    if cfg!(test) || std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return;
    }
    let rule = format!(
        "hl.window_rule({{ name = 'adam-pip', match = {{ class = '^(adam-native-pip)$' }}, float = true, pin = true, \
         size = {{ {w}, {h} }}, move = {{ 'monitor_w-window_w-24', 'monitor_h-window_h-24' }} }})"
    );
    let ruled = std::process::Command::new("hyprctl").args(["eval", &rule]).output();
    if ruled.is_ok_and(|o| o.stdout.starts_with(b"ok")) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        const WINDOW: &str = "class:^(adam-native-pip)$";
        let batch = format!(
            "dispatch setfloating {WINDOW}; dispatch resizewindowpixel exact {w} {h},{WINDOW}; dispatch pin {WINDOW}"
        );
        let _ = std::process::Command::new("hyprctl").args(["--batch", &batch]).output();
    });
}

impl App {
    /// Moves the video that fills the window into its own small window.
    pub(super) fn pop_out_mv(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_mut().filter(|m| !m.popped) else { return };
        // The main window stops drawing the picture: its textures go now.
        for old in std::mem::take(&mut mv.full_retired).into_iter().chain(mv.full_img.clone()) {
            let _ = window.drop_image(old);
        }
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.detach_video(cx);
    }

    /// Closes the main window once the little one is up.
    pub(super) fn pip_replaces_main(&mut self) {
        if let Some(mv) = self.mv.as_mut() {
            mv.hide_main = true;
        }
    }

    /// Gives the video its own window.
    pub(super) fn detach_video(&mut self, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_mut().filter(|m| !m.popped) else { return };
        mv.popped = true;
        mv.hide_main = false;
        mv.menu = false;
        mv.drag = None;
        let frame = mv.full_img.clone();
        let (info, len_ms) = (mv.info.clone(), mv.duration);
        let state = mv.pip_state();
        // The player bar and tray show the video; the song's own polling ends.
        self.play_gen += 1;
        if let Some(m) = self.mv.as_mut() {
            m.gen0 = self.play_gen;
        }
        self.now = Some(super::Now {
            id: info.id,
            name: info.name,
            subtitle: info.artist,
            art: None,
            playing: state.playing,
            pos_ms: state.pos_ms,
            seeking: None,
            pos_at: std::time::Instant::now(),
            len_ms,
            loading: false,
            error: None,
        });
        self.open_pip(frame, state, cx);
        cx.notify();
    }

    fn open_pip(&mut self, frame: Option<Arc<RenderImage>>, state: PipState, cx: &mut Context<Self>) {
        let (w, h) = window_size(frame.as_ref().map(|f| {
            let s = f.size(0);
            (i32::from(s.width) as f32, i32::from(s.height) as f32)
        }));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(80.), px(80.)), size: size(px(w), px(h)) })),
            window_min_size: Some(size(px(MIN.0), px(MIN.1))),
            titlebar: None,
            kind: WindowKind::PopUp,
            is_minimizable: false,
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("adam-native-pip".into()),
            ..Default::default()
        };
        float_on_hyprland(w, h);
        let weak = cx.weak_entity();
        let opened = cx.open_window(options, move |window, cx| {
            #[cfg(windows)]
            crate::win_blur::round(window);
            let handle = window.window_handle().downcast::<PipPlayer>();
            let app = weak.clone();
            window.on_window_should_close(cx, {
                let app = weak.clone();
                move |_, cx| {
                    let _ = app.update(cx, |a, cx| a.close_mv(cx));
                    true
                }
            });
            let view = cx.new(|cx| PipPlayer::new(weak, frame, state, cx));
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
            // Told once this is over: the app may be in the middle of opening us.
            cx.defer(move |cx| {
                let _ = app.update(cx, |a, cx| a.pip_opened(handle, cx));
            });
            view
        });
        opened.detach_and_log_err(cx);
    }

    fn pip_opened(&mut self, handle: Option<WindowHandle<PipPlayer>>, cx: &mut Context<Self>) {
        match (self.mv.as_mut().filter(|m| m.popped), handle) {
            (Some(mv), handle) => {
                mv.pip = handle;
                if handle.is_some() && mv.hide_main {
                    self.hide_main(cx);
                }
            }
            // Closed or brought back before the window was up.
            (None, Some(h)) => close_window(h, cx),
            (None, None) => {}
        }
    }

    /// Back into the app: the video fills the window again.
    pub(super) fn pop_in_mv(&mut self, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_mut().filter(|m| m.popped) else { return };
        mv.popped = false;
        mv.moved_at = std::time::Instant::now();
        if let Some(h) = mv.pip.take() {
            close_window(h, cx);
        }
        if self.desk_window_hidden() {
            self.show_main(cx);
        }
        cx.notify();
    }

    /// Hands the little window its picture and state. It alone is redrawn: the app is not, or the page under it would be
    /// built again for every picture.
    pub(super) fn pip_push(&mut self, frame: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_mut().filter(|m| m.popped) else { return };
        let Some(h) = mv.pip else { return };
        let state = mv.pip_state();
        if frame.is_none() && mv.pip_sent.as_ref() == Some(&state) {
            return;
        }
        mv.pip_sent = Some(state.clone());
        let _ = h.update(cx, |v, _, cx| {
            v.s = state;
            if frame.is_some() {
                v.frame = frame;
            }
            cx.notify();
        });
    }
}

/// Closes the window once the current work is over (it may be the one asking).
pub(super) fn close_window(h: WindowHandle<PipPlayer>, cx: &mut Context<App>) {
    cx.defer(move |cx| {
        let _ = h.update(cx, |_, window, _| window.remove_window());
    });
}

impl PipPlayer {
    pub(super) fn new(app: WeakEntity<App>, frame: Option<Arc<RenderImage>>, s: PipState, cx: &mut Context<Self>) -> Self {
        PipPlayer { app, frame, painted: None, s, focus: cx.focus_handle() }
    }

    fn on_app(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut App, &mut Context<App>)) {
        let _ = self.app.update(cx, f);
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.on_app(cx, |a, cx| a.mv_toggle(cx));
    }

    fn skip(&mut self, by: i64, cx: &mut Context<Self>) {
        let to = self.s.pos_ms + by;
        self.on_app(cx, move |a, cx| a.mv_seek(to, cx));
    }

    fn back_to_app(&mut self, cx: &mut Context<Self>) {
        self.on_app(cx, |a, cx| a.pop_in_mv(cx));
    }

    fn key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            "space" => self.toggle(cx),
            "left" => self.skip(-10_000, cx),
            "right" => self.skip(10_000, cx),
            "escape" | "p" => self.back_to_app(cx),
            _ => {}
        }
    }
}

/// A round control on dark glass.
fn disc(id: &'static str, icon: &'static str, side: f32, glyph: f32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .items_center()
        .justify_center()
        .size(px(side))
        .rounded_full()
        .bg(rgba(0x1c1c1ea6))
        .backdrop_blur(px(20.))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0x3a3a3cd9)))
        .child(svg().path(format!("icons/{icon}.svg")).size(px(glyph)).text_color(white(0.95)))
        // Not the start of a window drag.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

impl Render for PipPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(old) = self.painted.take()
            && self.frame.as_ref().is_none_or(|f| !Arc::ptr_eq(f, &old))
        {
            let _ = window.drop_image(old);
        }
        self.painted = self.frame.clone();
        let s = self.s.clone();
        let width = f32::from(window.viewport_size().width);
        let frac = if s.len_ms > 0 { (s.pos_ms as f32 / s.len_ms as f32).clamp(0., 1.) } else { 0. };
        // Paused, the controls stay; playing, they show under the pointer only.
        let resting = !s.playing && !s.loading;

        let time = |t: String| div().text_size(px(10.)).font_weight(FontWeight::MEDIUM).text_color(white(0.85)).child(t);
        let bar = div()
            .absolute()
            .left(px(BAR_INSET))
            .right(px(BAR_INSET))
            .bottom(px(6.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(time(clock(s.pos_ms)))
                    .child(time(format!("-{}", clock((s.len_ms - s.pos_ms).max(0))))),
            )
            .child(
                div()
                    .id("pip-scrub")
                    .debug_selector(|| "pip-scrub".into())
                    .h(px(14.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div().w_full().h(px(4.)).rounded_full().bg(white(0.3)).child(
                            div().h_full().w(px(((width - 2. * BAR_INSET) * frac).max(0.))).rounded_full().bg(white(0.92)),
                        ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let width = f32::from(window.viewport_size().width);
                            let to = seek_at(f32::from(e.position.x), width, this.s.len_ms);
                            this.on_app(cx, move |a, cx| a.mv_seek(to, cx));
                        }),
                    ),
            );
        let controls = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .when(!resting, |d| d.opacity(0.).group_hover("pip", |s| s.opacity(1.)))
            // A light veil, so white controls read over a bright picture.
            .bg(linear_gradient(180., linear_color_stop(rgba(0x00000033), 0.4), linear_color_stop(rgba(0x000000a6), 1.)))
            .child(disc("pip-close", "xmark", 28., 12.).absolute().top(px(10.)).left(px(10.)).on_click(cx.listener(
                |this, _, _, cx| this.on_app(cx, |a, cx| a.close_mv(cx)),
            )))
            .child(
                disc("pip-return", "pip-return", 28., 16.)
                    .absolute()
                    .top(px(10.))
                    .right(px(10.))
                    .on_click(cx.listener(|this, _, _, cx| this.back_to_app(cx))),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(18.))
                    .child(
                        disc("pip-back", "back10", 36., 22.)
                            .on_click(cx.listener(|this, _, _, cx| this.skip(-10_000, cx))),
                    )
                    .child(
                        disc("pip-play", if s.playing { "pause" } else { "play" }, 48., 22.)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
                    )
                    .child(
                        disc("pip-fwd", "fwd10", 36., 22.).on_click(cx.listener(|this, _, _, cx| this.skip(10_000, cx))),
                    ),
            )
            .child(bar);

        div()
            .id("pip")
            .group("pip")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .relative()
            .size_full()
            .overflow_hidden()
            .rounded(px(12.))
            .bg(rgb(0x000000))
            .font_family(super::font())
            // The picture is the handle: dragging anywhere that is not a control moves the window.
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                // The test platform has no window to move.
                if !cfg!(test) {
                    window.start_window_move();
                }
            })
            .children(
                self.frame
                    .clone()
                    .map(|f| img(f).size_full().rounded(px(12.)).object_fit(ObjectFit::Contain)),
            )
            // Above the scrubber.
            .children(
                s.subtitle.clone().map(|t| {
                    super::mv_local::subtitle_box(t, 0., 0., 4., width, f32::from(window.viewport_size().height))
                }),
            )
            .children((s.loading || self.frame.is_none()).then(|| {
                let v = window.viewport_size();
                super::mv::spinner((f32::from(v.width) - 44.) / 2., (f32::from(v.height) - 44.) / 2.)
            }))
            .child(controls)
            .child(
                div()
                    .id("pip-grip")
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .size(px(10.))
                    .cursor_nwse_resize()
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        cx.stop_propagation();
                        if !cfg!(test) {
                            window.start_window_resize(ResizeEdge::BottomRight);
                        }
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn the_window_keeps_the_videos_shape() {
        assert_eq!(window_size(None), (480., 270.));
        assert_eq!(window_size(Some((1920., 816.))), (480., 204.));
        assert_eq!(window_size(Some((640., 480.))), (480., 360.));
        assert_eq!(window_size(Some((100., 2000.))), (480., 480.));
    }

    #[test]
    fn a_press_on_the_scrubber_maps_to_a_position() {
        assert_eq!(seek_at(BAR_INSET, 480., 100_000), 0);
        assert_eq!(seek_at(240., 480., 100_000), 50_000);
        assert_eq!(seek_at(480., 480., 100_000), 100_000);
    }

    #[gpui::test]
    fn a_video_pops_out_and_comes_back_and_closes(cx: &mut TestAppContext) {
        let (app, cx) = super::super::render_tests::open(cx);
        let up = |a: &mut App| {
            let info = crate::mv::MvInfo { id: "v".into(), name: "Video".into(), ..Default::default() };
            a.mv = Some(super::super::mv::tests::waiting(info, 60_000, true));
        };
        app.update_in(cx, |a, window, cx| {
            up(a);
            assert!(a.video_covers());
            a.pop_out_mv(window, cx);
            assert!(!a.video_in_window(), "the main window is black");
            assert_eq!(a.now.as_ref().map(|n| n.name.as_str()), Some("Video"), "and its bar shows the video");
        });
        cx.run_until_parked();
        let pip = app.read_with(cx, |a, _| a.mv.as_ref().and_then(|m| m.pip)).expect("the window");
        let black = cx.debug_bounds("mv-away").expect("black screen");
        cx.simulate_click(black.center(), Default::default());
        cx.run_until_parked();
        assert!(app.read_with(cx, |a, _| a.video_in_window()));
        assert!(pip.update(cx, |_, _, _| ()).is_err(), "the little window is gone");
        app.update_in(cx, |a, window, cx| a.pop_out_mv(window, cx));
        cx.run_until_parked();
        let pip = app.read_with(cx, |a, _| a.mv.as_ref().and_then(|m| m.pip)).expect("the window");
        app.update_in(cx, |a, _, cx| a.close_mv(cx));
        cx.run_until_parked();
        assert!(pip.update(cx, |_, _, _| ()).is_err(), "closing the video closes its window");
    }

    #[gpui::test]
    fn the_mini_player_of_a_video_is_its_picture(cx: &mut TestAppContext) {
        let (app, cx) = super::super::render_tests::open(cx);
        app.update_in(cx, |a, window, cx| {
            let info = crate::mv::MvInfo { id: "v".into(), name: "Video".into(), ..Default::default() };
            a.mv = Some(super::super::mv::tests::waiting(info, 60_000, true));
            a.toggle_mini(window, cx);
            let mv = a.mv.as_ref().expect("still playing");
            assert!(mv.popped && mv.hide_main, "popped out, and the main window is to close");
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| cx.windows().len()), 2, "one little window, no song mini player");
    }
}
