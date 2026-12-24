//! `streaming_test.go`, `mvlookahead_test.go`, `segment_fetch_test.go`, the downloader tests of `cache_disk_test.go` and
//! the MV decrypted-cache test.
//!
//! The Go tests run an `httptest` server; these use a fake client with the same handlers (a real socket adds nothing to
//! what is under test: ordering, concurrency, cancellation, caching and range handling).

use std::io::{Cursor, Write};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_http::{HttpGet, HttpResponse};

use super::cache::*;
use super::download::*;
use super::license::stable_cache_key;
use super::mvdec::*;
use super::tests::serial;

type Handler = dyn Fn(&Context, &str, &[(&str, &str)]) -> Result<HttpResponse> + Send + Sync;

struct Fake(Box<Handler>);

impl HttpGet for Fake {
    fn get(&self, ctx: &Context, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
        (self.0)(ctx, url, headers)
    }
}

fn ok(body: impl Into<Vec<u8>>) -> Result<HttpResponse> {
    Ok(HttpResponse {
        status: 200,
        body: Box::new(Cursor::new(body.into())),
    })
}

fn path(url: &str) -> &str {
    url.strip_prefix("http://fake").unwrap_or(url)
}

/// Waits until `ctx` ends, as a handler that never answers does.
fn block_until_done(ctx: &Context) -> Result<HttpResponse> {
    while ctx.err().is_none() {
        std::thread::sleep(Duration::from_millis(5));
    }
    Err(anyhow!("canceled"))
}

/// Installs a fake client and temporary cache directories for the duration of a test.
pub(super) struct Env {
    _g: std::sync::MutexGuard<'static, ()>,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
    old_mv: i64,
}

impl Env {
    pub(super) fn new(
        handler: impl Fn(&Context, &str, &[(&str, &str)]) -> Result<HttpResponse> + Send + Sync + 'static,
    ) -> Env {
        Env::with_client(Arc::new(Fake(Box::new(handler))))
    }

    pub(super) fn with_client(client: Arc<dyn HttpGet>) -> Env {
        let g = serial();
        let dirs = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        segment_cache().set_dir(dirs.0.path().to_path_buf());
        mv_segment_cache().set_dir(dirs.1.path().to_path_buf());
        segment_cache().clear().unwrap();
        mv_segment_cache().clear().unwrap();
        let old_mv = mv_cache_max_bytes();
        set_mv_cache_max_bytes(1 << 20);
        set_mv_client(client);
        Env {
            _g: g,
            _dirs: dirs,
            old_mv,
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        set_mv_cache_max_bytes(self.old_mv);
        set_mv_client(Arc::new(bad_apple_http::Client::mv()));
    }
}

fn urls(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("http://fake/{i}")).collect()
}

struct FailWriter;
impl Write for FailWriter {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("disk full"))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn wait_for(cond: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(cond(), "condition not met in 3 s");
}

// ── streaming_test.go ──

#[test]
fn mv_streaming_writes_segments_in_url_order_with_their_bytes() {
    let segs = [
        "segment-zero-bytes",
        "segment-one-bytes",
        "segment-two-bytes",
        "segment-three-bytes",
    ];
    let _e = Env::new(move |_, url, _| match path(url) {
        "/0" => ok(segs[0]),
        "/1" => ok(segs[1]),
        "/2" => ok(segs[2]),
        "/3" => ok(segs[3]),
        _ => Ok(HttpResponse {
            status: 404,
            body: Box::new(Cursor::new(Vec::new())),
        }),
    });
    let mut out = Vec::new();
    download_mv_segments_streaming(&Context::background(), &urls(4), &mut out, 3).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), segs.concat());
}

#[test]
fn mv_streaming_of_no_urls_writes_nothing() {
    let _e = Env::new(|_, _, _| Err(anyhow!("must not be called")));
    let mut out = Vec::new();
    download_mv_segments_streaming(&Context::background(), &[], &mut out, 3).unwrap();
    assert!(out.is_empty());
}

#[test]
fn mv_streaming_of_a_single_segment_has_no_prefetch() {
    let _e = Env::new(|_, _, _| ok("only-segment"));
    let mut out = Vec::new();
    download_mv_segments_streaming(&Context::background(), &["http://fake/".into()], &mut out, 3).unwrap();
    assert_eq!(out, b"only-segment");
}

