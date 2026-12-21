//! Fetching a page and its pictures, off the UI thread.

use std::collections::HashMap;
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
const LANG: &str = "en-US";
/// The size a card's picture is fetched at (the display size is 160 px, so this is sharp at 2x).

/// What to show.
#[derive(Clone, PartialEq)]
pub enum Source {
    Home,
    New,
    Charts,
    /// The charts of one genre.
    Genre(String),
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
    /// A catalog artist's page.
    Artist(String),
    /// One of the user's library playlists: its id and name.
    Playlist(String, String),
    /// A radio station: its id and name. Its tracks are the next ones Apple queues for it.
    Station(String, String),
}

impl Source {
    pub fn from_args(args: &[String]) -> Source {
        match args.first().map(String::as_str) {
            Some("home") => Source::Home,
            Some("charts") => Source::Charts,
            Some("genres") => Source::Genres,
            Some("landing") => Source::Landing,
            Some("history") => Source::History,
            Some("library-home") => Source::LibraryHome,
            Some("playlist") => Source::Playlist(args.get(1).cloned().unwrap_or_default(), String::new()),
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
            _ => Source::Home,
        }
    }

    pub fn needs_user(&self) -> bool {
        matches!(
            self,
            Source::Home
                | Source::LibraryHome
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

fn session() -> Option<Session> {
    let mut dirs = vec![
        std::env::var_os("ADAM_DRM_FILES").map(PathBuf::from),
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/adam/drm/files")),
    ];
    // A checkout keeps its development session in `<repo>/drm/files`: look from the binary and the working
    // directory upward, so `cargo run` finds it without setting anything.
    let starts = [std::env::current_exe().ok(), std::env::current_dir().ok()];
    for start in starts.into_iter().flatten() {
        dirs.extend(start.ancestors().map(|a| Some(a.join("drm/files"))));
    }
    let dir = dirs.into_iter().flatten().find(|d| d.join("MUSIC_TOKEN").is_file())?;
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
    pub page: Page,
    pub art: HashMap<String, PathBuf>,
    /// Library song ids the user has favourited (only filled for the Songs page).
    pub loved: std::collections::HashSet<String>,
}

/// Apple's developer token, scraped from the web player once (two page loads, one of them a large script) and then
/// kept for the process and for six hours on disk. Without this every request paid for the scrape.
fn dev_token(api: &Api, ctx: &Context) -> String {
    static TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TOKEN
        .get_or_init(|| {
            let file = cache_dir().join("dev-token");
            let fresh = std::fs::metadata(&file)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age < Duration::from_secs(6 * 3600));
            if fresh {
                if let Ok(t) = std::fs::read_to_string(&file) {
                    if t.starts_with("eyJ") {
                        return t.trim().to_owned();
                    }
                }
            }
            match api.get_token(ctx) {
                Ok(t) => {
                    let _ = std::fs::create_dir_all(cache_dir());
                    let _ = std::fs::write(&file, &t);
                    t
                }
                Err(_) => String::new(),
            }
        })
        .clone()
}

/// Sections whose pictures are fetched before the page is first shown; the rest follow in the background.
pub const EAGER_SECTIONS: usize = 3;

/// Fetches a page. Only its first `eager` sections wait for their pictures (see `more_art` for the rest).
pub fn load(source: &Source, eager: usize) -> Result<Loaded> {
    let api = Api::default();
    let ctx = Context::background();
    let user = session();
    if source.needs_user() && user.is_none() {
        anyhow::bail!("Not signed in: no Apple Music session was found in ~/.config/adam/drm/files");
    }
    let (mut_, sf) = match &user {
        Some(u) => (u.token.as_str(), country(&u.storefront).to_owned()),
        None => ("", SF.to_owned()),
    };
    let dev = dev_token(&api, &ctx);
    let get = |path: &str, query: &[(&str, &str)], with_user: bool| -> Result<Value> {
        let user_tok = if with_user { mut_ } else { "" };
        let file = page_file(path, query, user_tok);
        if let Some(v) = read_cached(&file, PAGE_FRESH) {
            return Ok(v);
        }
        match api.get_raw(&ctx, path, query, &dev, user_tok) {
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
        Source::Home => pages::recommendations_page(
            "home",
            "Home",
            &get(
                "/v1/me/recommendations",
                &[
                    ("name", "listen-now"),
                    ("platform", "web"),
                    ("format[resources]", "map"),
                    ("timezone", "+00:00"),
                    (
                        "types",
                        "albums,artists,library-albums,library-playlists,music-videos,playlists,songs,stations",
                    ),
                    ("l", LANG),
                    ("limit", "30"),
                    ("with", "library"),
                    ("include[personal-recommendation]", "primary-content"),
                    ("include[albums]", "artists"),
                    ("include[library-playlists]", "catalog"),
                    ("include[stations]", "radio-show"),
                    (
                        "extend",
                        "plainEditorialNotes,plainEditorialCard,editorialVideo,editorialArtwork",
                    ),
                    ("displayFilter[kind]", HOME_KINDS),
                ],
                true,
            )?,
        ),
        Source::New => pages::browse_page(
            "New",
            &get(
                &format!("/v1/editorial/{sf}/groupings"),
                &[
                    ("name", "music"),
                    ("platform", "web"),
                    ("l", LANG),
                    ("tabs", if user.is_some() { "subscriber" } else { "nonsubscriber" }),
                    ("extend", "editorialArtwork,editorialVideo,plainEditorialNotes"),
                ],
                user.is_some(),
            )?,
        ),
        Source::Charts | Source::Genre(_) => {
            let mut q = vec![
                ("types", "songs,albums,playlists,music-videos"),
                ("l", LANG),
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
            &get(&format!("/v1/catalog/{sf}/genres"), &[("l", LANG)], false)?,
        ),
        Source::Landing => pages::recommendations_page(
            "search.landing",
            "Browse",
            &get(
                &format!("/v1/recommendations/{sf}"),
                &[
                    ("name", "search-landing"),
                    ("platform", "web"),
                    ("l", LANG),
                    ("types", "editorial-items,activities,apple-curators"),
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
                    ("l", LANG),
                    ("limit", "21"),
                ],
                false,
            )?,
        ),
        Source::LibrarySearch(term) => pages::search_page(
            "search.library",
            term,
            &get(
                "/v1/me/library/search",
                &[
                    ("term", term),
                    (
                        "types",
                        "library-songs,library-albums,library-artists,library-playlists,library-music-videos",
                    ),
                    ("l", LANG),
                    ("limit", "21"),
                ],
                true,
            )?,
        ),
        Source::Library("recent") => pages::list_page(
            "library.recent",
            "Recently Added",
            SectionKind::Grid,
            &get(
                "/v1/me/library/recently-added",
                &[
                    ("platform", "web"),
                    ("l", LANG),
                    ("limit", "25"),
                    ("includeOnly", "catalog,artists"),
                    ("include[library-albums]", "artists"),
                    ("include[library-artists]", "catalog"),
                ],
                true,
            )?,
        ),
        Source::Album(id) | Source::Artist(id) => {
            anyhow::ensure!(
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_digit() || b == b'.' || b == b'l' || b.is_ascii_alphanumeric()),
                "bad id"
            );
            if matches!(source, Source::Album(_)) {
                pages::album_page(&get(
                    &format!("/v1/catalog/{sf}/albums/{id}"),
                    &[("include", "tracks,artists"), ("l", LANG), ("extend", "editorialNotes")],
                    false,
                )?)
            } else {
                pages::artist_page(&get(
                    &format!("/v1/catalog/{sf}/artists/{id}"),
                    &[
                        ("views", "top-songs,latest-release,full-albums,singles,featured-albums"),
                        ("l", LANG),
                        ("limit[artists:top-songs]", "10"),
                    ],
                    false,
                )?)
            }
        }
        Source::LibraryHome => {
            let mut sections = Vec::new();
            for (kind, title, shape) in [
                ("recently-added", "Recently Added", SectionKind::Grid),
                ("playlists", "Playlists", SectionKind::Grid),
                ("songs", "Songs", SectionKind::List),
                ("albums", "Albums", SectionKind::Grid),
                ("artists", "Artists", SectionKind::Grid),
            ] {
                let q: &[(&str, &str)] = &[
                    ("platform", "web"),
                    ("l", LANG),
                    ("limit", "12"),
                    ("include", "catalog"),
                ];
                let page = pages::list_page(
                    &format!("library.{kind}"),
                    title,
                    shape,
                    &get(&format!("/v1/me/library/{kind}"), q, true)?,
                );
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
            let mut page = pages::list_page(
                &format!("library.{kind}"),
                title,
                shape,
                &get(
                    &format!("/v1/me/library/{kind}"),
                    &[
                        ("platform", "web"),
                        ("l", LANG),
                        ("limit", "100"),
                        ("include", "catalog"),
                        ("meta", "sorts"),
                    ],
                    true,
                )?,
            );
            if *kind == "playlists" {
                // Playlists Apple sends no picture for: the web player draws the first track's cover instead.
                for s in &mut page.sections {
                    for it in s.items.iter_mut().filter(|i| i.artwork.is_none()) {
                        let Ok(body) = get(
                            &format!("/v1/me/library/playlists/{}/tracks", it.id),
                            &[("limit", "1"), ("l", LANG)],
                            true,
                        ) else {
                            continue;
                        };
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
                    ("l", LANG),
                    ("limit", "100"),
                    ("include", "catalog"),
                ];
                pages::playlist_page(
                    &get(&format!("/v1/me/library/albums/{id}"), &[("l", LANG)], true)?,
                    &get(&format!("/v1/me/library/albums/{id}/tracks"), &q, true)?,
                )
            } else if id.starts_with("pl.") {
                // Apple's own (catalog) playlist: one answer holds the playlist and its tracks.
                let body = get(
                    &format!("/v1/catalog/{sf}/playlists/{id}"),
                    &[
                        ("include", "tracks"),
                        ("l", LANG),
                        ("extend", "plainEditorialNotes,editorialArtwork,editorialVideo"),
                    ],
                    false,
                )?;
                let tracks = body["data"][0]["relationships"]["tracks"].clone();
                pages::playlist_page(&body, &tracks)
            } else {
                let q = [
                    ("platform", "web"),
                    ("l", LANG),
                    ("limit", "100"),
                    ("include", "catalog"),
                ];
                pages::playlist_page(
                    &get(&format!("/v1/me/library/playlists/{id}"), &[("l", LANG)], true)?,
                    &get(&format!("/v1/me/library/playlists/{id}/tracks"), &q, true)?,
                )
            }
        }
        Source::Station(id, _) => {
            anyhow::ensure!(
                id.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')),
                "bad station id"
            );
            let head = get(&format!("/v1/catalog/{sf}/stations/{id}"), &[("l", LANG)], false)?;
            // The songs Apple queues next change on every ask, so this is never cached.
            let next = post_json(
                &dev,
                mut_,
                &format!("/v1/me/stations/next-tracks/{id}?limit=10&l={LANG}"),
            )?;
            pages::playlist_page(&head, &next)
        }
        Source::History => {
            let q = [("l", LANG), ("limit", "10"), ("platform", "web")];
            let mut sections = Vec::new();
            for (id, title, path) in [
                ("heavy-rotation", "Heavy Rotation", "/v1/me/history/heavy-rotation"),
                ("recently-played", "Recently Played", "/v1/me/recent/played"),
            ] {
                sections.extend(pages::history_section(id, title, &get(path, &q, true)?));
            }
            pages::stack_page("history", "History", sections)
        }
    };
    let art = fetch_art(&page, 0, eager);
    let loved = if matches!(source, Source::Library("songs")) {
        loved_ids(&api, &ctx, &dev, mut_, &page)
    } else {
        Default::default()
    };
    Ok(Loaded { page, art, loved })
}

/// Which of the page's library songs are favourites (a rating of 1). Empty on any failure.
fn loved_ids(api: &Api, ctx: &Context, dev: &str, user: &str, page: &Page) -> std::collections::HashSet<String> {
    let ids: Vec<&str> = page
        .sections
        .first()
        .map(|s| s.items.iter().take(100).map(|i| i.id.as_str()).collect())
        .unwrap_or_default();
    if ids.is_empty() || user.is_empty() {
        return Default::default();
    }
    let joined = ids.join(",");
    let Ok(body) = api.get_raw(ctx, "/v1/me/ratings/library-songs", &[("ids", joined.as_str())], dev, user) else {
        return Default::default();
    };
    let Ok(v) = serde_json::from_slice::<Value>(&body) else {
        return Default::default();
    };
    v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["attributes"]["value"].as_i64() == Some(1))
        .filter_map(|r| r["id"].as_str().map(str::to_owned))
        .collect()
}

/// Favourites or un-favourites a library song (a rating of 1, or none). True when Apple accepted it.
pub fn set_loved(id: &str, loved: bool) -> bool {
    let Some((dev, user)) = tokens() else { return false };
    let mut c = std::process::Command::new("curl");
    c.args(["-sf", "--max-time", "20", "-X", if loved { "PUT" } else { "DELETE" }, "-H"])
        .arg(format!("Authorization: Bearer {dev}"))
        .arg("-H")
        .arg(format!("Music-User-Token: {user}"))
        .args(["-H", "Origin: https://music.apple.com", "-H", "Content-Type: application/json"]);
    if loved {
        c.args(["-d", r#"{"type":"rating","attributes":{"value":1}}"#]);
    }
    let kind = if id.starts_with("i.") { "library-songs" } else { "songs" };
    c.arg(format!("https://amp-api.music.apple.com/v1/me/ratings/{kind}/{id}"));
    c.output().map(|o| o.status.success()).unwrap_or(false)
}

/// The pictures of `count` sections from `start`, downloaded (or found on disk) for lazy loading.
pub fn more_art(page: &Page, start: usize, count: usize) -> HashMap<String, PathBuf> {
    fetch_art(page, start, count)
}

/// An answer younger than this is served without asking Apple.
const PAGE_FRESH: Duration = Duration::from_secs(10 * 60);
/// An answer this old is still used when Apple cannot be reached.
const PAGE_STALE: Duration = Duration::from_secs(7 * 24 * 3600);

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
    let tmp = file.with_extension("part");
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(tmp, file);
    }
}

/// Deletes cached pictures and answers nobody has needed for a month (once per run).
fn prune_caches() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let month = Duration::from_secs(30 * 24 * 3600);
        for dir in [cache_dir(), cache_dir().with_file_name("pages")] {
            let Ok(rd) = std::fs::read_dir(dir) else { continue };
            for e in rd.flatten() {
                let old = e.metadata().is_ok_and(|m| {
                    m.is_file()
                        && m.modified()
                            .ok()
                            .and_then(|t| t.elapsed().ok())
                            .is_some_and(|a| a > month)
                });
                if old {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    });
}

const HOME_KINDS: &str = "MusicSuperHeroShelf,MusicNotesHeroShelf,MusicCoverShelf,MusicCardShelf,MusicCircleCoverShelf,MusicCoverGrid,MusicHorizontalLockupGrid,MusicCircleCoverGrid,MusicNamedBrickShelf";

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("adam-native").join("art")
}

/// Picture sizes by how the page draws them (the URL's `{w}x{h}` crops to that shape).
const SQUARE: &str = "320x320";
const LANDSCAPE: &str = "480x270";
const FEATURE: &str = "950x546";
const PORTRAIT: &str = "480x640";

fn art_url(template: &str, size: &str) -> String {
    template.replace("{w}x{h}", size).replace("{f}", "jpg")
}

/// Downloads the pictures the page draws (in parallel, once each) and returns the file of each, by item picture URL.
/// Each is fetched in the shape its card is drawn in: landscape for videos, wide for feature cards, portrait for
/// "Top Picks" cards, square for everything else.
fn fetch_art(page: &Page, start: usize, count: usize) -> HashMap<String, PathBuf> {
    prune_caches();
    let dir = cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut wanted: Vec<(String, &'static str)> = Vec::new();
    let mut want = |url: &str, size: &'static str| {
        if !wanted.iter().any(|(u, _)| u == url) {
            wanted.push((url.to_owned(), size));
        }
    };
    for s in page.sections.iter().skip(start).take(count) {
        for i in s.items.iter().take(100) {
            let own = match i.kind.as_str() {
                "music-videos" | "library-music-videos" | "uploaded-videos" => LANDSCAPE,
                "editorial-elements" => FEATURE,
                _ => SQUARE,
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
                Some("MusicSuperHeroShelf") | Some("316") => {
                    if let Some(a) = &i.hero_artwork {
                        want(&a.url, FEATURE);
                    }
                }
                _ => {}
            }
        }
    }
    let client: Arc<dyn HttpGet> = Arc::new(Client::new(Duration::from_secs(20)));
    let out = std::sync::Mutex::new(HashMap::new());
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..16 {
            s.spawn(|| {
                let ctx = Context::background();
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((template, size)) = wanted.get(i) else { return };
                    let mut h = DefaultHasher::new();
                    (template, size).hash(&mut h);
                    let file = dir.join(format!("{:016x}.jpg", h.finish()));
                    // A failed download is retried: a burst of parallel requests is sometimes refused once.
                    if !file.exists() {
                        let url = art_url(template, size);
                        let mut ok = false;
                        for n in 0..3u64 {
                            if download(&*client, &ctx, &url, &file).is_ok() {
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

fn download(client: &dyn HttpGet, ctx: &Context, url: &str, file: &std::path::Path) -> Result<()> {
    use std::io::Read;
    let resp = client.get(ctx, url, &[("User-Agent", bad_apple_ampapi::USER_AGENT)])?;
    anyhow::ensure!(resp.status == 200, "status {}", resp.status);
    let mut bytes = Vec::new();
    resp.body.take(8 << 20).read_to_end(&mut bytes)?;
    let tmp = file.with_extension("part");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, file)?;
    Ok(())
}

/// The names of the user's library playlists (id, name), for the sidebar. Empty when signed out or on any failure.
pub fn playlists() -> Vec<(String, String)> {
    let Some(user) = session() else { return Vec::new() };
    let api = Api::default();
    let ctx = Context::background();
    let dev = dev_token(&api, &ctx);
    let Ok(body) = api.get_raw(
        &ctx,
        "/v1/me/library/playlists",
        &[("limit", "100"), ("l", LANG), ("platform", "web")],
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

/// The name shown for the account chip.
pub fn account_name() -> String {
    let user = std::env::var("USER").unwrap_or_default();
    let mut c = user.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_else(|| "Account".into())
}

/// Frames of an animated portrait card: Apple's whole loop (up to 26 s, which they are made to repeat), cut by ffmpeg into small pictures and
/// cached on disk. `None` when ffmpeg is missing or the loop cannot be fetched (the card then stays a still).
pub fn motion_frames(url: &str, square: bool) -> Option<Vec<PathBuf>> {
    // Only Apple's video host is handed to ffmpeg.
    if !url.starts_with("https://mvod.itunes.apple.com/") {
        return None;
    }
    let mut h = DefaultHasher::new();
    (url, if square { "square" } else { "full-loop" }).hash(&mut h);
    let dir = cache_dir().join("motion").join(format!("{:016x}", h.finish()));
    let list = |dir: &std::path::Path| -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|d| {
                d.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "jpg"))
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    };
    let cached = list(&dir);
    if cached.len() >= 10 {
        return Some(cached);
    }
    std::fs::create_dir_all(&dir).ok()?;
    let out = dir.join("%03d.jpg");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-loglevel",
            "quiet",
            "-err_detect",
            "ignore_err",
            "-t",
            "26",
            "-i",
            url,
            "-an",
            "-vf",
        ])
        .arg(if square {
            "fps=10,scale=320:320:force_original_aspect_ratio=increase,crop=320:320"
        } else {
            "fps=10,scale=300:400:force_original_aspect_ratio=increase,crop=300:400"
        })
        .args(["-q:v", "6"])
        .arg(&out)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        // Apple's loops have a few damaged packets at segment joins; ffmpeg skips them and says so on stderr.
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    let frames = list(&dir);
    (status.success() && frames.len() >= 10).then_some(frames)
}

/// The country code of the listener's storefront, for the engine's playback requests.
pub fn storefront() -> String {
    session()
        .map(|s| country(&s.storefront).to_owned())
        .unwrap_or_else(|| SF.to_owned())
}

/// The developer token and the Music-User-Token, for the engine's playback requests.
/// A POST with an empty JSON body to Apple's Music API (the radio routes only answer to POST).
fn post_json(dev: &str, user: &str, path: &str) -> Result<Value> {
    let out = std::process::Command::new("curl")
        .args(["-sf", "--max-time", "20", "-X", "POST", "-H"])
        .arg(format!("Authorization: Bearer {dev}"))
        .arg("-H")
        .arg(format!("Music-User-Token: {user}"))
        .args([
            "-H",
            "Origin: https://music.apple.com",
            "-H",
            "Content-Type: application/json",
            "-d",
            "{}",
        ])
        .arg(format!("https://amp-api.music.apple.com{path}"))
        .output()
        .context("could not run curl")?;
    anyhow::ensure!(out.status.success(), "Apple did not answer the station request");
    serde_json::from_slice(&out.stdout).context("Apple's answer was not JSON")
}

pub fn tokens() -> Option<(String, String)> {
    let user = session()?;
    let dev = dev_token(&Api::default(), &Context::background());
    (!dev.is_empty()).then_some((dev, user.token))
}

/// The synced lyrics of a catalog song as (start in ms, line); unsynced lyrics come with start -1. Empty when there are none.
pub fn lyrics(id: &str) -> Vec<(i64, String)> {
    let Some((dev, user)) = tokens() else { return Vec::new() };
    let path = format!("/v1/catalog/{}/songs/{id}/lyrics", storefront());
    let Ok(body) = Api::default().get_raw(&Context::background(), &path, &[], &dev, &user) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_slice::<Value>(&body) else { return Vec::new() };
    v["data"][0]["attributes"]["ttml"].as_str().map(parse_ttml).unwrap_or_default()
}

/// "1:02.500", "12.5" or "1:02:03.0" in ms.
fn ttml_time(t: &str) -> Option<i64> {
    let mut secs = 0.0_f64;
    for part in t.trim_end_matches('s').split(':') {
        secs = secs * 60. + part.parse::<f64>().ok()?;
    }
    Some((secs * 1000.) as i64)
}

fn parse_ttml(x: &str) -> Vec<(i64, String)> {
    let mut out = Vec::new();
    for chunk in x.split("<p ").skip(1) {
        let Some((attrs, rest)) = chunk.split_once('>') else { continue };
        let body = rest.split("</p>").next().unwrap_or("");
        let start = attrs
            .split("begin=\"")
            .nth(1)
            .and_then(|a| a.split('"').next())
            .and_then(ttml_time)
            .unwrap_or(-1);
        let mut text = String::new();
        let mut in_tag = false;
        for c in body.chars() {
            match c {
                '<' => in_tag = true,
                '>' => in_tag = false,
                _ if !in_tag => text.push(c),
                _ => {}
            }
        }
        let text = text
            .replace("&amp;", "&")
            .replace("&apos;", "'")
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">");
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            out.push((start, text));
        }
    }
    out
}
