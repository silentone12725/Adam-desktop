//! The CBCS sources against Go: `testdata/compat/fairplay/cbcs.jsonl.gz` is written by
//! `engine/core/fairplay/compat_test.go` (`TestCompatCBCSWrite`) from Go's own `CBCSSource`,
//! `CBCSSeekableSource` and patch functions. Every output byte must agree.

use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::NoPadding};
use anyhow::{Result, anyhow};
use bad_apple_core::cbcs::{CbcsDialer, Conn, net_pipe};
use bad_apple_core::context::Context;
use bad_apple_core::pipeline::{SeekableSource, Source};
use bad_apple_drm::cbcs_serve::{Decrypt, serve_cbcs};
use bad_apple_hls::CbcsMedia;
use bad_apple_http::{HttpStream, StreamResponse};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

use crate::cbcs::*;
use crate::cbcs::{DrmConn, StallReader};

const TEST_ADAM_ID: &str = "1440833098";
const TEST_IV: [u8; 16] = [0xd1; 16];

fn b64(v: &Value) -> Vec<u8> {
    STANDARD
        .decode(v.as_str().expect("a base64 string"))
        .expect("valid base64")
}

fn cases() -> Vec<Value> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/compat/fairplay/cbcs.jsonl.gz");
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).expect("the Go fixture"))
        .read_to_string(&mut text)
        .unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().map(|s| s.as_str().unwrap().to_owned()).collect())
        .unwrap_or_default()
}

#[test]
fn fragments_patch_the_way_go_patches_them() {
    let mut n = 0;
    for c in cases().iter().filter(|c| c["kind"] == "patch") {
        let before = b64(&c["before"]);
        let (frag, _) = bad_apple_alacstream::read_next_fragment(&mut Cursor::new(&before), 0)
            .map_err(|e| e.0)
            .unwrap();
        let mut frag = frag.expect("a fragment");
        let acc = c["acc"].as_u64().unwrap();
        assert_eq!(
            skip_frag_tfdt_delta(&frag),
            c["skip_delta"].as_u64().unwrap(),
            "case {n}"
        );
        let next = if c["with_seq"].as_bool().unwrap() {
            patch_alac_fragment_seq(&mut frag, c["seq"].as_u64().unwrap() as u32, acc)
        } else {
            patch_alac_fragment(&mut frag, acc)
        };
        let mut after = Vec::new();
        frag.encode(&mut after).unwrap();
        assert_eq!(next, c["next"].as_u64().unwrap(), "case {n}: next decode time");
        assert_eq!(after, b64(&c["after"]), "case {n}: patched bytes");
        n += 1;
    }
    assert!(n >= 300, "{n} cases");
}

#[test]
fn the_moov_duration_is_patched_the_way_go_patches_it() {
    let mut n = 0;
    for c in cases().iter().filter(|c| c["kind"] == "moov") {
        let before = b64(&c["before"]);
        let (mut init, _) = bad_apple_alacstream::read_init_segment(&mut Cursor::new(&before))
            .map_err(|e| e.0)
            .unwrap();
        patch_moov_duration(&mut init, c["ms"].as_i64().unwrap());
        let mut after = Vec::new();
        init.encode(&mut after).unwrap();
        assert_eq!(after, b64(&c["after"]), "case {n}");
        n += 1;
    }
    assert_eq!(n, 60);
}

#[test]
fn key_selection_agrees_with_go() {
    let mut n = 0;
    for c in cases().iter().filter(|c| c["kind"] == "keys") {
        let ks = strs(&c["in"]);
        assert_eq!(upstream_key_uris(&ks), strs(&c["upstream"]), "{ks:?}");
        assert_eq!(first_audio_key_uri(&ks), c["first"].as_str().unwrap(), "{ks:?}");
        assert_eq!(
            effective_key_uri(&ks, c["idx"].as_u64().unwrap() as usize),
            c["effective"].as_str().unwrap(),
            "{ks:?}"
        );
        n += 1;
    }
    assert_eq!(n, 80);
}

// ── a key service built on the same rules as the Go test's ──

struct Service {
    keys: std::collections::HashMap<String, Vec<u8>>,
    opened: Arc<Mutex<Vec<String>>>,
    drop_at: usize,
    conns: AtomicUsize,
}

impl Service {
    fn serve(self: &Arc<Self>, mut server: bad_apple_core::cbcs::PipeConn) {
        let first = self.conns.fetch_add(1, Ordering::SeqCst) == 0;
        let svc = self.clone();
        std::thread::spawn(move || {
            let chunks = Arc::new(AtomicUsize::new(0));
            let mut open = |adam: &str, uri: &str| -> Result<Decrypt> {
                svc.opened.lock().unwrap().push(format!("{adam} {uri}"));
                let want = if uri == CBCS_PREFETCH_KEY { "0" } else { TEST_ADAM_ID };
                let key = svc
                    .keys
                    .get(uri)
                    .filter(|_| adam == want)
                    .cloned()
                    .ok_or_else(|| anyhow!("no key context"))?;
                let (chunks, drop_at) = (chunks.clone(), svc.drop_at);
                Ok(Box::new(move |s: &mut [u8]| {
                    if first && drop_at > 0 && chunks.load(Ordering::SeqCst) >= drop_at {
                        return Err(anyhow!("connection dropped"));
                    }
                    chunks.fetch_add(1, Ordering::SeqCst);
                    let dec = cbc::Decryptor::<aes::Aes128>::new_from_slices(&key, &TEST_IV).unwrap();
                    dec.decrypt_padded_mut::<NoPadding>(s)
                        .map_err(|_| anyhow!("not whole blocks"))?;
                    Ok(())
                }))
            };
            let _ = serve_cbcs(&Context::background(), &mut server, &mut open);
        });
    }
}

