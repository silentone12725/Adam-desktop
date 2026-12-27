//! `handlers_library.go`: the local library metadata cache endpoints.

use std::sync::{Arc, LazyLock};

use bad_apple_library::{IngestPayload, PlaylistTrack, fetch_playlist_tracks_once};
use regex::Regex;
use serde::Deserialize;
use serde_json::json;

use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;

/// `catalogIDRe`: Apple catalog/library IDs and storefront codes. They are interpolated into amp-api URL paths, so anything
/// else is rejected rather than forwarded with the user's bearer token. The first character may not be a dot.
pub static CATALOG_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}$").expect("static regex"));

/// `MaxBytesReader` limits.
const TOKEN_LIMIT: usize = 16 << 10;
const INGEST_LIMIT: usize = 100 << 20;

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

/// `registerLibraryRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    let (a, b, c, d, f, g) = (e.clone(), e.clone(), e.clone(), e.clone(), e.clone(), e.clone());
    let h = e.clone();
    mux.handle("GET /api/v1/library/search", handler(move |r| search(&h, &r)));
    mux.handle("POST /api/v1/library/token", handler(move |r| token(&a, &r)));
    mux.handle("POST /api/v1/library/sync", handler(|_| sync()));
    mux.handle("POST /api/v1/library/ingest", handler(move |r| ingest(&b, &r)));
    mux.handle("GET /api/v1/library/status", handler(move |_| status(&c)));
    mux.handle("GET /api/v1/library/playlists", handler(move |_| playlists(&d)));
    mux.handle(
        "GET /api/v1/library/playlists/{id}/tracks",
        handler(move |r| playlist_tracks(&f, &r)),
    );
    mux.handle(
        "GET /api/v1/library/albums/{id}/tracks",
        handler(move |r| album_tracks(&g, &r)),
    );
}

fn not_initialised() -> Response {
    Response::error(503, "library store not initialised")
}

/// `resolveToken`: the bearer JWT, falling back to the developer token the web player embeds.
pub(crate) fn resolve_token(e: &Engine, r: &Request) -> Result<String, String> {
    let t = e.token();
    if !t.is_empty() {
        return Ok(t);
    }
    let Some(amp) = &e.amp else {
        return Err("could not resolve bearer token: no Apple client".into());
    };
    let t = amp
        .get_token(&r.ctx)
        .map_err(|err| format!("could not resolve bearer token: {err}"))?;
    if t.is_empty() {
        return Err("developer token not available — open Apple Music first so MusicKit can push credentials".into());
    }
    e.set_token(&t);
    Ok(t)
}

/// Ids of the cached library songs matching `term` (empty when nothing is cached).
fn search(e: &Engine, r: &Request) -> Response {
    let Some(s) = &e.lib_store else {
        return not_initialised();
    };
    let ids = s.search_songs(&r.query("term"), 200).unwrap_or_default();
    Response::json(200, &json!({ "ids": ids }))
}

/// Deprecated: sync is JS-driven through the ingest route.
fn sync() -> Response {
    Response::error(
        410,
        "use Settings → Library → Sync Now (JS-driven sync via /api/v1/library/ingest)",
    )
}

fn status(e: &Engine) -> Response {
    let Some(s) = &e.lib_store else {
        return not_initialised();
    };
    let (songs, albums, playlists, synced_at) = s.stats();
    Response::json(
        200,
        &json!({
            "songs": songs, "albums": albums, "playlists": playlists,
            "syncedAt": time_json(synced_at), "needsSync": s.needs_sync(),
        }),
    )
}

/// Go's `time.Time` JSON: RFC 3339, or the zero time.
fn time_json(t: Option<time::OffsetDateTime>) -> String {
    match t {
        None => "0001-01-01T00:00:00Z".to_owned(),
        Some(t) => bad_apple_library::format_rfc3339(t),
    }
}

fn playlists(e: &Engine) -> Response {
    let Some(s) = &e.lib_store else {
        return not_initialised();
    };
    Response::json(200, &json!({"playlists": s.playlists()}))
}

/// How long a Play click waits for Apple before the cached list is used.
const FRESH_PLAYLIST_WAIT: std::time::Duration = std::time::Duration::from_secs(4);

