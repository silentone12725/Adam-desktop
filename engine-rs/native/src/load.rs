//! Fetching a page and its pictures, off the UI thread.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use bad_apple_ampapi::Api;
use bad_apple_ampapi::pages::{self, Page, SectionKind};
use bad_apple_core::context::Context;
use bad_apple_http::{Client, HttpGet};
use serde_json::Value;

const SF: &str = "us";
const LANG: &str = "en-US";
/// The size a card's picture is fetched at (the display size is 160 px, so this is sharp at 2x).
const ART: &str = "320x320";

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
            _ => Source::New,
        }
    }

    pub fn needs_user(&self) -> bool {
        matches!(
            self,
            Source::Home | Source::LibraryHome | Source::Library(_) | Source::History | Source::Playlist(..)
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
    ("music-videos", "Videos"),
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

/// The first number of a storefront id such as `143441-1,29` is not a country; the engine maps it. Only a plain
/// two-letter id is used here.
fn country(sf: &str) -> &str {
    if sf.len() == 2 && sf.bytes().all(|b| b.is_ascii_alphabetic()) {
        sf
    } else {
        SF
    }
}

pub struct Loaded {
    pub page: Page,
    pub art: HashMap<String, PathBuf>,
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

pub fn load(source: &Source) -> Result<Loaded> {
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
        let body = api.get_raw(&ctx, path, query, &dev, if with_user { mut_ } else { "" })?;
        serde_json::from_slice(&body).context("Apple's answer was not JSON")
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
                    ("extend", "editorialArtwork,plainEditorialNotes"),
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
            pages::list_page(
                &format!("library.{kind}"),
                title,
                shape,
                &get(
                    &format!("/v1/me/library/{kind}"),
                    &[
                        ("platform", "web"),
                        ("l", LANG),
                        ("limit", "50"),
                        ("include", "catalog"),
                        ("meta", "sorts"),
                    ],
                    true,
                )?,
            )
        }
        Source::Playlist(id, _) => {
            anyhow::ensure!(
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')),
                "bad playlist id"
            );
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
    let art = fetch_art(&page);
    Ok(Loaded { page, art })
}

const HOME_KINDS: &str = "MusicSuperHeroShelf,MusicNotesHeroShelf,MusicCoverShelf,MusicCardShelf,MusicCircleCoverShelf,MusicCoverGrid,MusicHorizontalLockupGrid,MusicCircleCoverGrid,MusicNamedBrickShelf";

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("adam-native").join("art")
}

/// The URL of a picture at the size cards use.
fn art_url(template: &str) -> String {
    template.replace("{w}x{h}", ART).replace("{f}", "jpg")
}

/// Downloads the pictures the page draws (in parallel, once each) and returns the file of each, by item picture URL.
fn fetch_art(page: &Page) -> HashMap<String, PathBuf> {
    let dir = cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut wanted: Vec<String> = Vec::new();
    for s in &page.sections {
        for i in s.items.iter().take(24) {
            for a in [i.artwork.as_ref(), i.hero_artwork.as_ref()].into_iter().flatten() {
                if !wanted.contains(&a.url) {
                    wanted.push(a.url.clone());
                }
            }
        }
    }
    let client: Arc<dyn HttpGet> = Arc::new(Client::new(Duration::from_secs(20)));
    let out = std::sync::Mutex::new(HashMap::new());
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                let ctx = Context::background();
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(template) = wanted.get(i) else { return };
                    let mut h = DefaultHasher::new();
                    template.hash(&mut h);
                    let file = dir.join(format!("{:016x}.jpg", h.finish()));
                    if !file.exists() && download(&*client, &ctx, &art_url(template), &file).is_err() {
                        continue;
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
