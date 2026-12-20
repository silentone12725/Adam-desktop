//! Pages for a native client: Home, New, Charts, Search and the user's library and history, as ready-made sections of
//! items (`bad_apple_ampapi::pages`). Each route asks Apple for what the web player asks for and returns the assembled page.

use std::sync::Arc;

use bad_apple_ampapi::StatusError;
use bad_apple_ampapi::pages::{self, Page, SectionKind};
use serde_json::Value;

use super::catalog::{TYPES_FILTER_RE, atoi};
use super::lang;
use super::library::CATALOG_ID_RE;
use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

/// The shelf kinds Home asks Apple for (the ones `bad_apple_ampapi::pages` draws).
const HOME_KINDS: &str = "MusicSuperHeroShelf,MusicNotesHeroShelf,MusicCoverShelf,MusicCardShelf,MusicCircleCoverShelf,\
                          MusicCoverGrid,MusicHorizontalLockupGrid,MusicCircleCoverGrid,MusicNamedBrickShelf";

pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    type Page2 = fn(&Engine, &Request) -> Response;
    let routes: [(&str, Page2); 11] = [
        ("GET /api/v1/pages/home", home),
        ("GET /api/v1/pages/recommendation/{id}", see_all),
        ("GET /api/v1/pages/new", new),
        ("GET /api/v1/pages/charts", charts),
        ("GET /api/v1/pages/genres", genres),
        ("GET /api/v1/pages/search/landing", landing),
        ("GET /api/v1/pages/search/suggestions", suggestions),
        ("GET /api/v1/pages/search", search),
        ("GET /api/v1/pages/library", library_recent),
        ("GET /api/v1/pages/library/{kind}", library_list),
        ("GET /api/v1/pages/history", history),
    ];
    for (pattern, f) in routes {
        let e = e.clone();
        mux.handle(pattern, handler(move |r| f(&e, &r)));
    }
}

// ── helpers ─────────────────────────────────────────────────────────────────

fn no_client() -> Response {
    Response::error(503, "apple client unavailable")
}

/// `Err(response)` with the status a failed Apple request deserves.
fn upstream(err: &anyhow::Error, what: &str) -> Response {
    match err.downcast_ref::<StatusError>() {
        Some(se) if se.status == 401 || se.status == 403 => {
            Response::error(se.status, "apple music rejected the user token")
        }
        Some(se) if se.status == 404 => Response::error(404, &format!("{what} not found")),
        _ => Response::error(502, &format!("{what} fetch failed: {err}")),
    }
}

/// The user's token, or the 401 a signed-out request gets.
#[allow(clippy::result_large_err)]
fn user_token(e: &Engine) -> Result<String, Response> {
    let t = e.music_user_token();
    if t.is_empty() {
        Err(Response::error(401, "no Music-User-Token available; sign in first"))
    } else {
        Ok(t)
    }
}

/// An optional integer query value within `lo..=hi`.
#[allow(clippy::result_large_err)]
fn number(r: &Request, name: &str, lo: i64, hi: i64) -> Result<Option<i64>, Response> {
    let v = r.query(name);
    if v.is_empty() {
        return Ok(None);
    }
    match atoi(&v) {
        Some(n) if (lo..=hi).contains(&n) => Ok(Some(n)),
        _ => Err(Response::error(400, &format!("{name} must be {lo}-{hi}"))),
    }
}

/// Fetches `path` from Apple and decodes it. `user` adds the listener's token.
#[allow(clippy::result_large_err)]
fn fetch(
    e: &Engine,
    r: &Request,
    path: &str,
    query: &[(&str, &str)],
    user: &str,
    what: &str,
) -> Result<Value, Response> {
    let Some(amp) = &e.amp else { return Err(no_client()) };
    let body = amp
        .get_raw(&r.ctx, path, query, &e.token(), user)
        .map_err(|err| upstream(&err, what))?;
    serde_json::from_slice(&body).map_err(|err| Response::error(502, &format!("{what} was not understood: {err}")))
}

fn page_json(p: &Page) -> Response {
    Response::json(200, p)
}

/// The storefront and language every route uses.
#[allow(clippy::result_large_err)]
fn storefront(e: &Engine, r: &Request) -> Result<(String, String), Response> {
    let mut sf = r.query("sf");
    if sf.is_empty() {
        sf = e.storefront();
    }
    if sf.is_empty() {
        sf = "us".to_owned();
    }
    if !CATALOG_ID_RE.is_match(&sf) {
        return Err(Response::error(400, "invalid storefront"));
    }
    Ok((sf, lang(r)))
}

