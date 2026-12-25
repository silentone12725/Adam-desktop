//! The mini player: a small always-on-top window with the cover, title, artist, progress, transport and volume, laid out like
//! the earlier Bad Apple app's (360 x 150, a glass card, the cover on the left, controls under the scrubber). It mirrors the
//! main window's player through a [`MiniState`] the app pushes whenever it changes, and sends its buttons back to the app.
//! With "Mini player album art theming" the card is tinted with the cover's colour.

use gpui::prelude::*;
use gpui::{
    Context, FontWeight, ObjectFit, Render, Rgba, WeakEntity, Window, div, img, linear_color_stop, linear_gradient, rgb,
    rgba, svg,
};

use super::App;
use gpui::px;

pub const W: f32 = 360.;
pub const H: f32 = 150.;
/// The scrubber's span inside the card (card padding 16, a 32 px time label and an 8 px gap on each side).
const BAR_LEFT: f32 = 16. + 32. + 8.;
const BAR_W: f32 = W - 2. * BAR_LEFT;

/// What the mini player shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MiniState {
    pub idle: bool,
    pub title: String,
    pub artist: String,
    pub art: Option<std::path::PathBuf>,
    pub playing: bool,
    pub pos_ms: i64,
    pub len_ms: i64,
    pub loved: Option<bool>,
    pub shuffle: bool,
    /// 0 off, 1 all, 2 one.
    pub repeat: u8,
    pub volume: i64,
    pub muted: bool,
    /// The cover's colour, when art theming is on.
    pub tint: Option<u32>,
}

pub struct MiniPlayer {
    app: WeakEntity<App>,
    pub s: MiniState,
    /// Its pictures, capped like the main window's (the default cache never lets one go).
    pictures: Option<gpui::Entity<crate::pictures::Pictures>>,
}

impl MiniPlayer {
    pub fn new(app: WeakEntity<App>, s: MiniState) -> MiniPlayer {
        MiniPlayer { app, s, pictures: None }
    }

    /// Runs `f` on the main window's app.
    fn on_app(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut App, &mut Context<App>)) {
        let _ = self.app.update(cx, f);
    }
}

/// "3:07" from milliseconds.
pub fn clock(ms: i64) -> String {
    let s = (ms.max(0) / 1000) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// The seek target for a click at window x `x`: a fraction of the track along the scrubber.
pub fn seek_at(x: f32, len_ms: i64) -> Option<i64> {
    (len_ms > 0).then(|| (((x - BAR_LEFT) / BAR_W).clamp(0., 1.) * len_ms as f32) as i64)
}

/// The cover's colour for the card: the average of its pixels weighted by how saturated each is (so a mostly-grey cover with
/// one coloured shape takes that colour), kept dark enough for white text. None for a grey cover: it gets no tint.
pub fn dominant_colour(rgba: &[u8], w: usize, h: usize) -> Option<u32> {
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return None;
    }
    let (mut r, mut g, mut b, mut total) = (0f64, 0f64, 0f64, 0f64);
    for p in rgba.chunks_exact(4).take(w * h) {
        let (pr, pg, pb) = (p[0] as f64 / 255., p[1] as f64 / 255., p[2] as f64 / 255.);
        let (max, min) = (pr.max(pg).max(pb), pr.min(pg).min(pb));
        let sat = if max <= 0. { 0. } else { (max - min) / max };
        // Dark and washed-out pixels carry little colour.
        let weight = sat * sat * max.min(1.);
        r += pr * weight;
        g += pg * weight;
        b += pb * weight;
        total += weight;
    }
    if total < 1e-3 * (w * h) as f64 {
        return None;
    }
    let (mut r, mut g, mut b) = (r / total, g / total, b / total);
    // No brighter than the glass can carry under white text.
    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if lum > 0.55 {
        let k = 0.55 / lum;
        (r, g, b) = (r * k, g * k, b * k);
    }
    let byte = |c: f64| (c.clamp(0., 1.) * 255.).round() as u32;
    Some(byte(r) << 16 | byte(g) << 8 | byte(b))
}

/// The tint of the picture at `path`, read off a small copy of it.
pub fn tint_of(path: &std::path::Path) -> Option<u32> {
    let img = image::open(path).ok()?.thumbnail(24, 24).to_rgba8();
    dominant_colour(img.as_raw(), img.width() as usize, img.height() as usize)
}

fn icon(name: &'static str, size: f32, colour: Rgba) -> impl IntoElement {
    svg().path(format!("icons/{name}.svg")).size(px(size)).flex_none().text_color(colour)
}

/// Text and marks on the card: white on the dark look, black on the light one.
use crate::theme::ink;

