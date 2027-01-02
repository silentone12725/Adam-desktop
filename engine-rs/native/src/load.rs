//! Fetching a page and its pictures, off the UI thread.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bad_apple_ampapi::Api;
use bad_apple_ampapi::pages::{self, Page, SectionKind};
use bad_apple_core::context::Context;
use bad_apple_http::{Client, HttpGet};
use anyhow::{Context as _, Result};
use serde_json::Value;

const SF: &str = "us";

/// Apple's Music API root (a test points it at a local server).
pub(crate) fn amp() -> String {
    #[cfg(test)]
    if let Some(b) = TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return b;
    }
    "https://amp-api.music.apple.com".to_owned()
}

#[cfg(test)]
pub(crate) static TEST_BASE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The catalog client, aimed at [`amp`].
fn api() -> Api {
    // One client for every call, so the connection to Apple stays open (a new one costs a TLS handshake, on every
    // keystroke of the search box).
    static HTTP: std::sync::OnceLock<Arc<Client>> = std::sync::OnceLock::new();
    let http = HTTP.get_or_init(|| Arc::new(Client::new(Duration::from_secs(30))));
    let mut a = Api::new(http.clone());
    let b = amp();
    a.api_base.clone_from(&b);
    a.amp_base_url = b;
    a
}

/// The language Apple's text comes back in, from the system locale (`LC_ALL`, `LC_MESSAGES`, `LANG`), as a tag like
/// `de-DE`. Anything that is not a plain `xx` or `xx-YY` tag (`C`, `POSIX`, empty) is English.
pub fn lang() -> &'static str {
    static L: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    L.get_or_init(|| {
        let raw = ["ADAM_LANG", "LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|v| !v.is_empty())
            .unwrap_or_default();
        parse_locale(&raw)
    })
}

/// `de_DE.UTF-8` -> `de-DE`, `pt` -> `pt`, `C` -> `en-US`.
pub fn parse_locale(raw: &str) -> String {
    let base = raw.split(['.', '@']).next().unwrap_or("");
    let mut parts = base.split(['_', '-']);
    let lang = parts.next().unwrap_or("").to_ascii_lowercase();
    if !(2..=3).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_lowercase()) || lang == "c" {
        return "en-US".into();
    }
    match parts.next() {
        Some(r) if r.len() == 2 && r.bytes().all(|b| b.is_ascii_alphabetic()) => {
            format!("{lang}-{}", r.to_ascii_uppercase())
        }
        _ => lang,
    }
}

/// The storefront a signed-out visitor gets: the locale's country when Apple has a storefront there, else `us`.
fn locale_storefront() -> String {
    let region = lang()
        .split('-')
        .nth(1)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if STOREFRONTS.iter().any(|(_, c)| *c == region) {
        region
    } else {
        SF.to_owned()
    }
}
/// The size a card's picture is fetched at (the display size is 160 px, so this is sharp at 2x).

/// What to show.
#[derive(Clone, PartialEq, Debug)]
pub enum Source {
    Home,
    New,
    Charts,
    /// Apple's radio page: live stations, episodes, hosts, stations by genre.
    Radio,
    /// The charts of one genre.
    Genre(String),
    /// An editorial room (a shelf's "see all"): its id and title.
    Room(String, String),
    Genres,
    Landing,
    Search(String),
    /// A search of the user's own library.
    LibrarySearch(String),
    /// One of the user's library lists: `recent`, `albums`, `artists`, `songs`, `playlists`, `music-videos`.
    Library(&'static str),
    History,
    /// The Library overview: several lists on one page.
    LibraryHome,
    /// A catalog album's page.
    Album(String),
    /// The same album opened from the user's library: its songs alone, without the catalogue's shelves.
    LibraryAlbum(String),
    /// A catalog artist's page.
    Artist(String),
    /// One of the user's library playlists: its id and name.
    Playlist(String, String),
    /// A radio station: its id and name. Its tracks are the next ones Apple queues for it.
    Station(String, String),
    /// A catalog music video's page: its id and name.
    MusicVideo(String, String),
    /// The sound files in the user's music folder: nothing is asked of Apple.
    Local,
}

impl Source {
    pub fn from_args(args: &[String]) -> Source {
        match args.first().map(String::as_str) {
            Some("home") => Source::Home,
            Some("new") => Source::New,
            Some("charts") => Source::Charts,
            Some("radio") => Source::Radio,
            Some("genres") => Source::Genres,
            Some("landing") => Source::Landing,
            Some("history") => Source::History,
            Some("local") => Source::Local,
            Some("library-home") => Source::LibraryHome,
            Some("playlist") => Source::Playlist(args.get(1).cloned().unwrap_or_default(), String::new()),
            Some("music-video") => Source::MusicVideo(args.get(1).cloned().unwrap_or_default(), String::new()),
            Some("album") => Source::Album(args.get(1).cloned().unwrap_or_default()),
            Some("artist") => Source::Artist(args.get(1).cloned().unwrap_or_default()),
            Some("library") => Source::Library(
                LIBRARY
                    .iter()
                    .map(|l| l.0)
                    .find(|k| Some(*k) == args.get(1).map(String::as_str))
                    .unwrap_or("recent"),
            ),
            Some("search") => Source::Search(args[1..].join(" ")),
            Some("library-search") => Source::LibrarySearch(args[1..].join(" ")),
            _ => Source::Home,
        }
    }

    pub fn needs_user(&self) -> bool {
        matches!(
            self,
            Source::Home
                | Source::LibraryHome
                | Source::LibrarySearch(_)
                | Source::Library(_)
                | Source::History
                | Source::Playlist(..)
                | Source::Station(..)
        )
    }
}

/// The library lists: path name, label, how they are laid out.
pub const LIBRARY: [(&str, &str); 6] = [
    ("recent", "Recently Added"),
    ("albums", "Albums"),
    ("artists", "Artists"),
    ("songs", "Songs"),
    ("playlists", "Playlists"),
    ("music-videos", "Music Videos"),
];

/// The listener's session: the Music-User-Token and storefront the engine keeps in its `drm/files` folder.
struct Session {
    token: String,
    storefront: String,
}

/// Where the signed-in session lives: Bad Apple's config directory (`~/.config/adam` on Linux, `%APPDATA%\\adam` on Windows).
pub fn session_dir() -> PathBuf {
    bad_apple_appdir::config().join("drm").join("files")
}

/// Whether a directory found by walking upward may be trusted: owned by this user and writable by nobody else, so
/// that another account cannot plant a library or a session above the working directory (in `/tmp`, say).
pub(crate) fn ours(dir: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(m) = std::fs::metadata(dir) else { return false };
        // The owner of this process is whoever owns the home directory it runs with.
        let me = std::env::var_os("HOME").and_then(|h| std::fs::metadata(h).ok()).map(|h| h.uid());
        me.is_none_or(|me| m.uid() == me || m.uid() == 0) && m.mode() & 0o002 == 0
    }
    #[cfg(not(unix))]
    {
        dir.is_dir()
    }
}

/// Makes a request with the listener's token. If Apple refuses the token (401 or 403), takes the newer one already
/// saved, or has it renewed, and asks once more.
fn with_renewal<T>(
    token: &str,
    saved: impl Fn() -> Option<String>,
    renew: impl FnOnce() -> bool,
    ask: impl Fn(&str) -> Result<T>,
) -> Result<T> {
    let err = match ask(token) {
        Ok(v) => return Ok(v),
        Err(e) => e,
    };
    let refused = err.downcast_ref::<bad_apple_ampapi::StatusError>().is_some_and(|e| matches!(e.status, 401 | 403));
    if !refused || token.is_empty() {
        return Err(err);
    }
    let newer = || saved().filter(|t| t != token);
    let next = newer().or_else(|| if renew() { newer() } else { None });
    match next {
        Some(t) => ask(&t),
        None => Err(err),
    }
}

fn session() -> Option<Session> {
    let mut dirs = vec![
        std::env::var_os("ADAM_DRM_FILES").map(PathBuf::from),
        Some(session_dir()),
    ];
    // A checkout keeps its development session in `<repo>/drm/files`: look from the binary and the working
    // directory upward, so `cargo run` finds it without setting anything.
    // (Tests read only the folder they name: the developer's own session stays untouched.)
    #[cfg(test)]
    dirs.truncate(1);
    #[cfg(not(test))]
    {
        let starts = [std::env::current_exe().ok(), std::env::current_dir().ok()];
        for start in starts.into_iter().flatten() {
            dirs.extend(start.ancestors().map(|a| Some(a.join("drm/files")).filter(|d| ours(d))));
        }
    }
    let Some(dir) = dirs.into_iter().flatten().find(|d| d.join("MUSIC_TOKEN").is_file()) else { return web_session() };
    let read = |n: &str| {
        std::fs::read_to_string(dir.join(n))
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    };
    let token = read("MUSIC_TOKEN");
    (!token.is_empty()).then(|| Session {
        token,
        storefront: read("STOREFRONT_ID"),
    })
}

/// Where a sign-in carried over from the Electron app's web player is kept: a token on one line, the storefront on the
/// next. It is kept apart from the lossless session, whose folder the engine clears when nobody is signed in to it.
fn web_session_file() -> Option<PathBuf> {
    // Tests read only the file they name.
    #[cfg(test)]
    return std::env::var_os("ADAM_WEB_SESSION").map(PathBuf::from);
    #[cfg(not(test))]
    Some(crate::prefs::config_dir().join("web-session"))
}

fn web_session() -> Option<Session> {
    let text = std::fs::read_to_string(web_session_file()?).ok()?;
    let mut lines = text.lines().map(str::trim);
    let token = lines.next().filter(|t| !t.is_empty())?.to_owned();
    let storefront = lines.next().filter(|s| !s.is_empty()).map_or_else(locale_storefront, str::to_owned);
    Some(Session { token, storefront })
}

pub fn save_web_session(token: &str, storefront: &str) -> std::io::Result<()> {
    let file = web_session_file().ok_or(std::io::ErrorKind::NotFound)?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    write_private(&file, format!("{token}\n{storefront}\n").as_bytes())
}

pub fn forget_web_session() {
    if let Some(file) = web_session_file() {
        let _ = std::fs::remove_file(file);
    }
}

/// Signed in through the web player's token alone: songs play in AAC, and lossless is still to be signed in to.
pub fn web_only() -> bool {
    web_session().is_some_and(|w| session().is_some_and(|s| s.token == w.token))
}

/// Whether there is a signed-in session on this machine.
pub fn signed_in() -> bool {
    session().is_some()
}

/// Apple's numeric storefront ids (the first number of `143467-2,31`) and their country codes.
const STOREFRONTS: [(&str, &str); 44] = [
    ("143441", "us"),
    ("143442", "fr"),
    ("143443", "de"),
    ("143444", "gb"),
    ("143445", "at"),
    ("143446", "be"),
    ("143447", "fi"),
    ("143448", "gr"),
    ("143449", "ie"),
    ("143450", "it"),
    ("143451", "lu"),
    ("143452", "nl"),
    ("143453", "pt"),
    ("143454", "es"),
    ("143455", "ca"),
    ("143456", "se"),
    ("143457", "no"),
    ("143458", "dk"),
    ("143459", "ch"),
    ("143460", "au"),
    ("143461", "nz"),
    ("143462", "jp"),
    ("143463", "hk"),
    ("143464", "sg"),
    ("143465", "cn"),
    ("143466", "kr"),
    ("143467", "in"),
    ("143468", "mx"),
    ("143469", "ru"),
    ("143470", "tw"),
    ("143471", "vn"),
    ("143472", "za"),
    ("143473", "my"),
    ("143474", "ph"),
    ("143475", "th"),
    ("143476", "id"),
    ("143477", "pk"),
    ("143478", "pl"),
    ("143479", "sa"),
    ("143480", "tr"),
    ("143481", "ae"),
    ("143482", "hu"),
    ("143503", "br"),
    ("143501", "co"),
];

/// The country code of a storefront id: a plain two-letter id is used as it is, a numeric one (`143467-2,31`) is
/// looked up. Anything else falls back to the default storefront.
fn country(sf: &str) -> &str {
    if sf.len() == 2 && sf.bytes().all(|b| b.is_ascii_alphabetic()) {
        return sf;
    }
    let num = sf.split('-').next().unwrap_or("");
    STOREFRONTS.iter().find(|(n, _)| *n == num).map_or(SF, |(_, c)| c)
}

#[derive(Clone)]
pub struct Loaded {
    /// Shared: a long page's pictures arrive in many batches, and none of them copies the list.
    pub page: std::sync::Arc<Page>,
    pub art: HashMap<String, PathBuf>,
    /// Library song ids the user has favourited (only filled for the Songs page).
    pub loved: std::collections::HashSet<String>,
}

/// Apple's developer token, scraped from the web player once (two page loads, one of them a large script) and then
/// kept for the process and for six hours on disk. Without this every request paid for the scrape.
fn dev_token(api: &Api, ctx: &Context) -> String {
    #[cfg(test)]
    {
        let _ = (api, ctx);
        return "eyJtest".to_owned();
    }
    #[cfg(not(test))]
    dev_token_real(api, ctx)
}

#[cfg_attr(test, allow(dead_code))]
fn dev_token_real(api: &Api, ctx: &Context) -> String {
    // Only a fetched token is remembered, and for six hours.
    static TOKEN: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);
    const KEPT: Duration = Duration::from_secs(6 * 3600);
    let mut held = TOKEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((t, _)) = held.as_ref().filter(|(_, at)| at.elapsed() < KEPT) {
        return t.clone();
    }
    let file = cache_dir().join("dev-token");
    let fresh = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < KEPT);
    let cached = fresh
        .then(|| std::fs::read_to_string(&file).ok())
        .flatten()
        .map(|t| t.trim().to_owned())
        .filter(|t| t.starts_with("eyJ"));
    let token = cached.or_else(|| {
        let t = api.get_token(ctx).ok()?;
        let _ = std::fs::create_dir_all(cache_dir());
        let _ = std::fs::write(&file, &t);
        Some(t)
    });
    match token {
        Some(t) => {
            *held = Some((t.clone(), std::time::Instant::now()));
            t
        }
        // An old one beats none while Apple cannot be reached.
        None => held.as_ref().map(|(t, _)| t.clone()).unwrap_or_default(),
    }
}

/// Sections whose pictures are fetched before the page is first shown; the rest follow in the background.
pub const EAGER_SECTIONS: usize = 3;

/// How `load` asks Apple: path, query, and whether as the user.
type Get<'a> = dyn Fn(&str, &[(&str, &str)], bool) -> Result<Value> + 'a;

