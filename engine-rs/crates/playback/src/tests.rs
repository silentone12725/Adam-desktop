//! The Go tests of `core/playback`: `playback_test.go`, `lifecycle_test.go`, `manager_resume_test.go`,
//! `open_panic_test.go`, `opentracks_test.go`, `private_test.go`, `release_hook_test.go`, `stream_class_test.go`,
//! `streaming_signal_test.go`, `duration_test.go` and `format_fields_test.go`.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::context::{Context, CtxError};
use bad_apple_core::media::{Metadata, OpenFn, OpenRequest as MediaOpen, Provider, Session as MediaSession, Track};
use bad_apple_core::pipeline::{Codec, HeaderSink, Source, Stream, StreamKind};

use super::*;

// ── fakes ──

struct FakeSource(Vec<u8>);

impl Source for FakeSource {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        ctx.check()?;
        w.write_all(&self.0)?;
        Ok(())
    }
}

/// A provider that returns a canned session (or an error) and counts the calls.
#[derive(Default)]
struct FakeProvider {
    calls: AtomicI32,
    sess: Option<MediaSession>,
    err: Option<String>,
}

impl Provider for FakeProvider {
    fn open(&self, _: &Context, _: &MediaOpen) -> Result<MediaSession> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(e) = &self.err {
            return Err(anyhow!("{e}"));
        }
        Ok(self.sess.clone().expect("a session"))
    }
}

/// A passthrough stream carrying `payload`.
fn track_opener(kind: StreamKind, codec: Codec, payload: &'static [u8], err: Option<&'static str>) -> OpenFn {
    Arc::new(move |_| {
        if let Some(e) = err {
            return Err(anyhow!("{e}"));
        }
        Ok(Stream {
            kind,
            codec,
            ..Stream::new(Arc::new(FakeSource(payload.to_vec())))
        })
    })
}

fn track(kind: StreamKind, codec: Codec, open: OpenFn) -> Track {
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
        open,
    }
}

fn song_session() -> MediaSession {
    MediaSession {
        kind: "song".into(),
        metadata: Metadata {
            title: "Song Title".into(),
            artist_name: "Artist".into(),
            album_name: "Album".into(),
            duration_ms: 210000,
            artwork_url: "http://art/500.jpg".into(),
            has_lyrics: true,
        },
        tracks: vec![Track {
            sample_rate: 96000,
            bit_depth: 24,
            ..track(
                StreamKind::Audio,
                Codec::Alac,
                track_opener(StreamKind::Audio, Codec::Alac, b"AUDIO", None),
            )
        }],
        ..Default::default()
    }
}

fn mv_session() -> MediaSession {
    MediaSession {
        kind: "mv".into(),
        metadata: Metadata {
            title: "MV".into(),
            ..Default::default()
        },
        tracks: vec![
            track(
                StreamKind::Video,
                Codec::H264,
                track_opener(StreamKind::Video, Codec::H264, b"VIDEO", None),
            ),
            track(
                StreamKind::Audio,
                Codec::Aac,
                track_opener(StreamKind::Audio, Codec::Aac, b"AUDIO", None),
            ),
        ],
        ..Default::default()
    }
}

fn manager_with(sess: MediaSession) -> Arc<Manager> {
    Arc::new(Manager::without_reaper(Arc::new(FakeProvider {
        sess: Some(sess),
        ..Default::default()
    })))
}

/// A provider that counts calls and answers with a one-track song whose title is the asset ID, unless told otherwise.
#[derive(Default)]
struct Stub {
    calls: AtomicI32,
    resp: Mutex<Option<MediaSession>>,
}

fn aac_stream_opener(duration_ms: i64) -> OpenFn {
    Arc::new(move |_| {
        Ok(Stream {
            kind: StreamKind::Audio,
            codec: Codec::Aac,
            duration_ms,
            ..Stream::new(Arc::new(FakeSource(Vec::new())))
        })
    })
}

impl Provider for Stub {
    fn open(&self, _: &Context, req: &MediaOpen) -> Result<MediaSession> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(r) = self.resp.lock().unwrap().clone() {
            return Ok(r);
        }
        Ok(MediaSession {
            kind: "song".into(),
            metadata: Metadata {
                title: req.asset_id.clone(),
                ..Default::default()
            },
            tracks: vec![track(StreamKind::Audio, Codec::Aac, aac_stream_opener(0))],
            ..Default::default()
        })
    }
}

fn test_manager(p: Arc<Stub>) -> Arc<Manager> {
    Arc::new(Manager::without_reaper(p))
}

fn ctx() -> Context {
    Context::background()
}

fn req(id: &str) -> OpenRequest {
    OpenRequest {
        asset_id: id.into(),
        ..Default::default()
    }
}

fn req_us(id: &str) -> OpenRequest {
    OpenRequest {
        asset_id: id.into(),
        storefront: "us".into(),
        ..Default::default()
    }
}

fn run_stream(m: &Manager, id: &str, kind: StreamKind) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    m.stream(&ctx(), id, kind, &mut buf)?;
    Ok(buf)
}

// ── playback_test.go ──

#[test]
fn opening_a_song_fills_the_public_fields() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req("1")).unwrap();
    assert_eq!(
        (s.kind.as_str(), s.title.as_str(), s.artist_name.as_str()),
        ("song", "Song Title", "Artist")
    );
    assert_eq!((s.codec.as_str(), s.sample_rate, s.bit_depth), ("alac", 96000, 24));
}

