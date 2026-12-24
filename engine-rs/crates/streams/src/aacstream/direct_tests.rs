//! `direct_test.go` and `improvements_decision_test.go`.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use bad_apple_core::context::Context;
use bad_apple_http::{HttpGet, HttpResponse};
use bad_apple_mp4::{Fragment, InitSegment, SYNC_SAMPLE_FLAGS, Sample};

use super::cache::put_cached_mv_segment;
use super::direct::*;
use super::download::download_mv_segments_streaming;
use super::download_tests::Env;
use super::license::stable_cache_key;

const TS: u32 = 24;

fn build_init() -> Vec<u8> {
    let mut init = InitSegment::create_empty();
    init.add_empty_track(TS, "video", "und");
    init.encode_to_vec().unwrap()
}

/// A segment of `n` one-second fragments starting at `start_sec` on the raw timeline, and each fragment's byte offset.
fn build_segment(start_sec: u32, n: u32, payload: usize) -> (Vec<u8>, Vec<usize>) {
    let (mut b, mut offs) = (Vec::new(), Vec::new());
    for i in 0..n {
        let mut frag = Fragment::create(i + 1, 1);
        frag.add_full_sample(
            Sample {
                flags: SYNC_SAMPLE_FLAGS,
                dur: TS,
                size: payload as u32,
                composition_time_offset: 0,
            },
            u64::from((start_sec + i) * TS),
            &vec![(i + 1) as u8; payload],
        );
        offs.push(b.len());
        b.extend(frag.encode_to_vec().unwrap());
    }
    (b, offs)
}

/// Serves files with HTTP `Range` support, counting requests and the bytes of ranged replies.
struct RangeServer {
    files: HashMap<String, Vec<u8>>,
    honour_range: bool,
    reqs: AtomicI32,
    ranged_bytes: AtomicI64,
}

impl RangeServer {
    fn new(files: &[(&str, &[u8])], honour_range: bool) -> Arc<RangeServer> {
        Arc::new(RangeServer {
            files: files
                .iter()
                .map(|(k, v)| (format!("http://fake{k}"), v.to_vec()))
                .collect(),
            honour_range,
            reqs: AtomicI32::new(0),
            ranged_bytes: AtomicI64::new(0),
        })
    }
}

impl HttpGet for RangeServer {
    fn get(&self, ctx: &Context, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
        self.get_with_headers(ctx, url, headers).map(|(r, _)| r)
    }

