//! The segmented music-video routes end to end: a session over a source that writes a real (FFmpeg-made) fragmented MP4, or a
//! hand-built one that can be held back part-way.

use std::io::Write;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_core::media::{Metadata, OpenRequest, Provider, Session as MediaSession, Track};
use bad_apple_core::pipeline::{Codec, DirectInfo, DirectSeekable, SeekableSource, Source, Stage, Stream, StreamKind};
use serde_json::Value;

use crate::testutil::{DirectFixture, Rig, body_of, direct_fixture, rig};

/// Six one-second GOPs of 64x64 H.264 in a fragmented MP4.
fn real_fmp4() -> &'static [u8] {
    static F: OnceLock<Vec<u8>> = OnceLock::new();
    F.get_or_init(|| {
        let out = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("testsrc=size=64x64:rate=25:duration=6")
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "25", "-bf", "0"])
            .args([
                "-movflags",
                "frag_keyframe+empty_moov+default_base_moof",
                "-f",
                "mp4",
                "pipe:1",
            ])
            .output()
            .expect("ffmpeg");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Writes the whole real video.
    Real,
    /// The source fails at once.
    Broken,
}

#[derive(Clone)]
struct Video {
    mode: Mode,
    /// Set while the from-0 stream must not finish.
    hold: Arc<AtomicBool>,
    opened: Arc<AtomicUsize>,
    direct: Option<Direct>,
}

/// The fragment-level plan: the fixture, in two writes with a gate between.
#[derive(Clone)]
struct Direct {
    fx: DirectFixture,
    /// Bytes of the fragments written before the gate opens.
    first: usize,
    gate: Arc<AtomicBool>,
    fail_after_gate: bool,
}

impl Source for Video {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        if self.mode == Mode::Broken {
            return Err(anyhow!("no such segment"));
        }
        let data = real_fmp4();
        let half = data.len() / 2;
        w.write_all(&data[..half])?;
        // The hold ends by itself: a request waiting for FFmpeg, which may want more input first, must not hang the test.
        let held = Instant::now();
        while self.hold.load(Ordering::SeqCst) && held.elapsed() < Duration::from_secs(10) {
            ctx.check()?;
            std::thread::sleep(Duration::from_millis(5));
        }
        w.write_all(&data[half..])?;
        Ok(())
    }

    fn as_seekable(&self) -> Option<&dyn SeekableSource> {
        Some(self)
    }
}

impl SeekableSource for Video {
    fn source_from(&self, start_sec: f64) -> (Arc<dyn Source>, f64) {
        (Arc::new(self.clone()), start_sec.floor())
    }

    fn as_direct(&self) -> Option<&dyn DirectSeekable> {
        self.direct.as_ref().map(|_| self as &dyn DirectSeekable)
    }
}

impl DirectSeekable for Video {
    fn direct_source_from(&self, _: &Context, start_sec: f64) -> Result<(Arc<dyn Source>, DirectInfo)> {
        Ok((
            Arc::new(self.direct.clone().expect("direct")),
            DirectInfo {
                start_sec: start_sec.floor(),
                ts_offset: -10.0,
            },
        ))
    }
}

impl Source for Direct {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        let all: Vec<u8> = self.fx.frags.concat();
        w.write_all(&self.fx.init)?;
        w.write_all(&all[..self.first])?;
        while !self.gate.load(Ordering::SeqCst) {
            ctx.check()?;
            std::thread::sleep(Duration::from_millis(5));
        }
        if self.fail_after_gate {
            return Err(anyhow!("connection reset"));
        }
        w.write_all(&all[self.first..])?;
        Ok(())
    }
}

struct Copy;

impl Stage for Copy {
    fn process(&self, _: &Context, r: &mut dyn std::io::Read, w: &mut dyn Write) -> Result<()> {
        std::io::copy(r, w)?;
        Ok(())
    }
}