#[test]
fn an_audio_session_has_the_audio_capability_only() {
    let s = manager_with(song_session()).open(&ctx(), &req("1")).unwrap();
    assert!(s.capabilities.audio);
    assert!(
        !s.capabilities.video,
        "audio-only session should not have the video capability"
    );
}

#[test]
fn a_music_video_has_the_video_capability_and_stream_url() {
    let m = manager_with(mv_session());
    let s = m
        .open(
            &ctx(),
            &OpenRequest {
                video: true,
                ..req("1")
            },
        )
        .unwrap();
    assert!(s.capabilities.video);
    assert!(!s.streams.video.is_empty(), "expected the video stream URL");
}

#[test]
fn a_song_has_no_video_capability_or_stream_url() {
    let s = manager_with(song_session()).open(&ctx(), &req("1")).unwrap();
    assert!(!s.capabilities.video);
    assert!(s.streams.video.is_empty());
}

#[test]
fn the_audio_stream_url_names_the_session() {
    let s = manager_with(song_session()).open(&ctx(), &req("1")).unwrap();
    assert!(!s.streams.audio.is_empty());
    assert!(
        s.streams.audio.contains(&s.id),
        "{} does not contain {}",
        s.streams.audio,
        s.id
    );
}

#[test]
fn a_provider_error_is_returned() {
    let m = Manager::without_reaper(Arc::new(FakeProvider {
        err: Some("provider down".into()),
        ..Default::default()
    }));
    let e = m.open(&ctx(), &req("1")).unwrap_err();
    assert_eq!(e.to_string(), "provider down");
}

#[test]
fn a_track_open_error_is_returned() {
    let sess = MediaSession {
        kind: "song".into(),
        tracks: vec![track(
            StreamKind::Audio,
            Codec::Aac,
            track_opener(StreamKind::Audio, Codec::Aac, b"", Some("track open failed")),
        )],
        ..Default::default()
    };
    let e = manager_with(sess).open(&ctx(), &req("1")).unwrap_err();
    assert!(e.to_string().contains("track open failed"), "{e}");
    assert!(e.to_string().starts_with("open audio stream: "), "{e}");
}

#[test]
fn a_session_is_found_by_its_id_and_an_unknown_id_is_not() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req("1")).unwrap();
    assert_eq!(m.get_session(&s.id).expect("found").id, s.id);
    assert!(m.get_session("nope").is_none());
}

#[test]
fn a_stream_writes_the_tracks_bytes() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req("1")).unwrap();
    assert_eq!(run_stream(&m, &s.id, StreamKind::Audio).unwrap(), b"AUDIO");
}

#[test]
fn streaming_an_unknown_session_names_it() {
    let m = manager_with(song_session());
    let e = m
        .stream(&ctx(), "ghost", StreamKind::Audio, &mut io::sink())
        .unwrap_err();
    assert!(e.to_string().contains("ghost"), "{e}");
}

#[test]
fn streaming_a_kind_the_session_lacks_is_an_error() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req("1")).unwrap();
    assert!(m.stream(&ctx(), &s.id, StreamKind::Video, &mut io::sink()).is_err());
}

#[test]
fn each_kind_streams_its_own_bytes() {
    let m = manager_with(mv_session());
    let s = m
        .open(
            &ctx(),
            &OpenRequest {
                video: true,
                ..req("1")
            },
        )
        .unwrap();
    assert_eq!(run_stream(&m, &s.id, StreamKind::Audio).unwrap(), b"AUDIO");
    assert_eq!(run_stream(&m, &s.id, StreamKind::Video).unwrap(), b"VIDEO");
}

#[test]
fn a_released_session_is_gone_and_cannot_be_streamed() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req("1")).unwrap();
    m.release(&s.id);
    assert!(m.get_session(&s.id).is_none(), "session still present after release");
    assert!(m.stream(&ctx(), &s.id, StreamKind::Audio, &mut io::sink()).is_err());
}

#[test]
fn releasing_twice_is_harmless() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req("1")).unwrap();
    m.release(&s.id);
    m.release(&s.id);
}

#[test]
fn many_managers_open_stream_and_release_at_once() {
    std::thread::scope(|sc| {
        for _ in 0..20 {
            sc.spawn(|| {
                // Each gets its own manager and provider, to avoid shared session state.
                let m = manager_with(song_session());
                let s = m.open(&ctx(), &req("1")).unwrap();
                run_stream(&m, &s.id, StreamKind::Audio).unwrap();
                m.release(&s.id);
            });
        }
    });
}

#[test]
fn lyrics_in_the_metadata_make_the_lyrics_capability() {
    let s = manager_with(song_session()).open(&ctx(), &req("1")).unwrap();
    assert!(s.capabilities.lyrics);
}

// ── lifecycle_test.go ──

#[test]
fn sweeping_expired_sessions_empties_every_index() {
    let m = test_manager(Arc::new(Stub::default()));
    for id in ["a", "b", "c"] {
        m.open(&ctx(), &req(id)).unwrap();
    }
    m.sweep_expired(Instant::now() + SESSION_TTL + Duration::from_secs(60));
    let st = m.mu.read().unwrap();
    assert_eq!(
        (
            st.sessions.len(),
            st.contexts.len(),
            st.asset_index.len(),
            st.session_to_asset.len()
        ),
        (0, 0, 0, 0),
        "leftover entries after expiry"
    );
}

