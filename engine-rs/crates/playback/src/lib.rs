//! Port of `engine/core/playback`: the coordination layer between transport adapters and the engine internals.
//!
//! The [`Manager`]'s job: ask a [`media::Provider`](bad_apple_core::media::Provider) to open the asset as a session of typed
//! tracks; open each track into a ready-to-run [`Stream`]; keep the streams in a private context; and on a stream request
//! run the pipeline into the caller's writer. It knows nothing about Apple Music, HLS, FairPlay, keys or HTTP.
//!
//! Differences from Go, on purpose: a waiter joining an open that is already in flight polls its context every 20 ms
//! where Go selected on `ctx.Done()`; the destination writer is a plain `&mut dyn Write`, so a source reaches the
//! response headers through the `HeaderSink` in the context (as `bad_apple_core::pipeline` documents) and the counting wrapper
//! has nothing to preserve.

mod session;

use std::any::Any;
use std::collections::HashMap;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, RwLock, Weak};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::context::{Context, CtxError};
use bad_apple_core::media::{self, Provider, Track};
use bad_apple_core::pipeline::{self, DirectInfo, Source, Stream, StreamKind};
use bad_apple_core::wrap;

use session::PlayContext;
pub use session::{Capabilities, Session, Streams};

/// How long a session lives without use.
pub const SESSION_TTL: Duration = Duration::from_secs(4 * 60 * 60);

/// How often use of a session pushes its expiry back out.
pub const TOUCH_EVERY: Duration = Duration::from_secs(5 * 60);

/// Fallback required rates when a session does not report its bit rate (bytes per second).
pub const DEFAULT_AUDIO_NEED_BPS: i64 = 1_500_000 / 8;
pub const DEFAULT_VIDEO_NEED_BPS: i64 = 8_000_000 / 8;

/// `OpenRequest`: everything the manager needs to open a session. The fields map straight onto
/// [`media::OpenRequest`]; the manager relays them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpenRequest {
    pub asset_id: String,
    pub storefront: String,
    pub token: String,
    pub mut_: String,
    pub language: String,
    pub lossless: bool,
    pub hi_res: bool,
    pub atmos: bool,
    /// See `media::OpenRequest::player_renders`.
    pub player_renders: bool,
    pub video: bool,
    pub mv_max_height: i32,
    pub mv_audio_priorities: Vec<String>,
    /// Opens a session owned by the caller alone: it never reuses an existing one, never joins a concurrent open of the
    /// same asset, and is never indexed for reuse. Exports use this so their release can never delete a session that
    /// playback is still serving.
    pub private: bool,
}

/// `Class`: who a stream is for. Carried in the context passed to `stream`; the default is `Foreground`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Class {
    /// Real playback: it owns the bandwidth budget.
    #[default]
    Foreground,
    /// Opportunistic work (exports) that must yield to playback.
    Background,
}

/// `WithClass`: a child context that tags the streams run with it as `c`.
pub fn with_class(ctx: &Context, c: Class) -> Context {
    ctx.with_value(c)
}

fn class_from(ctx: &Context) -> Class {
    ctx.value::<Class>().map(|c| *c).unwrap_or_default()
}

/// The answer of an open that is in flight, shared by everyone who joined it.
type FlightResult = std::result::Result<Arc<Session>, Arc<anyhow::Error>>;

struct OpenFlight {
    done: Mutex<Option<FlightResult>>,
    cv: Condvar,
}

/// An error that more than one caller got from the same flight. The text and the cause are the original's.
#[derive(Debug)]
struct SharedError(Arc<anyhow::Error>);

impl std::fmt::Display for SharedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

impl std::error::Error for SharedError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        let e: &(dyn std::error::Error + Send + Sync + 'static) = self.0.as_ref().as_ref();
        Some(e)
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub sessions: HashMap<String, Arc<Session>>,
    pub contexts: HashMap<String, PlayContext>,
    /// open key -> session ID: the secondary index that lets a resume reuse a session.
    pub asset_index: HashMap<String, String>,
    /// session ID -> open key: the reverse, for an O(1) release.
    pub session_to_asset: HashMap<String, String>,
    /// Removed sessions not yet reported to the release hook.
    pub released: Vec<String>,
}

