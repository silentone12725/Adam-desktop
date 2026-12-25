//! `integration_test.go` and `mv_4k_integration_test.go`: live Apple Music integration tests.
//!
//! They are ignored by default (Go skips them) and need credentials in the environment; run them with
//! `cargo test -p bad-apple-e2e -- --ignored live_`:
//!
//! * `AM_TEST_ADAM_ID`    Apple Music track id (e.g. `1488408568`)
//! * `AM_TEST_TOKEN`      bearer token, without the `Bearer ` prefix
//! * `AM_TEST_MUT`        Media User Token (`x-apple-music-user-token`)
//!
//! Optional: `AM_TEST_STOREFRONT` (default `us`), `AM_TEST_CBCS_ADDR` (the FairPlay socket, default `127.0.0.1:10020`),
//! `AM_TEST_ATMOS_ID` (enables the Atmos test), and for the music-video test `AM_TEST_MV_IDS` and `AM_TEST_MV_REQUIRE_4K=1`.
//!
//! Each test writes its evidence to `verification/` at the repository root: a SHA-256, a byte count and a fragment count.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_apple::new_provider_with_cbcs;
use bad_apple_core::cbcs::{CbcsDialer, Conn};
use bad_apple_core::context::{Context, CtxError};
use bad_apple_core::pipeline::StreamKind;
use bad_apple_playback::{Manager, OpenRequest};
use bad_apple_server::adapters::FairPlayAdapter;
use sha2::{Digest, Sha256};

/// `fairplay.DialerFromAddr`: a CBCS connection is a TCP connection to the FairPlay socket.
struct AddrDialer(String);

struct TcpConn(TcpStream);

impl Read for TcpConn {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.0.read(b)
    }
}

