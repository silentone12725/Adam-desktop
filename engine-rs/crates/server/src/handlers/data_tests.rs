//! Ports of the Go `handlers_data_test.go`: cache, jobs, library, DRM, catalog and system routes without a network.

use std::sync::Arc;

use bad_apple_diskcache::Cache;
use bad_apple_prefetch::Scheduler;
use bad_apple_prefetch::scheduler::CacheConfig;
use bad_apple_streams::aacstream::cache::{CACHE_MAX_BYTES, segment_cache, set_segment_cache_max_mb};
use serde_json::{Value, json};

use crate::app::{App, Response, test_request};
use crate::engine::Engine;
use crate::testutil::{commit_cache_file, song};

/// An engine with every route, built by `setup` before it is shared.
struct T {
    e: Arc<Engine>,
    app: App,
}

fn build(setup: impl FnOnce(&mut Engine)) -> T {
    let mut e = Engine::bare(20025);
    setup(&mut e);
    let e = Arc::new(e);
    let mut app = App::new(e.port);
    crate::handlers::register_all(&e, &mut app.mux, None);
    T { e, app }
}

fn with_scheduler(e: &mut Engine) {
    let pm = bad_apple_playback::Manager::new_with_provider(Arc::new(song("")));
    e.scheduler = Some(Scheduler::new(pm, String::new, String::new, None, 1));
}

impl T {
    fn call(&self, method: &str, target: &str, body: &str) -> Response {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut r = test_request(method, path, "127.0.0.1:20025");
        r.raw_query = query.to_owned();
        r.body = body.as_bytes().to_vec();
        self.app.handle(r)
    }

    fn json(&self, method: &str, target: &str, body: &str) -> Value {
        let r = self.call(method, target, body);
        serde_json::from_slice(r.bytes()).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(r.bytes())))
    }
}

impl Drop for T {
    fn drop(&mut self) {
        if let Some(s) = &self.e.scheduler {
            s.stop();
        }
    }
}

// ── cache config / stats / delete ──