    fn get_with_headers(
        &self,
        _: &Context,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<(HttpResponse, Vec<(String, String)>)> {
        self.reqs.fetch_add(1, Ordering::SeqCst);
        let reply = |status, body: Vec<u8>, hdrs| {
            Ok((
                HttpResponse {
                    status,
                    body: Box::new(Cursor::new(body)),
                },
                hdrs,
            ))
        };
        let Some(data) = self.files.get(url) else {
            return reply(404, Vec::new(), Vec::new());
        };
        let range = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("range"))
            .map(|(_, v)| *v);
        let Some(h) = range.filter(|_| self.honour_range) else {
            return reply(200, data.clone(), Vec::new());
        };
        let (a, b) = h.trim_start_matches("bytes=").split_once('-').expect("a range");
        let (a, mut b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
        if a >= data.len() {
            return reply(416, Vec::new(), Vec::new());
        }
        b = b.min(data.len() - 1);
        self.ranged_bytes.fetch_add((b - a + 1) as i64, Ordering::SeqCst);
        reply(
            206,
            data[a..=b].to_vec(),
            vec![("content-range".into(), format!("bytes {a}-{b}/{}", data.len()))],
        )
    }
}

#[test]
fn a_direct_plan_picks_the_fragment_that_holds_the_target() {
    let init = build_init();
    let (seg, offs) = build_segment(10, 5, 4000); // raw 10..15 s
    let (next1, _) = build_segment(15, 2, 3000);
    let (next2, _) = build_segment(17, 2, 3000);
    let srv = RangeServer::new(
        &[
            ("/init.mp4", &init),
            ("/s1.m4s", &seg),
            ("/s2.m4s", &next1),
            ("/s3.m4s", &next2),
        ],
        true,
    );
    let _e = Env::with_client(srv);
    let rest = || vec!["http://fake/s2.m4s".to_owned(), "http://fake/s3.m4s".to_owned()];
    let ctx = Context::background();

    let cases = [
        ("before the segment", 5.0, 0usize),
        ("first fragment", 10.2, 0),
        ("middle", 12.5, 2),
        ("exact boundary", 13.0, 3),
        ("last fragment", 14.9, 4),
        ("past the end", 99.0, 4),
    ];
    for (name, target, frag) in cases {
        let p = plan_direct_seek(
            &ctx,
            "http://fake/init.mp4",
            "http://fake/s1.m4s",
            rest(),
            target - 10.0,
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(p.frag_off as usize, offs[frag], "{name}: fragment {frag}");
        assert_eq!(p.raw_frag_start, (10 + frag) as f64, "{name}");
        assert_eq!(p.raw_seg_start, 10.0, "{name}");
        assert_eq!(p.seg_size, seg.len() as i64, "{name}");
    }

    // The stream: the init segment, the target tail, then the following segments in order.
    let p = plan_direct_seek(&ctx, "http://fake/init.mp4", "http://fake/s1.m4s", rest(), 2.5).unwrap();
    let mut out = Vec::new();
    p.stream(&ctx, &mut out).unwrap();
    let want = [init.as_slice(), &seg[offs[2]..], &next1, &next2].concat();
    assert_eq!(out.len(), want.len(), "stream length");
    assert!(out == want, "stream mismatch");

    // The last segment has nothing to continue with.
    let p = plan_direct_seek(&ctx, "http://fake/init.mp4", "http://fake/s3.m4s", Vec::new(), 1.2).unwrap();
    let mut out = Vec::new();
    p.stream(&ctx, &mut out).unwrap();
    let (_, off3) = build_segment(17, 2, 3000);
    assert!(
        out == [init.as_slice(), &next2[off3[1]..]].concat(),
        "the tail of the final segment is emitted exactly"
    );
}

#[test]
fn planning_a_direct_seek_reads_headers_not_payloads() {
    let init = build_init();
    let (seg, _) = build_segment(10, 5, 200_000); // about 1 MB
    let srv = RangeServer::new(&[("/init.mp4", &init), ("/s1.m4s", &seg)], true);
    let _e = Env::with_client(srv.clone());
    plan_direct_seek(
        &Context::background(),
        "http://fake/init.mp4",
        "http://fake/s1.m4s",
        Vec::new(),
        3.5,
    )
    .unwrap();
    // Mapping four fragments reads 16 KiB windows, never whole 200 KB payloads.
    let got = srv.ranged_bytes.load(Ordering::SeqCst);
    let max = 5 * DIRECT_PROBE_WINDOW;
    assert!(got <= max, "planning transferred {got} bytes, want <= {max}");
}

#[test]
fn a_segment_that_cannot_be_seeked_at_fragment_level_is_reported_unsupported() {
    let init = build_init();
    let (seg, _) = build_segment(10, 3, 1000);
    let ctx = Context::background();
    let is_unsupported = |r: Result<DirectPlan>| {
        let e = r.expect_err("a plan");
        assert!(bad_apple_core::is::<DirectUnsupported>(&e), "err = {e}");
    };
    {
        // A server that ignores Range.
        let _e = Env::with_client(RangeServer::new(&[("/init.mp4", &init), ("/s1.m4s", &seg)], false));
        is_unsupported(plan_direct_seek(
            &ctx,
            "http://fake/init.mp4",
            "http://fake/s1.m4s",
            Vec::new(),
            1.0,
        ));
        // A byte-range playlist entry.
        is_unsupported(plan_direct_seek(
            &ctx,
            "http://fake/init.mp4",
            "http://fake/s1.m4s#bytes=0-100",
            Vec::new(),
            1.0,
        ));
    }
    // A segment that is not fMP4.
    let junk = vec![b'x'; 100];
    let _e = Env::with_client(RangeServer::new(&[("/init.mp4", &init), ("/s1.m4s", &junk)], true));
    is_unsupported(plan_direct_seek(
        &ctx,
        "http://fake/init.mp4",
        "http://fake/s1.m4s",
        Vec::new(),
        1.0,
    ));
}

#[test]
fn the_content_range_total_is_the_number_after_the_slash() {
    assert_eq!(total_from_content_range("bytes 0-99/1234").unwrap(), 1234);
    for bad in [
        "",
        "bytes 0-99",
        "bytes 0-99/",
        "bytes 0-99/x",
        "bytes 0-99/0",
        "bytes 0-99/-5",
    ] {
        assert!(total_from_content_range(bad).is_err(), "{bad:?}");
    }
}

// ── improvements_decision_test.go ──

struct Sink(Arc<AtomicBool>);
impl std::io::Write for Sink {
    fn write(&mut self, p: &[u8]) -> std::io::Result<usize> {
        if p.windows(4).any(|w| w == b"SEG0") {
            self.0.store(true, Ordering::SeqCst);
        }
        Ok(p.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Segment 0 must reach the writer while segment 1 is still downloading: segment 1's reply waits for segment 0 to have
/// been written, so a download-everything-then-write implementation would never release it.
#[test]
fn segment_zero_is_streamed_before_later_segments_finish() {
    let delivered = Arc::new(AtomicBool::new(false));
    let d = delivered.clone();
    let _e = Env::new(move |_, url, _| match url {
        "http://fake/0" => Ok(HttpResponse {
            status: 200,
            body: Box::new(Cursor::new(b"SEG0".to_vec())),
        }),
        "http://fake/1" => {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !d.load(Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            let (status, body) = if d.load(Ordering::SeqCst) {
                (200, b"SEG1".to_vec())
            } else {
                (500, b"seg0 not streamed first".to_vec())
            };
            Ok(HttpResponse {
                status,
                body: Box::new(Cursor::new(body)),
            })
        }
        _ => Ok(HttpResponse {
            status: 404,
            body: Box::new(Cursor::new(Vec::new())),
        }),
    });
    let urls = vec!["http://fake/0".to_owned(), "http://fake/1".to_owned()];
    let mut sink = Sink(delivered);
    let started = Instant::now();
    download_mv_segments_streaming(&Context::background(), &urls, &mut sink, 2).expect("streaming download failed");
    assert!(started.elapsed() < Duration::from_secs(5), "NOT streaming: a deadlock");
}

fn bx(typ: &str, payload: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(8 + payload.len());
    b.extend(((8 + payload.len()) as u32).to_be_bytes());
    b.extend(typ.as_bytes());
    b.extend(payload);
    b
}

/// Yields at most `chunk` bytes per read, as arbitrary network or pipe fragmentation does.
struct Chunked {
    data: Vec<u8>,
    pos: usize,
    chunk: usize,
}

impl std::io::Read for Chunked {
    fn read(&mut self, p: &mut [u8]) -> std::io::Result<usize> {
        let n = self.chunk.min(p.len()).min(self.data.len() - self.pos);
        p[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

fn split_boxes(mut r: impl std::io::Read) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut head = [0u8; 8];
    loop {
        match r.read_exact(&mut head) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => panic!("read header: {e}"),
        }
        let size = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
        let mut payload = vec![0u8; size - 8];
        r.read_exact(&mut payload).expect("read payload");
        out.push((String::from_utf8_lossy(&head[4..8]).into_owned(), payload));
    }
    out
}

/// A length-prefixed box stream reassembles identically wherever the reads split.
#[test]
fn a_length_prefixed_stream_reassembles_across_any_read_boundary() {
    let whole = [
        bx("ftyp", b"iso5\x00\x00\x02\x00"),
        bx("moof", &[0xAB; 40]),
        bx("mdat", &[0xCD; 500]),
        bx("moof", &[0xEF; 40]),
        bx("mdat", &[0x12; 733]),
    ]
    .concat();
    let reference = split_boxes(Cursor::new(whole.clone()));
    for chunk in [1, 2, 3, 7, 13, 64, 257, 1024] {
        let got = split_boxes(Chunked {
            data: whole.clone(),
            pos: 0,
            chunk,
        });
        assert_eq!(got, reference, "chunk={chunk}");
    }
}

/// Every top-level `moof` is locatable with its byte offset by scanning the stream.
#[test]
fn a_moof_byte_offset_index_is_buildable_by_a_forward_scan() {
    let stream = [
        bx("ftyp", b"iso5\x00\x00\x02\x00"),
        bx("moof", &[1; 32]),
        bx("mdat", &[2; 200]),
        bx("moof", &[3; 32]),
        bx("mdat", &[4; 200]),
        bx("moof", &[5; 32]),
        bx("mdat", &[6; 200]),
    ]
    .concat();
    let (mut moofs, mut off) = (Vec::new(), 0usize);
    while off + 8 <= stream.len() {
        let size = u32::from_be_bytes(stream[off..off + 4].try_into().unwrap()) as usize;
        if &stream[off + 4..off + 8] == b"moof" {
            moofs.push(off);
        }
        off += size;
    }
    assert_eq!(moofs.len(), 3, "found {moofs:?}");
    assert!(moofs.windows(2).all(|w| w[0] < w[1]), "non-monotonic offsets {moofs:?}");
}

#[test]
fn a_segment_with_a_broken_fragment_chain_is_reported_unsupported() {
    let init = build_init();
    let (seg, offs) = build_segment(10, 2, 1000);
    let moof_len = u32::from_be_bytes(seg[..4].try_into().unwrap()) as usize;
    let patched = |at: usize, with: &[u8]| {
        let mut v = seg.clone();
        v[at..at + with.len()].copy_from_slice(with);
        v
    };
    let mut large_short = patched(moof_len, &1u32.to_be_bytes());
    large_short.truncate(moof_len + 12);
    for (name, bad) in [
        ("short", seg[..8].to_vec()),
        ("implausible moof", patched(0, &u32::MAX.to_be_bytes())),
        ("no mdat", patched(moof_len + 4, b"free")),
        ("small mdat", patched(moof_len, &4u32.to_be_bytes())),
        ("short large size", large_short),
        ("past the file", patched(moof_len, &(1u32 << 30).to_be_bytes())),
        ("cut before the mdat", seg[..moof_len].to_vec()),
        (
            "no traf",
            [
                &16u32.to_be_bytes()[..],
                b"moof",
                &8u32.to_be_bytes(),
                b"free",
                &seg[moof_len..offs[1]],
            ]
            .concat(),
        ),
    ] {
        let _e = Env::with_client(RangeServer::new(&[("/init.mp4", &init), ("/s1.m4s", &bad)], true));
        let r = plan_direct_seek(
            &Context::background(),
            "http://fake/init.mp4",
            "http://fake/s1.m4s",
            Vec::new(),
            1.5,
        );
        let e = r.expect_err(name);
        assert!(bad_apple_core::is::<DirectUnsupported>(&e), "{name}: {e}");
    }
    // An empty segment has no first fragment to start at.
    let _e = Env::with_client(RangeServer::new(&[("/init.mp4", &init), ("/s1.m4s", b"")], true));
    assert!(
        plan_direct_seek(
            &Context::background(),
            "http://fake/init.mp4",
            "http://fake/s1.m4s",
            Vec::new(),
            0.0
        )
        .is_err()
    );
}

#[test]
fn a_tail_or_following_segment_that_cannot_be_fetched_is_an_error() {
    let init = build_init();
    let (seg, _) = build_segment(10, 2, 1000);
    let srv = RangeServer::new(&[("/init.mp4", &init), ("/s1.m4s", &seg)], true);
    let _e = Env::with_client(srv);
    let ctx = Context::background();
    let p = plan_direct_seek(
        &ctx,
        "http://fake/init.mp4",
        "http://fake/s1.m4s",
        vec!["http://fake/gone.m4s".to_owned()],
        0.0,
    )
    .unwrap();
    assert!(p.stream(&ctx, &mut Vec::new()).is_err());
}

#[test]
fn a_cached_segment_is_planned_from_memory() {
    let init = build_init();
    let (seg, offs) = build_segment(10, 3, 1000);
    let srv = RangeServer::new(&[("/init.mp4", &init)], true);
    let _e = Env::with_client(srv);
    let url = "http://fake/cached.m4s";
    put_cached_mv_segment(&stable_cache_key(url), &seg);
    let ctx = Context::background();
    let p = plan_direct_seek(&ctx, "http://fake/init.mp4", url, Vec::new(), 1.0).unwrap();
    assert_eq!((p.frag_off as usize, p.probes), (offs[1], 0));
    let mut out = Vec::new();
    p.stream(&ctx, &mut out).unwrap();
    assert_eq!(out, [init.as_slice(), &seg[offs[1]..]].concat());
    assert_eq!(
        direct_unsupported().to_string(),
        "fragment-level seek unsupported for this segment"
    );
}
