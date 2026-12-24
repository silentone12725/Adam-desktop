//! The catalog, EQ and sign-in routes over a fake Apple and a fake AutoEQ.

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use bad_apple_core::context::Context;
use bad_apple_http::{HttpClient, HttpGet, HttpResponse};
use serde_json::{Value, json};

use crate::app::{App, Request, Response, test_request};
use crate::engine::Engine;
use crate::testutil::{body_of, drm_manager};

/// Answers by the first URL fragment that matches; anything else is a 404. Records what was asked.
struct Web {
    routes: Vec<(&'static str, u16, String)>,
    seen: Mutex<Vec<String>>,
}

impl HttpGet for Web {
    fn get(&self, _: &Context, url: &str, _: &[(&str, &str)]) -> anyhow::Result<HttpResponse> {
        self.seen.lock().unwrap().push(url.to_owned());
        let (status, body) = self
            .routes
            .iter()
            .find(|(k, _, _)| url.contains(k))
            .map_or((404, String::new()), |(_, s, b)| (*s, b.clone()));
        Ok(HttpResponse {
            status,
            body: Box::new(Cursor::new(body.into_bytes())),
        })
    }
}

impl HttpClient for Web {
    fn post(&self, ctx: &Context, url: &str, h: &[(&str, &str)], _: &[u8]) -> anyhow::Result<HttpResponse> {
        self.get(ctx, url, h)
    }
}

fn web(routes: Vec<(&'static str, u16, String)>) -> Arc<Web> {
    Arc::new(Web {
        routes,
        seen: Mutex::new(Vec::new()),
    })
}

fn app_of(e: Engine) -> (Arc<Engine>, App) {
    let e = Arc::new(e);
    let mut app = App::new(e.port);
    crate::handlers::register_all(&e, &mut app.mux, None);
    (e, app)
}

fn call(app: &App, method: &str, path: &str, body: &str) -> (u16, Value, Vec<(String, String)>) {
    let (p, q) = path.split_once('?').unwrap_or((path, ""));
    let mut r: Request = test_request(method, p, "127.0.0.1:20025");
    r.raw_query = q.to_owned();
    r.body = body.as_bytes().to_vec();
    let res: Response = app.handle(r);
    let status = res.status;
    let headers = res.headers.clone();
    let bytes = body_of(res);
    let v =
        serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, v, headers)
}

fn apple(web: &Arc<Web>) -> (Arc<Engine>, App) {
    let mut e = Engine::bare(20025);
    e.amp = Some(Arc::new(bad_apple_ampapi::Api::new(web.clone())));
    e.lyrics = Some(Arc::new(bad_apple_lyrics::Lyrics::new(web.clone())));
    e.artwork_http = Some(web.clone());
    e.set_token("developer-token");
    app_of(e)
}

fn attrs(name: &str) -> String {
    json!({"data": [{"id": "1", "type": "x", "attributes": {
        "name": name, "artistName": "Ann", "albumName": "LP", "durationInMillis": 1234,
        "hasLyrics": true, "has4K": true, "hasHDR": false,
        "audioTraits": ["hi-res-lossless", "atmos"],
        "artwork": {"url": "https://img.test/{w}x{h}.jpg"}}}]})
    .to_string()
}

#[test]
fn metadata_and_artwork_come_from_whichever_kind_the_id_is() {
    let w = web(vec![
        ("/songs/s1", 200, attrs("A song")),
        ("/music-videos/v1", 200, attrs("A video")),
        ("/albums/a1", 200, attrs("An album")),
        ("img.test/500x500", 200, "PIXELS".into()),
        ("img.test/50x50", 500, "oops".into()),
    ]);
    let (_e, app) = apple(&w);
    for (id, kind, title) in [
        ("s1", "song", "A song"),
        ("v1", "mv", "A video"),
        ("a1", "album", "An album"),
    ] {
        let (s, v, _) = call(&app, "GET", &format!("/api/v1/metadata/{id}"), "");
        assert_eq!(
            (s, v["type"].as_str(), v["title"].as_str()),
            (200, Some(kind), Some(title)),
            "{v}"
        );
        assert_eq!(v["artworkUrl"], "https://img.test/500x500.jpg");
    }
    let (_, v, _) = call(&app, "GET", "/api/v1/metadata/s1", "");
    assert_eq!(v["hasLyrics"], true);
    assert_eq!(v["availableStreams"][0]["codec"], "ALAC");
    assert_eq!(call(&app, "GET", "/api/v1/metadata/nothing", "").0, 404);
    assert_eq!(call(&app, "GET", "/api/v1/metadata/bad%20id", "").0, 400);
    for id in ["s1", "v1"] {
        let (s, v, h) = call(&app, "GET", &format!("/api/v1/artwork/{id}"), "");
        assert_eq!((s, v.as_str()), (200, Some("PIXELS")));
        assert!(
            h.iter().any(|(k, v)| k == "Cache-Control" && v.contains("86400")),
            "{h:?}"
        );
    }
    assert_eq!(call(&app, "GET", "/api/v1/artwork/s1?size=1", "").0, 502);
    assert_eq!(call(&app, "GET", "/api/v1/artwork/a1", "").0, 404);
    assert_eq!(call(&app, "GET", "/api/v1/lyrics/s1?sf=us&type=a/b", "").0, 400);
    assert_eq!(call(&app, "GET", "/api/v1/lyrics/s1?sf=us", "").0, 404);
    let (_e, bare) = app_of(Engine::bare(20025));
    for p in ["metadata/s1", "artwork/s1", "lyrics/s1"] {
        assert_eq!(call(&bare, "GET", &format!("/api/v1/{p}?sf=us"), "").0, 503, "{p}");
    }
}

#[test]
fn every_page_asks_apple_for_its_own_path() {
    let w = web(vec![
        ("/v1/me/recommendations/r1/view/see-all", 200, "{}".into()),
        ("/v1/me/", 200, "{}".into()),
        ("/v1/recommendations/", 200, "{}".into()),
        ("/v1/editorial/", 200, "{}".into()),
        ("/charts", 200, "{}".into()),
        ("/genres", 200, "{}".into()),
        ("/search/suggestions", 200, "{}".into()),
        ("/search", 200, "{}".into()),
    ]);
    let (e, app) = apple(&w);
    for p in [
        "home",
        "library",
        "history",
        "library/songs",
        "recommendation/r1",
        "search?term=a&scope=library",
    ] {
        assert_eq!(
            call(&app, "GET", &format!("/api/v1/pages/{p}"), "").0,
            401,
            "{p} signed out"
        );
    }
    e.set_music_user_token("listener");
    for (p, asked) in [
        ("home?limit=5", "name=listen-now"),
        ("recommendation/r1", "/view/see-all"),
        ("search/landing", "name=search-landing"),
        ("new", "/v1/editorial/us/groupings"),
        ("charts?genre=14&limit=3", "genre=14"),
        ("genres", "/genres"),
        ("search/suggestions?term=ab", "term=ab"),
        ("search?term=ab&offset=2&types=songs", "offset=2"),
        ("search?term=ab&scope=library", "/v1/me/library/search"),
        ("library", "/v1/me/library"),
        ("history", "/v1/me/"),
    ] {
        w.seen.lock().unwrap().clear();
        let (s, v, _) = call(&app, "GET", &format!("/api/v1/pages/{p}"), "");
        assert_eq!(s, 200, "{p}: {v}");
        let seen = w.seen.lock().unwrap();
        assert!(seen.iter().any(|u| u.contains(asked)), "{p}: {seen:?}");
    }
    for p in [
        "home?limit=99",
        "charts?genre=a%2Fb",
        "search",
        "search?term=ab&types=%2F",
        "search?term=ab&offset=-1",
        "home?sf=a%2Fb",
    ] {
        assert_eq!(call(&app, "GET", &format!("/api/v1/pages/{p}"), "").0, 400, "{p}");
    }
}

fn autoeq_engine(dir: &std::path::Path, w: Arc<Web>) -> (Arc<Engine>, App) {
    let mut e = Engine::bare(20025);
    e.autoeq = Some(Arc::new(bad_apple_dsp::autoeq::AutoEq::with(
        w,
        dir.join("config"),
        dir.join("cache"),
    )));
    e.spatial_dir = Some(dir.to_path_buf());
    app_of(e)
}

#[test]
fn headphone_profiles_are_searched_applied_exported_and_backed_up() {
    let dir = tempfile::tempdir().unwrap();
    let w = web(vec![
        ("/entries", 200, r#"{"HD 600":[{"form":"over-ear","rig":null,"source":"lab"}],"Buds":[{"form":"in-ear","rig":null,"source":"lab"}]}"#.into()),
        ("/targets", 200, r#"[{"label":"Harman","compatible":[]}]"#.into()),
        ("/equalize", 200, r#"{"parametric_eq":{"fs":48000,"preamp":-4.0,"filters":[{"type":"PEAKING","fc":1000,"q":1.4,"gain":-2}]},"fr":{"frequency":[20],"raw":[0]}}"#.into()),
    ]);
    let (_e, app) = autoeq_engine(dir.path(), w);
    let (s, v, _) = call(&app, "GET", "/api/v1/eq/models?q=hd", "");
    assert_eq!((s, v["total"].as_i64()), (200, Some(1)), "{v}");
    assert_eq!(call(&app, "GET", "/api/v1/eq/models?limit=0", "").0, 400);
    assert_eq!(call(&app, "GET", "/api/v1/eq/targets", "").0, 200);
    assert_eq!(
        call(&app, "GET", "/api/v1/eq/bands?name=HD%20600&source=lab", "").0,
        200
    );
    assert_eq!(call(&app, "GET", "/api/v1/eq/bands?source=lab", "").0, 400);
    let (s, v, _) = call(&app, "POST", "/api/v1/eq/apply", r#"{"name":"HD 600","source":"lab"}"#);
    assert_eq!(s, 200, "{v}");
    let (_, v, _) = call(&app, "GET", "/api/v1/eq", "");
    assert!(v.to_string().contains("1000"), "{v}");
    assert_eq!(call(&app, "POST", "/api/v1/eq/apply", "nope").0, 400);
    let (s, text, h) = call(&app, "GET", "/api/v1/eq/export", "");
    let text = text.as_str().unwrap().to_owned();
    assert!(s == 200 && text.contains("Preamp"), "{text}");
    assert!(h.iter().any(|(_, v)| v.contains("adam-eq-manual.txt")));
    assert_eq!(call(&app, "POST", "/api/v1/eq/import", &text).0, 200);
    assert_eq!(call(&app, "POST", "/api/v1/eq/import", "not an eq").0, 400);
    assert_eq!(call(&app, "POST", "/api/v1/eq/import", &"x".repeat(100_000)).0, 413);

    // A preset for one device, then a backup of everything and its restore.
    let preset = r#"{"preamp":-3,"bands":[{"type":"PK","freq":500,"gain":2,"q":1}]}"#;
    assert_eq!(call(&app, "PUT", "/api/v1/eq/devices/usb-dac", preset).0, 200);
    assert_eq!(call(&app, "PUT", "/api/v1/eq/devices/usb-dac", "[").0, 400);
    assert_eq!(
        call(&app, "PUT", "/api/v1/eq/devices/usb-dac/alias", r#"{"alias":"Desk"}"#).0,
        200
    );
    let (_, v, _) = call(&app, "GET", "/api/v1/eq/devices/usb-dac", "");
    assert_eq!(
        (v["exists"].as_bool(), v["alias"].as_str()),
        (Some(true), Some("Desk")),
        "{v}"
    );
    let (_, v, _) = call(&app, "GET", "/api/v1/eq/devices/other", "");
    assert_eq!(v["exists"], false);
    assert_eq!(
        call(&app, "PUT", "/api/v1/eq/output", r#"{"key":"usb-dac","name":"DAC"}"#).0,
        200
    );
    assert_eq!(
        call(
            &app,
            "PUT",
            "/api/v1/eq/output-settings",
            r#"{"enabled":true,"fallback":"manual"}"#
        )
        .0,
        200
    );
    assert_eq!(call(&app, "PUT", "/api/v1/eq/output-settings", "x").0, 400);
    assert_eq!(call(&app, "PUT", "/api/v1/eq/active", r#"{"mode":"bypass"}"#).0, 200);
    assert_eq!(call(&app, "PUT", "/api/v1/eq/active", r#"{"mode":"loud"}"#).0, 400);
    assert_eq!(call(&app, "GET", "/api/v1/eq/devices", "").0, 200);
    let (s, backup, _) = call(&app, "GET", "/api/v1/eq/backup", "");
    assert_eq!(s, 200);
    assert_eq!(call(&app, "DELETE", "/api/v1/eq/devices/usb-dac", "").0, 200);
    assert_eq!(call(&app, "PUT", "/api/v1/eq/backup", &backup.to_string()).0, 200);
    assert_eq!(call(&app, "GET", "/api/v1/eq/devices/usb-dac", "").1["exists"], true);
    let bad = r#"{"manual":{"preamp":-90,"bands":[]}}"#;
    assert_eq!(call(&app, "PUT", "/api/v1/eq/backup", bad).0, 400);
    let bad =
        r#"{"devices":{"devices":{"k":{"settings":{"preamp":0,"bands":[{"type":"ZZ","freq":500,"gain":2,"q":1}]}}}}}"#;
    assert_eq!(call(&app, "PUT", "/api/v1/eq/backup", bad).0, 400);
    for (band, what) in [
        (r#"{"type":"PK","freq":1,"gain":0,"q":1}"#, "frequency"),
        (r#"{"type":"PK","freq":100,"gain":90,"q":1}"#, "gain"),
        (r#"{"type":"PK","freq":100,"gain":0,"q":0}"#, "Q"),
    ] {
        let (s, v, _) = call(
            &app,
            "PUT",
            "/api/v1/eq",
            &format!(r#"{{"preamp":0,"bands":[{band}]}}"#),
        );
        assert!(s == 400 && v.to_string().contains(what), "{what}: {v}");
    }
    assert_eq!(call(&app, "GET", "/api/v1/eq/cache", "").0, 200);
}

#[test]
fn an_unreachable_autoeq_is_a_bad_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let (_e, app) = autoeq_engine(dir.path(), web(vec![]));
    for p in [
        "eq/models",
        "eq/targets",
        "eq/bands?name=a&source=b",
        "eq/response?name=a&source=b",
    ] {
        assert_eq!(call(&app, "GET", &format!("/api/v1/{p}"), "").0, 502, "{p}");
    }
    assert_eq!(
        call(&app, "POST", "/api/v1/eq/apply", r#"{"name":"a","source":"b"}"#).0,
        502
    );
}

#[test]
fn the_sign_in_routes_report_and_refuse() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::bare(20025);
    e.dm = Some(drm_manager(dir.path()));
    let (_e, app) = app_of(e);
    let (s, v, _) = call(&app, "GET", "/api/v1/drm/status", "");
    assert_eq!((s, v["available"].as_bool()), (200, Some(true)), "{v}");
    assert_eq!(call(&app, "POST", "/api/v1/drm/authenticate", "nope").0, 400);
    assert_eq!(
        call(&app, "POST", "/api/v1/drm/authenticate", r#"{"email":"a@b.test"}"#).0,
        400
    );
    assert_eq!(call(&app, "POST", "/api/v1/drm/challenge", "nope").0, 400);
    assert_eq!(call(&app, "POST", "/api/v1/drm/challenge", r#"{"reply":""}"#).0, 400);
    assert_eq!(call(&app, "POST", "/api/v1/drm/challenge", r#"{"reply":"1"}"#).0, 409);
    assert_eq!(call(&app, "POST", "/api/v1/drm/authenticate/cancel", "").0, 200);

    let (_e, none) = app_of(Engine::bare(20025));
    let (_, v, _) = call(&none, "GET", "/api/v1/drm/status", "");
    assert_eq!(v["available"], false);
    let login = r#"{"email":"a@b.test","password":"not-a-real-one"}"#;
    for (m, p, body) in [
        ("POST", "authenticate", login),
        ("POST", "authenticate/cancel", ""),
        ("POST", "challenge", r#"{"reply":"1"}"#),
        ("POST", "logout", ""),
        ("DELETE", "session", ""),
        ("POST", "forget-device", ""),
    ] {
        assert_eq!(call(&none, m, &format!("/api/v1/drm/{p}"), body).0, 503, "{p}");
    }
}