/// Adds to a library search the songs the local cache matched and Apple did not return: Apple's search wants the exact
/// spelling and does not look at which album a song is on. A failure leaves Apple's results as they are.
fn add_cached_songs(body: &mut Value, ids: &[String], get: &Get) {
    let have: Vec<&str> = body["results"]["library-songs"]["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["id"].as_str())
        .collect();
    let missing: Vec<&str> = ids.iter().map(String::as_str).filter(|id| !have.contains(id)).collect();
    if missing.is_empty() {
        return;
    }
    // Apple takes at most 100 ids in one request.
    let found: Vec<Value> = missing
        .chunks(100)
        .filter_map(|ids| get("/v1/me/library/songs", &[("ids", &ids.join(",")), ("l", lang())], true).ok())
        .filter_map(|mut v| v["data"].as_array_mut().map(std::mem::take))
        .flatten()
        .collect();
    // Apple answers in its own order; keep the cache's, best match first.
    let extra = missing.iter().filter_map(|id| found.iter().find(|s| s["id"] == **id).cloned());
    let data = &mut body["results"]["library-songs"]["data"];
    let mut all = data.as_array().cloned().unwrap_or_default();
    all.extend(extra);
    *data = Value::Array(all);
}

/// Fetches a page. Only its first `eager` sections wait for their pictures (see `art_for` for the rest).
pub fn load(source: &Source, eager: usize) -> Result<Loaded> {
    load_how(source, eager, How::Whole)
}

/// How much of a page is asked of Apple.
#[derive(Clone, Copy, PartialEq)]
enum How {
    /// Nothing: only what an earlier visit left on disk.
    Saved,
    /// The first answer of a list, for something to show at once.
    First,
    /// All of it, reusing what is on disk where Apple's first answer shows that nothing has changed.
    Whole,
}

/// The pages that are kept whole between runs and shown from disk before Apple is asked.
fn kept(source: &Source) -> bool {
    matches!(source, Source::Library(_) | Source::LibraryHome | Source::Playlist(..))
}

/// The page as it was when last read, without asking Apple anything; `None` when it is not on disk.
pub fn load_saved(source: &Source) -> Option<Loaded> {
    kept(source).then(|| load_how(source, usize::MAX, How::Saved).ok()).flatten()
}

/// The pictures of a library list shown before the rest of it is there: about what a window holds.
const FIRST_SCREEN: usize = 36;

/// What a library page shows at once: a list's first answer (Apple gives 100 at a time) with the pictures in sight, and
/// none of what takes further requests. [`load`] follows with the whole page. `None` for a page with nothing to hold back.
pub fn load_first(source: &Source) -> Option<Result<Loaded>> {
    matches!(source, Source::Library(_) | Source::LibraryHome).then(|| load_how(source, 1, How::First))
}

fn load_how(source: &Source, eager: usize, how: How) -> Result<Loaded> {
    let first = how == How::First;
    // Before anything that needs the network.
    if *source == Source::Local {
        return Ok(crate::local::page());
    }
    let api = api();
    let ctx = Context::background();
    let user = session();
    if source.needs_user() && user.is_none() {
        anyhow::bail!(
            "Not signed in: no Apple Music session was found in {}",
            session_dir().display()
        );
    }
    let (mut_, sf) = match &user {
        Some(u) => (u.token.as_str(), country(&u.storefront).to_owned()),
        None => ("", locale_storefront()),
    };
    let dev = if how == How::Saved { String::new() } else { dev_token(&api, &ctx) };
    // Set once Apple's first answer for this page matches the copy on disk: the rest is then taken from disk.
    let unchanged = std::sync::atomic::AtomicBool::new(false);
    let same = |yes: bool| unchanged.store(yes, std::sync::atomic::Ordering::Relaxed);
    // The copy of an answer as it is on disk, read before asking again.
    let saved = |path: &str, query: &[(&str, &str)], with_user: bool| {
        read_cached(&page_file(path, query, if with_user { mut_ } else { "" }), PAGE_KEPT)
    };
    let get = |path: &str, query: &[(&str, &str)], with_user: bool| -> Result<Value> {
        let user_tok = if with_user { mut_ } else { "" };
        let file = page_file(path, query, user_tok);
        if how == How::Saved {
            return read_cached(&file, PAGE_KEPT).context("not saved");
        }
        if unchanged.load(std::sync::atomic::Ordering::Relaxed)
            && let Some(v) = read_cached(&file, PAGE_STALE)
        {
            return Ok(v);
        }
        // Artists are asked for every time; the copy on disk only stands in when Apple cannot be reached.
        if let Some(v) = read_cached(&file, PAGE_FRESH).filter(|_| !path.contains("/artists")) {
            return Ok(v);
        }
        // One more try after a dropped connection or a refusal for asking too fast; a missing thing stays missing.
        let ask = |tok: &str| {
            api.get_raw(&ctx, path, query, &dev, tok).or_else(|e| {
                if format!("{e:#}").contains("404") {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(300));
                api.get_raw(&ctx, path, query, &dev, tok)
            })
        };
        let answer = with_renewal(user_tok, || session().map(|s| s.token), crate::engine::renew_token, ask);
        match answer {
            Ok(body) => {
                let v: Value = serde_json::from_slice(&body).context("Apple's answer was not JSON")?;
                write_cached(&file, &body);
                Ok(v)
            }
            // Offline or rate limited: an old copy beats an error page.
            Err(e) => read_cached(&file, PAGE_STALE).ok_or(e),
        }
    };
    let page = match source {
        Source::Home => {
            let tz = timezone_hours();
            pages::recommendations_page(
                "home",
                "Home",
                &get(
                    "/v1/me/recommendations",
                    &[
                        ("name", "listen-now"),
                        ("platform", "web"),
                        ("format[resources]", "map"),
                        ("timezone", &tz),
                        ("l", lang()),
                        ("limit", "30"),
                        // As the Android app asks (`RecommendationHelper`): no `types` filter, so every kind of shelf Apple
                        // has for this listener comes back, and the personal, social and generated sources are named.
                        ("with", "library,friendsMix,social,generativePlaylist"),
                        ("relate[editorial-items]", "contents"),
                        ("relate[albums]", "artists"),
                        ("relate[playlists]", "curator"),
                        ("include[personal-recommendation]", "primary-content"),
                        ("extend[personal-recommendation]", "canonicalKind"),
                        ("include[albums]", "artists"),
                        ("include[library-playlists]", "catalog"),
                        ("include[stations]", "radio-show"),
                        ("include[concerts]", "venues,artists"),
                        ("extend[concerts]", "tickets,eventDataProviders"),
                        ("extend[playlists]", "artistNames"),
                            ("omit[resource]", "autos"),
                        ("displayFilter[card]", "musicSuperHero"),
                        (
                            "extend",
                            "plainEditorialNotes,plainEditorialCard,editorialVideo,editorialArtwork",
                        ),
                        ("displayFilter[kind]", HOME_KINDS),
                    ],
                    true,
                )?,
            )
        }
        Source::New => pages::browse_page(
            "New",
            &get(
                &format!("/v1/editorial/{sf}/groupings"),
                &[
                    ("name", "music"),
                    ("platform", "web"),
                    ("l", lang()),
                    ("tabs", if user.is_some() { "subscriber" } else { "nonsubscriber" }),
                    ("extend", "editorialArtwork,editorialVideo,plainEditorialNotes"),
                ],
                // Signed in, the web player sends the user token with this call, and Apple personalises the shelves by it.
                user.is_some(),
            )?,
        ),
        Source::Radio => radio_page(&get(
            &format!("/v1/editorial/{sf}/groupings"),
            &[
                ("name", "radio"),
                ("platform", "web"),
                ("l", lang()),
                ("tabs", "subscriber"),
                ("extend", "editorialArtwork,editorialVideo,plainEditorialNotes"),
            ],
            false,
        )?),
        Source::Room(id, title) => {
            anyhow::ensure!(id.bytes().all(|b| b.is_ascii_digit()), "bad room id");
            pages::list_page(
                "room",
                title,
                SectionKind::Grid,
                &get(
                    &format!("/v1/editorial/{sf}/rooms/{id}/contents"),
                    &[
                        ("platform", "web"),
                        ("l", lang()),
                        ("limit", "100"),
                        ("extend", "editorialArtwork"),
                    ],
                    false,
                )?,
            )
        }
        Source::Charts | Source::Genre(_) => {
            let mut q = vec![
                ("types", "songs,albums,playlists,music-videos"),
                ("l", lang()),
                ("limit", "25"),
                ("include[songs]", "albums,artists"),
            ];
            if let Source::Genre(id) = source {
                q.push(("genre", id));
            }
            pages::charts_page("Charts", &get(&format!("/v1/catalog/{sf}/charts"), &q, false)?)
        }
        Source::Genres => pages::genres_page(
            "Genres",
            &get(&format!("/v1/catalog/{sf}/genres"), &[("l", lang())], false)?,
        ),
        Source::Landing => pages::recommendations_page(
            "search.landing",
            "Browse",
            &get(
                &format!("/v1/recommendations/{sf}"),
                &[
                    ("name", "search-landing"),
                    ("platform", "web"),
                    ("l", lang()),
                    ("types", "editorial-items,activities,apple-curators"),
                    // As the web page asks: the editorial pictures the category bricks are drawn from.
                    ("extend", "editorialArtwork"),
                    ("omit[resource]", "autos"),
                ],
                false,
            )?,
        ),
        Source::Search(term) => pages::search_page(
            "search.results",
            term,
            &get(
                &format!("/v1/catalog/{sf}/search"),
                &[
                    ("term", term),
                    ("types", "songs,albums,artists,playlists,music-videos"),
                    ("with", "topResults"),
                    ("l", lang()),
                    ("limit", "21"),
                ],
                false,
            )?,
        ),
        Source::LibrarySearch(term) => {
            let mut body = get(
                "/v1/me/library/search",
                &[
                    ("term", term),
                    (
                        "types",
                        "library-songs,library-albums,library-artists,library-playlists,library-music-videos",
                    ),
                    ("l", lang()),
                    ("limit", "21"),
                    ("include[library-artists]", "catalog"),
                ],
                true,
            )?;
            add_cached_songs(&mut body, &crate::engine::library_search(term), &get);
            pages::search_page("search.library", term, &body)
        }
        Source::Library("recent") => pages::list_page(
            "library.recent",
            "Recently Added",
            SectionKind::Grid,
            &get(
                "/v1/me/library/recently-added",
                &[
                    ("platform", "web"),
                    ("l", lang()),
                    ("limit", "25"),
                    ("includeOnly", "catalog,artists"),
                    ("include[library-albums]", "artists"),
                    ("include[library-artists]", "catalog"),
                ],
                true,
            )?,
        ),
        // A library artist (`r.…`) that came without its catalog link: ask for it, else find the artist by name.
        Source::Artist(id) if id.starts_with("r.") => {
            anyhow::ensure!(id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'), "bad id");
            let body = get(&format!("/v1/me/library/artists/{id}"), &[("l", lang()), ("include", "catalog")], true)?;
            let artist = &body["data"][0];
            let mut catalog = artist["relationships"]["catalog"]["data"][0]["id"].as_str().map(str::to_owned);
            if catalog.is_none() {
                let name = artist["attributes"]["name"].as_str().context("no such artist")?;
                let q = [("term", name), ("types", "artists"), ("l", lang()), ("limit", "1")];
                let found = get(&format!("/v1/catalog/{sf}/search"), &q, false)?;
                catalog = found["results"]["artists"]["data"][0]["id"].as_str().map(str::to_owned);
            }
            let catalog = catalog
                .filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()))
                .context("this artist has no page in Apple Music")?;
            return load_how(&Source::Artist(catalog), eager, how);
        }
        Source::Album(id) | Source::LibraryAlbum(id) | Source::Artist(id) => {
            anyhow::ensure!(
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_digit() || b == b'.' || b == b'l' || b.is_ascii_alphanumeric()),
                "bad id"
            );
            if matches!(source, Source::Album(_) | Source::LibraryAlbum(_)) {
                let views = pages::ALBUM_VIEWS.join(",");
                let mut query = vec![
                    ("include", "tracks,artists"),
                    ("l", lang()),
                    ("extend", "editorialNotes,editorialVideo"),
                ];
                if matches!(source, Source::Album(_)) {
                    query.push(("views", &views));
                }
                pages::album_page(&get(&format!("/v1/catalog/{sf}/albums/{id}"), &query, false)?)
            } else {
                pages::artist_page(&get(
                    &format!("/v1/catalog/{sf}/artists/{id}"),
                    &[
                        (
                            "views",
                            "top-songs,latest-release,featured-release,full-albums,singles,featured-albums,music-videos,\
                             playlists,radio-shows,live-albums,compilation-albums,appears-on-albums,more-to-hear,more-to-see,\
                             similar-artists",
                        ),
                        ("l", lang()),
                        ("limit[artists:top-songs]", "10"),
                        ("extend", "editorialArtwork,editorialVideo"),
                    ],
                    false,
                )?)
            }
        }
        Source::LibraryHome => {
            let mut sections = Vec::new();
            let q = [("platform", "web"), ("l", lang()), ("limit", "12"), ("include", "catalog")];
            let shelves = [
                ("recently-added", "Recently Added", SectionKind::Grid),
                ("playlists", "Playlists", SectionKind::Grid),
                ("songs", "Songs", SectionKind::List),
                ("albums", "Albums", SectionKind::Grid),
                ("artists", "Artists", SectionKind::Grid),
            ];
            let answers = side_by_side(&shelves, |(kind, ..)| get(&format!("/v1/me/library/{kind}"), &q, true));
            for ((kind, title, shape), answer) in shelves.into_iter().zip(answers) {
                let page = pages::list_page(&format!("library.{kind}"), title, shape, &answer?);
                for mut sec in page.sections {
                    sec.title = Some(title.to_owned());
                    sections.push(sec);
                }
            }
            pages::stack_page("library", "Library", sections)
        }
        Source::Library(kind) => {
            let shape = if *kind == "songs" {
                SectionKind::List
            } else {
                SectionKind::Grid
            };
            let title = LIBRARY.iter().find(|l| l.0 == *kind).map_or("Library", |l| l.1);
            let path = format!("/v1/me/library/{kind}");
            let q = [
                ("platform", "web"),
                ("l", lang()),
                ("limit", "100"),
                ("include", "catalog"),
                ("meta", "sorts"),
            ];
            let before = saved(&path, &q, true);
            let mut list = get(&path, &q, true)?;
            // Without a total, a change further down would go unseen, so such a list is always read again.
            same(list["meta"]["total"].is_u64() && before.is_some_and(|b| mark(&b) == mark(&list)));
            // Apple answers 100 at a time. "Recently Added" is a feed of the newest, not a list to finish.
            if *kind != "recent" && !first {
                list = rest_of(list, MAX_LIBRARY, |offset| get(&path, &with_offset(&q, offset), true));
            }
            let mut page = pages::list_page(&format!("library.{kind}"), title, shape, &list);
            if *kind == "playlists" && !first {
                // Playlists Apple sends no picture for: the web player draws the first track's cover instead.
                for s in &mut page.sections {
                    let bare: Vec<String> =
                        s.items.iter().filter(|i| i.artwork.is_none()).map(|i| i.id.clone()).collect();
                    let firsts = side_by_side(&bare, |id| {
                        let path = format!("/v1/me/library/playlists/{id}/tracks");
                        get(&path, &[("limit", "1"), ("l", lang())], true).ok()
                    });
                    for (it, body) in s.items.iter_mut().filter(|i| i.artwork.is_none()).zip(firsts) {
                        let Some(body) = body else { continue };
                        let a = body.pointer("/data/0/attributes/artwork").cloned();
                        it.artwork = a.and_then(|a| {
                            Some(pages::Artwork {
                                url: a["url"].as_str()?.to_owned(),
                                width: a["width"].as_i64().unwrap_or(0),
                                height: a["height"].as_i64().unwrap_or(0),
                                bg_color: None,
                            })
                        });
                    }
                }
            }
            page
        }
        Source::Playlist(id, _) => {
            anyhow::ensure!(
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')),
                "bad playlist id"
            );
            if id.starts_with("l.") {
                // A library album: the same page as a playlist, from the library's album routes.
                let q = [
                    ("platform", "web"),
                    ("l", lang()),
                    ("limit", "100"),
                    ("include", "catalog"),
                ];
                let head = get(&format!("/v1/me/library/albums/{id}"), &[("l", lang()), ("include", "catalog")], true)?;
                // The whole album as the catalog has it, as the Electron app queues it; a library album may hold only
                // some of its songs. Without a catalog copy (an upload), the library's own list.
                let catalog = head["data"][0]["relationships"]["catalog"]["data"][0]["id"]
                    .as_str()
                    .filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()));
                let whole = catalog.and_then(|c| {
                    let path = format!("/v1/catalog/{sf}/albums/{c}/tracks");
                    let first = get(&path, &[("l", lang())], false).ok().filter(|l| l["data"][0].is_object())?;
                    Some(rest_of(first, MAX_PLAYLIST, |offset| get(&path, &with_offset(&[("l", lang())], offset), false)))
                });
                let tracks = match whole {
                    Some(tracks) => tracks,
                    None => {
                        let path = format!("/v1/me/library/albums/{id}/tracks");
                        rest_of(get(&path, &q, true)?, MAX_PLAYLIST, |offset| get(&path, &with_offset(&q, offset), true))
                    }
                };
                pages::playlist_page(&head, &tracks)
            } else if id.starts_with("pl.") {
                // Apple's own (catalog) playlist: one answer holds the playlist and its tracks.
                let about = format!("/v1/catalog/{sf}/playlists/{id}");
                let q = [
                    ("include", "tracks"),
                    ("l", lang()),
                    ("extend", "plainEditorialNotes,editorialArtwork,editorialVideo"),
                ];
                let before = saved(&about, &q, false);
                let body = get(&about, &q, false)?;
                same(before.is_some_and(|b| unmodified(&b, &body)));
                let path = format!("/v1/catalog/{sf}/playlists/{id}/tracks");
                let tracks = rest_of(body["data"][0]["relationships"]["tracks"].clone(), MAX_PLAYLIST, |offset| {
                    get(&path, &with_offset(&[("l", lang())], offset), false)
                });
                pages::playlist_page(&body, &tracks)
            } else {
                let q = [
                    ("platform", "web"),
                    ("l", lang()),
                    ("limit", "100"),
                    ("include", "catalog"),
                ];
                let about = format!("/v1/me/library/playlists/{id}");
                // The catalogue copy holds the moving cover and its colour.
                let aq = [("l", lang()), ("include", "catalog"), ("extend", "editorialVideo")];
                let before = saved(&about, &aq, true);
                let head = get(&about, &aq, true)?;
                same(before.is_some_and(|b| unmodified(&b, &head)));
                let path = format!("/v1/me/library/playlists/{id}/tracks");
                let tracks = rest_of(get(&path, &q, true)?, MAX_PLAYLIST, |offset| get(&path, &with_offset(&q, offset), true));
                pages::playlist_page(&head, &tracks)
            }
        }
        // An uploaded video (an interview, a show episode): the id is `u` and its number.
        Source::MusicVideo(id, _) if id.starts_with('u') => {
            let n = &id[1..];
            anyhow::ensure!(!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()), "bad video id");
            let body = get(&format!("/v1/catalog/{sf}/uploaded-videos/{n}"), &[("l", lang())], false)?;
            let d = &body["data"][0];
            let info = crate::mv::MvInfo::parse_uploaded(d).context("no such video")?;
            let mut head = pages::list_page("head", &info.name, SectionKind::Shelf, &serde_json::json!({ "data": [d] }));
            let mut sections = Vec::new();
            if let Some(mut h) = head.sections.pop() {
                h.id = "head".into();
                sections.push(h);
            }
            let title = info.name.clone();
            crate::mv::remember(info);
            pages::stack_page("music-video", &title, sections)
        }
        Source::MusicVideo(id, _) => {
            anyhow::ensure!(
                !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()),
                "bad music video id"
            );
            let body = get(
                &format!("/v1/catalog/{sf}/music-videos/{id}"),
                &[("views", "more-by-artist,more-in-genre"), ("l", lang())],
                false,
            )?;
            let d = &body["data"][0];
            let info = crate::mv::MvInfo::parse(d).context("no such music video")?;
            let mut sections = Vec::new();
            let mut head = pages::list_page(
                "head",
                &info.name,
                SectionKind::Shelf,
                &serde_json::json!({ "data": [d] }),
            );
            if let Some(mut h) = head.sections.pop() {
                h.id = "head".into();
                sections.push(h);
            }
            for (view, title) in [
                ("more-by-artist", crate::i18n::tr("More By {}").replacen("{}", &info.artist, 1)),
                ("more-in-genre", crate::i18n::tr("You Might Also Like")),
            ] {
                let data = &d["views"][view];
                if data["data"].as_array().is_some_and(|a| !a.is_empty()) {
                    let mut p = pages::list_page(view, &title, SectionKind::Shelf, data);
                    if let Some(mut s) = p.sections.pop() {
                        s.id = view.into();
                        s.title = Some(title);
                        sections.push(s);
                    }
                }
            }
            let title = info.name.clone();
            crate::mv::remember(info);
            pages::stack_page("music-video", &title, sections)
        }
        Source::Station(id, _) => {
            anyhow::ensure!(
                id.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')),
                "bad station id"
            );
            let head = get(&format!("/v1/catalog/{sf}/stations/{id}"), &[("l", lang())], false)?;
            // The songs Apple queues next change on every ask, so this is never cached.
            let next = post_json(
                &dev,
                mut_,
                &format!("/v1/me/stations/next-tracks/{id}?limit=10&l={}", lang()),
            );
            // A streamed station (an episode, a broadcaster) has no songs to queue, and its page is complete without.
            let streamed = head["data"][0]["attributes"]["playParams"]["format"].as_str() == Some("stream");
            let next = if streamed { next.unwrap_or_default() } else { next? };
            let mut page = pages::playlist_page(&head, &next);
            // A recording (a radio episode) is streamed like a live station and is not one.
            if streamed
                && head["data"][0]["attributes"]["isLive"].as_bool() != Some(true)
                && let Some(h) = page.sections.iter_mut().find(|s| s.id == "head")
            {
                h.subtitle = Some(EPISODE.into());
            }
            page
        }
        Source::History => {
            let q = [("l", lang()), ("limit", "10"), ("platform", "web")];
            let mut sections = Vec::new();
            let feeds = [
                ("heavy-rotation", "Heavy Rotation", "/v1/me/history/heavy-rotation"),
                ("recently-played", "Recently Played", "/v1/me/recent/played"),
            ];
            let answers = side_by_side(&feeds, |(.., path)| get(path, &q, true));
            for ((id, title, _), answer) in feeds.into_iter().zip(answers) {
                sections.extend(pages::history_section(id, title, &answer?));
            }
            pages::stack_page("history", "History", sections)
        }
        Source::Local => unreachable!("answered above"),
    };
    // Only what a window holds is waited for; the rest is fetched as it is drawn. A saved page takes what is on disk.
    let most = if how == How::Saved { 100 } else { FIRST_SCREEN };
    let art = fetch_art(&page, eager, most, how != How::Saved, None, 16);
    let loved = if first || !matches!(source, Source::Library("songs")) {
        Default::default()
    } else {
        // Kept beside the answers, so that the saved page has its stars.
        let file = page_file("loved", &[], mut_);
        if how == How::Saved {
            read_cached(&file, PAGE_KEPT).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
        } else {
            let loved = loved_ids(&api, &ctx, &dev, mut_, &page);
            if let Ok(body) = serde_json::to_vec(&loved) {
                write_cached(&file, &body);
            }
            loved
        }
    };
    Ok(Loaded { page: page.into(), art, loved })
}

