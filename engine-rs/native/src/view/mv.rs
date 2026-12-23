//! The music-video page and its player, laid out from measurements of the web player: a 402 x 226 video card beside
//! the title block, and a player that fills the window (black, over the sidebar and the top bar) with the 16:9 picture
//! centred and its controls drawn over the bottom of the picture, fading out when the pointer rests.

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::*;

use super::App;
use super::figma::white;
use crate::load::{Loaded, Source};
use crate::mv::{MvInfo, Video, clock_text};
use crate::theme::px;
use crate::theme::scale;

/// How long the controls stay after the pointer last moved.
const IDLE: Duration = Duration::from_millis(2800);
/// The length of the preview clip.
const PREVIEW_MS: i64 = 30_000;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Drag {
    Scrub,
    Volume,
}

pub(crate) struct MvState {
    pub info: MvInfo,
    video: Option<Video>,
    pub(super) playing: bool,
    base_ms: i64,
    base_at: Instant,
    moved_at: Instant,
    pub(super) drag: Option<Drag>,
    /// The catalog song the engine plays as this video's sound.
    song: Option<String>,
    seen: u64,
    /// The picture's left edge and width on screen (design px), for pointer maths.
    pub(super) rect: (f32, f32),
    /// The whole video plays through the engine (sound and picture) instead of the preview clip.
    full: bool,
    /// The length of what plays: the video's, or the preview's.
    pub(super) duration: i64,
    /// The newest picture from the engine, its position, and the pictures it replaced (dropped on the next draw).
    full_img: Option<std::sync::Arc<RenderImage>>,
    full_pts: i64,
    full_retired: Vec<std::sync::Arc<RenderImage>>,
}

impl MvState {
    pub(super) fn pos(&self) -> i64 {
        let p = if self.playing {
            self.base_ms + self.base_at.elapsed().as_millis() as i64
        } else {
            self.base_ms
        };
        p.clamp(0, self.duration)
    }

    pub(super) fn set_pos(&mut self, ms: i64) {
        self.base_ms = ms.clamp(0, self.duration);
        self.base_at = Instant::now();
    }
}

impl App {
    /// Opens the player for `info` and starts its sound.
    pub(super) fn open_mv(&mut self, info: MvInfo, item: Option<bad_apple_ampapi::pages::Item>, cx: &mut Context<Self>) {
        let video = if crate::prefs::get_bool("reduce_motion", false) {
            None
        } else {
            info.preview.as_deref().and_then(Video::start)
        };
        let isrc = info.isrc.clone();
        self.mv = Some(MvState {
            info,
            video,
            playing: true,
            base_ms: 0,
            base_at: Instant::now(),
            moved_at: Instant::now(),
            drag: None,
            song: None,
            seen: 0,
            rect: (0., 0.),
            full: false,
            duration: PREVIEW_MS,
            full_img: None,
            full_pts: -1,
            full_retired: Vec::new(),
        });
        cx.notify();
        let Some(item) = item else { return };
        let id = self.mv.as_ref().map(|m| m.info.id.clone()).unwrap_or_default();
        // Signed in: the whole video plays through the engine. Without a session, or if the engine cannot open it (no
        // licence for this video, no ffmpeg), the preview clip and the song's sound play as before.
        if let Some((dev, user)) = crate::load::tokens() {
            cx.spawn(async move |this, cx| {
                let started = cx
                    .background_executor()
                    .spawn({
                        let id = id.clone();
                        async move { crate::engine::mv_start(&id, &crate::load::storefront(), &dev, &user, 720) }
                    })
                    .await;
                let _ = this.update(cx, |app, cx| match started {
                    Ok(started) => app.mv_go_full(&id, started.duration_ms, cx),
                    Err(_) => app.mv_preview_sound(item, isrc, cx),
                });
            })
            .detach();
        } else {
            self.mv_preview_sound(item, isrc, cx);
        }
        self.mv_ticker(cx);
    }