#[test]
fn an_expiry_found_on_lookup_cleans_the_indexes() {
    let m = test_manager(Arc::new(Stub::default()));
    let s = m.open(&ctx(), &req("x")).unwrap();
    m.write().contexts.get_mut(&s.id).unwrap().expiry = Instant::now() - Duration::from_secs(1);
    assert!(m.get_session(&s.id).is_none(), "expired session still returned");
    let st = m.mu.read().unwrap();
    assert_eq!((st.session_to_asset.len(), st.asset_index.len()), (0, 0), "index leak");
}

/// A provider that waits to be released, noticing its caller's cancellation.
struct Gated {
    inner: Stub,
    release: Mutex<Receiver<()>>,
    opens: AtomicI32,
}

impl Provider for Gated {
    fn open(&self, ctx: &Context, req: &MediaOpen) -> Result<MediaSession> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        loop {
            ctx.check()?;
            // closed or sent to: released
            match self.release.lock().unwrap().recv_timeout(Duration::from_millis(5)) {
                Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return self.inner.open(ctx, req),
                Err(_) => {}
            }
        }
    }
}

#[test]
fn a_waiter_survives_a_cancelled_leader() {
    let (tx, rx) = channel::<()>();
    let p = Arc::new(Gated {
        inner: Stub::default(),
        release: Mutex::new(rx),
        opens: AtomicI32::new(0),
    });
    let m = Arc::new(Manager::without_reaper(p.clone()));
    let r = req("skip-me");

    let (leader_ctx, cancel_leader) = ctx().with_cancel();
    let (m1, r1) = (m.clone(), r.clone());
    let leader = std::thread::spawn(move || m1.open(&leader_ctx, &r1).map(|_| ()));
    while p.opens.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
    let (m2, r2) = (m.clone(), r.clone());
    let waiter = std::thread::spawn(move || m2.open(&ctx(), &r2).map(|_| ()));
    std::thread::sleep(Duration::from_millis(60)); // the waiter joins the leader's flight

    cancel_leader.cancel(); // the user skipped: the leader's request is gone
    let e = leader.join().unwrap().unwrap_err();
    assert!(is_canceled(&e), "leader err = {e}");
    drop(tx); // release the provider
    let deadline = Instant::now() + Duration::from_secs(2);
    while !waiter.is_finished() {
        assert!(Instant::now() < deadline, "waiter never completed");
        std::thread::sleep(Duration::from_millis(5));
    }
    waiter
        .join()
        .unwrap()
        .expect("the waiter inherited the leader's cancellation");
}

// ── manager_resume_test.go ──

#[test]
fn an_open_reuses_the_existing_session() {
    let p = Arc::new(Stub::default());
    let m = test_manager(p.clone());
    let r = req_us("track-1");
    let s1 = m.open(&ctx(), &r).unwrap();
    assert_eq!(p.calls.load(Ordering::SeqCst), 1);
    let s2 = m.open(&ctx(), &r).unwrap();
    assert_eq!(
        p.calls.load(Ordering::SeqCst),
        1,
        "the provider must not be called again"
    );
    assert_eq!(s1.id, s2.id);
}

#[test]
fn an_expired_session_is_opened_afresh() {
    let p = Arc::new(Stub::default());
    let m = test_manager(p.clone());
    let r = req_us("track-exp");
    let s1 = m.open(&ctx(), &r).unwrap();
    m.write().contexts.get_mut(&s1.id).unwrap().expiry = Instant::now() - Duration::from_secs(1);
    let s2 = m.open(&ctx(), &r).unwrap();
    assert_eq!(
        p.calls.load(Ordering::SeqCst),
        2,
        "the provider is called again for an expired session"
    );
    assert_ne!(s1.id, s2.id);
}

#[test]
fn releasing_a_session_clears_its_reuse_entry() {
    let p = Arc::new(Stub::default());
    let m = test_manager(p.clone());
    let r = req_us("track-rel");
    let s = m.open(&ctx(), &r).unwrap();
    m.release(&s.id);
    m.open(&ctx(), &r).unwrap();
    assert_eq!(p.calls.load(Ordering::SeqCst), 2);
}

#[test]
fn different_capabilities_make_separate_sessions() {
    let p = Arc::new(Stub::default());
    let m = test_manager(p.clone());
    let aac = req_us("track-caps");
    let alac = OpenRequest {
        lossless: true,
        ..aac.clone()
    };
    let (s1, s2) = (m.open(&ctx(), &aac).unwrap(), m.open(&ctx(), &alac).unwrap());
    assert_ne!(s1.id, s2.id);
    assert_eq!(p.calls.load(Ordering::SeqCst), 2);
}

struct Slow {
    delay: Duration,
    counter: AtomicI32,
}

impl Provider for Slow {
    fn open(&self, ctx: &Context, req: &MediaOpen) -> Result<MediaSession> {
        self.counter.fetch_add(1, Ordering::SeqCst);
        ctx.sleep(self.delay)?;
        Stub::default().open(ctx, req)
    }
}

#[test]
fn concurrent_opens_of_one_asset_share_a_session() {
    let slow = Arc::new(Slow {
        delay: Duration::from_millis(30),
        counter: AtomicI32::new(0),
    });
    let m = Arc::new(Manager::without_reaper(slow.clone()));
    let r = req_us("track-dup");
    let ids: Vec<String> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..10)
            .map(|_| sc.spawn(|| m.open(&ctx(), &r).map(|s| s.id.clone())))
            .collect();
        hs.into_iter().map(|h| h.join().unwrap().expect("open")).collect()
    });
    assert!(ids.iter().all(|i| *i == ids[0]), "different IDs: {ids:?}");
    // Once for the first, and at most once more if reuse kicks in after the first open resolves; never ten.
    assert!(
        slow.counter.load(Ordering::SeqCst) <= 2,
        "provider called {} times",
        slow.counter.load(Ordering::SeqCst)
    );
}

