//! Ports of the Go `handlers_misc_test.go`: the VLC sources, export rejections, token and session helpers, and start-up pieces.

use std::sync::Arc;

use bad_apple_vlc::Source;

use crate::engine::Engine;
use crate::handlers::vlc::{AwaitErr, await_vlc_source, open_vlc_source};
use crate::testutil::{SongProvider, rig, song, wait_for};

fn read_all(src: &dyn Source) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 64];
    loop {
        match src.read(&mut buf) {
            Ok(0) | Err(_) => return out,
            Ok(n) => out.extend_from_slice(&buf[..n]),
        }
    }
}

// ── where the player reads a track from ──

#[test]
fn open_vlc_source_without_a_disk_cache_falls_back_to_http() {
    let e = Arc::new(Engine::bare(20025));
    // (nil, nil) so the caller streams over loopback HTTP.
    assert!(open_vlc_source(&e, "id", "asset", "q").expect("ok").is_none());
}

#[test]
fn open_vlc_source_reads_a_committed_file() {
    let r = rig(SongProvider {
        stream: Arc::new(|_| Err(anyhow::anyhow!("must not download"))),
        codec: bad_apple_core::pipeline::Codec::Aac,
        kind: "song",
    });
    let dc = r.e.disk_cache.clone().expect("cache");
    let mut pw = dc.begin_put("asset", "q").expect("put").expect("writer");
    std::io::Write::write_all(&mut pw, b"0123456789").expect("write");
    pw.commit().expect("commit");
    let src = open_vlc_source(&r.e, "id", "asset", "q")
        .expect("ok")
        .expect("a source");
    assert_eq!(src.size(), 10);
    src.abort(); // reads of a finished file never block: abort is a no-op
    src.seek(3).expect("seek");
    let mut buf = [0u8; 4];
    assert_eq!(src.read(&mut buf).expect("read"), 4);
    assert_eq!(&buf, b"3456");
    src.close();
}

#[test]
fn open_vlc_source_starts_a_download_and_streams_it_while_it_grows() {
    let r = rig(song("downloaded-track"));
    let sess = r.open("dl-1");
    let src = open_vlc_source(&r.e, &sess.id, &sess.asset_id, "aac")
        .expect("ok")
        .expect("a source");
    let dc = r.e.disk_cache.clone().expect("cache");
    wait_for("the download to commit", || dc.path(&sess.asset_id, "aac").is_some());
    assert_eq!(read_all(&*src), b"downloaded-track");
    src.close();
}

#[test]
fn open_vlc_source_joins_a_download_already_in_progress() {
    let r = rig(SongProvider {
        stream: Arc::new(|_| Err(anyhow::anyhow!("must not start a second download"))),
        codec: bad_apple_core::pipeline::Codec::Aac,
        kind: "song",
    });
    let dc = r.e.disk_cache.clone().expect("cache");
    let spw = dc.begin_streaming_put("asset", "q").expect("put").expect("writer");
    spw.write(b"partial").expect("write");
    let src = open_vlc_source(&r.e, "id", "asset", "q")
        .expect("ok")
        .expect("a source");
    src.abort();
    src.close();
    spw.discard();
}

#[test]
fn open_vlc_source_falls_back_when_a_plain_precache_holds_the_key() {
    let r = rig(song(""));
    let dc = r.e.disk_cache.clone().expect("cache");
    let _pw = dc
        .begin_put("asset", "q")
        .expect("put")
        .expect("a non-streaming writer owns the key");
    // (nil, nil) so the caller streams uncached.
    assert!(open_vlc_source(&r.e, "id", "asset", "q").expect("ok").is_none());
}