/// Which of the page's library songs are favourites (a rating of 1); a request that fails adds none.
fn loved_ids(api: &Api, ctx: &Context, dev: &str, user: &str, page: &Page) -> std::collections::HashSet<String> {
    let ids: Vec<&str> = page
        .sections
        .first()
        .map(|s| s.items.iter().map(|i| i.id.as_str()).collect())
        .unwrap_or_default();
    if user.is_empty() {
        return Default::default();
    }
    let ask = |ids: &[&str]| -> Vec<String> {
        let joined = ids.join(",");
        let Ok(body) = api.get_raw(ctx, "/v1/me/ratings/library-songs", &[("ids", joined.as_str())], dev, user) else {
            return Vec::new();
        };
        let Ok(v) = serde_json::from_slice::<Value>(&body) else { return Vec::new() };
        v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["attributes"]["value"].as_i64() == Some(1))
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect()
    };
    let chunks: Vec<&[&str]> = ids.chunks(100).collect();
    side_by_side(&chunks, |c| ask(c)).into_iter().flatten().collect()
}

/// Favourites or un-favourites a library song. True when Apple accepted it.
pub fn set_loved(id: &str, loved: bool) -> bool {
    let kind = if id.starts_with("i.") { "library-songs" } else { "songs" };
    set_favourite(kind, id, loved)
}

/// Favourite, as the web player sends it for every kind (`/v1/me/favorites`). `kind` is the item's own, "library-…" with
/// a library id.
pub fn set_favourite(kind: &str, id: &str, on: bool) -> bool {
    plain(kind)
        && plain(id)
        && change(if on { "POST" } else { "DELETE" }, &format!("/v1/me/favorites?ids[{kind}]={id}"), None)
}