#[test]
fn close_stops_the_reaper_and_is_idempotent() {
    let m = Manager::new_with_provider(Arc::new(Stub::default()));
    m.close();
    m.close();
    assert!(m.reaper_stopped(), "the reaper was not stopped");
    Manager::without_reaper(Arc::new(Stub::default())).close(); // no reaper: no panic
}

// ── open_panic_test.go ──

struct PanicOnce {
    inner: Stub,
    panicked: AtomicBool,
}

impl Provider for PanicOnce {
    fn open(&self, ctx: &Context, req: &MediaOpen) -> Result<MediaSession> {
        if !self.panicked.swap(true, Ordering::SeqCst) {
            panic!("malformed manifest");
        }
        self.inner.open(ctx, req)
    }
}

/// A provider panic inside the leader must not leave the in-flight entry behind: every later open of the asset would
/// join a flight that never ends.
#[test]
fn a_leader_panic_does_not_wedge_the_asset() {
    let m = Arc::new(Manager::without_reaper(Arc::new(PanicOnce {
        inner: Stub::default(),
        panicked: AtomicBool::new(false),
    })));
    let r = req_us("123");
    let e = m
        .open(&ctx(), &r)
        .expect_err("a provider panic must surface as an error");
    assert!(e.to_string().contains("panic: malformed manifest"), "{e}");
    let (m2, r2) = (m.clone(), r.clone());
    let (tx, rx) = sync_channel(1);
    std::thread::spawn(move || {
        let _ = tx.send(m2.open(&ctx(), &r2).map(|_| ()));
    });
    rx.recv_timeout(Duration::from_secs(2))
        .expect("the second open hung: the failed flight was never cleaned up")
        .expect("the second open failed");
}

// ── opentracks_test.go ──

fn stream_tagged(ms: i64) -> Stream {
    Stream {
        duration_ms: ms,
        ..Stream::new(Arc::new(FakeSource(Vec::new())))
    }
}

#[test]
fn tracks_open_at_once_and_come_back_in_order() {
    let (a_tx, a_rx) = channel::<()>();
    let (v_tx, v_rx) = channel::<()>();
    let (a_rx, v_rx) = (Mutex::new(a_rx), Mutex::new(v_rx));
    let (a_tx, v_tx) = (Mutex::new(a_tx), Mutex::new(v_tx));
    let tracks = vec![
        track(
            StreamKind::Audio,
            Codec::Aac,
            Arc::new(move |_| {
                a_tx.lock().unwrap().send(()).unwrap();
                // returns only once the other open has started: impossible if they ran one after the other
                v_rx.lock().unwrap().recv_timeout(Duration::from_secs(2))?;
                Ok(stream_tagged(1))
            }),
        ),
        track(
            StreamKind::Video,
            Codec::H264,
            Arc::new(move |_| {
                v_tx.lock().unwrap().send(()).unwrap();
                a_rx.lock().unwrap().recv_timeout(Duration::from_secs(2))?;
                Ok(stream_tagged(2))
            }),
        ),
    ];
    let got = open_tracks(&ctx(), "x", &tracks).expect("the opens did not overlap");
    assert_eq!(
        got.iter().map(|s| s.duration_ms).collect::<Vec<_>>(),
        vec![1, 2],
        "track order"
    );
}

#[test]
fn a_failed_track_cancels_the_other_and_is_the_error() {
    let cancelled = Arc::new(AtomicBool::new(false));
    let c2 = cancelled.clone();
    let tracks = vec![
        track(
            StreamKind::Audio,
            Codec::Aac,
            Arc::new(move |ctx: &Context| {
                while ctx.err().is_none() {
                    std::thread::sleep(Duration::from_millis(2));
                }
                c2.store(true, Ordering::SeqCst);
                Err(CtxError::Canceled.into())
            }),
        ),
        track(StreamKind::Video, Codec::H264, Arc::new(|_| Err(anyhow!("boom")))),
    ];
    let Err(e) = open_tracks(&ctx(), "x", &tracks) else {
        panic!("the failed track must fail the open");
    };
    assert!(
        e.to_string().contains("boom"),
        "the induced cancel must not be the error: {e}"
    );
    assert!(e.to_string().starts_with("open video stream: "), "{e}");
    assert!(cancelled.load(Ordering::SeqCst), "the other open was not cancelled");
}

#[test]
fn one_track_and_no_tracks() {
    let one = vec![track(StreamKind::Audio, Codec::Aac, Arc::new(|_| Ok(stream_tagged(7))))];
    let got = open_tracks(&ctx(), "x", &one).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].duration_ms, 7);
    assert!(open_tracks(&ctx(), "x", &[]).unwrap().is_empty());
}

/// On success the opened streams keep using the open context, so it must not be cancelled.
#[test]
fn the_open_context_stays_live_after_a_successful_open() {
    let seen: Arc<Mutex<Vec<Context>>> = Arc::default();
    let s2 = seen.clone();
    let open: OpenFn = Arc::new(move |c: &Context| {
        s2.lock().unwrap().push(c.clone());
        Ok(stream_tagged(0))
    });
    let tracks = vec![
        track(StreamKind::Audio, Codec::Aac, open.clone()),
        track(StreamKind::Video, Codec::H264, open),
    ];
    open_tracks(&ctx(), "x", &tracks).unwrap();
    assert!(seen.lock().unwrap().iter().all(|c| c.err().is_none()));
}