// The engine's port speaks only TLS, so a load that cannot have a source waits for one instead of handing libvlc a URL.
#[test]
fn await_vlc_source_waits_for_a_plain_precache_to_commit() {
    let r = rig(SongProvider {
        stream: Arc::new(|_| Err(anyhow::anyhow!("must not start a download"))),
        codec: bad_apple_core::pipeline::Codec::Aac,
        kind: "song",
    });
    let dc = r.e.disk_cache.clone().expect("cache");
    let mut pw = dc.begin_put("asset", "q").expect("put").expect("writer");
    let h = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(250));
        std::io::Write::write_all(&mut pw, b"committed bytes").expect("write");
        pw.commit().expect("commit");
    });
    let ctx = bad_apple_core::context::Context::background();
    let src = await_vlc_source(&r.e, &ctx, "id", "asset", "q", std::time::Duration::from_secs(10))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(src.size(), "committed bytes".len() as i64, "the committed file");
    src.close();
    h.join().unwrap();
}

#[test]
fn await_vlc_source_gives_up_at_its_limit_and_without_a_disk_cache_says_so() {
    let r = rig(song(""));
    let dc = r.e.disk_cache.clone().expect("cache");
    let _pw = dc.begin_put("asset", "q").expect("put").expect("writer");
    let ctx = bad_apple_core::context::Context::background();
    let err = await_vlc_source(&r.e, &ctx, "id", "asset", "q", std::time::Duration::from_millis(150))
        .err()
        .expect("no source while the precache holds the key");
    assert!(matches!(err, AwaitErr::Timeout), "{err}");
    let bare = Arc::new(Engine::bare(20025));
    let err = await_vlc_source(&bare, &ctx, "id", "asset", "q", std::time::Duration::from_secs(1))
        .err()
        .expect("no cache");
    assert!(matches!(err, AwaitErr::NoDiskCache), "{err}");
}

// ── export: what is rejected before any work is queued ──

struct ExportRig {
    r: crate::testutil::Rig,
    root: tempfile::TempDir,
}

fn export_rig(roots: bool) -> ExportRig {
    let root = tempfile::tempdir().expect("tempdir");
    let sess = tempfile::tempdir().expect("tempdir");
    let mut e = Engine::bare(20025);
    e.export = Some(bad_apple_export::Manager::new(
        None,
        None,
        bad_apple_export::Options {
            output_roots: if roots {
                vec![root.path().to_string_lossy().into_owned()]
            } else {
                Vec::new()
            },
            ..Default::default()
        },
    ));
    let session = Arc::new(bad_apple_drm::session::SessionManager::new(sess.path()));
    e.session = Some(session);
    std::mem::forget(sess); // the session folder lives as long as the process; the test is short
    let e = Arc::new(e);
    let mut app = crate::app::App::new(e.port);
    crate::handlers::register_all(&e, &mut app.mux, None);
    let r = crate::testutil::Rig {
        e,
        app,
        _dir: tempfile::tempdir().expect("tempdir"),
    };
    ExportRig { r, root }
}

impl Drop for ExportRig {
    fn drop(&mut self) {
        if let Some(em) = &self.r.e.export {
            em.stop();
        }
    }
}

