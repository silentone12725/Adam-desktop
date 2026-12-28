//! The music-video page and its player, laid out from measurements of the web player: a 402 x 226 video card beside
//! the title block, and a player that fills the window (black, over the sidebar and the top bar) with the 16:9 picture
//! centred and its controls drawn over the bottom of the picture, fading out when the pointer rests.

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::*;

use super::App;
use crate::load::{Loaded, Source};
use crate::mv::{MvInfo, clock_text};
use crate::theme::px;
use crate::theme::scale;

/// How long the controls stay after the pointer last moved.
const IDLE: Duration = Duration::from_millis(2800);

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Drag {
    Scrub,
    Volume,
}

/// What it takes to open a video: the session's tokens, or nothing for a file from disk.
fn mv_tokens(id: &str) -> Option<(String, String)> {
    if crate::local::path_of(id).is_some() {
        return Some(Default::default());
    }
    crate::load::tokens()
}

pub(crate) struct MvState {
    pub info: MvInfo,
    pub(super) playing: bool,
    base_ms: i64,
    base_at: Instant,
    pub(super) moved_at: Instant,
    /// A scrub position not yet sent to the engine, and when the last one was (a drag sends at most one seek per
    /// quarter second; every seek restarts the video stream).
    scrub_pending: Option<i64>,
    scrub_sent: Instant,
    pub(super) drag: Option<Drag>,
    /// The picture's left edge and width on screen (design px), for pointer maths.
    pub(super) rect: (f32, f32),
    /// The video plays through the engine (sound and picture); false until the engine has opened it.
    pub(super) full: bool,
    /// The length of the video.
    pub(super) duration: i64,
    /// The newest picture from the engine and the pictures it replaced (dropped on the next draw).
    pub(super) full_img: Option<std::sync::Arc<RenderImage>>,
    pub(super) full_retired: Vec<std::sync::Arc<RenderImage>>,
    /// The engine has played this video (its clock said playing at least once), and has now said it ended.
    seen_playing: bool,
    ended: bool,
    /// The player's generation when the video opened: a different one later means a song has started since.
    pub(super) gen0: usize,
    /// The quality menu is open.
    pub(super) menu: bool,
    /// Which of the menu's own menus is open (a video from disk).
    pub(super) sub: Option<&'static str>,
    /// The video plays in its own small window, that window, and what it was last told.
    pub(super) popped: bool,
    /// The main window closes once the little one is up (opened from the mini-player button).
    pub(super) hide_main: bool,
    pub(super) pip: Option<gpui::WindowHandle<super::pip::PipPlayer>>,
    pub(super) pip_sent: Option<super::pip::PipState>,
    /// The picture heights the video is offered in (empty: not known).
    heights: Vec<i32>,
    /// The engine holds the sound until there is picture to show.
    waiting: bool,
    /// The video is being restarted at another quality: the clock of the session it replaces says nothing about the end.
    hold: bool,
    /// Tracks and subtitles of a video from disk, once they are read.
    pub(super) extras: Option<super::mv_local::Extras>,
    /// The closed caption channels the video has shown.
    pub(super) captions: Vec<u8>,
}

/// The tallest picture to play, from Settings or the player's menu: 1080, 720 or 480.
pub(crate) fn mv_quality() -> i32 {
    crate::prefs::get_f64("mv_quality")
        .map_or(1080, |v| v as i32)
        .clamp(360, 2160)
}

const QUALITIES: [(&str, i32); 3] = [("1080p", 1080), ("720p", 720), ("480p", 480)];

/// The choices for a video offered at `heights`, tallest first, as the web-view app lists them: only those that change
/// the picture. All of them while the heights are not known.
fn qualities(heights: &[i32]) -> Vec<(String, i32)> {
    let best = |cap: i32| heights.iter().copied().filter(|h| *h <= cap).max().unwrap_or(0);
    let out: Vec<(String, i32)> = QUALITIES
        .iter()
        .enumerate()
        .filter(|(i, (_, cap))| best(*cap) > QUALITIES.get(i + 1).map_or(0, |below| best(below.1)))
        // A video smaller than the smallest choice says what it is.
        .map(|(_, &(name, cap))| {
            let h = best(cap);
            (if h < 480 { format!("{h}p") } else { name.to_owned() }, cap)
        })
        .collect();
    if out.is_empty() {
        return QUALITIES.iter().map(|&(name, cap)| (name.to_owned(), cap)).collect();
    }
    out
}

/// The choice in effect: the tallest the video has within the chosen limit.
fn current_quality(options: &[(String, i32)], limit: i32) -> (String, i32) {
    options
        .iter()
        .find(|o| o.1 <= limit)
        .or(options.last())
        .cloned()
        .unwrap_or_else(|| ("1080p".to_owned(), 1080))
}

/// Electron's loading spinner: a faint ring with a white arc going round once in three quarters of a second.
pub(super) fn spinner(x: f32, y: f32) -> Div {
    let part = |name: &'static str, colour| {
        svg()
            .path(name)
            .absolute()
            .left_0()
            .top_0()
            .size(px(44.))
            .text_color(colour)
    };
    div()
        .debug_selector(|| "mv-spinner".into())
        .absolute()
        .left(px(x))
        .top(px(y))
        .size(px(44.))
        .child(part("icons/spinner-ring.svg", white(0.2)))
        .child(part("icons/spinner-arc.svg", white(1.0)).with_animation(
            "mv-spin",
            Animation::new(Duration::from_millis(750)).repeat(),
            |s, t| s.with_transformation(gpui::Transformation::rotate(gpui::percentage(t))),
        ))
}

