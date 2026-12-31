//! The full-window Now Playing view, as on the web: the cover's colours drifting behind a large cover with the
//! controls, and the lyrics beside it. Opened from the cover in the player bar; closed by the cross or Esc.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, Bounds, Context, Div, ImageSource, MouseButton, ObjectFit, Pixels, Point, Rgba,
    RenderImage, SharedString, Window, canvas, div, img, prelude::*, px, relative, rgb, rgba, svg,
};
use gpui::{FontWeight, Stateful};

use super::figma::{self, LyricLook, badge_of, clock_text, icon};
use super::np_background::Art;
use super::{App, Item, scale};
use crate::load;

#[derive(Default)]
pub(super) struct NowPlaying {
    pub open: bool,
    /// The song whose pictures are loaded (or loading).
    pub(super) of: String,
    cover: Option<PathBuf>,
    /// The album's moving cover, played over the still one.
    motion: Option<String>,
    /// The average colour of the cover, darkened; the cover as the background draws it, and the picture it last drew.
    base: Option<Rgba>,
    art: Option<Arc<Art>>,
    frame: Option<Arc<RenderImage>>,
    /// The picture before `frame`, which `frame` fades in over: the background is computed thirty times a second,
    /// and the graphics processor blends the steps at whatever rate the display runs.
    prev: Option<Arc<RenderImage>>,
    /// When `frame` arrived, and how long after the one before.
    turned: Option<(Instant, f32)>,
    /// Pictures replaced, still to be dropped from the window.
    retired: Vec<Arc<RenderImage>>,
    /// The last song's colours, dissolving into this one's, and since when.
    was: Option<(Arc<Art>, Instant)>,
    /// A picture is being drawn; what the last one was drawn for, and when.
    drawing: bool,
    drawn: Option<(Instant, u32, u32)>,
    since: Option<Instant>,
    /// The translate and pronounce menu is open.
    menu: bool,
    seek: Bounds<Pixels>,
    volume: Bounds<Pixels>,
}

/// Always white: the view is dark whatever the look of the app.
fn lit(a: f32) -> Rgba {
    Rgba { r: 1., g: 1., b: 1., a }
}

/// The cover ready for the moving background, and the plain colour shown until its first picture is drawn.
fn backdrop(cover: &[u8]) -> Option<(Rgba, Arc<Art>)> {
    let art = Art::new(cover)?;
    let sum = image::load_from_memory(cover).ok()?.resize_exact(1, 1, image::imageops::FilterType::Triangle).to_rgb8();
    let [r, g, b] = sum.get_pixel(0, 0).0.map(|c| f32::from(c) / 255. * 0.24);
    Some((Rgba { r, g, b, a: 1. }, Arc::new(art)))
}

impl App {
    pub(super) fn open_now_playing(&mut self, cx: &mut Context<Self>) {
        // The moving cover needs it even where no page has loaded yet.
        self.start_motion_ticker(cx);
        if self.now.is_none() {
            return;
        }
        self.np.open = true;
        self.np.menu = false;
        self.np.since.get_or_insert_with(Instant::now);
        cx.notify();
    }