#[test]
fn export_priority_bad_request_and_not_found() {
    let t = export_rig(false);
    for body in ["", "{}", r#"{"priority":"high"}"#, "not json"] {
        assert_eq!(
            t.r.call("POST", "/api/v1/export/x/priority", body).status,
            400,
            "body {body:?}"
        );
    }
    assert_eq!(
        t.r.call("POST", "/api/v1/export/nope/priority", r#"{"priority":3}"#)
            .status,
        404
    );
}

#[test]
fn export_create_needs_credentials() {
    let t = export_rig(false);
    assert_eq!(t.r.call("POST", "/api/v1/export", r#"{"assetId":"1"}"#).status, 401);
    // A token without a media-user token is not enough.
    assert_eq!(
        t.r.call("POST", "/api/v1/export", r#"{"assetId":"1","token":"t"}"#)
            .status,
        401
    );
}

#[test]
fn export_create_rejects_bad_requests() {
    let t = export_rig(true);
    t.r.e.set_token("dev-token");
    let outside = tempfile::tempdir().expect("tempdir"); // a real directory, but not one of the allowed roots
    let pad = "x".repeat(70 << 10);
    for (name, body) in [
        ("not json", "nope".to_owned()),
        ("no asset id", r#"{"token":"t","mut":"m"}"#.to_owned()),
        (
            "output dir off limits",
            format!(
                r#"{{"assetId":"1","token":"t","mut":"m","outputDir":"{}"}}"#,
                outside.path().display()
            ),
        ),
        (
            "ffmpeg is not ffmpeg",
            r#"{"assetId":"1","token":"t","mut":"m","options":{"ffmpegPath":"/bin/ls"}}"#.to_owned(),
        ),
        (
            "vlc is not vlc",
            r#"{"assetId":"1","token":"t","mut":"m","options":{"vlcPath":"/bin/ls"}}"#.to_owned(),
        ),
        ("body over 64 KB", format!(r#"{{"assetId":"1","pad":"{pad}"}}"#)),
    ] {
        let r = t.r.call("POST", "/api/v1/export", &body);
        assert_eq!(r.status, 400, "{name}: {}", String::from_utf8_lossy(r.bytes()));
    }
}

#[test]
fn export_create_after_the_queue_closed_is_rejected() {
    let t = export_rig(true);
    t.r.e.set_token("dev-token");
    t.r.e.export.as_ref().expect("em").stop();
    // Lossless and Atmos are asked for, but this build has no DRM: the request is downgraded, then refused because the
    // queue is closed, which is the one outcome that needs no worker (and so no network).
    let body = serde_json::json!({
        "assetId":"1","token":"t","mut":"m","outputDir":t.root.path(),
        "capabilities":{"lossless":true,"atmos":true}
    })
    .to_string();
    let r = t.r.call("POST", "/api/v1/export", &body);
    assert_eq!(r.status, 400);
    assert!(
        String::from_utf8_lossy(r.bytes()).contains("closed"),
        "{}",
        String::from_utf8_lossy(r.bytes())
    );
}

#[test]
fn export_job_lookups_for_unknown_ids() {
    let t = export_rig(true);
    let r = t.r.call("GET", "/api/v1/export", "");
    assert_eq!((r.status, r.bytes()), (200, &b"[]\n"[..]));
    for (m, p) in [("GET", "/api/v1/export/nope"), ("DELETE", "/api/v1/export/nope")] {
        assert_eq!(t.r.call(m, p, "").status, 404, "{m} {p}");
    }
}

#[test]
fn export_retry_needs_credentials_then_reports_unknown_jobs() {
    let t = export_rig(true);
    assert_eq!(t.r.call("POST", "/api/v1/export/nope/retry", "").status, 401);
    t.r.e.set_token("dev-token");
    let dir = t.r.e.session.as_ref().expect("session").base_dir().to_path_buf();
    std::fs::write(dir.join("MUSIC_TOKEN"), "mut-from-file\n").expect("write");
    assert_eq!(t.r.call("POST", "/api/v1/export/nope/retry", "").status, 404);
}

// ── token and session helpers ──

#[test]
fn accept_language_is_reduced_to_the_first_tag() {
    for (header, want) in [
        ("", "en-US"),
        ("fr-FR", "fr-FR"),
        ("de-DE,de;q=0.9,en;q=0.8", "de-DE"),
        ("ja;q=0.9", "ja"),
        ("  pt-BR  , en", "pt-BR"),
        (";q=0.5", "en-US"),
        (",en", "en-US"),
        ("en-GB;q=0.7,fr;q=0.5,*;q=0", "en-GB"),
    ] {
        let mut r = crate::app::test_request("GET", "/", "h");
        if !header.is_empty() {
            r.headers.push(("accept-language".into(), header.into()));
        }
        assert_eq!(super::lang(&r), want, "Accept-Language {header:?}");
    }
}

#[test]
fn the_media_user_token_and_storefront_come_from_the_session_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut e = Engine::bare(20025);
    e.session = Some(Arc::new(bad_apple_drm::session::SessionManager::new(dir.path())));
    assert!(
        e.media_user_token().is_empty() && e.storefront().is_empty(),
        "no files, no values"
    );
    std::fs::write(dir.path().join("MUSIC_TOKEN"), "file-mut\n").expect("write");
    std::fs::write(dir.path().join("STOREFRONT_ID"), "143444-2,31\n").expect("write");
    assert_eq!(e.media_user_token(), "file-mut");
    assert_eq!(e.storefront(), "143444", "the platform suffix is stripped");
    assert_eq!(
        e.music_user_token(),
        "file-mut",
        "without a web token the session file is the Music-User-Token"
    );
    e.set_music_user_token("web-mut");
    assert_eq!(
        e.music_user_token(),
        "web-mut",
        "the web player's token wins over the file"
    );
    assert_eq!(
        e.web_music_token(),
        "web-mut",
        "only what the page supplied, never the files"
    );
    e.set_music_user_token("");
    e.set_token("");
    assert_eq!(
        (e.music_user_token().as_str(), e.token().as_str()),
        ("web-mut", ""),
        "an empty token is ignored"
    );
}

#[test]
fn tokens_survive_concurrent_use() {
    let e = Arc::new(Engine::bare(20025));
    let hs: Vec<_> = (0..8)
        .map(|_| {
            let e = e.clone();
            std::thread::spawn(move || {
                for _ in 0..200 {
                    e.set_token("dev");
                    e.set_music_user_token("mut");
                    let _ = (e.token(), e.music_user_token(), e.web_music_token());
                }
            })
        })
        .collect();
    for h in hs {
        h.join().expect("thread");
    }
    assert_eq!((e.token().as_str(), e.music_user_token().as_str()), ("dev", "mut"));
}

#[test]
fn export_roots_default_to_home_and_honour_the_environment() {
    use std::ffi::OsString;
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let get = |roots: Option<&'static str>| {
        move |k: &str| -> Option<OsString> {
            match k {
                "ADAM_EXPORT_ROOTS" => roots.map(OsString::from),
                k if k == home => Some(OsString::from("/home/u")),
                _ => None,
            }
        }
    };
    assert_eq!(crate::assemble::export_roots_from(&get(Some(""))), ["/home/u"]);
    assert_eq!(crate::assemble::export_roots_from(&get(None)), ["/home/u"]);
    let sep = if cfg!(windows) { ';' } else { ':' };
    let list: &'static str = Box::leak(format!("/a{sep}/b").into_boxed_str());
    assert_eq!(crate::assemble::export_roots_from(&get(Some(list))), ["/a", "/b"]);
}

#[cfg(unix)]
#[test]
fn the_private_temp_dir_is_private() {
    let dir = crate::assemble::private_temp_dir();
    let md = std::fs::metadata(&dir).expect("stat");
    assert!(md.is_dir());
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&md.permissions()) & 0o077,
        0,
        "it holds the Apple session"
    );
}

#[test]
fn the_picked_export_roots_are_read_from_the_file_electron_writes() {
    // `ADAM_EXPORT_PICKED` names the file; relative lines and blanks are dropped.
    let d = tempfile::tempdir().expect("tempdir");
    let f = d.path().join("picked.txt");
    let abs = d.path().join("music");
    std::fs::write(
        &f,
        format!("{}\n\n  relative/dir  \n  {}  \n", abs.display(), abs.display()),
    )
    .expect("write");
    let got = crate::assemble::picked_export_roots_from(Some(f.as_os_str().to_owned()));
    assert_eq!(
        got,
        [abs.to_string_lossy().into_owned(), abs.to_string_lossy().into_owned()]
    );
    assert!(crate::assemble::picked_export_roots_from(None).is_empty());
    assert!(crate::assemble::picked_export_roots_from(Some(d.path().join("missing").into_os_string())).is_empty());
}

// ── start-up pieces ──

#[test]
fn load_config_reports_missing_and_malformed_files_and_defaults_the_storefront() {
    let d = tempfile::tempdir().expect("tempdir");
    assert!(
        crate::assemble::load_config(d.path()).is_err(),
        "a missing config.yaml was not reported"
    );
    std::fs::write(d.path().join("config.yaml"), "storefront: [unterminated").expect("write");
    assert!(
        crate::assemble::load_config(d.path()).is_err(),
        "malformed YAML was accepted"
    );
    std::fs::write(d.path().join("config.yaml"), "storefront: gb\nlanguage: en-GB\n").expect("write");
    let c = crate::assemble::load_config(d.path()).expect("valid config");
    assert_eq!((c.storefront.as_str(), c.language.as_str()), ("gb", "en-GB"));
    for sf in ["", "usa", "u"] {
        std::fs::write(d.path().join("config.yaml"), format!("storefront: \"{sf}\"\n")).expect("write");
        assert_eq!(
            crate::assemble::load_config(d.path()).expect("config").storefront,
            "us",
            "storefront {sf:?}"
        );
    }
}

#[test]
fn streaming_media_never_hangs_on_a_closed_context() {
    use bad_apple_core::context::Context;
    // A client that already left gets nothing, not a 502.
    let (ctx, cancel) = Context::background().with_cancel();
    cancel.cancel();
    let r = crate::stream::stream_media(&ctx, "audio/mp4", |_| Err("pipe closed".into()));
    assert_eq!((r.status, r.bytes().len()), (200, 0));
    let r = crate::stream::stream_media(&Context::background(), "audio/mp4", |_| Err("upstream down".into()));
    assert_eq!(r.status, 502, "a failure before any byte");
}

/// A provider whose one song is a binaural render: the track says `spatial` and its bytes are `payload`.
struct Binaural {
    spatial: &'static str,
    payload: &'static [u8],
}

impl bad_apple_core::media::Provider for Binaural {
    fn open(
        &self,
        _: &bad_apple_core::context::Context,
        _: &bad_apple_core::media::OpenRequest,
    ) -> anyhow::Result<bad_apple_core::media::Session> {
        use bad_apple_core::media::Track;
        use bad_apple_core::pipeline::{Codec, Stream, StreamKind};
        struct Src(&'static [u8]);
        impl bad_apple_core::pipeline::Source for Src {
            fn stream(&self, _: &bad_apple_core::context::Context, w: &mut dyn std::io::Write) -> anyhow::Result<()> {
                Ok(w.write_all(self.0)?)
            }
        }
        let src: Arc<dyn bad_apple_core::pipeline::Source> = Arc::new(Src(self.payload));
        Ok(bad_apple_core::media::Session {
            kind: "song".into(),
            tracks: vec![Track {
                kind: StreamKind::Audio,
                codec: Codec::Atmos,
                codec_string: String::new(),
                sample_rate: 48000,
                bit_depth: 32,
                bit_rate: 0,
                channel_count: 2,
                codec_mime_type: String::new(),
                spatial_audio: self.spatial.into(),
                open: Arc::new(move |_| Ok(Stream::new(src.clone()))),
            }],
            ..Default::default()
        })
    }
}

/// A binaural render is streamed live under its own content type, never put in the disk cache (where it would be taken for
/// the plain track) and not seekable.
#[test]
fn a_binaural_render_is_streamed_live_and_never_cached() {
    for (spatial, ctype) in [("binaural-lossless", "audio/wav"), ("binaural", "audio/mp4")] {
        let r = rig(Binaural {
            spatial,
            payload: b"RENDERED",
        });
        let sess = r.open("atmos-1");
        let resp = r.call("GET", &format!("/api/v1/playback/{}/audio", sess.id), "");
        assert_eq!(resp.status, 200, "{spatial}");
        let got = resp
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.clone());
        assert_eq!(got.as_deref(), Some(ctype), "{spatial}");
        assert_eq!(crate::testutil::body_of(resp), b"RENDERED");
        let dc = r.e.disk_cache.clone().expect("cache");
        for q in ["atmos", "aac", "alac"] {
            assert!(dc.get("atmos-1", q).is_none(), "{spatial}: cached under {q}");
        }
    }
}