struct ServiceDialer(Arc<Service>);

impl CbcsDialer for ServiceDialer {
    fn dial_cbcs(&self, _ctx: &Context) -> Result<Box<dyn Conn>> {
        let (client, server) = net_pipe();
        self.0.serve(server);
        Ok(Box::new(client))
    }
}

struct FileHttp(Vec<u8>);

impl HttpStream for FileHttp {
    fn get_stream(&self, _ctx: &Context, _url: &str) -> Result<StreamResponse> {
        Ok(StreamResponse {
            status: 200,
            content_length: Some(self.0.len() as u64),
            headers: Vec::new(),
            body: Box::new(Cursor::new(self.0.clone())),
        })
    }
}

fn unchecked_seekable(mut s: CbcsSeekableSource) -> CbcsSeekableSource {
    s.frame_check = false;
    s
}

/// The fixtures hold random bytes where ALAC frames would be, so the noise check would refuse all of them.
fn unchecked(mut s: CbcsSource) -> CbcsSource {
    s.frame_check = false;
    s
}

fn env(svc: &Arc<Service>, file: Vec<u8>) -> CbcsEnv {
    CbcsEnv {
        dialer: Arc::new(ServiceDialer(svc.clone())),
        http: Arc::new(FileHttp(file)),
    }
}

#[test]
fn streams_decrypt_and_seek_byte_for_byte_like_go() {
    let mut n = 0;
    for c in cases().iter().filter(|c| c["kind"] == "stream") {
        let name = c["name"].as_str().unwrap();
        let mode = c["mode"].as_str().unwrap();
        let file = b64(&c["file"]);
        let keys = strs(&c["keys"]);
        let table = c["table"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), b64(v)))
            .collect();
        let opened = Arc::new(Mutex::new(Vec::new()));
        let svc = Arc::new(Service {
            keys: table,
            opened: opened.clone(),
            drop_at: c["drop_at"].as_u64().unwrap() as usize,
            conns: AtomicUsize::new(0),
        });
        let duration_ms = c["duration_ms"].as_i64().unwrap();
        let (ctx, _cancel) = Context::background().with_timeout(Duration::from_secs(60));
        let mut out = Vec::new();
        let r = if mode == "full" {
            unchecked(cbcs_source(
                env(&svc, file),
                TEST_ADAM_ID,
                "http://fixture/track.m4a",
                &keys,
                duration_ms,
            ))
            .stream(&ctx, &mut out)
        } else {
            let media = CbcsMedia {
                file_url: "http://fixture/track.m4a".into(),
                key_uris: keys.clone(),
                kid_base64: String::new(),
                segment_durations: c["segments"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap())
                    .collect(),
            };
            let seekable = unchecked_seekable(cbcs_seekable_source(env(&svc, file), TEST_ADAM_ID, &media, duration_ms));
            let (src, actual) = seekable.source_from(c["start_sec"].as_f64().unwrap());
            assert_eq!(
                actual,
                c["actual_start"].as_f64().unwrap(),
                "{name} {mode}: actual start"
            );
            src.stream(&ctx, &mut out)
        };
        std::thread::sleep(Duration::from_millis(60));
        let what = format!("{name} {mode} drop={} start={}", c["drop_at"], c["start_sec"]);
        assert_eq!(r.is_err(), c["failed"].as_bool().unwrap(), "{what}: {r:?}");
        assert_eq!(out, b64(&c["output"]), "{what}: output bytes");
        assert_eq!(*opened.lock().unwrap(), strs(&c["opened"]), "{what}: keys opened");
        n += 1;
    }
    assert_eq!(n, 45);
}

// ── the Go unit tests ───────────────────────────────────────────────────────────────────────

use std::io::Write as _;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use bad_apple_mp4::Fragment;

const PREFETCH: &str = CBCS_PREFETCH_KEY;

/// A connection that records what is written and reads as EOF.
struct RecConn(Arc<Mutex<Vec<u8>>>);

