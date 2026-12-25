//! `evict_test.go`, `license_wrappers_test.go`, `license_cache_test.go` and `fairplay_test.go`.

use std::io::{self, Cursor};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_core::pipeline::Decryptor;
use bad_apple_core::{NetError, UnexpectedEof};
use bad_apple_hls::Media;
use bad_apple_http::{HttpGet, HttpResponse};
use bad_apple_mp4::{DecodeFlags, Fragment, InitSegment, SYNC_SAMPLE_FLAGS, Sample, decode_file};
use bad_apple_streams::aacstream::cache::{mv_segment_cache, segment_cache};
use bad_apple_streams::aacstream::download::set_mv_client;
use bad_apple_streams::aacstream::keycache::KeyAndIv;
use bad_apple_streams::aacstream::license::{cache_key_for, key_cache};

use super::license::*;

/// The segment caches and the segment client are process-wide: tests that use them take turns, each with its own cache
/// directories (nothing here may touch the real ones).
static SERIAL: Mutex<()> = Mutex::new(());

struct Env {
    _g: MutexGuard<'static, ()>,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

impl Env {
    fn new(client: Arc<dyn HttpGet>) -> Env {
        let g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dirs = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        segment_cache().set_dir(dirs.0.path().to_path_buf());
        mv_segment_cache().set_dir(dirs.1.path().to_path_buf());
        segment_cache().clear().unwrap();
        mv_segment_cache().clear().unwrap();
        set_mv_client(client);
        Env { _g: g, _dirs: dirs }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        set_mv_client(Arc::new(bad_apple_http::Client::mv()));
    }
}

/// Answers every request with `<path>`, the way the Go test server does.
struct Echo;

impl HttpGet for Echo {
    fn get(&self, _: &Context, url: &str, _: &[(&str, &str)]) -> Result<HttpResponse> {
        let p = url.trim_start_matches("http://fake/");
        Ok(HttpResponse {
            status: 200,
            body: Box::new(Cursor::new(format!("<{p}>").into_bytes())),
        })
    }
}

/// Every request fails.
struct Down;

impl HttpGet for Down {
    fn get(&self, _: &Context, _: &str, _: &[(&str, &str)]) -> Result<HttpResponse> {
        Err(anyhow::Error::new(NetError("connection refused".into())))
    }
}

fn cancelled() -> Context {
    let (ctx, cancel) = Context::background().with_cancel();
    cancel.cancel();
    ctx
}

// ── evict_test.go and the evict part of license_wrappers_test.go ──

#[test]
fn a_key_is_evicted_only_for_an_error_from_decrypting() {
    let live = Context::background();
    let dead = cancelled();
    let wrapped = |prefix: &str, e: anyhow::Error| bad_apple_core::wrap(prefix, e);
    let closed = || anyhow::Error::from(bad_apple_core::pipe::err_closed_pipe());
    let cases: Vec<(&str, &Context, Option<anyhow::Error>, bool)> = vec![
        ("success", &live, None, false),
        ("no error", &live, None, false),
        (
            "decrypt failure",
            &live,
            Some(anyhow!("sample decrypt: bad padding")),
            true,
        ),
        (
            "a real decrypt error",
            &live,
            Some(anyhow!("decrypt fragment: cipher: invalid")),
            true,
        ),
        ("user skipped", &dead, Some(anyhow!("anything")), false),
        (
            "cancelled request",
            &dead,
            Some(anyhow!("decrypt fragment: bad")),
            false,
        ),
        (
            "canceled error",
            &live,
            Some(wrapped("write", bad_apple_core::context::CtxError::Canceled.into())),
            false,
        ),
        ("downstream closed", &live, Some(wrapped("copy", closed())), false),
        ("closed downstream", &live, Some(closed()), false),
        (
            "short download",
            &live,
            Some(wrapped("read fragment", UnexpectedEof.into())),
            false,
        ),
        (
            "network error",
            &live,
            Some(wrapped("fetch", NetError("i/o timeout".into()).into())),
            false,
        ),
    ];
    for (name, ctx, err, want) in cases {
        assert_eq!(should_evict_key(ctx, err.as_ref()), want, "{name}");
    }
}

// ── license_wrappers_test.go ──

/// A tiny unencrypted fMP4: an init segment and `n` one-sample fragments.
fn clear_stream(n: u32) -> Vec<u8> {
    let mut init = InitSegment::create_empty();
    init.add_empty_track(44100, "audio", "und");
    let mut buf = init.encode_to_vec().unwrap();
    for i in 1..=n {
        let mut f = Fragment::create(i, 1);
        f.add_full_sample(
            Sample {
                flags: SYNC_SAMPLE_FLAGS,
                dur: 1024,
                size: 4,
                composition_time_offset: 0,
            },
            u64::from(i * 1024),
            &[1, 2, 3, 4],
        );
        buf.extend(f.encode_to_vec().unwrap());
    }
    buf
}

fn count_fragments(b: &[u8]) -> usize {
    let f = decode_file(&mut Cursor::new(b), DecodeFlags::default()).expect("output is not a valid fMP4");
    f.segments.iter().map(|s| s.fragments.len()).sum()
}

#[test]
fn the_passthrough_decryptor_keeps_every_fragment() {
    let ctx = Context::background();
    let mut out = Vec::new();
    passthrough_decryptor()
        .decrypt(&ctx, &mut Cursor::new(clear_stream(3)), &mut out)
        .unwrap();
    assert_eq!(count_fragments(&out), 3);
    assert!(
        passthrough_decryptor()
            .decrypt(&ctx, &mut Cursor::new(b"not mp4".to_vec()), &mut io::sink())
            .is_err(),
        "garbage input must be an error"
    );
}

#[test]
fn the_fairplay_decryptor_passes_clear_fragments_and_reports_garbage_evicting_the_key() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (kid, prefix) = ("kid-x", "skd://x");
    let d = FairplayDecryptor::with_key(b"0123456789abcdef".to_vec(), vec![0; 16], kid, prefix);
    let ctx = Context::background();
    let mut out = Vec::new();
    d.decrypt(&ctx, &mut Cursor::new(clear_stream(2)), &mut out).unwrap();
    assert_eq!(count_fragments(&out), 2);