// ── private_test.go ──

fn private(r: &OpenRequest) -> OpenRequest {
    OpenRequest {
        private: true,
        ..r.clone()
    }
}

#[test]
fn a_private_open_does_not_reuse_the_playback_session() {
    let p = Arc::new(Stub::default());
    let m = test_manager(p.clone());
    let r = req_us("a");
    let play = m.open(&ctx(), &r).unwrap();
    let exp = m.open(&ctx(), &private(&r)).unwrap();
    assert_ne!(exp.id, play.id, "a private open returned the playback session");
    assert_eq!(p.calls.load(Ordering::SeqCst), 2);
}

#[test]
fn a_private_session_is_not_indexed() {
    let m = test_manager(Arc::new(Stub::default()));
    let r = private(&req_us("a"));
    let s = m.open(&ctx(), &r).unwrap();
    assert!(
        !m.mu.read().unwrap().asset_index.values().any(|id| *id == s.id),
        "indexed"
    );
    let public = m.open(&ctx(), &OpenRequest { private: false, ..r }).unwrap();
    assert_ne!(public.id, s.id, "a non-private open reused a private session");
}

#[test]
fn releasing_a_private_session_leaves_the_playback_session() {
    let m = test_manager(Arc::new(Stub::default()));
    let r = req_us("a");
    let play = m.open(&ctx(), &r).unwrap();
    let exp = m.open(&ctx(), &private(&r)).unwrap();
    m.release(&exp.id);
    assert!(
        m.get_session(&play.id).is_some(),
        "releasing a private session removed the playback session"
    );
    assert_eq!(m.open(&ctx(), &r).unwrap().id, play.id, "no longer indexed for reuse");
}

#[test]
fn two_private_opens_are_independent() {
    let m = test_manager(Arc::new(Stub::default()));
    let r = private(&req_us("a"));
    let (s1, s2) = (m.open(&ctx(), &r).unwrap(), m.open(&ctx(), &r).unwrap());
    assert_ne!(s1.id, s2.id);
    assert!(m.mu.read().unwrap().asset_index.is_empty());
    m.release(&s1.id);
    assert!(m.get_session(&s2.id).is_some(), "releasing one removed the other");
}

// ── release_hook_test.go ──

#[test]
fn the_release_hook_sees_every_removal_path_once() {
    let m = test_manager(Arc::new(Stub::default()));
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let s2 = seen.clone();
    m.set_release_hook(move |id| s2.lock().unwrap().push(id.to_owned()));
    let open = |a: &str| m.open(&ctx(), &req(a)).unwrap().id.clone();
    let (released, expired_on_lookup, swept) = (open("a"), open("b"), open("c"));

    m.release(&released);
    m.write().contexts.get_mut(&expired_on_lookup).unwrap().expiry = Instant::now() - Duration::from_secs(1);
    assert!(m.get_session(&expired_on_lookup).is_none(), "expired session returned");
    m.sweep_expired(Instant::now() + SESSION_TTL + Duration::from_secs(60));

    let got = seen.lock().unwrap().clone();
    for (name, id) in [
        ("release", &released),
        ("lookup expiry", &expired_on_lookup),
        ("reaper", &swept),
    ] {
        assert_eq!(
            got.iter().filter(|g| *g == id).count(),
            1,
            "{name}: the hook must see {id} once"
        );
    }
    // Releasing something already gone must not report it again.
    m.release(&released);
    assert_eq!(seen.lock().unwrap().len(), 3, "hook calls after a repeat release");
}

#[test]
fn the_release_hook_may_call_back_into_the_manager() {
    let m = test_manager(Arc::new(Stub::default()));
    let s = m.open(&ctx(), &req("x")).unwrap();
    let (tx, rx) = sync_channel(1);
    let m2 = m.clone();
    m.set_release_hook(move |id| {
        m2.get_session(id); // would deadlock if the lock were still held
        let _ = tx.send(());
    });
    m.release(&s.id);
    rx.recv_timeout(Duration::from_secs(2))
        .expect("release hook deadlocked against the manager");
}

#[test]
fn a_lookup_slides_the_expiry_but_only_when_it_is_stale() {
    let m = test_manager(Arc::new(Stub::default()));
    let s = m.open(&ctx(), &req("x")).unwrap();
    m.write().contexts.get_mut(&s.id).unwrap().expiry = Instant::now() + Duration::from_secs(600); // nearly out of time
    assert!(m.get_session(&s.id).is_some(), "session lost");
    let left = m.mu.read().unwrap().contexts[&s.id]
        .expiry
        .saturating_duration_since(Instant::now());
    assert!(
        left >= SESSION_TTL - Duration::from_secs(60),
        "expiry not pushed out by use: {left:?} left"
    );

    // Frequent lookups must not take the write lock every time: a fresh session is left alone.
    let want = Instant::now() + SESSION_TTL;
    m.write().contexts.get_mut(&s.id).unwrap().expiry = want;
    m.get_session(&s.id);
    assert_eq!(
        m.mu.read().unwrap().contexts[&s.id].expiry,
        want,
        "a freshly refreshed session was touched again"
    );
}

// ── stream_class_test.go and streaming_signal_test.go ──

/// Reports that a write is in progress, then blocks until released.
struct BlockingWriter {
    entered: Sender<()>,
    release: Receiver<()>,
    first: bool,
}