#[test]
fn mv_streaming_with_a_cancelled_context_returns_an_error_and_does_not_hang() {
    let _e = Env::new(|ctx, _, _| block_until_done(ctx));
    let (ctx, cancel) = Context::background().with_cancel();
    cancel.cancel();
    let mut out = Vec::new();
    assert!(download_mv_segments_streaming(&ctx, &urls(2), &mut out, 2).is_err());
}

// ── mvlookahead_test.go ──

/// Blocks the first write of the first media segment until released, standing in for a segment still draining.
struct GateWriter {
    n: usize,
    blocked: Option<std::sync::mpsc::Sender<()>>,
    release: std::sync::mpsc::Receiver<()>,
}

impl Write for GateWriter {
    fn write(&mut self, p: &[u8]) -> std::io::Result<usize> {
        self.n += p.len();
        if self.n > 100
            && let Some(b) = self.blocked.take()
        {
            let _ = b.send(());
            let _ = self.release.recv();
        }
        Ok(p.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn the_next_segment_is_requested_while_the_current_one_is_draining() {
    let seen = Arc::new(Mutex::new(std::collections::HashSet::new()));
    let (seg2_tx, seg2_rx) = channel::<()>();
    let seg2_tx = Mutex::new(seg2_tx);
    let _e = {
        let seen = seen.clone();
        Env::new(move |_, url, _| {
            let p = path(url).to_owned();
            let first = seen.lock().unwrap().insert(p.clone());
            if p.ends_with("/s2") && first {
                let _ = seg2_tx.lock().unwrap().send(());
            }
            let size = if p.ends_with("/s0") { 8 } else { 4096 };
            ok(vec![0u8; size])
        })
    };
    let u: Vec<String> = (0..4).map(|i| format!("http://fake/s{i}")).collect();
    let (blocked_tx, blocked_rx) = channel();
    let (release_tx, release_rx) = channel();
    let mut gw = GateWriter {
        n: 0,
        blocked: Some(blocked_tx),
        release: release_rx,
    };
    let (done_tx, done_rx) = channel();
    std::thread::spawn(move || {
        let r = download_mv_segments_streaming(&Context::background(), &u, &mut gw, 5);
        let _ = done_tx.send(r.map_err(|e| e.to_string()));
    });
    blocked_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("segment 1 never started draining");
    seg2_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("segment 2 was not requested while segment 1 was still draining");
    release_tx.send(()).unwrap();
    done_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
}

// ── segment_fetch_test.go ──

#[test]
fn a_server_that_ignores_range_with_200_is_not_accepted_as_the_segment() {
    let _e = Env::new(|_, _, _| ok("x".repeat(1000)));
    let old = segment_cache().max_bytes();
    segment_cache().set_max_bytes(0); // cache off: the network path only
    let r = fetch_segment(&Context::background(), "http://fake/seg.mp4#bytes=0-99");
    segment_cache().set_max_bytes(old);
    let e = r.expect_err("a 200 for a range");
    assert!(e.to_string().contains("ignored Range"), "{e}");
}

// ── cache_disk_test.go: the downloaders ──

#[test]
fn parallel_download_keeps_playlist_order_and_the_concurrency_limit_then_hits_the_cache() {
    let in_flight = Arc::new(AtomicI32::new(0));
    let peak = Arc::new(AtomicI32::new(0));
    let _e = {
        let (in_flight, peak) = (in_flight.clone(), peak.clone());
        Env::new(move |_, url, _| {
            let n = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(n, Ordering::SeqCst);
            let p = path(url).trim_start_matches('/').to_owned();
            if p == "par-seg0" {
                std::thread::sleep(Duration::from_millis(60)); // the first segment arrives last
            }
            in_flight.fetch_sub(1, Ordering::SeqCst);
            ok(format!("body-of-{p}"))
        })
    };
    let u: Vec<String> = (0..4).map(|i| format!("http://fake/par-seg{i}")).collect();
    let mut out = Vec::new();
    download_segments_parallel(&Context::background(), &u, &mut out, 2).unwrap();
    assert_eq!(
        String::from_utf8(out.clone()).unwrap(),
        "body-of-par-seg0body-of-par-seg1body-of-par-seg2body-of-par-seg3"
    );
    assert!(peak.load(Ordering::SeqCst) <= 2, "concurrency limit exceeded");
    // A second run is served from the segment cache with no requests at all.
    set_mv_client(Arc::new(Fake(Box::new(|_, _, _| Err(anyhow!("no request expected"))))));
    let mut again = Vec::new();
    download_segments_parallel(&Context::background(), &u, &mut again, 2).unwrap();
    assert_eq!(again, out);
}

#[test]
fn parallel_download_edge_cases() {
    let _e = Env::new(|ctx, _, _| block_until_done(ctx));
    let mut out = Vec::new();
    download_segments_parallel(&Context::background(), &[], &mut out, 3).unwrap();
    assert!(out.is_empty(), "no URLs is a successful no-op");
    let (ctx, _c) = Context::background().with_timeout(Duration::from_millis(80));
    let u: Vec<String> = (0..3).map(|i| format!("http://fake/stuck-{i}")).collect();
    let e = download_segments_parallel(&ctx, &u, &mut out, 1).expect_err("a cancelled download");
    assert!(
        e.to_string().contains("segment 0"),
        "it must report the first failed segment, got {e}"
    );
}

#[test]
fn parallel_download_stops_on_a_writer_error() {
    let _e = Env::new(|_, _, _| ok("data"));
    let u = vec!["http://fake/we-0".to_owned(), "http://fake/we-1".to_owned()];
    assert!(download_segments_parallel(&Context::background(), &u, &mut FailWriter, 2).is_err());
}

#[test]
fn a_background_kick_caches_the_segment_and_a_second_kick_is_a_no_op() {
    let hits = Arc::new(AtomicI32::new(0));
    let release = Arc::new(AtomicBool::new(false));
    let _e = {
        let (hits, release) = (hits.clone(), release.clone());
        Env::new(move |_, _, headers| {
            hits.fetch_add(1, Ordering::SeqCst);
            while !release.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let status = if headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("range")) {
                206
            } else {
                200
            };
            Ok(HttpResponse {
                status,
                body: Box::new(Cursor::new(b"bg-bytes".to_vec())),
            })
        })
    };
    let key = "bg-test-key-ranged";
    kick_mv_segment_background(key, "http://fake/bg", "bytes=0-7");
    kick_mv_segment_background(key, "http://fake/bg", "bytes=0-7"); // already in flight: a no-op
    release.store(true, Ordering::SeqCst);
    wait_for(|| get_cached_mv_segment(key).is_some_and(|b| b == b"bg-bytes"));
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "the second kick must not start another download"
    );
    wait_for(|| !bg_download_running(key));
}

#[test]
fn a_background_kick_caches_nothing_from_a_failed_download() {
    let _e = Env::new(|_, url, _| match url {
        "http://fake/500" => Ok(HttpResponse {
            status: 500,
            body: Box::new(Cursor::new(b"no".to_vec())),
        }),
        "http://fake/unreachable" => Err(anyhow!("connection refused")),
        _ => Err(anyhow!("invalid URL")),
    });
    kick_mv_segment_background("bg-bad-status", "http://fake/500", "");
    kick_mv_segment_background("bg-bad-url", "http://fake/unreachable", "");
    kick_mv_segment_background("bg-bad-req", "://bad url", "");
    for k in ["bg-bad-status", "bg-bad-url", "bg-bad-req"] {
        wait_for(|| !bg_download_running(k));
        assert!(
            get_cached_mv_segment(k).is_none(),
            "{k}: nothing may be cached from a failed download"
        );
    }
}

#[test]
fn a_cancelled_mv_fetch_finishes_the_download_in_the_background() {
    let _e = Env::new(|_, _, _| ok("late-bytes"));
    let (ctx, cancel) = Context::background().with_cancel();
    cancel.cancel();
    let e = fetch_mv_segment(&ctx, "http://fake/late.mp4?accessKey=1#bytes=0-9").expect_err("cancelled");
    assert!(e.to_string().contains("canceled"), "{e}");
    let key = "http://fake/late.mp4#bytes=0-9";
    // The fake answers 200 to a ranged request, which is refused, so nothing is cached; the kick still ran and ended.
    wait_for(|| !bg_download_running(key));
}

// ── cache_disk_test.go: the decrypted MV cache ──

#[test]
fn the_decrypted_mv_cache_counts_and_clears() {
    let _g = serial();
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("mv-dec");
    set_mv_dec_dir(dir.clone());
    let p = mv_dec_dir_path();
    assert_eq!(p, dir);
    // The folder is only made on first use; another test may have been first.
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("track.enc"), b"12345").unwrap();
    set_mv_dec_total(5);
    assert_eq!(mv_dec_total_bytes(), 5);
    clear_mv_dec_cache().unwrap();
    assert_eq!(mv_dec_total_bytes(), 0);
    assert!(!p.join("track.enc").exists(), "the file must be gone");
    assert!(p.is_dir(), "the directory must be recreated for later writers");
}