impl MvState {
    pub(super) fn pos(&self) -> i64 {
        let p = if self.playing {
            self.base_ms + self.base_at.elapsed().as_millis() as i64 * crate::engine::playback_rate() / 100
        } else {
            self.base_ms
        };
        p.clamp(0, self.duration)
    }

    pub(super) fn pip_state(&self) -> super::pip::PipState {
        super::pip::PipState {
            playing: self.playing,
            loading: !self.full || self.waiting,
            // Whole quarter seconds: the little window is not redrawn for less.
            pos_ms: self.pos() / 250 * 250,
            len_ms: self.duration,
            subtitle: super::mv_local::on_screen(self.extras.as_ref(), self.pos()),
        }
    }

    pub(super) fn set_pos(&mut self, ms: i64) {
        self.base_ms = ms.clamp(0, self.duration);
        self.base_at = Instant::now();
    }
}

/// Where the player's controls go in a `w` x `h` window showing a picture of `size`: the picture's left edge, the black
/// under it and its width. The whole window before the first picture, or when the picture is too narrow for them.
fn controls_rect(w: f32, h: f32, size: Option<(f32, f32)>) -> (f32, f32, f32) {
    let Some((fw, fh)) = size.filter(|s| s.0 > 0. && s.1 > 0.) else { return (0., 0., w) };
    let k = (w / fw).min(h / fh);
    let (pw, ph) = (fw * k, fh * k);
    if pw < w.min(420.) {
        return (0., 0., w);
    }
    ((w - pw) / 2., (h - ph) / 2., pw)
}

/// What `ADAM_MV_STATS` prints once a second while a video plays, to tell where choppiness comes from: pictures shown,
/// the longest wait between two, the video time between them (a picture skipped shows as a long step), the biggest step
/// of the sound's clock, the longest turn of the loop (a stall of the app) and whether it waited for the download.
struct FrameStats {
    since: Instant,
    turn: Instant,
    frame_at: Instant,
    pts: Option<i64>,
    clock: Option<i64>,
    shown: u32,
    gap_ms: u128,
    pts_step: i64,
    clock_step: i64,
    turn_ms: u128,
    /// The longest wait for the picture and the clock (off the UI thread), and for the app to take them.
    fetch_ms: u128,
    apply_ms: u128,
    waited: bool,
}

impl FrameStats {
    fn new() -> FrameStats {
        let now = Instant::now();
        FrameStats {
            since: now,
            turn: now,
            frame_at: now,
            pts: None,
            clock: None,
            shown: 0,
            gap_ms: 0,
            pts_step: 0,
            clock_step: 0,
            turn_ms: 0,
            fetch_ms: 0,
            apply_ms: 0,
            waited: false,
        }
    }

    /// One turn of the frame loop; a line when a second has passed.
    fn note(&mut self, now: Instant, pts: Option<i64>, clock: Option<i64>, waiting: bool) -> Option<String> {
        self.turn_ms = self.turn_ms.max((now - self.turn).as_millis());
        self.turn = now;
        self.waited |= waiting;
        if let Some(c) = clock {
            if let Some(last) = self.clock {
                self.clock_step = self.clock_step.max(c - last);
            }
            self.clock = Some(c);
        }
        if let Some(p) = pts {
            self.gap_ms = self.gap_ms.max((now - self.frame_at).as_millis());
            self.frame_at = now;
            if let Some(last) = self.pts {
                self.pts_step = self.pts_step.max(p - last);
            }
            self.pts = Some(p);
            self.shown += 1;
        }
        if now - self.since < Duration::from_secs(1) {
            return None;
        }
        let line = format!(
            "[mv] frames={} max_gap={}ms max_pts_step={}ms max_clock_step={}ms max_turn={}ms max_fetch={}ms max_apply={}ms waited={}",
            self.shown, self.gap_ms, self.pts_step, self.clock_step, self.turn_ms, self.fetch_ms, self.apply_ms,
            self.waited
        );
        *self = FrameStats { since: now, turn: now, frame_at: self.frame_at, pts: self.pts, clock: self.clock, ..FrameStats::new() };
        Some(line)
    }
}

/// The head of a video's page: its picture and, beside it in a wide window or under it in a compact one, the title.
pub(super) const HEAD_CARD: (f32, f32) = (402., 226.);
pub(super) const HEAD_TEXT: f32 = 240.;
pub(super) const HEAD_GAP: f32 = 20.;
/// The picture's width in the web player's widest layout.
const HEAD_CARD_MAX: f32 = 724.;

/// The picture's size for `content` px of page: a little under half of it beside the title, all of it when stacked.
pub(super) fn head_card(content: f32) -> (f32, f32) {
    let w = if head_is_wide(content) {
        (content * 0.47).clamp(HEAD_CARD.0, HEAD_CARD_MAX)
    } else {
        content.min(HEAD_CARD_MAX)
    };
    (w.round(), (w * HEAD_CARD.1 / HEAD_CARD.0).round())
}

/// Whether `content` px are enough for the picture and the title side by side.
pub(super) fn head_is_wide(content: f32) -> bool {
    content >= HEAD_CARD.0 + HEAD_GAP + HEAD_TEXT
}