struct VideoProvider(Video, &'static str);

impl Provider for VideoProvider {
    fn open(&self, _: &Context, _: &OpenRequest) -> Result<MediaSession> {
        let src = self.0.clone();
        Ok(MediaSession {
            kind: "mv".into(),
            metadata: Metadata::default(),
            tracks: vec![Track {
                kind: StreamKind::Video,
                codec: Codec::H264,
                codec_string: self.1.into(),
                sample_rate: 0,
                bit_depth: 0,
                bit_rate: 0,
                channel_count: 0,
                codec_mime_type: String::new(),
                spatial_audio: String::new(),
                open: Arc::new(move |_| {
                    Ok(Stream {
                        kind: StreamKind::Video,
                        codec: Codec::H264,
                        stages: vec![Arc::new(Copy)],
                        ..Stream::new(Arc::new(src.clone()))
                    })
                }),
            }],
            ..Default::default()
        })
    }
}

fn video(mode: Mode) -> Video {
    Video {
        mode,
        hold: Default::default(),
        opened: Default::default(),
        direct: None,
    }
}

fn open(v: Video) -> (Rig, String) {
    let r = rig(VideoProvider(v, "avc1.640028"));
    let id = r.open_video("123").id.clone();
    (r, id)
}

fn url(id: &str, rest: &str) -> String {
    format!("/api/v1/playback/{id}/vseg/{rest}")
}

fn get(r: &Rig, id: &str, rest: &str) -> (u16, Vec<u8>) {
    let resp = r.call("GET", &url(id, rest), "");
    let status = resp.status;
    (status, body_of(resp))
}

fn json(r: &Rig, id: &str, rest: &str) -> Value {
    let (code, body) = get(r, id, rest);
    assert_eq!(code, 200, "{rest}: {}", String::from_utf8_lossy(&body));
    serde_json::from_slice(&body).expect("json")
}

fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn kind_of(data: &[u8]) -> &[u8] {
    &data[4..8]
}

#[test]
fn a_whole_video_is_served_as_init_and_numbered_fragments() {
    let v = video(Mode::Real);
    let opened = v.opened.clone();
    let (r, id) = open(v);
    assert_eq!(json(&r, &id, "manifest")["frags"], serde_json::json!([]));
    let (code, init) = get(&r, &id, "init");
    assert_eq!((code, kind_of(&init)), (200, &b"ftyp"[..]));
    let (code, first) = get(&r, &id, "seg/0");
    assert_eq!((code, kind_of(&first)), (200, &b"moof"[..]));
    until("the producer to finish", || json(&r, &id, "manifest")["done"] == true);
    let m = json(&r, &id, "manifest");
    assert_eq!(m["err"], false);
    assert_eq!(m["codecs"], "avc1.640028");
    let frags = m["frags"].as_array().expect("frags").len();
    assert_eq!(frags, 6, "one fragment per one-second GOP: {m}");
    let (code, last) = get(&r, &id, "seg/5");
    assert_eq!((code, kind_of(&last)), (200, &b"moof"[..]));
    assert_eq!(get(&r, &id, "seg/6").0, 404);
    assert_eq!(get(&r, &id, "seg/-1").0, 400);
    assert_eq!(get(&r, &id, "seg/x").0, 400);
    assert_eq!(get(&r, &id, "seek?t=nope").0, 400);
    // A seek inside what the from-0 producer already has starts nothing new.
    let s = json(&r, &id, "seek?t=2.5");
    assert_eq!(
        (s["n"].as_i64(), s["t"].as_f64(), s["reinit"].as_bool()),
        (Some(2), Some(2.0), Some(false))
    );
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    // The finished stream was committed to the disk cache.
    let dc = r.e.disk_cache.as_ref().expect("cache");
    until("the commit", || dc.path("123", "mv-vseg").is_some());
    assert_eq!(r.call("DELETE", &format!("/api/v1/playback/{id}/vseg"), "").status, 204);
    assert_eq!(json(&r, &id, "manifest")["done"], false);
}

#[test]
fn a_seek_past_the_from_zero_producer_starts_a_second_one_and_reuses_its_cache_file() {
    let v = video(Mode::Real);
    v.hold.store(true, Ordering::SeqCst);
    let (hold, opened) = (v.hold.clone(), v.opened.clone());
    let (r, id) = open(v);
    assert_eq!(get(&r, &id, "init").0, 200);
    // Beyond what the held base producer can have indexed: a second producer (direct seek is not offered by this source).
    let s = json(&r, &id, "seek?t=40.5");
    assert_eq!((s["n"].as_i64(), s["t"].as_f64()), (Some(0), Some(40.0)));
    until("the seek producer to open its source", || {
        opened.load(Ordering::SeqCst) == 2
    });
    // A second seek to the same segment boundary while the first producer still writes that file gets its own file.
    let s = json(&r, &id, "seek?t=40.9&direct=0");
    assert_eq!(s["t"].as_f64(), Some(40.0));
    until("the duplicate producer", || opened.load(Ordering::SeqCst) == 3);
    hold.store(false, Ordering::SeqCst);
    until("the active producer to finish", || {
        json(&r, &id, "manifest")["done"] == true
    });
    // A seek the active seek producer already covers is answered from it.
    let n_opened = opened.load(Ordering::SeqCst);
    assert_eq!(json(&r, &id, "seek?t=3")["n"].as_i64(), Some(3));
    assert_eq!(opened.load(Ordering::SeqCst), n_opened);
    assert_eq!(r.call("DELETE", &format!("/api/v1/playback/{id}/vseg"), "").status, 204);
}

#[test]
fn a_finished_seek_is_replayed_from_the_disk_cache_without_a_producer() {
    let v = video(Mode::Real);
    v.hold.store(true, Ordering::SeqCst);
    let (hold, opened) = (v.hold.clone(), v.opened.clone());
    let (r, id) = open(v);
    assert_eq!(get(&r, &id, "init").0, 200);
    json(&r, &id, "seek?t=30");
    until("both producers", || opened.load(Ordering::SeqCst) == 2);
    hold.store(false, Ordering::SeqCst);
    let dc = r.e.disk_cache.clone().expect("cache");
    until("the seek commit", || dc.path("123", "mv-vseg-seek-30.000").is_some());
    // A fresh session of the same asset finds it.
    assert_eq!(r.call("DELETE", &format!("/api/v1/playback/{id}"), "").status, 204);
    let id2 = r.open_video("123").id.clone();
    let before = opened.load(Ordering::SeqCst);
    assert_eq!(json(&r, &id2, "seek?t=30&direct=0")["t"].as_f64(), Some(30.0));
    assert_eq!(opened.load(Ordering::SeqCst), before);
    let m = json(&r, &id2, "manifest");
    assert_eq!(
        (m["done"].as_bool(), m["frags"].as_array().map(Vec::len)),
        (Some(true), Some(6))
    );
    assert_eq!(get(&r, &id2, "seg/1").0, 200);
}

#[test]
fn a_damaged_cached_seek_is_produced_again() {
    let v = video(Mode::Real);
    let opened = v.opened.clone();
    let (r, id) = open(v);
    let dc = r.e.disk_cache.clone().expect("cache");
    let w = dc
        .begin_streaming_put("123", "mv-vseg-seek-20.000")
        .expect("put")
        .expect("writer");
    w.write(b"this is not an mp4 file").expect("write");
    w.commit().expect("commit");
    assert_eq!(json(&r, &id, "seek?t=20")["t"].as_f64(), Some(20.0));
    until("a new producer", || opened.load(Ordering::SeqCst) == 1);
    assert_eq!(r.call("DELETE", &format!("/api/v1/playback/{id}/vseg"), "").status, 204);
}

#[test]
fn a_failing_source_fails_the_init_and_fragment_requests() {
    let (r, id) = open(video(Mode::Broken));
    // Which of the two messages it is depends on whether the request or the failure arrives first.
    assert_eq!(get(&r, &id, "init").0, 500);
    assert_eq!(get(&r, &id, "seg/0").0, 500);
    let m = json(&r, &id, "manifest");
    assert_eq!((m["done"].as_bool(), m["err"].as_bool()), (Some(true), Some(true)));
    // The routes are for video sessions only.
    assert_eq!(get(&r, "missing", "init").0, 404);
}

/// Three fragments of 200 kB each, the second cut in the middle at the gate.
fn big_fragments(fail: bool) -> Direct {
    let mut init = bad_apple_mp4::InitSegment::create_empty();
    init.add_empty_track(24, "video", "und");
    let frags: Vec<Vec<u8>> = (0..3u8)
        .map(|i| {
            let mut f = bad_apple_mp4::Fragment::create(u32::from(i) + 1, 1);
            f.add_full_sample(
                bad_apple_mp4::Sample {
                    flags: bad_apple_mp4::SYNC_SAMPLE_FLAGS,
                    dur: 24,
                    size: 200_000,
                    composition_time_offset: 0,
                },
                (10 + u64::from(i)) * 24,
                &vec![i + 1; 200_000],
            );
            f.encode_to_vec().expect("fragment")
        })
        .collect();
    let first = frags[0].len() + 150_000;
    Direct {
        fx: DirectFixture {
            init: init.encode_to_vec().expect("init"),
            frags,
        },
        first,
        gate: Default::default(),
        fail_after_gate: fail,
    }
}

#[test]
fn a_direct_seek_streams_fragments_while_they_are_still_arriving() {
    let d = big_fragments(false);
    let (gate, frags) = (d.gate.clone(), d.fx.frags.clone());
    let v = Video {
        direct: Some(d),
        ..video(Mode::Real)
    };
    let (r, id) = open(v);
    let s = json(&r, &id, "seek?t=7.2");
    assert_eq!(
        (s["direct"].as_bool(), s["t"].as_f64(), s["tsOffset"].as_f64()),
        (Some(true), Some(7.0), Some(-10.0))
    );
    assert_eq!(s["reinit"], true, "the player had the FFmpeg init segment");
    let (code, init) = get(&r, &id, "init");
    assert_eq!((code, kind_of(&init)), (200, &b"ftyp"[..]));
    assert_eq!(get(&r, &id, "seg/0"), (200, frags[0].clone()));
    // Fragment 1 is half written: the response starts now and finishes when the rest arrives.
    let resp = r.call("GET", &url(&id, "seg/1"), "");
    assert_eq!(resp.status, 200);
    let opener = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        gate.store(true, Ordering::SeqCst);
    });
    assert_eq!(body_of(resp), frags[1]);
    opener.join().expect("join");
    assert_eq!(get(&r, &id, "seg/2"), (200, frags[2].clone()));
    assert_eq!(get(&r, &id, "seg/3").0, 404);
    // Without direct seeking the FFmpeg path answers, and the player must take its init segment again.
    let s = json(&r, &id, "seek?t=50&direct=0");
    assert_eq!((s["direct"].as_bool(), s["reinit"].as_bool()), (None, Some(true)));
    assert_eq!(r.call("DELETE", &format!("/api/v1/playback/{id}/vseg"), "").status, 204);
}

