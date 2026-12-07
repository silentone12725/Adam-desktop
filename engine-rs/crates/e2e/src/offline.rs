//! `e2e_test.go`.

use std::io::Write;
use std::sync::Arc;

use anyhow::Result;
use bad_apple_core::context::Context;
use bad_apple_core::media::{OpenRequest, Provider, Session, Track};
use bad_apple_core::pipeline::{self, Codec, Source, Stream, StreamKind};
use sha2::{Digest, Sha256};

/// `fakeSource`: writes a fixed payload; no network.
struct FakeSource(Vec<u8>);

impl Source for FakeSource {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        ctx.check()?;
        w.write_all(&self.0)?;
        Ok(())
    }
}

/// `fakeProvider`: `media.Provider` entirely in memory.
struct FakeProvider(Session);

impl Provider for FakeProvider {
    fn open(&self, _: &Context, _: &OpenRequest) -> Result<Session> {
        Ok(self.0.clone())
    }
}

fn track(kind: StreamKind, codec: Codec, payload: &[u8]) -> Track {
    let payload = payload.to_vec();
    Track {
        kind,
        codec,
        codec_string: String::new(),
        sample_rate: 0,
        bit_depth: 0,
        bit_rate: 0,
        channel_count: 0,
        codec_mime_type: String::new(),
        spatial_audio: String::new(),
        open: Arc::new(move |_| {
            Ok(Stream {
                kind,
                codec,
                ..Stream::new(Arc::new(FakeSource(payload.clone())))
            })
        }),
    }
}

fn session(kind: &str, tracks: Vec<Track>) -> Session {
    Session {
        kind: kind.into(),
        tracks,
        ..Default::default()
    }
}

/// `runSession`: opens every track and runs the requested kind into a buffer, as `Manager::open` and `stream` do.
fn run_session(p: &dyn Provider, req: &OpenRequest, kind: StreamKind) -> Vec<u8> {
    let ctx = Context::background();
    let sess = p.open(&ctx, req).expect("provider open");
    for tr in &sess.tracks {
        if tr.kind != kind {
            continue;
        }
        let stream = (tr.open)(&ctx).expect("track open");
        let mut buf = Vec::new();
        pipeline::run(&ctx, &stream, &mut buf).expect("pipeline run");
        return buf;
    }
    panic!("no track of kind {kind}");
}

fn req(id: &str, video: bool) -> OpenRequest {
    OpenRequest {
        asset_id: id.into(),
        video,
        ..Default::default()
    }
}

#[test]
fn a_song_session() {
    let p = FakeProvider(session(
        "song",
        vec![track(StreamKind::Audio, Codec::Alac, b"SONGAUDIO")],
    ));
    assert_eq!(run_session(&p, &req("1", false), StreamKind::Audio), b"SONGAUDIO");
}

#[test]
fn an_mv_session() {
    let p = FakeProvider(session(
        "mv",
        vec![
            track(StreamKind::Video, Codec::H264, b"VID"),
            track(StreamKind::Audio, Codec::Aac, b"AUD"),
        ],
    ));
    assert_eq!(run_session(&p, &req("1", true), StreamKind::Audio), b"AUD");
    assert_eq!(run_session(&p, &req("1", true), StreamKind::Video), b"VID");
}

#[test]
fn two_sessions_run_concurrently() {
    let hs: Vec<_> = ["AAA", "BBB"]
        .into_iter()
        .map(|payload| {
            std::thread::spawn(move || {
                let p = FakeProvider(session(
                    "song",
                    vec![track(StreamKind::Audio, Codec::Alac, payload.as_bytes())],
                ));
                let got = run_session(&p, &req("x", false), StreamKind::Audio);
                assert_eq!(got, payload.as_bytes(), "a session was corrupted");
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
}

#[test]
fn a_large_payload_survives_the_engine_path() {
    let payload: Vec<u8> = (0..1usize << 20).map(|i| (i * 7) as u8).collect();
    let want = Sha256::digest(&payload);
    let p = FakeProvider(session("song", vec![track(StreamKind::Audio, Codec::Alac, &payload)]));
    let got = run_session(&p, &req("1", false), StreamKind::Audio);
    assert_eq!(got.len(), payload.len());
    assert_eq!(Sha256::digest(&got), want, "payload corrupted across the engine path");
}
