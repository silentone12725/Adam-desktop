//! The window, laid out like the web player: a 260 px sidebar, the page, and the floating player bar.
//! Sizes, colours and spacing are read from the running web app (see `SHELL.md`).

use crate::theme::*;
use std::sync::Arc;
use std::time::Duration;

use bad_apple_ampapi::pages::{Item, Section, SectionKind};
use gpui::{
    Animation, AnimationExt, Context, Div, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ObjectFit, ParentElement, Render, Rgba, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage,
    Window, div, img, pulsating_between, rgb, rgba, svg,
};

mod downloads;
mod figma;
mod mini;
mod pip;
mod scroll;
mod history;
mod autoplay;
mod lazy;
mod framing;
mod shared_faces;
mod soft_head;
mod audio_settings;
mod backup;
mod dropdown;
mod eq_ui;
mod keyboard;
mod keys;
mod mv_local;
mod names;
mod lyric_script;
mod np_background;
mod now_playing;
mod gapless;
mod local_files;
mod mv;
mod resume;
mod session;
mod queue_rules;
mod library_actions;
mod settings;
mod update_ui;
mod tray_menu;
mod wheel;
pub mod shell;
mod signin;
mod signin_sheet;
mod consent;
mod device_notice;
pub(crate) mod steppers;
mod caption;
#[cfg(test)]
mod render_tests;
#[cfg(test)]
mod size_tests;
#[cfg(test)]
mod net_tests;
#[cfg(test)]
mod figma_tests;
#[cfg(test)]
mod flow_tests;
#[cfg(test)]
mod tests;
use signin::SignIn;

use crate::load::{self, Loaded, Source};
use crate::activity;
use crate::social;

const SIDEBAR_BORDER: u32 = 0x3b3b3b;
const ACTIVE: u32 = 0x552325;
const PINK: u32 = 0xfb5c74;
const ACCENT: u32 = 0xfc3c44;
/// "Bad Apple Inter" (stock Inter, SIL Open Font License, retuned by `tools/tune-inter.py` to SF Pro's cap height, line box and
/// advance widths; shipped in `assets/fonts`) is the face of the app. SF Pro is used instead when it is
/// installed or supplied in a `fonts` folder, unless `ADAM_FONT=inter` asks for Inter regardless.
static SF_PRO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn font() -> &'static str {
    if SF_PRO.load(std::sync::atomic::Ordering::Relaxed) { "SF Pro Text" } else { "Adam Inter" }
}

/// The display cut, from 20 px up (Apple's own split, kept for Inter).
pub(crate) fn font_display() -> &'static str {
    if SF_PRO.load(std::sync::atomic::Ordering::Relaxed) { "SF Pro Display" } else { "Adam Inter Display" }
}

const INTER: [&[u8]; 8] = [
    include_bytes!("../assets/fonts/AdamInter-Regular.otf"),
    include_bytes!("../assets/fonts/AdamInter-Medium.otf"),
    include_bytes!("../assets/fonts/AdamInter-SemiBold.otf"),
    include_bytes!("../assets/fonts/AdamInter-Bold.otf"),
    include_bytes!("../assets/fonts/AdamInterDisplay-Regular.otf"),
    include_bytes!("../assets/fonts/AdamInterDisplay-Medium.otf"),
    include_bytes!("../assets/fonts/AdamInterDisplay-SemiBold.otf"),
    include_bytes!("../assets/fonts/AdamInterDisplay-Bold.otf"),
];

/// Registers Inter, then SF Pro from a `fonts` folder next to the program or in Bad Apple's config directory (Apple's files are
/// supplied by the user's build or install, never kept in the repository), and records whether SF Pro is then available.
pub(crate) fn load_fonts(cx: &mut gpui::App) {
    let _ = cx.text_system().add_fonts(INTER.iter().map(|b| std::borrow::Cow::Borrowed(*b)).collect());
    let mut dirs = vec![bad_apple_appdir::config().join("fonts")];
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join("fonts"))) {
        dirs.insert(0, d);
    }
    dirs.extend(crate::bundled::fallback_fonts());
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut faces: Vec<std::borrow::Cow<'static, [u8]>> = Vec::new();
        for e in rd.flatten() {
            let ok = e.path().extension().and_then(|x| x.to_str()).is_some_and(|x| matches!(x, "otf" | "ttf" | "ttc"));
            if let (true, Ok(b)) = (ok, std::fs::read(e.path())) {
                faces.push(b.into());
            }
        }
        if !faces.is_empty() {
            let _ = cx.text_system().add_fonts(faces);
        }
    }
    let has = cx.text_system().all_font_names().iter().any(|n| n == "SF Pro Text");
    let inter_only = std::env::var("ADAM_FONT").is_ok_and(|v| v.eq_ignore_ascii_case("inter"));
    SF_PRO.store(has && !inter_only, std::sync::atomic::Ordering::Relaxed);
}

fn text() -> Rgba {
    tok(LABEL)
}

fn muted() -> Rgba {
    tok(LABEL_2)
}

/// The touchpad travel, in px, after which a gesture's direction no longer changes.
const SETTLED: f32 = 10.;

/// A touchpad gesture over a sideways row.
struct RowSwipe {
    key: String,
    at: std::time::Instant,
    /// How far the fingers have gone, sideways and up or down.
    travel: (f32, f32),
    /// Which way it goes, once settled.
    sideways: Option<bool>,
    speed: f32,
}

/// The drawn pictures of an artist's header: the framed one, if it was framed, and the soft lower edge.
#[derive(Clone, Default)]
struct HeadPictures {
    sharp: Option<std::sync::Arc<gpui::RenderImage>>,
    soft: Option<std::sync::Arc<gpui::RenderImage>>,
}

pub struct App {
    source: Source,
    state: State,
    /// Where Back goes.
    trail: Vec<Source>,
    signed_in: bool,
    /// Signed in through the Electron app's web token alone, so the Sign In button stays for lossless.
    web_only: bool,
    playlists: Vec<(String, String)>,
    account: String,
    query: String,
    focus: FocusHandle,
    /// Held by the window itself, so shortcuts work when nothing else has the keyboard.
    shell: FocusHandle,
    /// Bumped on every finished load, so a page fades in again.
    generation: usize,
    /// Bumped by every ask for a page: an older answer for the same page (after signing out, say) is dropped.
    fetch_gen: u64,
    /// Search the user's library rather than the catalog.
    library_scope: bool,
    recent: Vec<Recent>,
    /// The text cursor's blink: whether it is lit, and whether the last frames drew one (nothing ticks without one).
    /// Asked to sign out and not yet confirmed.
    confirm_sign_out: bool,
    caret_on: bool,
    caret_drawn: std::cell::Cell<bool>,
    /// The soft copy of the artist header's picture, and the shape it was asked for.
    soft_head: std::cell::RefCell<(Option<soft_head::Shape>, HeadPictures)>,
    /// The faces found in header pictures, by file; `None` while one is being looked at.
    faces: std::cell::RefCell<std::collections::HashMap<std::path::PathBuf, Option<std::sync::Arc<framing::Faces>>>>,
    /// Draw the Figma redesign (default) rather than the web-player layout (`--classic`).
    redesign: bool,
    sidebar_open: bool,
    /// The user opened the sidebar in a window narrow enough to hide it by default.
    sidebar_pinned: bool,
    /// Frames of the animated portrait cards, by item id, and the frame being shown.
    /// Live players of the animated cards that are on screen, by card key (at most the "Animated covers" setting).
    players: std::collections::HashMap<String, crate::banner::Banner>,
    ticking: bool,
    /// The live player of Home's page-wide banner, and the frame count last drawn.
    banner: Option<crate::banner::Banner>,
    /// Decoded pictures, capped (see `crate::pictures`).
    pictures: Option<gpui::Entity<crate::pictures::Pictures>>,
    /// The open music-video player, if any.
    pub(crate) mv: Option<mv::MvState>,
    /// Counts the video players opened, so that what was started for an earlier one stops.
    mv_serial: u64,
    banner_seen: u64,
    /// The station the queue came from: its songs are endless, so the queue is refilled before it runs out.
    station: Option<String>,
    /// Set when a station gave nothing new: no more is asked of it before this.
    station_retry: Option<std::time::Instant>,
    station_fetching: bool,
    live_seen: u64,
    /// The window's device-pixel ratio, as of the last draw.
    win_scale: f32,
    /// Sideways scroll offset of each row (negative), and the window width, for clamping it.
    rows: std::collections::HashMap<String, f32>,
    /// Bumped by every paging click, so a newer slide replaces one still running.
    row_gen: u64,
    /// Where an arrow's slide is heading, so a second click counts from there.
    row_to: Option<(String, f32)>,
    /// The trackpad gesture over a row: the row, its last event, whether it runs sideways, and its speed.
    row_swipe: Option<RowSwipe>,
    /// The shelf the pointer is over, and the shelf whose arrow it is on (the arrow shows while either holds).
    row_hover: Option<String>,
    pill_hover: Option<String>,
    view_w: f32,
    view_h: f32,
    /// The open menu came from the player bar: it opens upward and has no Play (the song is playing).
    menu_bar: bool,
    /// Pages seen lately, so Back and re-opening are instant.
    pages: Vec<(Source, std::time::Instant, Arc<Loaded>)>,
    /// The open results came from typing, not Enter: they are not added to "Recently Searched".
    live: bool,
    /// Counts keystrokes, so only the last one of a burst searches.
    typing: usize,
    /// The search box's dropdown: what Apple suggests, and the highlighted row.
    hints: Option<Arc<load::Hints>>,
    /// The keystroke whose answer is on show; older answers are ignored.
    hints_shown: usize,
    hint_sel: Option<usize>,
    hints_open: bool,
    /// The context menu: where it was opened and for which item.
    menu: Option<(gpui::Point<gpui::Pixels>, Item)>,
    /// The "Add to Playlist" submenu is open.
    menu_sub: bool,
    /// The track the engine is playing, if any.
    now: Option<Now>,
    /// Bumped for every track started, so an old poll loop stops.
    play_gen: usize,
    /// The page's scroll position, and the glide left after the wheel stops (px per frame).
    page_scroll: gpui::ScrollHandle,
    settings_scroll: gpui::ScrollHandle,
    /// The list being scrolled, and the positions of those that have none of their own.
    glide: Option<scroll::Glide>,
    /// A restart from the tray was asked for: the session is not saved on the way out.
    fresh_start: bool,
    places: scroll::Places,
    /// The page-wide banner was built in the last draw.
    banner_shown: bool,
    /// The window did not have the focus at its last draw: moving covers hold their picture.
    away: bool,
    scrollers: std::cell::RefCell<std::collections::HashMap<&'static str, gpui::ScrollHandle>>,
    gliding: bool,
    /// The Songs page: its filter text, the focus of that box, the sort (column, ascending) and whether the menu is open.
    /// The headphone search of Settings, when open, and the output devices the platform lists.
    eq: eq_ui::EqUi,
    audio_devices: Vec<(String, String)>,
    /// The list of output devices is showing under its row.
    drop: dropdown::Dropdown,
    /// The updater, the open time wheel, and the button that opens it.
    upd: update_ui::Updating,
    wheel: Option<wheel::Wheel>,
    upd_time_focus: gpui::FocusHandle,
    /// The controls of the Settings sheet the keyboard walks.
    stops: keyboard::Stops,
    /// The device identity, once Settings has read it.
    identity: Option<crate::engine::Identity>,
    /// The link schemes the system opens with this app.
    link_active: Vec<&'static str>,
    /// The shortcut waiting for its new key.
    key_capture: Option<&'static str>,
    /// Forget This Device was pressed once: the next press does it.
    forget_armed: bool,
    /// The next song held behind the one playing (gapless and crossfade).
    gapless: gapless::Gapless,
    songs_q: String,
    /// What is typed into "Search Artist": narrows the artist page on screen.
    artist_q: String,
    songs_focus: FocusHandle,
    songs_sort: (u8, bool),
    sort_menu: bool,
    /// Folders of the Local Files tree opened or closed by hand (the chosen ones start open, those inside closed).
    local_toggled: std::collections::HashSet<String>,
    /// Whether the list of hidden local folders is opened out.
    local_hidden_open: bool,
    /// The width of the Local Files folder tree, which its divider drags.
    local_tree_w: f32,
    /// The folder of the Local Files page being looked into.
    local_at: Option<String>,
    /// The tags of the local files shown in its table; `None` while they are being read.
    local_tags: std::collections::HashMap<String, Option<crate::local::Details>>,
    /// The folder the table shows, as a page of songs; made again when the folder or its tags change.
    local_page: Option<(String, Arc<Loaded>)>,
    /// The tags of every listed file that the search looks in.
    local_index: crate::local::Index,
    /// The listing the index was last filled for, and the task filling it.
    local_indexing: Option<(Arc<bad_apple_ampapi::pages::Page>, gpui::Task<()>)>,
    /// The page generation that has already faded in, when Now Playing hid it.
    faded: Option<usize>,
    songs_order: Option<figma::SongsOrder>,
    /// A short message shown over the window, and a counter so an old timer does not clear a newer one.
    toast: Option<String>,
    /// The songs that play after this one (the list the song was started from), and where in it we are.
    queue: Vec<Item>,
    queue_pos: usize,
    /// The other lists played, around the current one (`queue`).
    session: session::Session,
    /// The track reloaded after its stream broke, and how many times.
    retried: Option<(String, u8)>,
    /// The menu (by where it was opened) that already asked Apple about its item.
    rating_asked: Option<gpui::Point<gpui::Pixels>>,
    /// Suggested less: the menu then offers to take it back.
    disliked: std::collections::HashSet<String>,
    /// The menu (by where it was opened) whose Delete from Library waits for a second click.
    delete_armed: Option<gpui::Point<gpui::Pixels>>,
    /// The song row the pointer is on.
    pointed: Option<String>,
    shuffle: bool,
    /// The queue positions played since shuffle began, so Previous can go back through them.
    shuffle_trail: Vec<usize>,
    /// Queue indices asked for with Play Next, in order: under shuffle they come before anything it draws.
    up_next: Vec<usize>,
    /// 0 off, 1 all, 2 one.
    repeat: u8,
    muted: bool,
    volume: i64,
    vol_open: bool,
    vol_bar: gpui::Bounds<gpui::Pixels>,
    /// Where the player bar's speaker is, so a click on it is not taken for one outside the volume popover.
    vol_button: gpui::Bounds<gpui::Pixels>,
    /// The right-hand panel: 0 closed, 1 Up next, 2 Lyrics.
    panel: u8,
    /// The station autoplay took songs from, and the songs it added to the queue.
    autoplay_id: Option<String>,
    autoplay_added: std::collections::HashSet<String>,
    /// The Up next panel shows what was played, not what comes next.
    queue_history_tab: bool,
    /// The covers of the songs listed in that panel, by picture address; `None` while one is fetched (or failed).
    lazy: lazy::Lazy,
    panel_art: std::collections::HashMap<String, Option<std::path::PathBuf>>,
    lyrics: Vec<load::LyricLine>,
    /// 0 nothing asked, 1 loading, 2 done.
    lyrics_state: u8,
    lyric_scroll: gpui::ScrollHandle,
    /// When the lyrics were last drawn: the glide to the sung line goes by the time since.
    lyric_scrolled: std::time::Instant,
    /// When the listener last scrolled the lyrics; following the song waits a while after that.
    lyric_held: Option<std::time::Instant>,
    lyric_cur: usize,
    /// The lyrics are still gliding to their place, so the next frame is needed.
    lyric_moving: bool,
    /// What Apple is asking while music plays, with its buttons.
    notice: Option<bad_apple_drm::notice::Notice>,
    /// The full-window Now Playing view.
    np: now_playing::NowPlaying,
    /// The pointer is over the player bar's song area (it then shows the times).
    bar_hover: bool,
    /// How the track now playing reaches the speakers, for the lossless badge and its tooltip.
    quality: Option<crate::engine::Quality>,
    quality_hover: bool,
    /// The MPRIS service (None in tests, and when there is no session bus).
    mpris: Option<crate::mpris::Mpris>,
    /// Where the progress bar was last laid out, for seeking.
    bar: gpui::Bounds<gpui::Pixels>,
    /// Favourite changes made here, over what the page loaded (song id -> favourite).
    loved: std::collections::HashMap<String, bool>,
    toast_gen: usize,
    /// The sign-in screen, while it is open.
    signin: Option<SignIn>,
    /// The usage-statistics question, until answered.
    consent: Option<consent::Consent>,
    /// A sign-in on Apple's web page is waiting; set it to give up.
    web_waiting: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    signin_gen: usize,
    /// Apple's questions that were cancelled or answered with Retry: never asked again, even by a new sheet.
    signin_dismissed: std::collections::HashSet<u64>,
    /// The sheet opened by itself and should take the keyboard at the next draw.
    signin_focus: bool,
    /// Settings was opened for the engine's request for credentials, once per request.
    asked_credentials: bool,
    /// The last DRM status seen, so only changes are acted on.
    drm_seen: String,
    /// What the sheet sent, saved once Apple accepts it: (email, password, remember).
    signin_pending: Option<(String, String, bool)>,
    /// The account circle's popover is open.
    acct_menu: bool,
    /// The open Settings tab.
    settings: Option<usize>,
    toggles: std::collections::HashMap<&'static str, bool>,
    /// The Downloads button's panel and queue.
    dl: downloads::Dl,
    /// Engine status lines and the song cache, as the Settings rows show them.
    engine_lines: Vec<(&'static str, String)>,
    /// What the outside services were last told about the playing song.
    social: Option<SocialState>,
    cache_info: Option<crate::engine::CacheInfo>,
    /// The tray, the mini player and the hidden-window state.
    desk: shell::Desk,
    /// Which tab of the search results is open (tabbed layout).
    search_tab: usize,
    /// The music-video cache, as the Settings rows show it.
    mv_cache: Option<crate::engine::MvCache>,
    /// The engine's library store, as the Settings rows show it, and whether a sync is running.
    library: Option<crate::engine::LibraryStatus>,
    library_busy: bool,
    /// After Resume on launch: the restored song and where to seek once its first Play opens it.
    pending_seek: Option<(String, i64)>,
}

/// Where the reports to Discord, Last.fm and ListenBrainz stand for the playing song.
struct SocialState {
    id: String,
    playing: bool,
    scrobbled: bool,
    played_ms: i64,
    started_unix: i64,
    at: std::time::Instant,
    len_ms: i64,
    /// Where the song was last seen, for the play-activity end event.
    pos_ms: i64,
}

/// The album of the song playing: the queued item's, else the second part of an "Artist — Album" subtitle.
fn album_name(album: Option<&str>, subtitle: &str) -> String {
    let album = album.filter(|a| !a.is_empty());
    let album = album.or_else(|| subtitle.split_once(" — ").map(|(_, a)| a));
    album.unwrap_or_default().to_owned()
}

/// What the player bar shows.
#[derive(Clone)]
struct Now {
    id: String,
    name: String,
    subtitle: String,
    art: Option<std::path::PathBuf>,
    playing: bool,
    pos_ms: i64,
    /// A seek the engine has not reached yet: where to, and since when. Readings are ignored until it gets there.
    seeking: Option<(i64, std::time::Instant)>,
    /// When `pos_ms` was read, so the position can be carried forward between engine polls.
    pos_at: std::time::Instant,
    len_ms: i64,
    /// Waiting for the engine to open the track (the first one also starts the engine).
    loading: bool,
    error: Option<String>,
}

impl Now {
    /// Takes an engine reading without letting the clock step back. Readings lag a little behind the real position,
    /// so jumping to each one would make the lyrics' fill rewind; instead the clock is nudged forward when the engine
    /// is ahead, left alone when it is slightly behind, and only reset after a real jump (a seek, a stall).
    fn sync_to(&mut self, reading: i64, playing: bool) {
        if let Some((target, since)) = self.seeking {
            // Until the engine reaches the seek target (or gives up after a few seconds), its readings are stale.
            if (reading - target).abs() < 1500 || since.elapsed().as_millis() > 4500 {
                self.seeking = None;
            } else {
                return;
            }
        }
        let live = self.live_pos();
        let was = self.playing;
        let next = if !playing || !was || (reading - live).abs() > 900 {
            reading
        } else if reading > live {
            live + (reading - live) / 4
        } else {
            live
        };
        self.pos_ms = next;
        self.pos_at = std::time::Instant::now();
    }