impl Render for MiniPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pictures = self.pictures.get_or_insert_with(|| crate::pictures::Pictures::new(cx)).clone();
        pictures.update(cx, |p, cx| p.next_frame(window, cx));
        gpui::image_cache(pictures).size_full().child(self.card(window, cx))
    }
}

impl MiniPlayer {
    fn card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = self.s.clone();
        let accent = rgb(0xfc3c44);
        // The cover's colour, lifted on the dark look so it reads.
        let art_accent = s.tint.map(|t| {
            let c = rgb(t);
            let lift = if crate::theme::light() { 0. } else { 0.35 };
            Rgba { r: c.r + (1. - c.r) * lift, g: c.g + (1. - c.g) * lift, b: c.b + (1. - c.b) * lift, a: 1. }
        });
        let frac = if s.len_ms > 0 { (s.pos_ms as f32 / s.len_ms as f32).clamp(0., 1.) } else { 0. };

        let button = |id: &'static str, name: &'static str, size: f32, colour: Rgba| {
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .child(icon(name, size, colour))
        };

        let art = div()
            .size(px(56.))
            .flex_none()
            .rounded(px(crate::theme::R_THUMB))
            .overflow_hidden()
            .bg(ink(0.08))
            .children(s.art.clone().map(|p| img(p).size(px(56.)).rounded(px(crate::theme::R_THUMB)).object_fit(ObjectFit::Cover)));

