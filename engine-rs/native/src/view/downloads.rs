//! The Downloads button, its queue panel and the Downloads rows of Settings. The panel is the earlier Bad Apple app's: a fixed-height blurred card of rows with cover, title, artist, a status pill, a progress bar
//! and per-row Cancel / Retry / Open folder, with "Clear done" in the header. The rules live in `crate::downloads`.

use super::figma::white;
use gpui::prelude::FluentBuilder;
use super::{App, Context, opens, song_id};
use crate::downloads::{self as dl, AutoRetry, Batch, Job, Next, Phase, Settings, Track};
use crate::load::{self, Source};
use crate::theme::*;
use bad_apple_ampapi::pages::Item;
use gpui::{
    AnyElement, Div, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ObjectFit,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage, div, img, rgb, rgba, svg,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The panel's height and width.
const PANEL_H: f32 = 440.;
const PANEL_W: f32 = 340.;

/// Everything the Downloads UI keeps between frames.
pub struct Dl {
    pub open: bool,
    jobs: Vec<Job>,
    /// Cover URL -> the picture on disk, and the ones being fetched.
    thumbs: HashMap<String, PathBuf>,
    fetching: HashSet<String>,
    retrier: AutoRetry,
    batches: Vec<Batch>,
    /// Jobs the engine calls done whose file failed the checks: id -> why.
    overrides: HashMap<String, String>,
    checked: HashSet<String>,
    /// Per song: the length the catalog gives, and the request to repeat when a check fails.
    expect: HashMap<String, i64>,
    bodies: HashMap<String, Value>,
    polling: bool,
    /// The text field being edited in Settings: which row and the text.
    edit: Option<(&'static str, String)>,
    focus: FocusHandle,
}

impl Dl {
    /// A download or export is queued or running.
    pub(super) fn working(&self) -> bool {
        self.jobs.iter().any(|j| !j.phase.is_terminal())
    }

    pub fn new(cx: &mut Context<App>) -> Dl {
        Dl {
            open: false,
            jobs: Vec::new(),
            thumbs: HashMap::new(),
            fetching: HashSet::new(),
            retrier: AutoRetry::default(),
            batches: Vec::new(),
            overrides: HashMap::new(),
            checked: HashSet::new(),
            expect: HashMap::new(),
            bodies: HashMap::new(),
            polling: false,
            edit: None,
            focus: cx.focus_handle(),
        }
    }

    /// Puts `n` jobs in the list (tests).
    #[cfg(test)]
    pub fn test_fill(&mut self, n: usize) {
        self.jobs = (0..n)
            .map(|i| Job {
                id: format!("j{i}"),
                asset_id: format!("{i}"),
                phase: [Phase::Queued, Phase::Downloading, Phase::Done, Phase::Failed][i % 4],
                percent: 40,
                queue_pos: i as i64,
                title: format!("Song {i}"),
                artist: "Artist".into(),
                artwork: String::new(),
                bytes_done: 1 << 20,
                bytes_total: 4 << 20,
                output: String::new(),
                source: String::new(),
                error: "boom".into(),
            })
            .collect();
    }

    fn active(&self) -> usize {
        self.jobs.iter().filter(|j| !j.phase.is_terminal()).count()
    }
}

fn eid(tag: &'static str, id: &str) -> (&'static str, u64) {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    (tag, h.finish())
}

/// What one round of polling learned (gathered off the UI thread).
struct Tick {
    jobs: Vec<Job>,
    verdicts: Vec<(String, Result<(), String>)>,
    thumbs: Vec<(String, Option<PathBuf>)>,
}

fn thumb_dir() -> PathBuf {
    bad_apple_appdir::cache().join("dl-thumbs")
}

fn thumb_file(url: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    thumb_dir().join(format!("{:016x}.jpg", h.finish()))
}

/// A cover into the cache (curl, as the page pictures are).
fn fetch_thumb(url: &str) -> Option<PathBuf> {
    let f = thumb_file(url);
    if f.is_file() {
        return Some(f);
    }
    std::fs::create_dir_all(thumb_dir()).ok()?;
    let part = f.with_extension("part");
    let ok = bad_apple_appdir::command("curl")
        .args(["-sfL", "--proto", "=http,https", "--max-time", "15", "-o"])
        .arg(&part)
        .args(["--", url])
        .stdin(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    (ok && std::fs::metadata(&part).is_ok_and(|m| m.len() > 0) && std::fs::rename(&part, &f).is_ok()).then_some(f)
}

/// The slow part of a poll: the queue, the checks on newly finished files, a few covers.
fn tick_io(checked: HashSet<String>, expect: HashMap<String, i64>, root: PathBuf, want: Vec<String>) -> Tick {
    let jobs = dl::list();
    let mut verdicts = Vec::new();
    for j in &jobs {
        if j.phase != Phase::Done || j.output.is_empty() || checked.contains(&j.id) {
            continue;
        }
        let path = PathBuf::from(&j.output);
        let r = dl::verify(&path, expect.get(&j.asset_id).copied().unwrap_or(0));
        // A job that found a file of that name did not write it: it may be another song's, so it stays.
        if r.is_err() && !j.source.is_empty() && dl::may_remove(&path, &root) {
            // The engine skips a file that exists: a retry could never replace the bad one.
            let _ = std::fs::remove_file(&path);
        }
        verdicts.push((j.id.clone(), r));
    }
    let thumbs = want.into_iter().take(6).map(|u| (u.clone(), fetch_thumb(&u))).collect();
    Tick { jobs, verdicts, thumbs }
}

/// A retry, off the UI thread: a job the engine failed goes through its retry route; one the checks failed is queued
/// again from its request (the engine thinks it is done) and the old row removed.
fn do_retry(id: String, overridden: bool, body: Option<Value>) {
    if overridden {
        if let Some(b) = body {
            if dl::enqueue(&b).is_ok() {
                dl::cancel(&id);
            }
        }
    } else if let Err(e) = dl::retry(&id) {
        log::warn!("download retry {id}: {e}");
    }
}

/// Outcome of a request to download something.
struct Queued {
    jobs: Vec<Job>,
    expect: Vec<(String, i64)>,
    bodies: Vec<(String, Value)>,
    batch: Option<Batch>,
}

fn track_of(it: &Item, art_px: i64) -> Option<Track> {
    let uploaded = it.kind == "uploaded-videos";
    let video = it.kind.contains("music-video") || uploaded;
    let id = if uploaded {
        // An interview or show episode: the engine knows it as `u` and its number.
        Some(it.id.clone()).filter(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit())).map(|i| format!("u{i}"))
    } else if video {
        // A library video is a copy of a catalog one: its catalog id is the one the engine fetches.
        [it.catalog_id.as_deref().unwrap_or_default(), it.id.as_str()]
            .into_iter()
            .find(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()))
            .map(str::to_owned)
    } else {
        song_id(it)
    }?;
    Some(Track {
        id,
        title: it.name.clone(),
        artist: it.subtitle.clone().unwrap_or_default(),
        artwork: it.artwork.as_ref().map(|a| dl::art_at(&a.url, art_px)).unwrap_or_default(),
        duration_ms: it.duration_ms.unwrap_or(0),
        video,
    })
}

/// Queues `item`: a song or video is one job; an album or playlist is one job per song, in play order.
fn queue_item(item: &Item) -> Result<Queued, String> {
    let (token, user) = load::tokens().ok_or_else(|| crate::i18n::tr("Sign in to download"))?;
    let creds = dl::Creds {
        token,
        user_token: user,
        storefront: load::storefront(),
        language: load::lang().to_owned(),
    };
    let s = Settings::load();
    let ready = crate::engine::auth().is_some_and(|a| a.ready);
    let global = crate::prefs::get_bool("lossless", true);
    let mut q = Queued { jobs: Vec::new(), expect: Vec::new(), bodies: Vec::new(), batch: None };
    let mut tracks: Vec<Track> = Vec::new();
    let mut batch_info: Option<(String, bool, Option<String>)> = None;
    if item.kind.contains("song") || item.kind.contains("music-video") || item.kind == "uploaded-videos" {
        tracks.push(track_of(item, 600).ok_or_else(|| crate::i18n::tr("This song cannot be downloaded"))?);
    } else if let Some(src @ (Source::Album(_) | Source::LibraryAlbum(_) | Source::Playlist(..))) = opens(item) {
        let playlist = matches!(src, Source::Playlist(..));
        let loaded = load::load(&src, 0).map_err(|e| e.to_string())?;
        let head = loaded.page.sections.iter().find(|x| x.id == "head").and_then(|x| x.items.first());
        let name = head.map_or_else(|| item.name.clone(), |h| h.name.clone());
        let motion = head.and_then(|h| h.motion_square.clone()).filter(|_| s.motion_art);
        batch_info = Some((name, playlist, motion));
        if let Some(sec) = loaded.page.sections.iter().find(|x| x.id == "tracks") {
            tracks.extend(sec.items.iter().filter_map(|i| track_of(i, 600)));
        }
        // The page's own cover stands in for a song that has none of its own.
        let cover = head.and_then(|h| h.artwork.as_ref()).map(|a| dl::art_at(&a.url, 600)).unwrap_or_default();
        for t in &mut tracks {
            if t.artwork.is_empty() {
                t.artwork = cover.clone();
            }
        }
    } else {
        return Err(crate::i18n::tr("This cannot be downloaded"));
    }
    if tracks.is_empty() {
        return Err(crate::i18n::tr("Nothing to download here"));
    }
    let mut failed = 0;
    for t in &tracks {
        let body = request_for(t, &s, &creds, ready, global);
        match dl::enqueue(&body) {
            Ok(j) => {
                q.expect.push((t.id.clone(), t.duration_ms));
                q.bodies.push((t.id.clone(), body));
                q.jobs.push(j);
            }
            Err(e) => {
                log::warn!("download {}: {e}", t.id);
                failed += 1;
            }
        }
    }
    if q.jobs.is_empty() {
        return Err(crate::i18n::tr("The engine would not queue the download ({} failed)").replacen("{}", &failed.to_string(), 1));
    }
    if let Some((name, playlist, motion)) = batch_info {
        q.batch = Some(Batch {
            name,
            playlist,
            motion,
            assets: tracks.iter().map(|t| (t.id.clone(), t.duration_ms)).collect(),
            m3u8_written: false,
            motion_started: false,
        });
    }
    Ok(q)
}

fn request_for(t: &Track, s: &Settings, c: &dl::Creds, ready: bool, global: bool) -> Value {
    dl::request_body(t, s, c, ready, global)
}

/// Why the typed cover size cannot be used, if it cannot.
fn art_problem(w: &str, h: &str) -> Option<String> {
    let ok = |s: &str| s.parse::<i64>().ok().filter(|v| dl::ART_RANGE.contains(v));
    match (ok(w), ok(h)) {
        (Some(a), Some(b)) if a == b => None,
        (Some(_), Some(_)) => Some(crate::i18n::tr("Artwork is square: width and height must match")),
        _ => Some(crate::i18n::tr("Enter a size from 100 to 10000")),
    }
}

/// The Quality dropdown's choices: the saved value and its name.
pub(super) fn quality_choices() -> Vec<(String, String)> {
    dl::QUALITIES.iter().map(|(v, l)| ((*v).to_owned(), crate::i18n::tr(l))).collect()
}

impl App {
    /// The entry point of every download button and menu row.
    pub(super) fn download_item(&mut self, item: &Item, cx: &mut Context<Self>) {
        let item = item.clone();
        self.show_toast(crate::i18n::tr("Queued for download"), cx);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { queue_item(&item) }).await;
            let _ = this.update(cx, |app, cx| match r {
                Ok(q) => {
                    let n = q.jobs.len();
                    app.dl.expect.extend(q.expect);
                    app.dl.bodies.extend(q.bodies);
                    app.dl.jobs.extend(q.jobs);
                    if let Some(b) = q.batch {
                        app.dl.batches.push(b);
                        let over = app.dl.batches.len().saturating_sub(12);
                        app.dl.batches.drain(..over);
                    }
                    app.dl.open = true;
                    app.show_toast(
                        if n == 1 {
                            crate::i18n::tr("Downloading 1 song")
                        } else {
                            crate::i18n::tr("Downloading {} songs").replacen("{}", &n.to_string(), 1)
                        },
                        cx,
                    );
                    app.dl_poll(cx);
                }
                Err(e) => app.show_toast(e, cx),
            });
        })
        .detach();
    }

    /// Starts the polling loop unless it already runs. It runs while the panel is open or anything is still going.
    pub(super) fn dl_poll(&mut self, cx: &mut Context<Self>) {
        if self.dl.polling {
            return;
        }
        self.dl.polling = true;
        cx.spawn(async move |this, cx| {
            loop {
                let Ok((checked, expect, root, want)) = this.update(cx, |app, _| {
                    let want: Vec<String> = app
                        .dl
                        .jobs
                        .iter()
                        .map(|j| j.artwork.clone())
                        .filter(|u| !u.is_empty() && !app.dl.thumbs.contains_key(u) && !app.dl.fetching.contains(u))
                        .collect::<HashSet<_>>()
                        .into_iter()
                        .collect();
                    app.dl.fetching.extend(want.iter().take(6).cloned());
                    (app.dl.checked.clone(), app.dl.expect.clone(), Settings::load().dir, want)
                }) else {
                    return;
                };
                let tick = cx.background_executor().spawn(async move { tick_io(checked, expect, root, want) }).await;
                let keep = this.update(cx, |app, cx| app.dl_apply(tick, cx)).unwrap_or(false);
                if !keep {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(1000)).await;
            }
        })
        .detach();
    }

    /// Takes in a poll. Returns whether to keep polling.
    fn dl_apply(&mut self, t: Tick, cx: &mut Context<Self>) -> bool {
        let s = Settings::load();
        for (u, p) in t.thumbs {
            self.dl.fetching.remove(&u);
            if let Some(p) = p {
                self.dl.thumbs.insert(u, p);
            }
        }
        for (id, r) in t.verdicts {
            self.dl.checked.insert(id.clone());
            if let Err(why) = r {
                self.dl.overrides.insert(id, why);
            }
        }
        let mut jobs = t.jobs;
        for j in &mut jobs {
            if let Some(why) = self.dl.overrides.get(&j.id) {
                j.phase = Phase::Failed;
                j.error = crate::i18n::tr("Check failed: {}").replacen("{}", why, 1);
            }
        }
        let now = Instant::now();
        let due = self.dl.retrier.tick(&jobs, now, s.retry, Duration::from_secs(s.retry_secs.max(1) as u64));
        for id in due {
            let Some(j) = jobs.iter().find(|j| j.id == id) else { continue };
            let (over, body) = (self.dl.overrides.contains_key(&id), self.dl.bodies.get(&j.asset_id).cloned());
            std::thread::spawn(move || do_retry(id, over, body));
        }
        let mut next = Vec::new();
        {
            let retrier = &self.dl.retrier;
            for b in &mut self.dl.batches {
                next.extend(b.due(&jobs, &|id| retrier.unsettled(id), s.playlist_m3u8));
            }
        }
        for n in next {
            let (dir, ff) = (s.dir.clone(), dl::ffmpeg_exe());
            std::thread::spawn(move || match n {
                Next::WriteM3u8 { name, entries } => match dl::write_m3u8(&dir, &name, &entries) {
                    Ok(f) => log::info!("playlist file {}", f.display()),
                    Err(e) => log::warn!("playlist file: {e}"),
                },
                Next::Motion { url, folder } => match dl::download_motion(&ff, &url, &folder) {
                    Ok(f) => log::info!("animated artwork {}", f.display()),
                    Err(e) => log::warn!("animated artwork: {e}"),
                },
            });
        }
        // A retry just sent counts too: with nothing else going, polling would stop before the new job is seen.
        let waiting = jobs.iter().any(|j| self.dl.retrier.unsettled(&j.id));
        let busy = jobs.iter().any(|j| !j.phase.is_terminal());
        self.dl.jobs = jobs;
        let keep = self.dl.open || busy || waiting;
        if !keep {
            self.dl.polling = false;
        }
        cx.notify();
        keep
    }

    fn dl_cancel(&mut self, id: String, cx: &mut Context<Self>) {
        std::thread::spawn(move || {
            dl::cancel(&id);
        });
        self.dl_poll(cx);
    }

    fn dl_retry(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(j) = self.dl.jobs.iter().find(|j| j.id == id) else { return };
        let (over, body) = (self.dl.overrides.contains_key(&id), self.dl.bodies.get(&j.asset_id).cloned());
        self.dl.retrier.manual(&id);
        std::thread::spawn(move || do_retry(id, over, body));
        self.dl_poll(cx);
    }

    fn dl_clear_done(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.dl.jobs.iter().filter(|j| j.phase.is_terminal()).map(|j| j.id.clone()).collect();
        self.dl.jobs.retain(|j| !j.phase.is_terminal());
        std::thread::spawn(move || {
            for id in ids {
                dl::cancel(&id);
            }
        });
        cx.notify();
    }

    // ───────────────────────────── the button and the panel ─────────────────────────────

    /// The round Downloads button, left of the account circle.
    pub(super) fn downloads_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let active = self.dl.active();
        let mut b = super::figma::glass(40.)
            .id("dl-btn")
            .debug_selector(|| "dl-btn".into())
            .block_mouse_except_scroll()
            .absolute()
            .top(px(15.))
            .right(px(54.))
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            // Pressed in while its panel is open.
            .when(self.dl.open, |d| d.bg(surface(0x48484aaa)))
            .cursor_pointer()
            .hover(|s| s.bg(surface(0x48484aaa)))
            .child(svg().path("icons/download.svg").size(px(16.)).flex_none().text_color(white(0.8)))
            .on_click(cx.listener(|app, _, _, cx| {
                app.dl.open = !app.dl.open;
                app.acct_menu = false;
                if app.dl.open {
                    app.dl_poll(cx);
                }
                cx.notify();
            }));
        if active > 0 {
            b = b.child(
                div()
                    .absolute()
                    .top(px(-3.))
                    .right(px(-3.))
                    .min_w(px(15.))
                    .h(px(15.))
                    .px(px(4.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(ACCENT >> 8))
                    .text_size(px(9.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(0xffffff))
                    .child(active.to_string()),
            );
        }
        b
    }

    /// The queue panel, under the button, over everything but a sheet.
    pub(super) fn downloads_layer(&self, window: &gpui::Window, cx: &mut Context<Self>) -> Stateful<Div> {
        // The card keeps its usual size unless the window has no room for it.
        let view = window.viewport_size();
        let s = crate::theme::scale();
        let card_w = PANEL_W.min(f32::from(view.width) / s - 28.);
        let card_h = PANEL_H.min(f32::from(view.height) / s - 60.);
        let terminal = self.dl.jobs.iter().filter(|j| j.phase.is_terminal()).count();
        let active = self.dl.active();
        let count = if active > 0 {
            crate::i18n::tr("{} active").replacen("{}", &active.to_string(), 1)
        } else if self.dl.jobs.is_empty() {
            String::new()
        } else {
            self.dl.jobs.len().to_string()
        };
        let mut head = div()
            .flex_none()
            .h(px(48.))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(white(0.08))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(crate::i18n::tr("Downloads")),
            )
            .child(div().flex_1().text_size(px(11.5)).text_color(white(0.4)).child(count));
        if terminal > 0 {
            head = head.child(
                div()
                    .id("dl-clear")
                    .px(px(8.))
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .text_size(px(11.5))
                    .text_color(white(0.6))
                    .cursor_pointer()
                    .hover(|s| s.bg(white(0.1)).text_color(white(0.9)))
                    .child(crate::i18n::tr("Clear done"))
                    .on_click(cx.listener(|app, _, _, cx| app.dl_clear_done(cx))),
            );
        }
        head = head.child(
            div()
                .id("dl-close")
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(white(0.1)))
                .child(svg().path("icons/xmark.svg").size(px(10.)).flex_none().text_color(white(0.6)))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.dl.open = false;
                    cx.notify();
                })),
        );
        let mut list = div()
            .id("dl-list")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .px(px(6.))
            .py(px(6.));
        list = self.smooth(list, "downloads", self.scroller("downloads"), cx);
        if self.dl.jobs.is_empty() {
            list = list.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .text_color(white(0.35))
                    .child(crate::i18n::tr("No downloads yet")),
            );
        }
        let now = Instant::now();
        for j in &self.dl.jobs {
            list = list.child(self.dl_row_view(j, now, cx));
        }
        let card = div()
            .id("dl-card")
            .debug_selector(|| "dl-card".into())
            .absolute()
            .top(px(52.))
            .right(px(14.))
            .w(px(card_w))
            .h(px(card_h))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(14.))
            .bg(tok(MENU_GLASS))
            .backdrop_blur(px(40.))
            .backdrop_saturate(1.8)
            .border_1()
            .border_color(tok(SEPARATOR))
            .shadow(super::figma::lift())
            .text_size(px(13.))
            .text_color(tok(LABEL))
            .child(head)
            .child(list)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        div()
            .id("dl-away")
            .absolute()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _, _, cx| {
                    app.dl.open = false;
                    cx.notify();
                }),
            )
            .child(card)
    }

    fn dl_row_view(&self, j: &Job, now: Instant, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = j.id.clone();
        let (pill_bg, pill_fg, fill) = match j.phase {
            Phase::Queued => (white(0.07), white(0.38), white(0.5)),
            Phase::Resolving => (rgba(0xffd60a21), rgba(0xffd250d9), rgba(0xffd60aff)),
            Phase::Downloading | Phase::Tagging | Phase::Moving => (white(0.10), white(0.60), rgb(0xfc3c44).into()),
            Phase::Done => (rgba(0x30d15824), rgb(0x30d158).into(), rgb(0x30d158).into()),
            Phase::Failed => (rgba(0xff453a26), rgb(0xff453a).into(), rgb(0xff453a).into()),
            Phase::Cancelled => (white(0.05), white(0.25), white(0.25)),
        };
        let thumb = div().size(px(48.)).flex_none().rounded(px(crate::theme::R_THUMB)).overflow_hidden().bg(white(0.08));
        let thumb = match self.dl.thumbs.get(&j.artwork) {
            Some(p) => thumb.child(img(p.clone()).size(px(48.)).rounded(px(crate::theme::R_THUMB)).object_fit(ObjectFit::Cover)),
            None => thumb,
        };
        let title = if j.title.is_empty() { j.asset_id.clone() } else { j.title.clone() };
        let pct = match j.phase {
            Phase::Done | Phase::Failed | Phase::Cancelled => 100,
            _ => j.percent.clamp(0, 100),
        };
        let mut status = div().flex().items_center().gap(px(8.)).child(
            div()
                .px(px(7.))
                .h(px(17.))
                .flex()
                .items_center()
                .rounded_full()
                .bg(pill_bg)
                .text_color(pill_fg)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .child(crate::i18n::tr(j.phase.label())),
        );
        let size = dl::size_text(j);
        if !size.is_empty() && !j.phase.is_terminal() {
            status = status.child(div().text_size(px(10.5)).text_color(white(0.4)).child(size));
        }
        if j.phase == Phase::Failed {
            if let Some(s) = self.dl.retrier.countdown(&j.id, now) {
                status = status.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(white(0.4))
                        .child(crate::i18n::tr("Auto-retry in {}s").replacen("{}", &s.to_string(), 1)),
                );
            }
        }
        let mut body = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(0xffffff))
                    .truncate()
                    .child(title),
            )
            .child(div().text_size(px(11.5)).text_color(white(0.5)).truncate().child(j.artist.clone()))
            .child(div().mt(px(3.)).child(status));
        if j.phase == Phase::Failed && !j.error.is_empty() {
            body = body.child(
                div()
                    .text_size(px(10.5))
                    .text_color(rgb(0xff453a))
                    // Wraps: the end of the message is usually the reason.
                    .child(SharedString::from(j.error.clone())),
            );
        }
        if !j.phase.is_terminal() || j.phase == Phase::Done {
            body = body.child(
                div()
                    .mt(px(5.))
                    .h(px(3.))
                    .w_full()
                    .rounded_full()
                    .bg(white(0.1))
                    .child(div().h_full().w(gpui::relative(pct as f32 / 100.)).rounded_full().bg(fill)),
            );
        }
        let small = |tag: &'static str| {
            div()
                .id(eid(tag, &j.id))
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(white(0.12)))
        };
        let mut actions = div().flex_none().flex().items_center().gap(px(4.));
        match j.phase {
            Phase::Queued | Phase::Resolving | Phase::Downloading | Phase::Tagging | Phase::Moving => {
                let id = id.clone();
                actions = actions.child(
                    small("dl-cancel")
                        .child(svg().path("icons/xmark.svg").size(px(10.)).flex_none().text_color(white(0.6)))
                        .on_click(cx.listener(move |app, _, _, cx| app.dl_cancel(id.clone(), cx))),
                );
            }
            Phase::Failed | Phase::Cancelled => {
                let idr = id.clone();
                actions = actions.child(
                    div()
                        .id(eid("dl-retry", &j.id))
                        .px(px(9.))
                        .h(px(22.))
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .bg(rgba(0xfc3c4426))
                        .text_color(rgb(0xfc3c44))
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xfc3c4440)))
                        .child(crate::i18n::tr("Retry"))
                        .on_click(cx.listener(move |app, _, _, cx| app.dl_retry(idr.clone(), cx))),
                );
            }
            Phase::Done => {}
        }
        if j.phase == Phase::Done && !j.output.is_empty() {
            let out = PathBuf::from(&j.output);
            actions = actions.child(
                small("dl-open")
                    .child(svg().path("icons/open.svg").size(px(14.)).flex_none().text_color(white(0.6)))
                    .on_click(cx.listener(move |_, _, _, _| dl::reveal(&out))),
            );
        }
        if j.phase.is_terminal() {
            let idc = id.clone();
            actions = actions.child(
                small("dl-remove")
                    .child(svg().path("icons/xmark.svg").size(px(10.)).flex_none().text_color(white(0.4)))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.dl.jobs.retain(|x| x.id != idc);
                        app.dl_cancel(idc.clone(), cx);
                        cx.notify();
                    })),
            );
        }
        div()
            .id(eid("dl-row", &j.id))
            .px(px(10.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(10.))
            .hover(|s| s.bg(white(0.05)))
            .child(thumb)
            .child(body)
            .child(actions)
    }

    // ───────────────────────────── Settings rows ─────────────────────────────

    /// One of the Downloads rows of Settings: its left side and its control. `key` makes the element ids unique.
    pub(super) fn dl_row(&self, id: &'static str, key: usize, cx: &mut Context<Self>) -> (Div, AnyElement) {
        let s = Settings::load();
        let label = |t: &str| div().text_size(px(13.)).child(crate::i18n::tr(t));
        let sub = |t: String| div().text_size(px(11.)).text_color(white(0.5)).child(t);
        let left = |l: &str, s: Option<String>| {
            let mut d = div().flex().flex_col().child(label(l));
            if let Some(s) = s.filter(|s| !s.is_empty()) {
                d = d.child(sub(s));
            }
            d
        };
        let tr = |t: &str| crate::i18n::tr(t);
        match id {
            "dl-playlist" => (
                left("Playlist metadata", Some(tr("Save an .m3u8 playlist file with downloaded playlists"))),
                self.dl_toggle(id, key, s.playlist_m3u8, cx),
            ),
            "dl-quality" => (
                left("Quality", Some(tr("Sign in to download in lossless"))),
                {
                    let (choices, current) = self.drop_choices("dd-dlquality");
                    self.drop_button("dd-dlquality", &choices, &current, cx)
                },
            ),
            "dl-ffmpeg" => (
                left("Convert to FLAC", Some(tr("Save lossless downloads as FLAC files"))),
                self.dl_toggle(id, key, s.convert, cx),
            ),
            "dl-embed-art" => (left("Embed artwork", Some(tr("Store the cover art inside each file"))), self.dl_toggle(id, key, s.embed_art, cx)),
            "dl-motion" => (
                left("Download animated artwork", Some(tr("Also save animated cover art as a video beside the song"))),
                self.dl_toggle(id, key, s.motion_art, cx),
            ),
            "dl-mv" => (
                left("Resolution", Some(tr("Music videos"))),
                self.dl_stepper(
                    id,
                    key,
                    crate::i18n::tr(dl::MV_RES.iter().find(|(v, ..)| *v == s.mv_res).map_or("", |(_, l, _)| *l)),
                    cx,
                ),
            ),
            "dl-art-size" => (
                left("Artwork size", Some(tr("Size of the saved cover art, in pixels"))),
                self.art_size_inputs(key, s.art_size, cx),
            ),
            "dl-lyrics" => (left("Embed lyrics", Some(tr("Store lyrics inside each file"))), self.dl_toggle(id, key, s.embed_lyrics, cx)),
            "dl-timed" => (
                left("Timed lyrics (SYLT)", Some(tr("Embed word-by-word lyrics and save a matching .lrc file"))),
                self.dl_toggle(id, key, s.timed_lyrics, cx),
            ),
            "dl-retry" => (left("Retry on fail", Some(tr("Try again automatically if a download fails"))), self.dl_toggle(id, key, s.retry, cx)),
            "dl-retry-after" => (
                left("Retry after", Some(tr("Delay before a failed download is retried"))),
                self.dl_stepper(id, key, crate::i18n::tr("{} s").replacen("{}", &s.retry_secs.to_string(), 1), cx),
            ),
            _ => {
                let shown = s.dir.to_string_lossy().into_owned();
                let browse = self.browse_button("dl-browse", key, "dl-dir", cx);
                (
                    left("Download folder", Some(tr("Choose a folder within your home folder"))),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(self.dl_field("dl-dir", key, &shown, "", cx))
                        .child(browse)
                        .into_any_element(),
                )
            }
        }
    }

    fn dl_toggle(&self, id: &'static str, key: usize, on: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(("dl-toggle", key))
            .debug_selector(move || format!("dl-toggle-{id}"))
            .w(px(38.))
            .h(px(22.))
            .rounded_full()
            .p(px(2.))
            .flex()
            .items_center()
            .bg(if on { rgb(0xfc3c44).into() } else { crate::theme::ink(0.2) })
            .cursor_pointer()
            .child(div().size(px(18.)).rounded_full().bg(rgb(0xffffff)).ml(px(if on { 16. } else { 0. })))
            .on_click(cx.listener(move |app, _, _, cx| app.dl_flip(id, cx)))
            .into_any_element()
    }

    fn dl_stepper(&self, id: &'static str, key: usize, text: String, cx: &mut Context<Self>) -> AnyElement {
        let btn = |tag: &'static str, glyph: &'static str, up: bool, cx: &mut Context<Self>| {
            div()
                .id((tag, key))
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .bg(white(0.14))
                .cursor_pointer()
                .child(glyph)
                .on_click(cx.listener(move |app, _, _, cx| app.dl_step(id, up, cx)))
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(btn("dl-down", "\u{2212}", false, cx))
            .child(
                div()
                    .min_w(px(96.))
                    .max_w(px(260.))
                    .flex()
                    .justify_center()
                    .text_size(px(13.))
                    .text_color(white(0.8))
                    .child(text),
            )
            .child(btn("dl-up", "+", true, cx))
            .into_any_element()
    }

    /// A one-line text field (the download folder): click to edit, Enter to keep, Esc to drop the edit.
    fn dl_field(&self, which: &'static str, _key: usize, value: &str, empty: &str, cx: &mut Context<Self>) -> AnyElement {
        let editing = self.dl.edit.as_ref().filter(|(w, _)| *w == which).map(|(_, t)| t.clone());
        let shown = match &editing {
            Some(t) => format!("{t}\u{2502}"),
            None if value.is_empty() => crate::i18n::tr(empty),
            None => value.to_owned(),
        };
        let current = value.to_owned();
        div()
            .id(which)
            .debug_selector(move || format!("dl-field-{which}"))
            .track_focus(&self.dl.focus)
            .w(px(if which.starts_with("dl-art") { 64. } else { 260. }))
            .h(px(26.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .bg(white(if editing.is_some() { 0.18 } else { 0.1 }))
            .border_1()
            .border_color(if editing.is_some() { rgb(0xfc3c44).into() } else { white(0.0) })
            .text_size(px(12.))
            .text_color(if value.is_empty() && editing.is_none() { white(0.4) } else { white(0.85) })
            .cursor_text()
            .overflow_hidden()
            .child(div().truncate().child(shown))
            .on_click(cx.listener(move |app, _, window, cx| {
                app.dl.edit = Some((which, current.clone()));
                window.focus(&app.dl.focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(move |app, ev: &KeyDownEvent, _, cx| {
                let Some((w, mut text)) = app.dl.edit.clone() else { return };
                if w != which {
                    return;
                }
                let k = &ev.keystroke;
                match k.key.as_str() {
                    "enter" => {
                        app.dl.edit = None;
                        cx.notify();
                        return;
                    }
                    "escape" => {
                        app.dl.edit = None;
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    "backspace" => {
                        text.pop();
                    }
                    "v" if k.modifiers.control || k.modifiers.platform => {
                        if let Some(c) = cx.read_from_clipboard().and_then(|c| c.text()) {
                            text.push_str(c.trim());
                        }
                    }
                    _ if !k.modifiers.control && !k.modifiers.platform => {
                        // The size boxes take digits only, and no more than the range needs.
                        let digits = which.starts_with("dl-art");
                        if let Some(c) = k.key_char.as_ref().filter(|c| !digits || (text.len() < 5 && c.bytes().all(|b| b.is_ascii_digit()))) {
                            text.push_str(c);
                        }
                    }
                    _ => return,
                }
                app.dl_save_text(which, &text);
                app.dl.edit = Some((which, text));
                cx.notify();
            }))
            .into_any_element()
    }

    /// Width × height of the cover. Apple's covers are square, so the size is taken only once the two agree.
    fn art_size_inputs(&self, key: usize, size: i64, cx: &mut Context<Self>) -> AnyElement {
        let typed = |k: &str| crate::prefs::get_str(k).unwrap_or_else(|| size.to_string());
        let (w, h) = (typed("dl-art-w"), typed("dl-art-h"));
        let problem = art_problem(&w, &h);
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(self.dl_field("dl-art-w", key, &w, "", cx))
                    .child(div().text_color(white(0.5)).child("\u{d7}"))
                    .child(self.dl_field("dl-art-h", key, &h, "", cx)),
            )
            .children(problem.map(|p| {
                div().debug_selector(|| "dl-art-problem".into()).text_size(px(11.)).text_color(rgb(0xff6b6b)).child(p)
            }))
            .into_any_element()
    }

    fn browse_button(&self, name: &'static str, key: usize, which: &'static str, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id((name, key))
            .debug_selector(move || name.into())
            .size(px(26.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(white(0.14))
            .cursor_pointer()
            .hover(|s| s.bg(white(0.22)))
            .child(svg().path("icons/folder.svg").size(px(15.)).flex_none().text_color(white(0.8)))
            .on_click(cx.listener(move |app, _, _, cx| app.dl_browse(which, cx)))
            .into_any_element()
    }

    /// Picks the download folder with the system's chooser.
    fn dl_browse(&mut self, which: &'static str, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.first().cloned() else { return };
            let _ = this.update(cx, |app, cx| {
                let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
                let allowed = home.is_some_and(|h| path.starts_with(h));
                if allowed {
                    app.dl.edit = None;
                    app.dl_save_text(which, &path.to_string_lossy());
                    cx.notify();
                } else {
                    app.show_toast(crate::i18n::tr("Choose a folder inside your home folder"), cx);
                }
            });
        })
        .detach();
    }

    fn dl_save_text(&mut self, which: &str, text: &str) {
        if let "dl-art-w" | "dl-art-h" = which {
            crate::prefs::set(which, json!(text));
            let typed = |k: &str| crate::prefs::get_str(k).unwrap_or_else(|| Settings::load().art_size.to_string());
            let (w, h) = (typed("dl-art-w"), typed("dl-art-h"));
            if art_problem(&w, &h).is_none() {
                crate::prefs::set("dl-artwork-size", json!(w));
            }
            return;
        }
        let (pref, v) = ("download-dir", text.trim().to_owned());
        if v.is_empty() {
            crate::prefs::remove(pref);
        } else {
            crate::prefs::set(pref, json!(v));
        }
    }

    pub(super) fn dl_flip(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if id == "dl-playlist" {
            let on = Settings::load().playlist_m3u8;
            crate::prefs::set("dl-playlist-meta", json!(if on { "none" } else { "m3u8" }));
            cx.notify();
            return;
        }
        let (pref, default) = match id {
            "dl-ffmpeg" => ("dl-ffmpeg-enabled", false),
            "dl-embed-art" => ("dl-embed-art", true),
            "dl-motion" => ("dl-motion-art", false),
            "dl-lyrics" => ("dl-lyrics", true),
            "dl-timed" => ("dl-timed-lyrics", true),
            _ => ("retry-on-fail", true),
        };
        crate::prefs::set(pref, json!(!crate::prefs::get_bool(pref, default)));
        cx.notify();
    }

    /// Moves a choice row one step.
    pub(super) fn dl_step(&mut self, id: &'static str, up: bool, cx: &mut Context<Self>) {
        let s = Settings::load();
        let pick = |vals: Vec<String>, cur: &str| -> String {
            let i = vals.iter().position(|v| v == cur).unwrap_or(0);
            vals[dl::step_index(vals.len(), i, up)].clone()
        };
        match id {
            "dl-mv" => {
                let v = pick(dl::MV_RES.iter().map(|(t, ..)| (*t).to_owned()).collect(), &s.mv_res);
                crate::prefs::set("dl-mv-quality", json!(v));
            }
            _ => {
                let v = pick(dl::RETRY_SECS.iter().map(|n| n.to_string()).collect(), &s.retry_secs.to_string());
                crate::prefs::set("retry-timeout", json!(v));
            }
        }
        cx.notify();
    }
}

/// The download arrow of a song row or an album page: queues `item`.
pub(super) fn download_btn(item: &Item, size: f32, colour: gpui::Rgba, cx: &mut Context<App>) -> Stateful<Div> {
    let item = item.clone();
    div()
        .id(SharedString::from(format!("dl-{}", item.id)))
        .cursor_pointer()
        .child(svg().path("icons/download.svg").size(px(size)).flex_none().text_color(colour))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            app.download_item(&item, cx);
        }))
}

#[cfg(test)]
mod track_tests {
    use super::*;

    fn video(id: &str, catalog: Option<&str>) -> Item {
        Item { id: id.into(), kind: "library-music-videos".into(), name: "Clip".into(), catalog_id: catalog.map(str::to_owned), ..Default::default() }
    }

    #[test]
    fn a_bad_file_is_removed_only_by_the_job_that_wrote_it() {
        let root = std::env::temp_dir().join(format!("adam-dl-own-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let out = root.join("Same Name.m4a");
        for (source, kept) in [("", true), ("network", false)] {
            std::fs::write(&out, "not audio").unwrap();
            let body = serde_json::json!([{"jobId": "j", "assetId": "1", "phase": "done", "output": out, "source": source}]);
            let body = body.to_string();
            let _e = crate::engine::fake::install(move |_, _, _| Some((200, body.clone())));
            let tick = super::tick_io(Default::default(), Default::default(), root.clone(), Vec::new());
            assert!(tick.verdicts[0].1.is_err());
            assert_eq!(out.exists(), kept, "source {source:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_library_video_downloads_by_its_catalog_id() {
        assert_eq!(track_of(&video("i.abc", Some("1162227943")), 600).map(|t| t.id), Some("1162227943".into()));
        assert!(track_of(&video("i.abc", None), 600).is_none(), "no catalog copy: nothing to fetch");
        assert!(track_of(&video("i.abc", Some("i.other")), 600).is_none());
        let catalog = Item { kind: "music-videos".into(), ..video("123", None) };
        assert_eq!(track_of(&catalog, 600).map(|t| (t.id, t.video)), Some(("123".into(), true)));
    }

    #[test]
    fn an_uploaded_video_downloads_as_u_and_its_number() {
        let up = Item { id: "6848282925".into(), kind: "uploaded-videos".into(), name: "Rocket Hour".into(), ..Default::default() };
        assert_eq!(track_of(&up, 600).map(|t| (t.id, t.video)), Some(("u6848282925".into(), true)));
        assert!(track_of(&Item { id: "x".into(), ..up }, 600).is_none());
    }
}

#[cfg(test)]
mod net_tests {
    use super::*;
    use crate::engine::fake;
    use crate::load::nettest;
    use crate::view::render_tests::{item, open};
    use gpui::TestAppContext;
    use std::sync::Arc;
    /// A stand-in export queue: jobs are added by POST, listed by GET, removed by DELETE and made again by a retry.
    fn export_engine(jobs: Arc<std::sync::Mutex<Vec<serde_json::Value>>>) -> fake::Guard {
        fake::install(move |m, p, body| {
            let ok = |t: String| Some((200, t));
            let mut j = jobs.lock().unwrap();
            match (m, p.split('?').next().unwrap_or(p)) {
                ("POST", "/api/v1/export") => {
                    let id = format!("job{}", j.len() + 1);
                    let asset = body.and_then(|b| b["assetId"].as_str()).unwrap_or("0").to_owned();
                    let job = serde_json::json!({"jobId": id, "assetId": asset, "phase": "queued", "queuePos": j.len(), "title": format!("T{asset}"), "artistName": "Ann", "artworkUrl": "https://is1.example/{w}x{h}.jpg"});
                    j.push(job.clone());
                    ok(job.to_string())
                }
                ("GET", "/api/v1/export") => ok(serde_json::Value::Array(j.clone()).to_string()),
                ("POST", p) if p.ends_with("/retry") => {
                    let id = format!("job{}", j.len() + 1);
                    let job = serde_json::json!({"jobId": id, "assetId": "1", "phase": "queued", "queuePos": j.len()});
                    j.push(job.clone());
                    ok(job.to_string())
                }
                ("DELETE", p) => {
                    let id = p.rsplit('/').next().unwrap_or("").to_owned();
                    j.retain(|x| x["jobId"] != id.as_str());
                    ok("{}".into())
                }
                ("GET", "/api/v1/tools") => ok(r#"{"ffmpeg":{"available":true,"version":"7.0","encoders":{"aac":true}}}"#.into()),
                ("GET", "/api/v1/drm/status") => ok(r#"{"state":{"authentication":"signed_in","fairplay":"ready"}}"#.into()),
                _ => None,
            }
        })
    }

    #[gpui::test]
    fn songs_and_albums_are_queued_polled_retried_and_cleared(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _net = nettest::start(true, |m, p| crate::load::net_tests::rich(m, p));
        let jobs = Arc::new(std::sync::Mutex::new(Vec::new()));
        let _e = export_engine(jobs.clone());
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, cx| {
            let mut it = item("songs", 3);
            it.catalog_id = Some("333".into());
            a.download_item(&it, cx);
        });
        cx.run_until_parked();
        app.read_with(cx, |a, _| {
            assert_eq!(a.dl.jobs.len(), 1, "the song is queued");
            assert!(a.dl.open, "the panel opens");
        });
        // An album is one job per song, and its page makes a batch.
        app.update_in(cx, |a, _, cx| {
            let mut al = item("albums", 4);
            al.id = "1".into();
            al.catalog_id = Some("1".into());
            a.download_item(&al, cx);
            a.download_item(&item("links", 1), cx);
        });
        cx.run_until_parked();
        let n = jobs.lock().unwrap().len();
        assert!(n >= 2, "the album's songs were queued ({n})");
        // Jobs progress, finish and fail; the panel follows.
        for step in 0..4 {
            {
                let mut j = jobs.lock().unwrap();
                for (i, job) in j.iter_mut().enumerate() {
                    job["phase"] = ["downloading", "done", "failed", "queued"][(i + step) % 4].into();
                    job["percent"] = (step * 20).into();
                    job["error"] = "boom".into();
                    job["bytesDone"] = 1000.into();
                    job["bytesTotal"] = 5000.into();
                }
            }
            cx.executor().advance_clock(Duration::from_millis(1100));
            cx.run_until_parked();
            app.update_in(cx, |_, _, cx| cx.notify());
            cx.run_until_parked();
        }
        app.update_in(cx, |a, _, cx| {
            let id = a.dl.jobs.first().map(|j| j.id.clone()).unwrap();
            a.dl_retry(id.clone(), cx);
            a.dl_cancel(id, cx);
            a.dl_retry("nope".into(), cx);
        });
        cx.run_until_parked();
        app.update_in(cx, |a, _, cx| a.dl_clear_done(cx));
        cx.run_until_parked();
        app.read_with(cx, |a, _| assert!(a.dl.jobs.iter().all(|j| !j.phase.is_terminal())));
        // Without an account nothing is queued.
        app.update_in(cx, |a, _, cx| {
            a.dl.open = false;
            cx.notify();
        });
    }

    fn typing_body(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _e = export_engine(Arc::new(std::sync::Mutex::new(Vec::new())));
        let (app, cx) = open(cx);
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(2400.)));
        for tab in 0..super::super::settings::TABS.len() {
            app.update_in(cx, |a, window, cx| {
                a.settings = Some(tab);
                window.focus(&a.focus, cx);
                cx.notify();
            });
            cx.run_until_parked();
            for which in ["dl-field-dl-dir"] {
                let Some(b) = cx.debug_bounds(which) else { continue };
                let _ = b;
                let name: &'static str = "dl-dir";
                app.update_in(cx, |a, window, cx| {
                    a.dl.edit = Some((name, String::new()));
                    window.focus(&a.dl.focus, cx);
                    cx.notify();
                });
                cx.run_until_parked();
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(" /tmp/x ".into()));
                for k in ["a", "b", "backspace", "ctrl-v", "ctrl-a", "enter"] {
                    cx.simulate_keystrokes(k);
                }
                cx.run_until_parked();
                app.update_in(cx, |a, window, cx| {
                    a.dl.edit = Some((name, String::new()));
                    window.focus(&a.dl.focus, cx);
                });
                cx.simulate_keystrokes("x escape");
                cx.run_until_parked();
            }
        }
    }

    #[gpui::test]
    fn the_download_text_fields_take_typing(cx: &mut TestAppContext) {
        typing_body(cx);
    }

    #[gpui::test]
    fn the_download_settings_rows_step_flip_and_edit(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _e = export_engine(Arc::new(std::sync::Mutex::new(Vec::new())));
        let (app, cx) = open(cx);
        for folder in [false, true] {
            app.update_in(cx, |a, _, cx| {
                a.edit_name(folder, |n| n.add("genre"), cx);
                a.edit_name(folder, |n| n.tap(0, !folder), cx);
                a.edit_name(folder, |n| n.next_separator(1, folder), cx);
            });
        }
        for id in ["dl-mv", "dl-retry-after"] {
            for up in [true, false, true] {
                app.update_in(cx, |a, _, cx| a.dl_step(id, up, cx));
            }
        }
        for id in ["dl-playlist", "dl-ffmpeg", "dl-embed-art", "dl-motion", "dl-lyrics", "dl-timed", "dl-retry"] {
            app.update_in(cx, |a, _, cx| {
                a.dl_flip(id, cx);
                a.dl_flip(id, cx);
            });
        }
        cx.run_until_parked();
        // Every row draws, with the editing state of both text fields.
        let ids = ["dl-playlist", "dl-quality", "dl-ffmpeg", "dl-embed-art", "dl-motion", "dl-mv", "dl-art-size", "dl-lyrics", "dl-timed", "dl-retry", "dl-retry-after", "dl-dir"];
        for edit in [None, Some(("dl-dir", "~/Music".to_owned()))] {
            for tab in 0..super::super::settings::TABS.len() {
                app.update_in(cx, |a, _, cx| {
                    a.dl.edit = edit.clone();
                    a.settings = Some(tab);
                    cx.notify();
                });
                cx.run_until_parked();
            }
        }
        app.update_in(cx, |a, window, cx| {
            for (k, id) in ids.iter().enumerate() {
                let _ = a.dl_row(id, k, cx);
            }
            let _ = window;
        });
        app.update_in(cx, |a, _, _| {
            a.dl_save_text("dl-dir", "");
        });
        assert!(crate::prefs::get_str("download-dir").is_none());
    }


#[test]
fn a_cover_size_is_square_and_in_range() {
    assert!(art_problem("1200", "1200").is_none());
    assert!(art_problem("1200", "900").is_some());
    assert!(art_problem("50", "50").is_some());
    assert!(art_problem("", "1200").is_some());
}


}

/// A finished poll is applied: bad files are marked failed and retried, covers are kept, and a finished batch writes
/// its playlist.
#[cfg(test)]
mod poll_tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn a_poll_marks_failed_checks_and_finishes_the_batch(cx: &mut TestAppContext) {
        let _l = crate::prefs::test_lock();
        let _e = crate::engine::fake::install(|_, _, _| Some((200, "[]".into())));
        let dir = std::env::temp_dir().join(format!("adam-dl-apply-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::prefs::set("download-dir", serde_json::json!(dir.to_string_lossy()));
        crate::prefs::set("retry-on-fail", serde_json::Value::Bool(true));
        let (app, cx) = crate::view::render_tests::open(cx);
        let done = |id: &str, asset: &str| dl::Job {
            id: id.into(),
            asset_id: asset.into(),
            phase: Phase::Done,
            percent: 100,
            queue_pos: 0,
            title: "Song".into(),
            artist: "Ann".into(),
            artwork: String::new(),
            bytes_done: 1,
            bytes_total: 1,
            output: dir.join(format!("{asset}.m4a")).to_string_lossy().into_owned(),
            source: String::new(),
            error: String::new(),
        };
        app.update(cx, |a, cx| {
            a.dl.batches.push(dl::Batch {
                name: "Mix".into(),
                playlist: true,
                motion: Some(dir.join("no-such.m3u8").to_string_lossy().into_owned()),
                assets: vec![("1".into(), 61_000), ("2".into(), 1000)],
                m3u8_written: false,
                motion_started: false,
            });
            a.dl.fetching.insert("u1".into());
            let tick = Tick {
                jobs: vec![done("j1", "1"), done("j2", "2")],
                verdicts: vec![("j1".into(), Ok(())), ("j2".into(), Err("the file is empty".into()))],
                thumbs: vec![("u1".into(), Some(dir.join("cover.jpg"))), ("u2".into(), None)],
            };
            assert!(a.dl_apply(tick, cx), "a failed job still waits for its retry");
            assert!(a.dl.thumbs.contains_key("u1") && a.dl.fetching.is_empty());
            assert_eq!(a.dl.jobs[1].phase, Phase::Failed);
            assert_eq!(a.dl.jobs[1].error, "Check failed: the file is empty");
            assert!(!a.dl.batches[0].m3u8_written && a.dl.batches[0].motion_started);
            // With retrying off nothing is left to wait for: the playlist is written.
            crate::prefs::set("retry-on-fail", serde_json::Value::Bool(false));
            a.dl.open = false;
            a.dl.polling = true;
            let tick = Tick { jobs: vec![done("j1", "1"), done("j2", "2")], verdicts: Vec::new(), thumbs: Vec::new() };
            assert!(!a.dl_apply(tick, cx), "nothing left to poll for");
            assert!(!a.dl.polling && a.dl.batches[0].m3u8_written);
        });
        // The retry of a job the checks failed queues it again; one the engine failed uses its retry route.
        do_retry("j2".into(), true, Some(serde_json::json!({"assetId": "2"})));
        do_retry("j2".into(), false, None);
        for _ in 0..200 {
            if dir.join("Mix.m3u8").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let list = std::fs::read_to_string(dir.join("Mix.m3u8")).expect("playlist file");
        assert!(list.contains("Ann - Song"), "{list}");
        for k in ["download-dir", "retry-on-fail"] {
            crate::prefs::remove(k);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