macro_rules! tri {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(resp) => return resp,
        }
    };
}

// ── Home and the search landing ─────────────────────────────────────────────

/// Listen Now: `/v1/me/recommendations?name=listen-now`, with what the web player asks for.
fn home(e: &Engine, r: &Request) -> Response {
    let user = tri!(user_token(e));
    let (_, l) = tri!(storefront(e, r));
    let limit = tri!(number(r, "limit", 1, 50)).unwrap_or(30).to_string();
    let query = [
        ("name", "listen-now"),
        ("platform", "web"),
        ("format[resources]", "map"),
        ("timezone", "+00:00"),
        (
            "types",
            "albums,artists,library-albums,library-playlists,music-videos,playlists,songs,stations",
        ),
        ("l", l.as_str()),
        ("limit", limit.as_str()),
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
    ];
    let body = tri!(fetch(e, r, "/v1/me/recommendations", &query, &user, "home"));
    page_json(&pages::recommendations_page("home", "Home", &body))
}

/// One recommendation in full ("See All").
fn see_all(e: &Engine, r: &Request) -> Response {
    let user = tri!(user_token(e));
    let id = r.param("id").to_owned();
    if !CATALOG_ID_RE.is_match(&id) {
        return Response::error(400, "invalid id");
    }
    let (_, l) = tri!(storefront(e, r));
    let query = [
        ("action", "refresh"),
        ("platform", "web"),
        ("l", l.as_str()),
        ("include[personal-recommendation]", "contents"),
        ("limit[contents]", "100"),
        ("extend", "editorialArtwork,plainEditorialNotes"),
    ];
    let path = format!("/v1/me/recommendations/{id}/view/see-all");
    let body = tri!(fetch(e, r, &path, &query, &user, "recommendation"));
    page_json(&pages::see_all_page(&body))
}

/// The Search tab before anything is typed: the browse categories.
fn landing(e: &Engine, r: &Request) -> Response {
    let (sf, l) = tri!(storefront(e, r));
    let user = e.music_user_token();
    let query = [
        ("name", "search-landing"),
        ("platform", "web"),
        ("l", l.as_str()),
        ("types", "editorial-items,activities,apple-curators"),
    ];
    let path = format!("/v1/recommendations/{sf}");
    let body = tri!(fetch(e, r, &path, &query, &user, "search landing"));
    page_json(&pages::recommendations_page("search.landing", "Search", &body))
}

// ── New and Charts ──────────────────────────────────────────────────────────

/// New (Browse): the `music` editorial grouping.
fn new(e: &Engine, r: &Request) -> Response {
    let (sf, l) = tri!(storefront(e, r));
    let user = e.music_user_token();
    let tabs = if user.is_empty() { "nonsubscriber" } else { "subscriber" };
    let query = [
        ("name", "music"),
        ("platform", "web"),
        ("l", l.as_str()),
        ("tabs", tabs),
        ("extend", "editorialArtwork,plainEditorialNotes"),
        ("art[url]", "f"),
    ];
    let path = format!("/v1/editorial/{sf}/groupings");
    let body = tri!(fetch(e, r, &path, &query, &user, "new"));
    page_json(&pages::browse_page("New", &body))
}

fn charts(e: &Engine, r: &Request) -> Response {
    let (sf, l) = tri!(storefront(e, r));
    let limit = tri!(number(r, "limit", 1, 50)).unwrap_or(25).to_string();
    let mut query = vec![
        ("types", "songs,albums,playlists,music-videos"),
        ("l", l.as_str()),
        ("limit", limit.as_str()),
        ("include[songs]", "albums,artists"),
    ];
    let genre = r.query("genre");
    if !genre.is_empty() {
        if !CATALOG_ID_RE.is_match(&genre) {
            return Response::error(400, "invalid genre");
        }
        query.push(("genre", genre.as_str()));
    }
    let path = format!("/v1/catalog/{sf}/charts");
    let body = tri!(fetch(e, r, &path, &query, "", "charts"));
    page_json(&pages::charts_page("Charts", &body))
}

/// The category tiles: each opens the charts of that genre (`/pages/charts?genre=`).
fn genres(e: &Engine, r: &Request) -> Response {
    let (sf, l) = tri!(storefront(e, r));
    let path = format!("/v1/catalog/{sf}/genres");
    let body = tri!(fetch(e, r, &path, &[("l", l.as_str())], "", "genres"));
    page_json(&pages::genres_page("Genres", &body))
}

// ── Search ──────────────────────────────────────────────────────────────────