        let (title, artist) = if s.idle {
            (crate::i18n::tr("Not Playing"), crate::i18n::tr("Choose something to play"))
        } else {
            (s.title.clone(), s.artist.clone())
        };
        let meta = div()
            .flex_1()
            .min_w(px(0.))
            // Clear of the two buttons in the corner.
            .pr(px(62.))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink(0.92))
                    .truncate()
                    .child(title),
            )
            .child(div().text_size(px(12.)).text_color(ink(0.55)).truncate().child(artist));

        let corner = |id: &'static str, name: &'static str| {
            button(id, name, 16., ink(0.75))
                .size(px(28.))
                .rounded_full()
                .bg(ink(0.08))
                .hover(|s| s.bg(ink(0.18)))
        };
        let window_buttons = div()
            .absolute()
            .top(px(8.))
            .right(px(8.))
            .flex()
            .gap(px(6.))
            .child(corner("mini-expand", "open").on_click(cx.listener(|this, _, window, cx| {
                this.on_app(cx, |app, cx| app.leave_mini(cx));
                window.remove_window();
            })))
            .child(corner("mini-close", "xmark").on_click(cx.listener(|this, _, window, cx| {
                this.on_app(cx, |app, cx| app.leave_mini(cx));
                window.remove_window();
            })));

        let top = div().flex().items_center().gap(px(12.)).min_h(px(56.)).child(art).child(meta);

        let time = |t: String, right: bool| {
            let d = div().w(px(32.)).text_size(px(10.)).text_color(ink(0.38)).child(t);
            if right { d.flex().justify_end() } else { d }
        };
        let scrub = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .mt(px(12.))
            .child(time(clock(s.pos_ms), false))
            .child(
                div()
                    .id("mini-bar")
                    .debug_selector(|| "mini-bar".into())
                    .w(px(BAR_W))
                    .h(px(16.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .child(
                        div().w_full().h(px(4.)).rounded(px(2.)).bg(ink(0.18)).child(
                            div().h_full().w(px(BAR_W * frac)).rounded(px(2.)).bg(art_accent.unwrap_or_else(|| ink(0.88))),
                        ),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                            let x = f32::from(e.position.x);
                            let len = this.s.len_ms;
                            if let Some(to) = seek_at(x, len) {
                                this.on_app(cx, move |app, cx| app.seek_to(to, cx));
                            }
                        }),
                    ),
            )
            .child(time(format!("-{}", clock((s.len_ms - s.pos_ms).max(0))), true));

        let sec = |on: bool| if on { accent } else { ink(0.55) };
        let transport = div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(20.))
            .child(
                button("mini-shuffle", "shuffle", 18., sec(s.shuffle)).on_click(cx.listener(|this, _, _, cx| {
                    this.on_app(cx, |app, cx| {
                        app.shuffle = !app.shuffle;
                        cx.notify();
                    });
                })),
            )
            .child(
                button("mini-prev", "prev", 24., ink(0.9))
                    .on_click(cx.listener(|this, _, _, cx| this.on_app(cx, |app, cx| app.previous(cx)))),
            )
            .child(
                button("mini-play", if s.playing { "pause" } else { "play" }, 15., rgb(0x1d1d1f).into())
                    // A disc larger than its glyph, so the arrow sits inside it.
                    .size(px(32.))
                    .rounded_full()
                    .bg(rgb(0xffffff))
                    .shadow_md()
                    .hover(|s| s.bg(rgb(0xe8e8ea)))
                    .on_click(cx.listener(|this, _, _, cx| this.on_app(cx, |app, cx| app.toggle_play(cx)))),
            )
            .child(
                button("mini-next", "next", 24., ink(0.9))
                    .on_click(cx.listener(|this, _, _, cx| this.on_app(cx, |app, cx| app.skip(1, cx)))),
            )
            .child(
                button("mini-repeat", "repeat", 18., sec(s.repeat > 0)).on_click(cx.listener(|this, _, _, cx| {
                    this.on_app(cx, |app, cx| {
                        app.repeat = (app.repeat + 1) % 3;
                        cx.notify();
                    });
                })),
            );

        let loved = s.loved.unwrap_or(false);
        let love = button("mini-love", "star", 16., if loved { accent } else { ink(0.4) })
            .w(px(28.))
            .justify_start()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.on_app(cx, move |app, cx| {
                    if let Some(n) = app.now.clone() {
                        app.toggle_love(n.id, !loved, cx);
                    }
                });
            }));
        let volume = button("mini-vol", "volume", 18., ink(if s.muted { 0.35 } else { 0.88 }))
            .w(px(28.))
            .justify_end()
            .on_click(cx.listener(|this, _, _, cx| this.on_app(cx, |app, cx| app.toggle_mute(cx))));
        let controls = div().flex().items_center().mt(px(10.)).child(love).child(transport).child(volume);

        // Nearly solid where nothing blurs what is behind the little window.
        let blurs = crate::theme::window_blur() && crate::wallpaper::behind_window(window);
        let light = crate::theme::light();
        let base = if light { 0xf4f4f600u32 } else { 0x1c1c1e00 };
        let glass = |a: u32| rgba(base | a);
        let mut card = div()
            .id("mini-card")
            .relative()
            .size_full()
            .overflow_hidden()
            .rounded(px(16.))
            .border_1()
            .border_color(ink(0.12))
            .bg(glass(if blurs { 0x8c } else { 0xf2 }));
        // The cover, frosted until only its colours are left.
        if let Some(path) = &s.art {
            card = card
                .child(
                    img(path.clone())
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(px(16.))
                        .opacity(if light { 0.55 } else { 0.7 })
                        .object_fit(ObjectFit::Cover),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(px(16.))
                        .backdrop_blur(px(48.))
                        .backdrop_saturate(1.8)
                        .bg(glass(if light { 0x99 } else { 0x8c })),
                );
        }
        card = card
            .px(px(16.))
            .py(px(12.))
            .flex()
            .flex_col()
            // The card is the handle: dragging anywhere that is not a control moves the window.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                // The test platform has no window to move.
                if !cfg!(test) {
                    window.start_window_move();
                }
            });
        if let Some(t) = s.tint {
            // The cover's colour glows from the top-left corner, as the radial tint of the web version.
            let c: gpui::Hsla = rgba((t << 8) | 0x99).into();
            let clear: gpui::Hsla = rgba((t << 8) | 0x00).into();
            card = card.child(
                div()
                    .absolute()
                    .top(px(0.))
                    .left(px(0.))
                    .size_full()
                    .bg(linear_gradient(150., linear_color_stop(c, 0.), linear_color_stop(clear, 0.65))),
            );
        }
        card.child(top).child(scrub).child(controls).child(window_buttons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8, n: usize) -> Vec<u8> {
        (0..n).flat_map(|_| [r, g, b, 255]).collect()
    }

    #[test]
    fn a_coloured_cover_gives_its_colour() {
        let c = dominant_colour(&solid(200, 30, 40, 16), 4, 4).expect("tinted");
        let (r, g, b) = ((c >> 16) & 255, (c >> 8) & 255, c & 255);
        assert!(r > 150 && g < 80 && b < 80, "{r} {g} {b}");
    }

    #[test]
    fn a_grey_or_black_cover_has_no_tint() {
        assert_eq!(dominant_colour(&solid(128, 128, 128, 16), 4, 4), None);
        assert_eq!(dominant_colour(&solid(0, 0, 0, 16), 4, 4), None);
        assert_eq!(dominant_colour(&[], 0, 0), None);
    }

    #[test]
    fn one_coloured_shape_on_grey_wins() {
        let mut px = solid(120, 120, 120, 15);
        px.extend([255, 0, 0, 255]);
        let c = dominant_colour(&px, 4, 4).expect("tinted");
        assert!((c >> 16) & 255 > 100 && (c >> 8) & 255 < 30);
    }

    #[test]
    fn a_light_colour_is_darkened_for_white_text() {
        let c = dominant_colour(&solid(255, 255, 120, 16), 4, 4).unwrap();
        let (r, g, b) = (((c >> 16) & 255) as f64, ((c >> 8) & 255) as f64, (c & 255) as f64);
        let lum = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.;
        assert!(lum <= 0.56, "{lum}");
    }

    #[test]
    fn the_clock_shows_minutes_and_seconds() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(187_400), "3:07");
        assert_eq!(clock(-5), "0:00");
    }

    #[test]
    fn a_click_on_the_scrubber_maps_to_a_position() {
        assert_eq!(seek_at(BAR_LEFT, 200_000), Some(0));
        assert_eq!(seek_at(BAR_LEFT + BAR_W / 2., 200_000), Some(100_000));
        assert_eq!(seek_at(W, 200_000), Some(200_000));
        assert_eq!(seek_at(0., 200_000), Some(0));
        assert_eq!(seek_at(100., 0), None);
    }

    // ---- the window on the headless platform: every control reaches the app it belongs to ----

    use gpui::{TestAppContext, point};

    fn song(n: usize) -> bad_apple_ampapi::pages::Item {
        bad_apple_ampapi::pages::Item {
            id: format!("{}", 100 + n),
            kind: "songs".into(),
            name: format!("Song {n}"),
            ..Default::default()
        }
    }

    #[gpui::test]
    fn the_mini_players_buttons_drive_the_main_app(cx: &mut TestAppContext) {
        crate::prefs::set("history", serde_json::Value::Bool(false));
        let (app, main_cx) = cx.add_window_view(|_, cx| App::bare(crate::load::Source::New, true, "T".into(), cx));
        app.update_in(main_cx, |a, _, cx| {
            a.queue = (0..4).map(song).collect();
            a.queue_pos = 1;
            a.now = Some(super::super::Now {
                id: "101".into(),
                name: "Song 1".into(),
                subtitle: "Artist".into(),
                art: None,
                playing: true,
                pos_ms: 500,
                seeking: None,
                pos_at: std::time::Instant::now(),
                len_ms: 200_000,
                loading: false,
                error: None,
            });
            cx.notify();
        });
        let weak = app.downgrade();
        let state = app.read_with(main_cx, |a, _| MiniState {
            title: "Song 1".into(),
            artist: "Artist".into(),
            playing: true,
            len_ms: 200_000,
            pos_ms: 50_000,
            loved: Some(false),
            volume: a.volume,
            ..Default::default()
        });
        let (mini, cx) = cx.add_window_view(move |_, _| MiniPlayer::new(weak, state));
        cx.run_until_parked();
        let click = |cx: &mut gpui::VisualTestContext, sel: &'static str| {
            let b = cx.debug_bounds(sel).unwrap_or_else(|| panic!("{sel} is drawn"));
            cx.simulate_click(b.center(), Default::default());
            cx.run_until_parked();
        };
        click(cx, "mini-shuffle");
        assert!(app.read_with(cx, |a, _| a.shuffle), "shuffle turns on in the main app");
        click(cx, "mini-shuffle");
        assert!(!app.read_with(cx, |a, _| a.shuffle));
        for want in [1u8, 2, 0] {
            click(cx, "mini-repeat");
            assert_eq!(app.read_with(cx, |a, _| a.repeat), want);
        }
        click(cx, "mini-next");
        assert_eq!(app.read_with(cx, |a, _| a.queue_pos), 2, "Next plays the following song");
        click(cx, "mini-prev");
        assert_eq!(app.read_with(cx, |a, _| a.queue_pos), 1, "Previous (within 3 s of the start) plays the one before");
        click(cx, "mini-vol");
        assert!(app.read_with(cx, |a, _| a.muted), "the speaker mutes");
        click(cx, "mini-vol");
        assert!(!app.read_with(cx, |a, _| a.muted));
        click(cx, "mini-play");
        // A click along the bar seeks to that fraction of the song.
        let bar = cx.debug_bounds("mini-bar").expect("the bar");
        cx.simulate_click(point(bar.origin.x + bar.size.width / 2., bar.center().y), Default::default());
        cx.run_until_parked();
        // New state arrives from the app: idle, then a song again; both draw.
        mini.update_in(cx, |m, _, cx| {
            m.s = MiniState { idle: true, ..Default::default() };
            cx.notify();
        });
        cx.run_until_parked();
        mini.update_in(cx, |m, _, cx| {
            m.s = MiniState { title: "T".into(), tint: Some(0x336699), muted: true, shuffle: true, repeat: 2, loved: Some(true), ..Default::default() };
            cx.notify();
        });
        cx.run_until_parked();
    }
}
