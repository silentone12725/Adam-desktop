//! The playback control routes and the music-video player over a fake sound device.

use std::io::Write;
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_alac::fixture::{BuildOpts, PacketSet, build_fmp4};
use bad_apple_core::context::Context;
use bad_apple_core::media::{Metadata, OpenRequest, Provider, Session as MediaSession, Track};
use bad_apple_core::pipeline::{Codec, SeekableSource, Source, Stream, StreamKind};
use bad_apple_sink::{AudioOutputSink, FakeSink, SinkError};
use serde_json::{Value, json};

use crate::app::App;
use crate::direct::{Direct, SinkFactory};
use crate::engine::Engine;
use crate::mvplay::{Mv, MvRequest};
use crate::testutil::{Rig, body_of};

struct Fake(FakeSink);

impl SinkFactory for Fake {
    fn name(&self) -> &'static str {
        "fake"
    }

    fn make(&self, _: bool) -> Result<Box<dyn AudioOutputSink>, String> {
        Ok(Box::new(self.0.clone()))
    }
}

fn ffmpeg(args: &[&str]) -> Vec<u8> {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error"])
        .args(args)
        .output()
        .expect("ffmpeg");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

const FRAG: &str = "frag_keyframe+empty_moov+default_base_moof";

fn aac() -> Vec<u8> {
    static F: OnceLock<Vec<u8>> = OnceLock::new();
    F.get_or_init(|| {
        ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=8",
            "-ac",
            "2",
            "-c:a",
            "aac",
            "-movflags",
            FRAG,
            "-f",
            "mp4",
            "pipe:1",
        ])
    })
    .clone()
}

fn h264() -> Vec<u8> {
    static F: OnceLock<Vec<u8>> = OnceLock::new();
    F.get_or_init(|| {
        ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x48:rate=25:duration=8",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "25",
            "-bf",
            "0",
            "-movflags",
            FRAG,
            "-f",
            "mp4",
            "pipe:1",
        ])
    })
    .clone()
}

fn wav(channels: &str) -> Vec<u8> {
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=300:sample_rate=48000:duration=4",
        "-ac",
        channels,
        "-c:a",
        "pcm_f32le",
        "-f",
        "wav",
        "pipe:1",
    ])
}

fn alac() -> Vec<u8> {
    let set = PacketSet::escape(48_000, 2, 24, 4096, 48_000 * 8, |f, c| {
        ((f as i32 % 2000) - 1000) * 1000 + i32::from(c)
    });
    build_fmp4(&set, &BuildOpts::real(set.packets.len(), 16))
}

#[derive(Clone)]
struct Bytes(Result<Vec<u8>, String>);

impl SeekableSource for Bytes {
    fn source_from(&self, start_sec: f64) -> (Arc<dyn Source>, f64) {
        (Arc::new(self.clone()), start_sec.floor())
    }
}

impl Source for Bytes {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        ctx.check()?;
        match &self.0 {
            Ok(b) => Ok(w.write_all(b)?),
            Err(e) => Err(anyhow!("{e}")),
        }
    }

    fn as_seekable(&self) -> Option<&dyn SeekableSource> {
        Some(self)
    }
}

struct Slow(Bytes);

impl Source for Slow {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        std::thread::sleep(Duration::from_millis(600));
        self.0.stream(ctx, w)
    }
}

/// A session with an audio track of `codec` and, for a video, a picture track. The asset id picks the content.
struct Catalog;

fn track(kind: StreamKind, codec: Codec, data: Result<Vec<u8>, String>, spatial: &str) -> Track {
    let src: Arc<dyn Source> = Arc::new(Bytes(data));
    Track {
        kind,
        codec,
        codec_string: String::new(),
        sample_rate: 48_000,
        bit_depth: 0,
        bit_rate: 0,
        channel_count: 2,
        codec_mime_type: String::new(),
        spatial_audio: spatial.into(),
        open: Arc::new(move |_| {
            Ok(Stream {
                kind,
                codec,
                ..Stream::new(src.clone())
            })
        }),
    }
}

