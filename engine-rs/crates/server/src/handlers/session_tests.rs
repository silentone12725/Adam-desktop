//! Ports of the Go `handlers_session_test.go`: the playback session routes against a fake provider and a real disk cache.

use std::sync::Arc;
use std::time::Duration;

use bad_apple_core::pipeline::Codec;

use crate::gates::playback_cache_qualifier;
use crate::testutil::{ErrProvider, SongProvider, body_of, commit_cache_file, rig, song, wait_for};

const TOKENS: &str = r#""token":"dev","mediaUserToken":"mut""#;

#[test]
fn create_playback_validation() {
    let r = rig(song(""));
    let pad = "x".repeat(70 << 10);
    for (name, body, want) in [
        ("not json", "nope".to_owned(), 400),
        ("no asset id", r#"{"token":"t","mediaUserToken":"m"}"#.to_owned(), 400),
        ("body over 64 KB", format!(r#"{{"assetId":"1","pad":"{pad}"}}"#), 400),
        ("no tokens anywhere", r#"{"assetId":"1"}"#.to_owned(), 401),
        ("developer token only", r#"{"assetId":"1","token":"t"}"#.to_owned(), 401),
        (
            "music user token only",
            r#"{"assetId":"1","mediaUserToken":"m"}"#.to_owned(),
            401,
        ),
        (
            "wrong capability shapes",
            r#"{"assetId":"1","capabilities":{"lossless":"yes"}}"#.to_owned(),
            400,
        ),
    ] {
        assert_eq!(r.call("POST", "/api/v1/playback", &body).status, want, "{name}");
    }
}

#[test]
fn create_playback_opens_a_session_and_announces_it() {
    let r = rig(song(""));
    let sub = r.e.events.subscribe_and_replay(-1);
    // Video skips the pre-warmed-session lookup, so no scheduler is needed here.
    let resp = r.call(
        "POST",
        "/api/v1/playback",
        &format!(r#"{{"assetId":"song-1","storefront":"us",{TOKENS},"capabilities":{{"video":true}}}}"#),
    );
    assert_eq!(resp.status, 201, "{}", String::from_utf8_lossy(resp.bytes()));
    let v: serde_json::Value = serde_json::from_slice(resp.bytes()).expect("json");
    assert!(!v["sessionId"].as_str().unwrap_or("").is_empty());
    assert_eq!(v["assetId"], "song-1");
    assert_eq!((r.e.token().as_str(), r.e.music_user_token().as_str()), ("dev", "mut"));
    let ev = sub
        .events
        .recv_timeout(Duration::from_secs(1))
        .expect("playback.created");
    assert_eq!(ev.kind, "playback.created");
    assert_eq!(r.e.open_latency.snapshot().map_or(0, |s| s.len()), 1);
}

#[test]
fn create_playback_failure_statuses_and_the_circuit_breaker() {
    let body = format!(r#"{{"assetId":"x",{TOKENS},"capabilities":{{"video":true}}}}"#);
    let r = rig(ErrProvider("catalog: song x not found".into()));
    assert_eq!(r.call("POST", "/api/v1/playback", &body).status, 404);
    for _ in 0..5 {
        r.call("POST", "/api/v1/playback", &body); // content failures never trip the breaker
    }
    assert!(r.e.open_cb.allow(), "content failures tripped the circuit breaker");

    let r = rig(ErrProvider("some internal failure".into()));
    assert_eq!(r.call("POST", "/api/v1/playback", &body).status, 500);

    let r = rig(ErrProvider("dial tcp 17.0.0.1:443: connect: connection refused".into()));
    for i in 0..3 {
        assert_eq!(
            r.call("POST", "/api/v1/playback", &body).status,
            500,
            "transport failure {i}"
        );
    }
    let resp = r.call("POST", "/api/v1/playback", &body);
    assert_eq!(resp.status, 503);
    assert!(String::from_utf8_lossy(resp.bytes()).contains("circuit open"));
}

#[test]
fn delete_playback_releases_and_announces() {
    let r = rig(song(""));
    let sess = r.open("del-1");
    let sub = r.e.events.subscribe_and_replay(-1);
    assert_eq!(
        r.call("DELETE", &format!("/api/v1/playback/{}", sess.id), "").status,
        204
    );
    assert!(
        r.e.pm.as_ref().expect("pm").get_session(&sess.id).is_none(),
        "the session survived DELETE"
    );
    assert_eq!(
        sub.events.recv_timeout(Duration::from_secs(1)).expect("event").kind,
        "playback.deleted"
    );
    // Deleting something that is already gone is not an error.
    assert_eq!(r.call("DELETE", "/api/v1/playback/never-existed", "").status, 204);
}

#[test]
fn delete_playback_removes_an_ephemeral_mv_file() {
    let r = rig(song(""));
    let sess = r.open("mv-eph");
    let dc = r.e.disk_cache.clone().expect("cache");
    commit_cache_file(&dc, "mv-eph", "mv-dl");
    commit_cache_file(&dc, "mv-keep", "mv-dl");
    r.e.mv_ephemeral.lock().expect("lock").insert("mv-eph".into());
    r.call("DELETE", &format!("/api/v1/playback/{}", sess.id), "");
    assert!(
        dc.path("mv-eph", "mv-dl").is_none(),
        "the file written under 'caching disabled' was kept"
    );
    assert!(
        dc.path("mv-keep", "mv-dl").is_some(),
        "an unrelated cache file was removed"
    );
    assert!(
        !r.e.mv_ephemeral.lock().expect("lock").contains("mv-eph"),
        "the ephemeral marker was not cleared"
    );
}

#[test]
fn precache_statuses() {
    let r = rig(song(""));
    assert_eq!(r.call("POST", "/api/v1/playback/nope/precache", "").status, 404);
    let sess = r.open("pre-1");
    let q = playback_cache_qualifier(&sess.codec, sess.sample_rate);
    commit_cache_file(r.e.disk_cache.as_ref().expect("cache"), &sess.asset_id, &q);
    assert_eq!(
        r.call("POST", &format!("/api/v1/playback/{}/precache", sess.id), "")
            .status,
        204
    );
    // With no disk cache at all there is nothing to fill.
    let mut e2 = crate::engine::Engine::bare(20025);
    e2.pm = r.e.pm.clone();
    let e2 = Arc::new(e2);
    let mut app = crate::app::App::new(20025);
    crate::handlers::register_all(&e2, &mut app.mux, None);
    let resp = app.handle(crate::app::test_request(
        "POST",
        &format!("/api/v1/playback/{}/precache", sess.id),
        "127.0.0.1",
    ));
    assert_eq!(resp.status, 204);
}

#[test]
fn precache_starts_a_background_download() {
    let r = rig(song("audio-bytes"));
    let sess = r.open("pre-2");
    assert_eq!(
        r.call("POST", &format!("/api/v1/playback/{}/precache", sess.id), "")
            .status,
        202
    );
    let q = playback_cache_qualifier(&sess.codec, sess.sample_rate);
    let dc = r.e.disk_cache.clone().expect("cache");
    wait_for("the precache download to commit", || {
        dc.path(&sess.asset_id, &q).is_some()
    });
}

#[test]
fn audio_for_unknown_and_video_only_sessions() {
    use crate::testutil::{FakeVideoProvider, FakeVideoSource, direct_fixture};
    let r = rig(FakeVideoProvider(Arc::new(FakeVideoSource {
        fx: direct_fixture(1),
        direct_ok: false,
    })));
    assert_eq!(
        r.call("GET", "/api/v1/playback/nope/audio", "").status,
        404,
        "unknown session"
    );
    let sess = r.open_video("vid-1");
    let resp = r.call("GET", &format!("/api/v1/playback/{}/audio", sess.id), "");
    assert_eq!(resp.status, 404, "video-only session");
    assert!(String::from_utf8_lossy(resp.bytes()).contains("no audio stream"));
}

#[test]
fn audio_serves_a_committed_cache_file_with_ranges() {
    let r = rig(SongProvider {
        stream: Arc::new(|_| Err(anyhow::anyhow!("must not be streamed"))),
        codec: Codec::Aac,
        kind: "song",
    });
    let sess = r.open("cached-1");
    let dc = r.e.disk_cache.clone().expect("cache");
    let mut pw = dc
        .begin_put(&sess.asset_id, &playback_cache_qualifier(&sess.codec, sess.sample_rate))
        .expect("put")
        .expect("writer");
    std::io::Write::write_all(&mut pw, b"0123456789").expect("write");
    pw.commit().expect("commit");
    let path = format!("/api/v1/playback/{}/audio", sess.id);
    let resp = r.call("GET", &path, "");
    assert_eq!((resp.status, resp.get("Content-Type")), (200, Some("audio/mp4")));
    assert_eq!(body_of(resp), b"0123456789");
    let resp = r.call_with("GET", &path, "", &[("range", "bytes=4-6")]);
    assert_eq!(resp.status, 206);
    assert_eq!(body_of(resp), b"456");
}

#[test]
fn audio_cache_miss_streams_while_caching_then_replays_from_cache() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c2 = calls.clone();
    let r = rig(SongProvider {
        stream: Arc::new(move |w| {
            c2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(w.write_all(b"fresh-from-upstream")?)
        }),
        codec: Codec::Aac,
        kind: "song",
    });
    let sess = r.open("miss-1");
    let path = format!("/api/v1/playback/{}/audio", sess.id);
    let resp = r.call("GET", &path, "");
    assert_eq!(resp.status, 200);
    assert_eq!(body_of(resp), b"fresh-from-upstream");
    let q = playback_cache_qualifier(&sess.codec, sess.sample_rate);
    let dc = r.e.disk_cache.clone().expect("cache");
    wait_for("the background download to commit", || {
        dc.path(&sess.asset_id, &q).is_some()
    });
    let resp = r.call("GET", &path, "");
    assert_eq!(body_of(resp), b"fresh-from-upstream");
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the replay must come from the cache"
    );
}

#[test]
fn audio_cache_miss_failure_before_any_byte_is_a_bad_gateway_and_caches_nothing() {
    let r = rig(SongProvider {
        stream: Arc::new(|_| Err(anyhow::anyhow!("upstream failed"))),
        codec: Codec::Aac,
        kind: "song",
    });
    let sess = r.open("miss-fail");
    let resp = r.call("GET", &format!("/api/v1/playback/{}/audio", sess.id), "");
    assert_eq!(resp.status, 502, "{}", String::from_utf8_lossy(resp.bytes()));
    assert!(String::from_utf8_lossy(resp.bytes()).contains("\"error\""));
    wait_for("the failed download to be dropped", || {
        r.e.disk_cache.as_ref().expect("cache").stats().1 == 0
    });
}

#[test]
fn audio_while_another_session_is_caching_the_same_track_streams_uncached() {
    let r = rig(song("direct"));
    let sess = r.open("busy-1");
    let q = playback_cache_qualifier(&sess.codec, sess.sample_rate);
    let hold =
        r.e.disk_cache
            .as_ref()
            .expect("cache")
            .begin_streaming_put(&sess.asset_id, &q)
            .expect("put")
            .expect("someone else owns the key");
    let resp = r.call("GET", &format!("/api/v1/playback/{}/audio", sess.id), "");
    assert_eq!(resp.status, 200);
    assert_eq!(body_of(resp), b"direct");
    hold.discard();
}

#[test]
fn alac_range_requests_during_a_download_in_progress() {
    let r = rig(SongProvider {
        stream: Arc::new(|_| Ok(())),
        codec: Codec::Alac,
        kind: "song",
    });
    let sess = r.open("alac-range");
    let q = playback_cache_qualifier(&sess.codec, sess.sample_rate);
    let spw =
        r.e.disk_cache
            .as_ref()
            .expect("cache")
            .begin_streaming_put(&sess.asset_id, &q)
            .expect("put")
            .expect("writer");
    spw.write(b"0123456789").expect("write");
    let path = format!("/api/v1/playback/{}/audio", sess.id);
    // A range past the downloaded bytes is 416 with the written length, so the player reloads.
    let resp = r.call_with("GET", &path, "", &[("range", "bytes=50-")]);
    assert_eq!((resp.status, resp.get("Content-Range")), (416, Some("bytes */10")));
    // An offset that is already on disk is a 206 that starts there; finish the download so the body ends.
    let spw2 = spw.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        let _ = spw2.commit();
    });
    let resp = r.call_with("GET", &path, "", &[("range", "bytes=4-")]);
    assert_eq!(resp.status, 206);
    assert!(resp.get("Content-Range").is_some_and(|c| c.starts_with("bytes 4-")));
    assert_eq!(body_of(resp), b"456789");
}

#[test]
fn a_touch_keeps_a_session_alive_and_an_unknown_one_is_404() {
    let r = rig(song(""));
    let sess = r.open("touch-1");
    assert_eq!(
        r.call("POST", &format!("/api/v1/playback/{}/touch", sess.id), "")
            .status,
        204
    );
    assert_eq!(r.call("POST", "/api/v1/playback/gone/touch", "").status, 404);
}

#[test]
fn an_mv_audio_stream_defers_its_headers_until_the_first_byte() {
    type Stream = Arc<dyn Fn(&mut dyn std::io::Write) -> anyhow::Result<()> + Send + Sync>;
    let cases: Vec<(&str, Stream, u16, &str, &str)> = vec![
        (
            "failure before bytes",
            Arc::new(|_| Err(anyhow::anyhow!("upstream failed"))),
            502,
            "\"error\":\"upstream failed\"",
            "application/json",
        ),
        (
            "successful stream",
            Arc::new(|w| Ok(w.write_all(b"audio")?)),
            200,
            "audio",
            "audio/mp4",
        ),
        (
            "failure after bytes",
            Arc::new(|w| {
                w.write_all(b"partial")?;
                Err(anyhow::anyhow!("upstream failed"))
            }),
            200,
            "partial",
            "audio/mp4",
        ),
    ];
    for (name, stream, status, body, ctype) in cases {
        let r = rig(SongProvider {
            stream,
            codec: Codec::Aac,
            kind: "mv",
        });
        let sess = r.open("mv-test");
        let resp = r.call("GET", &format!("/api/v1/playback/{}/audio", sess.id), "");
        assert_eq!(resp.status, status, "{name}");
        assert_eq!(resp.get("Content-Type"), Some(ctype), "{name}");
        let got = String::from_utf8_lossy(&body_of(resp)).into_owned();
        if status == 200 {
            assert_eq!(got, body, "{name}");
        } else {
            assert!(got.contains(body), "{name}: {got}");
        }
    }
}

#[test]
fn delete_playback_only_stops_the_owning_vlc_session() {
    for owner in ["released", "newer", ""] {
        let mut e = crate::engine::Engine::bare(20025);
        e.pm = Some(bad_apple_playback::Manager::new_with_provider(Arc::new(song(""))));
        e.vlc = Some(Arc::new(bad_apple_vlc::Player::closed(80)));
        let e = Arc::new(e);
        let mut app = crate::app::App::new(20025);
        crate::handlers::register_all(&e, &mut app.mux, None);
        e.vlc_gate.set(owner);
        let pending = e.vlc_loads.begin();
        let resp = app.handle(crate::app::test_request(
            "DELETE",
            "/api/v1/playback/released",
            "127.0.0.1",
        ));
        assert_eq!(resp.status, 204, "owner={owner}");
        assert!(
            !e.vlc_gate.owns("released"),
            "released session still owns native playback"
        );
        if owner == "newer" {
            assert!(e.vlc_gate.owns("newer"), "a late DELETE cleared the newer player");
        }
        // An unrelated pending load is not cancelled by the DELETE.
        let ran = e.vlc_loads.run_if_current::<()>(pending, || Ok(()));
        assert!(
            matches!(ran, Some(Ok(()))),
            "DELETE cancelled an unrelated pending load"
        );
    }
}