impl Write for BlockingWriter {
    fn write(&mut self, p: &[u8]) -> io::Result<usize> {
        if self.first {
            self.first = false;
            let _ = self.entered.send(());
            let _ = self.release.recv(); // a closed channel releases
        }
        Ok(p.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct ErrWriter;
impl Write for ErrWriter {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("boom"))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Streams `kind` of `id` on a thread into a writer that blocks; returns what to wait for and release with.
struct Blocked {
    entered: Receiver<()>,
    release: Sender<()>,
    done: std::thread::JoinHandle<Result<()>>,
}

fn block_stream(m: &Arc<Manager>, c: Context, id: &str, kind: StreamKind) -> Blocked {
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    let (m, id) = (m.clone(), id.to_owned());
    let done = std::thread::spawn(move || {
        let mut bw = BlockingWriter {
            entered: entered_tx,
            release: release_rx,
            first: true,
        };
        m.stream(&c, &id, kind, &mut bw)
    });
    Blocked { entered, release, done }
}

#[test]
fn a_manager_with_no_streams_is_not_streaming() {
    let m = manager_with(song_session());
    assert!(
        !m.is_streaming(),
        "a manager with no active stream must report IsStreaming false"
    );
    assert_eq!(m.active_streams(), 0);
}

#[test]
fn a_foreground_stream_is_streaming_while_it_runs_and_not_after() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req("1")).unwrap();
    let b = block_stream(&m, ctx(), &s.id, StreamKind::Audio);
    b.entered.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        m.is_streaming(),
        "false while a stream is writing: prefetch would compete with playback"
    );
    assert_eq!(m.active_streams(), 1);
    drop(b.release);
    b.done.join().unwrap().unwrap();
    assert!(
        !m.is_streaming(),
        "true after the stream finished: prefetch would be deferred for ever"
    );
}

#[test]
fn a_background_stream_never_looks_like_playback() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req("1")).unwrap();
    let b = block_stream(&m, with_class(&ctx(), Class::Background), &s.id, StreamKind::Audio);
    b.entered.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(!m.is_streaming(), "a background stream made IsStreaming true");
    assert_eq!(m.active_streams(), 1, "metrics count every class");
    let (active, _, need) = m.foreground_stats();
    assert_eq!((active, need), (0, 0), "foreground stats during a background stream");
    drop(b.release);
    b.done.join().unwrap().unwrap();
    assert_eq!(m.active_streams(), 0);
}

#[test]
fn foreground_stats_during_and_after() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req("1")).unwrap();
    let b = block_stream(&m, ctx(), &s.id, StreamKind::Audio);
    b.entered.recv_timeout(Duration::from_secs(2)).unwrap();
    let (active, _, need) = m.foreground_stats();
    assert_eq!(active, 1);
    assert_eq!(
        need, DEFAULT_AUDIO_NEED_BPS,
        "the audio fallback when the session has no bit rate"
    );
    drop(b.release);
    b.done.join().unwrap().unwrap();
    let (active, bytes, need) = m.foreground_stats();
    assert_eq!((active, need), (0, 0));
    assert_eq!(bytes, "AUDIO".len() as i64);
}

#[test]
fn foreground_bytes_are_monotonic_across_streams_and_ignore_background() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req("1")).unwrap();
    for _ in 0..3 {
        run_stream(&m, &s.id, StreamKind::Audio).unwrap();
    }
    m.stream(
        &with_class(&ctx(), Class::Background),
        &s.id,
        StreamKind::Audio,
        &mut io::sink(),
    )
    .unwrap();
    assert_eq!(m.foreground_stats().1, 3 * "AUDIO".len() as i64);
}

#[test]
fn the_counters_unwind_when_a_stream_fails() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req("1")).unwrap();
    assert!(m.stream(&ctx(), &s.id, StreamKind::Audio, &mut ErrWriter).is_err());
    let (active, _, need) = m.foreground_stats();
    assert_eq!((active, need), (0, 0), "stats did not unwind after an error");
    assert!(!m.is_streaming(), "the counter did not unwind after a failed stream");
}

#[test]
fn an_unknown_session_never_moves_the_counters() {
    let m = manager_with(song_session());
    assert!(m.stream(&ctx(), "ghost", StreamKind::Audio, &mut io::sink()).is_err());
    assert!(!m.is_streaming());
}

#[test]
fn a_video_stream_needs_the_video_rate() {
    let m = manager_with(mv_session());
    let s = m
        .open(
            &ctx(),
            &OpenRequest {
                video: true,
                ..req("1")
            },
        )
        .unwrap();
    let b = block_stream(&m, ctx(), &s.id, StreamKind::Video);
    b.entered.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(m.foreground_stats().2, DEFAULT_VIDEO_NEED_BPS);
    drop(b.release);
    b.done.join().unwrap().unwrap();
}

#[test]
fn concurrent_streams_balance_to_zero() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req("1")).unwrap();
    std::thread::scope(|sc| {
        for _ in 0..8 {
            sc.spawn(|| {
                let _ = m.stream(&ctx(), &s.id, StreamKind::Audio, &mut io::sink());
            });
        }
    });
    assert_eq!(m.active_streams(), 0);
    assert_eq!(m.foreground_stats().0, 0);
}