impl Provider for Catalog {
    fn open(&self, _: &Context, r: &OpenRequest) -> Result<MediaSession> {
        let id = r.asset_id.as_str();
        let audio = |c, d, s| track(StreamKind::Audio, c, d, s);
        let tracks = match id.split(':').next().unwrap_or(id) {
            "aac" => vec![audio(Codec::Aac, Ok(aac()), "")],
            "alac" => vec![audio(Codec::Alac, Ok(alac()), "")],
            // Slow to arrive: what is asked for meanwhile is asked before there is a player.
            "slow" => {
                let src: Arc<dyn Source> = Arc::new(Slow(Bytes(Ok(aac()))));
                let mut t = audio(Codec::Aac, Ok(Vec::new()), "");
                t.open = Arc::new(move |_| {
                    Ok(Stream {
                        kind: StreamKind::Audio,
                        codec: Codec::Aac,
                        ..Stream::new(src.clone())
                    })
                });
                vec![t]
            }
            "junk" => vec![audio(Codec::Aac, Ok(b"not audio".to_vec()), "")],
            "binaural" => vec![audio(Codec::Aac, Ok(aac()), "binaural")],
            "lossless" => vec![audio(Codec::Aac, Ok(wav("2")), "binaural-lossless")],
            "speakers" => vec![audio(Codec::Aac, Ok(wav("2")), "speakers-2.0")],
            "bed" => vec![audio(Codec::Aac, Ok(wav("6")), "binaural-player")],
            "stereo-bed" => vec![audio(Codec::Aac, Ok(wav("2")), "binaural-player")],
            "broken-render" => vec![audio(Codec::Aac, Err("renderer died".into()), "binaural-lossless")],
            "mv" => vec![
                audio(Codec::Aac, Ok(aac()), ""),
                track(StreamKind::Video, Codec::H264, Ok(h264()), ""),
            ],
            "badvideo" => vec![
                audio(Codec::Aac, Ok(aac()), ""),
                track(StreamKind::Video, Codec::H264, Ok(b"not video".to_vec()), ""),
            ],
            "badsound" => vec![
                audio(Codec::Aac, Ok(b"no".to_vec()), ""),
                track(StreamKind::Video, Codec::H264, Ok(h264()), ""),
            ],
            "nofile" => return Err(anyhow!("not in the catalogue")),
            _ => vec![audio(Codec::Aac, Ok(aac()), "")],
        };
        Ok(MediaSession {
            kind: if tracks.len() > 1 { "mv".into() } else { "song".into() },
            metadata: Metadata {
                duration_ms: 8_000,
                ..Default::default()
            },
            tracks,
            ..Default::default()
        })
    }
}

fn rig(sink: &FakeSink) -> Rig {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut e = Engine::bare(20025);
    e.pm = Some(bad_apple_playback::Manager::new_with_provider(Arc::new(Catalog)));
    e.disk_cache = Some(bad_apple_diskcache::Cache::new(dir.path().join("cache")).expect("cache"));
    e.direct = Arc::new(Direct::new(Some(Arc::new(Fake(sink.clone())))));
    e.direct.set_enabled(true);
    let e = Arc::new(e);
    let mut app = App::new(e.port);
    crate::handlers::register_all(&e, &mut app.mux, None);
    Rig { e, app, _dir: dir }
}

fn post(r: &Rig, route: &str, body: Value) -> (u16, String) {
    let resp = r.call("POST", &format!("/api/v1/vlc/{route}"), &body.to_string());
    let status = resp.status;
    (status, String::from_utf8_lossy(&body_of(resp)).into_owned())
}