    /// The playback position now: the last engine reading carried forward while playing.
    fn live_pos(&self) -> i64 {
        if self.playing {
            let p = self.pos_ms + self.pos_at.elapsed().as_millis() as i64 * crate::engine::playback_rate() / 100;
            if self.len_ms > 0 { p.min(self.len_ms) } else { p }
        } else {
            self.pos_ms
        }
    }
}

/// The catalog song id to play for `item`: its own, or for an album or playlist the first track's.
fn song_id(item: &Item) -> Option<String> {
    let from_play = |k: &str| item.play.as_ref()?.get(k)?.as_str().map(str::to_owned);
    from_play("catalogId")
        .or_else(|| item.catalog_id.clone())
        .or_else(|| from_play("id"))
        .filter(|id| id.chars().all(|c| c.is_ascii_digit()))
}

/// Launch at login is on (an autostart entry exists).
pub fn login_enabled() -> bool {
    crate::autostart::enabled()
}

fn recent_file() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("adam-native").join("recent-searches.json")
}

/// The saved "Recently Searched" (empty when there is none or the file is unreadable).
fn load_recent() -> Vec<Recent> {
    #[cfg(test)]
    return Vec::new();
    #[cfg(not(test))]
    {
        let Some(v) = std::fs::read_to_string(recent_file())
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            return Vec::new();
        };
        let text = |r: &serde_json::Value, k: &str| r[k].as_str().unwrap_or_default().to_owned();
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter(|r| r["term"].as_str().is_some_and(|t| !t.is_empty()))
                    .take(8)
                    .map(|r| Recent {
                        term: text(r, "term"),
                        name: text(r, "name"),
                        subtitle: text(r, "subtitle"),
                        art: r["art"].as_str().map(std::path::PathBuf::from).filter(|p| p.exists()),
                        artist: r["artist"].as_str().map(str::to_owned),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn save_recent(list: &[Recent]) {
    if cfg!(test) {
        return;
    }
    let v: Vec<serde_json::Value> = list
        .iter()
        .map(|r| {
            serde_json::json!({
                "term": r.term, "name": r.name, "subtitle": r.subtitle, "artist": r.artist,
                "art": r.art.as_ref().map(|p| p.to_string_lossy().into_owned()),
            })
        })
        .collect();
    let f = recent_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, serde_json::Value::Array(v).to_string());
}

/// A search that was opened, kept for "Recently Searched".
#[derive(Clone)]
struct Recent {
    term: String,
    name: String,
    subtitle: String,
    art: Option<std::path::PathBuf>,
    /// The catalog id, when the card is an artist: it opens their page instead of searching again.
    artist: Option<String>,
}

enum State {
    Loading,
    Ready(Arc<Loaded>),
    Failed(SharedString),
}

/// The playlists opened, with how often: what is read ahead at the start.
const OPENED: &str = "playlist_opens";
/// How many of them are read ahead.
const SYNCED: usize = 8;

// Tests share one set of saved choices and run side by side: only a test about keeping the level may touch it.
#[cfg(test)]
thread_local!(static KEEP_VOLUME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

fn keeps_volume() -> bool {
    #[cfg(test)]
    return KEEP_VOLUME.get();
    #[cfg(not(test))]
    true
}

/// The level the last session left, and tells the player's side of it before anything plays.
fn saved_volume() -> i64 {
    if !keeps_volume() {
        return 100;
    }
    let level = crate::prefs::get_i64("volume", 100).clamp(0, 100);
    crate::engine::remember_volume(if crate::prefs::get_bool("muted", false) { 0 } else { level });
    level
}

fn count_opened(id: &str, name: &str) {
    let mut all = crate::prefs::get(OPENED).and_then(|v| v.as_object().cloned()).unwrap_or_default();
    let n = all.get(id).and_then(|e| e["n"].as_u64()).unwrap_or(0) + 1;
    all.insert(id.to_owned(), serde_json::json!({ "n": n, "name": name }));
    crate::prefs::set(OPENED, all.into());
}

/// The ids and names of the playlists opened more than once, the most opened first.
fn most_opened() -> Vec<(String, String)> {
    let all = crate::prefs::get(OPENED).and_then(|v| v.as_object().cloned()).unwrap_or_default();
    let mut found: Vec<(u64, String, String)> = all
        .into_iter()
        .filter_map(|(id, e)| Some((e["n"].as_u64()?, id, e["name"].as_str()?.to_owned())))
        .filter(|e| e.0 > 1)
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.into_iter().take(SYNCED).map(|(_, id, name)| (id, name)).collect()
}

impl App {
    pub fn focus_shell(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.shell, cx);
    }

    /// The state of a fresh window, with no loading and no engine: what `new` builds on, and what the tests use.
    fn bare(source: Source, signed_in: bool, account: String, cx: &mut Context<Self>) -> App {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(530)).await;
            let alive = this.update(cx, |app, cx| {
                // A question Apple raised while playing is put up once it is seen, and taken down once it is gone.
                // Looked for here because this ticker runs on every page, loaded or not.
                let notice = bad_apple_drm::notice::pending();
                if notice != app.notice {
                    app.notice = notice;
                    cx.notify();
                }
                if app.caret_drawn.replace(false) {
                    app.caret_on = !app.caret_on;
                    cx.notify();
                }
            });
            if alive.is_err() {
                return;
            }
        })
        .detach();
        App {
            source: source.clone(),
            state: State::Loading,
            trail: Vec::new(),
            signed_in,
            web_only: false,
            playlists: Vec::new(),
            account,
            query: match &source {
                Source::Search(t) => t.clone(),
                _ => String::new(),
            },
            focus: cx.focus_handle(),
            shell: cx.focus_handle(),
            generation: 0,
            fetch_gen: 0,
            library_scope: false,
            recent: load_recent(),
            confirm_sign_out: false,
            caret_on: true,
            caret_drawn: Default::default(),
            soft_head: Default::default(),
            faces: Default::default(),
            redesign: !std::env::args().any(|a| a == "--classic"),
            sidebar_open: true,
            sidebar_pinned: false,
            players: Default::default(),
            ticking: false,
            banner: None,
            pictures: None,
            banner_seen: 0,
            station: None,
            station_retry: None,
            station_fetching: false,
            live_seen: 0,
            win_scale: 1.,
            rows: Default::default(),
            row_gen: 0,
            row_to: None,
            row_swipe: None,
            row_hover: None,
            pill_hover: None,
            view_w: 1200.,
            view_h: 800.,
            menu_bar: false,
            pages: Vec::new(),
            live: false,
            typing: 0,
            hints: None,
            hints_shown: 0,
            hint_sel: None,
            hints_open: false,
            menu: None,
            menu_sub: false,
            now: None,
            play_gen: 0,
            page_scroll: gpui::ScrollHandle::new(),
            settings_scroll: gpui::ScrollHandle::new(),
            glide: None,
            fresh_start: false,
            places: Default::default(),
            banner_shown: false,
            away: false,
            scrollers: Default::default(),
            gliding: false,
            eq: Default::default(),
            audio_devices: Vec::new(),
            drop: Default::default(),
            upd: update_ui::Updating::new(crate::update::install::Kind::Manual),
            wheel: None,
            upd_time_focus: cx.focus_handle(),
            stops: Default::default(),
            identity: None,
            link_active: Vec::new(),
            key_capture: None,
            forget_armed: false,
            gapless: gapless::Gapless::default(),
            songs_q: String::new(),
            artist_q: String::new(),
            songs_focus: cx.focus_handle(),
            songs_sort: figma::saved_songs_sort(),
            sort_menu: false,
            local_toggled: Default::default(),
            local_hidden_open: false,
            local_tree_w: crate::prefs::get_f64(local_files::TREE_PREF).map_or(local_files::TREE_WIDTH, |w| w as f32),
            local_at: None,
            local_tags: Default::default(),
            local_page: None,
            local_index: Default::default(),
            local_indexing: None,
            songs_order: None,
            faded: None,
            toast: None,
            queue: Vec::new(),
            queue_pos: 0,
            session: session::Session::default(),
            retried: None,
            pointed: None,
            rating_asked: None,
            disliked: Default::default(),
            delete_armed: None,
            shuffle: false,
            shuffle_trail: Vec::new(),
            up_next: Vec::new(),
            repeat: 0,
            muted: keeps_volume() && crate::prefs::get_bool("muted", false),
            volume: saved_volume(),
            mv: None,
            mv_serial: 0,
            vol_open: false,
            vol_bar: Default::default(),
            vol_button: Default::default(),
            panel: 0,
            queue_history_tab: false,
            autoplay_id: None,
            autoplay_added: Default::default(),
            lazy: Default::default(),
            panel_art: Default::default(),
            lyrics: Vec::new(),
            lyrics_state: 0,
            lyric_scroll: Default::default(),
            lyric_scrolled: std::time::Instant::now(),
            lyric_held: None,
            lyric_cur: usize::MAX,
            lyric_moving: false,
            notice: None,
            np: Default::default(),
            bar_hover: false,
            quality: None,
            quality_hover: false,
            mpris: None,
            bar: Default::default(),
            loved: Default::default(),
            toast_gen: 0,
            signin: None,
            consent: None,
            web_waiting: None,
            signin_gen: 0,
            signin_dismissed: Default::default(),
            signin_focus: false,
            asked_credentials: false,
            drm_seen: String::new(),
            signin_pending: None,
            acct_menu: false,
            settings: None,
            toggles: Default::default(),
            dl: downloads::Dl::new(cx),
            engine_lines: Vec::new(),
            social: None,
            cache_info: None,
            desk: Default::default(),
            search_tab: 0,
            mv_cache: None,
            library: None,
            library_busy: false,
            pending_seek: None,
        }
    }

    pub fn new(source: Source, cx: &mut Context<Self>) -> App {
        // The imported stylesheet's variables, kept with the other choices.
        crate::theme::set_css(&crate::prefs::get_str("custom_css").unwrap_or_default());
        let signed_in = load::signed_in();
        let mut app = App::bare(source.clone(), signed_in, load::account_name(), cx);
        app.web_only = load::web_only();
        app.restore_resume(cx);
        app.start_updates(cx);
        app.consent = consent::Consent::needed();
        // The session is saved as the app closes, whatever way it closes.
        cx.on_app_quit(|app, _| {
            app.save_resume_now();
            crate::tray::remove_icon();
            // A Windows logoff ends the process as soon as these have run: `main` is not returned to.
            #[cfg(windows)]
            crate::engine::shutdown();
            async {}
        })
        .detach();
        app.refresh_account(cx);
        app.start_library_sync(false, cx);
        app.sync_library_hourly(cx);
        app.sign_in_again(cx);
        app.watch_drm(cx);
        // The daily telemetry ping, for those who said yes: it looks whether one is due at start and hourly.
        cx.spawn(async move |this, cx| {
            // The window reports the screens with its first frame.
            cx.background_executor().timer(Duration::from_secs(10)).await;
            while this.upgrade().is_some() {
                cx.background_executor()
                    .spawn(async { crate::telemetry::maybe_ping(&crate::telemetry::Curl) })
                    .await;
                cx.background_executor().timer(Duration::from_secs(3600)).await;
            }
        })
        .detach();
        if std::env::args().any(|a| a == "--signin") {
            // For looking at the screen: it opens on its own.
            app.signin = Some(SignIn::new());
        }
        if std::env::var_os("ADAM_NO_MPRIS").is_none() {
            if let Some((m, rx)) = crate::mpris::Mpris::start() {
                app.mpris = Some(m);
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_millis(120)).await;
                        let alive = this
                            .update(cx, |app, cx| {
                                while let Ok(cmd) = rx.try_recv() {
                                    app.on_mpris(cmd, cx);
                                }
                                app.publish_mpris();
                            })
                            .is_ok();
                        if !alive {
                            return;
                        }
                    }
                })
                .detach();
            }
        }
        app.sync_search_controls(&source);
        app.fetch(source, cx);
        if signed_in {
            app.sync_saved_pages(cx);
            cx.spawn(async move |this, cx| {
                let list = cx.background_executor().spawn(async { load::playlists() }).await;
                let _ = this.update(cx, |app, cx| {
                    app.playlists = list;
                    cx.notify();
                });
            })
            .detach();
        }
        app
    }

    /// Opens a page and remembers the one left, for Back.
    /// The search box and the Apple Music / Your Library switch follow the results on show, however they were reached
    /// (typing, the switcher, back, or a link).
    fn sync_search_controls(&mut self, source: &Source) {
        match source {
            Source::Search(t) | Source::LibrarySearch(t) => {
                // Not while typing: the box keeps the space typed between two words.
                if self.query.trim() != t.as_str() {
                    self.query = t.clone();
                }
                self.library_scope = matches!(source, Source::LibrarySearch(_));
            }
            _ => {}
        }
    }

    fn open(&mut self, source: Source, cx: &mut Context<Self>) {
        self.live = false;
        self.rows.clear();
        self.artist_q.clear();
        self.drop_hints();
        self.sync_search_controls(&source);
        if let Source::Playlist(id, name) = &source {
            count_opened(id, name);
        }
        if self.source != source {
            let from = std::mem::replace(&mut self.source, source.clone());
            self.trail.push(from);
            self.page_to_top();
        }
        self.fetch(source, cx);
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.trail.pop() {
            self.artist_q.clear();
            self.page_to_top();
            self.rows.clear();
            self.live = false;
            self.sync_search_controls(&prev);
            self.fetch(prev, cx);
        }
    }

    fn fetch(&mut self, source: Source, cx: &mut Context<Self>) {
        self.source = source.clone();
        self.fetch_gen += 1;
        let asked = self.fetch_gen;
        if let Some(l) = self
            .pages
            .iter()
            // The artists are always asked for again.
            .find(|(s, at, _)| {
                *s == source
                    && at.elapsed() < Duration::from_secs(300)
                    && !matches!(s, Source::Library("artists") | Source::Artist(_) | Source::Local)
            })
            .map(|(_, _, l)| l.clone())
        {
            self.remember(&l);
            self.start_motion(&l, cx);
            self.state = State::Ready(l);
            self.generation += 1;
            cx.notify();
            return;
        }
        if !(self.live && matches!(self.state, State::Ready(_))) {
            self.state = State::Loading;
        }
        // A page refreshed in place keeps all it shows: only an empty one is filled in two steps.
        let empty = matches!(self.state, State::Loading);
        cx.notify();
        cx.spawn(async move |this, cx| {
            // A library page or playlist shows the copy on disk, or else a list's first answer, at once; what Apple
            // says now replaces it when it is there.
            let src = source.clone();
            let quick = cx
                .background_executor()
                .spawn(async move {
                    if !empty {
                        return None;
                    }
                    load::load_saved(&src).or_else(|| load::load_first(&src).and_then(Result::ok)).map(Arc::new)
                })
                .await;
            let shown = quick.is_some();
            let before = quick.as_ref().map(|l| l.art.clone()).unwrap_or_default();
            if let Some(l) = quick {
                let still = this.update(cx, |app, cx| {
                    if app.fetch_gen != asked {
                        return false;
                    }
                    app.state = State::Ready(l);
                    app.generation += 1;
                    cx.notify();
                    true
                });
                if !matches!(still, Ok(true)) {
                    return;
                }
            }
            let src = source.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    load::load(&src, load::EAGER_SECTIONS)
                        .map(|mut l| {
                            // The pictures already showing stay.
                            for (k, v) in before {
                                l.art.entry(k).or_insert(v);
                            }
                            Arc::new(l)
                        })
                        .map_err(|e| format!("{e:#}"))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                // A newer ask has taken over: drop this answer.
                if app.fetch_gen != asked {
                    return;
                }
                app.state = match result {
                    Ok(l) => {
                        app.remember(&l);
                        app.start_motion(&l, cx);
                        app.keep(&source, &l);
                        State::Ready(l)
                    }
                    // What is showing is better than an error.
                    Err(_) if shown => return,
                    Err(e) => State::Failed(e.into()),
                };
                // Taking the place of what is showing, it does not fade in again.
                if !shown {
                    app.generation += 1;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Remembers a page (the eight most recent) for instant return.
    fn keep(&mut self, source: &Source, l: &Arc<Loaded>) {
        self.pages.retain(|(s, _, _)| s != source);
        self.pages.push((source.clone(), std::time::Instant::now(), l.clone()));
        if self.pages.len() > 8 {
            self.pages.remove(0);
        }
    }

    /// Replaces the kept copy of a page, leaving its age alone; a page no longer kept stays dropped. True when a copy
    /// of this very page was there: not one read since, which these pictures are not of.
    fn rekeep(&mut self, source: &Source, l: &Arc<Loaded>) -> bool {
        let kept = self.pages.iter_mut().find(|(s, _, k)| s == source && Arc::ptr_eq(&k.page, &l.page));
        kept.map(|kept| kept.2 = l.clone()).is_some()
    }

    /// Takes a later batch of a page's pictures, into the page on show and the kept copy (even when another page is
    /// showing, or coming back would show blanks where these belong). False when neither has that page any more.
    fn take_art(&mut self, source: &Source, l: Arc<Loaded>, cx: &mut Context<Self>) -> bool {
        let kept = self.rekeep(source, &l);
        let shown = self.source == *source && matches!(&self.state, State::Ready(s) if Arc::ptr_eq(&s.page, &l.page));
        if shown {
            self.state = State::Ready(l);
            cx.notify();
        }
        kept || shown
    }

    /// Brings the copies on disk of the library's pages and the playlists opened most up to date, one after another, a
    /// few seconds after the start; what has not changed costs one request.
    fn sync_saved_pages(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            cx.background_executor()
                .spawn(async {
                    let library = load::LIBRARY.iter().map(|l| Source::Library(l.0));
                    let playlists = most_opened().into_iter().map(|(id, name)| Source::Playlist(id, name));
                    for source in std::iter::once(Source::LibraryHome).chain(library).chain(playlists) {
                        let _ = load::load(&source, 0);
                    }
                })
                .await;
        })
        .detach();
    }

    /// Starts the page-wide banner's player when the page has one, and the ticker that follows the players.
    fn start_motion(&mut self, l: &Loaded, cx: &mut Context<Self>) {
        if crate::prefs::get_bool("reduce_motion", false) {
            return;
        }
        // The page-wide banner plays as live video, decoded at the size it is drawn at.
        let wide = l
            .page
            .sections
            .iter()
            .filter(|s| s.display.as_deref() == Some("MusicSuperHeroShelf"))
            .flat_map(|s| s.items.first())
            .find_map(|i| i.motion_wide.clone());
        match wide {
            Some(url) if self.banner.as_ref().is_none_or(|b| b.url() != url) => {
                self.banner = crate::banner::Banner::start(&url, Some((1920, 822)));
                self.banner_seen = 0;
            }
            None => self.banner = None,
            _ => {}
        }
        self.start_motion_ticker(cx);
    }

    /// Follows the video players: started once, by the first page or by Now Playing, whichever comes first.
    fn start_motion_ticker(&mut self, cx: &mut Context<Self>) {
        if !self.ticking {
            self.ticking = true;
            // Redraw whenever the banner has a new frame (about 30 times a second while it plays).
            cx.spawn(async move |this, cx| {
                let mut wait = 16;
                loop {
                    // 16 ms: several players that are out of step must not redraw the page over 60 times a second.
                    cx.background_executor().timer(Duration::from_millis(wait)).await;
                    let alive = this.update(cx, |app, cx| {
                        if let Some(b) = &app.banner {
                            let seq = b.seq();
                            if seq != app.banner_seen && app.banner_shown {
                                app.banner_seen = seq;
                                cx.notify();
                            }
                        }
                        let total: u64 = app.players.values().map(|b| b.seq()).sum();
                        if total != app.live_seen {
                            app.live_seen = total;
                            cx.notify();
                        }
                        app.banner.is_none() && app.players.is_empty()
                    });
                    // With nothing that moves there is nothing to look for so often.
                    match alive {
                        Ok(idle) => wait = if idle { 100 } else { 16 },
                        Err(_) => return,
                    }
                }
            })
            .detach();
            // Every 100 ms: the cards on screen get a live player (at most the set number, top of the page first), the others
            // stop; a card that scrolled away costs nothing.
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    let alive = this.update(cx, |app, cx| app.update_live(cx));
                    if alive.is_err() {
                        return;
                    }
                }
            })
            .detach();
        }
    }

    /// Starts and stops the players of the animated cards so only the ones on screen decode.
    fn update_live(&mut self, _cx: &mut Context<Self>) {
        // Nothing of the page is seen under a video, so nothing of it decodes: each player is an ffmpeg competing with
        // the video's own.
        if self.video_covers() {
            self.banner = None;
        }
        // In the tray or behind the mini player nothing is seen either.
        let hidden = self.desk_window_hidden();
        if (hidden || self.away) && let Some(b) = &self.banner {
            b.pause();
        }
        if hidden || crate::prefs::get_bool("reduce_motion", false) || self.video_covers() {
            self.players.clear();
            return;
        }
        // Seen but not in use: the decoders stop and each card keeps its last frame.
        if self.away {
            self.players.values().for_each(crate::banner::Banner::pause);
            return;
        }
        // `None`: the page was not redrawn, so what was on screen still is.
        let Some(on_screen) = crate::banner::visible(Duration::from_millis(400)) else {
            return;
        };
        let on_screen: Vec<_> = on_screen.into_iter().take(steppers::max_live()).collect();
        self.players.retain(|k, _| on_screen.iter().any(|s| s.key == *k));
        for s in on_screen {
            let want = (s.size.0, s.size.1);
            match self.players.get(&s.key) {
                Some(b) => b.want(want.0, want.1),
                None => {
                    if let Some(b) = crate::banner::Banner::start(&s.url, s.proxy) {
                        b.want(want.0, want.1);
                        self.players.insert(s.key, b);
                    }
                }
            }
        }
    }

    /// Keeps for "Recently Searched": a catalog search's best result, and an artist opened from a search.
    fn remember(&mut self, l: &Loaded) {
        if self.live {
            return;
        }
        let Some(top) = l.page.sections.first().and_then(|s| s.items.first()) else {
            return;
        };
        let art = top.artwork.as_ref().and_then(|a| l.art.get(&a.url)).cloned();
        let card = match (&self.source, self.trail.last()) {
            (Source::Search(term), _) => {
                // The artist's own card says it better than another one with the same name.
                if self.recent.iter().any(|r| r.artist.is_some() && r.name == top.name) {
                    return;
                }
                self.recent.retain(|r| r.artist.is_some() || r.term != *term);
                Recent {
                    term: term.clone(),
                    name: top.name.clone(),
                    subtitle: top.subtitle.clone().unwrap_or_default(),
                    art,
                    artist: None,
                }
            }
            (Source::Artist(id), Some(Source::Search(term) | Source::LibrarySearch(term))) => {
                // It takes the place of the card of the search that led here, if that only named the same artist.
                self.recent
                    .retain(|r| r.artist.as_ref() != Some(id) && !(r.term == *term && r.name == top.name));
                Recent {
                    term: term.clone(),
                    name: top.name.clone(),
                    subtitle: crate::i18n::tr("Artist").to_string(),
                    art,
                    artist: Some(id.clone()),
                }
            }
            _ => return,
        };
        self.recent.insert(0, card);
        self.recent.truncate(8);
        save_recent(&self.recent);
    }

    // ── sidebar ─────────────────────────────────────────────────────────────

    fn nav_row(
        &self,
        id: impl Into<gpui::ElementId>,
        icon: &'static str,
        label: impl Into<SharedString>,
        active: bool,
        target: Source,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label: SharedString = label.into();
        div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .h(px(34.))
            .p(px(3.))
            .rounded(px(8.))
            .cursor_pointer()
            .bg(if active { rgb(ACTIVE) } else { rgba(0) })
            .hover(|s| s.bg(if active { rgb(ACTIVE) } else { tok(FILL_ROW) }))
            .child(
                svg()
                    .path(format!("icons/{icon}.svg"))
                    .size(px(24.))
                    .flex_none()
                    .ml(px(2.))
                    .text_color(rgb(PINK)),
            )
            .child(
                div()
                    .ml(px(7.))
                    .text_size(px(14.))
                    .text_color(text())
                    .truncate()
                    .child(crate::i18n::tr(&label)),
            )
            .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
    }

    fn section_header(label: &'static str) -> Div {
        div()
            .h(px(36.))
            .px(px(8.))
            .py(px(4.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(muted())
            .child(crate::i18n::tr(label))
    }

    fn circle_button(icon: &'static str) -> Div {
        div()
            .size(px(28.))
            .rounded_full()
            .bg(surface(crate::theme::RAISED))
            .flex()
            .items_center()
            .justify_center()
            .child(
                svg()
                    .path(format!("icons/{icon}.svg"))
                    .size(px(16.))
                    .text_color(muted()),
            )
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.source;
        let mut list = div()
            .id("nav")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(20.))
            .pb(px(8.));
        list = list
            .child(div().h(px(4.)))
            .child(self.nav_row(
                "n-search",
                "search",
                "Search",
                matches!(s, Source::Landing | Source::Search(_)),
                Source::Landing,
                cx,
            ))
            .child(div().h(px(6.)))
            .child(self.nav_row("n-home", "home", "Home", *s == Source::Home, Source::Home, cx))
            .child(div().h(px(6.)))
            .child(self.nav_row(
                "n-new",
                "new",
                "New",
                matches!(s, Source::New | Source::Charts | Source::Genres | Source::Genre(_)),
                Source::New,
                cx,
            ));
        list = list.child(Self::section_header("Library"));
        if self.signed_in {
            for (i, (kind, icon, label)) in [
                ("recent", "recent", "Recently Added"),
                ("artists", "artists", "Artists"),
                ("albums", "albums", "Albums"),
                ("songs", "songs", "Songs"),
                ("music-videos", "videos", "Music Videos"),
            ]
            .into_iter()
            .enumerate()
            {
                list = list
                    .child(self.nav_row(
                        ("n-lib", i),
                        icon,
                        label,
                        *s == Source::Library(kind),
                        Source::Library(kind),
                        cx,
                    ))
                    .child(div().h(px(6.)));
            }
        }
        list = list
            .child(self.nav_row("n-local", "localfiles", "Local Files", *s == Source::Local, Source::Local, cx))
            .child(div().h(px(6.)));
        if self.signed_in {
            list = list
                .child(self.nav_row("n-mfy", "foryou", "Made for You", false, Source::History, cx))
                .child(Self::section_header("Playlists"))
                .child(self.nav_row(
                    "n-allpl",
                    "grid",
                    "All Playlists",
                    *s == Source::Library("playlists"),
                    Source::Library("playlists"),
                    cx,
                ));
            for (i, (id, name)) in self.playlists.iter().enumerate() {
                let active = matches!(s, Source::Playlist(p, _) if p == id);
                list = list.child(div().h(px(6.))).child(self.nav_row(
                    ("n-pl", i),
                    "playlist",
                    name.clone(),
                    active,
                    Source::Playlist(id.clone(), name.clone()),
                    cx,
                ));
            }
        }

        let account = div()
            .h(px(62.))
            .flex_none()
            .px(px(12.))
            .flex()
            .items_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .gap(px(8.))
                    .px(px(10.))
                    .child(div().size(px(24.)).rounded_full().bg(rgb(PINK)))
                    .child(div().text_size(px(14.)).text_color(text()).child(self.account.clone())),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        Self::circle_button("mini")
                            .id("mini-player")
                            .cursor_pointer()
                            .on_click(cx.listener(|app, _, window, cx| app.toggle_mini(window, cx))),
                    )
                    .child(Self::circle_button("download"))
                    .child(Self::circle_button("settings")),
            );

        let nav_arrows = div()
            .flex()
            .gap(px(12.))
            .child(
                Self::circle_button("left")
                    .id("back")
                    .cursor_pointer()
                    .opacity(if self.trail.is_empty() { 0.4 } else { 1.0 })
                    .on_click(cx.listener(|app, _, _, cx| app.back(cx))),
            )
            .child(Self::circle_button("right").opacity(0.4));

        div()
            .w(px(260.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(crate::theme::ground())
            .border_r_1()
            .border_color(rgb(SIDEBAR_BORDER))
            .child(
                div()
                    .h(px(44.))
                    .flex_none()
                    .px(px(28.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(24.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(text())
                            .child(crate::i18n::tr("Music")),
                    )
                    .child(nav_arrows),
            )
            .child(list)
            .child(account)
    }

    // ── page ────────────────────────────────────────────────────────────────

    /// What a focused text box shows: the text and, after it, the blinking cursor.
    fn typed(&self, shown: &str) -> Div {
        self.caret_drawn.set(true);
        div()
            .flex()
            .items_center()
            .min_w_0()
            .child(div().min_w_0().truncate().child(shown.to_owned()))
            .child(
                div()
                    .w(px(1.5))
                    .h(px(15.))
                    .flex_none()
                    .bg(text())
                    .opacity(if self.caret_on { 1. } else { 0. }),
            )
    }

    /// The pill at the top of the Search page: click, type, Enter.
    fn search_box(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let shown: SharedString = if self.query.is_empty() {
            "Search".into()
        } else {
            self.query.clone().into()
        };
        div()
            .id("search")
            .track_focus(&self.focus)
            .w(px(676.))
            .max_w_full()
            .h(px(40.))
            .pl(px(12.))
            .pr(px(16.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded_full()
            .bg(tok(FILL_HOVER))
            .border_1()
            .border_color(if focused { rgb(ACCENT).into() } else { tok(LABEL_3) })
            .child(
                svg()
                    .path("icons/search.svg")
                    .size(px(16.))
                    .flex_none()
                    .text_color(muted()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.))
                    .font_weight(if self.query.is_empty() && !focused {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if self.query.is_empty() && !focused {
                        muted()
                    } else {
                        text()
                    })
                    .truncate()
                    .child(if focused { self.typed(&self.query).into_any_element() } else { shown.into_any_element() }),
            )
            .on_click(cx.listener(|app, _, window, cx| {
                window.focus(&app.focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(|app, ev: &KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                match k.key.as_str() {
                    "enter" => app.submit(cx),
                    "backspace" => {
                        app.query.pop();
                    }
                    "escape" => app.query.clear(),
                    _ if !k.modifiers.control && !k.modifiers.platform => {
                        if let Some(c) = &k.key_char {
                            app.query.push_str(c);
                        }
                    }
                    _ => {}
                }
                cx.notify();
            }))
    }

    /// Searches as the user types: a short pause after the last key, then the results replace the page
    /// (and an emptied box returns to the categories). Nothing is added to the search history until Enter.
    /// Plays `item` (a song, or the first track of an album or playlist) through the engine.
    /// Plays `item` and makes the list it sits in (on the page shown) the queue.
    fn play_item(&mut self, item: &Item, cx: &mut Context<Self>) {
        // An album or playlist fills the queue when its songs arrive; until then the queue stays.
        if queue_rules::queueable(item) || item.kind == "stations" {
            self.fill_queue(item);
        }
        self.start_track(item, cx);
    }

    /// Playing an album or a playlist as a whole: the player shows its first song, and its songs are the queue.
    fn adopt_opened(&mut self, songs: Vec<Item>, picture: Option<std::path::PathBuf>) {
        let (Some(first), Some(n)) = (songs.first(), self.now.as_mut()) else { return };
        n.id.clone_from(&first.id);
        n.name.clone_from(&first.name);
        if let Some(s) = &first.subtitle {
            n.subtitle.clone_from(s);
        }
        n.len_ms = first.duration_ms.unwrap_or(n.len_ms);
        n.art = picture.or(n.art.take());
        if crate::prefs::get_bool("history", false) {
            history::record(first);
        }
        self.open_list(songs, 0, None);
    }

    /// The queue is the page's song list holding `item`, in the order shown; a lone item is its own queue.
    fn fill_queue(&mut self, item: &Item) {
        let station = match &self.source {
            Source::Station(id, _) if item.kind.contains("song") => Some(id.clone()),
            _ => None,
        };
        let (songs, pos) = self.list_of(item);
        self.open_list(songs, pos, station);
    }

    /// The list `item` sits in on the page shown and its place there.
    fn list_of(&self, item: &Item) -> (Vec<Item>, usize) {
        let alone = (vec![item.clone()], 0);
        if !queue_rules::queueable(item) {
            return alone;
        }
        let State::Ready(l) = &self.state else { return alone };
        let Some(sec) = l.page.sections.iter().find(|s| s.items.iter().any(|i| i.id == item.id)) else { return alone };
        let list: Vec<Item> = if matches!(self.source, Source::Library("songs")) {
            figma::songs_view(&sec.items, &self.songs_q, self.songs_sort)
                .into_iter()
                .cloned()
                .collect()
        } else {
            sec.items.iter().filter(|i| queue_rules::queueable(i)).cloned().collect()
        };
        match list.iter().position(|i| i.id == item.id) {
            Some(pos) => (list, pos),
            None => alone,
        }
    }

    /// Starts a station like `item` (the context menu's Start Station).
    pub(super) fn start_station(&mut self, item: &Item, cx: &mut Context<Self>) {
        match station_source(item) {
            Some(src) => self.play_source(src, cx),
            None => self.show_toast(crate::i18n::tr("There is no station for that"), cx),
        }
    }

    /// The menu's Go to Song / Go to Music Video: the song's album, or the video's page, in the catalog.
    pub(super) fn go_to(&mut self, item: &Item, cx: &mut Context<Self>) {
        if item.kind.contains("music-video") {
            if let Some(page) = opens(item) {
                self.open(page, cx);
            }
            return;
        }
        if let Some(album) = item.url.as_deref().and_then(album_of_url) {
            self.open(Source::Album(album), cx);
            return;
        }
        // A library song, or one known only by its id: its album is asked for.
        let Some(id) = song_id(item) else { return };
        let from = self.source.clone();
        cx.spawn(async move |this, cx| {
            let album = cx.background_executor().spawn(async move { load::album_of_song(&id) }).await;
            let _ = this.update(cx, |app, cx| match album {
                // Only when the user has not gone elsewhere meanwhile.
                Some(album) if app.source == from => app.open(Source::Album(album), cx),
                Some(_) => {}
                None => app.show_toast(crate::i18n::tr("There is no catalogue page for that"), cx),
            });
        })
        .detach();
    }

    /// The player bar's Create Station: a station like the song that is playing.
    pub(super) fn create_station(&mut self, cx: &mut Context<Self>) {
        let Some(n) = self.now.clone() else { return };
        let item = match self.queue.get(self.queue_pos) {
            Some(q) if q.id == n.id => q.clone(),
            _ => Item {
                id: n.id.clone(),
                kind: "songs".into(),
                name: n.name.clone(),
                ..Item::default()
            },
        };
        self.start_station(&item, cx);
    }

    /// Moves `delta` songs along the queue (wrapping with repeat-all, random with shuffle) and plays that one.
    pub(super) fn skip(&mut self, delta: i32, cx: &mut Context<Self>) {
        let n = self.queue.len();
        if n == 0 {
            return;
        }
        // A station never ends: ask Apple for more songs when few are left, and wait for them at the very end.
        if delta > 0
            && self.station_feed().is_some()
            && if self.station.is_some() { self.queue_pos + 3 >= n } else { self.songs_left() <= 2 }
        {
            let at_end = if self.station.is_some() { self.queue_pos + 1 >= n } else { self.songs_left() == 0 };
            self.station_refill(at_end, cx);
            if at_end {
                return;
            }
        }
        let rand = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos() as usize);
        // Past either end of the list is the list played after or before it; repeat-all stays in this one.
        let all_played = if self.shuffle {
            (0..n).all(|i| i == self.queue_pos || self.shuffle_trail.contains(&i))
        } else {
            self.queue_pos + 1 >= n
        };
        let past_end = delta > 0 && self.repeat != 1 && all_played;
        let before_start = delta < 0 && self.queue_pos == 0 && self.shuffle_trail.is_empty();
        if (past_end || before_start) && self.step_list(delta) {
            let item = self.queue[self.queue_pos].clone();
            self.start_track(&item, cx);
            return;
        }
        // Shuffle: Previous walks back through what was played; Next draws one not played yet.
        let next = if delta > 0 && self.shuffle {
            self.take_up_next().or_else(|| {
                queue_rules::shuffle_next(n, self.queue_pos, &mut self.shuffle_trail, self.repeat == 1, rand)
            })
        } else {
            let back = if delta < 0 && self.shuffle { self.shuffle_trail.pop() } else { None };
            back.filter(|b| *b < n)
                .or_else(|| pick_next(n, self.queue_pos, delta, false, self.repeat == 1, rand))
        };
        let Some(next) = next else { return };
        if delta > 0 && self.shuffle {
            self.shuffle_trail.push(self.queue_pos);
        }
        self.queue_pos = next;
        let item = self.queue[next].clone();
        self.start_track(&item, cx);
    }

    /// Appends the next songs of the station (or autoplay) to the queue; with `then_play`, goes on to the next song once they arrive.
    fn station_refill(&mut self, then_play: bool, cx: &mut Context<Self>) {
        let Some(id) = self.station_feed() else { return };
        if self.station_fetching || self.station_retry.is_some_and(|t| t > std::time::Instant::now()) {
            return;
        }
        self.station_fetching = true;
        cx.spawn(async move |this, cx| {
            let more = cx
                .background_executor()
                .spawn({
                    let id = id.clone();
                    async move {
                        match id.strip_prefix(autoplay::SEED) {
                            Some(seed) => load::autoplay_station(seed),
                            None => load::station_more(&id).map(|songs| (id.clone(), songs)),
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.station_fetching = false;
                if app.station_feed().as_deref() != Some(id.as_str()) {
                    return;
                }
                let added = more.is_ok_and(|(station, songs)| app.add_from_feed(&station, songs));
                // Nothing new (offline, refused, or only repeats): wait before asking again. Going on now would ask
                // at once, and again, without end.
                app.station_retry = (!added).then(|| std::time::Instant::now() + Duration::from_secs(10));
                if then_play && (added || app.queue_pos + 1 < app.queue.len()) {
                    app.skip(1, cx);
                }
            });
        })
        .detach();
    }

    /// The player as the desktop sees it (MPRIS).
    fn publish_mpris(&self) {
        if let Some(m) = &self.mpris {
            m.publish(self.mpris_snapshot());
        }
    }

    fn mpris_snapshot(&self) -> crate::mpris::Snapshot {
        use crate::mpris::{Snapshot, track_path};
        match &self.now {
            Some(n) => Snapshot {
                // A song that ran to its end with nothing after it is Stopped, not Paused.
                status: if n.loading || n.playing {
                    "Playing"
                } else if n.len_ms > 0 && n.pos_ms >= n.len_ms - 800 {
                    "Stopped"
                } else {
                    "Paused"
                },
                track_id: track_path(&n.id),
                title: n.name.clone(),
                artist: n.subtitle.split(" — ").next().unwrap_or("").to_owned(),
                album: album_name(
                    self.queue.get(self.queue_pos).filter(|i| i.id == n.id).and_then(|i| i.album.as_deref()),
                    &n.subtitle,
                ),
                art_url: n.art.as_ref().map(|p| format!("file://{}", p.display())),
                url: n
                    .id
                    .chars()
                    .all(|c| c.is_ascii_digit())
                    .then(|| format!("https://music.apple.com/song/{}", n.id))
                    .filter(|_| crate::activity::reportable(&n.id)),
                length_us: n.len_ms * 1000,
                pos_us: n.live_pos() * 1000,
                can_go_next: self.has_next()
                    || self.repeat == 1
                    || (self.shuffle && self.queue.len() > 1),
                can_go_previous: true,
                can_play: true,
                can_seek: n.len_ms > 0,
                volume: if self.muted { 0. } else { self.volume as f64 / 100. },
                shuffle: self.shuffle,
                loop_status: ["None", "Playlist", "Track"][self.repeat.min(2) as usize],
            },
            None => Snapshot {
                volume: if self.muted { 0. } else { self.volume as f64 / 100. },
                shuffle: self.shuffle,
                loop_status: ["None", "Playlist", "Track"][self.repeat.min(2) as usize],
                ..Default::default()
            },
        }
    }

    /// What the desktop asked for: media keys, the shell's widget, `playerctl`.
    fn on_mpris(&mut self, cmd: crate::mpris::Cmd, cx: &mut Context<Self>) {
        use crate::mpris::{Cmd, track_path};
        let playing = self.now.as_ref().is_some_and(|n| n.playing);
        match cmd {
            Cmd::Play => {
                if self.now.is_some() && !playing {
                    self.toggle_play(cx);
                }
            }
            Cmd::Pause => {
                if playing {
                    self.toggle_play(cx);
                }
            }
            #[cfg(target_os = "linux")]
            Cmd::PlayPause => self.toggle_play(cx),
            Cmd::Stop => {
                self.close_mv(cx);
                self.play_gen += 1;
                self.now = None;
                self.social_end();
                self.lyrics.clear();
                cx.background_executor().spawn(async { crate::engine::stop() }).detach();
                cx.notify();
            }
            Cmd::Next => self.skip(1, cx),
            Cmd::Previous => self.previous(cx),
            #[cfg(target_os = "linux")]
            Cmd::SeekBy(off_us) => {
                if let Some(n) = &self.now {
                    if n.len_ms <= 0 || n.loading {
                        return;
                    }
                    let to = n.live_pos() + off_us / 1000;
                    if to >= n.len_ms {
                        // The spec: a seek past the end acts like Next.
                        self.skip(1, cx);
                    } else {
                        self.seek_to(to.max(0), cx);
                    }
                }
            }
            Cmd::SetPosition(track, pos_us) => {
                // Only for the track playing now, and only within it; anything else is ignored.
                if let Some(n) = &self.now {
                    if track_path(&n.id) == track && pos_us >= 0 && pos_us / 1000 <= n.len_ms && !n.loading {
                        self.seek_to(pos_us / 1000, cx);
                    }
                }
            }
            #[cfg(target_os = "linux")]
            Cmd::SetVolume(v) => {
                self.volume = (v.clamp(0., 1.) * 100.).round() as i64;
                self.muted = self.volume == 0;
                self.send_volume(cx);
                cx.notify();
            }
            Cmd::SetShuffle(on) => {
                self.shuffle = on;
                cx.notify();
            }
            Cmd::SetLoop(mode) => {
                self.repeat = match mode.as_str() {
                    "Playlist" => 1,
                    "Track" => 2,
                    _ => 0,
                };
                cx.notify();
            }
            #[cfg(target_os = "linux")]
            Cmd::Raise => cx.activate(true),
            #[cfg(target_os = "linux")]
            Cmd::Quit => cx.quit(),
            #[cfg(target_os = "linux")]
            Cmd::Open(path) => self.open_files(vec![path], cx),
        }
    }

    /// Play Next / Play Last: puts the song, or the songs of an album or playlist, into the queue.
    pub(super) fn enqueue(&mut self, item: &Item, next: bool, cx: &mut Context<Self>) {
        let item = item.clone();
        let target = opens(&item);
        cx.spawn(async move |this, cx| {
            let songs: Vec<Item> = cx
                .background_executor()
                .spawn(async move {
                    if queue_rules::queueable(&item) {
                        return vec![item];
                    }
                    let Some(t) = target else { return Vec::new() };
                    load::load(&t, 1)
                        .ok()
                        .and_then(|p| p.page.sections.iter().find(|s| s.id == "tracks").cloned())
                        .map(|s| s.items.into_iter().filter(queue_rules::queueable).collect())
                        .unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if songs.is_empty() {
                    app.show_toast(crate::i18n::tr("Nothing to add"), cx);
                    return;
                }
                if app.now.is_none() || app.queue.is_empty() {
                    app.open_list(songs.clone(), 0, None);
                    let first = songs[0].clone();
                    app.start_track(&first, cx);
                    return;
                }
                let at = if next { (app.queue_pos + 1).min(app.queue.len()) } else { app.queue.len() };
                let n = songs.len();
                app.insert_songs(at, songs);
                if next {
                    app.up_next.splice(0..0, at..at + n);
                }
                let what = if n == 1 {
                    "Song".to_owned()
                } else {
                    format!("{n} songs")
                };
                app.show_toast(
                    format!("{what} added {}", if next { "to play next" } else { "to Up next" }),
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }

    /// Previous: restart the song when it is more than 3 s in, otherwise go back one.
    pub(super) fn previous(&mut self, cx: &mut Context<Self>) {
        if self.now.as_ref().is_some_and(|n| n.pos_ms > 3000) {
            self.seek_to(0, cx);
        } else {
            self.skip(-1, cx);
        }
    }

    /// Looks up the album of a queued song that came without one, for the media controls and scrobbling.
    fn fetch_album(&mut self, item: &Item, cx: &mut Context<Self>) {
        if item.album.as_deref().is_some_and(|a| !a.is_empty()) {
            return;
        }
        let Some(song) = song_id(item).filter(|_| item.kind.contains("song")) else { return };
        let id = item.id.clone();
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { load::album_name_of_song(&song) }).await;
            let Some(album) = found else { return };
            let _ = this.update(cx, |app, cx| {
                for queued in app.queue.iter_mut().filter(|i| i.id == id) {
                    queued.album = Some(album.clone());
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The song finished: repeat it, or go on to the next.
    /// The song as the outside services want it, from the queue entry that is playing.
    fn social_track(&self, n: &Now) -> social::Track {
        let item = self.queue.get(self.queue_pos).filter(|i| i.id == n.id);
        social::Track {
            name: n.name.clone(),
            artist: n.subtitle.clone(),
            album: item.and_then(|i| i.album.clone()).unwrap_or_default(),
            duration_s: n.len_ms / 1000,
            // A local file's cover is a path on this computer: nothing outside is told it.
            art_url: item
                .and_then(|i| i.artwork.as_ref())
                .filter(|a| a.url.starts_with("http"))
                .map(|a| load::art_url(&a.url, "512x512")),
            url: item.and_then(|i| i.url.clone()),
        }
    }

    /// Nothing is playing for the outside services any more: ends the report of the last song.
    fn social_end(&mut self) {
        let Some(prev) = self.social.take() else { return };
        activity::ended(
            &activity::Play { id: prev.id, duration_ms: prev.len_ms },
            0,
            prev.pos_ms,
            activity::EndReason::Paused,
        );
        if crate::prefs::get_bool("discord", true) {
            social::discord_clear();
        }
    }

    /// Called as the clock is read: reports a new song, a pause or resume, and the scrobble once enough was played.
    fn social_tick(&mut self) {
        let Some(n) = self
            .now
            .clone()
            .filter(|n| !n.loading && n.error.is_none() && n.len_ms > 0)
        else {
            self.social_end();
            return;
        };
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let track = self.social_track(&n);
        let discord = crate::prefs::get_bool("discord", true);
        let pos = n.live_pos();
        match self.social.as_mut() {
            Some(st) if st.id == n.id => {
                let dt = st.at.elapsed().as_millis() as i64;
                st.at = std::time::Instant::now();
                if st.playing {
                    st.played_ms += dt.min(2000);
                }
                st.pos_ms = pos;
                if st.playing != n.playing {
                    st.playing = n.playing;
                    if discord {
                        social::discord_set(&track, n.playing, pos);
                    }
                }
                if !st.scrobbled && social::counts_as_played(track.duration_s, st.played_ms) {
                    st.scrobbled = true;
                    social::scrobble(&track, st.started_unix);
                }
            }
            _ => {
                // The song before this one ended: report where, and whether it ran out or was left.
                if let Some(prev) = self.social.take() {
                    let why = if prev.len_ms > 0 && prev.pos_ms + 3000 >= prev.len_ms {
                        activity::EndReason::NaturalEnd
                    } else {
                        activity::EndReason::Skipped
                    };
                    activity::ended(
                        &activity::Play { id: prev.id.clone(), duration_ms: prev.len_ms },
                        0,
                        prev.pos_ms,
                        why,
                    );
                }
                activity::started(&activity::Play { id: n.id.clone(), duration_ms: n.len_ms }, pos);
                self.social = Some(SocialState {
                    len_ms: n.len_ms,
                    pos_ms: pos,
                    id: n.id.clone(),
                    playing: n.playing,
                    scrobbled: false,
                    played_ms: 0,
                    started_unix: now_unix - pos / 1000,
                    at: std::time::Instant::now(),
                });
                social::now_playing(&track);
                if discord {
                    social::discord_set(&track, n.playing, pos);
                }
            }
        }
    }

    fn on_ended(&mut self, cx: &mut Context<Self>) {
        if self.repeat == 2 {
            if let Some(item) = self.queue.get(self.queue_pos).cloned() {
                self.start_track(&item, cx);
            }
        } else {
            self.skip(1, cx);
        }
    }

    pub(super) fn seek_to(&mut self, pos_ms: i64, cx: &mut Context<Self>) {
        if self.popped_video() {
            return self.mv_seek(pos_ms, cx);
        }
        let gen_id = self.play_gen;
        let Some(n) = self.now.as_mut() else { return };
        if n.loading {
            return;
        }
        // A gapless follow-on keeps the play generation: the song is told by its id as well.
        let song = n.id.clone();
        let moved_on = move |app: &App| app.play_gen != gen_id || app.now.as_ref().is_none_or(|n| n.id != song);
        n.pos_ms = pos_ms;
        n.pos_at = std::time::Instant::now();
        n.seeking = Some((pos_ms, std::time::Instant::now()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            // The engine can miss a seek while the track is still opening; ask again once if the position has not moved.
            for attempt in 0..2 {
                if this.update(cx, |app, _| moved_on(app)).unwrap_or(true) {
                    return;
                }
                let ok = cx
                    .background_executor()
                    .spawn(async move { crate::engine::seek(pos_ms) })
                    .await;
                cx.background_executor().timer(Duration::from_millis(1400)).await;
                let at = cx
                    .background_executor()
                    .spawn(async { crate::engine::clock().map(|c| c.pos_ms) })
                    .await;
                if ok && at.is_some_and(|p| (p - pos_ms).abs() < 3000) {
                    return;
                }
                if attempt == 1 {
                    let _ = this.update(cx, |app, cx| {
                        if !moved_on(app) {
                            if let Some(n) = app.now.as_mut() {
                                n.seeking = None;
                            }
                            app.show_toast(
                                if ok {
                                    crate::i18n::tr("The player did not move there")
                                } else {
                                    crate::i18n::tr("Could not seek")
                                },
                                cx,
                            );
                        }
                    });
                }
            }
        })
        .detach();
    }

    /// Sets the volume from a pointer y over the vertical slider; any change unmutes.
    /// Sends the level to the player and keeps it, with the mute, for the next session.
    pub(super) fn send_volume(&mut self, cx: &mut Context<Self>) {
        // Written only when it changes: a drag calls this for every step of the pointer.
        if keeps_volume() && crate::prefs::get_i64("volume", 100) != self.volume {
            crate::prefs::set("volume", serde_json::json!(self.volume));
        }
        if keeps_volume() && crate::prefs::get_bool("muted", false) != self.muted {
            crate::prefs::set("muted", serde_json::json!(self.muted));
        }
        let v = if self.muted { 0 } else { self.volume };
        cx.background_executor()
            .spawn(async move { crate::engine::set_volume(v) })
            .detach();
    }

    pub(super) fn set_volume_at(&mut self, y: f32, cx: &mut Context<Self>) {
        let b = self.vol_bar;
        let h = f32::from(b.size.height);
        if h <= 0. {
            return;
        }
        self.volume = ((1. - ((y - f32::from(b.origin.y)) / h).clamp(0., 1.)) * 100.).round() as i64;
        self.muted = self.volume == 0;
        self.send_volume(cx);
        cx.notify();
    }

    pub(super) fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        // Dragged to nothing, unmuting would still be silent.
        if !self.muted && self.volume == 0 {
            self.volume = 50;
        }
        self.send_volume(cx);
        cx.notify();
    }

    /// A row's thumbnail is too small for the player: the playing song's cover is fetched at the player's size.
    fn fetch_cover(&mut self, item: &Item, cx: &mut Context<Self>) {
        let Some(a) = item.artwork.clone() else { return };
        let (gen_id, id) = (self.play_gen, item.id.clone());
        cx.spawn(async move |this, cx| {
            let file = cx.background_executor().spawn(async move { load::art_file(&a.url) }).await;
            let _ = this.update(cx, |app, cx| {
                // A gapless follow-on keeps the play generation: the song is told by its id as well.
                if app.play_gen == gen_id
                    && let (Some(file), Some(n)) = (file, app.now.as_mut().filter(|n| n.id == id))
                {
                    n.art = Some(file);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn start_track(&mut self, item: &Item, cx: &mut Context<Self>) {
        // The same song again after it played to its end (repeat one) is a new play: reported and scrobbled anew.
        if let Some(prev) =
            self.social.take_if(|s| s.id == item.id && s.len_ms > 0 && s.pos_ms + 3000 >= s.len_ms)
        {
            activity::ended(
                &activity::Play { id: prev.id, duration_ms: prev.len_ms },
                0,
                prev.pos_ms,
                activity::EndReason::NaturalEnd,
            );
        }
        if crate::prefs::get_bool("history", false) {
            history::record(item);
        }
        if queue_rules::video_of(item).is_some() {
            self.start_video(item, cx);
            return;
        }
        self.close_mv(cx);
        self.play_gen += 1;
        let gen_id = self.play_gen;
        self.lyrics.clear();
        self.lyric_cur = usize::MAX;
        self.lyrics_state = 0;
        self.lyrics_state = 1;
        let cover = match &self.state {
            State::Ready(l) => art(l, item, false),
            _ => None,
        };
        self.quality = None;
        self.now = Some(Now {
            id: item.id.clone(),
            name: item.name.clone(),
            subtitle: item.subtitle.clone().unwrap_or_default(),
            art: cover,
            playing: false,
            pos_ms: 0,
            seeking: None,
            pos_at: std::time::Instant::now(),
            len_ms: item.duration_ms.unwrap_or(0),
            loading: true,
            error: None,
        });
        cx.notify();
        self.describe_local(item, cx);
        self.fetch_cover(item, cx);
        self.fetch_album(item, cx);
        let item = item.clone();
        let target = opens(&item);
        cx.spawn(async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async move {
                    if let Some(path) = crate::local::path_of(&item.id) {
                        let r = crate::engine::start_file(path).map_err(|e| e.to_string());
                        return Some((r, Vec::new(), None));
                    }
                    if item.kind == "stations" {
                        if let Some((hash, drm)) = load::stream_station(&item.id) {
                            let (dev, user) = load::tokens().ok_or("sign in first").ok()?;
                            let r = crate::engine::radio(&item.id, &hash, drm, &dev, &user).map_err(|e| e.to_string());
                            return Some((r, Vec::new(), None));
                        }
                    }
                    let mut id = song_id(&item).filter(|_| item.kind.contains("song"));
                    let lyrics_of = |id: &str| load::lyrics(id);
                    // What an album or playlist turns out to start with: its songs and the first one's picture.
                    let mut opened = None;
                    if id.is_none() {
                        // An album or playlist: its first track.
                        let page = load::load(&target?, 1).ok()?;
                        let songs = page.page.sections.iter().find(|s| s.id == "tracks")?.items.clone();
                        let first = songs.first()?;
                        let video = queue_rules::video_of(first).is_some();
                        id = song_id(first);
                        // A track without a picture of its own takes the album's.
                        // The player draws it larger than a row does, so it is not the page's thumbnail.
                        let head = || page.page.sections.iter().flat_map(|s| &s.items).find_map(|i| i.artwork.as_ref());
                        let picture = first.artwork.as_ref().or_else(head).and_then(|a| load::art_file(&a.url));
                        opened = Some((songs, picture));
                        if video {
                            return Some((Ok(()), Vec::new(), opened));
                        }
                    }
                    let id = id.ok_or("this item has nothing to play").ok()?;
                    let (dev, user) = load::tokens().ok_or("sign in first").ok()?;
                    let r = crate::engine::start(&id, &load::storefront(), &dev, &user).map_err(|e| e.to_string());
                    Some((r, lyrics_of(&id), opened))
                })
                .await;
            let (started, lyr, opened) = match started {
                Some((r, l, o)) => (Some(r), l, o),
                None => (None, Vec::new(), None),
            };
            let ok = this
                .update(cx, |app, cx| {
                    if app.play_gen != gen_id {
                        return false;
                    }
                    if let Some((songs, picture)) = opened {
                        let first = songs.first().filter(|f| queue_rules::video_of(f).is_some()).cloned();
                        app.adopt_opened(songs, picture);
                        if let Some(video) = first {
                            app.start_video(&video, cx);
                            return false;
                        }
                    }
                    if let Some(n) = app.now.as_mut() {
                        n.loading = false;
                        match &started {
                            Some(Ok(())) => n.playing = true,
                            Some(Err(e)) => n.error = Some(friendly(e)),
                            None => n.error = Some("nothing to play here".into()),
                        }
                    }
                    app.lyrics = lyr;
                    app.lyrics_state = 2;
                    // A restored song starts where it was left.
                    if let Some((id, pos)) = app.pending_seek.take()
                        && matches!(started, Some(Ok(())))
                        && app.now.as_ref().is_some_and(|n| n.id == id)
                        && pos > 1000
                    {
                        app.seek_to(pos, cx);
                    }
                    app.save_resume(cx);
                    cx.notify();
                    let ok = matches!(started, Some(Ok(())));
                    // No poll loop will follow a song that did not start: the one before is over all the same.
                    if !ok {
                        app.social_end();
                    }
                    ok
                })
                .unwrap_or(false);
            if !ok {
                return;
            }
            let mut ticks = 0u32;
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let (clock, quality) = cx
                    .background_executor()
                    .spawn(async { (crate::engine::clock(), crate::engine::quality()) })
                    .await;
                let alive = this
                    .update(cx, |app, cx| {
                        if app.play_gen != gen_id {
                            return false;
                        }
                        let seen = |app: &App| {
                            (app.now.as_ref().map(|n| (n.pos_ms, n.len_ms, n.playing, n.seeking.is_some())), app.quality.clone())
                        };
                        let before = seen(app);
                        app.quality = quality;
                        ticks += 1;
                        if ticks % 10 == 0 && app.now.as_ref().is_some_and(|n| n.playing) {
                            app.save_resume(cx);
                        }
                        if let (Some(c), Some(n)) = (clock, app.now.as_mut()) {
                            n.sync_to(c.pos_ms, c.playing);
                            if c.len_ms > 0 {
                                n.len_ms = c.len_ms;
                            }
                            n.playing = c.playing;
                            if c.adopted {
                                // The engine went on to the song it held behind this one.
                                app.gapless_adopt(cx);
                            } else if !c.ended {
                                app.autoplay_tick(cx);
                                app.gapless_tick(c.pos_ms, c.len_ms, cx);
                            }
                            let Some(n) = app.now.as_mut() else { return true };
                            if c.ended {
                                n.playing = false;
                                app.social_tick();
                                if !app.track_stopped(c.failed, c.pos_ms, c.len_ms, cx) {
                                    app.on_ended(cx);
                                }
                            } else {
                                app.social_tick();
                            }
                            // A paused song reads the same every time: nothing to draw again.
                            if c.ended || seen(app) != before {
                                cx.notify();
                            }
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    return;
                }
            }
        })
        .detach();
    }

    /// Shows `text` for a moment.
    /// Toggles a library song's favourite star; undone with a note if Apple refuses.
    pub(super) fn toggle_love(&mut self, id: String, now: bool, cx: &mut Context<Self>) {
        if crate::local::path_of(&id).is_some() {
            return;
        }
        self.loved.insert(id.clone(), now);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let key = id.clone();
            let ok = cx
                .background_executor()
                .spawn(async move { load::set_loved(&id, now) })
                .await;
            if !ok {
                let _ = this.update(cx, |app, cx| {
                    app.loved.insert(key, !now);
                    app.show_toast(crate::i18n::tr("Could not change the favourite"), cx);
                });
            }
        })
        .detach();
    }

    fn show_toast(&mut self, text: String, cx: &mut Context<Self>) {
        self.toast = Some(text);
        self.toast_gen += 1;
        let gen_ = self.toast_gen;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1600)).await;
            let _ = this.update(cx, |app, cx| {
                if app.toast_gen == gen_ {
                    app.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A scroll event over a row of cards, `dx` and `dy` in layout px. True when the row took it. The gesture's first
    /// event says whether it runs sideways, and the whole gesture stays with that: the row follows the fingers, or the
    /// page does. When the fingers lift, the row coasts on the speed they had, as the page does.
    pub(super) fn swipe_row(&mut self, key: &str, dx: f32, dy: f32, max: f32, cx: &mut Context<Self>) -> bool {
        let now = std::time::Instant::now();
        let going = self.row_swipe.take().filter(|s| s.key == key && now - s.at < Duration::from_millis(120));
        let travel = going.as_ref().map_or((0., 0.), |g| g.travel);
        let travel = (travel.0 + dx.abs(), travel.1 + dy.abs());
        // Which way the gesture goes is settled once the fingers have gone far enough to tell: a touchpad's first
        // events are tiny and often lean the other way.
        let settled = going.as_ref().and_then(|g| g.sideways);
        let sideways = settled.unwrap_or(travel.0 > travel.1);
        let speed = if sideways {
            let dt = going.as_ref().map_or(1. / 60., |g| (now - g.at).as_secs_f32().clamp(0.004, 0.1));
            going.as_ref().map_or(0., |g| g.speed) * 0.4 + dx / (dt * 60.) * 0.6
        } else {
            0.
        };
        self.row_swipe = Some(RowSwipe {
            key: key.to_owned(),
            at: now,
            travel,
            sideways: settled.or_else(|| (travel.0 + travel.1 >= SETTLED).then_some(sideways)),
            speed,
        });
        if !sideways || max <= 0. {
            return false;
        }
        self.row_gen += 1;
        self.row_to = None;
        let at = self.rows.get(key).copied().unwrap_or(0.);
        self.rows.insert(key.to_owned(), (at + dx).clamp(-max, 0.));
        cx.notify();
        true
    }

    /// Carries a swiped row on once no newer event has arrived.
    pub(super) fn coast_row(&mut self, key: &str, max: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(speed) = self.row_swipe.as_ref().map(|s| s.speed) else { return };
        let (gen_, key) = (self.row_gen, key.to_owned());
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(50)).await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.coast_on_frame(key, gen_, speed, max, std::time::Instant::now(), window, cx);
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn coast_on_frame(
        &mut self,
        key: String,
        gen_: u64,
        speed: f32,
        max: f32,
        last: std::time::Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if speed.abs() <= 0.3 || self.row_gen != gen_ {
            return;
        }
        cx.on_next_frame(window, move |app, window, cx| {
            if app.row_gen != gen_ {
                return;
            }
            // The speed is per sixtieth of a second, whatever the display's rate.
            let frames = (last.elapsed().as_secs_f32() * 60.).clamp(0.05, 4.);
            let speed = speed * 0.95_f32.powf(frames);
            let at = app.rows.get(&key).copied().unwrap_or(0.);
            let to = (at + speed * frames).clamp(-max, 0.);
            app.rows.insert(key.clone(), to);
            cx.notify();
            if to > -max && to < 0. {
                app.coast_on_frame(key, gen_, speed, max, std::time::Instant::now(), window, cx);
            }
        });
    }

    /// Asks Apple for the profile name and shows it in the account chip; "Account" stays until it arrives.
    fn refresh_account(&mut self, cx: &mut Context<Self>) {
        if !self.signed_in {
            return;
        }
        cx.spawn(async move |this, cx| {
            let name = cx.background_executor().spawn(async { load::fetch_account_name() }).await;
            if let Some(name) = name {
                let _ = this.update(cx, |app, cx| {
                    app.account = name;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The engine is signed in: pick up the session and reload what depends on it.
    fn finish_signin(&mut self, cx: &mut Context<Self>) {
        self.signed_in = load::signed_in();
        self.web_only = load::web_only();
        self.account = load::account_name();
        self.refresh_account(cx);
        self.pages.clear();
        let source = self.source.clone();
        self.fetch(source, cx);
        self.start_library_sync(false, cx);
        cx.spawn(async move |this, cx| {
            let list = cx.background_executor().spawn(async { load::playlists() }).await;
            let _ = this.update(cx, |app, cx| {
                app.playlists = list;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Opens Apple's web page in the computer's browser to sign in there, or gives up on the one that is waiting.
    fn web_sign_in(&mut self, cx: &mut Context<Self>) {
        use std::sync::atomic::Ordering;
        if let Some(stop) = &self.web_waiting {
            stop.store(true, Ordering::SeqCst);
            return;
        }
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.web_waiting = Some(stop.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    crate::web_signin::sign_in(&stop).and_then(|found| {
                        let Some((token, storefront)) = found else { return Ok(false) };
                        load::save_web_session(&token, &storefront)?;
                        Ok(true)
                    })
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.web_waiting = None;
                match done {
                    Ok(true) => app.finish_signin(cx),
                    Ok(false) => {}
                    Err(e) => {
                        log::warn!("web sign-in: {e:#}");
                        app.show_toast(crate::i18n::tr("Couldn’t sign in on the web"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Every Sign Out goes through here: the account is left only once the question is answered.
    fn ask_sign_out(&mut self, cx: &mut Context<Self>) {
        self.confirm_sign_out = true;
        cx.notify();
    }

    /// Signs the engine out and clears what the signed-in session showed.
    fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.leave_account(false, cx);
    }

    /// Signs out; with `forget` the device identity goes too.
    fn leave_account(&mut self, forget: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            // Whether the engine signed out, and whether FairPlay had run. `(false, _)`: recorded for a fresh engine. `None`: the engine did not take it and the request could not be left for its next start either.
            let done = cx
                .background_executor()
                .spawn(async move {
                    let fairplay_ran = crate::engine::auth().is_some_and(|a| a.ready);
                    let ok = if forget {
                        crate::engine::forget_device()
                    } else {
                        crate::engine::sign_out()
                    };
                    if ok {
                        return Some((true, fairplay_ran));
                    }
                    crate::engine::write_sign_out_backstop(forget).ok().map(|()| (false, false))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if done.is_none() {
                    let text = "Couldn't sign out: the engine isn't responding and the sign-out couldn't be recorded. Try again.";
                    app.show_toast(crate::i18n::tr(text), cx);
                    return;
                }
                // Signing out takes the account off this computer, saved details included.
                signin::forget_saved();
                load::forget_web_session();
                crate::prefs::set(crate::migrate::WEB_DONE, true.into());
                if done.is_some_and(|(ok, _)| !ok) {
                    // The engine could not do it: as Electron does, a fresh one completes the recorded sign-out now.
                    app.show_toast(crate::i18n::tr("Couldn't sign out. Restarting Adam to finish…"), cx);
                    // Long enough to read the message before the window closes.
                    cx.spawn(async move |_, cx| {
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                        crate::engine::request_restart();
                        cx.update(|cx| cx.quit());
                    })
                    .detach();
                    return;
                }
                // Apple's libraries stay loaded and tied to the account that just left, so the next sign-in in this
                // process fails: a fresh one is needed.
                if done.is_some_and(|(_, fairplay_ran)| fairplay_ran) {
                    app.forget_resume();
                    crate::engine::request_restart();
                    cx.quit();
                    return;
                }
                app.drm_seen.clear();
                if forget {
                    let text = "This device was forgotten";
                    app.show_toast(crate::i18n::tr(text), cx);
                }
                app.signed_in = load::signed_in();
                app.web_only = load::web_only();
                app.account = load::account_name();
                app.playlists.clear();
                // The song goes with its controls, and so does everything still on its way for it.
                if app.now.take().is_some() {
                    app.play_gen += 1;
                    app.close_mv(cx);
                    app.social_end();
                    cx.background_executor().spawn(async { crate::engine::stop() }).detach();
                }
                app.pages.clear();
                let source = if matches!(app.source, Source::Library(_) | Source::LibraryHome) {
                    Source::Home
                } else {
                    app.source.clone()
                };
                app.fetch(source, cx);
            });
        })
        .detach();
    }

    /// Pause or resume the current track.
    /// What is playing is the video in the video player, in this window or its own: the desktop's controls and the
    /// player bar drive that.
    fn popped_video(&self) -> bool {
        self.mv
            .as_ref()
            .is_some_and(|m| (m.popped || m.full) && self.now.as_ref().is_some_and(|n| n.id == m.info.id))
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.popped_video() {
            return self.mv_toggle(cx);
        }
        let Some(n) = self.now.as_mut() else { return };
        if n.loading {
            return;
        }
        if self.start_restored(cx) {
            return;
        }
        if let Some(video) = self.closed_video() {
            self.start_track(&video, cx);
            return;
        }
        let Some(n) = self.now.as_mut() else { return };
        n.pos_ms = n.live_pos();
        n.pos_at = std::time::Instant::now();
        n.playing = !n.playing;
        let playing = n.playing;
        self.save_resume(cx);
        cx.notify();
        cx.background_executor()
            .spawn(async move {
                if playing {
                    crate::engine::resume();
                } else {
                    crate::engine::pause();
                }
            })
            .detach();
    }

    /// As the web search box: 100 ms after the last keystroke it asks, and every answer newer than the one on show
    /// replaces it, so the list keeps up while the typing goes on.
    fn live_search(&mut self, cx: &mut Context<Self>) {
        let term = self.query.trim().to_owned();
        if term.is_empty() || (self.library_scope && self.signed_in) {
            self.drop_hints();
        }
        self.typing += 1;
        let tick = self.typing;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let alive = this
                .update(cx, |app, cx| {
                    if app.typing != tick {
                        return false;
                    }
                    if term.is_empty() && matches!(app.source, Source::Search(_) | Source::LibrarySearch(_)) {
                        // An emptied box returns to the categories.
                        app.live = true;
                        app.fetch(Source::Landing, cx);
                    }
                    !term.is_empty() && !(app.library_scope && app.signed_in)
                })
                .unwrap_or(false);
            if !alive {
                return;
            }
            let got = cx.background_executor().spawn(async move { load::suggest(&term) }).await;
            let Ok(h) = got else { return };
            let top = h.top.clone();
            let shown = this.update(cx, |app, cx| {
                if app.hints_shown >= tick {
                    return false;
                }
                app.hints = Some(Arc::new(h));
                app.hints_shown = tick;
                app.hint_sel = None;
                app.hints_open = true;
                cx.notify();
                true
            });
            if !shown.unwrap_or(false) {
                return;
            }
            let art = cx.background_executor().spawn(async move { load::suggest_art(&top) }).await;
            let _ = this.update(cx, |app, cx| {
                if app.hints_shown != tick {
                    return;
                }
                if let Some(h) = app.hints.take() {
                    let mut all = h.art.clone();
                    all.extend(art);
                    app.hints = Some(Arc::new(load::Hints {
                        terms: h.terms.clone(),
                        top: h.top.clone(),
                        art: all,
                    }));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Closes the dropdown and ignores the answers still on their way.
    fn drop_hints(&mut self) {
        self.typing += 1;
        self.hints_shown = self.typing;
        self.hints_open = false;
    }

    /// The rows of the dropdown: the text completions, then the best matches.
    fn hint_count(&self) -> usize {
        self.hints.as_ref().map_or(0, |h| h.terms.len() + h.top.len())
    }

    /// Opens the row `i` of the dropdown: a completion searches for it, a match opens its page.
    fn pick_hint(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(h) = self.hints.clone() else { return };
        self.drop_hints();
        if let Some(t) = h.terms.get(i) {
            self.query = t.term.clone();
            self.library_scope = false;
            self.live = false;
            self.open(Source::Search(t.term.clone()), cx);
        } else if let Some(item) = h.top.get(i - h.terms.len()) {
            match opens(item) {
                Some(src) => self.open(src, cx),
                None => self.open(Source::Search(item.name.clone()), cx),
            }
        }
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let term = self.query.trim().to_owned();
        if term.is_empty() {
            return;
        }
        let source = if self.library_scope && self.signed_in {
            Source::LibrarySearch(term)
        } else {
            Source::Search(term)
        };
        self.open(source, cx);
    }

    /// "Apple Music | Your Library".
    fn scope_toggle(&self, cx: &mut Context<Self>) -> Div {
        let part = |id: &'static str, label: &'static str, on: bool, library: bool, cx: &mut Context<Self>| {
            div()
                .id(id)
                .debug_selector(|| id.to_owned())
                .px(px(10.))
                .h(px(28.))
                .flex()
                .items_center()
                .rounded_full()
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(if on { text() } else { tok(LABEL_3) })
                .bg(if on { crate::theme::ink(0.2) } else { rgba(0x00000000) })
                .child(crate::i18n::tr(label))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.library_scope = library;
                    app.submit(cx);
                    cx.notify();
                }))
        };
        let mut row = div()
            .debug_selector(|| "scope-toggle".into())
            .block_mouse_except_scroll()
            .backdrop_blur(px(24.))
            .backdrop_saturate(1.6)
            .flex()
            .items_center()
            .p(px(3.))
            .rounded_full()
            .bg(tok(FILL_HOVER))
            .border_1()
            .border_color(tok(SEPARATOR))
            .child(part("scope-cat", "Apple Music", !self.library_scope, false, cx));
        if self.signed_in {
            row = row.child(part("scope-lib", "Your Library", self.library_scope, true, cx));
        }
        row
    }

    /// The Search page's top bar: the pill centred, the scope toggle at the right.
    fn search_bar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        div()
            .relative()
            .h(px(64.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .px(px(40.))
            .child(self.search_box(window, cx))
            .child(
                div()
                    .absolute()
                    .right(px(36.))
                    .top(px(14.))
                    .child(self.scope_toggle(cx)),
            )
    }

    /// "Recently Searched": up to eight cards of what was last opened.
    fn recent_block(&self, cx: &mut Context<Self>, legacy: bool) -> Option<Div> {
        if self.recent.is_empty() {
            return None;
        }
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .pr(px(54.))
            .child(shelf_title(&crate::i18n::tr("Recently Searched"), false))
            .child(
                div()
                    .id("clear-recent")
                    .cursor_pointer()
                    .text_size(px(15.))
                    .text_color(rgb(0xff453a))
                    .child(crate::i18n::tr("Clear"))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.recent.clear();
                        save_recent(&app.recent);
                        cx.notify();
                    })),
            );
        // The cards are as wide as the category bricks below them, in the same columns, as on the web.
        let side = figma::side_shown(self.sidebar_open, self.sidebar_pinned, self.view_w);
        let avail = self.view_w - if side { 213. } else { 0. } - 72. - 24.;
        let (cols, gap) = figma::brick_columns(self.view_w, self.panel != 0);
        let card_w = ((avail - gap * (cols - 1.)) / cols).floor().max(200.);
        let mut row = div().flex().flex_row().flex_wrap().gap(px(gap)).mt(px(13.));
        for (i, r) in self.recent.iter().enumerate() {
            let (term, artist) = (r.term.clone(), r.artist.clone());
            // An artist's picture is round, as everywhere.
            let round = px(if artist.is_some() { 21. } else { crate::theme::R_THUMB });
            let thumb = div()
                .size(px(42.))
                .flex_none()
                .rounded(round)
                .overflow_hidden()
                .bg(tok(FILL_ROW));
            let thumb = match &r.art {
                Some(p) => thumb.child(img(p.clone()).size(px(42.)).rounded(round).object_fit(ObjectFit::Cover)),
                None => thumb,
            };
            row = row.child(
                div()
                    .id(("recent", i))
                    .w(px(card_w))
                    .h(px(70.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(R_CONTROL))
                    .border_1()
                    .border_color(tok(SEPARATOR))
                    .bg(surface(0xffffff0a))
                    .cursor_pointer()
                    .hover(|s| s.bg(tok(FILL_ROW)))
                    .child(thumb)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .line_height(px(19.))
                                    .text_color(text())
                                    .truncate()
                                    .child(r.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(15.))
                                    .text_color(muted())
                                    .truncate()
                                    .child(r.subtitle.clone()),
                            ),
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(id) = &artist {
                            app.open(Source::Artist(id.clone()), cx);
                            return;
                        }
                        app.query = term.clone();
                        app.library_scope = false;
                        app.open(Source::Search(term.clone()), cx);
                    })),
            );
        }
        // The old page insets its sections by 40 and spaces them itself; the current one lays them out in one column.
        let block = div().flex().flex_col().child(head).child(row);
        Some(if legacy { block.pl(px(40.)).mb(px(34.)) } else { block })
    }

    fn player_bar(&self) -> Div {
        let icon = |name: &'static str, size: f32| {
            svg()
                .path(format!("icons/{name}.svg"))
                .size(px(size))
                .flex_none()
                .text_color(text())
        };
        div()
            .absolute()
            .bottom(px(20.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(668.))
                    .h(px(56.))
                    .px(px(16.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .bg(tok(crate::theme::MENU_GLASS))
                    .backdrop_blur(px(24.))
                    .border_1()
                    .border_color(tok(FILL_HOVER))
                    .backdrop_blur(px(14.))
                    .backdrop_saturate(1.6)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("shuffle", 24.))
                            .child(icon("prev", 24.))
                            .child(icon("play", 24.))
                            .child(icon("next", 24.))
                            .child(icon("repeat", 24.)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(56.))
                            .mx(px(16.))
                            .rounded(px(R_CONTROL))
                            .bg(tok(FILL_ROW)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(icon("lyrics", 20.))
                            .child(icon("queue", 20.))
                            .child(icon("volume", 22.)),
                    ),
            )
    }
}

// ── drawing a page ──────────────────────────────────────────────────────────

fn art(loaded: &Loaded, item: &Item, hero: bool) -> Option<std::path::PathBuf> {
    let a = if hero {
        item.hero_artwork.as_ref().or(item.artwork.as_ref())
    } else {
        item.artwork.as_ref()
    };
    a.and_then(|a| {
        lazy::drawn(&a.url);
        loaded.art.get(&a.url)
    })
    .cloned()
}

fn picture(loaded: &Loaded, item: &Item, w: f32, h: f32, hero: bool, radius: f32) -> Div {
    let frame = div().w(px(w)).h(px(h)).flex_none().overflow_hidden().bg(tok(FILL_ROW));
    let frame = if item.kind == "artists" {
        frame.rounded_full()
    } else {
        frame.rounded(px(radius))
    };
    match art(loaded, item, hero) {
        Some(path) => {
            let pic = img(path).w(px(w)).h(px(h)).object_fit(ObjectFit::Cover);
            frame.child(if item.kind == "artists" { pic.rounded_full() } else { pic.rounded(px(radius)) })
        }
        None => frame,
    }
}

/// A play button that appears over a tile while the pointer is on it.
fn play_badge() -> Div {
    div()
        .absolute()
        .left(px(10.))
        .bottom(px(10.))
        .size(px(32.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x000000a6))
        .opacity(0.)
        .group_hover("tile", |s| s.opacity(1.))
        .child(svg().path("icons/play.svg").size(px(16.)).text_color(rgb(0xffffff)))
}

/// The 228 px lockup of the web player: square art, a title, a subtitle.
fn lockup(loaded: &Loaded, item: &Item) -> Div {
    let mut t = div().flex().flex_col().w(px(228.)).mt(px(3.));
    t = t.child(
        div()
            .text_size(px(12.))
            .line_height(px(15.))
            .text_color(text())
            .truncate()
            .child(item.name.clone()),
    );
    if let Some(sub) = &item.subtitle {
        t = t.child(
            div()
                .text_size(px(12.))
                .line_height(px(15.))
                .text_color(muted())
                .truncate()
                .child(sub.clone()),
        );
    }
    let mut art = div().relative().child(picture(loaded, item, 228., 228., false, 7.));
    if item.play.is_some() {
        art = art.child(play_badge());
    }
    div().group("tile").flex().flex_col().flex_none().child(art).child(t)
}

/// A browse category: a flat colour with its picture faded into it, the name at the bottom left.
fn brick(loaded: &Loaded, item: &Item) -> Div {
    let colour = item
        .artwork
        .as_ref()
        .and_then(|a| a.bg_color.as_deref())
        .and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
        .unwrap_or(0x3a3a3c);
    let mut tile = div()
        .group("tile")
        .relative()
        .flex_none()
        .w(px(274.))
        .h(px(155.))
        .rounded(px(R_GROUP))
        .overflow_hidden()
        .bg(rgb(colour));
    if let Some(path) = art(loaded, item, false) {
        tile = tile.child(
            img(path)
                .absolute()
                .top_0()
                .left_0()
                .w(px(274.))
                .h(px(155.))
                .rounded(px(R_GROUP))
                .object_fit(ObjectFit::Cover)
                .opacity(0.3),
        );
    }
    tile.child(
        div()
            .absolute()
            .left(px(12.))
            .bottom(px(9.))
            .text_size(px(15.))
            .line_height(px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(0xffffff))
            .child(item.name.clone()),
    )
    .hover(|s| s.opacity(0.9))
}

/// The 277x370 "power swoosh" tile: tall art with its text over the bottom.
fn swoosh(loaded: &Loaded, item: &Item) -> Div {
    let mut texts = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .px(px(16.))
        .pb(px(14.))
        .pt(px(24.))
        .flex()
        .flex_col()
        .bg(rgba(0x00000059));
    texts = texts.child(
        div()
            .text_size(px(13.))
            .line_height(px(16.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(0xffffff))
            .truncate()
            .child(item.name.clone()),
    );
    if let Some(sub) = &item.subtitle {
        texts = texts.child(
            div()
                .text_size(px(11.))
                .line_height(px(14.))
                .text_color(tok(LABEL))
                .truncate()
                .child(sub.clone()),
        );
    }
    div()
        .relative()
        .flex_none()
        .w(px(277.))
        .h(px(370.))
        .child(picture(loaded, item, 277., 370., false, 10.))
        .child(texts)
}

/// Where Next (`delta` > 0) or Previous goes in a queue of `n`: the next song, a random other one with shuffle, the
/// first again past the end with repeat-all; `None` at an end that does not wrap.
fn pick_next(n: usize, pos: usize, delta: i32, shuffle: bool, repeat_all: bool, rand: usize) -> Option<usize> {
    if n == 0 {
        return None;
    }
    if shuffle && n > 1 {
        return Some((pos + 1 + rand % (n - 1)) % n);
    }
    let p = pos as i32 + delta;
    if p < 0 {
        Some(0)
    } else if p as usize >= n {
        repeat_all.then_some(0)
    } else {
        Some(p as usize)
    }
}

/// The station that plays "like" a song, album, artist or playlist: Apple's station id is `ra.` and the catalog id.
fn station_source(item: &Item) -> Option<Source> {
    let kind = ["song", "album", "artist", "playlist"].iter().find(|k| item.kind.contains(*k))?;
    let id = item
        .catalog_id
        .as_deref()
        .filter(|c| !c.is_empty())
        .unwrap_or(item.id.as_str());
    let ok = id.starts_with("pl.") || (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
    if !ok || (*kind == "playlist" && id.starts_with("p.")) {
        return None;
    }
    Some(Source::Station(format!("ra.{id}"), format!("{} Station", item.name)))
}

fn clock(ms: i64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

fn song_row(loaded: &Loaded, n: usize, item: &Item) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(52.))
        .pr(px(40.))
        .child(
            div()
                .w(px(24.))
                .text_size(px(13.))
                .text_color(muted())
                .child(format!("{}", n + 1)),
        )
        .child(picture(loaded, item, 40., 40., false, crate::theme::R_THUMB))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(text())
                        .truncate()
                        .child(item.name.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(muted())
                        .truncate()
                        .child(item.subtitle.clone().unwrap_or_default()),
                ),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(muted())
                .child(item.duration_ms.map(clock).unwrap_or_default()),
        )
}

/// The album id in a song's web link (`.../album/<name>/<albumId>?i=<songId>`).
pub(crate) fn album_of_url(url: &str) -> Option<String> {
    let (path, _) = url.split_once('?').unwrap_or((url, ""));
    let id = path.rsplit('/').next()?;
    (path.contains("/album/") && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then(|| id.to_owned())
}

/// What a tile opens, where there is a page for it.
fn opens(item: &Item) -> Option<Source> {
    match item.kind.as_str() {
        "genres" => Some(Source::Genre(item.id.clone())),
        // "More to Explore" on the New page.
        "links" => match item.name.as_str() {
            "Browse by Genre" => Some(Source::Genres),
            "Charts" => Some(Source::Charts),
            "Moods and Activities" => Some(Source::Landing),
            "Concerts" => None,
            other => Some(Source::Search(other.to_lowercase())),
        },
        "library-playlists" => Some(Source::Playlist(item.id.clone(), item.name.clone())),
        "playlists" => Some(Source::Playlist(item.id.clone(), item.name.clone())),
        "albums" => Some(Source::Album(item.id.clone())),
        "music-videos" if item.id.bytes().all(|b| b.is_ascii_digit()) => {
            Some(Source::MusicVideo(item.id.clone(), item.name.clone()))
        }
        "library-albums" => Some(match item.catalog_id.clone() {
            Some(id) => Source::LibraryAlbum(id),
            None => Source::Playlist(item.id.clone(), item.name.clone()),
        }),
        "artists" => Some(Source::Artist(item.id.clone())),
        // Without a catalog link, the page loader looks it up from the library id.
        "library-artists" => Some(Source::Artist(item.catalog_id.clone().unwrap_or_else(|| item.id.clone()))),
        // A song opens the album it is on.
        "songs" | "library-songs" => item
            .catalog_id
            .clone()
            .or_else(|| album_of_url(item.url.as_deref()?))
            .map(Source::Album),
        "stations" => Some(Source::Station(item.id.clone(), item.name.clone())),
        // A library video is a copy of a catalog one: the catalog id (the library list asks for it) opens the player.
        "library-music-videos" => Some(
            match item.catalog_id.as_deref().filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit())) {
                Some(id) => Source::MusicVideo(id.to_owned(), item.name.clone()),
                None => Source::Search(item.name.clone()),
            },
        ),
        // An uploaded video (an interview, a show episode) has a page and a player of its own.
        "uploaded-videos" if item.id.bytes().all(|b| b.is_ascii_digit()) && !item.id.is_empty() => {
            Some(Source::MusicVideo(format!("u{}", item.id), item.name.clone()))
        }
        // These have no page of their own here: open what the name finds.
        "apple-curators" | "curators" | "music-videos" | "uploaded-videos" | "music-movies" => {
            Some(Source::Search(item.name.trim_end_matches(" Station").to_owned()))
        }
        // A hero card on the New page links to the page of what it features.
        "editorial-elements" | "editorial-items" => {
            // A card with no link of its own (a DJ mix): what its title finds is the closest thing to open.
            let Some(url) = item.url.as_deref() else {
                return Some(Source::Search(item.name.split(':').next().unwrap_or(&item.name).trim().to_owned()));
            };
            let id = url.rsplit('/').next()?.split('?').next()?.to_owned();
            // The search landing's bricks: the charts, and (not offered here) concerts.
            if url.contains("viewTop") {
                return Some(Source::Charts);
            }
            if url.ends_with("/concerts") {
                return None;
            }
            // A legacy store room has no API: what its badge names is the closest thing to open.
            if url.contains("viewMultiRoom") {
                return item.badge.clone().map(|b| Source::Search(b.to_lowercase()));
            }
            if url.contains("/playlist/") && id.starts_with("pl.") {
                Some(Source::Playlist(id, item.name.clone()))
            } else if url.contains("/album/") && id.bytes().all(|b| b.is_ascii_digit()) {
                Some(Source::Album(id))
            } else if url.contains("/station/") && id.starts_with("ra.") {
                Some(Source::Station(id, item.name.clone()))
            } else if url.contains("/artist/") && id.bytes().all(|b| b.is_ascii_digit()) {
                Some(Source::Artist(id))
            } else if url.contains("/music-video/") && id.bytes().all(|b| b.is_ascii_digit()) {
                Some(Source::MusicVideo(id, item.name.clone()))
            } else {
                // A feature with no page of its own here (a DJ mix, a curator's room): what its name finds is the
                // closest thing to open, as for the cards above, rather than a card that does nothing.
                Some(Source::Search(item.name.clone()))
            }
        }
        _ => None,
    }
}

fn shelf_title(title: &str, more: bool) -> Div {
    let mut t = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(22.))
        .text_size(px(17.))
        .line_height(px(22.))
        .font_weight(FontWeight::BOLD)
        .text_color(text())
        .child(title.to_owned());
    if more {
        t = t.child(svg().path("icons/chev.svg").size(px(16.)).text_color(muted()));
    }
    t
}

fn section(loaded: &Loaded, index: usize, s: &Section, cx: &mut Context<App>) -> Div {
    let mut block = div().flex().flex_col().pl(px(40.)).mb(px(34.));
    if let Some(title) = &s.title {
        block = block.child(shelf_title(&crate::i18n::tr(title), s.has_more));
    }
    let gap = px(if s.kind == SectionKind::Hero { 9. } else { 13. });
    let items = s.items.iter().take(30);
    match s.kind {
        SectionKind::List => {
            let mut col = div().flex().flex_col().mt(gap);
            for (n, i) in items.take(25).enumerate() {
                col = col.child(song_row(loaded, n, i));
            }
            block.child(col)
        }
        SectionKind::Banner => block.child(
            div()
                .mt(gap)
                .text_color(muted())
                .child(s.subtitle.clone().unwrap_or_default()),
        ),
        SectionKind::Links => {
            let mut col = div().flex().flex_col().gap(px(4.)).mt(gap);
            for i in items {
                col = col.child(div().text_color(rgb(PINK)).child(i.name.clone()));
            }
            block.child(col)
        }
        SectionKind::Bricks => {
            let mut grid = div().flex().flex_row().flex_wrap().gap(px(20.)).mt(gap).pr(px(40.));
            for (n, i) in items.enumerate() {
                let tile = brick(loaded, i);
                grid = grid.child(match opens(i) {
                    Some(target) => tile
                        .id(("brick", index * 1000 + n))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
                        .into_any_element(),
                    None => tile.into_any_element(),
                });
            }
            block.child(grid)
        }
        kind => {
            let mut row = div()
                .id(("row", index))
                .flex()
                .flex_row()
                .gap(px(20.))
                .mt(gap)
                .pr(px(40.))
                .overflow_x_scroll()
                .restrict_scroll_to_axis();
            for (n, i) in items.enumerate() {
                let tile = match kind {
                    SectionKind::Hero => swoosh(loaded, i),
                    _ => lockup(loaded, i),
                };
                row = row.child(match opens(i) {
                    Some(target) => tile
                        .id(("tile", index * 1000 + n))
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| app.open(target.clone(), cx)))
                        .into_any_element(),
                    None => tile.into_any_element(),
                });
            }
            block.child(row)
        }
    }
}

fn page_title(source: &Source, page_title: &str) -> String {
    match source {
        Source::Search(_) | Source::LibrarySearch(_) | Source::Landing => String::new(),
        _ => page_title.to_owned(),
    }
}

/// A short pulse while a page loads.
fn loading() -> impl IntoElement {
    div()
        .pl(px(40.))
        .pt(px(32.))
        .text_color(muted())
        .child(crate::i18n::tr("Loading…"))
        .with_animation(
            "loading",
            Animation::new(Duration::from_millis(900))
                .repeat()
                .with_easing(pulsating_between(0.35, 1.0)),
            |el, v| el.opacity(v),
        )
}

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::theme::set_density(crate::theme::scale() * window.scale_factor());
        // A change of focus draws the window again, so this is never out of date.
        self.away = !window.is_window_active();
        let pictures = self.pictures.get_or_insert_with(|| crate::pictures::Pictures::new(cx)).clone();
        pictures.update(cx, |p, cx| p.next_frame(window, cx));
        lazy::new_frame();
        let window_body = gpui::image_cache(pictures).size_full().child(self.render_window(window, cx));
        self.pump_art(cx);
        div()
            .size_full()
            .on_drop(cx.listener(|app, dropped: &gpui::ExternalPaths, _, cx| app.open_files(dropped.paths().to_vec(), cx)))
            .child(window_body)
    }
}

impl App {
    fn render_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        if std::mem::take(&mut self.signin_focus) {
            window.focus(&self.focus, cx);
        }
        if self.redesign {
            return self.render_figma(window, cx).into_any_element();
        }
        let searching = matches!(
            self.source,
            Source::Landing | Source::Search(_) | Source::LibrarySearch(_)
        );
        let mut page = div()
            .id("page")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .pb(px(100.));
        match &self.state {
            State::Loading => page = page.child(loading()),
            State::Failed(e) => {
                page = page.child(div().pl(px(40.)).pt(px(32.)).text_color(rgb(ACCENT)).child(e.clone()))
            }
            State::Ready(l) => {
                let title = page_title(&self.source, &l.page.title);
                let mut content = div().flex().flex_col();
                if !title.is_empty() {
                    content = content.child(
                        div()
                            .pl(px(40.))
                            .pt(px(32.))
                            .mb(px(40.))
                            .text_size(px(34.))
                            .line_height(px(40.))
                            .font_family(font_display())
                            .font_weight(FontWeight::BOLD)
                            .text_color(text())
                            .child(title),
                    );
                } else {
                    content = content.child(div().h(px(12.)));
                }
                if matches!(self.source, Source::Landing) {
                    content = content.children(self.recent_block(cx, true));
                }
                if l.page.sections.is_empty() {
                    content = content.child(
                        div()
                            .pl(px(40.))
                            .text_color(muted())
                            .child(crate::i18n::tr("Nothing here.")),
                    );
                }
                for (i, s) in l.page.sections.iter().enumerate() {
                    content = content.child(section(l, i, s, cx));
                }
                // A new page fades in.
                page = page.child(content.with_animation(
                    ("fade", self.generation),
                    Animation::new(Duration::from_millis(260)),
                    |el, v| el.opacity(v),
                ));
            }
        }
        let page = if searching {
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(self.search_bar(window, cx))
                .child(div().flex_1().min_h_0().child(page))
                .into_any_element()
        } else {
            page.into_any_element()
        };
        div()
            .flex()
            .flex_row()
            .size_full()
            .bg(crate::theme::ground())
            .font_family(font())
            .text_size(px(13.))
            .text_color(text())
            .child(self.sidebar(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(page)
                    .child(self.player_bar()),
            )
            .into_any_element()
    }
}

/// What the player bar says when something would not play. The engine's own message (routes, HTTP codes) goes to the log:
/// it is for developers, not for the person listening.
pub(crate) fn friendly(e: &str) -> String {
    log::warn!("playback failed: {e}");
    let l = e.to_lowercase();
    let msg = if l.contains("sign in") || l.contains("not signed in") || l.contains("401") || l.contains("403") {
        "Sign in to play this"
    } else if l.contains("nothing to play") {
        "Nothing to play here"
    } else if l.contains("audio device") || l.contains("format") {
        "The audio output could not play this"
    } else if l.contains("timed out") || l.contains("connect") || l.contains("dns") || l.contains("network") {
        "Can't reach Apple Music. Check your connection"
    } else {
        "Couldn't play this. Try again"
    };
    crate::i18n::tr(msg)
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    fn item(kind: &str, id: &str, catalog: Option<&str>) -> Item {
        Item {
            id: id.into(),
            kind: kind.into(),
            name: "X".into(),
            catalog_id: catalog.map(str::to_owned),
            ..Item::default()
        }
    }

    #[test]
    fn next_and_previous_stop_at_the_ends_unless_repeat_all() {
        assert_eq!(pick_next(3, 0, 1, false, false, 0), Some(1));
        assert_eq!(pick_next(3, 2, 1, false, false, 0), None);
        assert_eq!(pick_next(3, 2, 1, false, true, 0), Some(0));
        assert_eq!(pick_next(3, 0, -1, false, false, 0), Some(0));
        assert_eq!(pick_next(0, 0, 1, false, true, 0), None);
    }

    #[test]
    fn shuffle_never_picks_the_song_that_is_playing() {
        for pos in 0..5 {
            for rand in 0..40 {
                let p = pick_next(5, pos, 1, true, false, rand).unwrap();
                assert_ne!(p, pos);
                assert!(p < 5);
            }
        }
        // Every other song can come up.
        let seen: std::collections::HashSet<_> = (0..4).map(|r| pick_next(5, 2, 1, true, false, r).unwrap()).collect();
        assert_eq!(seen.len(), 4);
        // A queue of one just stays.
        assert_eq!(pick_next(1, 0, 1, true, false, 7), None);
    }

    #[test]
    fn a_station_is_ra_and_the_catalog_id() {
        let s = |i: &Item| station_source(i);
        assert_eq!(s(&item("songs", "656015921", None)), Some(Source::Station("ra.656015921".into(), "X Station".into())));
        assert_eq!(s(&item("library-songs", "i.abc", Some("656015921"))), Some(Source::Station("ra.656015921".into(), "X Station".into())));
        assert_eq!(s(&item("albums", "656015920", None)), Some(Source::Station("ra.656015920".into(), "X Station".into())));
        assert_eq!(s(&item("artists", "3249567", None)), Some(Source::Station("ra.3249567".into(), "X Station".into())));
        assert_eq!(
            s(&item("playlists", "pl.274a3041540a4545909ca2fc531727d6", None)),
            Some(Source::Station("ra.pl.274a3041540a4545909ca2fc531727d6".into(), "X Station".into()))
        );
        // A library-only item (no catalog id) and a user playlist have no station; neither do stations and videos.
        assert_eq!(s(&item("library-songs", "i.abc", None)), None);
        assert_eq!(s(&item("playlists", "p.xyz", None)), None);
        assert_eq!(s(&item("stations", "ra.1", None)), None);
        assert_eq!(s(&item("music-videos", "123", None)), None);
    }
}

#[cfg(test)]
mod library_video_tests {
    use super::*;

    #[test]
    fn an_uploaded_video_opens_its_own_page() {
        let it = Item { id: "6848282925".into(), kind: "uploaded-videos".into(), name: "Rocket Hour".into(), ..Default::default() };
        assert_eq!(opens(&it), Some(Source::MusicVideo("u6848282925".into(), "Rocket Hour".into())));
        let bad = Item { id: "x".into(), ..it };
        assert_eq!(opens(&bad), Some(Source::Search("Rocket Hour".into())));
    }

    #[test]
    fn a_library_video_opens_its_catalog_video_or_else_a_search() {
        let mut it = Item { id: "i.v1".into(), kind: "library-music-videos".into(), name: "Clip".into(), ..Default::default() };
        assert_eq!(opens(&it), Some(Source::Search("Clip".into())), "no catalog copy: the name finds it");
        it.catalog_id = Some("1162227943".into());
        assert_eq!(opens(&it), Some(Source::MusicVideo("1162227943".into(), "Clip".into())));
        it.catalog_id = Some("i.other".into());
        assert_eq!(opens(&it), Some(Source::Search("Clip".into())));
    }
}

#[cfg(test)]
mod song_id_tests {
    use super::*;

    fn item() -> Item {
        Item { id: "i.abc".into(), kind: "library-songs".into(), name: "s".into(), ..Default::default() }
    }

    #[test]
    fn a_songs_catalog_id_is_found_where_apple_puts_it() {
        let mut i = item();
        assert_eq!(song_id(&i), None, "a library-only song has no catalog id");
        i.catalog_id = Some("123".into());
        assert_eq!(song_id(&i), Some("123".into()));
        i.play = Some(serde_json::json!({"catalogId": "456", "id": "789"}));
        assert_eq!(song_id(&i), Some("456".into()), "the play parameters win");
        i.play = Some(serde_json::json!({"id": "789"}));
        i.catalog_id = None;
        assert_eq!(song_id(&i), Some("789".into()));
        i.play = Some(serde_json::json!({"id": "i.notdigits"}));
        assert_eq!(song_id(&i), None, "only digits are a catalog id");
    }

    #[test]
    fn a_picture_is_taken_from_the_loaded_files() {
        let item = Item {
            artwork: Some(bad_apple_ampapi::pages::Artwork { url: "u".into(), width: 1, height: 1, bg_color: None }),
            hero_artwork: Some(bad_apple_ampapi::pages::Artwork { url: "h".into(), width: 1, height: 1, bg_color: None }),
            ..Default::default()
        };
        let mut art_map = std::collections::HashMap::new();
        art_map.insert("u".to_owned(), std::path::PathBuf::from("/a"));
        art_map.insert("h".to_owned(), std::path::PathBuf::from("/b"));
        let l = Loaded {
            page: std::sync::Arc::new(bad_apple_ampapi::pages::Page { kind: "x".into(), title: "x".into(), sections: vec![], next_offset: None, total: None }),
            art: art_map,
            loved: Default::default(),
        };
        assert_eq!(art(&l, &item, false), Some("/a".into()));
        assert_eq!(art(&l, &item, true), Some("/b".into()), "a hero banner uses the wide picture");
        assert_eq!(art(&l, &Item::default(), false), None);
    }
}