impl std::io::Read for RecConn {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Ok(0)
    }
}
impl std::io::Write for RecConn {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Conn for RecConn {}

fn rec_buf() -> (BufConn, Arc<Mutex<Vec<u8>>>) {
    let sink = Arc::new(Mutex::new(Vec::new()));
    (BufConn::new(Box::new(RecConn(sink.clone()))), sink)
}

fn source_with_keys(adam: &str, keys: &[&str]) -> CbcsSource {
    let env = CbcsEnv {
        dialer: Arc::new(NoDial),
        http: Arc::new(FileHttp(Vec::new())),
    };
    let keys: Vec<String> = keys.iter().map(|s| s.to_string()).collect();
    let mut s = cbcs_source(env, adam, "http://x", &keys, 0);
    s.key_uris = keys; // as the Go test builds the struct directly
    s
}

struct NoDial;
impl CbcsDialer for NoDial {
    fn dial_cbcs(&self, _: &Context) -> Result<Box<dyn Conn>> {
        Err(anyhow!("no key service in this test"))
    }
}

#[test]
fn effective_key_uri_is_the_last_declared_key() {
    let keys: Vec<String> = [PREFETCH, "skd://real", "", "", "skd://next", ""]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for (i, want) in [
        PREFETCH,
        "skd://real",
        "skd://real",
        "skd://real",
        "skd://next",
        "skd://next",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(effective_key_uri(&keys, i), *want, "fragment {i}");
    }
    assert_eq!(effective_key_uri(&keys, 99), "skd://next");
    assert_eq!(effective_key_uri(&[], 3), "");
}

/// A handshake on a fresh connection starts with the adam ID length byte, never with the four zero bytes of a key
/// switch, which the server would misread.
#[test]
fn a_handshake_is_the_wrappers_header_and_never_a_switch() {
    let mut buf = Vec::new();
    send_key_handshake_for_test(&mut buf, "1440833098", "skd://real");
    let mut want = vec![10];
    want.extend_from_slice(b"1440833098");
    want.push(10);
    want.extend_from_slice(b"skd://real");
    assert_eq!(buf, want);
    buf.clear();
    send_key_handshake_for_test(&mut buf, "1440833098", PREFETCH);
    assert_eq!(
        (buf[0], buf[1]),
        (1, b'0'),
        "the prefetch key goes out under adam ID \"0\""
    );
}

fn send_key_handshake_for_test(w: &mut Vec<u8>, adam: &str, uri: &str) {
    super::cbcs::send_key_handshake(w, adam, uri).unwrap();
}

#[test]
fn fragment_zero_sends_its_key_and_the_next_switches_away_from_the_sentinel() {
    let src = source_with_keys("1440833098", &[PREFETCH, "skd://real"]);
    let (mut rw, sink) = rec_buf();
    let mut armed = String::new();
    src.send_frag_key_for_test(0, &mut rw, &mut armed);
    rw.flush().unwrap();
    let mut want = vec![1, b'0', PREFETCH.len() as u8];
    want.extend_from_slice(PREFETCH.as_bytes());
    assert_eq!(*sink.lock().unwrap(), want);

    sink.lock().unwrap().clear();
    src.send_frag_key_for_test(1, &mut rw, &mut armed);
    rw.flush().unwrap();
    let mut want = vec![0, 0, 0, 0, 10];
    want.extend_from_slice(b"1440833098");
    want.push(10);
    want.extend_from_slice(b"skd://real"); // bare, as upstream sends it: no ",<kid>" suffix
    assert_eq!(*sink.lock().unwrap(), want);
}

#[test]
fn upstream_key_uris_ignore_tags_after_the_first_content_key() {
    let input: Vec<String> = [PREFETCH, "", "skd://real", "skd://later"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(upstream_key_uris(&input), [PREFETCH, "", "skd://real", ""]);
    assert_eq!(input[3], "skd://later", "the playlist's keys are not changed");
    assert_eq!(upstream_key_uris(&["skd://only".to_string()]).len(), 1);
    assert!(upstream_key_uris(&[]).is_empty());
    assert_eq!(first_audio_key_uri(&input), "skd://real");
}

#[test]
fn a_seek_past_the_end_lands_on_the_last_segment() {
    let media = CbcsMedia {
        segment_durations: vec![10.0, 10.0, 10.0],
        ..Default::default()
    };
    let env = CbcsEnv {
        dialer: Arc::new(NoDial),
        http: Arc::new(FileHttp(Vec::new())),
    };
    let (_, actual) = cbcs_seekable_source(env, "1", &media, 0).source_from(999.0);
    assert_eq!(actual, 20.0, "the start of the last segment (index 2)");
}

/// The armed key belongs to one connection: a second run of the same source must handshake again.
#[test]
fn each_connection_is_armed_afresh() {
    let src = source_with_keys("1", &[PREFETCH, "skd://real"]);
    for run in 0..2 {
        let (mut rw, sink) = rec_buf();
        let mut armed = String::new();
        src.send_frag_key_for_test(0, &mut rw, &mut armed);
        rw.flush().unwrap();
        assert!(
            !sink.lock().unwrap().is_empty(),
            "run {run} sent no key on its fresh connection"
        );
    }
}

impl CbcsSource {
    fn send_frag_key_for_test(&self, i: usize, rw: &mut BufConn, armed: &mut String) {
        self.send_frag_key(i, rw, armed);
    }
}

// ── the patch functions' edge cases ──

#[test]
fn patching_a_fragment_without_a_moof_changes_nothing() {
    assert_eq!(patch_alac_fragment(&mut Fragment::new(), 42), 42);
    assert_eq!(skip_frag_tfdt_delta(&Fragment::new()), 0);
}

// ── the key warm-up ──

struct Recorder {
    opened: Arc<Mutex<Vec<String>>>,
}

impl CbcsDialer for Recorder {
    fn dial_cbcs(&self, _: &Context) -> Result<Box<dyn Conn>> {
        let (client, mut server) = net_pipe();
        let opened = self.opened.clone();
        std::thread::spawn(move || {
            let mut open = |a: &str, u: &str| -> Result<Decrypt> {
                opened.lock().unwrap().push(format!("{a} {u}"));
                Err(anyhow!("a throwaway connection decrypts nothing"))
            };
            let _ = serve_cbcs(&Context::background(), &mut server, &mut open);
        });
        Ok(Box::new(client))
    }
}

/// The warm-up opens the track's key ahead of playback; the shared prefetch key is warmed by the backend itself and
/// must not be sent again per track.
#[test]
fn warming_opens_only_track_keys() {
    let opened = Arc::new(Mutex::new(Vec::new()));
    let d: Arc<dyn CbcsDialer> = Arc::new(Recorder { opened: opened.clone() });
    let ctx = Context::background();
    warm_cbcs_key(&ctx, Some(&d), TEST_ADAM_ID, PREFETCH);
    warm_cbcs_key(&ctx, Some(&d), TEST_ADAM_ID, "skd://itunes.apple.com/p1469029813/c6");
    warm_cbcs_key(&ctx, None, TEST_ADAM_ID, "skd://itunes.apple.com/p1469029813/c6");
    warm_cbcs_key(&ctx, Some(&d), "", "skd://x");
    warm_cbcs_key(&ctx, Some(&d), TEST_ADAM_ID, "");
    let end = Instant::now() + Duration::from_secs(2);
    while opened.lock().unwrap().is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        *opened.lock().unwrap(),
        [format!("{TEST_ADAM_ID} skd://itunes.apple.com/p1469029813/c6")]
    );
}

// ── the key-service connection's lifecycle ──

struct CountingDialer {
    dials: AtomicUsize,
    in_process: bool,
}

impl CbcsDialer for CountingDialer {
    fn dial_cbcs(&self, _: &Context) -> Result<Box<dyn Conn>> {
        self.dials.fetch_add(1, Ordering::SeqCst);
        Ok(drained_pipe())
    }
    fn in_process(&self) -> bool {
        self.in_process
    }
}

/// A pipe end whose peer discards everything: closing a connection writes a goodbye frame, and a synchronous pipe
/// blocks writes until the other side reads.
fn drained_pipe() -> Box<dyn Conn> {
    let (c, mut peer) = net_pipe();
    std::thread::spawn(move || {
        let mut sink = [0u8; 64];
        while peer.read(&mut sink).unwrap_or(0) > 0 {}
    });
    Box::new(c)
}

fn idle_conn(d: &Arc<CountingDialer>) -> DrmConn {
    let dialer: Arc<dyn CbcsDialer> = d.clone();
    let mut dc = DrmConn::new(&Context::background(), &dialer, drained_pipe());
    dc.last_used = Instant::now() - 2 * DRM_CONN_IDLE_TIMEOUT;
    dc
}

#[test]
fn an_idle_socket_connection_is_reconnected() {
    let d = Arc::new(CountingDialer {
        dials: AtomicUsize::new(0),
        in_process: false,
    });
    let mut dc = idle_conn(&d);
    assert!(dc.refresh_if_needed());
    assert_eq!(d.dials.load(Ordering::SeqCst), 1);
    dc.close();
}

#[test]
fn an_idle_in_process_pipe_is_kept() {
    let d = Arc::new(CountingDialer {
        dials: AtomicUsize::new(0),
        in_process: true,
    });
    let mut dc = idle_conn(&d);
    assert!(!dc.refresh_if_needed());
    assert_eq!(d.dials.load(Ordering::SeqCst), 0);
    dc.close();
}

// ── the stall rule ──

fn blocked_body() -> (Box<dyn Read + Send>, bad_apple_core::pipe::PipeWriter) {
    let (r, w) = bad_apple_core::pipe::pipe();
    (Box::new(r), w)
}

/// Reads of 256 bytes or more restart the window.
#[test]
fn progress_restarts_the_stall_window() {
    let mut sd = StallReader::with_timeout(Box::new(Cursor::new(vec![0u8; 512])), Duration::from_secs(2));
    let before = sd.deadline;
    std::thread::sleep(Duration::from_millis(30));
    let mut buf = [0u8; 512];
    let n = sd.read(&mut buf).unwrap();
    assert!(n >= 256, "read {n}");
    assert!(sd.deadline > before, "a read of 256 bytes or more restarts the window");
}

/// A body that never delivers fails the read with the timeout error once the window has passed.
#[test]
fn a_silent_body_times_out() {
    let (body, _keep) = blocked_body();
    let mut sd = StallReader::with_timeout(body, Duration::from_millis(80));
    let t0 = Instant::now();
    let e = sd.read(&mut [0u8; 16]).unwrap_err();
    assert!(e.to_string().contains(bad_apple_alacstream::ERR_TIMEOUT), "{e}");
    assert!(t0.elapsed() < Duration::from_millis(400));
}

/// Reads under 256 bytes do not restart the window, or a very slow connection could evade the guard for ever.
#[test]
fn small_reads_do_not_restart_the_window() {
    let (body, w) = blocked_body();
    let mut sd = StallReader::with_timeout(body, Duration::from_millis(150));
    let first = sd.deadline;
    let mut w2 = w;
    std::thread::spawn(move || {
        w2.write_all(&[1]).unwrap();
        std::thread::sleep(Duration::from_secs(5));
    });
    let mut one = [0u8; 1];
    assert_eq!(sd.read(&mut one).unwrap(), 1);
    assert_eq!(sd.deadline, first, "one byte is not progress");
    assert!(sd.read(&mut one).is_err(), "and the window still ends");
}

/// At the end of the body there is no timer left to fire: the end is read as the end, however long ago the window began.
#[test]
fn the_end_of_the_body_is_not_a_timeout() {
    let mut sd = StallReader::with_timeout(Box::new(Cursor::new(b"x".to_vec())), Duration::from_secs(30));
    let mut buf = [0u8; 16];
    assert_eq!(sd.read(&mut buf).unwrap(), 1);
    assert_eq!(sd.read(&mut buf).unwrap(), 0);
    assert_eq!(sd.read(&mut buf).unwrap(), 0);
}

// ── the retry loop ──

struct StatusHttp {
    status: u16,
    calls: Arc<AtomicUsize>,
    watch_ctx: AtomicBool,
}

impl HttpStream for StatusHttp {
    fn get_stream(&self, ctx: &Context, _url: &str) -> Result<StreamResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.watch_ctx.load(Ordering::SeqCst) {
            ctx.check()?;
        }
        Ok(StreamResponse {
            status: self.status,
            content_length: None,
            headers: Vec::new(),
            body: Box::new(Cursor::new(b"fakeMP4data".to_vec())),
        })
    }
}