fn playlist_tracks(e: &Engine, r: &Request) -> Response {
    let Some(s) = &e.lib_store else {
        return not_initialised();
    };
    let id = r.param("id");
    // fresh=1 (Play on a playlist page) asks Apple first, so an edit made since the library sync is played; the cached list
    // still answers when there is no token or the request fails.
    if r.query("fresh") == "1" && CATALOG_ID_RE.is_match(id) {
        let mut_ = e.music_user_token();
        if let Ok(tok) = resolve_token(e, r)
            && !mut_.is_empty()
        {
            let (ctx, _cancel) = r.ctx.with_timeout(FRESH_PLAYLIST_WAIT);
            match fetch_playlist_tracks_once(&ctx, &tok, &mut_, id) {
                Ok(fetched) => {
                    s.set_playlist_tracks(id, &fetched);
                    return Response::json(200, &json!({"tracks": fetched, "cached": false}));
                }
                Err(err) => eprintln!("[library] fresh fetch {id}: {err}"),
            }
        }
    }
    let Some(tracks) = s.playlist_tracks(id) else {
        if !CATALOG_ID_RE.is_match(id) {
            // The live fetch interpolates the ID into a /v1/me/library path sent with the user's media-user-token.
            return Response::error(400, "invalid playlist id");
        }
        // Not in cache: attempt a live fetch if authenticated.
        let mut_ = e.music_user_token();
        let tok = match resolve_token(e, r) {
            Ok(t) if !mut_.is_empty() => t,
            _ => return Response::json(200, &json!({"tracks": [], "cached": false})),
        };
        return match fetch_playlist_tracks_once(&r.ctx, &tok, &mut_, id) {
            Ok(fetched) => {
                s.set_playlist_tracks(id, &fetched); // cache for next time
                Response::json(200, &json!({"tracks": fetched, "cached": false}))
            }
            Err(err) => {
                eprintln!("[library] live fetch {id}: {err}");
                Response::json(200, &json!({"tracks": [], "cached": false, "error": err.to_string()}))
            }
        };
    };
    Response::json(200, &json!({"tracks": tracks, "cached": true}))
}

fn album_tracks(e: &Engine, r: &Request) -> Response {
    let Some(s) = &e.lib_store else {
        return not_initialised();
    };
    let mut id = r.param("id").to_owned();
    if !id.starts_with("l.") {
        id = format!("l.{id}");
    }
    let tracks: Vec<PlaylistTrack> = s.songs_by_album(&id).unwrap_or_default();
    Response::json(200, &json!({"tracks": tracks, "cached": true}))
}

/// `json.NewDecoder(r.Body).Decode`: the first value only.
fn decode<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, String> {
    let mut de = serde_json::Deserializer::from_slice(body);
    T::deserialize(&mut de).map_err(|e| e.to_string())
}

fn token(e: &Engine, r: &Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Body {
        #[serde(rename = "musicUserToken")]
        music_user_token: String,
        #[serde(rename = "developerToken")]
        developer_token: String,
    }
    if r.body.len() > TOKEN_LIMIT {
        return Response::error(400, "bad request");
    }
    let Ok(b) = decode::<Body>(&r.body) else {
        return Response::error(400, "bad request");
    };
    e.set_music_user_token(&b.music_user_token);
    if !b.developer_token.is_empty() {
        e.set_token(&b.developer_token);
    }
    Response::json(200, &json!({"ok": true}))
}