type ReleaseHook = Arc<dyn Fn(&str) + Send + Sync>;

/// `Manager`: creates and manages playback sessions. The single entry point for every transport adapter.
pub struct Manager {
    provider: Arc<dyn Provider>,
    pub(crate) mu: RwLock<State>,
    inflight: Mutex<HashMap<String, Arc<OpenFlight>>>,
    /// Every in-flight run, foreground and background alike (for metrics).
    active_streams: AtomicI64,
    /// Foreground streams: real playback. Background cache warming checks it so it never competes for bandwidth with the
    /// stream the user is listening to, the rule Apple's Android client applies in
    /// `PlayerLoadControl.shouldPrepareNextPeriodForCaching`. Background streams (exports) are left out so they never make
    /// prefetch think playback is on.
    fg_active: AtomicI64,
    /// Cumulative bytes written by foreground streams.
    fg_bytes: AtomicI64,
    /// The sum of the required rates of the active foreground streams.
    fg_need_bps: AtomicI64,
    release_hook: Mutex<Option<ReleaseHook>>,
    reaper: Mutex<Option<Sender<()>>>,
    reaper_stopped: AtomicBool,
}

impl Manager {
    /// `NewWithProvider`: a manager over `p`, with the background reaper that removes expired sessions.
    pub fn new_with_provider(p: Arc<dyn Provider>) -> Arc<Manager> {
        let m = Arc::new(Manager::without_reaper(p));
        let (tx, rx) = channel::<()>();
        *m.reaper.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        let weak: Weak<Manager> = Arc::downgrade(&m);
        std::thread::spawn(move || {
            // A message or the sender going away ends it; only a full minute with neither sweeps.
            while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_secs(60)) {
                match weak.upgrade() {
                    Some(m) => m.sweep_expired(Instant::now()),
                    None => return,
                }
            }
        });
        m
    }

    /// A manager with no reaper thread: sessions then expire only when next looked up.
    pub fn without_reaper(p: Arc<dyn Provider>) -> Manager {
        Manager {
            provider: p,
            mu: RwLock::default(),
            inflight: Mutex::default(),
            active_streams: AtomicI64::new(0),
            fg_active: AtomicI64::new(0),
            fg_bytes: AtomicI64::new(0),
            fg_need_bps: AtomicI64::new(0),
            release_hook: Mutex::new(None),
            reaper: Mutex::new(None),
            reaper_stopped: AtomicBool::new(false),
        }
    }

    /// `Close`: stops the background reaper. The manager keeps working; sessions then expire only when next looked up.
    /// Safe to call twice, and on a manager that has no reaper.
    pub fn close(&self) {
        if let Some(tx) = self.reaper.lock().unwrap_or_else(|e| e.into_inner()).take() {
            self.reaper_stopped.store(true, Ordering::SeqCst);
            let _ = tx.send(());
        }
    }

    pub fn reaper_stopped(&self) -> bool {
        self.reaper_stopped.load(Ordering::SeqCst)
    }

    /// `IsStreaming`: whether any foreground (playback) stream is pulling from the network. Background streams never make
    /// it true.
    pub fn is_streaming(&self) -> bool {
        self.fg_active.load(Ordering::SeqCst) > 0
    }

    /// `ActiveStreams`: the number of in-flight streams of every class.
    pub fn active_streams(&self) -> i64 {
        self.active_streams.load(Ordering::SeqCst)
    }

    /// `ForegroundStats`: `(active, bytes, need_bps)`: the foreground streams running, the bytes they have written in all
    /// (monotonic) and the sum of the rates they need (bytes/s). Raw counters, never a rate: measuring throughput is the
    /// caller's job (the export bandwidth controller).
    pub fn foreground_stats(&self) -> (i64, i64, i64) {
        (
            self.fg_active.load(Ordering::SeqCst),
            self.fg_bytes.load(Ordering::SeqCst),
            self.fg_need_bps.load(Ordering::SeqCst),
        )
    }

    /// `beginStream`: registers one stream for its whole life and returns the writer to run the pipeline into, with a
    /// guard that unregisters it when dropped (also on an error path).
    pub(crate) fn begin_stream<'a>(
        &'a self,
        ctx: &Context,
        sess: Option<&Session>,
        kind: StreamKind,
        dst: &'a mut dyn Write,
    ) -> (CountingWriter<'a>, StreamGuard<'a>) {
        self.active_streams.fetch_add(1, Ordering::SeqCst);
        if class_from(ctx) == Class::Background {
            return (CountingWriter { w: dst, n: None }, StreamGuard { m: self, need: None });
        }
        let mut need = DEFAULT_AUDIO_NEED_BPS;
        if kind == StreamKind::Video {
            need = DEFAULT_VIDEO_NEED_BPS;
        } else if let Some(s) = sess
            && s.bit_rate > 0
        {
            need = i64::from(s.bit_rate) / 8;
        }
        self.fg_active.fetch_add(1, Ordering::SeqCst);
        self.fg_need_bps.fetch_add(need, Ordering::SeqCst);
        (
            CountingWriter {
                w: dst,
                n: Some(&self.fg_bytes),
            },
            StreamGuard {
                m: self,
                need: Some(need),
            },
        )
    }

    /// `Open`: resolves the asset, opens every track and returns the public session. The private context (with the stream
    /// state) is kept inside.
    ///
    /// Concurrent calls for the same asset, storefront and capabilities are merged: the second waits for the first and gets
    /// the same session, which keeps a DRM session from being opened twice and orphaned.
    pub fn open(&self, ctx: &Context, req: &OpenRequest) -> Result<Arc<Session>> {
        if req.private {
            return self.open_direct(ctx, req, "");
        }
        let key = open_key(req);
        loop {
            // Reuse a live session for this asset and capability set, as Apple's `getExistingContextKey` does, so a pause
            // and resume of the same track costs no DRM round trip.
            if let Some(s) = self.get_by_asset_key(&key) {
                return Ok(s);
            }
            let (flight, leader) = {
                let mut fl = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
                match fl.get(&key) {
                    Some(f) => (f.clone(), false),
                    None => {
                        let f = Arc::new(OpenFlight {
                            done: Mutex::new(None),
                            cv: Condvar::new(),
                        });
                        fl.insert(key.clone(), f.clone());
                        (f, true)
                    }
                }
            };
            if !leader {
                // A concurrent call is already opening this asset: join it.
                let mut g = flight.done.lock().unwrap_or_else(|e| e.into_inner());
                while g.is_none() {
                    ctx.check().map_err(anyhow::Error::from)?;
                    g = flight
                        .cv
                        .wait_timeout(g, Duration::from_millis(20))
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
                match g.clone().expect("checked above") {
                    Ok(s) => return Ok(s),
                    Err(e) => {
                        // The leader's own caller went away (a skipped track's request). That cancellation is not ours:
                        // try again, possibly as the new leader.
                        if is_canceled(&e) && ctx.err().is_none() {
                            continue;
                        }
                        return Err(SharedError(e).into());
                    }
                }
            }
            // The leader: open, then tell every waiter. A provider panic becomes an error, so the flight cannot stay
            // registered (every later open of this asset would join it and never return).
            let res = catch_unwind(AssertUnwindSafe(|| self.open_direct(ctx, req, &key)))
                .unwrap_or_else(|p| Err(anyhow!("open {}: panic: {}", req.asset_id, panic_message(p.as_ref()))));
            // The error is shared with whoever joined, so the leader reports it the same way they do.
            let (shared, ret): (FlightResult, Result<Arc<Session>>) = match res {
                Ok(s) => (Ok(s.clone()), Ok(s)),
                Err(e) => {
                    let e = Arc::new(e);
                    (Err(e.clone()), Err(SharedError(e).into()))
                }
            };
            *flight.done.lock().unwrap_or_else(|e| e.into_inner()) = Some(shared);
            flight.cv.notify_all();
            self.inflight.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
            return ret;
        }
    }

    fn open_direct(&self, ctx: &Context, req: &OpenRequest, asset_key: &str) -> Result<Arc<Session>> {
        let ms = self.provider.open(
            ctx,
            &media::OpenRequest {
                asset_id: req.asset_id.clone(),
                storefront: req.storefront.clone(),
                token: req.token.clone(),
                mut_: req.mut_.clone(),
                language: req.language.clone(),
                lossless: req.lossless,
                hi_res: req.hi_res,
                atmos: req.atmos,
                player_renders: req.player_renders,
                video: req.video,
                mv_max_height: req.mv_max_height,
                mv_audio_priorities: req.mv_audio_priorities.clone(),
            },
        )?;

        let id = new_id();
        let mut sess = Session {
            id: id.clone(),
            asset_id: req.asset_id.clone(),
            storefront: req.storefront.clone(),
            kind: ms.kind.clone(),
            title: ms.metadata.title.clone(),
            artist_name: ms.metadata.artist_name.clone(),
            album_name: ms.metadata.album_name.clone(),
            duration_ms: ms.metadata.duration_ms,
            artwork_url: ms.metadata.artwork_url.clone(),
            video_heights: ms.video_heights.clone(),
            mv_max_height: req.mv_max_height,
            expires_in: SESSION_TTL.as_secs() as i64,
            ..Session::default()
        };
        sess.capabilities.lyrics = ms.metadata.has_lyrics;
        sess.streams.audio = format!("/api/v1/playback/{id}/audio");

        let streams = open_tracks(ctx, &req.asset_id, &ms.tracks)?;
        // Report the length the streams really have when it differs from the catalog's, so the player's progress, fades
        // and end-of-track handling match where the audio ends.
        let declared = streams.iter().map(|s| s.duration_ms).max().unwrap_or(0);
        let d = media::reconcile_duration_ms(sess.duration_ms, declared);
        if d != sess.duration_ms {
            eprintln!(
                "[playback] {}: stream is {d}ms, catalog says {}ms: reporting the stream's",
                req.asset_id, sess.duration_ms
            );
            sess.duration_ms = d;
        }
        let mut by_kind = HashMap::new();
        for (track, stream) in ms.tracks.iter().zip(streams) {
            match track.kind {
                StreamKind::Audio => {
                    sess.capabilities.audio = true;
                    if sess.codec.is_empty() {
                        sess.codec = track.codec.as_str().to_owned();
                        sess.sample_rate = track.sample_rate;
                        sess.bit_depth = track.bit_depth;
                        sess.bit_rate = track.bit_rate;
                        sess.channel_count = track.channel_count;
                        sess.codec_mime_type = track.codec_mime_type.clone();
                        sess.spatial_audio = track.spatial_audio.clone();
                    }
                    sess.capabilities.seekable = stream.source.as_seekable().is_some();
                }
                StreamKind::Video => {
                    sess.capabilities.video = true;
                    sess.capabilities.video_codec = track.codec_string.clone();
                    if !stream.codec_string.is_empty() {
                        sess.capabilities.video_codec = stream.codec_string.clone();
                    }
                    sess.streams.video = format!("/api/v1/playback/{id}/video");
                }
            }
            by_kind.insert(track.kind, stream);
        }
        let pctx = PlayContext {
            streams: Arc::new(by_kind),
            expiry: Instant::now() + SESSION_TTL,
            mv_progressive_url: ms.mv_progressive_url.clone(),
            mv_download_key: ms.mv_download_key.clone(),
            mv_fetched_at: Instant::now(),
        };
        let sess = Arc::new(sess);
        self.store(asset_key, sess.clone(), pctx);
        Ok(sess)
    }

    /// `Stream`: pipes the decrypted media of `session_id`/`kind` to `dst`, which can be an HTTP body, a file, a pipe or
    /// anything.
    pub fn stream(&self, ctx: &Context, session_id: &str, kind: StreamKind, dst: &mut dyn Write) -> Result<()> {
        bad_apple_core::vlog!("[playback] Stream START: session={session_id} kind={kind}");
        let Some((sess, streams)) = self.lookup(session_id) else {
            eprintln!("[playback] Stream lookup FAILED: session={session_id}");
            return Err(anyhow!("session {session_id} not found or expired"));
        };
        let Some(stream) = streams.get(&kind) else {
            eprintln!("[playback] Stream no stream: session={session_id} kind={kind}");
            return Err(anyhow!("session {session_id} has no {kind} stream"));
        };
        let (mut w, _guard) = self.begin_stream(ctx, Some(&sess), kind, dst);
        let r = pipeline::run(ctx, stream, &mut w);
        // A reader that went away (a seek, a new quality, the player closing) is how most streams end, not a failure.
        let failed = r.as_ref().err().filter(|e| !reader_gone(e));
        eprintln!(
            "[playback] Stream END: session={session_id} err={}",
            failed.map_or("<nil>".to_string(), |e| e.to_string())
        );
        r
    }

    /// [`Manager::stream`] for a stream that can be taken up again after a failure: `progress` hears of every fragment once it is
    /// written, and `from` carries on after a point it gave earlier, writing only what follows. [`pipeline::NotResumable`] (or
    /// [`pipeline::ResumeRefused`]) comes back before anything is written when this stream cannot be, or the point is not for it;
    /// the caller then streams from the start with [`Manager::stream`].
    pub fn stream_resumable(
        &self,
        ctx: &Context,
        session_id: &str,
        kind: StreamKind,
        dst: &mut dyn Write,
        from: Option<&pipeline::ResumePoint>,
        progress: &mut dyn FnMut(&pipeline::ResumePoint),
    ) -> Result<()> {
        let Some((sess, streams)) = self.lookup(session_id) else {
            return Err(anyhow!("session {session_id} not found or expired"));
        };
        let Some(stream) = streams.get(&kind) else {
            return Err(anyhow!("session {session_id} has no {kind} stream"));
        };
        let (mut w, _guard) = self.begin_stream(ctx, Some(&sess), kind, dst);
        let r = pipeline::run_resumable(ctx, stream, &mut w, from, progress);
        if let Err(e) = &r
            && e.downcast_ref::<pipeline::NotResumable>().is_none()
        {
            eprintln!("[playback] StreamResumable END: session={session_id} err={e}");
        }
        r
    }

    /// Whether the session's `kind` stream could be resumed (its source offers it and nothing follows the source).
    pub fn can_resume(&self, session_id: &str, kind: StreamKind) -> bool {
        self.lookup(session_id)
            .and_then(|(_, streams)| {
                streams
                    .get(&kind)
                    .map(|s| s.source.as_resumable().is_some() && s.stages.is_empty())
            })
            .unwrap_or(false)
    }

    /// `StreamFrom`: starts the stream about `start_sec` seconds into the track and pipes it to `dst` through the same
    /// stages as [`Manager::stream`]. Only for a stream whose source is seekable (AAC). Returns the actual presentation
    /// start, which is segment-granular and may be a little before `start_sec`.
    pub fn stream_from(
        &self,
        ctx: &Context,
        session_id: &str,
        kind: StreamKind,
        start_sec: f64,
        dst: &mut dyn Write,
    ) -> Result<f64> {
        let Some((sess, streams)) = self.lookup(session_id) else {
            return Err(anyhow!("session {session_id} not found or expired"));
        };
        let Some(stream) = streams.get(&kind) else {
            return Err(anyhow!("session {session_id} has no {kind} stream"));
        };
        let Some(seekable) = stream.source.as_seekable() else {
            return Err(anyhow!("session {session_id} stream is not seekable"));
        };
        let (seek_source, actual_start) = seekable.source_from(start_sec);
        let seek_stream = Stream {
            source: seek_source,
            stages: stream.stages.clone(),
            kind: stream.kind,
            codec: stream.codec,
            ..Stream::new(stream.source.clone())
        };
        let (mut w, _guard) = self.begin_stream(ctx, Some(&sess), kind, dst);
        pipeline::run(ctx, &seek_stream, &mut w)?;
        Ok(actual_start)
    }

    /// `PrepareDirectSeek`: plans a fragment-level seek for the session's stream. The source's error comes back unchanged,
    /// so a caller can fall back to [`Manager::stream_from`]. Run the returned source with [`Manager::stream_source`].
    pub fn prepare_direct_seek(
        &self,
        ctx: &Context,
        session_id: &str,
        kind: StreamKind,
        start_sec: f64,
    ) -> Result<(Arc<dyn Source>, DirectInfo)> {
        let Some((_, streams)) = self.lookup(session_id) else {
            return Err(anyhow!("session {session_id} not found or expired"));
        };
        let Some(stream) = streams.get(&kind) else {
            return Err(anyhow!("session {session_id} has no {kind} stream"));
        };
        let Some(direct) = stream.source.as_seekable().and_then(|s| s.as_direct()) else {
            return Err(anyhow!("session {session_id} stream has no fragment-level seek"));
        };
        direct.direct_source_from(ctx, start_sec)
    }

    /// `StreamSource`: runs `src`, typically from [`Manager::prepare_direct_seek`], through the session stream's stages
    /// (decrypt) into `dst`.
    pub fn stream_source(
        &self,
        ctx: &Context,
        session_id: &str,
        kind: StreamKind,
        src: Arc<dyn Source>,
        dst: &mut dyn Write,
    ) -> Result<()> {
        let Some((sess, streams)) = self.lookup(session_id) else {
            return Err(anyhow!("session {session_id} not found or expired"));
        };
        let Some(stream) = streams.get(&kind) else {
            return Err(anyhow!("session {session_id} has no {kind} stream"));
        };
        let st = Stream {
            source: src,
            stages: stream.stages.clone(),
            kind: stream.kind,
            codec: stream.codec,
            ..Stream::new(stream.source.clone())
        };
        let (mut w, _guard) = self.begin_stream(ctx, Some(&sess), kind, dst);
        pipeline::run(ctx, &st, &mut w)
    }

    /// `GetSession`: the public descriptor for `id`.
    pub fn get_session(&self, id: &str) -> Option<Arc<Session>> {
        self.lookup(id).map(|(s, _)| s)
    }

    /// `GetSeekStart`: the segment-granular start for a seek offset, computed from the session's playlist, which is what
    /// [`Manager::stream_from`] does; exposed so a caller can set response headers before streaming starts. `None` when
    /// the session does not exist or the stream is not seekable.
    pub fn get_seek_start(&self, id: &str, kind: StreamKind, start_sec: f64) -> Option<f64> {
        let (_, streams) = self.lookup(id)?;
        let seekable = streams.get(&kind)?.source.as_seekable()?;
        Some(seekable.source_from(start_sec).1)
    }

    /// `GetSegmentTimings`: the cumulative HLS segment start times of a stream whose source reports them (entry `i` is the
    /// start of segment `i`).
    pub fn get_segment_timings(&self, id: &str, kind: StreamKind) -> Option<Vec<f64>> {
        let (_, streams) = self.lookup(id)?;
        let timing = streams.get(&kind)?.source.as_seekable()?.as_segment_timing()?;
        Some(timing.segment_timings())
    }

    /// `Release`: deletes a session and its private context. Releasing one that is gone is a no-op.
    pub fn release(&self, id: &str) {
        self.write().delete_locked(id);
        self.drain_released();
    }

    /// `SetReleaseHook`: `f` is called, outside the manager's lock, with the ID of every session that goes away, however it
    /// goes (released, expired when looked up, swept by the reaper), so whoever owns per-session resources can free them.
    /// Only one hook is kept.
    pub fn set_release_hook(&self, f: impl Fn(&str) + Send + Sync + 'static) {
        *self.release_hook.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(f));
    }

    fn drain_released(&self) {
        let ids = std::mem::take(&mut self.write().released);
        if ids.is_empty() {
            return;
        }
        let hook = self.release_hook.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(h) = hook {
            for id in &ids {
                h(id);
            }
        }
    }

    // ── internal ──

    pub(crate) fn write(&self) -> std::sync::RwLockWriteGuard<'_, State> {
        self.mu.write().unwrap_or_else(|e| e.into_inner())
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.mu.read().unwrap_or_else(|e| e.into_inner())
    }

    /// `getByAssetKey`: a live session for the key, if any.
    fn get_by_asset_key(&self, asset_key: &str) -> Option<Arc<Session>> {
        let st = self.read();
        let id = st.asset_index.get(asset_key)?;
        let pctx = st.contexts.get(id)?;
        if Instant::now() > pctx.expiry {
            return None;
        }
        st.sessions.get(id).cloned()
    }

    fn store(&self, asset_key: &str, sess: Arc<Session>, pctx: PlayContext) {
        let mut st = self.write();
        let id = sess.id.clone();
        st.contexts.insert(id.clone(), pctx); // the context first: a lookup does not see a session without its context
        st.sessions.insert(id.clone(), sess);
        if !asset_key.is_empty() {
            st.asset_index.insert(asset_key.to_owned(), id.clone());
            st.session_to_asset.insert(id, asset_key.to_owned());
        }
    }

    #[allow(clippy::type_complexity)]
    fn lookup(&self, id: &str) -> Option<(Arc<Session>, Arc<HashMap<StreamKind, Stream>>)> {
        let (sess, streams, expired, stale) = {
            let st = self.read();
            let pctx = st.contexts.get(id)?;
            let now = Instant::now();
            let expired = now > pctx.expiry;
            let stale = !expired && pctx.expiry.saturating_duration_since(now) < SESSION_TTL - TOUCH_EVERY;
            (st.sessions.get(id)?.clone(), pctx.streams.clone(), expired, stale)
        };
        if expired {
            // Re-check under the write lock before deleting: the reaper may have removed it in the meantime.
            {
                let mut st = self.write();
                if st.contexts.get(id).is_some_and(|p| Instant::now() > p.expiry) {
                    st.delete_locked(id);
                }
            }
            self.drain_released();
            return None;
        }
        if stale {
            // Sliding expiry: a session someone keeps using must not die at a fixed deadline in the middle of a long
            // listen. Refreshed at most once per `TOUCH_EVERY`.
            if let Some(p) = self.write().contexts.get_mut(id) {
                p.expiry = Instant::now() + SESSION_TTL;
            }
        }
        Some((sess, streams))
    }

    /// `sweepExpired`: removes every session expired at `now`, with its index entries.
    pub(crate) fn sweep_expired(&self, now: Instant) {
        {
            let mut st = self.write();
            let dead: Vec<String> = st
                .contexts
                .iter()
                .filter(|(_, p)| now > p.expiry)
                .map(|(id, _)| id.clone())
                .collect();
            for id in dead {
                st.delete_locked(&id);
            }
        }
        self.drain_released();
    }
}