fn failing_source(status: u16, watch: bool) -> (CbcsSource, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let env = CbcsEnv {
        dialer: Arc::new(NoDial),
        http: Arc::new(StatusHttp {
            status,
            calls: calls.clone(),
            watch_ctx: AtomicBool::new(watch),
        }),
    };
    (cbcs_source(env, "0", "http://x/file.mp4", &[], 0), calls)
}

/// Stream retries up to three times when the download returns a non-200 status (backoff 1 s then 2 s).
#[test]
fn a_failing_download_is_attempted_exactly_three_times() {
    let (src, calls) = failing_source(503, false);
    let t0 = Instant::now();
    assert!(src.stream(&Context::background(), &mut Vec::new()).is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(t0.elapsed() >= Duration::from_secs(3), "the backoff is 1 s and 2 s");
}

/// Cancelling during the backoff sleep returns promptly, not after the whole backoff.
#[test]
fn cancelling_during_the_backoff_returns_promptly() {
    let (src, _calls) = failing_source(503, false);
    let (ctx, cancel) = Context::background().with_cancel();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        cancel.cancel();
    });
    let t0 = Instant::now();
    assert!(src.stream(&ctx, &mut Vec::new()).is_err());
    assert!(t0.elapsed() < Duration::from_millis(800), "took {:?}", t0.elapsed());
}