/// Suggest Less (a rating of -1), or taking it back.
pub fn set_suggest_less(kind: &str, id: &str, on: bool) -> bool {
    let path = format!("/v1/me/ratings/{kind}/{id}");
    let body = on.then_some(r#"{"type":"rating","attributes":{"value":-1}}"#);
    plain(kind) && plain(id) && change(if on { "PUT" } else { "DELETE" }, &path, body)
}

/// The listener's rating: 1 a favourite, -1 suggested less, 0 neither. None when Apple did not say. Asked as the web
/// player asks it (`fields[…]=personalRating` on the item itself), never from a cache.
pub fn rating(kind: &str, id: &str) -> Option<i64> {
    if !plain(kind) || !plain(id) {
        return None;
    }
    let (dev, user) = tokens()?;
    let path = if kind.starts_with("library-") {
        "/v1/me/library".to_owned()
    } else {
        format!("/v1/catalog/{}", storefront().to_lowercase())
    };
    let (ids, fields) = (format!("ids[{kind}]"), format!("fields[{kind}]"));
    let query = [
        ("platform", "web"),
        ("omit[resource]", "autos"),
        ("relate", "library"),
        (ids.as_str(), id),
        (fields.as_str(), "personalRating"),
    ];
    let body = api().get_raw(&Context::background(), &path, &query, &dev, &user).ok()?;
    let v: Value = serde_json::from_slice(&body).ok()?;
    let value = v["resources"][kind][id]["attributes"]["personalRating"]
        .as_i64()
        .or_else(|| v["data"][0]["attributes"]["personalRating"].as_i64());
    Some(value.unwrap_or(0))
}

/// Removes a library song, album, playlist or video. True when Apple accepted it.
pub fn delete_from_library(kind: &str, id: &str) -> bool {
    plain(kind) && plain(id) && change("DELETE", &format!("/v1/me/library/{kind}/{id}"), None)
}

/// Drops the answers kept on disk, after the library changed.
pub fn forget_pages() {
    let _ = std::fs::remove_dir_all(cache_dir().with_file_name("pages"));
}

/// Safe to put in a request path.
fn plain(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Runs curl with what must stay private (tokens, session keys) read from its standard input: the command line of a
/// running process can be read by every user of the computer. `secrets` are curl options and their values.
pub(crate) fn curl_private(
    c: &mut std::process::Command,
    secrets: &[(&str, String)],
) -> std::io::Result<std::process::Output> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = c
        .args(["-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(curl_config(secrets).as_bytes())?;
    }
    child.wait_with_output()
}

/// curl's config file format: `option = "value"`, with its backslash escapes.
fn curl_config(options: &[(&str, String)]) -> String {
    options
        .iter()
        .map(|(option, value)| {
            // A header is one line: a line break in it would start another.
            let value = if *option == "header" { value.replace(['\r', '\n'], "") } else { value.clone() };
            let value = value.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r");
            format!("{option} = \"{value}\"\n")
        })
        .collect()
}

/// The headers of a signed-in Apple Music request.
pub(crate) fn account_headers(dev: &str, user: &str) -> [(&'static str, String); 2] {
    [
        ("header", format!("Authorization: Bearer {dev}")),
        ("header", format!("Music-User-Token: {user}")),
    ]
}

/// One signed-in request that changes something in the listener's account.
fn change(method: &str, path: &str, body: Option<&str>) -> bool {
    let Some((dev, user)) = tokens() else { return false };
    let mut c = bad_apple_appdir::command("curl");
    // -g: the brackets of `ids[artists]` are part of the address, not a pattern.
    c.args(["-sfg", "--max-time", "20", "-X", method])
        .args(["-H", "Origin: https://music.apple.com", "-H", "Content-Type: application/json"]);
    // A POST with no body still states its length.
    if let Some(b) = body.or((method == "POST").then_some("")) {
        c.args(["-d", b]);
    }
    c.arg(format!("{}{path}", amp()));
    curl_private(&mut c, &account_headers(&dev, &user)).map(|o| o.status.success()).unwrap_or(false)
}

/// The page's pictures among `urls`, downloaded (or found on disk), `workers` at a time: for lazy loading.
pub fn art_for(page: &Page, urls: &HashSet<String>, workers: usize) -> HashMap<String, PathBuf> {
    fetch_art(page, usize::MAX, usize::MAX, true, Some(urls), workers)
}

/// An answer younger than this is served without asking Apple.
const PAGE_FRESH: Duration = Duration::from_secs(10 * 60);
/// An answer this old is still used when Apple cannot be reached.
const PAGE_STALE: Duration = Duration::from_secs(7 * 24 * 3600);
/// How old a saved page may be and still be shown while Apple is asked again; older ones are cleared away anyway.
const PAGE_KEPT: Duration = Duration::from_secs(30 * 24 * 3600);

/// What of a list's first answer tells whether the list has changed: how long it is, and which entries head it.
fn mark(v: &Value) -> (Option<u64>, Vec<[&str; 4]>) {
    let entries = v["data"].as_array().into_iter().flatten().map(|d| {
        let a = &d["attributes"];
        [&d["id"], &a["name"], &a["lastModifiedDate"], &a["dateAdded"]].map(|x| x.as_str().unwrap_or_default())
    });
    (v["meta"]["total"].as_u64(), entries.collect())
}

/// Whether a playlist says it has not been modified since the copy `before` was read.
fn unmodified(before: &Value, now: &Value) -> bool {
    let date = |v: &Value| v["data"][0]["attributes"]["lastModifiedDate"].as_str().map(str::to_owned);
    date(before).is_some() && date(before) == date(now)
}

fn page_file(path: &str, query: &[(&str, &str)], user_token: &str) -> PathBuf {
    let mut h = DefaultHasher::new();
    (path, query, user_token).hash(&mut h);
    cache_dir()
        .with_file_name("pages")
        .join(format!("{:016x}.json", h.finish()))
}

fn read_cached(file: &std::path::Path, max_age: Duration) -> Option<Value> {
    let age = std::fs::metadata(file).ok()?.modified().ok()?.elapsed().ok()?;
    if age > max_age {
        return None;
    }
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

fn write_cached(file: &std::path::Path, body: &[u8]) {
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Answers carry the listener's library and recommendations: for this user only.
    let _ = write_private(file, body);
}

/// Writes `file` whole or not at all, readable by this user only. Each writer has its own temporary name, so two
/// fetching the same thing cannot put a half-written file in place.
pub(crate) fn write_private(file: &std::path::Path, body: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = file.with_extension(format!("{}-{n}.part", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let done = options
        .open(&tmp)
        .and_then(|mut f| f.write_all(body).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&tmp, file));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Whether `file` is cached, noting that it is still wanted: what is pruned is what nobody has asked for in a month, not
/// what was fetched a month ago and is looked at every day.
pub(crate) fn in_use(file: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(file) else { return false };
    let day = Duration::from_secs(24 * 3600);
    if meta.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > day)
        && let Ok(f) = std::fs::File::options().write(true).open(file)
    {
        // Failing to note it only means it may be fetched again one day.
        let _ = f.set_modified(std::time::SystemTime::now());
    }
    true
}

/// Deletes cached pictures and answers nobody has needed for a month (once per run).
fn prune_caches() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let month = Duration::from_secs(30 * 24 * 3600);
        // The animated covers were never cleared before.
        for dir in [cache_dir(), cache_dir().with_file_name("pages"), crate::banner::dir()] {
            let Ok(rd) = std::fs::read_dir(dir) else { continue };
            for e in rd.flatten() {
                let old = e.metadata().is_ok_and(|m| {
                    m.is_file()
                        && m.modified()
                            .ok()
                            .and_then(|t| t.elapsed().ok())
                            .is_some_and(|a| a > month)
                });
                // An older version's tests left four-byte "pictures" here, which never draw and were never fetched again.
                let stub = e.path().extension().is_some_and(|x| x == "jpg") && e.metadata().is_ok_and(|m| m.len() <= 4);
                if old || stub {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    });
}

/// The listener's offset from UTC in whole hours with a sign, as the Android app sends it (`+5`, `-8`, `+0`).
fn timezone_hours() -> String {
    format!("{:+}", bad_apple_localtime::now_local().offset().whole_hours())
}

const HOME_KINDS: &str = "MusicUpsellShelf,MusicSocialCardShelf,MusicSuperHeroShelf,MusicNotesHeroShelf,MusicCoverShelf,MusicCardShelf,MusicCircleCoverShelf,MusicCoverGrid,MusicHorizontalLockupGrid,MusicCircleCoverGrid,MusicNamedBrickShelf";

pub(crate) fn cache_dir() -> PathBuf {
    // Tests keep their pictures and pages in a folder of their own, never in the listener's cache.
    #[cfg(test)]
    return std::env::temp_dir().join(format!("adam-native-test-{}", std::process::id())).join("art");
    #[cfg(not(test))]
    cache_dir_real()
}

#[cfg_attr(test, allow(dead_code))]
fn cache_dir_real() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("adam-native").join("art")
}

/// Picture sizes by how the page draws them (the URL's `{w}x{h}` crops to that shape).
const SQUARE: &str = "320x320";
/// The sizes a square cover is asked for at, smallest first: few, so that pages share what is on disk.
const SQUARES: [(f32, &str); 5] =
    [(80., "80x80"), (160., "160x160"), (320., SQUARE), (480., "480x480"), (640., "640x640")];
/// The widest a square cover is drawn: in a row of a list, in the header of a page, on a card.
const ROW_COVER: f32 = 40.;
const HEAD_COVER: f32 = 200.;
const CARD_COVER: f32 = 280.;

/// The size a cover drawn `points` wide is asked for at, on a screen with `density` pixels a point.
fn square_size(points: f32, density: f32) -> &'static str {
    let needed = points * density;
    SQUARES.iter().find(|(w, _)| *w >= needed).unwrap_or(&SQUARES[SQUARES.len() - 1]).1
}
const LANDSCAPE: &str = "480x270";
const FEATURE: &str = "950x546";
/// The page-wide banner of Home's feature.
const BANNER: &str = "2400x1028";
const PORTRAIT: &str = "480x640";
/// An artist's header, page-wide: a wide picture (the box keeps its own shape, 2:1 or 4:1), or the square portrait.
const ARTIST_WIDE: &str = "2880x1440";
const ARTIST_PORTRAIT: &str = "1920x1920";
/// A category brick (16:9), at twice the size it is drawn.
const BRICK: &str = "580x326";

/// The cache file's name for a picture asked for at a size.
fn cache_name(template: &str, size: &str) -> String {
    let mut h = DefaultHasher::new();
    (template, size).hash(&mut h);
    format!("{:016x}.jpg", h.finish())
}

/// The size an artist's header picture is asked for at.
fn artist_size(a: &pages::Artwork) -> &'static str {
    if a.width > a.height { ARTIST_WIDE } else { ARTIST_PORTRAIT }
}

/// The address `file` was downloaded from, when it is the header picture of `a` (and not a smaller one standing in).
pub fn artist_picture_url(a: &pages::Artwork, file: &std::path::Path) -> Option<String> {
    let size = artist_size(a);
    (file.file_name()?.to_str()? == cache_name(&a.url, size)).then(|| art_url(&a.url, size))
}

pub fn art_url(template: &str, size: &str) -> String {
    template
        .replace("{w}x{h}", size)
        .replace("{c}", "bb")
        .replace("{f}", "jpg")
}

/// Downloads the pictures the page draws (in parallel, once each) and returns the file of each, by item picture URL.
/// Each is fetched in the shape its card is drawn in: landscape for videos, wide for feature cards, portrait for
/// "Top Picks" cards, square for everything else.
fn fetch_art(
    page: &Page,
    count: usize,
    most: usize,
    fetch: bool,
    only: Option<&HashSet<String>>,
    workers: usize,
) -> HashMap<String, PathBuf> {
    prune_caches();
    let dir = cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut wanted: Vec<(String, &'static str)> = Vec::new();
    // A picture used twice is asked for once, at the larger of two square sizes.
    let mut want = |url: &str, size: &'static str| {
        if only.is_some_and(|o| !o.contains(url)) {
            return;
        }
        let square = |s: &str| SQUARES.iter().position(|(_, n)| *n == s);
        match wanted.iter_mut().find(|(u, _)| u == url) {
            Some((_, had)) => {
                if square(size) > square(had) && square(had).is_some() {
                    *had = size;
                }
            }
            None => wanted.push((url.to_owned(), size)),
        }
    };
    let density = crate::theme::density();
    // First, so that the small square of the same address is not the one kept.
    if page.kind == "artist"
        && let Some(a) = page
            .sections
            .iter()
            .find(|s| s.id == "head")
            .and_then(|s| s.items.first())
            .and_then(|i| i.hero_artwork.as_ref())
    {
        want(&a.url, artist_size(a));
    }
    for s in page.sections.iter().take(count) {
        for i in s.items.iter().take(most) {
            if s.kind == SectionKind::Bricks {
                // A brick is drawn from the wide editorial picture, 16:9.
                if let Some(a) = i.hero_artwork.as_ref().or(i.artwork.as_ref()) {
                    want(&a.url, BRICK);
                }
                continue;
            }
            let own = match i.kind.as_str() {
                "music-videos" | "library-music-videos" | "uploaded-videos" => LANDSCAPE,
                "editorial-elements" => FEATURE,
                // Lists draw a thumbnail; the header and the cards draw their covers much larger.
                _ if s.id == "head" => square_size(HEAD_COVER, density),
                _ if s.kind == SectionKind::List || s.id == "topResults" => square_size(ROW_COVER, density),
                _ => square_size(CARD_COVER, density),
            };
            if let Some(a) = &i.artwork {
                want(&a.url, own);
            }
            if let Some(a) = &i.hero_artwork {
                want(&a.url, FEATURE);
            }
            match s.display.as_deref() {
                Some("MusicNotesHeroShelf") => {
                    if let Some(a) = &i.tall_artwork {
                        want(&a.url, PORTRAIT);
                    }
                }
                Some("MusicSuperHeroShelf") => {
                    // Drawn page-wide: a larger picture.
                    if let Some(a) = &i.hero_artwork {
                        want(&a.url, BANNER);
                    }
                }
                Some("316") => {
                    if let Some(a) = &i.hero_artwork {
                        want(&a.url, FEATURE);
                    }
                }
                _ => {}
            }
        }
    }
    static ART: std::sync::OnceLock<Client> = std::sync::OnceLock::new();
    let client = ART.get_or_init(|| Client::new(Duration::from_secs(20)));
    let out = std::sync::Mutex::new(HashMap::new());
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..workers.min(wanted.len()) {
            s.spawn(|| {
                let ctx = Context::background();
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((template, size)) = wanted.get(i) else { return };
                    let mut file = dir.join(cache_name(template, size));
                    // Showing a saved page without asking Apple: a larger copy of the cover on disk will do.
                    if !fetch
                        && !in_use(&file)
                        && let Some(at) = SQUARES.iter().position(|(_, n)| n == size)
                    {
                        let larger = SQUARES[at + 1..].iter().map(|(_, n)| dir.join(cache_name(template, n)));
                        file = larger.into_iter().find(|f| in_use(f)).unwrap_or(file);
                    }
                    // A failed download is retried: a burst of parallel requests is sometimes refused once.
                    if !in_use(&file) {
                        if !fetch {
                            continue;
                        }
                        let url = art_url(template, size);
                        let mut ok = false;
                        for n in 0..3u64 {
                            if download(client, &ctx, &url, &file).is_ok() {
                                ok = true;
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(300 * (n + 1)));
                        }
                        if !ok {
                            continue;
                        }
                    }
                    out.lock().expect("lock").insert(template.clone(), file);
                }
            });
        }
    });
    out.into_inner().expect("lock")
}

/// A cover large enough for the full Now Playing view.
pub fn big_art(template: &str) -> Option<PathBuf> {
    let dir = cache_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let mut h = DefaultHasher::new();
    (&template.to_owned(), "now-playing").hash(&mut h);
    let file = dir.join(format!("{:016x}.jpg", h.finish()));
    if !in_use(&file) {
        let client = Client::new(Duration::from_secs(20));
        download(&client, &Context::background(), &art_url(template, "1200x1200"), &file).ok()?;
    }
    Some(file)
}

/// The file of one cover (the square shape cards use), downloaded when it is not cached yet. The file name is the one
/// `fetch_art` gives it, so a cover a page already fetched is not fetched again.
pub fn art_file(template: &str) -> Option<PathBuf> {
    let dir = cache_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let mut h = DefaultHasher::new();
    (&template.to_owned(), &SQUARE).hash(&mut h);
    let file = dir.join(format!("{:016x}.jpg", h.finish()));
    if !in_use(&file) {
        let client = Client::new(Duration::from_secs(20));
        download(&client, &Context::background(), &art_url(template, SQUARE), &file).ok()?;
    }
    Some(file)
}

fn download(client: &dyn HttpGet, ctx: &Context, url: &str, file: &std::path::Path) -> Result<()> {
    use std::io::Read;
    #[cfg(test)]
    let url = &nettest::local(url);
    let resp = client.get(ctx, url, &[("User-Agent", bad_apple_ampapi::USER_AGENT)])?;
    anyhow::ensure!(resp.status == 200, "status {}", resp.status);
    let mut bytes = Vec::new();
    resp.body.take(8 << 20).read_to_end(&mut bytes)?;
    write_private(file, &bytes)?;
    Ok(())
}