impl State {
    /// `deleteLocked`: removes a session and every index entry that points at it. Every removal path goes through here, so
    /// the secondary maps cannot outlive their session.
    pub(crate) fn delete_locked(&mut self, id: &str) {
        if self.contexts.contains_key(id) {
            self.released.push(id.to_owned());
        }
        if let Some(asset_key) = self.session_to_asset.remove(id) {
            // Only drop the index entry if it still names this session: a newer one may have replaced it.
            if self.asset_index.get(&asset_key).is_some_and(|s| s == id) {
                self.asset_index.remove(&asset_key);
            }
        }
        self.sessions.remove(id);
        self.contexts.remove(id);
    }
}

/// Counts every byte written into the foreground total.
pub(crate) struct CountingWriter<'a> {
    w: &'a mut dyn Write,
    n: Option<&'a AtomicI64>,
}

impl Write for CountingWriter<'_> {
    fn write(&mut self, p: &[u8]) -> std::io::Result<usize> {
        let n = self.w.write(p)?;
        if let Some(c) = self.n {
            c.fetch_add(n as i64, Ordering::SeqCst);
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.w.flush()
    }
}

/// Unregisters a stream when dropped.
pub(crate) struct StreamGuard<'a> {
    m: &'a Manager,
    need: Option<i64>,
}