    let key = cache_key_for(kid, prefix);
    key_cache().store(
        &key,
        KeyAndIv {
            key: vec![1; 16],
            iv: vec![0; 16],
        },
    );
    // Seven bytes are a stream cut short: an error, and no key problem (as in Go).
    assert!(
        d.decrypt(&ctx, &mut Cursor::new(b"garbage".to_vec()), &mut io::sink())
            .is_err(),
        "a stream that is not an fMP4 must be an error"
    );
    assert!(key_cache().load(&key).is_some(), "a short stream keeps the key");
    // Sixty-odd boxes and never a moov is a decrypt-side failure: the key is evicted.
    let junk: Vec<u8> = (0..70)
        .flat_map(|_| {
            let mut b = 8u32.to_be_bytes().to_vec();
            b.extend(b"free");
            b
        })
        .collect();
    assert!(d.decrypt(&ctx, &mut Cursor::new(junk), &mut io::sink()).is_err());
    assert!(key_cache().load(&key).is_none(), "and the cached key is evicted");
}

/// A key is not evicted when the input failed in transport: that says nothing about the key.
#[test]
fn a_failed_download_does_not_evict_the_cached_key() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (kid, prefix) = ("kid-net", "skd://net");
    let d = FairplayDecryptor::with_key(b"0123456789abcdef".to_vec(), vec![0; 16], kid, prefix);
    let key = cache_key_for(kid, prefix);
    key_cache().store(
        &key,
        KeyAndIv {
            key: vec![1; 16],
            iv: vec![0; 16],
        },
    );
    struct Failing(Vec<u8>, usize);
    impl io::Read for Failing {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            if self.1 >= self.0.len() {
                return Err(io::Error::other(NetError("i/o timeout".into())));
            }
            let n = b.len().min(self.0.len() - self.1);
            b[..n].copy_from_slice(&self.0[self.1..self.1 + n]);
            self.1 += n;
            Ok(n)
        }
    }
    let stream = clear_stream(2);
    // Cut inside the second fragment, then fail as a dropped connection does.
    let cut = stream[..stream.len() - 10].to_vec();
    let e = d
        .decrypt(&Context::background(), &mut Failing(cut, 0), &mut io::sink())
        .unwrap_err();
    assert!(
        bad_apple_core::is::<NetError>(&e),
        "the network error must stay visible: {e}"
    );
    assert!(key_cache().load(&key).is_some(), "a network failure keeps the key");
    key_cache().delete(&key);
}