    /// The "..." menu of the song playing.
    pub(super) fn open_playing_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(n) = self.now.clone() else { return };
        if crate::local::path_of(&n.id).is_some() {
            return;
        }
        let item = match self.queue.get(self.queue_pos) {
            Some(q) if q.id == n.id => q.clone(),
            _ => Item {
                id: n.id.clone(),
                kind: "songs".into(),
                name: n.name.clone(),
                subtitle: Some(n.subtitle.clone()),
                ..Item::default()
            },
        };
        self.menu = Some((at, item));
        self.menu_bar = true;
        self.menu_sub = false;
        cx.notify();
    }

    /// Fetches the large cover and its colours for the song playing, once.
    fn load_now_playing_art(&mut self, cx: &mut Context<Self>) {
        let Some(n) = self.now.as_ref() else { return };
        if self.np.of == n.id {
            return;
        }
        let (id, thumb) = (n.id.clone(), n.art.clone());
        let template = self
            .queue
            .iter()
            .find(|i| i.id == id)
            .and_then(|i| i.artwork.as_ref())
            .map(|a| a.url.clone());
        self.np.of = id.clone();
        self.np.cover = thumb.clone();
        self.np.motion = None;
        let song = self.queue.iter().find(|i| i.id == id).and_then(super::song_id).unwrap_or_else(|| id.clone());
        let wanted = id.clone();
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { load::cover_loop(&song) }).await;
            let _ = this.update(cx, |app, cx| {
                if app.np.of == wanted {
                    app.np.motion = found;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let (cover, back) = cx
                .background_executor()
                .spawn(async move {
                    let cover = template.and_then(|t| load::big_art(&t)).or(thumb);
                    let back = cover
                        .as_ref()
                        .and_then(|p| std::fs::read(p).ok())
                        .and_then(|b| backdrop(&b));
                    (cover, back)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.np.of != id {
                    return;
                }
                app.np.cover = cover;
                if let Some((base, art)) = back {
                    app.np.base = Some(base);
                    let still = crate::prefs::get_bool("reduce_motion", false);
                    app.np.was = app.np.art.replace(art).filter(|_| !still).map(|old| (old, Instant::now()));
                    app.np.drawn = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Draws the background's next picture off the interface thread, at most thirty times a second.
    fn draw_backdrop(&mut self, w: f32, h: f32, t: f32, still: bool, cx: &mut Context<Self>) {
        let Some(art) = self.np.art.clone() else { return };
        let shape = (w as u32, h as u32);
        let fresh = self
            .np
            .drawn
            .is_some_and(|(at, dw, dh)| (dw, dh) == shape && (still || at.elapsed().as_millis() < 30));
        if self.np.drawing || fresh {
            return;
        }
        self.np.drawing = true;
        let asked = Instant::now();
        // The web player takes 50 of its 30-a-second steps to change from one cover to the next.
        const CHANGE: f32 = 50. / 30.;
        let was = self
            .np
            .was
            .take()
            .filter(|(_, since)| since.elapsed().as_secs_f32() < CHANGE);
        self.np.was.clone_from(&was);
        cx.spawn(async move |this, cx| {
            let picture = cx
                .background_executor()
                .spawn(async move {
                    let mut picture = art.draw(t, w, h);
                    if let Some((old, since)) = was {
                        let share = (since.elapsed().as_secs_f32() / CHANGE).min(1.);
                        let old = old.draw(t, w, h);
                        for (new, old) in picture.iter_mut().zip(old.iter()) {
                            *new = (f32::from(*old) + (f32::from(*new) - f32::from(*old)) * share).round() as u8;
                        }
                    }
                    picture
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.np.drawing = false;
                app.np.drawn = Some((asked, shape.0, shape.1));
                let new = Arc::new(RenderImage::new(vec![image::Frame::new(picture)]));
                let step = app.np.turned.map_or(0.033, |(at, _)| at.elapsed().as_secs_f32().clamp(0.01, 0.1));
                app.np.turned = Some((Instant::now(), step));
                app.np.retired.extend(app.np.prev.take());
                app.np.prev = app.np.frame.replace(new);
                cx.notify();
            });
        })
        .detach();
    }

    fn seek_at(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let b = self.np.seek;
        let w = f32::from(b.size.width);
        let len = self.now.as_ref().map_or(0, |n| n.len_ms);
        if w > 0. && len > 0 {
            let f = ((f32::from(x) - f32::from(b.origin.x)) / w).clamp(0., 1.);
            self.seek_to((len as f32 * f) as i64, cx);
        }
    }

    fn volume_at_x(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let b = self.np.volume;
        let w = f32::from(b.size.width);
        if w > 0. {
            let f = ((f32::from(x) - f32::from(b.origin.x)) / w).clamp(0., 1.);
            self.volume = (f * 100.).round() as i64;
            self.muted = self.volume == 0;
            self.send_volume(cx);
            cx.notify();
        }
    }

    /// A track with a round knob: `frac` filled, and `press` told where it was clicked or dragged.
    fn track(
        &self,
        id: &'static str,
        frac: f32,
        knob: f32,
        bounds: fn(&mut NowPlaying) -> &mut Bounds<Pixels>,
        press: fn(&mut App, Pixels, &mut Context<App>),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let me = cx.entity();
        div()
            .id(id)
            .debug_selector(move || id.into())
            .relative()
            .flex_1()
            .h(px(18.))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(
                div()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .bg(lit(0.28))
                    .child(div().h_full().w(relative(frac)).rounded_full().bg(lit(0.9))),
            )
            .child(
                div()
                    .absolute()
                    .left(relative(frac))
                    .ml(px(-knob / 2.))
                    .top(px((18. - knob) / 2.))
                    .size(px(knob))
                    .rounded_full()
                    .bg(rgb(0xffffff)),
            )
            .child(
                canvas(
                    move |b, _, cx| me.update(cx, |app, _| *bounds(&mut app.np) = b),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, e: &gpui::MouseDownEvent, _, cx| press(app, e.position.x, cx)),
            )
            .on_mouse_move(cx.listener(move |app, e: &gpui::MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left) {
                    press(app, e.position.x, cx);
                }
            }))
    }

    /// Title, scrubber, transport and volume, under the cover.
    fn now_controls(&mut self, width: f32, cx: &mut Context<Self>) -> Div {
        let Some(n) = self.now.clone() else { return div() };
        let pos = n.live_pos();
        let frac = if n.len_ms > 0 {
            (pos as f32 / n.len_ms as f32).clamp(0., 1.)
        } else {
            0.
        };
        let loved = self.is_loved_id(&n.id);
        let accent = crate::theme::accent();
        let sub = match &n.error {
            Some(e) => e.clone(),
            None if n.loading => crate::i18n::tr("Loading…"),
            None => n.subtitle.clone(),
        };
        let round = |id: &'static str, glyph: &'static str, colour: Rgba| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .size(px(28.))
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(lit(0.14))
                .hover(|s| s.bg(lit(0.24)))
                .cursor_pointer()
                .child(icon(glyph, 14., colour))
        };
        let title = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(lit(0.95))
                            .truncate()
                            .child(n.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(lit(0.6))
                            .truncate()
                            .child(sub),
                    ),
            )
            .child(
                round(
                    "np-love",
                    if loved { "star_fill" } else { "star" },
                    if loved { accent } else { lit(0.85) },
                )
                .on_click(cx.listener(|app, _, _, cx| {
                    if let Some(id) = app.now.as_ref().map(|n| n.id.clone()) {
                        let on = !app.is_loved_id(&id);
                        app.toggle_love(id, on, cx);
                    }
                })),
            )
            .child(round("np-more", "dots", lit(0.85)).on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, e: &gpui::MouseDownEvent, _, cx| app.open_playing_menu(e.position, cx)),
            ));
        // The quality badge sits between the two times, as in the Electron app.
        let badge = self.quality.as_ref().and_then(badge_of).map(|(mark, heading, detail)| {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .px(px(7.))
                .py(px(2.))
                .rounded(px(5.))
                .bg(lit(0.10))
                .child(
                    svg()
                        .path(format!("icons/{mark}.svg"))
                        .w(px(15.))
                        .h(px(10.))
                        .text_color(lit(0.7)),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(lit(0.7))
                        .child(
                            // Atmos says its name; lossless says what is actually playing.
                            if mark == "atmos" {
                                heading
                            } else {
                                format!("{heading} · {}", crate::i18n::tr(&detail).trim_end_matches(" ALAC"))
                            },
                        ),
                )
        });
        let time = |t: String| div().w(px(56.)).text_size(px(11.)).text_color(lit(0.55)).child(t);
        let times = div()
            .flex()
            .items_center()
            .justify_between()
            .child(time(clock_text(pos)))
            .children(badge)
            .child(
                time(format!("-{}", clock_text((n.len_ms - pos).max(0))))
                    .flex()
                    .justify_end(),
            );
        let button = |id: &'static str, glyph: &'static str, size: f32, colour: Rgba| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .size(px(44.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .hover(|s| s.bg(lit(0.08)))
                .cursor_pointer()
                .child(icon(glyph, size, colour))
        };
        let transport = div()
            .flex()
            .justify_center()
            .items_center()
            .gap(px((width * 0.05).clamp(8., 34.)))
            .child(
                button(
                    "np-shuffle",
                    "shuffle",
                    17.,
                    if self.shuffle { accent } else { lit(0.75) },
                )
                .on_click(cx.listener(|app, _, _, cx| {
                    app.shuffle = !app.shuffle;
                    cx.notify();
                })),
            )
            .child(button("np-prev", "prev", 30., lit(0.9)).on_click(cx.listener(|app, _, _, cx| app.previous(cx))))
            .child(
                button("np-play", if n.playing { "pause" } else { "play" }, 34., lit(1.))
                    .on_click(cx.listener(|app, _, _, cx| app.toggle_play(cx))),
            )
            .child(button("np-next", "next", 30., lit(0.9)).on_click(cx.listener(|app, _, _, cx| app.skip(1, cx))))
            .child(
                button(
                    "np-repeat",
                    "repeat",
                    17.,
                    if self.repeat > 0 { accent } else { lit(0.75) },
                )
                .on_click(cx.listener(|app, _, _, cx| {
                    app.repeat = (app.repeat + 1) % 3;
                    cx.notify();
                })),
            );
        let level = if self.muted { 0. } else { self.volume as f32 / 100. };
        let volume = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .id("np-mute")
                    .cursor_pointer()
                    .child(icon("volume", 14., lit(0.7)))
                    .on_click(cx.listener(|app, _, _, cx| app.toggle_mute(cx))),
            )
            .child(self.track("np-volume", level, 10., |s| &mut s.volume, App::volume_at_x, cx));
        div()
            .w(px(width))
            .flex()
            .flex_col()
            .pt(px(16.))
            .gap(px(8.))
            .child(title)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(self.track("np-seek", frac, 11., |s| &mut s.seek, App::seek_at, cx))
                    .child(times),
            )
            .child(transport)
            .child(volume)
    }

    /// Frees the video pictures that are no longer shown; the graphics processor keeps each one until told.
    pub(super) fn drop_old_frames(&self, window: &mut Window) {
        for player in self.banner.iter().chain(self.players.values()) {
            for old in player.take_retired() {
                let _ = window.drop_image(old);
            }
        }
    }

    pub(super) fn now_playing_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        self.load_now_playing_art(cx);
        self.drop_old_frames(window);
        let size = window.viewport_size();
        let (w, h) = (f32::from(size.width) / scale(), f32::from(size.height) / scale());
        // With animations reduced the colours stay where they are.
        let still = crate::prefs::get_bool("reduce_motion", false);
        let t = self.np.since.filter(|_| !still).map_or(0., |s| s.elapsed().as_secs_f32());
        let lyrics_on = crate::prefs::get_bool("np_lyrics", true);
        let translate = crate::prefs::get_bool("np_translate", false);
        let pronounce = crate::prefs::get_bool("np_pronounce", false);

        let mut root = div()
            .id("now-playing")
            .debug_selector(|| "now-playing".into())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .overflow_hidden()
            .occlude()
            .bg(self.np.base.unwrap_or_else(|| rgba(0x101012ff)));
        self.draw_backdrop(w, h, t, still, cx);
        for old in self.np.retired.drain(..) {
            let _ = window.drop_image(old);
        }
        let share = self.np.turned.filter(|_| !still).map_or(1., |(at, step)| (at.elapsed().as_secs_f32() / step).min(1.));
        let under = self.np.prev.clone().filter(|_| share < 1.);
        for (picture, shown) in [(under, 1.), (self.np.frame.clone(), share)] {
            if let Some(picture) = picture {
                root = root.child(
                    div().absolute().top_0().left_0().w(px(w)).h(px(h)).opacity(shown).child(
                        img(ImageSource::Render(picture)).w(px(w)).h(px(h)).object_fit(ObjectFit::Fill),
                    ),
                );
            }
        }

        // The cover: large and centred on its own, or in the left half beside the lyrics.
        let room = (h - 320.).max(120.);
        let art = if lyrics_on {
            (h * 0.60).min(w * 0.34)
        } else {
            (h * 0.645).min(w * 0.8)
        }
        .min(room)
        .max(160.);
        // Everything here is placed on whole device pixels. Left on a half one (plain centring does that as often as
        // not) the picture was drawn a pixel up or down from frame to frame, and shivered.
        let snap = |v: f32| (v * scale()).floor() / scale();
        let art = snap(art);
        // The moving cover, where the album has one, loops over the still picture, which shows until its first frame.
        let key = format!("np:{}", self.np.of);
        let side = (art * scale()) as u32;
        let live = figma::live_url(self, key, self.np.motion.as_ref(), (side, side));
        let probe = live.as_ref().map(figma::visibility_probe);
        let frame = live.and_then(|l| l.frame);
        let picture = match frame {
            Some(f) => Some(img(ImageSource::Render(f))),
            None => self.np.cover.clone().map(img),
        };
        let cover = div()
            .size(px(art))
            .flex_none()
            .relative()
            .rounded(px(12.))
            .overflow_hidden()
            .border_1()
            .border_color(lit(0.14))
            .bg(lit(0.08))
            .shadow_lg()
            .children(picture.map(|p| p.size(px(art - 2.)).rounded(px(11.)).object_fit(ObjectFit::Cover)))
            .children(probe);
        let controls_w = art.max(300.);
        let controls = self.now_controls(controls_w, cx);
        // The web player splits the window in half; a narrow one gives the controls the room they need first.
        let column = (w * 0.5).max(controls_w + 24.);
        let across = if lyrics_on { column } else { w };
        // About what the controls take; a few pixels either way only moves the pair off the exact middle.
        const CONTROLS_H: f32 = 188.;
        root = root.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(px(across))
                .flex()
                .flex_col()
                .items_start()
                .pt(px(snap(((h - art - CONTROLS_H) / 2.).max(0.))))
                .child(cover.ml(px(snap((across - art) / 2.))))
                .child(controls.ml(px(snap((across - controls_w) / 2.)))),
        );

        let (has_translation, has_pronunciation) = (
            self.lyrics.iter().any(|l| l.translation.is_some()),
            self.lyrics.iter().any(|l| l.pronunciation.is_some()),
        );
        if lyrics_on {
            let view_h = h * 0.8;
            let look = LyricLook {
                size: (h * 0.056).min(w * 0.028).clamp(22., 50.),
                anchor: 0.34,
                pad_top: view_h * 0.34,
                pad_bottom: view_h * 0.7,
                full: true,
                translate,
                pronounce,
                tone: lit,
            };
            let body = div()
                .id("np-lyrics")
                .debug_selector(|| "np-lyrics".into())
                .size_full()
                .overflow_y_scroll()
                .flex()
                .flex_col();
            let body = self.lyrics_body(body, look, cx);
            root = root.child(
                div()
                    .absolute()
                    // Where the web player has them: the right half, a tenth clear above and below.
                    .top(px(h * 0.1))
                    .bottom(px(h * 0.1))
                    .left(px(column))
                    .right(relative(if w < 900. { 0.04 } else { 0.12 }))
                    .overflow_hidden()
                    .child(body),
            );
        }

        let corner = |id: &'static str, glyph: &'static str, on: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .absolute()
                .size(px(34.))
                .rounded(px(9.))
                .flex()
                .items_center()
                .justify_center()
                .bg(lit(if on { 0.85 } else { 0.10 }))
                .hover(|s| s.bg(lit(if on { 0.95 } else { 0.2 })))
                .cursor_pointer()
                .child(icon(glyph, 18., if on { rgb(0x1d1d1f) } else { lit(0.8) }))
        };
        root = root
            .child(
                corner("np-close", "close", false)
                    .top(px(14.))
                    .left(px(14.))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.np.open = false;
                        cx.notify();
                    })),
            )
            .child(
                corner("np-lyrics-toggle", "lyrics", lyrics_on)
                    .bottom(px(18.))
                    .right(px(18.))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        crate::prefs::set("np_lyrics", serde_json::json!(!lyrics_on));
                        app.np.menu = false;
                        cx.notify();
                    })),
            );
        // Translation and pronunciation are offered only for songs that have them.
        if lyrics_on && (has_translation || has_pronunciation) {
            let on = (translate && has_translation) || (pronounce && has_pronunciation);
            root = root.child(
                corner("np-translate", "translate", on)
                    .top(px(14.))
                    .right(px(14.))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.np.menu = !app.np.menu;
                        cx.notify();
                    })),
            );
            if self.np.menu {
                let row = |id: &'static str, label: SharedString, pref: &'static str, on: bool| -> AnyElement {
                    div()
                        .id(id)
                        .debug_selector(move || id.into())
                        .px(px(12.))
                        .py(px(7.))
                        .rounded(px(7.))
                        .text_size(px(13.))
                        .text_color(lit(0.92))
                        .cursor_pointer()
                        .hover(|s| s.bg(lit(0.14)))
                        .child(label)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            crate::prefs::set(pref, serde_json::json!(!on));
                            app.np.menu = false;
                            cx.notify();
                        }))
                        .into_any_element()
                };
                let mut menu = div()
                    .absolute()
                    .top(px(54.))
                    .right(px(14.))
                    .min_w(px(190.))
                    .p(px(5.))
                    .rounded(px(11.))
                    .bg(rgba(0x2a2a2e99))
                    .backdrop_blur(px(20.))
                    .border_1()
                    .border_color(lit(0.14))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .occlude();
                if has_translation {
                    let label = if translate {
                        "Hide translations"
                    } else {
                        "Show translations"
                    };
                    menu = menu.child(row(
                        "np-show-translation",
                        crate::i18n::tr(label).into(),
                        "np_translate",
                        translate,
                    ));
                }
                if has_pronunciation {
                    let label = if pronounce {
                        "Hide pronunciation"
                    } else {
                        "Show pronunciation"
                    };
                    menu = menu.child(row(
                        "np-show-pronunciation",
                        crate::i18n::tr(label).into(),
                        "np_pronounce",
                        pronounce,
                    ));
                }
                root = root.child(menu);
            }
        }
        root
    }
}