/// The names of the user's library playlists (id, name), for the sidebar. Empty when signed out or on any failure.
pub fn playlists() -> Vec<(String, String)> {
    let Some(user) = session() else { return Vec::new() };
    let api = api();
    let ctx = Context::background();
    let dev = dev_token(&api, &ctx);
    let Ok(body) = api.get_raw(
        &ctx,
        "/v1/me/library/playlists",
        &[("limit", "100"), ("l", lang()), ("platform", "web")],
        &dev,
        &user.token,
    ) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_slice::<Value>(&body) else {
        return Vec::new();
    };
    v["data"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    Some((
                        p["id"].as_str()?.to_owned(),
                        p["attributes"]["name"].as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The name shown for the account until Apple's answer arrives (or when it cannot be fetched).
pub fn account_name() -> String {
    "Account".into()
}

/// The name on the signed-in Apple Music profile (`/v1/me/social-profile`), None when signed out or offline.
pub fn fetch_account_name() -> Option<String> {
    let (dev, user) = tokens()?;
    let mut c = bad_apple_appdir::command("curl");
    c.args(["-sf", "--max-time", "15", "-H", "Origin: https://music.apple.com"])
        .arg(format!("{}/v1/me/social-profile", amp()));
    let out = curl_private(&mut c, &account_headers(&dev, &user)).ok()?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    let name = v["data"][0]["attributes"]["name"].as_str()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// The next songs Apple queues for a station (the page loads the first ten; this asks again when they run out).
pub fn station_more(id: &str) -> Result<Vec<bad_apple_ampapi::pages::Item>> {
    anyhow::ensure!(
        id.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')),
        "bad station id"
    );
    let (dev, user) = tokens().ok_or_else(|| anyhow::anyhow!("not signed in"))?;
    let next = post_json(
        &dev,
        &user,
        &format!("/v1/me/stations/next-tracks/{id}?limit=10&l={}", lang()),
    )?;
    let page = pages::playlist_page(&serde_json::json!({ "data": [] }), &next);
    Ok(page
        .sections
        .into_iter()
        .flat_map(|s| s.items)
        .filter(|i| i.kind.contains("song"))
        .collect())
}

/// The head subtitle of a recorded episode's page, which the view reads instead of showing.
pub const EPISODE: &str = "episode";

/// What a streamed station (live radio, a radio episode, an outside broadcaster) is played with: its station hash, and
/// whether the stream is encrypted. None for a station that plays songs.
pub fn stream_station(id: &str) -> Option<(String, bool)> {
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return None;
    }
    let (dev, user) = tokens()?;
    let mut c = bad_apple_appdir::command("curl");
    c.args(["-sf", "--max-time", "20", "-H", "Origin: https://music.apple.com"])
        .arg(format!("{}/v1/catalog/{}/stations/{id}", amp(), storefront().to_lowercase()));
    let out = curl_private(&mut c, &account_headers(&dev, &user)).ok()?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    let a = &v["data"][0]["attributes"];
    let play = &a["playParams"];
    if a["isLive"].as_bool() != Some(true) && play["format"].as_str() != Some("stream") {
        return None;
    }
    Some((play["stationHash"].as_str()?.to_owned(), play["hasDrm"].as_bool() != Some(false)))
}

/// The country code of the listener's storefront, for the engine's playback requests.
/// The signed-in account's numeric storefront id (`143441`), as the play-activity service wants it.
pub fn storefront_numeric() -> Option<String> {
    let sf = session()?.storefront;
    let num = sf.split(['-', ',']).next()?.trim().to_owned();
    (!num.is_empty() && num.bytes().all(|b| b.is_ascii_digit())).then_some(num)
}

pub fn storefront() -> String {
    session()
        .map(|s| country(&s.storefront).to_owned())
        .unwrap_or_else(locale_storefront)
}

/// The developer token and the Music-User-Token, for the engine's playback requests.
/// A POST with an empty JSON body to Apple's Music API (the radio routes only answer to POST).
/// A catalog song's metadata.
fn song_attributes(id: &str) -> Option<Value> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let api = api();
    let ctx = Context::background();
    let dev = dev_token(&api, &ctx);
    let path = format!("/v1/catalog/{}/songs/{id}", storefront());
    let body = api.get_raw(&ctx, &path, &[("l", lang())], &dev, "").ok()?;
    let mut song: Value = serde_json::from_slice(&body).ok()?;
    // Not indexing: a mutable index panics when the answer holds no song.
    song.pointer_mut("/data/0/attributes").map(Value::take)
}

/// The catalog album a song is on, read from the song's own web link.
pub fn album_of_song(id: &str) -> Option<String> {
    crate::view::album_of_url(song_attributes(id)?["url"].as_str()?)
}

/// The name of the album a song is on.
pub fn album_name_of_song(id: &str) -> Option<String> {
    song_attributes(id)?["albumName"].as_str().filter(|a| !a.is_empty()).map(str::to_owned)
}

/// Autoplay, as the web player does it: Apple makes a station from the songs given (comma-separated catalog ids) and
/// answers with its id and first songs. More come from [`station_more`] with that id.
pub fn autoplay_station(seed: &str) -> Result<(String, Vec<bad_apple_ampapi::pages::Item>)> {
    let ids: Vec<&str> = seed.split(',').collect();
    anyhow::ensure!(
        ids.iter().all(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit())),
        "bad song id"
    );
    let (dev, user) = tokens().ok_or_else(|| anyhow::anyhow!("not signed in"))?;
    let data: Vec<Value> = ids.iter().map(|i| serde_json::json!({ "id": i, "type": "songs" })).collect();
    let answer = post_body(
        &dev,
        &user,
        &format!("/v1/me/stations/continuous?limit%5Bresults%3Atracks%5D=10&with=tracks&l={}", lang()),
        &serde_json::json!({ "data": data }).to_string(),
    )?;
    let station = answer["results"]["station"]["id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("no station in Apple's answer"))?
        .to_owned();
    let tracks = serde_json::json!({ "data": answer["results"]["tracks"] });
    let page = pages::playlist_page(&serde_json::json!({ "data": [] }), &tracks);
    let songs = page.sections.into_iter().flat_map(|s| s.items).filter(|i| i.kind.contains("song")).collect();
    Ok((station, songs))
}

fn post_json(dev: &str, user: &str, path: &str) -> Result<Value> {
    post_body(dev, user, path, "{}")
}

fn post_body(dev: &str, user: &str, path: &str, body: &str) -> Result<Value> {
    let mut c = bad_apple_appdir::command("curl");
    c.args(["-sf", "--max-time", "20", "-X", "POST"])
        .args(["-H", "Origin: https://music.apple.com", "-H", "Content-Type: application/json", "-d", body])
        .arg(format!("{}{path}", amp()));
    let out = curl_private(&mut c, &account_headers(dev, user)).context("could not run curl")?;
    anyhow::ensure!(out.status.success(), "Apple did not answer the station request");
    serde_json::from_slice(&out.stdout).context("Apple's answer was not JSON")
}

/// The most songs of one playlist that are fetched.
const MAX_PLAYLIST: usize = 2000;
/// The most entries one library list is read to.
const MAX_LIBRARY: usize = 20_000;

fn with_offset<'a>(query: &[(&'a str, &'a str)], offset: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut q = query.to_vec();
    q.push(("offset", offset));
    q
}

/// The requests made at once: each on a connection of its own.
const AT_ONCE: usize = 6;

/// `f` over `items`, [`AT_ONCE`] at a time; the answers come in the items' order.
fn side_by_side<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let mut out = Vec::with_capacity(items.len());
    for batch in items.chunks(AT_ONCE) {
        std::thread::scope(|s| {
            let asked: Vec<_> = batch.iter().map(|i| s.spawn(|| f(i))).collect();
            out.extend(asked.into_iter().map(|t| t.join().expect("a fetch thread")));
        });
    }
    out
}

/// A list with the pages after its first (Apple names one in `next`), up to `max` entries, several pages asked for at
/// once: each is as long as the first, so their offsets are known. A page that fails ends the list there.
fn rest_of(mut list: Value, max: usize, page: impl Fn(&str) -> Result<Value> + Sync) -> Value {
    let step = list["data"].as_array().map_or(0, Vec::len);
    let total = list["meta"]["total"].as_u64().map_or(usize::MAX, |t| t as usize).min(max);
    'batches: while step > 0 && list["next"].is_string() {
        let have = list["data"].as_array().map_or(0, Vec::len);
        if have >= total {
            break;
        }
        let offsets: Vec<String> =
            (0..AT_ONCE).map(|i| have + i * step).take_while(|o| *o < total).map(|o| o.to_string()).collect();
        for answer in side_by_side(&offsets, |o| page(o).ok()) {
            let Some(mut more) = answer else { break 'batches };
            let Some(data) = more["data"].as_array_mut().map(std::mem::take).filter(|d| !d.is_empty()) else {
                break 'batches;
            };
            let n = data.len();
            if let Some(all) = list["data"].as_array_mut() {
                all.extend(data);
            }
            list["next"] = more["next"].take();
            // A short page: the offsets after it were guesses, so they are worked out again.
            if n != step || !list["next"].is_string() {
                break;
            }
        }
    }
    list
}

/// What [`amp_get`] fails with when Apple has nothing at the path.
pub const NOT_FOUND: &str = "Apple has nothing there";

/// One signed-in GET against Apple's Music API: `path_and_query` as Apple's `next` links give it (`/v1/me/library/songs?offset=100`).
pub fn amp_get(path_and_query: &str) -> Result<Value> {
    anyhow::ensure!(path_and_query.starts_with("/v1/") && !path_and_query.contains(['\r', '\n', ' ']), "bad path");
    let (dev, user) = tokens().ok_or_else(|| anyhow::anyhow!("not signed in"))?;
    let mut c = bad_apple_appdir::command("curl");
    c.args(["-sf", "--max-time", "30", "--write-out", "%{stderr}%{http_code}", "-H", "Origin: https://music.apple.com"])
        .arg(format!("{}{path_and_query}", amp()));
    let out = curl_private(&mut c, &account_headers(&dev, &user)).context("could not run curl")?;
    if !out.status.success() {
        anyhow::ensure!(out.stderr != b"404", NOT_FOUND);
        anyhow::bail!("Apple did not answer {path_and_query}");
    }
    serde_json::from_slice(&out.stdout).context("Apple's answer was not JSON")
}

/// The address of an uploaded video's file, fetched fresh (the address carries a key that runs out) and the best quality that
/// fits `max_height`: the 1080p file from 1000 up, the 720-wide one from 540, else the 480p one.
pub fn uploaded_video_url(id: &str, max_height: i32) -> Result<String> {
    anyhow::ensure!(!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()), "bad video id");
    let api = api();
    let ctx = Context::background();
    let dev = dev_token(&api, &ctx);
    let user = session();
    let sf = match &user {
        Some(u) => country(&u.storefront).to_owned(),
        None => locale_storefront(),
    };
    // Apple answers an uploaded video only to a signed-in listener (the web player sends its user token too).
    let mut_ = user.as_ref().map_or("", |u| u.token.as_str());
    let body = api.get_raw(&ctx, &format!("/v1/catalog/{sf}/uploaded-videos/{id}"), &[("l", lang())], &dev, mut_)?;
    let v: Value = serde_json::from_slice(&body).context("Apple's answer was not JSON")?;
    pick_uploaded_url(&v["data"][0]["attributes"]["assetTokens"], max_height).context("this video has no file to play")
}

fn pick_uploaded_url(tokens: &Value, max_height: i32) -> Option<String> {
    let order: &[&str] = if max_height >= 1000 {
        &["1080pHdVideo", "sd480pVideo", "sdVideo"]
    } else if max_height >= 540 {
        &["sd480pVideo", "sdVideo", "1080pHdVideo"]
    } else {
        &["sdVideo", "sd480pVideo", "1080pHdVideo"]
    };
    order
        .iter()
        .find_map(|k| tokens.get(*k)?.as_str())
        .filter(|u| u.starts_with("https://"))
        .map(str::to_owned)
}

pub fn tokens() -> Option<(String, String)> {
    let user = session()?;
    let dev = dev_token(&api(), &Context::background());
    (!dev.is_empty()).then_some((dev, user.token))
}

/// One timed piece of a word (a syllable, or the whole word when Apple times words only).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Syllable {
    pub start: i64,
    pub end: i64,
    pub text: String,
}

/// A word: syllables written with no space between them.
pub type Word = Vec<Syllable>;

/// One lyric line. `start` is -1 for lyrics that carry no timing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LyricLine {
    pub start: i64,
    pub end: i64,
    pub words: Vec<Word>,
    /// Timed as one line, not word by word: it lights all at once.
    pub whole: bool,
    /// Who wrote the song, on its last line, where the web player says so.
    pub writers: Option<String>,
    /// Background vocals, sung under or over the main line.
    pub bg: Vec<Word>,
    /// A second singer: drawn right-aligned.
    pub right: bool,
    /// The line in the listener's language, and written in Latin letters, when Apple has them.
    pub translation: Option<String>,
    pub pronunciation: Option<String>,
}

/// The moving square cover of the album the song is on, where Apple made one.
pub fn cover_loop(song: &str) -> Option<String> {
    if song.is_empty() || !song.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let sf = storefront();
    loop_of(&amp_get(&format!("/v1/catalog/{sf}/songs/{song}?include=albums&extend=editorialVideo")).ok()?)
}

fn loop_of(song: &Value) -> Option<String> {
    let video = &song["data"][0]["relationships"]["albums"]["data"][0]["attributes"]["editorialVideo"];
    ["motionSquareVideo1x1", "motionDetailSquare"].iter().find_map(|k| video[*k]["video"].as_str().map(str::to_owned))
}

/// The lyrics of a catalog song: word- or syllable-timed when Apple has them, else line-timed, else plain.
pub fn lyrics(id: &str) -> Vec<LyricLine> {
    let Some((dev, user)) = tokens() else { return Vec::new() };
    let api = api();
    // The same request the web player makes for translations and pronunciation: the listener's language, its Latin
    // script, and the TTML that carries both.
    let lang = lang();
    let script = format!("{}-Latn", lang.split(['-', '_']).next().unwrap_or("en"));
    let localised: [(&str, &str); 3] = [("l[lyrics]", lang), ("l[script]", &script), ("extend", "ttmlLocalizations")];
    for kind in ["syllable-lyrics", "lyrics"] {
        let path = format!("/v1/catalog/{}/songs/{id}/{kind}", storefront());
        for query in [&localised[..], &[]] {
            let Ok(body) = api.get_raw(&Context::background(), &path, query, &dev, &user) else {
                continue;
            };
            let Ok(v) = serde_json::from_slice::<Value>(&body) else {
                continue;
            };
            let at = &v["data"][0]["attributes"];
            let lines = at["ttmlLocalizations"]
                .as_str()
                .or_else(|| at["ttml"].as_str())
                .map(parse_ttml)
                .unwrap_or_default();
            if !lines.is_empty() {
                return lines;
            }
        }
    }
    Vec::new()
}

/// The `<text for="L1">` entries of the first `<translation>` or `<transliteration>` block, without their markup.
fn localised_lines(x: &str, block: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(from) = x.find(&format!("<{block} ")) else { return out };
    let body = &x[from..];
    let body = &body[..body.find(&format!("</{block}>")).unwrap_or(body.len())];
    for part in body.split("<text ").skip(1) {
        let Some(gt) = part.find('>') else { continue };
        let Some(key) = attr(&part[..gt], "for") else { continue };
        let inner = &part[gt + 1..];
        let inner = &inner[..inner.find("</text>").unwrap_or(inner.len())];
        let mut text = String::new();
        for (i, piece) in inner.split('<').enumerate() {
            text.push_str(if i == 0 { piece } else { piece.split_once('>').map_or("", |p| p.1) });
        }
        let text = unescape(&text).split_whitespace().collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            out.insert(key.to_owned(), text);
        }
    }
    out
}

/// "1:02.500", "12.5" or "1:02:03.0" in ms.
fn ttml_time(t: &str) -> Option<i64> {
    let mut secs = 0.0_f64;
    for part in t.trim().trim_end_matches('s').split(':') {
        secs = secs * 60. + part.parse::<f64>().ok()?;
    }
    Some((secs * 1000.) as i64)
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let from = tag.find(&key)? + key.len();
    tag[from..].split('"').next()
}