fn media() -> Media {
    Media {
        init_url: "http://fake/fp-init".into(),
        segment_urls: ["fp-s0", "fp-s1", "fp-s2"]
            .iter()
            .map(|s| format!("http://fake/{s}"))
            .collect(),
        segment_durations: vec![10.0, 10.0, 10.0],
        encryption: None,
    }
}

#[test]
fn the_seekable_source_streams_in_order_and_seeks() {
    let _e = Env::new(Arc::new(Echo));
    let src = hls_seekable_source(&media());
    let mut out = Vec::new();
    src.stream(&Context::background(), &mut out).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "<fp-init><fp-s0><fp-s1><fp-s2>");
    let (from, actual) = src.as_seekable().expect("seekable").source_from(15.0);
    assert!(
        (0.0..=15.0).contains(&actual),
        "a seek may start at or before the target, got {actual}"
    );
    let mut tail = Vec::new();
    from.stream(&Context::background(), &mut tail).unwrap();
    let tail = String::from_utf8(tail).unwrap();
    assert!(
        tail.starts_with("<fp-init>") && tail.ends_with("<fp-s2>"),
        "{tail} (actual start {actual})"
    );
}

#[test]
fn the_mv_video_source_streams_seeks_exactly_and_reports_segment_times() {
    let _e = Env::new(Arc::new(Echo));
    let src = hls_mv_video_source(&media());
    let mut out = Vec::new();
    src.stream(&Context::background(), &mut out).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "<fp-init><fp-s0><fp-s1><fp-s2>");
    let seekable = src.as_seekable().expect("seekable");
    let (from, actual) = seekable.source_from(12.0);
    assert_eq!(actual, 10.0, "an exact seek starts at the segment boundary");
    let mut tail = Vec::new();
    from.stream(&Context::background(), &mut tail).unwrap();
    assert_eq!(String::from_utf8(tail).unwrap(), "<fp-init><fp-s1><fp-s2>");
    let timings = seekable.as_segment_timing().expect("timings").segment_timings();
    assert_eq!(timings, vec![0.0, 10.0, 20.0]);
}

#[test]
fn a_direct_seek_needs_an_init_segment_and_a_segment_to_land_in() {
    let _e = Env::new(Arc::new(Down));
    let no_init = Media {
        init_url: String::new(),
        segment_urls: vec!["http://127.0.0.1:1/s0".into()],
        segment_durations: vec![10.0],
        encryption: None,
    };
    let src = hls_mv_video_source(&no_init);
    let direct = src.as_seekable().and_then(|s| s.as_direct()).expect("direct");
    let ctx = Context::background();
    assert!(
        direct.direct_source_from(&ctx, 3.0).is_err(),
        "a playlist with no init segment cannot plan a fragment-level seek"
    );
    let past = Media {
        init_url: "http://127.0.0.1:1/i".into(),
        ..no_init
    };
    let src = hls_mv_video_source(&past);
    let direct = src.as_seekable().and_then(|s| s.as_direct()).expect("direct");
    assert!(
        direct.direct_source_from(&ctx, 999.0).is_err(),
        "a seek past the end must be refused"
    );
}