fn ingest(e: &Engine, r: &Request) -> Response {
    let Some(s) = &e.lib_store else {
        return not_initialised();
    };
    if r.body.len() > INGEST_LIMIT {
        return Response::error(400, "bad request: http: request body too large");
    }
    let payload = match decode::<IngestPayload>(&r.body) {
        Ok(p) => p,
        Err(err) => return Response::error(400, &format!("bad request: {err}")),
    };
    s.ingest(&payload);
    let (songs, albums, playlists, at) = s.stats();
    Response::json(
        200,
        &json!({"songs": songs, "albums": albums, "playlists": playlists, "syncedAt": time_json(at)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, test_request};
    use bad_apple_library::Store;

    fn app(store: bool) -> (App, Arc<Engine>, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut e = Engine::bare(20025);
        if store {
            e.lib_store = Some(Arc::new(Store::new(dir.path())));
        }
        let e = Arc::new(e);
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        (a, e, dir)
    }

    fn call(a: &App, method: &str, target: &str, body: &str) -> Response {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut r = test_request(method, path, "127.0.0.1:20025");
        r.raw_query = query.to_owned();
        r.body = body.as_bytes().to_vec();
        a.handle(r)
    }

    #[test]
    fn without_a_store_everything_is_unavailable() {
        let (a, _, _d) = app(false);
        for (m, p) in [
            ("GET", "/api/v1/library/status"),
            ("GET", "/api/v1/library/playlists"),
            ("POST", "/api/v1/library/ingest"),
            ("GET", "/api/v1/library/playlists/p.1/tracks"),
            ("GET", "/api/v1/library/albums/1/tracks"),
        ] {
            let r = call(&a, m, p, "{}");
            assert_eq!(
                (r.status, r.bytes()),
                (503, &b"library store not initialised\n"[..]),
                "{p}"
            );
        }
    }

    #[test]
    fn sync_is_gone() {
        let (a, _, _d) = app(true);
        assert_eq!(call(&a, "POST", "/api/v1/library/sync", "").status, 410);
    }

    #[test]
    fn token_route_stores_both_tokens() {
        let (a, e, _d) = app(true);
        assert_eq!(call(&a, "POST", "/api/v1/library/token", "nope").status, 400);
        let r = call(
            &a,
            "POST",
            "/api/v1/library/token",
            r#"{"musicUserToken":"m","developerToken":"d"}"#,
        );
        assert_eq!((r.status, r.bytes()), (200, &b"{\"ok\":true}\n"[..]));
        assert_eq!((e.token(), e.music_user_token()), ("d".into(), "m".into()));
    }

    #[test]
    fn an_uncached_playlist_with_a_hostile_id_is_refused() {
        let (a, _, _d) = app(true);
        let r = call(&a, "GET", "/api/v1/library/playlists/..%2Fx/tracks", "");
        assert_eq!((r.status, r.bytes()), (400, &b"invalid playlist id\n"[..]));
    }

    #[test]
    fn an_uncached_playlist_without_credentials_is_empty() {
        let (a, _, _d) = app(true);
        let r = call(&a, "GET", "/api/v1/library/playlists/p.abc/tracks", "");
        assert_eq!(r.bytes(), b"{\"cached\":false,\"tracks\":[]}\n");
    }

    #[test]
    fn album_tracks_are_prefixed_and_empty_when_unknown() {
        let (a, _, _d) = app(true);
        let r = call(&a, "GET", "/api/v1/library/albums/123/tracks", "");
        assert_eq!(r.bytes(), b"{\"cached\":true,\"tracks\":[]}\n");
    }

    #[test]
    fn ingest_then_status() {
        let (a, _, _d) = app(true);
        assert_eq!(call(&a, "POST", "/api/v1/library/ingest", "{").status, 400);
        let r = call(&a, "POST", "/api/v1/library/ingest", r#"{"songs":[]}"#);
        assert_eq!(r.status, 200);
        let v: serde_json::Value = serde_json::from_slice(r.bytes()).expect("json");
        assert_eq!(v["songs"], 0);
        let s = call(&a, "GET", "/api/v1/library/status", "");
        assert_eq!(s.status, 200);
    }

    #[test]
    fn catalog_id_pattern_matches_go() {
        for ok in [
            "1440935467",
            "pl.u-abc123",
            "p.xyz",
            "i.AbC_9",
            "us",
            "a..b",
            "1",
            "p.abc",
            "l.1_2-3",
            "A",
        ] {
            assert!(CATALOG_ID_RE.is_match(ok), "{ok}");
        }
        for bad in [
            "",
            ".",
            "..",
            ".hidden",
            ".x",
            "a/b",
            "a?b",
            "a#b",
            "a b",
            &"a".repeat(65),
        ] {
            assert!(!CATALOG_ID_RE.is_match(bad), "{bad}");
        }
    }
}