/// The term being searched: required, one line, bounded.
#[allow(clippy::result_large_err)]
fn term(r: &Request) -> Result<String, Response> {
    let t = r.query("term");
    let t = t.trim();
    if t.is_empty() || t.chars().count() > 200 || t.chars().any(char::is_control) {
        return Err(Response::error(400, "term must be 1-200 characters"));
    }
    Ok(t.to_owned())
}

fn suggestions(e: &Engine, r: &Request) -> Response {
    let (sf, l) = tri!(storefront(e, r));
    let term = tri!(term(r));
    let query = [
        ("term", term.as_str()),
        ("l", l.as_str()),
        ("kinds", "terms,topResults"),
        ("limit[results:terms]", "5"),
        ("limit[results:topResults]", "10"),
        ("types", "songs,albums,artists,playlists,music-videos"),
    ];
    let path = format!("/v1/catalog/{sf}/search/suggestions");
    let body = tri!(fetch(e, r, &path, &query, &e.music_user_token(), "suggestions"));
    Response::json(200, &pages::suggestions(&body))
}

/// Search results, in the catalog or (`scope=library`) in the user's library.
fn search(e: &Engine, r: &Request) -> Response {
    let (sf, l) = tri!(storefront(e, r));
    let term = tri!(term(r));
    let library = r.query("scope") == "library";
    let types = r.query("types");
    if !types.is_empty() && !TYPES_FILTER_RE.is_match(&types) {
        return Response::error(400, "invalid types filter");
    }
    let limit = tri!(number(r, "limit", 1, 50)).unwrap_or(21).to_string();
    let offset = tri!(number(r, "offset", 0, 10000)).unwrap_or(0).to_string();
    let default_types = if library {
        "library-songs,library-albums,library-artists,library-playlists,library-music-videos"
    } else {
        "songs,albums,artists,playlists,music-videos"
    };
    let types = if types.is_empty() { default_types } else { &types };
    let query = [
        ("term", term.as_str()),
        ("types", types),
        ("l", l.as_str()),
        ("limit", limit.as_str()),
        ("offset", offset.as_str()),
    ];
    let (path, user, kind) = if library {
        (
            "/v1/me/library/search".to_owned(),
            tri!(user_token(e)),
            "search.library",
        )
    } else {
        (
            format!("/v1/catalog/{sf}/search"),
            e.music_user_token(),
            "search.results",
        )
    };
    let body = tri!(fetch(e, r, &path, &query, &user, "search"));
    page_json(&pages::search_page(kind, &term, &body))
}

// ── The user's library and history ──────────────────────────────────────────

/// The Library tab's landing: what was added lately.
fn library_recent(e: &Engine, r: &Request) -> Response {
    let user = tri!(user_token(e));
    let (_, l) = tri!(storefront(e, r));
    let limit = tri!(number(r, "limit", 1, 50)).unwrap_or(25).to_string();
    let query = [
        ("platform", "web"),
        ("l", l.as_str()),
        ("limit", limit.as_str()),
        ("includeOnly", "catalog,artists"),
        ("include[library-albums]", "artists"),
        ("include[library-artists]", "catalog"),
    ];
    let body = tri!(fetch(
        e,
        r,
        "/v1/me/library/recently-added",
        &query,
        &user,
        "recently added"
    ));
    let page = pages::list_page("library.recent", "Recently Added", SectionKind::Grid, &body);
    page_json(&page)
}

/// One library list: albums, artists, songs, playlists or music videos, a page at a time.
fn library_list(e: &Engine, r: &Request) -> Response {
    let user = tri!(user_token(e));
    let (_, l) = tri!(storefront(e, r));
    let (kind, title, shape) = match r.param("kind") {
        "albums" => ("albums", "Albums", SectionKind::Grid),
        "artists" => ("artists", "Artists", SectionKind::Grid),
        "songs" => ("songs", "Songs", SectionKind::List),
        "playlists" => ("playlists", "Playlists", SectionKind::Grid),
        "music-videos" => ("music-videos", "Music Videos", SectionKind::Grid),
        _ => return Response::error(404, "unknown library list"),
    };
    let limit = tri!(number(r, "limit", 1, 100)).unwrap_or(50).to_string();
    let offset = tri!(number(r, "offset", 0, 100_000)).unwrap_or(0).to_string();
    let sort = r.query("sort");
    if !sort.is_empty() && !(sort.len() <= 32 && sort.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) {
        return Response::error(400, "invalid sort");
    }
    let mut query = vec![
        ("platform", "web"),
        ("l", l.as_str()),
        ("limit", limit.as_str()),
        ("offset", offset.as_str()),
        ("include", "catalog"),
        ("meta", "sorts"),
    ];
    if !sort.is_empty() {
        query.push(("sort", sort.as_str()));
    }
    let path = format!("/v1/me/library/{kind}");
    let body = tri!(fetch(e, r, &path, &query, &user, "library"));
    let page = pages::list_page(&format!("library.{kind}"), title, shape, &body);
    page_json(&page)
}