#[test]
fn the_sources_stop_when_cancelled() {
    let _e = Env::new(Arc::new(Down));
    let med = Media {
        init_url: "http://127.0.0.1:1/fp-init".into(),
        segment_urls: (0..3).map(|i| format!("http://127.0.0.1:1/fp-s{i}")).collect(),
        segment_durations: vec![10.0; 3],
        encryption: None,
    };
    let ctx = cancelled();
    assert!(
        hls_seekable_source(&med).stream(&ctx, &mut io::sink()).is_err(),
        "a cancelled download"
    );
    assert!(
        hls_mv_video_source(&med).stream(&ctx, &mut io::sink()).is_err(),
        "a cancelled MV download"
    );
}

#[test]
fn a_failed_licence_is_wrapped_and_returns_no_decryptor() {
    let req = LicenseRequest {
        asset_id: "a".into(),
        kid_base64: "AAAAAAAAAAAAAAAAAAAAAA".into(),
        uri_prefix: "skd://x".into(),
        token: "t".into(),
        media_user_token: "m".into(),
    };
    let e = match new_provider().open(&cancelled(), &req) {
        Ok(_) => panic!("a cancelled licence request must fail"),
        Err(e) => e,
    };
    assert!(e.to_string().contains("fairplay licence"), "{e}");
}

#[test]
fn warming_the_licence_pool_returns_when_cancelled() {
    warm_license_pool(&cancelled());
}

// ── license_cache_test.go and fairplay_test.go ──

#[test]
fn invalidating_a_key_clears_it_and_is_idempotent() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (kid, uri) = ("fp-test-kid", "fp-test-uri");
    let key = cache_key_for(kid, uri);
    key_cache().store(
        &key,
        KeyAndIv {
            key: vec![9; 16],
            iv: vec![0; 16],
        },
    );
    bad_apple_streams::aacstream::license::invalidate_key(kid, uri);
    assert!(key_cache().load(&key).is_none(), "the key is gone");
    // On an absent key, twice: must not panic.
    bad_apple_streams::aacstream::license::invalidate_key(kid, uri);
    bad_apple_streams::aacstream::license::invalidate_key(kid, uri);
}

#[test]
fn an_error_closing_a_pipe_reaches_the_reader() {
    let sentinel = "intentional decrypt error";
    let (mut r, w) = bad_apple_core::pipe::pipe();
    w.close_with_error(anyhow!(sentinel));
    let mut buf = [0u8; 4];
    let e = io::Read::read(&mut r, &mut buf).unwrap_err();
    assert!(
        e.to_string().contains(sentinel),
        "error not propagated through the pipe: {e}"
    );
}

#[test]
fn the_provider_constructor_returns_a_provider_and_the_request_has_its_five_fields() {
    let _p: Arc<dyn LicenseProvider> = new_provider();
    // The field set is part of the frozen contract with the apple layer: building one by name pins it at compile time.
    let LicenseRequest {
        asset_id,
        kid_base64,
        uri_prefix,
        token,
        media_user_token,
    } = LicenseRequest {
        asset_id: "123".into(),
        kid_base64: "kid==".into(),
        uri_prefix: "skd://k".into(),
        token: "tok".into(),
        media_user_token: "mut".into(),
    };
    assert_eq!(
        [asset_id, kid_base64, uri_prefix, token, media_user_token],
        ["123", "kid==", "skd://k", "tok", "mut"]
    );
}

#[test]
fn the_decrypt_stage_calls_the_decryptor_with_the_stages_reader_and_writer() {
    struct Copy(Mutex<bool>);
    impl Decryptor for Copy {
        fn decrypt(&self, _: &Context, r: &mut dyn io::Read, w: &mut dyn io::Write) -> Result<()> {
            *self.0.lock().unwrap() = true;
            io::copy(r, w)?;
            Ok(())
        }
    }
    let dec = Arc::new(Copy(Mutex::new(false)));
    let stage = bad_apple_core::pipeline::decrypt_stage(dec.clone());
    let mut out = Vec::new();
    stage
        .process(&Context::background(), &mut Cursor::new(b"cipher".to_vec()), &mut out)
        .unwrap();
    assert!(*dec.0.lock().unwrap(), "Decrypt was not called");
    assert_eq!(out, b"cipher");
}