impl Write for TcpConn {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Conn for TcpConn {}

impl CbcsDialer for AddrDialer {
    fn dial_cbcs(&self, _: &Context) -> Result<Box<dyn Conn>> {
        Ok(Box::new(TcpConn(TcpStream::connect(&self.0)?)))
    }
}

struct Creds {
    adam_id: String,
    token: String,
    mut_: String,
    storefront: String,
    cbcs_addr: String,
}

/// The credentials, or `None` (the Go test skips) when they are not all set.
fn creds() -> Option<Creds> {
    let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let (Some(adam_id), Some(token), Some(mut_)) = (get("AM_TEST_ADAM_ID"), get("AM_TEST_TOKEN"), get("AM_TEST_MUT"))
    else {
        eprintln!("skipped: needs AM_TEST_ADAM_ID, AM_TEST_TOKEN and AM_TEST_MUT");
        return None;
    };
    Some(Creds {
        adam_id,
        token,
        mut_,
        storefront: get("AM_TEST_STOREFRONT").unwrap_or_else(|| "us".into()),
        cbcs_addr: get("AM_TEST_CBCS_ADDR").unwrap_or_else(|| "127.0.0.1:10020".into()),
    })
}

fn manager(c: &Creds) -> Arc<Manager> {
    Manager::new_with_provider(new_provider_with_cbcs(
        Arc::new(bad_apple_http::Client::new(Duration::from_secs(30))),
        Arc::new(FairPlayAdapter::new()),
        Some(Arc::new(AddrDialer(c.cbcs_addr.clone()))),
        None,
    ))
}

/// `repoRoot`: the repository root, found from this crate's folder.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// `writeArtifact`: writes `verification/<subdir>/<name>`.
fn write_artifact(subdir: &str, name: &str, data: &[u8]) -> PathBuf {
    let dir = repo_root().join("verification").join(subdir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let path = dir.join(name);
    std::fs::write(&path, data).expect("write artifact");
    eprintln!("artifact written: {}", path.display());
    path
}

struct StreamResult {
    bytes: usize,
    sha256: String,
    fragment_count: usize,
}

fn today() -> String {
    // The date only names the artifact; the day count since the epoch is enough to keep runs apart.
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400);
    format!("day{days}")
}

/// `streamTrack`: opens a session and streams its audio into memory, with a hash and a fragment count.
fn stream_track(mgr: &Manager, req: &OpenRequest) -> Result<StreamResult> {
    let (ctx, _c) = Context::background().with_timeout(Duration::from_secs(90));
    let sess = mgr.open(&ctx, req)?;
    let mut buf = Vec::new();
    let res = mgr.stream(&ctx, &sess.id, StreamKind::Audio, &mut buf);
    mgr.release(&sess.id);
    res?;
    let fragment_count = bad_apple_mp4::decode_file(&mut io::Cursor::new(&buf), bad_apple_mp4::DecodeFlags::default())
        .ok()
        .filter(|f| f.is_fragmented())
        .map_or(0, |f| f.segments.len());
    Ok(StreamResult {
        bytes: buf.len(),
        sha256: format!("{:x}", Sha256::digest(&buf)),
        fragment_count,
    })
}

fn open_req(c: &Creds, adam: &str) -> OpenRequest {
    OpenRequest {
        asset_id: adam.into(),
        storefront: c.storefront.clone(),
        token: c.token.clone(),
        mut_: c.mut_.clone(),
        ..Default::default()
    }
}

/// Streams an ALAC track through the engine and records the SHA-256 and fragment count.
#[test]
#[ignore = "live: needs AM_TEST_* credentials"]
fn live_integration_alac() {
    let Some(c) = creds() else { return };
    let mgr = manager(&c);
    let r = stream_track(
        &mgr,
        &OpenRequest {
            lossless: true,
            ..open_req(&c, &c.adam_id)
        },
    )
    .expect("stream");
    eprintln!(
        "ALAC: {} bytes, {} fragments, SHA-256={}…",
        r.bytes,
        r.fragment_count,
        &r.sha256[..16]
    );
    assert!(r.bytes >= 1 << 16, "suspiciously small output: {} bytes", r.bytes);
    let a = serde_json::json!({
        "adamID": c.adam_id, "storefront": c.storefront, "contentType": "alac", "source": "engine-rs",
        "bytes": r.bytes, "sha256": r.sha256, "fragmentCount": r.fragment_count,
    });
    write_artifact(
        "output-hashes",
        &format!("{}-engine-rs-alac-{}.json", c.adam_id, today()),
        serde_json::to_string_pretty(&a).expect("json").as_bytes(),
    );
}

/// Streams an AAC track through the engine (the CTR/Widevine path).
#[test]
#[ignore = "live: needs AM_TEST_* credentials"]
fn live_integration_aac() {
    let Some(c) = creds() else { return };
    let mgr = manager(&c);
    let r = stream_track(&mgr, &open_req(&c, &c.adam_id)).expect("stream");
    eprintln!("AAC: {} bytes, SHA-256={}…", r.bytes, &r.sha256[..16]);
    assert!(r.bytes >= 1 << 16, "suspiciously small output: {} bytes", r.bytes);
    let a = serde_json::json!({
        "adamID": c.adam_id, "storefront": c.storefront, "contentType": "aac", "source": "engine-rs",
        "bytes": r.bytes, "sha256": r.sha256,
    });
    write_artifact(
        "output-hashes",
        &format!("{}-engine-rs-aac-{}.json", c.adam_id, today()),
        serde_json::to_string_pretty(&a).expect("json").as_bytes(),
    );
}

/// Streams an Atmos track (when `AM_TEST_ATMOS_ID` is set).
#[test]
#[ignore = "live: needs AM_TEST_* credentials and AM_TEST_ATMOS_ID"]
fn live_integration_atmos() {
    let Some(c) = creds() else { return };
    let Some(atmos) = std::env::var("AM_TEST_ATMOS_ID").ok().filter(|v| !v.is_empty()) else {
        eprintln!("skipped: AM_TEST_ATMOS_ID not set");
        return;
    };
    let mgr = manager(&c);
    let r = stream_track(
        &mgr,
        &OpenRequest {
            atmos: true,
            ..open_req(&c, &atmos)
        },
    )
    .expect("stream");
    eprintln!(
        "Atmos: {} bytes, {} fragments, SHA-256={}…",
        r.bytes,
        r.fragment_count,
        &r.sha256[..16]
    );
    assert!(r.bytes >= 1 << 16, "suspiciously small output: {} bytes", r.bytes);
    let a = serde_json::json!({
        "adamID": atmos, "storefront": c.storefront, "contentType": "atmos", "source": "engine-rs",
        "bytes": r.bytes, "sha256": r.sha256, "fragmentCount": r.fragment_count,
    });
    write_artifact(
        "output-hashes",
        &format!("{atmos}-engine-rs-atmos-{}.json", today()),
        serde_json::to_string_pretty(&a).expect("json").as_bytes(),
    );
}

/// Opens N sessions at once and checks each produces the output of a reference run.
#[test]
#[ignore = "live: needs AM_TEST_* credentials"]
fn live_integration_concurrent_sessions() {
    const N: usize = 5;
    let Some(c) = creds() else { return };
    let lossless = |c: &Creds| OpenRequest {
        lossless: true,
        ..open_req(c, &c.adam_id)
    };
    let reference = stream_track(&manager(&c), &lossless(&c)).expect("reference");
    eprintln!(
        "Reference: {} bytes SHA-256={}…",
        reference.bytes,
        &reference.sha256[..16]
    );
    let c = Arc::new(c);
    let handles: Vec<_> = (0..N)
        .map(|i| {
            let c = c.clone();
            std::thread::spawn(move || (i, stream_track(&manager(&c), &lossless(&c))))
        })
        .collect();
    let mut mismatches = Vec::new();
    for h in handles {
        let (i, r) = h.join().expect("thread");
        match r {
            Err(e) => panic!("session {i}: {e}"),
            Ok(r) if r.sha256 != reference.sha256 => {
                mismatches.push(format!(
                    "session {i}: sha256={}… want {}…",
                    &r.sha256[..16],
                    &reference.sha256[..16]
                ));
            }
            Ok(_) => {}
        }
    }
    assert!(
        mismatches.is_empty(),
        "concurrent sessions produced different output:\n{}",
        mismatches.join("\n")
    );
    let a = serde_json::json!({
        "adamID": c.adam_id, "storefront": c.storefront, "sessions": N,
        "referenceHash": reference.sha256, "mismatches": mismatches.len(),
    });
    write_artifact(
        "load-tests",
        &format!("{}-concurrent-{N}-{}.json", c.adam_id, today()),
        serde_json::to_string_pretty(&a).expect("json").as_bytes(),
    );
}

/// Cancelling the context mid-stream aborts the pipeline and returns promptly.
#[test]
#[ignore = "live: needs AM_TEST_* credentials"]
fn live_integration_cancel_mid_stream() {
    let Some(c) = creds() else { return };
    let mgr = manager(&c);
    let (ctx, _c) = Context::background().with_timeout(Duration::from_secs(90));
    let sess = mgr
        .open(
            &ctx,
            &OpenRequest {
                lossless: true,
                ..open_req(&c, &c.adam_id)
            },
        )
        .expect("open");
    // Cancel after a short delay, enough for the download to start.
    let (stream_ctx, _s) = ctx.with_timeout(Duration::from_millis(200));
    let start = Instant::now();
    let err = mgr
        .stream(&stream_ctx, &sess.id, StreamKind::Audio, &mut io::sink())
        .err();
    let elapsed = start.elapsed();
    mgr.release(&sess.id);
    match &err {
        None => eprintln!("stream completed before cancel fired: the track may be very small or cached"),
        Some(e) => assert!(
            e.chain().any(|c| matches!(
                c.downcast_ref::<CtxError>(),
                Some(CtxError::DeadlineExceeded | CtxError::Canceled)
            )),
            "expected a context error, got: {e}"
        ),
    }
    eprintln!("cancel mid-stream: returned in {elapsed:?} with err={err:?}");
    assert!(
        elapsed < Duration::from_secs(2),
        "stream took {elapsed:?} after cancel: the context was not propagated promptly"
    );
}

/// Music videos whose master playlists listed heights up to ~1600-1660 (3840 wide) in past engine logs.
const DEFAULT_MV_IDS: [&str; 4] = ["1635027392", "1648127675", "1659004934", "1658776333"];

/// Bytes of decrypted video to collect before stopping.
const MV_SAMPLE_CAP: usize = 6 << 20;

/// Collects up to `cap` bytes, then fails the write so the stream stops early.
struct CapWriter {
    buf: Vec<u8>,
    cap: usize,
}

impl Write for CapWriter {
    fn write(&mut self, p: &[u8]) -> io::Result<usize> {
        let room = self.cap.saturating_sub(self.buf.len());
        if room == 0 {
            return Err(io::Error::other("sample cap reached"));
        }
        let n = p.len().min(room);
        self.buf.extend_from_slice(&p[..n]);
        if n < p.len() {
            return Err(io::Error::other("sample cap reached"));
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Live check of 4K-class music video playback through the engine's own functions: it reports the variant heights Apple
/// offered, the variant chosen and its codec, whether the key request and decryption succeeded, and what the decrypted init
/// segment and first samples look like.
#[test]
#[ignore = "live: needs AM_TEST_TOKEN and AM_TEST_MUT"]
fn live_integration_mv_4k() {
    let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let (Some(token), Some(mut_)) = (get("AM_TEST_TOKEN"), get("AM_TEST_MUT")) else {
        eprintln!("skipped: needs AM_TEST_TOKEN and AM_TEST_MUT");
        return;
    };
    let c = Creds {
        adam_id: String::new(),
        token,
        mut_,
        storefront: get("AM_TEST_STOREFRONT").unwrap_or_else(|| "us".into()),
        cbcs_addr: get("AM_TEST_CBCS_ADDR").unwrap_or_else(|| "127.0.0.1:10020".into()),
    };
    let ids: Vec<String> = match get("AM_TEST_MV_IDS") {
        Some(v) => v
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
        None => DEFAULT_MV_IDS.iter().map(|s| (*s).to_owned()).collect(),
    };
    let require_4k = std::env::var("AM_TEST_MV_REQUIRE_4K").as_deref() == Ok("1");
    let mgr = manager(&c);
    let mut reports = Vec::new();
    for id in &ids {
        let (ctx, _c) = Context::background().with_timeout(Duration::from_secs(120));
        let sess = mgr
            .open(
                &ctx,
                &OpenRequest {
                    video: true,
                    mv_max_height: 2160,
                    ..open_req(&c, id)
                },
            )
            .unwrap_or_else(|e| panic!("open {id} at a 2160 ceiling: {e}"));
        let codec = sess.capabilities.video_codec.clone();
        let hevc = codec.contains("hvc1") || codec.contains("hev1");
        let mut w = CapWriter {
            buf: Vec::new(),
            cap: MV_SAMPLE_CAP,
        };
        let res = mgr.stream(&ctx, &sess.id, StreamKind::Video, &mut w);
        mgr.release(&sess.id);
        if let Err(e) = res
            && !e.to_string().contains("sample cap reached")
            && !e.chain().any(|c| c.to_string().contains("sample cap reached"))
        {
            panic!("stream {id}: {e}");
        }
        let file = bad_apple_mp4::decode_file(&mut io::Cursor::new(&w.buf), bad_apple_mp4::DecodeFlags::default())
            .map_err(|e| anyhow!("{e}"));
        let (init_found, fragments) = match &file {
            Ok(f) => (f.init.is_some(), f.segments.len()),
            Err(_) => (false, 0),
        };
        eprintln!(
            "{id}: offered={:?} codec={codec} hevc={hevc} bytes={} init={init_found} fragments={fragments}",
            sess.video_heights,
            w.buf.len()
        );
        assert!(!w.buf.is_empty(), "{id}: an empty video stream");
        reports.push(serde_json::json!({
            "adamID": id, "offeredHeights": sess.video_heights, "codec": codec, "hevc": hevc,
            "streamedBytes": w.buf.len(), "initSegment": init_found, "fragments": fragments,
        }));
        if require_4k {
            assert!(
                sess.video_heights.iter().any(|h| *h >= 1500),
                "{id}: no 4K-class variant was offered"
            );
        }
    }
    if !reports.is_empty() {
        let out = serde_json::json!({"ceiling": 2160, "results": reports});
        write_artifact(
            "mv-4k",
            &format!("mv-4k-rs-{}.json", today()),
            serde_json::to_string_pretty(&out).expect("json").as_bytes(),
        );
    }
}