/// How a request for a flaky path goes wrong before it goes right.
#[derive(Clone, Copy)]
enum Fault {
    Refused,
    Status,
    Body,
}

struct Broken;
impl std::io::Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("connection reset"))
    }
}

fn fault(f: Fault) -> Result<HttpResponse> {
    match f {
        Fault::Refused => Err(anyhow!("refused")),
        Fault::Status => Ok(HttpResponse {
            status: 503,
            body: Box::new(Cursor::new(Vec::new())),
        }),
        Fault::Body => Ok(HttpResponse {
            status: 200,
            body: Box::new(Broken),
        }),
    }
}

/// Fails the first request for each path, then answers with its bytes.
fn flaky(f: Fault) -> Env {
    let seen = Mutex::new(std::collections::HashSet::new());
    Env::new(move |_, url, _| {
        if seen.lock().unwrap().insert(url.to_owned()) {
            fault(f)
        } else {
            ok(path(url).to_owned())
        }
    })
}

#[test]
fn a_segment_that_fails_once_is_fetched_again() {
    let bg = Context::background();
    for f in [Fault::Refused, Fault::Status, Fault::Body] {
        let _e = flaky(f);
        assert_eq!(fetch_segment(&bg, "http://fake/a").unwrap(), b"/a", "cached segment");
        assert_eq!(fetch_mv_segment(&bg, "http://fake/b").unwrap(), b"/b", "video segment");
    }
    for f in [Fault::Refused, Fault::Status] {
        let _e = flaky(f);
        let mut out = Vec::new();
        download_mv_segments_streaming(&bg, &urls(3), &mut out, 2).unwrap();
        assert_eq!(out, b"/0/1/2");
    }
}