fn now(r: &Rig) -> Value {
    serde_json::from_slice(&body_of(r.call("GET", "/api/v1/vlc/time", ""))).expect("json")
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn device() -> FakeSink {
    FakeSink::new().manual_clock(4_800)
}

#[test]
fn a_loaded_song_is_paused_resumed_sought_and_stopped_through_the_routes() {
    for asset in ["aac", "alac"] {
        let sink = device();
        let r = rig(&sink);
        let id = r.open(asset).id.clone();
        assert_eq!(now(&r)["state"], "stopped");
        assert_eq!(
            post(&r, "load", json!({"sessionId": id, "startMs": 1000})).0,
            200,
            "{asset}"
        );
        until("playing", || now(&r)["state"] == "playing");
        assert_eq!(now(&r)["lengthMs"], 8000);
        assert_eq!(post(&r, "pause", json!({})).0, 200);
        // The player reports the state before its thread has paused the device.
        until("paused", || now(&r)["state"] == "paused" && sink.is_paused());
        assert_eq!(post(&r, "resume", json!({})).0, 200);
        until("resumed", || now(&r)["state"] == "playing");
        assert_eq!(post(&r, "volume", json!({"volume": 30})).0, 200);
        assert_eq!(now(&r)["volume"], 30);
        assert_eq!(post(&r, "seek", json!({"posMs": 4000, "sessionId": id})).0, 200);
        until("the new position", || {
            sink.advance(480);
            now(&r)["posMs"].as_i64().is_some_and(|p| p >= 4000)
        });
        assert_eq!(
            post(&r, "seek", json!({"posMs": 10, "sessionId": "someone else"})).0,
            409
        );
        assert_eq!(post(&r, "stop", json!({})).0, 200);
        assert_eq!(now(&r)["state"], "stopped");
    }
}

#[test]
fn loads_that_cannot_play_say_why() {
    let sink = device();
    let r = rig(&sink);
    let resp = r.call("POST", "/api/v1/vlc/load", "{");
    assert_eq!(resp.status, 400);
    assert_eq!(post(&r, "load", json!({})), (400, "sessionId required\n".into()));
    assert_eq!(post(&r, "load", json!({"sessionId": "gone"})).0, 404);
    let id = r.open("aac").id.clone();
    for start in [-1, 9_000] {
        assert_eq!(
            post(&r, "load", json!({"sessionId": id, "startMs": start})).0,
            400,
            "{start}"
        );
    }
    let (code, body) = post(&r, "load", json!({"sessionId": id, "queueNext": true}));
    assert_eq!(code, 409, "nothing is playing to queue behind: {body}");
    let junk = r.open("junk").id.clone();
    let (code, body) = post(&r, "load", json!({"sessionId": junk}));
    assert_eq!(code, 500);
    assert!(body.contains("reading the stream"), "{body}");
    sink.fail_next_open(SinkError::Unsupported);
    let (code, body) = post(&r, "load", json!({"sessionId": id}));
    assert_eq!(code, 500, "{body}");
    assert!(body.contains("exact format"), "{body}");
}

#[test]
fn a_second_song_is_queued_behind_the_playing_one_with_or_without_a_crossfade() {
    let sink = device();
    let r = rig(&sink);
    let first = r.open("aac:1").id.clone();
    let second = r.open("aac:2").id.clone();
    assert_eq!(post(&r, "load", json!({"sessionId": first})).0, 200);
    until("playing", || now(&r)["state"] == "playing");
    let body = json!({"sessionId": second, "queueNext": true, "crossfadeMs": 2000, "crossfadeAdaptive": true});
    assert_eq!(post(&r, "load", body).0, 200);
    assert_eq!(
        r.e.direct.owner().as_deref(),
        Some(first.as_str()),
        "the first still plays"
    );
    until("the queued track takes over", || {
        sink.advance(4_800);
        r.e.direct.owner().as_deref() == Some(second.as_str())
    });
}

#[test]
fn atmos_renders_play_on_the_shared_output() {
    for asset in ["binaural", "lossless", "speakers", "bed", "stereo-bed"] {
        let sink = device();
        let r = rig(&sink);
        let id = r.open(asset).id.clone();
        let (code, body) = post(&r, "load", json!({"sessionId": id}));
        assert_eq!(code, 200, "{asset}: {body}");
        until("playing", || now(&r)["state"] == "playing");
        assert_eq!(r.e.direct.status()["lossless"], false, "{asset}");
        let (code, _) = post(&r, "load", json!({"sessionId": id, "queueNext": true}));
        assert_eq!(code, 409, "a render cannot be queued");
        assert_eq!(post(&r, "stop", json!({})).0, 200);
    }
    let r = rig(&device());
    let id = r.open("broken-render").id.clone();
    let (code, body) = post(&r, "load", json!({"sessionId": id}));
    assert_eq!(code, 502);
    assert!(body.contains("the Atmos render failed"), "{body}");
}

fn mv_request(asset: &str) -> MvRequest {
    MvRequest {
        asset_id: asset.into(),
        storefront: String::new(),
        token: "developer".into(),
        media_user_token: "user".into(),
        max_height: 0,
    }
}

#[test]
fn a_music_video_shows_frames_in_step_with_its_sound() {
    let sink = FakeSink::new().manual_clock(4_800);
    let r = rig(&sink);
    let mv = Mv::start(&r.e, &mv_request("mv")).expect("starts");
    assert_eq!(mv.info().duration_ms, 8_000);
    assert_eq!(r.e.direct.owner().as_deref(), Some(mv.info().session_id.as_str()));
    until("the first frame", || mv.frame_at(0).is_some());
    let f = mv.frame_at(0).expect("frame");
    assert_eq!((f.width, f.height, f.pts_ms), (64, 48, 0));
    assert_eq!(f.bgra.len(), 64 * 48 * 4);
    // The picture is ready, so the sound is let go.
    until("the sound starts", || !mv.waiting() && !sink.is_paused());
    until("a later frame", || {
        mv.frame_at(1_000).is_some_and(|f| f.pts_ms == 1_000)
    });
    mv.set_paused(true);
    until("paused", || sink.is_paused());
    assert!(!mv.waiting());
    mv.set_paused(false);
    until("playing", || !sink.is_paused());
    mv.seek(4_000);
    until("frames after the seek", || {
        mv.frame_at(4_500).is_some_and(|f| f.pts_ms >= 4_000)
    });
    assert_eq!(mv.error(), None);
    mv.stop();
    assert!(r.e.direct.owner().is_none());
}

#[test]
fn a_video_whose_picture_cannot_be_decoded_reports_it() {
    let r = rig(&device());
    let mv = Mv::start(&r.e, &mv_request("badvideo")).expect("the sound starts");
    until("the decoder's failure", || mv.error().is_some());
    assert!(
        mv.error().is_some_and(|e| e.contains("picture decoder")),
        "{:?}",
        mv.error()
    );
    assert!(mv.frame_at(0).is_none());
    drop(mv);
}

#[test]
fn a_video_that_cannot_start_leaves_nothing_behind() {
    let sink = device();
    let r = rig(&sink);
    let err = |asset: &str| Mv::start(&r.e, &mv_request(asset)).err().expect("fails");
    assert!(err("nofile").contains("opening the video"));
    assert!(err("aac").contains("no audio or no picture"));
    assert!(err("badsound").contains("the video's sound"));
    sink.fail_next_open(SinkError::Busy);
    assert!(err("mv").contains("the audio output"));
    let mut anon = mv_request("mv");
    anon.token.clear();
    assert!(
        Mv::start(&r.e, &anon)
            .err()
            .is_some_and(|e| e.contains("not authenticated"))
    );
    assert!(
        Mv::start_url(&r.e, "file:///etc/passwd", 1, 0)
            .err()
            .is_some_and(|e| e.contains("not a video address"))
    );
    r.e.direct.set_enabled(false);
    assert!(err("mv").contains("no direct audio output"));
    assert!(
        Mv::start_url(&r.e, "https://127.0.0.1:9/x", 1, 0)
            .err()
            .is_some_and(|e| e.contains("no direct"))
    );
    r.e.direct.set_enabled(true);
    assert!(
        Mv::start_url(&r.e, "https://127.0.0.1:9/x", 1, 0).is_err(),
        "nothing listens there"
    );
    assert!(r.e.direct.owner().is_none());
}

#[test]
fn a_queue_request_does_not_cancel_a_load_still_on_its_way() {
    let sink = device();
    let r = rig(&sink);
    let first = r.open("aac:1").id.clone();
    let second = r.open("aac:2").id.clone();
    assert_eq!(post(&r, "load", json!({"sessionId": first})).0, 200);
    until("playing", || now(&r)["state"] == "playing");
    // Another track is still being fetched when the queue request arrives.
    let pending = r.e.vlc_loads.begin();
    assert_eq!(post(&r, "load", json!({"sessionId": second, "queueNext": true})).0, 200);
    assert!(
        r.e.vlc_loads.run_if_current(pending, || Ok::<(), ()>(())).is_some(),
        "the queue request superseded the load"
    );
}

#[test]
fn a_pause_pressed_while_a_song_is_still_loading_holds_it() {
    let sink = device();
    let r = rig(&sink);
    let id = r.open("slow").id.clone();
    std::thread::scope(|s| {
        let load = s.spawn(|| post(&r, "load", json!({"sessionId": id})).0);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(now(&r)["state"], "stopped", "still loading");
        assert_eq!(post(&r, "pause", json!({})).0, 200);
        assert_eq!(load.join().unwrap(), 200);
    });
    until("paused", || now(&r)["state"] == "paused" && sink.is_paused());
    assert_eq!(post(&r, "resume", json!({})).0, 200);
    until("resumed", || now(&r)["state"] == "playing");
}