#[test]
fn cache_config_validation() {
    let t = build(with_scheduler);
    let pad = "x".repeat(5000);
    for (name, body) in [
        ("not json", "nope".to_owned()),
        ("negative limit", r#"{"persistLimitMB":-1}"#.to_owned()),
        ("negative ttl", r#"{"persistTTLDays":-5}"#.to_owned()),
        (
            "limit overflows",
            r#"{"prewarmLimitMB":9223372036854775807}"#.to_owned(),
        ),
        ("body over 4 KB", format!(r#"{{"persistLimitMB":1,"pad":"{pad}"}}"#)),
        ("wrong field types", r#"{"persistLimitMB":"big"}"#.to_owned()),
    ] {
        let r = t.call("PUT", "/api/v1/cache/config", &body);
        assert_eq!(r.status, 400, "{name}");
    }
    let cfg = t.e.scheduler.as_ref().expect("scheduler").get_cache_config();
    assert_eq!(cfg, CacheConfig::default(), "a rejected request changed the config");
}

#[test]
fn cache_config_applies_to_the_scheduler_and_the_disk_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let dc = Cache::new(dir.path()).expect("cache");
    let t = build(|e| {
        with_scheduler(e);
        e.disk_cache = Some(dc.clone());
    });
    let v = t.json(
        "PUT",
        "/api/v1/cache/config",
        r#"{"prewarmLimitMB":64,"persistLimitMB":200,"persistTTLDays":7}"#,
    );
    assert_eq!(
        v,
        json!({"prewarmLimitMB": 64, "persistLimitMB": 200, "persistTTLDays": 7})
    );
    assert_eq!(dc.limits(), (200 * 1024 * 1024, 7));
    assert_eq!(segment_cache().max_bytes(), 64 << 20);
    // A request naming one limit keeps the others.
    let v = t.json("PUT", "/api/v1/cache/config", r#"{"persistLimitMB":300}"#);
    assert_eq!(
        v,
        json!({"prewarmLimitMB": 64, "persistLimitMB": 300, "persistTTLDays": 7})
    );
    set_segment_cache_max_mb(0);
    assert_eq!(segment_cache().max_bytes(), CACHE_MAX_BYTES);
}

#[test]
fn cache_stats_without_and_with_a_disk_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let dc = Cache::new(dir.path()).expect("cache");
    let t = build(with_scheduler);
    let v = t.json("GET", "/api/v1/cache/stats", "");
    assert_eq!(v["persistent"]["available"], false);
    // The limit is the audio segment cache's, which other tests here change too.
    assert!(v["prewarm"]["limitBytes"].as_i64().is_some_and(|n| n > 0));

    commit_cache_file(&dc, "a1", "aac");
    let mut e = Engine::bare(20025);
    with_scheduler(&mut e);
    e.disk_cache = Some(dc);
    let t = build(|x| *x = e);
    let v = t.json("GET", "/api/v1/cache/stats", "");
    assert_eq!(v["persistent"]["available"], true);
    assert_eq!(
        (v["persistent"]["count"].clone(), v["persistent"]["sizeBytes"].clone()),
        (json!(1), json!(6))
    );
    assert_eq!(v["persistent"]["limitBytes"], 500 << 20);

    t.json(
        "PUT",
        "/api/v1/cache/config",
        r#"{"prewarmLimitMB":8,"persistLimitMB":2,"persistTTLDays":3}"#,
    );
    let v = t.json("GET", "/api/v1/cache/stats", "");
    assert_eq!(
        (
            v["persistent"]["limitBytes"].clone(),
            v["persistent"]["ttlDays"].clone()
        ),
        (json!(2 << 20), json!(3))
    );
}

#[test]
fn cache_playback_delete_clears_only_what_was_asked() {
    let dir = tempfile::tempdir().expect("tempdir");
    let dc = Cache::new(dir.path()).expect("cache");
    let t = build(|e| {
        with_scheduler(e);
        e.disk_cache = Some(dc.clone());
    });
    for what in ["prewarm", "segments", "something-else"] {
        commit_cache_file(&dc, &format!("keep-{what}"), "aac");
        assert_eq!(
            t.call("DELETE", &format!("/api/v1/cache/playback?what={what}"), "")
                .status,
            204,
            "{what}"
        );
        assert!(
            dc.path(&format!("keep-{what}"), "aac").is_some(),
            "what={what} removed the persistent cache"
        );
    }
    assert_eq!(
        t.call("DELETE", "/api/v1/cache/playback?what=persistent", "").status,
        204
    );
    assert_eq!(dc.stats().1, 0, "persistent clear left files");
    commit_cache_file(&dc, "again", "aac");
    assert_eq!(t.call("DELETE", "/api/v1/cache/playback", "").status, 204);
    assert_eq!(dc.stats().1, 0, "clearing everything left files");
}

#[test]
fn cache_playback_delete_without_a_disk_cache() {
    let t = build(with_scheduler);
    assert_eq!(t.call("DELETE", "/api/v1/cache/playback", "").status, 204);
}

#[test]
fn mv_cache_endpoints() {
    let _g = super::mvprefs::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = build(|_| {});
    // The cache and its preferences are process-wide, so put them back as they were.
    let (enabled, max, _, _) = super::mvprefs::get_info();
    let v = t.json("GET", "/api/v1/cache/mv", "");
    assert_eq!(v["enabled"], enabled);
    let v = t.json("PUT", "/api/v1/cache/mv", r#"{"enabled":true,"maxBytes":123456}"#);
    assert_eq!(
        (v["enabled"].clone(), v["maxBytes"].clone()),
        (json!(true), json!(123456))
    );
    let v = t.json("PUT", "/api/v1/cache/mv", r#"{"enabled":false}"#);
    assert_eq!(v["enabled"], false);
    let pad = "x".repeat(5000);
    for body in [
        "nope".to_owned(),
        r#"{"enabled":"yes"}"#.to_owned(),
        r#"{"maxBytes":"big"}"#.to_owned(),
        format!(r#"{{"pad":"{pad}"}}"#),
    ] {
        assert_eq!(t.call("PUT", "/api/v1/cache/mv", &body).status, 400, "{body:.30}");
    }
    assert_eq!(t.call("DELETE", "/api/v1/cache/mv", "").status, 204);
    if max > 0 {
        super::mvprefs::set_max_bytes(max);
    }
    super::mvprefs::set_enabled(enabled);
}

// ── jobs ──

#[test]
fn an_unknown_job_is_not_found_for_status_and_cancel() {
    let t = build(with_scheduler);
    for m in ["GET", "DELETE"] {
        assert_eq!(t.call(m, "/api/v1/jobs/does-not-exist", "").status, 404, "{m}");
    }
}

#[test]
fn playback_context_submits_a_job() {
    let t = build(with_scheduler);
    let r = t.call(
        "PUT",
        "/api/v1/playback/context",
        r#"{"context":{"type":"album","id":"1","reason":"hover"},"tracks":[]}"#,
    );
    assert_eq!(r.status, 202, "{}", String::from_utf8_lossy(r.bytes()));
    let v: Value = serde_json::from_slice(r.bytes()).expect("json");
    assert!(!v["jobId"].as_str().unwrap_or("").is_empty());
}

#[test]
fn playback_context_rejects_bad_bodies() {
    let t = build(with_scheduler);
    for body in ["nope", r#"{"tracks":"x"}"#, r#"{"currentIndex":"first"}"#] {
        assert_eq!(t.call("PUT", "/api/v1/playback/context", body).status, 400, "{body}");
    }
    let huge = format!(r#"{{"tracks":[{}{{"id":"1"}}]}}"#, r#"{"id":"1"},"#.repeat(60000));
    assert_eq!(
        t.call("PUT", "/api/v1/playback/context", &huge).status,
        400,
        "body over 512 KB"
    );
}

// ── library ──

fn with_store(dir: &tempfile::TempDir) -> impl FnOnce(&mut Engine) {
    let path = dir.path().to_path_buf();
    move |e| e.lib_store = Some(Arc::new(bad_apple_library::Store::new(&path)))
}

#[test]
fn library_endpoints_without_a_store() {
    let t = build(|_| {});
    for (m, p, b) in [
        ("GET", "/api/v1/library/status", ""),
        ("GET", "/api/v1/library/playlists", ""),
        ("GET", "/api/v1/library/playlists/p1/tracks", ""),
        ("GET", "/api/v1/library/albums/a1/tracks", ""),
        ("POST", "/api/v1/library/ingest", "{}"),
    ] {
        assert_eq!(t.call(m, p, b).status, 503, "{m} {p}");
    }
}

#[test]
fn library_sync_is_gone() {
    assert_eq!(build(|_| {}).call("POST", "/api/v1/library/sync", "").status, 410);
}

#[test]
fn library_token_stores_both_tokens() {
    let t = build(|_| {});
    assert_eq!(
        t.call(
            "POST",
            "/api/v1/library/token",
            r#"{"musicUserToken":"mut-1","developerToken":"dev-1"}"#
        )
        .status,
        200
    );
    assert_eq!(
        (t.e.token().as_str(), t.e.music_user_token().as_str()),
        ("dev-1", "mut-1")
    );
    t.call("POST", "/api/v1/library/token", r#"{"musicUserToken":"mut-2"}"#);
    // An absent developer token must not clear the stored one.
    assert_eq!(
        (t.e.token().as_str(), t.e.music_user_token().as_str()),
        ("dev-1", "mut-2")
    );
    let big = format!(r#"{{"musicUserToken":"{}"}}"#, "a".repeat(17 << 10));
    for (name, body) in [("not json", "nope".to_owned()), ("over 16 KB", big)] {
        assert_eq!(t.call("POST", "/api/v1/library/token", &body).status, 400, "{name}");
    }
}

const PAYLOAD: &str = r#"{
  "songs": [
    {"id":"l.s1","type":"library-songs","attributes":{"name":"One","artistName":"A","albumName":"Alb","durationInMillis":1000,"playParams":{"id":"l.s1","catalogId":"c1"}},"relationships":{"albums":{"data":[{"id":"l.al1"}]},"catalog":{"data":[{"id":"c1"}]}}},
    {"id":"l.s2","type":"library-songs","attributes":{"name":"Two","artistName":"A","albumName":"Alb","durationInMillis":2000,"playParams":{"id":"l.s2","catalogId":"c2"}},"relationships":{"albums":{"data":[{"id":"l.al1"}]},"catalog":{"data":[{"id":"c2"}]}}}
  ],
  "albums": [{"id":"l.al1","type":"library-albums","attributes":{"name":"Alb","artistName":"A","trackCount":2}}],
  "playlists": [{"id":"p.1","type":"library-playlists","attributes":{"name":"Mix"}}],
  "playlistTracks": {"p.1":[
    {"id":"l.s1","type":"library-songs","attributes":{"playParams":{"id":"l.s1","catalogId":"c1"}},"relationships":{"catalog":{"data":[{"id":"c1"}]}}},
    {"id":"l.s2","type":"library-songs","attributes":{"playParams":{"id":"l.s2","catalogId":"c2"}},"relationships":{"catalog":{"data":[{"id":"c2"}]}}}
  ]},
  "revision": "r1"
}"#;

#[test]
fn library_ingest_then_query() {
    let dir = tempfile::tempdir().expect("tempdir");
    let t = build(with_store(&dir));
    let r = t.call("POST", "/api/v1/library/ingest", PAYLOAD);
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(r.bytes()));
    let c: Value = serde_json::from_slice(r.bytes()).expect("json");
    assert_eq!(
        (c["songs"].clone(), c["albums"].clone(), c["playlists"].clone()),
        (json!(2), json!(1), json!(1))
    );
    let s = t.json("GET", "/api/v1/library/status", "");
    assert_eq!((s["songs"].clone(), s["needsSync"].clone()), (json!(2), json!(false)));
    assert_eq!(
        t.json("GET", "/api/v1/library/playlists", "")["playlists"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    let v = t.json("GET", "/api/v1/library/playlists/p.1/tracks", "");
    assert_eq!(
        (v["cached"].clone(), v["tracks"].as_array().map(Vec::len)),
        (json!(true), Some(2))
    );
    for id in ["al1", "l.al1"] {
        let v = t.json("GET", &format!("/api/v1/library/albums/{id}/tracks"), "");
        assert_eq!(v["tracks"].as_array().map(Vec::len), Some(2), "album {id}");
    }
    // An unknown album answers an empty list, not null.
    assert_eq!(
        t.json("GET", "/api/v1/library/albums/unknown/tracks", "")["tracks"],
        json!([])
    );
}

#[test]
fn library_ingest_rejects_a_bad_body() {
    let dir = tempfile::tempdir().expect("tempdir");
    let t = build(with_store(&dir));
    for body in ["nope", r#"{"songs":"x"}"#] {
        assert_eq!(t.call("POST", "/api/v1/library/ingest", body).status, 400, "{body}");
    }
}

#[test]
fn library_playlist_tracks_invalid_and_uncached_ids() {
    let dir = tempfile::tempdir().expect("tempdir");
    let t = build(with_store(&dir));
    t.e.set_token("dev-token"); // so the lookup never falls back to fetching a developer token over the network
    assert_eq!(
        t.call("GET", "/api/v1/library/playlists/bad%20id/tracks", "").status,
        400
    );
    assert_eq!(
        t.call("GET", "/api/v1/library/playlists/.hidden/tracks", "").status,
        400
    );
    // A well-formed but uncached id with no user token answers an empty, uncached list instead of calling out.
    let r = t.call("GET", "/api/v1/library/playlists/p.unknown/tracks", "");
    assert_eq!(r.status, 200);
    let v: Value = serde_json::from_slice(r.bytes()).expect("json");
    assert_eq!((v["cached"].clone(), v["tracks"].clone()), (json!(false), json!([])));
}

// ── DRM (a build without the DRM layer) ──

#[test]
fn drm_endpoints_without_a_backend() {
    let t = build(|_| {});
    for (m, p, b) in [
        ("POST", "/api/v1/drm/challenge", r#"{"reply":"123456"}"#),
        ("POST", "/api/v1/drm/authenticate/cancel", ""),
        ("POST", "/api/v1/drm/logout", ""),
        ("DELETE", "/api/v1/drm/session", ""),
        ("POST", "/api/v1/drm/forget-device", ""),
        (
            "POST",
            "/api/v1/drm/authenticate",
            r#"{"email":"a@b.c","password":"pw"}"#,
        ),
    ] {
        assert_eq!(t.call(m, p, b).status, 503, "{m} {p}");
    }
}

#[test]
fn drm_request_validation() {
    let t = build(|_| {});
    let big = "x".repeat(5000);
    for (name, path, body) in [
        ("authenticate: not json", "/api/v1/drm/authenticate", "nope".to_owned()),
        (
            "authenticate: no email",
            "/api/v1/drm/authenticate",
            r#"{"password":"pw"}"#.to_owned(),
        ),
        (
            "authenticate: no password",
            "/api/v1/drm/authenticate",
            r#"{"email":"a@b.c"}"#.to_owned(),
        ),
        (
            "authenticate: over 4 KB",
            "/api/v1/drm/authenticate",
            format!(r#"{{"email":"{big}","password":"pw"}}"#),
        ),
        ("challenge: not json", "/api/v1/drm/challenge", "nope".to_owned()),
        (
            "challenge: empty reply",
            "/api/v1/drm/challenge",
            r#"{"reply":""}"#.to_owned(),
        ),
        (
            "challenge: over 4 KB",
            "/api/v1/drm/challenge",
            format!(r#"{{"reply":"{big}"}}"#),
        ),
    ] {
        assert_eq!(t.call("POST", path, &body).status, 400, "{name}");
    }
}

#[test]
fn drm_status_reports_the_session_age_once_fairplay_was_ready() {
    let t = build(|e| e.backend_name = "adamplay".into());
    t.e.lifecycle.on_fair_play_ready(|| {});
    let v = t.json("GET", "/api/v1/drm/status", "");
    assert_eq!(
        v["available"], false,
        "a server without a DRM manager must not report DRM as available"
    );
    assert!(v["readySinceMs"].as_i64().unwrap_or(0) > 0);
    assert_eq!(v["sessionTTLMs"], 24 * 3600 * 1000);
    assert_eq!(v["backend"]["selected"], "adamplay");
    t.e.lifecycle.on_fair_play_lost();
}

// ── catalog / metadata / lyrics / audio analysis: validation before any upstream call ──

#[test]
fn catalog_routes_reject_malformed_ids_and_storefronts() {
    let t = build(|_| {});
    let long = "1".repeat(65);
    for p in [
        "/api/v1/catalog/albums/",
        "/api/v1/catalog/playlists/",
        "/api/v1/catalog/artists/",
        "/api/v1/metadata/",
        "/api/v1/artwork/",
        "/api/v1/audioanalysis/",
    ] {
        for (name, suffix) in [
            ("leading dot id", ".hidden".to_owned()),
            ("space in id", "a%20b".to_owned()),
            ("id over 64 chars", long.clone()),
            ("slash in sf", "123?sf=a/b".to_owned()),
            ("sf with query", "123?sf=us%26x".to_owned()),
            ("sf with traversal", "123?sf=..".to_owned()),
        ] {
            let r = t.call("GET", &format!("{p}{suffix}"), "");
            assert_eq!(r.status, 400, "GET {p}{suffix} ({name})");
        }
    }
}

#[test]
fn lyrics_reject_anything_that_could_escape_the_path_segment() {
    let t = build(|_| {});
    for (name, target) in [
        ("id with leading dot", "/api/v1/lyrics/.x".to_owned()),
        ("storefront slash", "/api/v1/lyrics/123?sf=us/../x".to_owned()),
        ("type slash", "/api/v1/lyrics/123?type=a/b".to_owned()),
        ("type digits", "/api/v1/lyrics/123?type=lyrics1".to_owned()),
        ("type too long", format!("/api/v1/lyrics/123?type={}", "a".repeat(33))),
    ] {
        assert_eq!(t.call("GET", &target, "").status, 400, "{name}");
    }
}

// ── metrics / runtime / status ──

#[test]
fn metrics_averages_and_p95() {
    let t = build(|_| {});
    let v = t.json("GET", "/api/v1/metrics", "");
    assert_eq!(
        (v["sessionOpen"]["count"].clone(), v["sessionOpen"]["avgMs"].clone()),
        (json!(0), json!(0))
    );
    for i in 1..=100 {
        t.e.open_latency.record(i);
    }
    let v = t.json("GET", "/api/v1/metrics", "");
    assert_eq!(v["sessionOpen"]["count"], 100);
    assert_eq!(v["sessionOpen"]["avgMs"], 50.5);
    assert_eq!(v["sessionOpen"]["p95Ms"], 95.0);
    assert!(v["circuitBreaker"]["state"].as_str().is_some_and(|s| !s.is_empty()));
}

#[test]
fn runtime_stats_include_the_scheduler_only_when_present() {
    let t = build(|_| {});
    let v = t.json("GET", "/api/v1/debug/runtime", "");
    assert!(v["goroutines"].as_f64().unwrap_or(0.0) >= 1.0);
    assert!(v["heapAllocBytes"].as_f64().unwrap_or(0.0) > 0.0);
    assert!(
        v.get("prefetch").is_none(),
        "prefetch stats reported without a scheduler"
    );
    let t = build(with_scheduler);
    assert!(t.json("GET", "/api/v1/debug/runtime", "").get("prefetch").is_some());
}

#[test]
fn the_status_endpoint() {
    let t = build(|_| {});
    let r = t.call("GET", "/api/v1/status", "");
    assert_eq!((r.status, r.bytes()), (200, &b"{\"status\":\"ok\"}\n"[..]));
    assert_eq!(r.get("Access-Control-Allow-Origin"), Some("https://music.apple.com"));
}

#[test]
fn the_metrics_response_has_its_documented_shape() {
    let t = build(|_| {});
    for ms in [10, 20, 30] {
        t.e.open_latency.record(ms);
    }
    let r = t.call("GET", "/api/v1/metrics", "");
    assert_eq!(r.status, 200);
    let body = String::from_utf8_lossy(r.bytes()).into_owned();
    for key in ["sessionOpen", "avgMs", "p95Ms", "circuitBreaker", "state"] {
        assert!(body.contains(key), "metrics response missing {key:?}: {body}");
    }
}