impl Drop for StreamGuard<'_> {
    fn drop(&mut self) {
        if let Some(need) = self.need {
            self.m.fg_need_bps.fetch_sub(need, Ordering::SeqCst);
            self.m.fg_active.fetch_sub(1, Ordering::SeqCst);
        }
        self.m.active_streams.fetch_sub(1, Ordering::SeqCst);
    }
}

/// `openKey`: the fields that decide whether two opens would give the same kind of session.
fn open_key(req: &OpenRequest) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}:{}:{}",
        req.asset_id,
        req.storefront,
        req.lossless,
        req.hi_res,
        req.atmos,
        req.video,
        req.mv_max_height,
        req.player_renders
    )
}

fn is_canceled(e: &anyhow::Error) -> bool {
    e.chain()
        .any(|c| c.downcast_ref::<CtxError>() == Some(&CtxError::Canceled))
}

fn panic_message(p: &(dyn Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic".to_owned())
}

/// `newID`: sixteen hex digits from the OS random source.
fn new_id() -> String {
    let mut b = [0u8; 8];
    // The OS source does not fail in practice; a zero ID would still be unique enough to be refused as a duplicate.
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `openTracks`: opens every track at once. A music video has an audio and a video track, each needing its own playlist
/// round trip, so opening them one after another added a whole round trip to every start. The results are in track order;
/// when one open fails the others are cancelled and the first failure is returned.
pub(crate) fn open_tracks(ctx: &Context, asset_id: &str, tracks: &[Track]) -> Result<Vec<Stream>> {
    if tracks.len() == 1 {
        let t = &tracks[0];
        return match (t.open)(ctx) {
            Ok(s) => Ok(vec![s]),
            Err(e) => {
                eprintln!("[openDirect] {asset_id}: track.Open kind={} FAILED: {e}", t.kind);
                Err(wrap(format!("open {} stream", t.kind), e))
            }
        };
    }
    // Cancelled only on failure: the opened streams may keep using this context, so on success it stays live.
    let (open_ctx, canceller) = ctx.with_cancel();
    let first: Mutex<Option<(StreamKind, anyhow::Error)>> = Mutex::new(None);
    let results: Vec<Mutex<Option<Stream>>> = tracks.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for (i, t) in tracks.iter().enumerate() {
            let (open_ctx, canceller, first, results) = (&open_ctx, &canceller, &first, &results);
            s.spawn(move || match (t.open)(open_ctx) {
                Ok(st) => *results[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(st),
                Err(e) => {
                    // Record the failure that happened first, before cancelling the others: their "canceled" errors are a
                    // consequence, not the cause.
                    first
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get_or_insert((t.kind, e));
                    canceller.cancel();
                }
            });
        }
    });
    if let Some((kind, e)) = first.into_inner().unwrap_or_else(|e| e.into_inner()) {
        eprintln!("[openDirect] {asset_id}: track.Open kind={kind} FAILED: {e}");
        return Err(wrap(format!("open {kind} stream"), e));
    }
    canceller.disarm();
    Ok(results
        .into_iter()
        .map(|m| {
            m.into_inner()
                .unwrap_or_else(|e| e.into_inner())
                .expect("every open succeeded")
        })
        .collect())
}

/// Whether a stream ended only because whoever was reading it closed it.
fn reader_gone(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::BrokenPipe)
            // Stopping cancels the fetches in flight, whose error reaches here as this text.
            || c.to_string().ends_with("context canceled")
    })
}

#[cfg(test)]
mod tests;