fn unescape(t: &str) -> String {
    t.replace("&amp;", "&")
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

pub(crate) fn parse_ttml(x: &str) -> Vec<LyricLine> {
    #[derive(PartialEq, Clone, Copy)]
    enum Span {
        Bg,
        Timed,
        Other,
    }
    let mut out: Vec<LyricLine> = Vec::new();
    let translations = localised_lines(x, "translation");
    let pronunciations = localised_lines(x, "transliteration");
    let mut key: Option<String> = None;
    let mut line: Option<LyricLine> = None;
    let mut stack: Vec<Span> = Vec::new();
    // The word being built, and whether it belongs to the background vocals.
    let mut word: Word = Vec::new();
    let mut cur: Option<Syllable> = None;
    let mut plain = String::new();
    let flush = |line: &mut Option<LyricLine>, word: &mut Word, bg: bool| {
        if word.is_empty() {
            return;
        }
        if let Some(l) = line.as_mut() {
            if bg {
                l.bg.push(std::mem::take(word))
            } else {
                l.words.push(std::mem::take(word))
            }
        } else {
            word.clear();
        }
    };
    let mut rest = x;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else { break };
        let text = &rest[..lt];
        let after = &rest[lt..];
        let Some(gt) = after.find('>') else { break };
        let tag = &after[1..gt];
        rest = &after[gt + 1..];
        // Text before this tag.
        if !text.is_empty() && line.is_some() {
            let t = unescape(text);
            let in_bg = stack.contains(&Span::Bg);
            if let Some(s) = cur.as_mut() {
                s.text.push_str(&t);
            } else if t.chars().all(char::is_whitespace) {
                // A space between spans ends the word.
                flush(&mut line, &mut word, in_bg);
            } else {
                plain.push_str(&t);
            }
        }
        if tag.starts_with('/') {
            let name = tag[1..].trim();
            if name == "span" {
                match stack.pop() {
                    Some(Span::Timed) => {
                        if let Some(mut s) = cur.take() {
                            // A syllable's own trailing space ends the word too.
                            let ends = s.text.ends_with(char::is_whitespace);
                            s.text = s.text.trim().to_owned();
                            if !s.text.is_empty() {
                                word.push(s);
                            }
                            if ends {
                                flush(&mut line, &mut word, stack.contains(&Span::Bg));
                            }
                        }
                    }
                    Some(Span::Bg) => flush(&mut line, &mut word, true),
                    _ => {}
                }
            } else if name == "p" {
                let bg = stack.contains(&Span::Bg);
                flush(&mut line, &mut word, bg);
                if let Some(mut l) = line.take() {
                    let t = plain.trim();
                    if l.words.is_empty() && !t.is_empty() {
                        l.whole = true;
                        for w in t.split_whitespace() {
                            l.words.push(vec![Syllable {
                                start: l.start,
                                end: l.end,
                                text: w.to_owned(),
                            }]);
                        }
                    }
                    plain.clear();
                    if let Some(k) = key.take() {
                        // A "translation" that only repeats the line says nothing.
                        let sung: String = l.words.iter().map(|w| w.iter().map(|s| s.text.as_str()).collect::<String>()).collect::<Vec<_>>().join(" ");
                        let other = |m: &HashMap<String, String>| m.get(&k).filter(|t| !t.eq_ignore_ascii_case(&sung)).cloned();
                        l.translation = other(&translations);
                        l.pronunciation = other(&pronunciations);
                    }
                    if !l.words.is_empty() {
                        out.push(l);
                    }
                }
                stack.clear();
            }
            continue;
        }
        let name = tag.split_whitespace().next().unwrap_or("");
        let selfclose = tag.ends_with('/');
        if name == "p" {
            let start = attr(tag, "begin").and_then(ttml_time).unwrap_or(-1);
            let end = attr(tag, "end").and_then(ttml_time).unwrap_or(start);
            // As the web player: the singer it calls "v1" is on the left, everyone else (a third voice, a group) on
            // the right, whoever happens to sing first.
            let right = attr(tag, "ttm:agent").is_some_and(|a| a != "v1");
            key = attr(tag, "itunes:key").map(str::to_owned);
            line = Some(LyricLine {
                start,
                end,
                right,
                ..Default::default()
            });
            plain.clear();
            word.clear();
            cur = None;
            stack.clear();
        } else if name == "span" && line.is_some() && !selfclose {
            if attr(tag, "ttm:role") == Some("x-bg") {
                stack.push(Span::Bg);
            } else if let Some(b) = attr(tag, "begin").and_then(ttml_time) {
                let e = attr(tag, "end").and_then(ttml_time).unwrap_or(b);
                cur = Some(Syllable {
                    start: b,
                    end: e,
                    text: String::new(),
                });
                stack.push(Span::Timed);
            } else {
                stack.push(Span::Other);
            }
        }
    }
    let writers: Vec<String> = x
        .split("<songwriter>")
        .skip(1)
        .filter_map(|rest| rest.split_once("</songwriter>"))
        .map(|(name, _)| unescape(name.trim()))
        .filter(|n| !n.is_empty())
        .collect();
    if let Some(last) = out.last_mut().filter(|_| !writers.is_empty()) {
        last.writers = Some(writers.join(", "));
    }
    out
}

#[cfg(test)]
mod ttml_tests {
    use super::*;

    #[test]
    fn a_refused_token_is_renewed_once_and_asked_again() {
        use std::cell::{Cell, RefCell};
        let refuse = |status| anyhow::Error::from(bad_apple_ampapi::StatusError { status, body: Vec::new() });
        let (saved, renewals, asked) = (RefCell::new("old".to_owned()), Cell::new(0), RefCell::new(Vec::new()));
        let run = |renew_works: bool, status: u16| {
            *saved.borrow_mut() = "old".to_owned();
            renewals.set(0);
            asked.borrow_mut().clear();
            super::with_renewal(
                "old",
                || Some(saved.borrow().clone()),
                || {
                    renewals.set(renewals.get() + 1);
                    if renew_works {
                        *saved.borrow_mut() = "new".to_owned();
                    }
                    renew_works
                },
                |tok| {
                    asked.borrow_mut().push(tok.to_owned());
                    if tok == "new" { Ok(()) } else { Err(refuse(status)) }
                },
            )
        };
        assert!(run(true, 403).is_ok());
        assert_eq!((renewals.get(), asked.borrow().clone()), (1, vec!["old".to_owned(), "new".to_owned()]));
        assert!(run(false, 401).is_err());
        assert_eq!((renewals.get(), asked.borrow().len()), (1, 1));
        assert!(run(true, 500).is_err());
        assert_eq!(renewals.get(), 0);
    }

    #[test]
    fn words_syllables_and_background() {
        let x = r#"<tt><body><div><p begin="1.0" end="4.0" ttm:agent="v1"><span begin="1.0" end="1.5">Hel</span><span begin="1.5" end="2.0">lo</span> <span begin="2.0" end="3.0">world</span> <span ttm:role="x-bg"><span begin="3.0" end="4.0">(yeah)</span></span></p><p begin="5.0" end="6.0" ttm:agent="v2"><span begin="5.0" end="6.0">Hi</span></p></div></body></tt>"#;
        let l = parse_ttml(x);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].words.len(), 2);
        assert_eq!(l[0].words[0].len(), 2);
        assert_eq!(l[0].words[0][1].text, "lo");
        assert_eq!(l[0].bg.len(), 1);
        assert!(!l[0].right && l[1].right);
        assert_eq!(l[1].start, 5000);
    }

    #[test]
    fn translations_and_pronunciation_join_their_lines() {
        let x = r#"<tt><head><iTunesMetadata><translations><translation type="subtitle" xml:lang="en-US"><text for="L1">Perfect &amp; a liar</text><text for="L2">Same</text></translation></translations><transliterations><transliteration xml:lang="ja-Latn"><text for="L1"><span begin="1.0" end="1.5" xmlns="x">kanpeki</span> <span begin="1.5" end="2.0" xmlns="x">de</span></text></transliteration></transliterations></iTunesMetadata></head><body><div><p begin="1.0" end="2.0" itunes:key="L1"><span begin="1.0" end="2.0">完璧で</span></p><p begin="3.0" end="4.0" itunes:key="L2"><span begin="3.0" end="4.0">Same</span></p></div></body></tt>"#;
        let l = parse_ttml(x);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].translation.as_deref(), Some("Perfect & a liar"));
        assert_eq!(l[0].pronunciation.as_deref(), Some("kanpeki de"));
        assert_eq!((l[1].translation.as_deref(), l[1].pronunciation.as_deref()), (None, None));
    }

    #[test]
    fn everyone_but_the_first_singer_is_on_the_right() {
        let x = r#"<tt><body><div><p begin="1.0" end="2.0" ttm:agent="v2">b</p><p begin="3.0" end="4.0" ttm:agent="v1">a</p><p begin="5.0" end="6.0" ttm:agent="v3">c</p><p begin="7.0" end="8.0" ttm:agent="v1000">all</p></div></body></tt>"#;
        assert_eq!(parse_ttml(x).iter().map(|l| l.right).collect::<Vec<_>>(), [true, false, true, true]);
    }

    #[test]
    fn the_songwriters_close_the_lyrics() {
        let x = r#"<tt><head><iTunesMetadata><songwriters><songwriter>A &amp; B</songwriter><songwriter>C</songwriter></songwriters></iTunesMetadata></head><body><div><p begin="1.0" end="2.0">one</p><p begin="3.0" end="4.0">two</p></div></body></tt>"#;
        let l = parse_ttml(x);
        assert_eq!((l[0].writers.as_deref(), l[1].writers.as_deref()), (None, Some("A & B, C")));
    }

    #[test]
    fn line_timed_and_plain() {
        let l =
            parse_ttml(r#"<tt><body><div><p begin="0:12.500" end="0:15.0">One two</p><p>Plain</p></div></body></tt>"#);
        assert_eq!(l[0].start, 12500);
        assert_eq!(l[0].words.len(), 2);
        assert!(l[0].whole, "timed as a line, so it lights at once");
        assert_eq!(l[1].start, -1);
    }
}

/// What the search box offers while typing: text completions and the best matches, with the pictures of the matches.
pub struct Hints {
    pub terms: Vec<pages::SuggestedTerm>,
    pub top: Vec<bad_apple_ampapi::pages::Item>,
    pub art: HashMap<String, PathBuf>,
}

/// `/v1/catalog/{sf}/search/suggestions` for `term`, as the web asks for it, with the covers already on disk; the rest
/// come from [`suggest_art`], so the words are not held back for the pictures.
pub fn suggest(term: &str) -> Result<Hints> {
    let api = api();
    let ctx = Context::background();
    let sf = storefront();
    let dev = dev_token(&api, &ctx);
    let query = [
        ("term", term),
        ("l", lang()),
        ("platform", "web"),
        ("fields[albums]", "artistName,artwork,contentRating,name,playParams,url"),
        ("fields[artists]", "url,name,artwork"),
        ("kinds", "terms,topResults"),
        ("omit[resource]", "autos"),
        ("art[url]", "c,f"),
        ("limit[results:terms]", "5"),
        ("limit[results:topResults]", "10"),
        (
            "types",
            "activities,artists,albums,editorial-items,music-movies,music-videos,playlists,record-labels,songs,stations,tv-episodes",
        ),
    ];
    let body = api.get_raw(&ctx, &format!("/v1/catalog/{sf}/search/suggestions"), &query, &dev, "")?;
    let v: Value = serde_json::from_slice(&body).context("Apple's answer was not JSON")?;
    let found = pages::suggestions(&v);
    let dir = cache_dir();
    let art = found
        .top
        .iter()
        .filter_map(|i| {
            let url = &i.artwork.as_ref()?.url;
            let file = hint_art_file(&dir, url);
            file.exists().then(|| (url.clone(), file))
        })
        .collect();
    Ok(Hints {
        terms: found.terms,
        top: found.top,
        art,
    })
}

fn hint_art_file(dir: &std::path::Path, url: &str) -> PathBuf {
    let mut h = DefaultHasher::new();
    (url, "110x110").hash(&mut h);
    dir.join(format!("{:016x}.jpg", h.finish()))
}

/// The 110 px covers of the top results, downloaded together.
pub fn suggest_art(top: &[bad_apple_ampapi::pages::Item]) -> HashMap<String, PathBuf> {
    static HTTP: std::sync::OnceLock<Client> = std::sync::OnceLock::new();
    let client = HTTP.get_or_init(|| Client::new(Duration::from_secs(20)));
    let dir = cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let art = std::sync::Mutex::new(HashMap::new());
    std::thread::scope(|sc| {
        for item in top {
            let Some(a) = &item.artwork else { continue };
            let (art, dir) = (&art, &dir);
            sc.spawn(move || {
                let file = hint_art_file(dir, &a.url);
                let ctx = Context::background();
                if file.exists() || download(client, &ctx, &art_url(&a.url, "110x110"), &file).is_ok() {
                    art.lock().expect("lock").insert(a.url.clone(), file);
                }
            });
        }
    });
    art.into_inner().expect("lock")
}

/// Apple's radio grouping as a page: the live stations first under "On Air Now" (the hero element above them,
/// which only repeats them, is dropped), then the shelves of episodes, shows and stations.
fn radio_page(body: &Value) -> Page {
    let mut page = pages::browse_page("Radio", body);
    page.sections.retain(|s| s.display.as_deref() != Some("316"));
    for s in &mut page.sections {
        if s.display.as_deref() == Some("488") && s.title.is_none() {
            s.title = Some(crate::i18n::tr("On Air Now"));
        }
    }
    page
}

#[cfg(test)]
mod radio_tests {
    use super::*;

    /// A station can be asked again for songs (the queue is refilled this way before it runs out).
    #[test]
    #[ignore = "asks Apple"]
    fn station_more_gives_songs() {
        let more = station_more("ra.1439925456").expect("next songs");
        assert!(!more.is_empty() && more.iter().all(|i| i.kind.contains("song")));
        println!("{:?}", more.iter().map(|i| i.name.clone()).collect::<Vec<_>>());
    }

    /// The Radio page lists real stations, and each live station opens with tracks queued for it.
    #[test]
    #[ignore = "asks Apple"]
    fn radio_stations_resolve() {
        let page = load(&Source::Radio, 0).expect("radio page").page;
        let titles: Vec<_> = page.sections.iter().filter_map(|s| s.title.clone()).collect();
        println!("{titles:?}");
        assert_eq!(page.sections[0].title.as_deref(), Some("On Air Now"));
        let live = &page.sections[0].items;
        assert!(live.len() >= 5 && live.iter().all(|i| i.kind == "stations"));
        let mut ok = 0;
        for st in live {
            let p = load(&Source::Station(st.id.clone(), st.name.clone()), 0)
                .unwrap_or_else(|e| panic!("{}: {e}", st.name));
            let n = p.page.sections.iter().map(|s| s.items.len()).sum::<usize>();
            let first = p
                .page
                .sections
                .iter()
                .flat_map(|s| s.items.iter())
                .map(|i| format!("{}:{}", i.kind, i.name))
                .collect::<Vec<_>>();
            println!("{} ({}) -> {n} items {first:?}", st.name, st.id);
            assert!(n > 0, "{} has no tracks", st.name);
            ok += 1;
        }
        assert_eq!(ok, live.len());
        let top = page
            .sections
            .iter()
            .find(|s| s.items.iter().all(|i| i.kind == "stations") && s.title.as_deref() == Some("Top Stations"))
            .expect("top stations");
        for st in top.items.iter().take(3) {
            let p = load(&Source::Station(st.id.clone(), st.name.clone()), 0)
                .unwrap_or_else(|e| panic!("{}: {e}", st.name));
            let n = p.page.sections.iter().map(|s| s.items.len()).sum::<usize>();
            println!("{} ({}) -> {n} items", st.name, st.id);
            assert!(n > 0);
        }
    }
}

#[cfg(test)]
mod more_to_explore_tests {
    use super::*;