#[test]
fn a_context_cancelled_before_the_first_attempt_ends_at_once() {
    let (src, _calls) = failing_source(200, true);
    let (ctx, cancel) = Context::background().with_cancel();
    cancel.cancel();
    let t0 = Instant::now();
    assert!(src.stream(&ctx, &mut Vec::new()).is_err());
    assert!(t0.elapsed() < Duration::from_millis(300), "took {:?}", t0.elapsed());
}

#[test]
fn a_404_is_an_error_that_says_so() {
    let (src, _calls) = failing_source(404, false);
    let (ctx, cancel) = Context::background().with_cancel();
    // The retry waits are not what is under test: end the run after the first failure.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        cancel.cancel();
    });
    let e = src.stream(&ctx, &mut Vec::new()).unwrap_err();
    let text = format!("{e}");
    assert!(text.contains("404") || text.contains("cancel"), "{text}");
}

// ── an encrypted ALAC file through the real decryption path, into the player's reader ──

/// What Apple's key service does, run backwards: a file whose samples are AES-128-CBC encrypted (the whole blocks of each
/// sample, the same IV throughout, a `senc` in every `traf`) goes through [`CbcsSource`] with the fake key service, and the
/// result must decode to exactly the audio of the clear file. This is the chain the direct player reads from.
#[test]
fn an_encrypted_alac_file_decrypts_into_the_same_audio_as_the_clear_file() {
    use bad_apple_alac::fixture::{BuildOpts, Cbcs, PacketSet, build_fmp4, build_fmp4_cbcs};
    use bad_apple_alac::{PcmStream, SymphoniaDecoder};

    const KEY: [u8; 16] = [0x5a; 16];
    const URI: &str = "skd://itunes.apple.com/P000000001/s1/e1";

    fn decode(file: Vec<u8>) -> (Vec<i32>, bad_apple_alac::StreamInfo) {
        let mut s = PcmStream::open(Cursor::new(file), SymphoniaDecoder::new()).expect("a readable stream");
        let info = s.info().clone();
        let (mut pcm, mut block) = (Vec::new(), Vec::new());
        while s.read_block(&mut block).expect("decodes").is_some() {
            pcm.extend_from_slice(&block);
            block.clear();
        }
        (pcm, info)
    }

    for (name, opts) in [
        ("the measured shape: one trun per moof", BuildOpts::real(48, 16)),
        ("the 11x16+1x1 shape", BuildOpts::eleven_by_sixteen_plus_one(2)),
    ] {
        let packets = opts.packets_needed();
        // A sample that is not a whole number of blocks keeps a clear tail: the escape packets differ in length.
        let set = PacketSet::escape(48_000, 2, 24, 256, packets as u64 * 256, |f, c| {
            ((f as i32 * 37 + i32::from(c) * 1000) % 8_000_000) - 4_000_000
        });
        let clear = build_fmp4(&set, &opts);
        let encrypted = build_fmp4_cbcs(&set, &opts, Cbcs { key: KEY, iv: TEST_IV });
        assert_ne!(clear, encrypted, "{name}: the fixture must really be encrypted");
        assert!(encrypted.windows(4).any(|w| w == b"senc"), "{name}: senc boxes");

        let svc = Arc::new(Service {
            keys: std::iter::once((URI.to_owned(), KEY.to_vec())).collect(),
            opened: Arc::new(Mutex::new(Vec::new())),
            drop_at: 0,
            conns: AtomicUsize::new(0),
        });
        let frags = opts.moofs.len();
        let key_uris = vec![URI.to_owned(); frags];
        let duration_ms = (packets as i64 * 256 * 1000) / 48_000;
        let (ctx, _cancel) = Context::background().with_timeout(Duration::from_secs(60));
        let mut out = Vec::new();
        cbcs_source(
            env(&svc, encrypted),
            TEST_ADAM_ID,
            "http://fixture/track.m4a",
            &key_uris,
            duration_ms,
        )
        .stream(&ctx, &mut out)
        .unwrap_or_else(|e| panic!("{name}: {e}"));

        assert!(
            !out.windows(4).any(|w| w == b"senc"),
            "{name}: the encryption boxes are stripped"
        );
        let (want, want_info) = decode(clear);
        let (got, got_info) = decode(out);
        assert_eq!(
            want.len() as u64,
            packets as u64 * 256 * 2,
            "{name}: the clear file decodes whole"
        );
        assert_eq!(
            got, want,
            "{name}: the decrypted audio is the clear audio, sample for sample"
        );
        assert_eq!(
            (got_info.sample_rate, got_info.channels, got_info.bit_depth),
            (want_info.sample_rate, want_info.channels, want_info.bit_depth),
            "{name}"
        );
        assert_eq!(svc.opened.lock().unwrap().len(), 1, "{name}: one key, opened once");
    }
}