impl App {
    /// Opens the player for `info` and has the engine play the video.
    pub(super) fn open_mv(&mut self, info: MvInfo, cx: &mut Context<Self>) {
        let duration_ms = info.duration_ms.max(1);
        self.mv = Some(MvState {
            info,
            playing: false,
            base_ms: 0,
            base_at: Instant::now(),
            moved_at: Instant::now(),
            scrub_pending: None,
            scrub_sent: Instant::now() - std::time::Duration::from_secs(1),
            drag: None,
            rect: (0., 0.),
            full: false,
            duration: duration_ms,
            full_img: None,
            full_retired: Vec::new(),
            seen_playing: false,
            ended: false,
            gen0: self.play_gen,
            menu: false,
            sub: None,
            popped: false,
            hide_main: false,
            pip: None,
            pip_sent: None,
            heights: Vec::new(),
            hold: false,
            extras: None,
            captions: Vec::new(),
            waiting: true,
        });
        cx.notify();
        self.mv_serial += 1;
        let serial = self.mv_serial;
        let id = self.mv.as_ref().map(|m| m.info.id.clone()).unwrap_or_default();
        // The whole video plays through the engine, sound and picture. Without a session, or when the engine cannot
        // open it, the player closes: there is no preview clip to fall back to.
        if let Some((dev, user)) = mv_tokens(&id) {
            cx.spawn(async move |this, cx| {
                let started = cx
                    .background_executor()
                    .spawn({
                        let id = id.clone();
                        async move { crate::mv::MvInfo::start(&id, &dev, &user, mv_quality()) }
                    })
                    .await;
                let _ = this.update(cx, |app, cx| match started {
                    // Another player has been opened since: this answer is not about it.
                    _ if app.mv.is_some() && app.mv_serial != serial => {}
                    Ok(started) => {
                        app.mv_offers(&id, started.heights);
                        app.mv_go_full(&id, started.duration_ms, cx);
                    }
                    Err(e) => {
                        app.close_mv(cx);
                        if crate::local::path_of(&id).is_some() {
                            app.show_toast(e.to_string(), cx);
                        }
                    }
                });
            })
            .detach();
        } else {
            self.close_mv(cx);
            return;
        }
        self.mv_ticker(cx);
    }

    fn mv_offers(&mut self, id: &str, heights: Vec<i32>) {
        if let Some(mv) = self.mv.as_mut().filter(|m| m.info.id == id) {
            mv.heights = heights;
        }
    }

    /// The video is playing in the engine: follow its clock and take its pictures.
    fn mv_go_full(&mut self, id: &str, duration_ms: i64, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_mut().filter(|m| m.info.id == id) else {
            // The page was closed meanwhile.
            cx.background_executor()
                .spawn(async { crate::engine::mv_stop() })
                .detach();
            return;
        };
        mv.full = true;
        mv.playing = true;
        mv.duration = if duration_ms > 0 {
            duration_ms
        } else {
            mv.info.duration_ms.max(1)
        };
        mv.set_pos(0);
        let id = id.to_owned();
        self.mv_load_extras(&id, cx);
        cx.spawn(async move |this, cx| {
            // The picture on screen, by identity: a decoder opened again at the same place gives the same time with
            // other pixels. A weak handle keeps its address from being reused without keeping its pixels.
            let mut last = std::sync::Weak::<Vec<u8>>::new();
            let mut stats = std::env::var_os("ADAM_MV_STATS").map(|_| FrameStats::new());
            loop {
                // A new picture is turned into an image here, off the UI thread.
                let asked = Instant::now();
                let shown = last.clone();
                let (frame, clock, waiting) = cx
                    .background_executor()
                    .spawn(async move {
                        // One reading of the clock serves both the picture and the position.
                        let clock = crate::engine::clock();
                        let frame = clock
                            .as_ref()
                            .and_then(|c| crate::engine::mv_frame(c.pos_ms))
                            .filter(|f| !std::ptr::eq(std::sync::Arc::as_ptr(&f.bgra), shown.as_ptr()))
                            .and_then(|f| {
                                let shown = std::sync::Arc::downgrade(&f.bgra);
                                let pic = image::RgbaImage::from_raw(f.width, f.height, f.bgra.as_ref().clone())?;
                                let image = RenderImage::new(vec![image::Frame::new(pic)]);
                                Some((f.pts_ms, std::sync::Arc::new(image), shown))
                            });
                        (frame, clock, crate::engine::mv_waiting())
                    })
                    .await;
                if let Some(s) = stats.as_mut() {
                    s.fetch_ms = s.fetch_ms.max(asked.elapsed().as_millis());
                }
                if let Some(line) = stats.as_mut().and_then(|s| {
                    s.note(Instant::now(), frame.as_ref().map(|f| f.0), clock.as_ref().map(|c| c.pos_ms), waiting)
                }) {
                    eprintln!("{line}");
                }
                if let Some((_, _, shown)) = &frame {
                    last = shown.clone();
                }
                let applying = Instant::now();
                let playing = clock.as_ref().is_none_or(|c| c.playing);
                let alive = this.update(cx, |app, cx| {
                    let Some(mv) = app.mv.as_mut().filter(|m| m.full && m.info.id == id) else {
                        return false;
                    };
                    if let Some(c) = clock {
                        if (c.pos_ms - mv.pos()).abs() > 400 || c.playing != mv.playing {
                            mv.base_ms = c.pos_ms.clamp(0, mv.duration);
                            mv.base_at = Instant::now();
                        }
                        if c.playing && !c.ended {
                            mv.seen_playing = true;
                        }
                        // An `ended` clock left over from the song before does not count: the video has to have played.
                        if c.ended && mv.seen_playing && !mv.hold {
                            mv.ended = true;
                        }
                        mv.playing = c.playing && !c.ended;
                    }
                    if mv.waiting != waiting {
                        mv.waiting = waiting;
                        cx.notify();
                    }
                    let popped = mv.popped;
                    if let Some((_, new, _)) = frame {
                        if let Some(old) = mv.full_img.replace(new.clone()) {
                            if !popped && mv.full_retired.len() < 8 {
                                mv.full_retired.push(old);
                            }
                        }
                        if popped {
                            app.pip_push(Some(new), cx);
                        } else {
                            cx.notify();
                        }
                    }
                    true
                });
                if let Some(s) = stats.as_mut() {
                    s.apply_ms = s.apply_ms.max(applying.elapsed().as_millis());
                }
                if !matches!(alive, Ok(true)) {
                    return;
                }
                // Short, so a frame is shown within a few milliseconds of its time; a paused picture changes only when
                // it is moved.
                cx.background_executor().timer(Duration::from_millis(if playing { 8 } else { 33 })).await;
            }
        })
        .detach();
    }