    /// The New page ends with "More to Explore": eight labelled links.
    #[test]
    #[ignore = "asks Apple"]
    fn new_page_has_more_to_explore() {
        let page = load(&Source::New, 0).expect("new page").page;
        let s = page
            .sections
            .iter()
            .find(|s| matches!(s.kind, SectionKind::Links))
            .expect("links section");
        assert_eq!(s.title.as_deref(), Some("More to Explore"));
        assert!(s.items.len() >= 6 && s.items.iter().all(|i| i.kind == "links"));
    }
}

#[cfg(test)]
mod pure_tests {
    use super::*;

    #[test]
    fn a_locale_becomes_a_language_tag() {
        for (raw, want) in [
            ("de_DE.UTF-8", "de-DE"),
            ("pt", "pt"),
            ("pt_br@latin", "pt-BR"),
            ("en-gb", "en-GB"),
            ("fil_PH", "fil-PH"),
            ("C", "en-US"),
            ("POSIX", "en-US"),
            ("", "en-US"),
            ("x", "en-US"),
            ("ENGLISH", "en-US"),
            ("de_D", "de"),
            ("de_12", "de"),
        ] {
            assert_eq!(parse_locale(raw), want, "{raw:?}");
        }
    }

    #[test]
    fn a_storefront_is_a_country_code() {
        assert_eq!(country("us"), "us");
        assert_eq!(country("GB"), "GB", "a plain two-letter id is used as it is");
        assert_eq!(country("143444-2,31"), "gb");
        assert_eq!(country("143443"), "de");
        assert_eq!(country("999999-1,1"), SF, "an unknown number falls back");
        assert_eq!(country(""), SF);
        assert_eq!(country("not a storefront"), SF);
    }