#[test]
fn a_direct_stream_that_dies_part_way_ends_the_open_fragment() {
    let d = big_fragments(true);
    let (gate, frags) = (d.gate.clone(), d.fx.frags.clone());
    let (r, id) = open(Video {
        direct: Some(d),
        ..video(Mode::Real)
    });
    assert_eq!(json(&r, &id, "seek?t=1")["direct"], true);
    let resp = r.call("GET", &url(&id, "seg/1"), "");
    gate.store(true, Ordering::SeqCst);
    let got = body_of(resp);
    assert!(
        got.len() < frags[1].len() && frags[1].starts_with(&got),
        "{} bytes",
        got.len()
    );
    until("the failure", || json(&r, &id, "manifest")["err"] == true);
    assert_eq!(get(&r, &id, "seg/9").0, 500);
}

#[test]
fn a_direct_plan_with_no_fragment_falls_back_to_ffmpeg() {
    let fx = direct_fixture(2);
    let gate = Arc::new(AtomicBool::new(true));
    let d = Direct {
        fx,
        first: 0,
        gate,
        fail_after_gate: true,
    };
    let (r, id) = open(Video {
        direct: Some(d),
        ..video(Mode::Real)
    });
    let s = json(&r, &id, "seek?t=15");
    assert_eq!(
        (s["n"].as_i64(), s["t"].as_f64(), s["direct"].as_bool()),
        (Some(0), Some(15.0), None)
    );
    assert_eq!(r.call("DELETE", &format!("/api/v1/playback/{id}/vseg"), "").status, 204);
}