/// Heavy rotation and recently played, as two shelves.
fn history(e: &Engine, r: &Request) -> Response {
    let user = tri!(user_token(e));
    let (_, l) = tri!(storefront(e, r));
    let query = [("l", l.as_str()), ("limit", "10"), ("platform", "web")];
    let mut sections = Vec::new();
    for (id, title, path) in [
        ("heavy-rotation", "Heavy Rotation", "/v1/me/history/heavy-rotation"),
        ("recently-played", "Recently Played", "/v1/me/recent/played"),
    ] {
        let body = tri!(fetch(e, r, path, &query, &user, title));
        sections.extend(pages::history_section(id, title, &body));
    }
    page_json(&pages::stack_page("history", "History", sections))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, test_request};
    use bad_apple_ampapi::Api;
    use bad_apple_core::context::Context;
    use bad_apple_http::{HttpGet, HttpResponse};
    use std::io::Cursor;
    use std::sync::Mutex;

    type Seen = (String, Vec<(String, String)>);

    struct Fake {
        status: u16,
        body: String,
        seen: Mutex<Vec<Seen>>,
    }

    struct Shared(Arc<Fake>);

    impl HttpGet for Shared {
        fn get(&self, _: &Context, url: &str, headers: &[(&str, &str)]) -> anyhow::Result<HttpResponse> {
            let h = headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            self.0.seen.lock().expect("lock").push((url.to_owned(), h));
            Ok(HttpResponse {
                status: self.0.status,
                body: Box::new(Cursor::new(self.0.body.clone().into_bytes())),
            })
        }
    }

    fn fake(status: u16, body: &str) -> Arc<Fake> {
        Arc::new(Fake {
            status,
            body: body.to_owned(),
            seen: Mutex::new(Vec::new()),
        })
    }

    fn app(f: &Arc<Fake>, user_token: bool) -> App {
        let mut e = Engine::bare(20025);
        let mut api = Api::new(Arc::new(Shared(f.clone())));
        api.amp_base_url = "http://apple.test".into();
        e.amp = Some(Arc::new(api));
        let e = Arc::new(e);
        e.set_token("dev-token");
        if user_token {
            e.set_music_user_token("user-token");
        }
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        a
    }

    fn get(a: &App, target: &str) -> Response {
        let (p, q) = target.split_once('?').unwrap_or((target, ""));
        let mut r = test_request("GET", p, "127.0.0.1:20025");
        r.raw_query = q.to_owned();
        a.handle(r)
    }

    fn json(r: &Response) -> Value {
        serde_json::from_slice(r.bytes()).expect("json body")
    }

    fn fixture(name: &str) -> String {
        let path = format!("{}/../../testdata/pages/{name}.json", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(path).expect("fixture")
    }

    #[test]
    fn search_asks_apple_for_the_term_and_answers_with_sections() {
        let f = fake(200, &fixture("search"));
        let r = get(&app(&f, false), "/api/v1/pages/search?term=khat&limit=4");
        assert_eq!(r.status, 200);
        let page = json(&r);
        assert_eq!(page["kind"], "search.results");
        assert_eq!(page["sections"][0]["id"], "songs");
        let seen = f.seen.lock().expect("lock");
        let (url, headers) = &seen[0];
        assert!(url.starts_with("http://apple.test/v1/catalog/us/search?"), "{url}");
        assert!(url.contains("term=khat") && url.contains("limit=4"), "{url}");
        assert!(!headers.iter().any(|(k, _)| k == "Music-User-Token"));
    }

    #[test]
    fn library_search_needs_the_user_and_sends_the_token() {
        let f = fake(200, r#"{"results":{}}"#);
        assert_eq!(
            get(&app(&f, false), "/api/v1/pages/search?term=x&scope=library").status,
            401
        );
        assert!(f.seen.lock().expect("lock").is_empty());
        let r = get(&app(&f, true), "/api/v1/pages/search?term=x&scope=library");
        assert_eq!(r.status, 200);
        let seen = f.seen.lock().expect("lock");
        assert!(seen[0].0.starts_with("http://apple.test/v1/me/library/search?"));
        assert!(
            seen[0]
                .1
                .iter()
                .any(|(k, v)| k == "Music-User-Token" && v == "user-token")
        );
    }

    #[test]
    fn home_asks_for_listen_now_and_needs_the_user() {
        let f = fake(200, r#"{"data":[]}"#);
        assert_eq!(get(&app(&f, false), "/api/v1/pages/home").status, 401);
        assert_eq!(get(&app(&f, true), "/api/v1/pages/home").status, 200);
        let url = f.seen.lock().expect("lock")[0].0.clone();
        assert!(url.starts_with("http://apple.test/v1/me/recommendations?"), "{url}");
        assert!(url.contains("name=listen-now"), "{url}");
    }

    #[test]
    fn new_picks_the_tab_by_whether_someone_is_signed_in() {
        for (user, tabs) in [(false, "nonsubscriber"), (true, "subscriber")] {
            let f = fake(200, &fixture("browse"));
            let r = get(&app(&f, user), "/api/v1/pages/new");
            assert_eq!(r.status, 200);
            assert_eq!(json(&r)["kind"], "new");
            let url = f.seen.lock().expect("lock")[0].0.clone();
            assert!(url.starts_with("http://apple.test/v1/editorial/us/groupings?"), "{url}");
            assert!(url.contains(&format!("tabs={tabs}")), "{url}");
        }
    }

    #[test]
    fn the_landing_and_charts_and_suggestions_are_public() {
        for (route, fx, kind) in [
            ("/api/v1/pages/search/landing", "landing", Some("search.landing")),
            ("/api/v1/pages/charts", "charts", Some("charts")),
            ("/api/v1/pages/search/suggestions?term=kh", "suggest", None),
        ] {
            let f = fake(200, &fixture(fx));
            let r = get(&app(&f, false), route);
            assert_eq!(r.status, 200, "{route}");
            if let Some(kind) = kind {
                assert_eq!(json(&r)["kind"], kind);
            } else {
                assert!(json(&r)["terms"].as_array().is_some_and(|t| !t.is_empty()));
            }
        }
    }

    #[test]
    fn the_library_lists_pass_paging_and_refuse_nonsense() {
        let f = fake(200, r#"{"data":[],"meta":{"total":0}}"#);
        let a = app(&f, true);
        assert_eq!(
            get(&a, "/api/v1/pages/library/albums?limit=10&offset=20&sort=-dateAdded").status,
            200
        );
        let url = f.seen.lock().expect("lock")[0].0.clone();
        assert!(url.starts_with("http://apple.test/v1/me/library/albums?"), "{url}");
        assert!(
            url.contains("limit=10") && url.contains("offset=20") && url.contains("sort=-dateAdded"),
            "{url}"
        );
        for bad in [
            "/api/v1/pages/library/bogus",
            "/api/v1/pages/library/albums?limit=0",
            "/api/v1/pages/library/albums?offset=-1",
            "/api/v1/pages/library/albums?sort=a%26b",
        ] {
            assert!(matches!(get(&a, bad).status, 400 | 404), "{bad}");
        }
        assert_eq!(f.seen.lock().expect("lock").len(), 1, "nothing invalid reaches Apple");
    }

    #[test]
    fn a_search_term_is_required_and_bounded() {
        let f = fake(200, "{}");
        let a = app(&f, true);
        for bad in [
            "/api/v1/pages/search",
            "/api/v1/pages/search?term=%20",
            "/api/v1/pages/search?term=x&types=../x",
            "/api/v1/pages/search/suggestions",
        ] {
            assert_eq!(get(&a, bad).status, 400, "{bad}");
        }
        let long = "a".repeat(201);
        assert_eq!(get(&a, &format!("/api/v1/pages/search?term={long}")).status, 400);
        assert!(f.seen.lock().expect("lock").is_empty());
    }

    #[test]
    fn history_stacks_both_feeds_and_upstream_errors_map() {
        let body = r#"{"data":[{"id":"1","type":"albums","attributes":{"name":"A"}}]}"#;
        let f = fake(200, body);
        let r = get(&app(&f, true), "/api/v1/pages/history");
        assert_eq!(r.status, 200);
        let page = json(&r);
        assert_eq!(page["sections"].as_array().map(Vec::len), Some(2));
        assert_eq!(page["sections"][1]["title"], "Recently Played");
        for (upstream, want) in [(401, 401), (404, 404), (500, 502)] {
            let f = fake(upstream, "{}");
            assert_eq!(get(&app(&f, true), "/api/v1/pages/history").status, want, "{upstream}");
        }
    }
}