    #[test]
    fn the_command_line_names_the_first_page() {
        let a = |s: &[&str]| Source::from_args(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&[]), Source::Home);
        assert_eq!(a(&["nonsense"]), Source::Home);
        assert_eq!(a(&["new"]), Source::New);
        assert_eq!(a(&["charts"]), Source::Charts);
        assert_eq!(a(&["radio"]), Source::Radio);
        assert_eq!(a(&["genres"]), Source::Genres);
        assert_eq!(a(&["landing"]), Source::Landing);
        assert_eq!(a(&["history"]), Source::History);
        assert_eq!(a(&["library-home"]), Source::LibraryHome);
        assert_eq!(a(&["album", "42"]), Source::Album("42".into()));
        assert_eq!(a(&["artist", "7"]), Source::Artist("7".into()));
        assert_eq!(a(&["album"]), Source::Album(String::new()));
        assert_eq!(a(&["playlist", "p.x"]), Source::Playlist("p.x".into(), String::new()));
        assert_eq!(a(&["music-video", "9"]), Source::MusicVideo("9".into(), String::new()));
        assert_eq!(a(&["library", "songs"]), Source::Library("songs"));
        assert_eq!(a(&["library", "bogus"]), Source::Library("recent"));
        assert_eq!(a(&["library"]), Source::Library("recent"));
        assert_eq!(a(&["search", "a", "b"]), Source::Search("a b".into()));
        assert_eq!(a(&["library-search", "x"]), Source::LibrarySearch("x".into()));
    }

    #[test]
    fn the_pages_of_the_listener_need_the_account_and_the_public_ones_do_not() {
        for s in [
            Source::Home,
            Source::LibraryHome,
            Source::LibrarySearch("x".into()),
            Source::Library("songs"),
            Source::History,
            Source::Playlist("p".into(), "n".into()),
            Source::Station("ra.1".into(), "n".into()),
        ] {
            assert!(s.needs_user(), "{s:?}");
        }
        for s in [
            Source::New,
            Source::Charts,
            Source::Radio,
            Source::Genres,
            Source::Landing,
            Source::Search("x".into()),
            Source::Album("1".into()),
            Source::Artist("1".into()),
            Source::MusicVideo("1".into(), "n".into()),
        ] {
            assert!(!s.needs_user(), "{s:?}");
        }
    }

    #[test]
    fn a_cover_is_asked_for_at_the_size_it_is_drawn() {
        assert_eq!(square_size(ROW_COVER, 1.), "80x80");
        assert_eq!(square_size(ROW_COVER, 2.), "80x80");
        assert_eq!(square_size(HEAD_COVER, 1.), "320x320");
        assert_eq!(square_size(HEAD_COVER, 2.), "480x480");
        assert_eq!(square_size(CARD_COVER, 2.), "640x640");
        assert_eq!(square_size(CARD_COVER, 4.), "640x640");
    }

    #[test]
    fn a_picture_template_is_filled_in() {
        assert_eq!(
            art_url("https://x/{w}x{h}{c}.{f}", "320x320"),
            "https://x/320x320bb.jpg"
        );
        assert_eq!(art_url("https://x/plain.jpg", SQUARE), "https://x/plain.jpg");
    }

    #[test]
    fn lyric_times_and_text_are_read() {
        assert_eq!(ttml_time("1:02.500"), Some(62_500));
        assert_eq!(ttml_time("12.5"), Some(12_500));
        assert_eq!(ttml_time("1:02:03.0"), Some(3_723_000));
        assert_eq!(ttml_time(" 7s "), Some(7_000));
        assert_eq!(ttml_time("x"), None);
        assert_eq!(attr(r#"<span begin="1.5" end="2">"#, "begin"), Some("1.5"));
        assert_eq!(attr(r#"<span begin="1.5">"#, "end"), None);
        assert_eq!(unescape("a &amp; b &lt;c&gt; &quot;d&quot; &apos;e&apos;"), "a & b <c> \"d\" 'e'");
    }

    #[test]
    fn a_cached_answer_is_read_back_until_it_is_too_old() {
        let d = std::env::temp_dir().join(format!("adam-load-test-{}", std::process::id()));
        let f = d.join("sub").join("a.json");
        assert!(read_cached(&f, Duration::from_secs(60)).is_none(), "nothing yet");
        write_cached(&f, br#"{"k": 1}"#);
        assert_eq!(read_cached(&f, Duration::from_secs(60)).unwrap()["k"], 1);
        assert!(!f.with_extension("part").exists(), "the temporary file is gone");
        assert!(read_cached(&f, Duration::ZERO).is_none(), "older than the limit");
        write_cached(&f, b"not json");
        assert!(read_cached(&f, Duration::from_secs(60)).is_none(), "a damaged file is no answer");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_page_cache_file_depends_on_the_request_and_the_account() {
        let a = page_file("/v1/x", &[("l", "en-US")], "u1");
        assert_eq!(a, page_file("/v1/x", &[("l", "en-US")], "u1"));
        assert_ne!(a, page_file("/v1/y", &[("l", "en-US")], "u1"));
        assert_ne!(a, page_file("/v1/x", &[("l", "de-DE")], "u1"));
        assert_ne!(a, page_file("/v1/x", &[("l", "en-US")], "u2"), "another account has its own file");
        assert_eq!(a.extension().and_then(|e| e.to_str()), Some("json"));
    }

    #[test]
    fn a_station_id_cannot_smuggle_a_path() {
        for bad in ["ra.1/../x", "a b", "x?y=1", "ra.1#z", ""] {
            if bad.is_empty() {
                continue;
            }
            assert!(station_more(bad).is_err(), "{bad:?}");
            assert!(stream_station(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn the_radio_page_lists_the_live_stations_first_and_drops_the_hero() {
        let body = serde_json::json!({"data": [{
            "id": "radio", "type": "browse",
            "attributes": {},
            "relationships": {}
        }]});
        let p = radio_page(&body);
        assert_eq!(p.title, "Radio");
        assert!(p.sections.iter().all(|s| s.display.as_deref() != Some("316")));
    }
}

/// A local stand-in for Apple's servers: tests start it, and every request this module makes (the catalog calls, the
/// curl ones and the picture downloads) goes to it. A test takes the lock for its whole length.
#[cfg(test)]
pub(crate) mod nettest {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex, MutexGuard};

    static TURN: Mutex<()> = Mutex::new(());

    pub type Handler = dyn Fn(&str, &str) -> (u16, Vec<u8>) + Send + Sync;

    pub struct Net {
        _turn: MutexGuard<'static, ()>,
        pub base: String,
        pub seen: Arc<Mutex<Vec<(String, String)>>>,
        stop: Arc<std::sync::atomic::AtomicBool>,
        dir: std::path::PathBuf,
        signed_in: bool,
    }

    impl Drop for Net {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = std::net::TcpStream::connect(self.base.trim_start_matches("http://"));
            *super::TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()) = None;
            if self.signed_in {
                // SAFETY: tests that read the environment hold the turn.
                unsafe { std::env::remove_var("ADAM_DRM_FILES") };
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// The path of `url` on the local server (a picture URL names Apple's CDN).
    pub fn local(url: &str) -> String {
        let Some(base) = super::TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
            return url.to_owned();
        };
        match url.split_once("://") {
            Some((_, rest)) => format!("{base}{}", rest.find('/').map_or("/", |i| &rest[i..])),
            None => url.to_owned(),
        }
    }

    /// Starts the server; `signed_in` also gives the process an Apple session (a token and a storefront) to read.
    pub fn start(signed_in: bool, h: impl Fn(&str, &str) -> (u16, Vec<u8>) + Send + Sync + 'static) -> Net {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let _ = std::fs::remove_dir_all(super::cache_dir().parent().map(|p| p.to_path_buf()).unwrap_or_default());
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", l.local_addr().expect("addr"));
        let h: Arc<Handler> = Arc::new(h);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (h2, seen2, stop2) = (h, seen.clone(), stop.clone());
        std::thread::spawn(move || {
            for conn in l.incoming() {
                if stop2.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let Ok(mut c) = conn else { continue };
                let (h, seen) = (h2.clone(), seen2.clone());
                std::thread::spawn(move || {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match c.read(&mut chunk) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&buf).into_owned();
                    let mut first = head.lines().next().unwrap_or("").split(' ');
                    let (method, path) = (first.next().unwrap_or("").to_owned(), first.next().unwrap_or("").to_owned());
                    seen.lock().unwrap_or_else(|e| e.into_inner()).push((method.clone(), path.clone()));
                    let (code, body) = h(&method, &path);
                    let _ = write!(
                        c,
                        "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = c.write_all(&body);
                });
            }
        });
        *super::TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()) = Some(base.clone());
        let dir = std::env::temp_dir().join(format!("adam-net-{}-{}", std::process::id(), base.rsplit(':').next().unwrap_or("0")));
        if signed_in {
            std::fs::create_dir_all(&dir).expect("dir");
            std::fs::write(dir.join("MUSIC_TOKEN"), "user-token").expect("token");
            std::fs::write(dir.join("STOREFRONT_ID"), "143441-1,29").expect("sf");
            // SAFETY: tests that read the environment hold the turn.
            unsafe { std::env::set_var("ADAM_DRM_FILES", &dir) };
        }
        Net { _turn: turn, base, seen, stop, dir, signed_in }
    }

    pub fn json(v: &str) -> (u16, Vec<u8>) {
        (200, v.as_bytes().to_vec())
    }
}

#[cfg(test)]
pub(crate) mod net_tests {
    use super::*;
    use nettest::*;

    fn pages(path: &str) -> (u16, Vec<u8>) {
        const BROWSE: &str = include_str!("../../testdata/pages/browse.json");
        const CHARTS: &str = include_str!("../../testdata/pages/charts.json");
        const LANDING: &str = include_str!("../../testdata/pages/landing.json");
        const SEARCH: &str = include_str!("../../testdata/pages/search.json");
        const SUGGEST: &str = include_str!("../../testdata/pages/suggest.json");
        if path.contains("/search/suggestions") {
            json(SUGGEST)
        } else if path.contains("/search") {
            json(SEARCH)
        } else if path.contains("/charts") {
            json(CHARTS)
        } else if path.contains("/groupings") {
            json(BROWSE)
        } else if path.contains("/recommendations") {
            json(LANDING)
        } else if path.ends_with(".jpg") || path.contains("image") {
            (200, vec![0xff, 0xd8, 0xff, 0xd9])
        } else {
            json(r#"{"data":[]}"#)
        }
    }

    fn song(id: &str, name: &str) -> String {
        format!(
            r#"{{"id":"{id}","type":"songs","attributes":{{"name":"{name}","artistName":"Ann","albumName":"Alb","durationInMillis":180000,"trackNumber":1,"isrc":"US1","artwork":{{"url":"https://is1.example/{{w}}x{{h}}.jpg","width":600,"height":600}},"playParams":{{"id":"{id}","kind":"song"}}}}}}"#
        )
    }

    fn lib_song(id: &str) -> String {
        format!(
            r#"{{"id":"{id}","type":"library-songs","attributes":{{"name":"L{id}","artistName":"Ann","albumName":"Alb","durationInMillis":1000,"artwork":{{"url":"https://is1.example/{{w}}x{{h}}.jpg","width":600,"height":600}},"playParams":{{"id":"{id}","kind":"song","catalogId":"123"}}}}}}"#
        )
    }

    fn album(id: &str) -> String {
        format!(
            r#"{{"id":"{id}","type":"albums","attributes":{{"name":"Album {id}","artistName":"Ann","artwork":{{"url":"https://is1.example/{{w}}x{{h}}.jpg","width":600,"height":600}},"trackCount":2,"releaseDate":"2020-01-01","genreNames":["Pop"]}},"relationships":{{"tracks":{{"data":[{},{}]}},"artists":{{"data":[{{"id":"9","type":"artists","attributes":{{"name":"Ann"}}}}]}}}}}}"#,
            song("11", "One"),
            song("12", "Two")
        )
    }

    fn data(items: &[String]) -> (u16, Vec<u8>) {
        json(&format!(r#"{{"data":[{}]}}"#, items.join(",")))
    }

    /// Apple's answers for the paths the pages ask.
    pub(crate) fn rich(m: &str, path: &str) -> (u16, Vec<u8>) {
        let p = path.split('?').next().unwrap_or(path);
        if m == "POST" && p.contains("/next-tracks/") {
            return data(&[song("21", "Next A"), song("22", "Next B")]);
        }
        if p.contains("/music-videos/") {
            return json(&format!(
                r#"{{"data":[{{"id":"5","type":"music-videos","attributes":{{"name":"MV","artistName":"Ann","durationInMillis":200000,"genreNames":["Rock"],"releaseDate":"2019-05-05","isrc":"X","artwork":{{"url":"https://is1.example/{{w}}x{{h}}.jpg","width":1,"height":1}},"playParams":{{"id":"5","kind":"music-video"}}}},"views":{{"more-by-artist":{{"data":[{}]}},"more-in-genre":{{"data":[]}}}}}}]}}"#,
                album("77")
            ));
        }
        if p.ends_with("/stations/ra.live") {
            return json(r#"{"data":[{"id":"ra.live","type":"stations","attributes":{"name":"Live","isLive":true,"playParams":{"id":"ra.live","kind":"radioStation","stationHash":"abc"}}}]}"#);
        }
        if p.contains("/stations/") {
            return json(r#"{"data":[{"id":"ra.1","type":"stations","attributes":{"name":"Station","isLive":false,"playParams":{"id":"ra.1","kind":"radioStation"}}}]}"#);
        }
        if p.ends_with("/syllable-lyrics") {
            return json(r#"{"data":[]}"#);
        }
        if p.ends_with("/lyrics") {
            return json(r#"{"data":[{"attributes":{"ttml":"<tt><body><div><p begin=\"0.0\" end=\"2.0\">Hello</p></div></body></tt>"}}]}"#);
        }
        if p.ends_with("/catalog/us/songs") || p.ends_with("/catalog/us/songs/") {
            return data(&[song("999", "ByIsrc")]);
        }
        if p == "/v1/me/social-profile" {
            return json(r#"{"data":[{"attributes":{"name":" Daksh "}}]}"#);
        }
        if p == "/v1/me/library/playlists" {
            return json(r#"{"data":[{"id":"p.1","type":"library-playlists","attributes":{"name":"Mix"}},{"id":"p.2","type":"library-playlists","attributes":{"name":"NoArt"}},{"id":"p.3","type":"library-playlists"}]}"#);
        }
        if p.ends_with("/tracks") && p.contains("/library/playlists/") {
            return data(&[lib_song("i.1"), song("11", "One")]);
        }
        if p.contains("/library/playlists/") || p.contains("/library/albums/") {
            return json(r#"{"data":[{"id":"p.1","type":"library-playlists","attributes":{"name":"Mix","artwork":{"url":"https://is1.example/{w}x{h}.jpg","width":1,"height":1}}}]}"#);
        }
        if p.starts_with("/v1/me/library/songs") {
            return data(&[lib_song("i.1"), lib_song("i.2")]);
        }
        if p.starts_with("/v1/me/ratings") {
            return json(r#"{"data":[{"id":"i.1","attributes":{"value":1}},{"id":"i.2","attributes":{"value":-1}}]}"#);
        }
        if p.starts_with("/v1/me/library/") {
            return data(&[album("1"), album("2")]);
        }
        if p.contains("/playlists/") {
            return json(&format!(
                r#"{{"data":[{{"id":"pl.x","type":"playlists","attributes":{{"name":"Apple List"}},"relationships":{{"tracks":{{"data":[{}]}}}}}}]}}"#,
                song("11", "One")
            ));
        }
        if p.contains("/albums/") || p.contains("/artists/") {
            return data(&[album("1")]);
        }
        if p.starts_with("/v1/me/history") || p.starts_with("/v1/me/recent") {
            return data(&[album("1"), song("11", "One")]);
        }
        if p.ends_with("/genres") {
            return json(r#"{"data":[{"id":"20","type":"genres","attributes":{"name":"Alternative"}}]}"#);
        }
        if p.contains("/rooms/") {
            return data(&[album("3")]);
        }
        pages(path)
    }

    #[test]
    fn every_page_source_loads_from_the_server() {
        let _n = start(true, |m, p| rich(m, p));
        let sources = [
            Source::Home,
            Source::New,
            Source::Radio,
            Source::Charts,
            Source::Genre("20".into()),
            Source::Genres,
            Source::Landing,
            Source::Search("abba".into()),
            Source::LibrarySearch("abba".into()),
            Source::Room("1".into(), "Room".into()),
            Source::Library("recent"),
            Source::Library("songs"),
            Source::Library("albums"),
            Source::Library("artists"),
            Source::Library("playlists"),
            Source::Library("music-videos"),
            Source::LibraryHome,
            Source::Album("1".into()),
            Source::Artist("1".into()),
            Source::Playlist("pl.x".into(), "P".into()),
            Source::Playlist("p.x".into(), "P".into()),
            Source::Playlist("l.x".into(), "P".into()),
            Source::MusicVideo("5".into(), "V".into()),
            Source::Station("ra.1".into(), "S".into()),
            Source::History,
        ];
        for s in &sources {
            let l = load(s, 3).unwrap_or_else(|e| panic!("{s:?}: {e}"));
            assert!(!l.page.sections.is_empty() || matches!(s, Source::Genres | Source::Room(..) | Source::LibrarySearch(_)), "{s:?} has content");
        }
        let songs = load(&Source::Library("songs"), 1).unwrap();
        assert!(songs.loved.contains("i.1") && !songs.loved.contains("i.2"), "favourites are the rating-1 songs");
        let pl = load(&Source::Library("playlists"), 1).unwrap();
        assert!(pl.page.sections.iter().flat_map(|s| &s.items).all(|i| i.artwork.is_some()), "a playlist with no picture borrows a cover");
        let st = load(&Source::Station("ra.1".into(), String::new()), 1).unwrap();
        assert!(st.page.sections.iter().flat_map(|s| &s.items).count() >= 2);
    }

    #[test]
    fn a_library_list_shows_before_all_of_it_is_read() {
        let _n = start(true, |m, p| rich(m, p));
        let quick = load_first(&Source::Library("songs")).expect("a list").unwrap();
        assert_eq!(quick.page.sections[0].items.len(), 2);
        assert!(quick.loved.is_empty(), "favourites are asked for with the whole page");
        let playlists = load_first(&Source::Library("playlists")).expect("a list").unwrap();
        assert!(playlists.page.sections[0].items.iter().any(|i| i.artwork.is_none()), "no covers are borrowed yet");
        assert!(load_first(&Source::Album("1".into())).is_none(), "other pages load in one go");
    }

    #[test]
    fn a_library_page_is_shown_from_disk_without_asking() {
        let n = start(true, |m, p| rich(m, p));
        let songs = Source::Library("songs");
        assert!(load_saved(&songs).is_none(), "nothing is saved yet");
        load(&songs, 0).unwrap();
        let asked = n.seen.lock().unwrap().len();
        let saved = load_saved(&songs).expect("the page is on disk");
        assert_eq!(saved.page.sections[0].items.len(), 2);
        assert!(saved.loved.contains("i.1"), "with its favourites");
        assert_eq!(n.seen.lock().unwrap().len(), asked, "Apple was not asked");
        assert!(load_saved(&Source::Home).is_none(), "Home is not kept");
    }

    #[test]
    fn a_change_shows_in_what_marks_a_list_or_playlist() {
        let list = |total: u64, id: &str| serde_json::json!({ "meta": { "total": total }, "data": [{ "id": id }] });
        assert_eq!(mark(&list(2, "a")), mark(&list(2, "a")));
        assert_ne!(mark(&list(2, "a")), mark(&list(3, "a")));
        assert_ne!(mark(&list(2, "a")), mark(&list(2, "b")));
        let at = |d: &str| serde_json::json!({ "data": [{ "attributes": { "lastModifiedDate": d } }] });
        assert!(unmodified(&at("2026-01-01"), &at("2026-01-01")));
        assert!(!unmodified(&at("2026-01-01"), &at("2026-02-01")));
        assert!(!unmodified(&serde_json::json!({}), &serde_json::json!({})), "no date says nothing");
    }

    #[test]
    fn a_page_asked_twice_is_served_from_the_cache() {
        let n = start(true, |m, p| rich(m, p));
        load(&Source::Genres, 0).unwrap();
        let first = n.seen.lock().unwrap().len();
        load(&Source::Genres, 0).unwrap();
        assert_eq!(n.seen.lock().unwrap().len(), first, "the second answer comes from disk");
    }

    #[test]
    fn a_signed_out_visitor_gets_public_pages_only() {
        let _n = start(false, |m, p| rich(m, p));
        assert!(load(&Source::Home, 0).is_err(), "Home wants the account");
        assert!(load(&Source::Charts, 0).is_ok());
        assert!(load(&Source::New, 0).is_ok());
        assert!(!signed_in());
        assert!(playlists().is_empty());
        assert!(tokens().is_none() && fetch_account_name().is_none() && stream_station("ra.live").is_none());
        assert!(lyrics("1").is_empty() && !set_loved("1", true));
        assert!(station_more("ra.1").is_err() && amp_get("/v1/x").is_err());
    }

    #[test]
    fn a_failing_server_gives_an_error_or_the_old_copy() {
        let n = start(true, |_, _| (500, b"no".to_vec()));
        assert!(load(&Source::Charts, 0).is_err());
        assert!(load(&Source::Home, 0).is_err());
        drop(n);
        let _n = start(true, |_, _| (200, b"not json".to_vec()));
        assert!(load(&Source::Charts, 0).is_err());
        assert!(amp_get("/v1/x").is_err());
        assert!(suggest("x").is_err());
    }

    #[test]
    fn the_account_calls_read_what_apple_answers() {
        let _n = start(true, |m, p| rich(m, p));
        assert!(signed_in());
        assert_eq!(playlists(), vec![("p.1".into(), "Mix".into()), ("p.2".into(), "NoArt".into())]);
        assert_eq!(fetch_account_name().as_deref(), Some("Daksh"));
        assert_eq!(stream_station("ra.live"), Some(("abc".to_owned(), true)));
        assert_eq!(stream_station("ra.1"), None, "a station that is not live has no hash");
        let l = lyrics("123");
        assert_eq!(l.len(), 1, "the plain lyrics are used when there are no syllables");
        assert!(set_loved("i.1", true) && set_loved("123", false));
        assert!(amp_get("/v1/me/library/albums").is_ok());
        assert!(amp_get("/etc/passwd").is_err() && amp_get("/v1/a b").is_err());
        let more = station_more("ra.1").unwrap();
        assert_eq!(more.len(), 2);
        let (d, u) = tokens().unwrap();
        assert_eq!((d.as_str(), u.as_str()), ("eyJtest", "user-token"));
    }

    #[test]
    fn search_hints_come_with_pictures() {
        let _n = start(false, |m, p| rich(m, p));
        let mut h = suggest("abba").unwrap();
        h.art.extend(suggest_art(&h.top));
        assert!(!h.terms.is_empty() || !h.top.is_empty());
        for it in &h.top {
            if let Some(a) = &it.artwork {
                assert!(h.art.contains_key(&a.url), "a picture for every top hit");
            }
        }
    }

    #[test]
    fn pictures_are_downloaded_once_and_reused() {
        let n = start(false, |m, p| rich(m, p));
        let page = load(&Source::New, 6).unwrap();
        assert!(!page.art.is_empty());
        let after = n.seen.lock().unwrap().len();
        let again = art_for(&page.page, &page.art.keys().cloned().collect(), 4);
        assert_eq!(again.len(), page.art.len());
        let fetched_again = n.seen.lock().unwrap().len() - after;
        assert!(fetched_again < after, "files on disk are not fetched again ({fetched_again} of {after})");
        let f = art_file("https://is1.example/{w}x{h}.jpg").unwrap();
        assert!(f.exists());
        assert!(art_file("https://is1.example/{w}x{h}.jpg").is_some());
    }
}


#[cfg(test)]
mod uploaded_tests {
    use super::*;

    #[test]
    fn the_quality_follows_the_height_asked() {
        let t = serde_json::json!({"1080pHdVideo":"https://h/1080","sd480pVideo":"https://h/720","sdVideo":"https://h/480"});
        assert_eq!(pick_uploaded_url(&t, 1080).as_deref(), Some("https://h/1080"));
        assert_eq!(pick_uploaded_url(&t, 720).as_deref(), Some("https://h/720"));
        assert_eq!(pick_uploaded_url(&t, 360).as_deref(), Some("https://h/480"));
        let only = serde_json::json!({"sdVideo":"https://h/480"});
        assert_eq!(pick_uploaded_url(&only, 1080).as_deref(), Some("https://h/480"), "falls back down the list");
        assert!(pick_uploaded_url(&serde_json::json!({"sdVideo":"http://h/x"}), 720).is_none(), "only https");
        assert!(pick_uploaded_url(&serde_json::json!({}), 720).is_none());
    }
}

#[cfg(test)]
mod paging_tests {
    use serde_json::json;

    #[test]
    fn a_long_playlist_is_read_to_its_end() {
        // Pages of two, asked for side by side; a short one has the offsets after it worked out again.
        let first = json!({ "data": [0, 1], "next": "x" });
        let all = super::rest_of(first, 100, |offset| {
            let at: usize = offset.parse().unwrap();
            let data: Vec<usize> = (at..(at + if at == 4 { 1 } else { 2 }).min(17)).collect();
            Ok(json!({ "data": data, "next": if at + data.len() < 17 { json!("y") } else { json!(null) } }))
        });
        assert_eq!(all["data"], json!((0..17).collect::<Vec<_>>()));
        // A length given by Apple and a limit of ours both end it; a failed page keeps what came before it.
        let first = json!({ "data": [0, 1], "next": "x", "meta": { "total": 40 } });
        let page = |offset: &str| {
            let at: usize = offset.parse().unwrap();
            anyhow::ensure!(at < 8, "down");
            Ok(json!({ "data": [at, at + 1], "next": "y" }))
        };
        assert_eq!(super::rest_of(first.clone(), 100, page)["data"], json!((0..8).collect::<Vec<_>>()));
        assert_eq!(super::rest_of(first, 4, page)["data"], json!([0, 1, 2, 3]));
    }
}

#[cfg(test)]
mod branch_tests;

#[cfg(test)]
#[cfg(unix)]
mod private_tests;

#[cfg(test)]
mod cached_search_tests {
    #[test]
    fn a_songs_moving_cover_is_its_albums() {
        let answer = serde_json::json!({"data":[{"relationships":{"albums":{"data":[{"attributes":{"editorialVideo":
            {"motionDetailSquare":{"video":"https://mvod.itunes.apple.com/a.m3u8"}}}}]}}}]});
        assert_eq!(super::loop_of(&answer).as_deref(), Some("https://mvod.itunes.apple.com/a.m3u8"));
        assert_eq!(super::loop_of(&serde_json::json!({"data":[{}]})), None);
    }

    use super::*;

    #[test]
    fn songs_the_cache_matched_join_apples_results_once() {
        let mut body: Value = serde_json::from_str(r#"{"results":{"library-songs":{"data":[{"id":"i.a"}]}}}"#).unwrap();
        let get = |_: &str, q: &[(&str, &str)], user: bool| -> Result<Value> {
            assert!(user);
            assert_eq!(q[0], ("ids", "i.c,i.b"));
            Ok(serde_json::json!({ "data": [{"id": "i.b"}, {"id": "i.c"}] }))
        };
        add_cached_songs(&mut body, &["i.c".into(), "i.a".into(), "i.b".into()], &get);
        let ids: Vec<_> = body["results"]["library-songs"]["data"].as_array().unwrap().iter().map(|s| s["id"].clone()).collect();
        assert_eq!(ids, ["i.a", "i.c", "i.b"]);
        // Nothing from Apple at all: the cache's songs still appear.
        let mut none = serde_json::json!({ "results": {} });
        add_cached_songs(&mut none, &["i.c".into(), "i.b".into()], &get);
        assert_eq!(none["results"]["library-songs"]["data"].as_array().unwrap().len(), 2);
    }
}