    /// The video is playing in the engine: follow its clock and take its pictures.
    fn mv_go_full(&mut self, id: &str, duration_ms: i64, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_mut().filter(|m| m.info.id == id) else {
            // The page was closed meanwhile.
            cx.background_executor().spawn(async { crate::engine::mv_stop() }).detach();
            return;
        };
        mv.full = true;
        mv.video = None;
        mv.playing = true;
        mv.duration = if duration_ms > 0 { duration_ms } else { mv.info.duration_ms.max(1) };
        mv.set_pos(0);
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            loop {
                let (frame, clock) = cx
                    .background_executor()
                    .spawn(async { (crate::engine::mv_frame(), crate::engine::clock()) })
                    .await;
                let alive = this.update(cx, |app, cx| {
                    let Some(mv) = app.mv.as_mut().filter(|m| m.full && m.info.id == id) else {
                        return false;
                    };
                    if let Some(c) = clock {
                        if (c.pos_ms - mv.pos()).abs() > 400 || c.playing != mv.playing {
                            mv.base_ms = c.pos_ms.clamp(0, mv.duration);
                            mv.base_at = Instant::now();
                        }
                        mv.playing = c.playing && !c.ended;
                    }
                    if let Some(f) = frame.filter(|f| f.pts_ms != mv.full_pts) {
                        let bgra = f.bgra.as_ref().clone();
                        if let Some(pic) = image::RgbaImage::from_raw(f.width, f.height, bgra) {
                            let new = std::sync::Arc::new(RenderImage::new(vec![image::Frame::new(pic)]));
                            if let Some(old) = mv.full_img.replace(new) {
                                if mv.full_retired.len() < 8 {
                                    mv.full_retired.push(old);
                                }
                            }
                            mv.full_pts = f.pts_ms;
                            cx.notify();
                        }
                    }
                    true
                });
                if !matches!(alive, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(30)).await;
            }
        })
        .detach();
    }

    /// The preview clip's sound: the catalog song with the video's ISRC, played by the engine as a song.
    fn mv_preview_sound(&mut self, item: bad_apple_ampapi::pages::Item, isrc: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let song = cx
                .background_executor()
                .spawn(async move { crate::load::song_for_isrc(&isrc) })
                .await;
            let _ = this.update(cx, |app, cx| {
                let Some(mv) = app.mv.as_mut() else { return };
                mv.song = song.clone();
                if let Some(id) = song {
                    let mut it = item.clone();
                    it.id = id.clone();
                    it.kind = "songs".into();
                    it.catalog_id = Some(id);
                    it.play = None;
                    app.queue = vec![it.clone()];
                    app.queue_pos = 0;
                    app.start_track(&it, cx);
                    if let Some(mv) = app.mv.as_mut() {
                        mv.set_pos(0);
                    }
                }
            });
        })
        .detach();
    }

    /// One ticker follows the player: the engine's clock sets the picture's position, a finished clip stops, and the
    /// controls fade when the pointer rests.
    fn mv_ticker(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let alive = this.update(cx, |app, cx| app.mv_tick(cx));
                if !matches!(alive, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    pub(super) fn close_mv(&mut self, cx: &mut Context<Self>) {
        if let Some(mv) = self.mv.take() {
            if mv.full {
                cx.background_executor().spawn(async { crate::engine::mv_stop() }).detach();
            } else if self.now.as_ref().is_some_and(|n| n.playing) {
                self.toggle_play(cx);
            }
            cx.notify();
        }
    }

    /// False once the player is closed (the ticker ends).
    pub(super) fn mv_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let synced = self.mv.as_ref().and_then(|m| m.song.as_deref()).and_then(|s| {
            self.now
                .as_ref()
                .filter(|n| n.id == s && !n.loading)
                .map(|n| (n.live_pos(), n.playing))
        });
        let Some(mv) = self.mv.as_mut() else { return false };
        if let Some((pos, playing)) = synced {
            // Follow the engine's clock; a small difference is kept so the picture never jumps back and forth.
            if (pos - mv.pos()).abs() > 400 || playing != mv.playing {
                mv.base_ms = pos;
                mv.base_at = Instant::now();
            }
            mv.playing = playing;
        }
        let pos = mv.pos();
        if mv.playing && pos >= mv.duration {
            mv.playing = false;
            let end = mv.duration;
            mv.set_pos(end);
        }
        if let Some(v) = &mv.video {
            v.set(pos, mv.playing);
            let seq = v.seq();
            if seq != mv.seen {
                mv.seen = seq;
                cx.notify();
            }
        }
        // Redraw for the clock and the fade.
        if mv.playing || mv.moved_at.elapsed() < IDLE + Duration::from_millis(100) {
            cx.notify();
        }
        true
    }

    fn mv_toggle(&mut self, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_mut() else { return };
        if mv.full {
            let at_end = !mv.playing && mv.pos() >= mv.duration;
            let id = mv.info.id.clone();
            if at_end {
                // The video ended and the engine's session with it: start it again.
                if let Some((dev, user)) = crate::load::tokens() {
                    mv.full = false;
                    cx.spawn(async move |this, cx| {
                        let started = cx
                            .background_executor()
                            .spawn({
                                let id = id.clone();
                                async move { crate::engine::mv_start(&id, &crate::load::storefront(), &dev, &user, 720) }
                            })
                            .await;
                        let _ = this.update(cx, |app, cx| {
                            if let Ok(s) = started {
                                app.mv_go_full(&id, s.duration_ms, cx);
                            }
                        });
                    })
                    .detach();
                }
            } else {
                let pause = mv.playing;
                mv.base_ms = mv.pos();
                mv.base_at = Instant::now();
                mv.playing = !pause;
                cx.background_executor()
                    .spawn(async move {
                        if pause {
                            crate::engine::pause();
                        } else {
                            crate::engine::resume();
                        }
                    })
                    .detach();
            }
            cx.notify();
            return;
        }
        if !mv.playing && mv.pos() >= mv.duration {
            mv.set_pos(0);
            if mv.song.is_some() {
                self.seek_to(0, cx);
            }
        }
        let Some(mv) = self.mv.as_mut() else { return };
        let synced = mv
            .song
            .as_deref()
            .is_some_and(|s| self.now.as_ref().is_some_and(|n| n.id == s && !n.loading));
        if synced {
            self.toggle_play(cx);
        } else {
            let p = mv.pos();
            mv.base_ms = p;
            mv.base_at = Instant::now();
            mv.playing = !mv.playing;
        }
        cx.notify();
    }

    fn mv_seek(&mut self, ms: i64, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_mut() else { return };
        mv.set_pos(ms);
        let (at, engine) = (mv.pos(), mv.song.is_some());
        if mv.full {
            cx.background_executor().spawn(async move { crate::engine::seek(at) }).detach();
        } else if engine {
            self.seek_to(at, cx);
        }
        cx.notify();
    }

    /// A pointer position (window px) along the scrubber's or volume's track.
    pub(super) fn mv_pointer(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_mut() else { return };
        let (left, w) = mv.rect;
        let x = x / scale();
        match mv.drag {
            Some(Drag::Scrub) => {
                let (a, b) = (left + 65., left + w - 70.);
                let f = ((x - a) / (b - a).max(1.)).clamp(0., 1.);
                let d = self.mv.as_ref().map_or(PREVIEW_MS, |m| m.duration);
                self.mv_seek((f * d as f32) as i64, cx);
            }
            Some(Drag::Volume) => {
                let f = ((x - (left + 30.)) / 60.).clamp(0., 1.);
                self.volume = (f * 100.).round() as i64;
                self.muted = self.volume == 0;
                let v = self.volume;
                cx.notify();
                cx.background_executor()
                    .spawn(async move { crate::engine::set_volume(v) })
                    .detach();
            }
            None => {}
        }
    }

    /// The player, drawn over the whole window while a video is open.
    pub(super) fn mv_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let k = window.scale_factor();
        let s = scale();
        let (vw_all, vh_all) = (
            f32::from(window.viewport_size().width) / s,
            f32::from(window.viewport_size().height) / s,
        );
        let still = match &self.state {
            super::State::Ready(l) => l
                .page
                .sections
                .iter()
                .find(|x| x.id == "head")
                .and_then(|h| h.items.first())
                .and_then(|i| super::art(l, i, false)),
            _ => None,
        };
        let volume = if self.muted { 0 } else { self.volume };
        let mv = self.mv.as_mut()?;
        for old in std::mem::take(&mut mv.full_retired) {
            let _ = window.drop_image(old);
        }
        // The 16:9 picture, as wide as the window allows, centred.
        let w = vw_all.min(vh_all * 16. / 9.).floor();
        let h = (w * 9. / 16.).floor();
        let left = ((vw_all - w) / 2.).floor();
        let top = ((vh_all - h) / 2.).floor();
        mv.rect = (left, w);
        let frame = mv.full_img.clone().or_else(|| {
            mv.video.as_ref().and_then(|v| {
                v.want(w * s * k, h * s * k);
                for old in v.take_retired() {
                    let _ = window.drop_image(old);
                }
                v.frame()
            })
        });
        let shown = !mv.playing
            || mv.moved_at.elapsed() < IDLE
            || mv.drag.is_some();
        let pos = mv.pos();
        let duration = mv.duration;
        let frac = pos as f32 / duration.max(1) as f32;
        let playing = mv.playing;
        let title = format!("{} \u{b7} {}", mv.info.name, mv.info.artist);
        let pic = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(w))
            .h(px(h))
            .bg(rgb(0x000000));
        let pic = match (frame, still) {
            (Some(f), _) => pic.child(img(f).size_full().object_fit(ObjectFit::Fill)),
            (None, Some(p)) => pic.child(img(p).size_full().object_fit(ObjectFit::Cover)),
            _ => pic,
        };
        let fade = if shown { 1.0 } else { 0.0 };
        let track = |x: f32, y: f32, w: f32, f: f32, knob: f32, id: &'static str| {
            div()
                .id(id)
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(23.))
                .cursor_pointer()
                .child(
                    div()
                        .absolute()
                        .top(px(10.))
                        .left_0()
                        .w_full()
                        .h(px(3.))
                        .rounded_full()
                        .bg(white(0.3))
                        .child(div().h_full().w(px((w * f).max(0.))).rounded_full().bg(white(0.85))),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(11.5 - knob / 2.))
                        .left(px((w * f - knob / 2.).max(0.)))
                        .size(px(knob))
                        .rounded_full()
                        .bg(white(0.95)),
                )
        };
        let btn = |id: &'static str, name: &'static str, x: f32, cx: &mut Context<Self>| {
            div()
                .id(id)
                .absolute()
                .left(px(x))
                .top(px(0.))
                .size(px(22.))
                .cursor_pointer()
                .child(
                    svg()
                        .path(format!("icons/{name}.svg"))
                        .size(px(22.))
                        .text_color(white(0.9)),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |app, _, window, cx| {
                    match id {
                        "mv-back" => {
                            let p = app.mv.as_ref().map_or(0, |m| m.pos());
                            app.mv_seek(p - 10_000, cx);
                        }
                        "mv-fwd" => {
                            let p = app.mv.as_ref().map_or(0, |m| m.pos());
                            app.mv_seek(p + 10_000, cx);
                        }
                        "mv-play" => app.mv_toggle(cx),
                        _ => window.toggle_fullscreen(),
                    }
                    if let Some(m) = app.mv.as_mut() {
                        m.moved_at = Instant::now();
                    }
                }))
        };
        let play_name = if playing { "pause" } else { "play" };
        let footer = div()
            .absolute()
            .left(px(30.))
            .bottom(px(0.))
            .w(px(w - 60.))
            .h(px(55.))
            // the scrubber row
            .child(
                div()
                    .absolute()
                    .top(px(0.))
                    .left(px(0.))
                    .w(px(25.))
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .pt(px(4.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(white(0.8))
                    .child(clock_text(pos)),
            )
            .child(
                track(35., 0., w - 60. - 35. - 40., frac, 12., "mv-scrub").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, e: &MouseDownEvent, _, cx| {
                        if let Some(m) = app.mv.as_mut() {
                            m.drag = Some(Drag::Scrub);
                        }
                        app.mv_pointer(f32::from(e.position.x), cx);
                    }),
                ),
            )
            .child(
                div()
                    .absolute()
                    .top(px(0.))
                    .right(px(0.))
                    .w(px(30.))
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .pt(px(4.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(white(0.8))
                    .child(format!("-{}", clock_text(duration - pos))),
            )
            // the buttons row
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(34.))
                    .w_full()
                    .h(px(22.))
                    .child(track(0., -0.5, 60., volume as f32 / 100., 8., "mv-vol").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, e: &MouseDownEvent, _, cx| {
                            if let Some(m) = app.mv.as_mut() {
                                m.drag = Some(Drag::Volume);
                            }
                            app.mv_pointer(f32::from(e.position.x), cx);
                        }),
                    ))
                    .child(btn("mv-back", "back10", (w - 60.) / 2. - 48., cx))
                    .child(btn("mv-play", play_name, (w - 60.) / 2. - 11., cx))
                    .child(btn("mv-fwd", "fwd10", (w - 60.) / 2. + 26., cx))
                    .child(btn("mv-fs", "fs-enter", w - 60. - 22., cx)),
            );
        let scrim = div()
            .absolute()
            .left_0()
            .bottom_0()
            .w_full()
            .h(px(230.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0x00000000), 0.),
                linear_color_stop(rgba(0x000000a6), 1.),
            ));
        let info = div()
            .absolute()
            .left(px(30.))
            .bottom(px(134.))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(22.))
                    .text_size(px(17.))
                    .line_height(px(22.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(white(0.8))
                    .child("PREVIEW"),
            )
            .child(
                div()
                    .h(px(32.))
                    .text_size(px(26.))
                    .line_height(px(32.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(white(0.85))
                    .child(title),
            );
        let overlay = div()
            .absolute()
            .left_0()
            .top_0()
            .size_full()
            .opacity(fade)
            .child(scrim)
            .child(info)
            .child(footer);
        let pic = pic
            .id("mv-pic")
            .debug_selector(|| "mv-pic".into())
            .on_click(cx.listener(|app, _, _, cx| app.mv_toggle(cx)))
            .child(overlay);
        let close = div()
            .id("mv-close")
            .debug_selector(|| "mv-close".into())
            .absolute()
            .left(px(19.))
            .top(px(19.))
            .size(px(22.))
            .rounded_full()
            .bg(white(0.85))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .opacity(fade)
            .child(svg().path("icons/xmark.svg").size(px(14.)).text_color(rgba(0x000000cc)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|app, _, _, cx| app.close_mv(cx)));
        Some(
            div()
                .id("mv-layer")
            .debug_selector(|| "mv-layer".into())
                .absolute()
                .left_0()
                .top_0()
                .size_full()
                .bg(rgb(0x000000))
                .occlude()
                .child(pic)
                .child(close)
                .on_mouse_move(cx.listener(|app, e: &MouseMoveEvent, _, cx| {
                    if let Some(m) = app.mv.as_mut() {
                        m.moved_at = Instant::now();
                    }
                    if e.pressed_button == Some(MouseButton::Left) {
                        app.mv_pointer(f32::from(e.position.x), cx);
                    }
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|app, _, _, _| {
                        if let Some(m) = app.mv.as_mut() {
                            m.drag = None;
                        }
                    }),
                ),
        )
    }

    /// The page of one music video: the video card and the title beside it, then the shelves.
    pub(super) fn mv_body(&mut self, l: &Loaded, cx: &mut Context<Self>) -> Div {
        let Source::MusicVideo(id, _) = &self.source else {
            return div();
        };
        let info = crate::mv::info(id);
        let head = l
            .page
            .sections
            .iter()
            .find(|s| s.id == "head")
            .and_then(|s| s.items.first())
            .cloned();
        let mut col = div().flex().flex_col().w_full().gap(px(26.)).pt(px(24.));
        if let (Some(info), Some(item)) = (info, head) {
            let glow = item
                .artwork
                .as_ref()
                .and_then(|a| a.bg_color.as_deref())
                .and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
                .unwrap_or(0x3a3a3c);
            let mut tint = rgba((glow << 8) | 0xff);
            tint.a = 0.3;
            let still = super::art(l, &item, false);
            let card = div()
                .id("mv-card")
            .debug_selector(|| "mv-card".into())
                .group("mv-card")
                .relative()
                .w(px(402.))
                .h(px(226.))
                .flex_none()
                .cursor_pointer()
                .child(
                    // the glow behind the card (the web draws a blurred copy of the picture at 30 %)
                    div()
                        .absolute()
                        .left(px(24.))
                        .top(px(27.))
                        .w(px(353.))
                        .h(px(199.))
                        .rounded(px(7.))
                        .bg(tint)
                        .shadow(vec![BoxShadow {
                            color: tint.into(),
                            offset: point(px(0.), px(8.)),
                            blur_radius: px(34.),
                            spread_radius: px(0.),
                            inset: false,
                        }]),
                )
                .child(
                    div()
                        .relative()
                        .size_full()
                        .rounded(px(7.))
                        .overflow_hidden()
                        .bg(rgb(0x1d1d1f))
                        .shadow(vec![BoxShadow {
                            color: rgba(0x0000004d).into(),
                            offset: point(px(0.), px(10.)),
                            blur_radius: px(20.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        .children(still.map(|p| img(p).size_full().object_fit(ObjectFit::Cover)))
                        .child(
                            div()
                                .absolute()
                                .size_full()
                                .opacity(0.)
                                .group_hover("mv-card", |s| s.opacity(1.))
                                .bg(rgba(0x3333334d))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .size(px(34.))
                                        .rounded_full()
                                        .bg(rgba(0x28282880))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(svg().path("icons/play.svg").size(px(14.)).text_color(white(0.95))),
                                ),
                        ),
                );
            let (open_info, open_item) = (info.clone(), item.clone());
            let card = card.on_click(cx.listener(move |app, _, _, cx| {
                app.open_mv(open_info.clone(), Some(open_item.clone()), cx);
            }));
            let artist = info.artist.clone();
            let text = div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .h(px(34.))
                        .text_size(px(26.))
                        .line_height(px(34.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(white(0.92))
                        .child(info.name.clone()),
                )
                .child(
                    div()
                        .id("mv-artist")
                        .h(px(32.))
                        .text_size(px(26.))
                        .line_height(px(32.))
                        .text_color(rgb(0xffffff))
                        .cursor_pointer()
                        .child(info.artist.clone())
                        .on_click(cx.listener(move |app, _, _, cx| app.open(Source::Search(artist.clone()), cx))),
                )
                .child(
                    div()
                        .mt(px(3.))
                        .h(px(14.))
                        .text_size(px(11.))
                        .line_height(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(white(0.64))
                        .child(info.meta()),
                );
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .pb(px(6.))
                    .child(card)
                    .child(text),
            );
        }
        for (i, sec) in l.page.sections.iter().enumerate().filter(|(_, s)| s.id != "head") {
            col = col.child(super::figma::shelf(self, l, i, sec, cx));
        }
        col
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, MvInfo, MvState, PREVIEW_MS};

    fn state(duration: i64, playing: bool) -> MvState {
        MvState {
            info: MvInfo::default(),
            video: None,
            playing,
            base_ms: 0,
            base_at: Instant::now(),
            moved_at: Instant::now(),
            drag: None,
            song: None,
            seen: 0,
            rect: (0., 0.),
            full: true,
            duration,
            full_img: None,
            full_pts: -1,
            full_retired: Vec::new(),
        }
    }

    #[test]
    fn the_position_is_held_inside_the_videos_own_length() {
        let mut m = state(212_000, false);
        m.set_pos(500_000);
        assert_eq!(m.pos(), 212_000, "a full video's end, not the preview's");
        m.set_pos(-30);
        assert_eq!(m.pos(), 0);
        let mut p = state(PREVIEW_MS, false);
        p.set_pos(212_000);
        assert_eq!(p.pos(), PREVIEW_MS);
    }

    #[test]
    fn a_paused_position_stands_still_and_a_playing_one_advances_to_the_end_at_most() {
        let mut m = state(10_000, false);
        m.set_pos(4_000);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(m.pos(), 4_000);
        m.playing = true;
        m.base_ms = 9_999;
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(m.pos(), 10_000, "never past the end");
    }
}

#[cfg(test)]
mod app_tests {
    use super::{Drag, Duration, Instant, MvInfo};
    use crate::engine::fake;
    use crate::load::nettest::{self, json};
    use crate::view::render_tests::{item, open};
    use gpui::{TestAppContext, px, size};

    fn info() -> MvInfo {
        MvInfo {
            id: "mv1".into(),
            name: "Video".into(),
            artist: "Ann".into(),
            genre: "Pop".into(),
            year: "2020".into(),
            isrc: "US1".into(),
            duration_ms: 200_000,
            preview: Some("https://video.example/p.mp4".into()),
        }
    }

    fn mv_tests_body(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _n = nettest::start(true, |_, p| {
            if p.contains("/songs") {
                json(r#"{"data":[{"id":"777"}]}"#)
            } else {
                crate::load::net_tests::rich("GET", p)
            }
        });
        let _e = fake::install(|m, p, _| match (m, p) {
            ("GET", "/api/v1/vlc/time") => Some((200, r#"{"state":"playing","posMs":3000,"lengthMs":30000}"#.into())),
            _ => Some((200, "{}".into())),
        });
        let (app, cx) = open(cx);
        cx.simulate_resize(size(px(1200.), px(800.)));
        // Signed in, the video is asked of the engine (none in tests), so the preview's sound plays as a song.
        app.update_in(cx, |a, _, cx| a.open_mv(info(), Some(item("music-videos", 1)), cx));
        for _ in 0..6 {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
        }
        app.read_with(cx, |a, _| assert!(a.mv.is_some()));
        // The controls, the scrubber and the volume answer the pointer.
        for tag in ["mv-play", "mv-back", "mv-fwd", "mv-fs", "mv-scrub", "mv-vol", "mv-pic"] {
            if let Some(b) = cx.debug_bounds(tag) {
                cx.simulate_click(b.center(), gpui::Modifiers::none());
                cx.run_until_parked();
            }
        }
        app.update_in(cx, |a, _, cx| {
            let m = a.mv.as_mut().unwrap();
            m.rect = (100., 800.);
            m.drag = Some(Drag::Scrub);
            a.mv_pointer(500., cx);
            a.mv.as_mut().unwrap().drag = Some(Drag::Volume);
            a.mv_pointer(300., cx);
            a.mv.as_mut().unwrap().drag = None;
            a.mv_pointer(300., cx);
            // Toggle, seek and the end of the clip.
            a.mv_toggle(cx);
            a.mv_toggle(cx);
            a.mv_seek(10_000, cx);
            let m = a.mv.as_mut().unwrap();
            m.playing = true;
            m.set_pos(m.duration);
            m.base_at = Instant::now() - Duration::from_secs(1);
            assert!(a.mv_tick(cx));
            a.mv_toggle(cx);
        });
        cx.run_until_parked();
        // The whole video through the engine: its clock drives the position; a toggle pauses, and at the end restarts.
        app.update_in(cx, |a, _, cx| {
            a.mv_go_full("other", 10, cx);
            a.mv_go_full("mv1", 50_000, cx);
        });
        for _ in 0..4 {
            cx.executor().advance_clock(Duration::from_millis(60));
            cx.run_until_parked();
        }
        app.update_in(cx, |a, _, cx| {
            assert!(a.mv.as_ref().unwrap().full);
            a.mv_toggle(cx);
            a.mv_toggle(cx);
            a.mv_seek(20_000, cx);
            let m = a.mv.as_mut().unwrap();
            m.playing = false;
            m.set_pos(m.duration);
            a.mv_toggle(cx);
        });
        cx.run_until_parked();
        // Closing it, then ticking a closed player ends the ticker.
        app.update_in(cx, |a, _, cx| {
            a.mv_go_full("mv1", 0, cx);
            a.close_mv(cx);
            assert!(!a.mv_tick(cx));
            a.mv_go_full("mv1", 1, cx);
            // Without an item the player only opens; with reduced motion no clip starts.
            crate::prefs::set("reduce_motion", serde_json::Value::Bool(true));
            a.open_mv(info(), None, cx);
            a.close_mv(cx);
        });
        crate::prefs::remove("reduce_motion");
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_music_video_player_opens_plays_seeks_and_closes(cx: &mut TestAppContext) {
        mv_tests_body(cx);
    }

    fn signed_out_body(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _n = nettest::start(false, |_, p| crate::load::net_tests::rich("GET", p));
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, cx| {
            a.open_mv(info(), Some(item("music-videos", 2)), cx);
            a.mv_toggle(cx);
            a.mv_toggle(cx);
            a.mv_seek(5_000, cx);
            a.close_mv(cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_player_signed_out_keeps_the_clip_alone(cx: &mut TestAppContext) {
        signed_out_body(cx);
    }
}