#[test]
fn a_segment_that_keeps_failing_is_an_error_everywhere() {
    let bg = Context::background();
    for f in [Fault::Refused, Fault::Status, Fault::Body] {
        let _e = Env::new(move |_, url, _| if path(url) == "/0" { ok("init") } else { fault(f) });
        assert!(fetch_segment(&bg, "http://fake/x").is_err());
        assert!(fetch_mv_segment(&bg, "http://fake/y").is_err());
        let mut out = Vec::new();
        let e = download_mv_segments_streaming(&bg, &urls(3), &mut out, 2).unwrap_err();
        assert!(e.to_string().contains("segment 1"), "{e}");
        assert_eq!(out, b"init", "nothing after the segment that failed");
        assert!(download_segments_parallel(&bg, &urls(3)[1..], &mut Vec::new(), 2).is_err());
    }
}

#[test]
fn a_video_segment_cut_off_by_the_player_is_finished_in_the_background() {
    let _e = Env::new(|_, url, _| ok(path(url).to_owned()));
    let bg = Context::background();
    let e = stream_mv_segment_direct(&bg, "http://fake/cut", &mut FailWriter).unwrap_err();
    assert!(e.to_string().contains("disk full"), "{e}");
    let (ctx, cancel) = bg.with_cancel();
    cancel.cancel();
    assert!(fetch_mv_segment(&ctx, "http://fake/later").is_err());
    for key in ["http://fake/cut", "http://fake/later"] {
        wait_for(|| {
            !bg_download_running(&stable_cache_key(key)) && get_cached_mv_segment(&stable_cache_key(key)).is_some()
        });
    }
    // What was fetched is then served from the cache, to the stream as well.
    let mut out = Vec::new();
    stream_mv_segment_direct(&bg, "http://fake/later", &mut out).unwrap();
    assert_eq!(out, b"/later");
}

#[test]
fn a_background_download_that_fails_leaves_nothing() {
    let _e = Env::new(|_, url, _| match path(url) {
        "/refused" => fault(Fault::Refused),
        "/status" => fault(Fault::Status),
        _ => fault(Fault::Body),
    });
    for p in [
        "refused",
        "status",
        "body",
        "a-segment-name-long-enough-to-be-shortened-in-the-log",
    ] {
        let url = format!("http://fake/{p}");
        let key = stable_cache_key(&url);
        kick_mv_segment_background(&key, &url, "");
        wait_for(|| !bg_download_running(&key));
        assert!(get_cached_mv_segment(&key).is_none());
    }
}

#[test]
fn a_log_key_keeps_only_its_tail_even_through_a_multi_byte_character() {
    assert_eq!(short_key("short"), "short");
    assert_eq!(short_key("0123456789012345678901234"), "...56789012345678901234");
    assert!(short_key(&format!("a{}é{}", "x".repeat(20), "y".repeat(19))).starts_with("..."));
}