/// The same chain with the wrong key must not give the clear audio: the comparison above is only worth anything because of this.
#[test]
fn the_wrong_key_does_not_give_the_clear_audio() {
    use bad_apple_alac::fixture::{BuildOpts, Cbcs, PacketSet, build_fmp4, build_fmp4_cbcs};
    use bad_apple_alac::{PcmStream, SymphoniaDecoder};

    const URI: &str = "skd://itunes.apple.com/P000000001/s1/e1";
    let opts = BuildOpts::real(16, 16);
    let set = PacketSet::escape(48_000, 2, 24, 256, 16 * 256, |f, _| (f as i32 * 91) % 1_000_000);
    let clear = build_fmp4(&set, &opts);
    let encrypted = build_fmp4_cbcs(
        &set,
        &opts,
        Cbcs {
            key: [0x5a; 16],
            iv: TEST_IV,
        },
    );
    let svc = Arc::new(Service {
        keys: std::iter::once((URI.to_owned(), vec![0x11; 16])).collect(), // not the key the file was made with
        opened: Arc::new(Mutex::new(Vec::new())),
        drop_at: 0,
        conns: AtomicUsize::new(0),
    });
    let (ctx, _cancel) = Context::background().with_timeout(Duration::from_secs(60));
    let mut out = Vec::new();
    cbcs_source(
        env(&svc, encrypted),
        TEST_ADAM_ID,
        "http://fixture/t.m4a",
        &[URI.to_owned()],
        1000,
    )
    .stream(&ctx, &mut out)
    // AES cannot tell a wrong key: either the check that the decrypted samples are ALAC refuses the stream, or garbage comes out.
    .map_err(|e| {
        assert!(
            format!("{e:#}").contains("not valid ALAC"),
            "an unexpected failure: {e:#}"
        )
    })
    .ok();
    let pcm = |file: Vec<u8>| -> Option<Vec<i32>> {
        let mut s = PcmStream::open(Cursor::new(file), SymphoniaDecoder::new()).ok()?;
        let (mut all, mut block) = (Vec::new(), Vec::new());
        while s.read_block(&mut block).ok()?.is_some() {
            all.extend_from_slice(&block);
            block.clear();
        }
        Some(all)
    };
    assert_ne!(pcm(out), pcm(clear), "garbage in, garbage out");
}

// ── resuming a download that was cut off ──

/// The Go-written fixtures (real encrypted fMP4 files with their keys, including the prefetch-key-then-content-key layouts) are
/// cut off at every sample of the key service and taken up again from the last point reported: the two parts must be the
/// output of a download that never stopped, byte for byte.
mod resume {
    use super::*;
    use bad_apple_core::pipeline::{ResumableSource, ResumePoint, ResumeRefused};

    struct Fixture {
        name: String,
        file: Vec<u8>,
        keys: Vec<String>,
        table: std::collections::HashMap<String, Vec<u8>>,
        duration_ms: i64,
    }

    /// Every full-download case that decrypts cleanly and has more than one fragment.
    fn fixtures() -> Vec<Fixture> {
        let mut seen = std::collections::HashSet::new();
        cases()
            .iter()
            .filter(|c| c["kind"] == "stream" && c["mode"] == "full" && c["drop_at"] == 0 && c["failed"] == false)
            .filter(|c| c["segments"].as_array().is_some_and(|s| s.len() > 1))
            .filter(|c| seen.insert(c["name"].as_str().unwrap().to_owned()))
            .map(|c| Fixture {
                name: c["name"].as_str().unwrap().to_owned(),
                file: b64(&c["file"]),
                keys: strs(&c["keys"]),
                table: c["table"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| (k.clone(), b64(v)))
                    .collect(),
                duration_ms: c["duration_ms"].as_i64().unwrap(),
            })
            .collect()
    }