/// Here the response headers reach a source through the `HeaderSink` in the context, not through the writer: the
/// counting wrapper has nothing to hide, and the sink must still be there when the source runs.
#[test]
fn a_foreground_stream_still_lets_the_source_reach_the_header_sink() {
    struct Setting;
    impl Source for Setting {
        fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
            let sink = ctx.value::<HeaderSink>().expect("the sink is in the context");
            (sink.0)("Content-Length", "5");
            w.write_all(b"AUDIO")?;
            Ok(())
        }
    }
    let sess = MediaSession {
        kind: "song".into(),
        tracks: vec![track(
            StreamKind::Audio,
            Codec::Aac,
            Arc::new(|_| {
                Ok(Stream {
                    kind: StreamKind::Audio,
                    ..Stream::new(Arc::new(Setting))
                })
            }),
        )],
        ..Default::default()
    };
    let m = manager_with(sess);
    let s = m.open(&ctx(), &req("1")).unwrap();
    let got: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let g2 = got.clone();
    let c = ctx().with_value(HeaderSink(Arc::new(move |k, v| {
        g2.lock().unwrap().push((k.to_owned(), v.to_owned()));
    })));
    let mut out = Vec::new();
    m.stream(&c, &s.id, StreamKind::Audio, &mut out).unwrap();
    assert_eq!(
        got.lock().unwrap().as_slice(),
        [("Content-Length".to_owned(), "5".to_owned())]
    );
    assert_eq!(out, b"AUDIO");
}

// ── duration_test.go ──

fn one_track_session(kind: &str, catalog_ms: i64, tracks: Vec<Track>) -> MediaSession {
    MediaSession {
        kind: kind.into(),
        metadata: Metadata {
            duration_ms: catalog_ms,
            ..Default::default()
        },
        tracks,
        ..Default::default()
    }
}

#[test]
fn a_session_reports_the_stream_length_when_it_differs_beyond_the_tolerance() {
    for (name, catalog, stream, want) in [
        ("shorter stream", 200000, 187000, 187000),
        ("longer stream", 200000, 214500, 214500),
        ("within tolerance", 200000, 200600, 200000),
        ("unknown stream length", 200000, 0, 200000),
    ] {
        let p = Arc::new(Stub::default());
        *p.resp.lock().unwrap() = Some(one_track_session(
            "song",
            catalog,
            vec![track(StreamKind::Audio, Codec::Aac, aac_stream_opener(stream))],
        ));
        let m = test_manager(p);
        let s = m.open(&ctx(), &req(&format!("dur-{name}"))).unwrap();
        assert_eq!(s.duration_ms, want, "{name}");
    }
}

#[test]
fn a_music_video_reports_the_longest_stream() {
    let open = |ms: i64, kind: StreamKind| -> OpenFn {
        Arc::new(move |_| {
            Ok(Stream {
                kind,
                duration_ms: ms,
                ..Stream::new(Arc::new(FakeSource(Vec::new())))
            })
        })
    };
    let p = Arc::new(Stub::default());
    *p.resp.lock().unwrap() = Some(one_track_session(
        "mv",
        214000,
        vec![
            track(StreamKind::Video, Codec::H264, open(205000, StreamKind::Video)),
            track(StreamKind::Audio, Codec::Aac, open(205200, StreamKind::Audio)),
        ],
    ));
    let s = test_manager(p)
        .open(
            &ctx(),
            &OpenRequest {
                video: true,
                ..req("dur-mv")
            },
        )
        .unwrap();
    assert_eq!(s.duration_ms, 205200);
}

#[test]
fn a_video_that_fell_back_advertises_the_opened_codec_string() {
    for (name, planned, opened, want) in [
        ("fell back", "hvc1.2.4", "avc1.640028", "avc1.640028"),
        ("no override", "avc1.640028", "", "avc1.640028"),
    ] {
        let opened = opened.to_owned();
        let p = Arc::new(Stub::default());
        *p.resp.lock().unwrap() = Some(one_track_session(
            "mv",
            0,
            vec![Track {
                codec_string: planned.into(),
                ..track(
                    StreamKind::Video,
                    Codec::H264,
                    Arc::new(move |_| {
                        Ok(Stream {
                            kind: StreamKind::Video,
                            codec_string: opened.clone(),
                            ..Stream::new(Arc::new(FakeSource(Vec::new())))
                        })
                    }),
                )
            }],
        ));
        let s = test_manager(p)
            .open(
                &ctx(),
                &OpenRequest {
                    video: true,
                    ..req(&format!("codec-{name}"))
                },
            )
            .unwrap();
        assert_eq!(s.capabilities.video_codec, want, "{name}");
    }
}

// ── format_fields_test.go ──