    /// One ticker follows the player: the engine's clock sets the picture's position, a finished clip stops, and the
    /// controls fade when the pointer rests.
    fn mv_ticker(&mut self, cx: &mut Context<Self>) {
        let serial = self.mv_serial;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                // One ticker a player: the one before goes when another takes its place.
                let alive = this.update(cx, |app, cx| app.mv_serial == serial && app.mv_tick(cx));
                if !matches!(alive, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    pub(super) fn close_mv(&mut self, cx: &mut Context<Self>) {
        if let Some(mv) = self.mv.take() {
            if let Some(h) = mv.pip {
                super::pip::close_window(h, cx);
            }
            if mv.popped {
                if let Some(n) = self.now.as_mut().filter(|n| n.id == mv.info.id) {
                    n.playing = false;
                }
                if self.desk_window_hidden() {
                    self.show_main(cx);
                }
            }
            if mv.full {
                cx.background_executor()
                    .spawn(async { crate::engine::mv_stop() })
                    .detach();
            }
            // The page's banner stopped while it was covered.
            if let super::State::Ready(l) = &self.state {
                let l = l.clone();
                self.start_motion(&l, cx);
            }
            cx.notify();
        }
    }

    /// False once the player is closed (the ticker ends).
    pub(super) fn mv_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(mv) = self.mv.as_mut() else { return false };
        let pos = mv.pos();
        if mv.full && (mv.ended || (mv.playing && pos >= mv.duration)) {
            self.mv_finished(cx);
            return false;
        }
        if mv.playing && pos >= mv.duration {
            mv.playing = false;
            let end = mv.duration;
            mv.set_pos(end);
        }
        // The player bar and the desktop's controls follow, redrawn once a second.
        if mv.full
            && let Some(n) = self.now.as_mut().filter(|n| n.id == mv.info.id)
        {
            let state = mv.pip_state();
            let changed = n.playing != state.playing || n.pos_ms / 1000 != state.pos_ms / 1000;
            n.playing = state.playing;
            n.pos_ms = state.pos_ms;
            n.len_ms = state.len_ms;
            n.pos_at = Instant::now();
            n.loading = false;
            if changed {
                cx.notify();
            }
        }
        if mv.popped {
            self.pip_push(None, cx);
            return true;
        }
        // Redraw for the clock and the fade.
        if mv.playing || mv.moved_at.elapsed() < IDLE + Duration::from_millis(100) {
            cx.notify();
        }
        true
    }

    /// The video played to its end. A song waiting in the queue plays next; with nothing after it the player closes and
    /// the video stays in the player bar (stopped), as a song that ended would.
    fn mv_finished(&mut self, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_ref() else { return };
        let (info, gen0) = (mv.info.clone(), mv.gen0);
        self.close_mv(cx);
        // A song already started on its own (the player bar saw the engine finish first): leave it playing.
        if self.play_gen != gen0 {
            return;
        }
        // Repeat-one plays the video again when it is the queue's entry; else whatever follows.
        let again = self.repeat == 2 && self.queue.get(self.queue_pos).and_then(super::queue_rules::video_of).is_some_and(|v| v.0 == info.id);
        if again || self.has_next() {
            self.on_ended(cx);
            return;
        }
        // The bar's poll loop belongs to the song before the video; end it and show the video instead.
        self.play_gen += 1;
        self.now = Some(super::Now {
            id: info.id,
            name: info.name,
            subtitle: info.artist,
            art: None,
            playing: false,
            pos_ms: 0,
            seeking: None,
            pos_at: Instant::now(),
            len_ms: info.duration_ms,
            loading: false,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn mv_toggle(&mut self, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_mut() else { return };
        if mv.full {
            let at_end = !mv.playing && mv.pos() >= mv.duration;
            let id = mv.info.id.clone();
            if at_end {
                // The video ended and the engine's session with it: start it again.
                if let Some((dev, user)) = mv_tokens(&id) {
                    mv.full = false;
                    cx.spawn(async move |this, cx| {
                        let started = cx
                            .background_executor()
                            .spawn({
                                let id = id.clone();
                                async move { crate::mv::MvInfo::start(&id, &dev, &user, mv_quality()) }
                            })
                            .await;
                        let _ = this.update(cx, |app, cx| {
                            if let Ok(s) = started {
                                app.mv_offers(&id, s.heights);
                                app.mv_go_full(&id, s.duration_ms, cx);
                            }
                        });
                    })
                    .detach();
                }
            } else {
                // Waiting for the picture counts as playing: the button then pauses.
                let pause = mv.playing || mv.waiting;
                mv.waiting = false;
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
        // Not started yet (the engine is still opening the video): nothing to pause or resume.
    }

    /// Plays the video again at the quality just chosen, from where it was.
    pub(super) fn mv_requality(&mut self, height: i32, cx: &mut Context<Self>) {
        crate::prefs::set("mv_quality", serde_json::json!(height));
        let Some(mv) = self.mv.as_mut() else { return };
        mv.menu = false;
        let (id, at) = (mv.info.id.clone(), mv.pos());
        mv.hold = mv.full;
        if !mv.full {
            cx.notify();
            return;
        }
        let Some((dev, user)) = mv_tokens(&id) else {
            mv.hold = false;
            return;
        };
        let serial = self.mv_serial;
        cx.spawn(async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn({
                    let id = id.clone();
                    async move {
                        let r = crate::mv::MvInfo::start(&id, &dev, &user, height);
                        if r.is_ok() {
                            let _ = crate::engine::seek(at);
                        }
                        r
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                // The player was closed while the video reopened: it must not play on with nothing showing it.
                if app.mv.is_none() {
                    if started.is_ok() {
                        cx.background_executor().spawn(async { crate::engine::mv_stop() }).detach();
                    }
                // Another player has been opened since: this answer is not about it.
                } else if app.mv_serial != serial {
                } else if started.is_err() {
                    app.close_mv(cx);
                } else if let Some(mv) = app.mv.as_mut() {
                    mv.hold = false;
                    // The session it replaced stopped with an "ended" clock: that is not this video ending.
                    mv.ended = false;
                    mv.seen_playing = false;
                    mv.playing = true;
                    mv.set_pos(at);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn mv_seek(&mut self, ms: i64, cx: &mut Context<Self>) {
        let Some(mv) = self.mv.as_mut() else { return };
        mv.scrub_pending = None;
        mv.scrub_sent = Instant::now();
        mv.set_pos(ms);
        let at = mv.pos();
        if mv.full {
            cx.background_executor()
                .spawn(async move { crate::engine::seek(at) })
                .detach();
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
                let d = self.mv.as_ref().map_or(1, |m| m.duration);
                let ms = (f * d as f32) as i64;
                let quiet = self
                    .mv
                    .as_ref()
                    .is_some_and(|m| m.scrub_sent.elapsed() >= std::time::Duration::from_millis(250));
                if quiet {
                    self.mv_seek(ms, cx);
                } else if let Some(m) = self.mv.as_mut() {
                    m.set_pos(ms);
                    m.scrub_pending = Some(ms);
                    cx.notify();
                }
            }
            Some(Drag::Volume) => {
                let f = ((x - (left + 30.)) / 60.).clamp(0., 1.);
                self.volume = (f * 100.).round() as i64;
                self.muted = self.volume == 0;
                self.send_volume(cx);
                cx.notify();
            }
            None => {}
        }
    }

    /// The player, drawn over the whole window while a video is open.
    pub(super) fn mv_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let s = scale();
        let (vw_all, vh_all) = (
            f32::from(window.viewport_size().width) / s,
            f32::from(window.viewport_size().height) / s,
        );
        let volume = if self.muted { 0 } else { self.volume };
        let mv = self.mv.as_mut().filter(|m| !m.popped)?;
        for old in std::mem::take(&mut mv.full_retired) {
            let _ = window.drop_image(old);
        }
        // The picture has the whole window and keeps its own shape inside it, so the bars are only ever where that shape
        // and the window's differ; the controls line up with the picture, as on the web.
        let (w_all, h) = (vw_all, vh_all);
        let frame = mv.full_img.clone();
        let size = frame.as_ref().map(|f| {
            let s = f.size(0);
            (i32::from(s.width) as f32, i32::from(s.height) as f32)
        });
        let (left, under, w) = controls_rect(w_all, h, size);
        mv.rect = (left, w);
        let shown = (!mv.playing && !mv.waiting) || mv.moved_at.elapsed() < IDLE || mv.drag.is_some();
        let loading = !mv.full || mv.waiting || frame.is_none();
        let pos = mv.pos();
        let duration = mv.duration;
        let frac = pos as f32 / duration.max(1) as f32;
        let playing = mv.playing;
        // Captions are found as the video arrives.
        let channels = crate::engine::mv_caption_channels();
        if channels.len() > mv.captions.len() {
            mv.captions = channels;
        }
        let menu_open = mv.menu;
        // A plain uploaded file lists no heights; a picture under the limit is all it has.
        let offered = match (&mv.heights[..], &mv.full_img) {
            ([], Some(img)) if img.size(0).height.0 < mv_quality() => vec![img.size(0).height.0],
            (h, _) => h.to_vec(),
        };
        let options = qualities(&offered);
        let (chosen, current) = current_quality(&options, mv_quality());
        let (title, artist) = (mv.info.name.clone(), mv.info.artist.clone());
        // A video from disk has its own menu (speed, tracks, subtitles) where the quality is.
        let local = crate::local::path_of(&mv.info.id).is_some();
        let chosen = chosen.to_string();
        let subtitle = super::mv_local::on_screen(mv.extras.as_ref(), pos);
        // Speed for every video; a streamed one has its picture sizes too, one from disk its tracks and subtitles.
        let quality = (!local).then(|| {
            (
                chosen.clone(),
                options.iter().map(|(n, h)| (n.clone(), *h, *h == current)).collect(),
            )
        });
        let menu = menu_open.then(|| self.mv_menu(quality, w - 40., (h - 150.).max(120.), cx));
        let pic = div().absolute().left_0().top_0().size_full().bg(rgb(0x000000));
        // The picture keeps its own shape, with black around it; while there is none to play, a spinner.
        let pic = match frame {
            Some(f) => pic.child(img(f).size_full().object_fit(ObjectFit::Contain)),
            None => pic,
        };
        let pic = pic.children(loading.then(|| spinner((w_all - 44.) / 2., (h - 44.) / 2.)));
        // Above the controls while they show.
        let lift = if shown { 120. } else { 0. };
        let tall = h - 2. * under;
        let pic = pic.children(subtitle.map(|t| super::mv_local::subtitle_box(t, left, under, lift, w, tall)));
        let fade = if shown { 1.0 } else { 0.0 };
        let track = |x: f32, y: f32, w: f32, f: f32, knob: f32, id: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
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
                .debug_selector(move || id.into())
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
                        "mv-pip" => app.pop_out_mv(window, cx),
                        _ => window.toggle_fullscreen(),
                    }
                    if let Some(m) = app.mv.as_mut() {
                        m.moved_at = Instant::now();
                    }
                }))
        };
        let play_name = if playing { "pause" } else { "play" };
        // In a small window the transport moves left to leave the right side its buttons.
        let nudge = if w < 420. { 20. } else { 0. };
        let footer = div()
            .absolute()
            .left(px(left + 30.))
            .bottom(px(under + 16.))
            .w(px(w - 60.))
            .h(px(58.))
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
                    .whitespace_nowrap()
                    .child(clock_text(pos)),
            )
            .child(
                track(35., 0., w - 60. - 35. - 40., frac, 12., "mv-scrub").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, e: &MouseDownEvent, _, cx| {
                        // The click must not reach the picture underneath, where it would pause the video.
                        cx.stop_propagation();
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
                    .whitespace_nowrap()
                    .flex()
                    .justify_end()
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
                            cx.stop_propagation();
                            if let Some(m) = app.mv.as_mut() {
                                m.drag = Some(Drag::Volume);
                            }
                            app.mv_pointer(f32::from(e.position.x), cx);
                        }),
                    ))
                    .child(btn("mv-back", "back10", (w - 60.) / 2. - 48. - nudge, cx))
                    .child(btn("mv-play", play_name, (w - 60.) / 2. - 11. - nudge, cx))
                    .child(btn("mv-fwd", "fwd10", (w - 60.) / 2. + 26. - nudge, cx))
                    .child(
                        div()
                            .id("mv-quality")
                            .debug_selector(|| "mv-quality".into())
                            .absolute()
                            // A small window has no room for the icon between the transport and the two window buttons.
                            .left(px(w - 60. - 22. - 64.))
                            .top(px(0.))
                            .w(px(28.))
                            .h(px(22.))
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(white(0.1)))
                            .child(super::figma::icon("settings", 16., white(0.9)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|app, _, _, cx| {
                                if let Some(m) = app.mv.as_mut() {
                                    m.menu = !m.menu;
                                    m.sub = None;
                                    m.moved_at = Instant::now();
                                }
                                cx.notify();
                            })),
                    )
                    .children(menu.map(|m| div().absolute().right(px(0.)).bottom(px(30.)).child(m)))
                    .child(btn("mv-pip", "mini", w - 60. - 22. - 32., cx))
                    .child(btn("mv-fs", "fs-enter", w - 60. - 22., cx)),
            );
        let scrim = div()
            .absolute()
            .left(px(left))
            .bottom(px(under))
            .w(px(w))
            .h(px(230.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0x00000000), 0.),
                linear_color_stop(rgba(0x000000a6), 1.),
            ));
        // The song in small type over the artist in large, just above the scrubber, as in the web player.
        let line = |selector: &'static str, size: f32, height: f32, text: String| {
            div()
                .debug_selector(move || selector.into())
                .w(px(w - 60.))
                .h(px(height))
                .truncate()
                .text_size(px(size))
                .line_height(px(height))
                .child(text)
        };
        let info = div()
            .absolute()
            .left(px(left + 30.))
            .bottom(px(under + 94.))
            .flex()
            .flex_col()
            .child(line("mv-player-title", 16., 22., title).font_weight(FontWeight::SEMIBOLD).text_color(white(0.72)))
            .child(line("mv-player-artist", 24., 30., artist).font_weight(FontWeight::BOLD).text_color(white(0.88)));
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
                    cx.listener(|app, _, _, cx| {
                        let pending = app.mv.as_mut().and_then(|m| {
                            m.drag = None;
                            m.scrub_pending.take()
                        });
                        if let Some(ms) = pending {
                            app.mv_seek(ms, cx);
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
            let mut card = div()
                .id("mv-card")
                .debug_selector(|| "mv-card".into())
                .group("mv-card")
                .relative()
                .w(px(head_card(self.content_w()).0))
                .max_w_full()
                .flex_none()
                .cursor_pointer()
                .child(
                    // the glow behind the card (the web draws a blurred copy of the picture at 30 %)
                    div()
                        .absolute()
                        .left(relative(24. / 402.))
                        .top(relative(27. / 226.))
                        .w(relative(353. / 402.))
                        .h(relative(199. / 226.))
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
                        .children(still.map(|p| img(p).size_full().rounded(px(crate::theme::R_ART)).object_fit(ObjectFit::Cover)))
                        .child(
                            // As on the web: the picture dims under the pointer and a frosted disc appears, which
                            // darkens a little when the pointer is on it.
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .rounded(px(7.))
                                .invisible()
                                .group_hover("mv-card", |s| s.visible())
                                .bg(rgba(0x3333334d))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .id("mv-card-play")
                                        .debug_selector(|| "mv-card-play".into())
                                        .size(px(34.))
                                        .rounded_full()
                                        .bg(rgba(0x28282866))
                                        .backdrop_blur(px(60.))
                                        .backdrop_saturate(1.8)
                                        .hover(|s| s.bg(rgba(0x28282880)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(svg().path("icons/play.svg").size(px(14.)).text_color(white(0.95))),
                                ),
                        ),
                );
            // Narrower than its usual width, the card gets shorter with it.
            card.style().aspect_ratio = Some(HEAD_CARD.0 / HEAD_CARD.1);
            let open_info = info.clone();
            let card = card.on_click(cx.listener(move |app, _, _, cx| {
                app.open_mv(open_info.clone(), cx);
            }));
            let artist = info.artist.clone();
            let text = div()
                .flex()
                .flex_col()
                .flex_grow(1.)
                .flex_basis(px(HEAD_TEXT))
                .min_w_0()
                .child(
                    div()
                        .debug_selector(|| "mv-title".into())
                        .text_size(px(26.))
                        .line_height(px(34.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(crate::theme::ink(0.92))
                        .child(info.name.clone()),
                )
                .child(
                    div()
                        .id("mv-artist")
                        .debug_selector(|| "mv-artist".into())
                        .text_size(px(26.))
                        .line_height(px(32.))
                        .text_color(crate::theme::ink(1.))
                        .cursor_pointer()
                        .child(info.artist.clone())
                        .on_click(cx.listener(move |app, _, _, cx| app.open(Source::Search(artist.clone()), cx))),
                )
                .child(
                    div()
                        .mt(px(3.))
                        .text_size(px(11.))
                        .line_height(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(crate::theme::ink(0.64))
                        .child(info.meta()),
                );
            col = col.child(
                div()
                    .flex()
                    // too narrow for both, the text goes under the card
                    .flex_wrap()
                    .items_center()
                    .gap(px(HEAD_GAP))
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
pub(super) mod tests {
    use super::{Duration, Instant, MvInfo, MvState};

    /// A player the engine has not started yet (for tests elsewhere in the view).
    #[test]
    fn only_the_qualities_a_video_has_are_offered() {
        let names = |h: &[i32]| super::qualities(h).into_iter().map(|o| o.0).collect::<Vec<_>>();
        assert_eq!(names(&[360, 480]), ["480p"]);
        assert_eq!(names(&[480, 720, 816]), ["1080p", "720p", "480p"]);
        assert_eq!(names(&[360]), ["360p"]);
        assert_eq!(names(&[]), ["1080p", "720p", "480p"]);
        // A limit above what there is shows what plays.
        assert_eq!(super::current_quality(&super::qualities(&[360, 480]), 1080).0, "480p");
        assert_eq!(super::current_quality(&super::qualities(&[480, 720, 1080]), 720).0, "720p");
    }

    pub(in crate::view) fn waiting(info: MvInfo, duration: i64, playing: bool) -> MvState {
        MvState {
            info,
            full: false,
            ..state(duration, playing)
        }
    }

    fn state(duration: i64, playing: bool) -> MvState {
        MvState {
            info: MvInfo::default(),
            playing,
            base_ms: 0,
            base_at: Instant::now(),
            moved_at: Instant::now(),
            scrub_pending: None,
            scrub_sent: Instant::now() - std::time::Duration::from_secs(1),
            drag: None,
            rect: (0., 0.),
            full: true,
            duration,
            full_img: None,
            full_retired: Vec::new(),
            seen_playing: false,
            ended: false,
            gen0: 0,
            menu: false,
            sub: None,
            popped: false,
            hide_main: false,
            pip: None,
            pip_sent: None,
            heights: Vec::new(),
            hold: false,
            extras: None,
            captions: Vec::new(),
            waiting: false,
        }
    }

    #[test]
    fn the_picture_grows_with_the_page_and_leaves_room_for_the_title() {
        use super::{HEAD_GAP, HEAD_TEXT, head_card};
        assert_eq!(head_card(1540.), (724., 407.));
        assert_eq!(head_card(1000.).0, 470.);
        assert_eq!(head_card(700.).0, 402.);
        assert_eq!(head_card(500.).0, 500., "stacked, it takes the width");
        for content in [662., 800., 1200., 3000.] {
            assert!(head_card(content).0 + HEAD_GAP + HEAD_TEXT <= content, "{content}");
        }
    }

    #[test]
    fn the_position_is_held_inside_the_videos_own_length() {
        let mut m = state(212_000, false);
        m.set_pos(500_000);
        assert_eq!(m.pos(), 212_000, "the video's end");
        m.set_pos(-30);
        assert_eq!(m.pos(), 0);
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

/// White at strength `a`: what is drawn here sits on video or a dark card in either look.
fn white(a: f32) -> gpui::Rgba {
    gpui::Rgba { r: 1., g: 1., b: 1., a }
}

#[cfg(test)]
mod app_tests {
    use super::{Drag, Duration, Instant, MvInfo};
    use crate::engine::fake;
    use crate::load::nettest::{self, json};
    use crate::view::render_tests::open;
    use gpui::{TestAppContext, px, size};

    #[test]
    fn the_controls_line_up_with_the_picture() {
        use super::controls_rect;
        let wide = Some((1920., 800.));
        assert_eq!(controls_rect(960., 600., wide), (0., 100., 960.), "black above and below");
        assert_eq!(controls_rect(1600., 400., wide), (320., 0., 960.), "black at the sides");
        assert_eq!(controls_rect(960., 600., None), (0., 0., 960.));
        assert_eq!(controls_rect(960., 600., Some((400., 800.))), (0., 0., 960.), "too narrow for them");
    }

    fn info() -> MvInfo {
        MvInfo {
            id: "mv1".into(),
            name: "Video".into(),
            artist: "Ann".into(),
            genre: "Pop".into(),
            year: "2020".into(),
            isrc: "US1".into(),
            duration_ms: 200_000,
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
        // Signed in, the video is asked of the engine (none in tests): with no video to play the player closes, and no
        // preview clip plays in its place.
        app.update_in(cx, |a, _, cx| a.open_mv(info(), cx));
        for _ in 0..6 {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
        }
        app.read_with(cx, |a, _| assert!(a.mv.is_none()));
        // A player waiting for the engine, to try the controls on.
        app.update_in(cx, |a, _, cx| {
            a.mv = Some(super::tests::waiting(info(), 200_000, false));
            cx.notify();
        });
        cx.run_until_parked();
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
            // The clicks above sent seeks: a drag starts a quarter second after the last one.
            m.scrub_sent = Instant::now() - Duration::from_secs(1);
            a.mv_pointer(500., cx);
            assert!(
                a.mv.as_ref().unwrap().scrub_pending.is_none(),
                "the first position of a drag is sent at once"
            );
            a.mv_pointer(520., cx);
            assert!(
                a.mv.as_ref().unwrap().scrub_pending.is_some(),
                "a quick follow-up waits for the mouse-up"
            );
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
            a.open_mv(info(), cx);
            a.close_mv(cx);
        });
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
            a.open_mv(info(), cx);
            a.mv_toggle(cx);
            a.mv_toggle(cx);
            a.mv_seek(5_000, cx);
            a.close_mv(cx);
        });
        cx.run_until_parked();
    }

    fn a_finished_video(a: &mut crate::view::App) {
        let mut m = super::tests::waiting(info(), 200_000, true);
        m.full = true;
        m.seen_playing = true;
        m.ended = true;
        m.gen0 = a.play_gen;
        a.mv = Some(m);
    }

    fn song(id: &str) -> bad_apple_ampapi::pages::Item {
        bad_apple_ampapi::pages::Item {
            id: id.into(),
            kind: "songs".into(),
            name: id.into(),
            ..Default::default()
        }
    }

    fn the_end_body(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _n = nettest::start(false, |_, p| crate::load::net_tests::rich("GET", p));
        let (app, cx) = open(cx);
        // Nothing queued: the player closes and the video stays in the player bar, stopped.
        app.update_in(cx, |a, _, cx| {
            a.queue.clear();
            a_finished_video(a);
            assert!(!a.mv_tick(cx), "the ticker ends");
            assert!(a.mv.is_none(), "the player closes at the end");
            let n = a.now.as_ref().expect("the video is in the player bar");
            assert_eq!(
                (n.id.as_str(), n.name.as_str(), n.subtitle.as_str()),
                ("mv1", "Video", "Ann")
            );
            assert!(!n.playing && n.len_ms == 200_000 && !n.loading);
        });
        // A song after it: the queue goes on.
        app.update_in(cx, |a, _, cx| {
            a.queue = vec![song("1"), song("2")];
            a.queue_pos = 0;
            a.shuffle = false;
            a.repeat = 0;
            a_finished_video(a);
            assert!(!a.mv_tick(cx));
            assert!(a.mv.is_none());
            assert_eq!(a.queue_pos, 1, "the next song of the queue starts");
        });
        // The same at the end of the queue: nothing follows, the video stays in the bar.
        app.update_in(cx, |a, _, cx| {
            a.queue_pos = 1;
            a_finished_video(a);
            assert!(!a.mv_tick(cx));
            assert_eq!(a.queue_pos, 1);
            assert_eq!(a.now.as_ref().map(|n| n.id.as_str()), Some("mv1"));
        });
        // An `ended` reading from the song before is not the end of a video that has not played yet.
        app.update_in(cx, |a, _, cx| {
            a_finished_video(a);
            a.mv.as_mut().unwrap().seen_playing = false;
            a.mv.as_mut().unwrap().ended = false;
            assert!(a.mv_tick(cx));
            assert!(a.mv.is_some());
            a.close_mv(cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_end_of_a_video_goes_on_to_the_queue_or_closes_into_the_player_bar(cx: &mut TestAppContext) {
        the_end_body(cx);
    }

    #[gpui::test]
    fn the_player_signed_out_keeps_the_clip_alone(cx: &mut TestAppContext) {
        signed_out_body(cx);
    }
}