    fn service(f: &Fixture, drop_at: usize) -> Arc<Service> {
        Arc::new(Service {
            keys: f.table.clone(),
            opened: Arc::new(Mutex::new(Vec::new())),
            drop_at,
            conns: AtomicUsize::new(0),
        })
    }

    fn source(f: &Fixture, svc: &Arc<Service>) -> CbcsSource {
        unchecked(cbcs_source(
            env(svc, f.file.clone()),
            TEST_ADAM_ID,
            "http://fixture/track.m4a?token=abc",
            &f.keys,
            f.duration_ms,
        ))
    }

    #[test]
    fn noise_instead_of_alac_is_refused_not_written() {
        // The fixtures hold random bytes where ALAC frames would be. A fragment too short to judge passes, so not every
        // fixture is refused, but those with enough samples must be, and nothing of a refused stream is kept.
        let mut refused = 0;
        for f in fixtures() {
            let svc = service(&f, 0);
            let checked = cbcs_source(
                env(&svc, f.file.clone()),
                TEST_ADAM_ID,
                "http://fixture/track.m4a?token=abc",
                &f.keys,
                f.duration_ms,
            );
            let (ctx, cancel) = Context::background().with_cancel();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                cancel.cancel();
            });
            if checked.stream(&ctx, &mut Vec::new()).is_err() {
                refused += 1;
            }
        }
        assert!(refused > 0, "no fixture of random bytes was refused");
    }

    fn ctx() -> Context {
        Context::background().with_timeout(Duration::from_secs(120)).0
    }

    fn whole(f: &Fixture) -> (Vec<u8>, Vec<ResumePoint>) {
        let (mut out, mut points) = (Vec::new(), Vec::new());
        source(f, &service(f, 0))
            .stream_resumable(&ctx(), &mut out, None, &mut |p| points.push(p.clone()))
            .unwrap_or_else(|e| panic!("{}: {e}", f.name));
        (out, points)
    }

    #[test]
    fn there_are_fixtures_with_several_fragments_and_key_changes_to_cut() {
        let f = fixtures();
        assert!(f.len() >= 3, "{} fixtures", f.len());
        assert!(
            f.iter().any(|f| f.keys.iter().filter(|k| !k.is_empty()).count() > 1),
            "one changes keys"
        );
    }

    #[test]
    fn the_resumable_path_writes_the_same_bytes_as_the_plain_one_and_reports_each_fragment() {
        for f in fixtures() {
            let mut plain = Vec::new();
            source(&f, &service(&f, 0)).stream(&ctx(), &mut plain).expect("plain");
            let (out, points) = whole(&f);
            assert_eq!(out, plain, "{}: the same bytes", f.name);
            assert_eq!(points.len(), f.keys.len(), "{}: a point after every fragment", f.name);
            let last = points.last().unwrap();
            assert_eq!(
                last.out_bytes,
                out.len() as u64,
                "{}: the last point is the end of the output",
                f.name
            );
            assert_eq!(last.source_offset, f.file.len() as u64, "{}: and of the source", f.name);
            assert_eq!(last.source_len, f.file.len() as u64);
            assert!(
                points
                    .windows(2)
                    .all(|w| w[1].fragments == w[0].fragments + 1 && w[1].out_bytes > w[0].out_bytes)
            );
        }
    }

    #[test]
    fn a_download_cut_off_at_any_sample_resumes_into_exactly_the_bytes_of_an_uninterrupted_one() {
        let mut resumed = 0;
        for f in fixtures() {
            let (full, _) = whole(&f);
            for cut in 1..200 {
                let (mut part, mut last) = (Vec::new(), None);
                let r = source(&f, &service(&f, cut))
                    .stream_resumable(&ctx(), &mut part, None, &mut |p| last = Some(p.clone()));
                if r.is_ok() {
                    break; // the key service no longer drops: past the last sample
                }
                // Cut before the first fragment was in: nothing to resume, the download simply starts again.
                let Some(point) = last else {
                    assert!(part.len() < full.len(), "{} cut={cut}", f.name);
                    continue;
                };
                assert_eq!(
                    part.len() as u64,
                    point.out_bytes,
                    "{} cut={cut}: only whole fragments were written",
                    f.name
                );

                let mut rest = Vec::new();
                source(&f, &service(&f, 0))
                    .stream_resumable(&ctx(), &mut rest, Some(&point), &mut |_| {})
                    .unwrap_or_else(|e| panic!("{} cut={cut}: resume: {e}", f.name));
                let joined: Vec<u8> = [part, rest].concat();
                assert_eq!(joined, full, "{} cut={cut}: byte for byte", f.name);
                resumed += 1;
            }
        }
        assert!(resumed >= 6, "{resumed} cut points were resumed");
    }

    #[test]
    fn a_resume_after_a_resume_still_gives_the_same_bytes() {
        let f = fixtures().into_iter().max_by_key(|f| f.keys.len()).unwrap();
        let (full, _) = whole(&f);
        // Cut early; resume with a service that is cut again a little later; resume once more.
        let (mut part, mut p1) = (Vec::new(), None);
        let first = (1..200)
            .find(|&cut| {
                part.clear();
                p1 = None;
                source(&f, &service(&f, cut))
                    .stream_resumable(&ctx(), &mut part, None, &mut |p| p1 = Some(p.clone()))
                    .is_err()
                    && p1.is_some()
            })
            .expect("a first cut");
        let p1 = p1.unwrap();
        let second = (1..200).find(|&cut| {
            let mut mid = Vec::new();
            let mut p2 = None;
            let r = source(&f, &service(&f, cut))
                .stream_resumable(&ctx(), &mut mid, Some(&p1), &mut |p| p2 = Some(p.clone()));
            r.is_err() && p2.is_some()
        });
        let Some(second) = second else {
            return; // the file has no second cut point after the first: one resume already covers it
        };
        let (mut mid, mut p2) = (Vec::new(), None);
        let _ = source(&f, &service(&f, second))
            .stream_resumable(&ctx(), &mut mid, Some(&p1), &mut |p| p2 = Some(p.clone()));
        let p2 = p2.unwrap();
        assert!(p2.fragments > p1.fragments, "cut {first} then {second}");
        let mut rest = Vec::new();
        source(&f, &service(&f, 0))
            .stream_resumable(&ctx(), &mut rest, Some(&p2), &mut |_| {})
            .unwrap();
        assert_eq!([part, mid, rest].concat(), full);
    }

    #[test]
    fn a_point_for_another_file_or_length_is_refused_before_anything_is_written() {
        let f = fixtures().into_iter().max_by_key(|f| f.keys.len()).unwrap();
        let (_, points) = whole(&f);
        let point = points[1].clone();
        let refused = |p: &ResumePoint| {
            let mut out = Vec::new();
            let e = source(&f, &service(&f, 0))
                .stream_resumable(&ctx(), &mut out, Some(p), &mut |_| {})
                .expect_err("refused");
            assert!(e.downcast_ref::<ResumeRefused>().is_some(), "{e}");
            assert!(out.is_empty(), "nothing written");
        };
        // The same file and keys resume (the query of the URL is not part of the name).
        let mut ok = Vec::new();
        source(&f, &service(&f, 0))
            .stream_resumable(&ctx(), &mut ok, Some(&point), &mut |_| {})
            .expect("resumes");
        let mut other = point.clone();
        other.fingerprint = "0000000000000000".into();
        refused(&other);
        let mut longer = point.clone();
        longer.source_len += 1000;
        refused(&longer);
    }

    #[test]
    fn the_fingerprint_ignores_the_query_and_tells_files_and_keys_apart() {
        let keys = vec!["skd://a".to_owned(), String::new()];
        let base = fingerprint("https://cdn/x/track.m4a?token=1", &keys);
        assert_eq!(base, fingerprint("https://cdn/x/track.m4a?token=2", &keys));
        assert_eq!(base, fingerprint("https://cdn/x/track.m4a", &keys));
        assert_ne!(base, fingerprint("https://cdn/x/other.m4a?token=1", &keys));
        assert_ne!(
            base,
            fingerprint("https://cdn/x/track.m4a", &["skd://b".to_owned(), String::new()])
        );
        assert_ne!(base, fingerprint("https://cdn/x/track.m4a", &["skd://a".to_owned()]));
    }

    #[test]
    fn the_seekable_source_streams_the_whole_file_and_reports_what_goes_wrong() {
        let f = fixtures().into_iter().next().unwrap();
        let media = CbcsMedia {
            file_url: "http://fixture/track.m4a".into(),
            key_uris: f.keys.clone(),
            kid_base64: String::new(),
            segment_durations: vec![10.0; f.keys.len() + 5],
        };
        let seekable = |dial: bool| {
            let mut e = env(&service(&f, 0), f.file.clone());
            if !dial {
                e.dialer = Arc::new(NoDial);
            }
            unchecked_seekable(cbcs_seekable_source(e, TEST_ADAM_ID, &media, f.duration_ms))
        };
        let good = seekable(true);
        let mut plain = Vec::new();
        source(&f, &service(&f, 0)).stream(&ctx(), &mut plain).unwrap();
        assert!(good.as_seekable().is_some());
        let mut out = Vec::new();
        good.stream(&ctx(), &mut out).unwrap();
        assert_eq!(out, plain);
        let mut out = Vec::new();
        let mut points = Vec::new();
        let r = good.as_resumable().unwrap();
        r.stream_resumable(&ctx(), &mut out, None, &mut |p| points.push(p.clone()))
            .unwrap();
        assert_eq!(out, plain);
        // Resuming from the first point gives exactly the rest.
        let mut rest = Vec::new();
        r.stream_resumable(&ctx(), &mut rest, Some(&points[0]), &mut |_| {})
            .unwrap();
        assert_eq!(rest, plain[points[0].out_bytes as usize..]);
        // Seeking past the last fragment the file holds is an error, not an empty success.
        let (late, _) = good.source_from(10.0 * (f.keys.len() + 2) as f64);
        let err = late.stream(&ctx(), &mut Vec::new()).unwrap_err().to_string();
        assert!(err.contains("EOF before"), "{err}");
        let bad = seekable(false);
        assert!(bad.stream(&ctx(), &mut Vec::new()).is_err());
        assert!(
            bad.stream_resumable(&ctx(), &mut Vec::new(), None, &mut |_| {})
                .is_err()
        );
    }
}