#[test]
fn the_format_fields_of_the_first_audio_track_reach_the_session() {
    let p = Arc::new(Stub::default());
    *p.resp.lock().unwrap() = Some(one_track_session(
        "song",
        0,
        vec![Track {
            sample_rate: 44100,
            bit_rate: 256_000,
            channel_count: 2,
            codec_mime_type: r#"audio/mp4; codecs="mp4a.40.2""#.into(),
            ..track(StreamKind::Audio, Codec::Aac, aac_stream_opener(0))
        }],
    ));
    let s = test_manager(p).open(&ctx(), &req_us("fmt-track")).unwrap();
    assert_eq!(s.codec, "aac");
    assert_eq!(s.bit_rate, 256_000);
    assert_eq!(s.channel_count, 2);
    assert_eq!(s.codec_mime_type, r#"audio/mp4; codecs="mp4a.40.2""#);
    assert_eq!(s.sample_rate, 44100);
}

#[test]
fn a_second_audio_track_does_not_overwrite_the_first() {
    let p = Arc::new(Stub::default());
    *p.resp.lock().unwrap() = Some(one_track_session(
        "song",
        0,
        vec![
            Track {
                channel_count: 2,
                ..track(StreamKind::Audio, Codec::Aac, aac_stream_opener(0))
            },
            Track {
                channel_count: 2,
                ..track(StreamKind::Audio, Codec::Alac, aac_stream_opener(0))
            },
        ],
    ));
    let s = test_manager(p).open(&ctx(), &req_us("dual")).unwrap();
    assert_eq!(s.codec, "aac", "the first audio track wins");
}

// ── the public descriptor's JSON ──

/// The JSON is the Go struct's: the same names in the same order, with the `omitempty` fields left out when empty.
#[test]
fn the_session_json_has_the_go_names_order_and_omissions() {
    let m = manager_with(song_session());
    let s = m.open(&ctx(), &req_us("1")).unwrap();
    let j = serde_json::to_string(&*s).unwrap();
    let want = format!(
        concat!(
            r#"{{"sessionId":"{id}","assetId":"1","storefront":"us","type":"song","codec":"alac","sampleRate":96000,"#,
            r#""bitDepth":24,"capabilities":{{"audio":true,"video":false,"lyrics":true,"seekable":false,"videoCodec":""}},"#,
            r#""streams":{{"audio":"/api/v1/playback/{id}/audio"}},"title":"Song Title","artistName":"Artist","#,
            r#""albumName":"Album","durationMs":210000,"artworkUrl":"http://art/500.jpg","expiresIn":14400}}"#
        ),
        id = s.id
    );
    assert_eq!(j, want);
}

/// Seekable, with a segment table: every seek starts two seconds early.
struct Seekable;

impl Source for Seekable {
    fn stream(&self, _: &Context, w: &mut dyn Write) -> Result<()> {
        w.write_all(b"WHOLE")?;
        Ok(())
    }
    fn as_seekable(&self) -> Option<&dyn bad_apple_core::pipeline::SeekableSource> {
        Some(self)
    }
}

impl bad_apple_core::pipeline::SeekableSource for Seekable {
    fn source_from(&self, start_sec: f64) -> (Arc<dyn Source>, f64) {
        (Arc::new(FakeSource(b"TAIL".to_vec())), start_sec - 2.0)
    }
    fn as_segment_timing(&self) -> Option<&dyn bad_apple_core::pipeline::SegmentTimingSource> {
        Some(self)
    }
}

impl bad_apple_core::pipeline::SegmentTimingSource for Seekable {
    fn segment_timings(&self) -> Vec<f64> {
        vec![0.0, 10.0]
    }
}

#[test]
fn seeking_reports_where_it_starts_and_refuses_what_cannot_seek() {
    let open: OpenFn = Arc::new(|_| {
        Ok(Stream {
            kind: StreamKind::Audio,
            codec: Codec::Aac,
            ..Stream::new(Arc::new(Seekable))
        })
    });
    let m = manager_with(MediaSession {
        kind: "song".into(),
        tracks: vec![track(StreamKind::Audio, Codec::Aac, open)],
        ..Default::default()
    });
    let id = m.open(&ctx(), &req("s")).unwrap().id.clone();
    let mut out = Vec::new();
    assert_eq!(
        m.stream_from(&ctx(), &id, StreamKind::Audio, 30.0, &mut out).unwrap(),
        28.0
    );
    assert_eq!(out, b"TAIL");
    assert_eq!(m.get_seek_start(&id, StreamKind::Audio, 12.0), Some(10.0));
    assert_eq!(m.get_segment_timings(&id, StreamKind::Audio), Some(vec![0.0, 10.0]));
    let mut out = Vec::new();
    m.stream_source(
        &ctx(),
        &id,
        StreamKind::Audio,
        Arc::new(FakeSource(b"PART".to_vec())),
        &mut out,
    )
    .unwrap();
    assert_eq!(out, b"PART");
    assert!(!m.can_resume(&id, StreamKind::Audio));
    let direct = m.prepare_direct_seek(&ctx(), &id, StreamKind::Audio, 1.0);
    assert!(
        direct
            .err()
            .is_some_and(|e| e.to_string().contains("no fragment-level seek"))
    );
    let resumed = m.stream_resumable(&ctx(), &id, StreamKind::Audio, &mut Vec::new(), None, &mut |_| {});
    assert!(resumed.is_err(), "the source cannot resume");

    // A stream that cannot seek, a kind the session lacks, a session that is not there.
    let plain = manager_with(song_session());
    let other = plain.open(&ctx(), &req("p")).unwrap().id.clone();
    let err = plain.stream_from(&ctx(), &other, StreamKind::Audio, 1.0, &mut Vec::new());
    assert!(err.unwrap_err().to_string().contains("not seekable"));
    assert_eq!(plain.get_seek_start(&other, StreamKind::Audio, 1.0), None);
    for (id, kind, why) in [
        (id.as_str(), StreamKind::Video, "has no"),
        ("gone", StreamKind::Audio, "not found"),
    ] {
        let says = |r: Result<()>| assert!(r.unwrap_err().to_string().contains(why), "{id} {why}");
        says(m.stream_from(&ctx(), id, kind, 1.0, &mut Vec::new()).map(|_| ()));
        says(m.prepare_direct_seek(&ctx(), id, kind, 1.0).map(|_| ()));
        says(m.stream_source(&ctx(), id, kind, Arc::new(FakeSource(Vec::new())), &mut Vec::new()));
        says(m.stream_resumable(&ctx(), id, kind, &mut Vec::new(), None, &mut |_| {}));
        assert_eq!(m.get_segment_timings(id, kind), None);
        assert!(!m.can_resume(id, kind));
    }
}
