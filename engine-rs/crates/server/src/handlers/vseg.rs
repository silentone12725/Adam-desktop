//! `handlers_vseg.go`: segmented music-video playback (feat/mv-vseg).
//!
//! The HLS CBCS-decrypted video stream is exposed as individual fMP4 fragments, re-fragmented by FFmpeg for B-frame safety:
//!
//! * `GET /api/v1/playback/{id}/vseg/init`: the ftyp+moov init segment (blocks until ready)
//! * `GET /api/v1/playback/{id}/vseg/seg/{n}`: fragment N (blocks until written)
//! * `GET /api/v1/playback/{id}/vseg/manifest`: a JSON snapshot `{codecs, timescale, frags, done}`
//! * `GET /api/v1/playback/{id}/vseg/seek?t=T`: starts a seek producer and returns `{n, t}`
//! * `DELETE /api/v1/playback/{id}/vseg`: stops every vseg producer of the session
//!
//! Two-producer design: a "base" producer always runs from t=0 and builds the full cache. Seeks within the already-indexed
//! range of base are instant (no new producer); seeks beyond it start a parallel "seek producer" without cancelling base. The
//! fetch loop always reads from the "active" producer.

use std::io::{Read, Write};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bad_apple_core::context::{Canceller, Context};
use bad_apple_core::pipeline::{DirectInfo, Source, StreamKind};
use bad_apple_diskcache::StreamingPutWriter;
use bad_apple_streams::aacstream::mvindex::{MvLiveIndex, VsegFragTiming};
use bad_apple_streams::aacstream::priority::{hold_background, with_seek_priority};
use serde::Serialize;
use serde_json::json;

use super::go_num;
use crate::app::{Body, Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;
use crate::stream::pipe_body;

/// `registerVsegRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    type Route = fn(&Arc<Engine>, &Request) -> Response;
    let routes: [(&str, Route); 5] = [
        ("GET /api/v1/playback/{id}/vseg/init", init),
        ("GET /api/v1/playback/{id}/vseg/seg/{n}", seg),
        ("GET /api/v1/playback/{id}/vseg/manifest", manifest),
        ("GET /api/v1/playback/{id}/vseg/seek", seek),
        ("DELETE /api/v1/playback/{id}/vseg", stop),
    ];
    for (pattern, f) in routes {
        let e = e.clone();
        // `needDiskCache`: the segmented-video routes write through the disk cache, so without one they answer 503.
        mux.handle(
            pattern,
            Arc::new(move |r| {
                if e.disk_cache.is_none() {
                    return Response::error(503, "disk cache unavailable");
                }
                f(&e, &r)
            }),
        );
    }
}

/// How a producer ended.
#[derive(Default)]
struct Fin {
    done: bool,
    /// `None` is a clean end; `Some` is a producer failure.
    err: Option<String>,
}

/// `vsegSession`: the per-producer state of one segmented video producer.
pub struct VsegSession {
    spw: Arc<StreamingPutWriter>,
    idx: MvLiveIndex,
    cancel_fn: Box<dyn Fn() + Send + Sync>,
    /// Never committed to the disk cache (seek producers, and a base producer started while another session still writes the
    /// key).
    ephemeral: bool,
    /// A fragment-level seek session: its output is the decrypted raw stream (no FFmpeg remux), so it has its own init
    /// segment and a raw timeline.
    direct: bool,
    fin: RwLock<Fin>,
}

impl VsegSession {
    fn cancel(&self) {
        (self.cancel_fn)();
    }

    fn state(&self) -> (bool, Option<String>) {
        let f = self.fin.read().unwrap_or_else(|e| e.into_inner());
        (f.done, f.err.clone())
    }

    fn finish(&self, err: Option<String>) {
        let mut f = self.fin.write().unwrap_or_else(|e| e.into_inner());
        f.done = true;
        f.err = err;
    }
}

/// `pinnedCancel`: a cancel that, besides cancelling the producer, releases a reader reference taken on `spw` right now.
/// Commit and discard drop the writer's own reference, and the cache file is closed when the last one goes, so without the pin
/// a fragment request arriving after the producer finished would read from a closed file and get an empty body.
fn pinned_cancel(spw: &Arc<StreamingPutWriter>, cancel: Canceller) -> Box<dyn Fn() + Send + Sync> {
    let pin = Mutex::new(Some(spw.new_reader()));
    Box::new(move || {
        cancel.cancel();
        if let Some(p) = pin.lock().unwrap_or_else(|e| e.into_inner()).take() {
            p.close();
        }
    })
}

#[derive(Default)]
struct Inner {
    /// The from-0 producer, permanent.
    base: Option<Arc<VsegSession>>,
    /// The producer the fetch loop is currently reading from: base or the most recent seek producer.
    active: Option<Arc<VsegSession>>,
    /// Which init segment the player's SourceBuffer was last told to use: false is the FFmpeg-produced one, true a direct
    /// session's raw one. The player re-appends the init when it flips.
    sb_direct: bool,
}

/// `vsegState`: the per-playback-session state. Base always runs until the stream ends or the session is deleted; seek
/// producers run from an HLS segment boundary to end-of-stream and are discarded.
#[derive(Default)]
pub struct VsegState {
    inner: Mutex<Inner>,
}

impl VsegState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `markInitKind`: records the init kind handed to the player with a seek response and reports whether it differs from the
    /// previous one (the player must then re-append the init segment before any fragments).
    fn mark_init_kind(&self, direct: bool) -> bool {
        let mut g = self.lock();
        let changed = g.sb_direct != direct;
        g.sb_direct = direct;
        changed
    }

    fn active(&self) -> Option<Arc<VsegSession>> {
        self.lock().active.clone()
    }

    fn base(&self) -> Option<Arc<VsegSession>> {
        self.lock().base.clone()
    }
}

fn state_for(e: &Engine, id: &str) -> Option<Arc<VsegState>> {
    e.vseg_states.lock().unwrap_or_else(|x| x.into_inner()).get(id).cloned()
}

/// `stopIfReleased`: drops the producers of a session that ended while they were being set up. Its release hook has already
/// run, so nothing else would stop them.
fn stop_if_released(e: &Arc<Engine>, id: &str) -> bool {
    if e.pm.as_ref().is_none_or(|pm| pm.get_session(id).is_some()) {
        return false;
    }
    stop_session(e, id);
    true
}

fn released(id: &str) -> String {
    format!("session {id} was released")
}

/// `ensureVsegSession`: the existing active session, or a new state with a base (from-0) producer. Concurrent callers on the
/// same session id get the same active session.
fn ensure_session(e: &Arc<Engine>, id: &str, asset_id: &str) -> Result<Arc<VsegSession>, String> {
    if let Some(st) = state_for(e, id) {
        return st.active().ok_or_else(|| "vseg state has no producer".to_owned());
    }
    let Some(dc) = &e.disk_cache else {
        return Err("no disk cache".into());
    };
    let mut ephemeral = false;
    let spw = match dc
        .begin_streaming_put(asset_id, "mv-vseg")
        .map_err(|err| format!("begin streaming put: {err}"))?
    {
        Some(s) => s,
        None => {
            // Another thread is already writing this asset; wait for their state to appear.
            if let Some(st) = state_for(e, id) {
                return st.active().ok_or_else(|| "vseg state has no producer".to_owned());
            }
            // A different session (an earlier play of the same MV) still owns the cache key: produce into a private,
            // uncached file instead of failing.
            let q = format!("mv-vseg-dup-{}", unix_nanos());
            ephemeral = true;
            match dc.begin_streaming_put(asset_id, &q) {
                Ok(Some(s)) => s,
                Ok(None) => return Err(format!("vseg streaming put for assetID={asset_id}: <nil>")),
                Err(err) => return Err(format!("vseg streaming put for assetID={asset_id}: {err}")),
            }
        }
    };
    let (ctx, cancel) = e.shutdown_ctx.with_cancel();
    let base = Arc::new(VsegSession {
        spw: spw.clone(),
        idx: MvLiveIndex::new(),
        cancel_fn: pinned_cancel(&spw, cancel),
        ephemeral,
        direct: false,
        fin: RwLock::default(),
    });
    let state = Arc::new(VsegState::default());
    {
        let mut g = state.lock();
        g.base = Some(base.clone());
        g.active = Some(base.clone());
    }
    {
        let mut states = e.vseg_states.lock().unwrap_or_else(|x| x.into_inner());
        if let Some(existing) = states.get(id) {
            // Another thread stored a state first; discard ours. The cancel also releases the reader pin taken for it, which
            // a plain cancel would leave holding the cache file open.
            let existing = existing.clone();
            drop(states);
            base.cancel();
            spw.discard();
            return existing.active().ok_or_else(|| "vseg state has no producer".to_owned());
        }
        states.insert(id.to_owned(), state);
    }
    let (e2, id2, asset2, b2) = (e.clone(), id.to_owned(), asset_id.to_owned(), base.clone());
    std::thread::spawn(move || run_producer(&e2, &ctx, &id2, &asset2, 0.0, &b2));
    if stop_if_released(e, id) {
        return Err(released(id));
    }
    eprintln!("[vseg] base producer started id={id} assetID={asset_id}");
    Ok(base)
}

fn unix_nanos() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

/// `extractVideoCodec`: the first codec of a comma-separated HLS CODECS string.
pub fn extract_video_codec(codecs: &str) -> String {
    codecs.split(',').next().unwrap_or("").trim().to_owned()
}

/// Writes to the session's file and its index, the sink both producers share.
struct Tee<'a>(&'a VsegSession);

impl Write for Tee<'_> {
    fn write(&mut self, p: &[u8]) -> std::io::Result<usize> {
        let n = self.0.spw.write(p)?;
        self.0.idx.write(&p[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `runVsegProducer`: streams decrypted video through FFmpeg and indexes fragments. `start_sec == 0` streams from the
/// beginning (committed to the disk cache on success); `start_sec > 0` streams from the nearest HLS segment boundary.
fn run_producer(e: &Arc<Engine>, ctx: &Context, id: &str, asset_id: &str, start_sec: f64, vs: &Arc<VsegSession>) {
    let _ = asset_id;
    let Some(pm) = e.pm.clone() else {
        finish_with_err(id, vs, "no playback manager".into());
        return;
    };
    // H.264 (avc1/avc3): stream-copy, with no encode latency. HEVC and unknown: transcode to H.264 baseline with -bf 0 (Chrome
    // on Linux has no HEVC MSE decoder without a patched Electron build).
    let mut v_args: Option<Vec<&str>> = None;
    if let Some(sess) = pm.get_session(id) {
        let c = extract_video_codec(&sess.capabilities.video_codec);
        if c.starts_with("avc1") || c.starts_with("avc3") {
            v_args = Some(vec!["-c:v", "copy"]);
        }
    }
    let v_args = v_args.unwrap_or_else(|| vec!["-c:v", "libx264", "-preset", "fast", "-crf", "23", "-bf", "0"]);
    let mut cmd = bad_apple_appdir::command("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-i", "pipe:0", "-map", "0:v:0"])
        .args(v_args)
        .args([
            "-movflags",
            "frag_keyframe+empty_moov+default_base_moof",
            "-f",
            "mp4",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            finish_with_err(id, vs, format!("ffmpeg start: {err}"));
            return;
        }
    };
    let (Some(mut ff_in), Some(mut ff_out)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        finish_with_err(id, vs, "ffmpeg stdio".into());
        return;
    };
    let child = Arc::new(Mutex::new(child));

    // Kills FFmpeg when the context ends, which ends both pipes and so the feeder.
    let finished = Arc::new(AtomicBool::new(false));
    {
        let (ctx, child, finished) = (ctx.clone(), child.clone(), finished.clone());
        std::thread::spawn(move || {
            while !finished.load(Ordering::SeqCst) {
                if ctx.err().is_some() {
                    let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
    }

    // Feed the video stream to FFmpeg's stdin. A seek producer uses stream_from so the HLS pipeline starts at the segment
    // nearest start_sec instead of downloading from segment 0.
    let feeder = {
        let (ctx, id, pm) = (ctx.clone(), id.to_owned(), pm.clone());
        std::thread::spawn(move || {
            let r = if start_sec > 0.0 {
                pm.stream_from(&ctx, &id, StreamKind::Video, start_sec, &mut ff_in)
                    .map(|_| ())
            } else {
                pm.stream(&ctx, &id, StreamKind::Video, &mut ff_in)
            };
            drop(ff_in);
            r
        })
    };

    // Copy FFmpeg's stdout to the indexer and the growing file together.
    let mut copy_err: Option<String> = None;
    let mut buf = vec![0u8; 64 << 10];
    loop {
        match ff_out.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Err(err) = Tee(vs).write_all(&buf[..n]) {
                    copy_err = Some(err.to_string());
                    break;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => {
                copy_err = Some(err.to_string());
                break;
            }
        }
    }
    drop(ff_out);
    let wait_err = loop {
        let st = child.lock().unwrap_or_else(|e| e.into_inner()).try_wait();
        match st {
            Ok(Some(s)) if s.success() => break None,
            Ok(Some(s)) => break Some(exit_text(s)),
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(err) => break Some(err.to_string()),
        }
    };
    finished.store(true, Ordering::SeqCst);

    let total = vs.spw.written();
    // Finalize the last fragment before marking done (finalize, then done, then commit or discard).
    vs.idx.finalize(total);

    let cancelled = ctx.err().is_some();
    let mut producer_err = if let Some(err) = copy_err.filter(|_| !cancelled) {
        Some(format!("copy ffmpeg output: {err}"))
    } else {
        wait_err.filter(|_| !cancelled).map(|err| format!("ffmpeg: {err}"))
    };
    // FFmpeg can fail while the source is stalled: say so before waiting for the feeder.
    if producer_err.is_some() {
        vs.finish(producer_err.clone());
    }
    let fed = feeder.join();
    // A source that failed part-way ends FFmpeg's input cleanly: the file is short and must not be cached as whole.
    if producer_err.is_none() && !cancelled {
        producer_err = match fed {
            Ok(Ok(())) => None,
            Ok(Err(err)) => Some(format!("video stream: {err}")),
            Err(_) => Some("video stream: the feeder panicked".into()),
        };
    }
    vs.finish(producer_err.clone());
    if let Some(err) = producer_err {
        eprintln!("[vseg] producer error id={id}: {err}");
        vs.spw.discard();
    } else if vs.ephemeral || cancelled {
        // Ephemeral (collision fallback) or cancelled mid-stream: discard incomplete data.
        eprintln!(
            "[vseg] seek producer discarded id={id} startSec={start_sec:.3} written={total} (ephemeral={} cancelled={cancelled})",
            vs.ephemeral
        );
        vs.spw.discard();
    } else if start_sec > 0.0 {
        // A seek producer that ran to completion: commit for backward-seek reuse.
        eprintln!(
            "[vseg] seek producer done id={id} startSec={start_sec:.3} written={total} frags={} (cached)",
            vs.idx.frag_count()
        );
        let _ = vs.spw.commit();
    } else {
        eprintln!(
            "[vseg] base producer done id={id} written={total} frags={}",
            vs.idx.frag_count()
        );
        let _ = vs.spw.commit();
    }
}

fn exit_text(s: std::process::ExitStatus) -> String {
    match s.code() {
        Some(c) => format!("exit status {c}"),
        None => "signal: killed".into(),
    }
}

fn finish_with_err(id: &str, vs: &VsegSession, err: String) {
    eprintln!("[vseg] producer setup error id={id}: {err}");
    vs.finish(Some(err));
    vs.spw.discard();
}

/// `stopVsegSession`: cancels all vseg producers (base and active) for the session.
pub fn stop_session(e: &Arc<Engine>, id: &str) {
    let state = e.vseg_states.lock().unwrap_or_else(|x| x.into_inner()).remove(id);
    if let Some(state) = state {
        let (base, active) = {
            let g = state.lock();
            (g.base.clone(), g.active.clone())
        };
        if let Some(b) = &base {
            b.cancel();
        }
        if let Some(a) = &active
            && !base.as_ref().is_some_and(|b| Arc::ptr_eq(a, b))
        {
            a.cancel();
        }
        eprintln!("[vseg] cancelled producers id={id}");
    }
}

/// Cancels the vseg producers without releasing the playback session itself. Called by the page's MV cleanup path when the UI
/// exits before the full-session DELETE fires.
fn stop(e: &Arc<Engine>, r: &Request) -> Response {
    stop_session(e, r.param("id"));
    Response::new(204)
}

/// `setActiveVsegSession`: replaces the active producer. The previous one is cancelled when it was a seek producer; base
/// always keeps running.
fn set_active(e: &Arc<Engine>, id: &str, seek: &Arc<VsegSession>) {
    let state = {
        let mut states = e.vseg_states.lock().unwrap_or_else(|x| x.into_inner());
        // With no state, leave `active` unset: seeding it with `seek` made the swap below cancel the session it was
        // installing.
        states.entry(id.to_owned()).or_default().clone()
    };
    let (old, base) = {
        let mut g = state.lock();
        let old = g.active.replace(seek.clone());
        (old, g.base.clone())
    };
    if let Some(old) = old
        && !base.as_ref().is_some_and(|b| Arc::ptr_eq(&old, b))
    {
        old.cancel();
    }
}

/// `loadCachedSeek`: loads a committed seek-cache entry and rebuilds its fragment index by replaying the fMP4 bytes. The
/// session comes back done, ready to serve segments without an FFmpeg process.
fn load_cached_seek(e: &Engine, asset_id: &str, qualifier: &str) -> Result<Arc<VsegSession>, String> {
    let dc = e.disk_cache.as_ref().ok_or("no disk cache")?;
    let spw = dc
        .new_from_committed(asset_id, qualifier)
        .map_err(|err| format!("open committed seek: {err}"))?;
    let file_size = spw.written();
    let Some(mut f) = dc.get(asset_id, qualifier) else {
        spw.release();
        return Err("cache miss after path check".into());
    };
    let idx = MvLiveIndex::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                idx.write(&buf[..n]);
            }
            Err(err) => {
                spw.release();
                return Err(format!("index rebuild: {err}"));
            }
        }
    }
    idx.finalize(file_size);
    if idx.frag_count() == 0 {
        spw.release();
        return Err("no fragments in cached seek file".into());
    }
    let rel = spw.clone();
    let once = std::sync::Once::new();
    Ok(Arc::new(VsegSession {
        spw,
        idx,
        // Release the file descriptor when the session is stopped.
        cancel_fn: Box::new(move || once.call_once(|| rel.release())),
        ephemeral: false,
        direct: false,
        fin: RwLock::new(Fin { done: true, err: None }),
    }))
}

/// `startVsegSessionFrom`: starts a new seek producer without cancelling base. Returns the actual HLS-segment-aligned start.
fn start_session_from(e: &Arc<Engine>, id: &str, asset_id: &str, start_sec: f64) -> Result<f64, String> {
    let pm = e.pm.clone().ok_or("no playback manager")?;
    let dc = e.disk_cache.clone().ok_or("no disk cache")?;
    // Resolve the actual segment-granular start time without I/O.
    let actual = pm
        .get_seek_start(id, StreamKind::Video, start_sec)
        .ok_or_else(|| format!("session {id} has no seekable video stream"))?;
    // A deterministic qualifier: the same HLS-boundary position always maps to the same cache file, so completed seek
    // producers can be reused for backward seeks.
    let mut qualifier = format!("mv-vseg-seek-{actual:.3}");
    // Fast path: a previous seek to this exact HLS boundary is already on disk.
    if dc.path(asset_id, &qualifier).is_some()
        && let Ok(seek) = load_cached_seek(e, asset_id, &qualifier)
    {
        set_active(e, id, &seek);
        eprintln!(
            "[vseg] seek cache hit id={id} actual={actual:.3} frags={}",
            seek.idx.frag_count()
        );
        return Ok(actual);
    }
    let mut ephemeral = false;
    let spw = match dc
        .begin_streaming_put(asset_id, &qualifier)
        .map_err(|err| format!("begin streaming put: {err}"))?
    {
        Some(s) => s,
        None => {
            // Another thread is already writing this key: a unique ephemeral qualifier keeps this seek from colliding.
            ephemeral = true;
            qualifier = format!("mv-vseg-seek-eph-{}", unix_nanos());
            match dc.begin_streaming_put(asset_id, &qualifier) {
                Ok(Some(s)) => s,
                other => {
                    let why = other.err().map_or_else(|| "<nil>".to_owned(), |x| x.to_string());
                    return Err(format!("vseg seek put fallback assetID={asset_id}: {why}"));
                }
            }
        }
    };
    let (ctx, cancel) = e.shutdown_ctx.with_cancel();
    let ctx = with_seek_priority(&ctx);
    let seek = Arc::new(VsegSession {
        spw: spw.clone(),
        idx: MvLiveIndex::new(),
        cancel_fn: pinned_cancel(&spw, cancel),
        ephemeral,
        direct: false,
        fin: RwLock::default(),
    });
    set_active(e, id, &seek);
    hold_background_until_playable(&ctx, &seek);
    // The original start_sec, not `actual`: stream_from steps back one segment for overlap itself, so passing `actual` would
    // step back twice.
    let (e2, id2, asset2, s2) = (e.clone(), id.to_owned(), asset_id.to_owned(), seek.clone());
    std::thread::spawn(move || run_producer(&e2, &ctx, &id2, &asset2, start_sec, &s2));
    if stop_if_released(e, id) {
        return Err(released(id));
    }
    eprintln!("[vseg] seek producer started id={id} startSec={start_sec:.3} actual={actual:.3} ephemeral={ephemeral}");
    Ok(actual)
}

/// `directSeekEnabled`: whether fragment-level seeks may be used for this request. `ADAM_MV_DIRECT_SEEK=0` disables them
/// globally; `?direct=0` disables one request (the player sets it after its own validation of the direct output failed).
fn direct_seek_enabled(r: &Request) -> bool {
    direct_seek_enabled_with(r, std::env::var("ADAM_MV_DIRECT_SEEK").ok().as_deref())
}

/// [`direct_seek_enabled`] over the value of `ADAM_MV_DIRECT_SEEK`.
fn direct_seek_enabled_with(r: &Request, env: Option<&str>) -> bool {
    env != Some("0") && r.query("direct") != "0"
}

/// `installReleaseHook`: frees a session's server-side resources however the session ends. `DELETE /playback/{id}` does this
/// itself; a session that simply expires, or whose client vanished, would otherwise leave its producers running and its cache
/// file pinned.
pub fn install_release_hook(e: &Arc<Engine>) {
    let Some(pm) = &e.pm else { return };
    let w = Arc::downgrade(e);
    pm.set_release_hook(move |id| {
        if let Some(e) = w.upgrade() {
            stop_session(&e, id);
        }
    });
}

/// `vsegCodecIsCopyable`: the stream's video can be handed to the browser as is. The FFmpeg path stream-copies H.264 and
/// transcodes anything else, and the direct path never transcodes.
fn codec_is_copyable(codecs: &str) -> bool {
    let c = extract_video_codec(codecs);
    c.starts_with("avc1") || c.starts_with("avc3")
}

/// Mapping the segment: a few small range reads.
const DIRECT_PLAN_TIMEOUT: Duration = Duration::from_secs(6);
/// From plan to the first complete fragment.
const DIRECT_FIRST_TIMEOUT: Duration = Duration::from_secs(8);

/// Why a fragment-level seek did not start.
enum DirectError {
    /// A newer seek, a stop or shutdown cancelled it: starting an FFmpeg producer for it would undo that.
    Superseded,
    /// It cannot be done this way: fall back to the FFmpeg producer.
    Failed(String),
}

/// `startVsegSessionDirect`: starts a fragment-level seek session and returns once its first fragment is indexed, so the caller
/// can still fall back to the FFmpeg producer if anything fails before that.
fn start_session_direct(e: &Arc<Engine>, id: &str, asset_id: &str, start_sec: f64) -> Result<DirectInfo, DirectError> {
    use DirectError::{Failed, Superseded};
    let pm = e.pm.clone().ok_or_else(|| Failed("no playback manager".into()))?;
    let dc = e.disk_cache.clone().ok_or_else(|| Failed("no disk cache".into()))?;
    let (plan_ctx, _plan_cancel) = with_seek_priority(&e.shutdown_ctx).with_timeout(DIRECT_PLAN_TIMEOUT);
    let (src, info) = pm
        .prepare_direct_seek(&plan_ctx, id, StreamKind::Video, start_sec)
        .map_err(|err| Failed(err.to_string()))?;
    let spw = match dc.begin_streaming_put(asset_id, &format!("mv-vseg-direct-{}", unix_nanos())) {
        Ok(Some(s)) => s,
        Ok(None) => return Err(Failed("direct streaming put: <nil>".into())),
        Err(err) => return Err(Failed(format!("direct streaming put: {err}"))),
    };
    let (ctx, cancel) = with_seek_priority(&e.shutdown_ctx).with_cancel();
    let vs = Arc::new(VsegSession {
        spw: spw.clone(),
        idx: MvLiveIndex::new(),
        cancel_fn: pinned_cancel(&spw, cancel),
        ephemeral: true,
        direct: true,
        fin: RwLock::default(),
    });
    set_active(e, id, &vs);
    hold_background_until_playable(&ctx, &vs);
    {
        let (e2, id2, vs2, ctx2) = (e.clone(), id.to_owned(), vs.clone(), ctx.clone());
        std::thread::spawn(move || run_direct_producer(&e2, &ctx2, &id2, src, &vs2));
    }
    if stop_if_released(e, id) {
        return Err(Superseded);
    }
    let deadline = Instant::now() + DIRECT_FIRST_TIMEOUT;
    loop {
        if vs.idx.frag_off_by_index(0).is_some() && vs.idx.init_size().is_some_and(|n| n > 0) {
            return Ok(info);
        }
        let (done, perr) = vs.state();
        // Before `done`: a cancelled producer finishes too, and must not look like one that failed.
        if ctx.err().is_some() {
            return Err(Superseded);
        }
        if done {
            vs.cancel();
            return Err(Failed(
                perr.unwrap_or_else(|| "direct stream ended before its first fragment".into()),
            ));
        }
        if Instant::now() >= deadline {
            vs.cancel();
            return Err(Failed("timed out waiting for the first direct fragment".into()));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// `runVsegDirectProducer`: feeds `src` through the session's decrypt stage straight into the session's file and index, the
/// same sink the FFmpeg producer writes to, so the init, segment and manifest handlers serve it unchanged.
fn run_direct_producer(e: &Arc<Engine>, ctx: &Context, id: &str, src: Arc<dyn Source>, vs: &Arc<VsegSession>) {
    let res = match &e.pm {
        Some(pm) => pm.stream_source(ctx, id, StreamKind::Video, src, &mut Tee(vs)),
        None => Err(anyhow::anyhow!("no playback manager")),
    };
    vs.idx.finalize(vs.spw.written());
    let cancelled = ctx.err().is_some();
    let producer_err = res
        .err()
        .filter(|_| !cancelled)
        .map(|err| format!("direct stream: {err}"));
    vs.finish(producer_err.clone());
    match producer_err {
        Some(err) => eprintln!("[vseg] direct producer error id={id}: {err}"),
        None => eprintln!(
            "[vseg] direct producer done id={id} written={} frags={} cancelled={cancelled}",
            vs.spw.written(),
            vs.idx.frag_count()
        ),
    }
    vs.spw.discard(); // direct sessions are never cached
}

/// The longest the from-0 download waits for a seek producer to get playable.
const SEEK_HOLD_MAX: Duration = Duration::from_secs(12);
/// Fragments produced before the from-0 download may resume.
const SEEK_HOLD_FRAGMENTS: usize = 4;

/// `holdBackgroundUntilPlayable`: parks the from-0 producer's downloads until the seek producer has produced enough fragments
/// to start playing, finished, or been cancelled.
fn hold_background_until_playable(ctx: &Context, seek: &Arc<VsegSession>) {
    let release = hold_background(SEEK_HOLD_MAX);
    let (ctx, seek) = (ctx.clone(), seek.clone());
    std::thread::spawn(move || {
        loop {
            if ctx.err().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            if seek.state().0 || seek.idx.frag_count() >= SEEK_HOLD_FRAGMENTS {
                break;
            }
        }
        release.release();
    });
}

/// `waitForGrowth`: blocks until the writer has passed `from` or finished, or until the client goes away, whichever comes
/// first. An error is the context's, or a writer failure other than a clean end.
fn wait_for_growth(ctx: &Context, spw: &Arc<StreamingPutWriter>, from: i64) -> Result<(), String> {
    let mut wake = spw.new_reader_at(from);
    let done = Arc::new(AtomicBool::new(false));
    let handle = wake.abort_handle();
    {
        let (ctx, done) = (ctx.clone(), done.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                if ctx.err().is_some() {
                    handle.abort();
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
    }
    let mut b = [0u8; 1];
    let res = wake.read(&mut b);
    done.store(true, Ordering::SeqCst);
    wake.close();
    if let Some(err) = ctx.err() {
        return Err(err.to_string());
    }
    match res {
        Err(err) => Err(err.to_string()),
        Ok(_) => Ok(()),
    }
}

/// `sess.Capabilities.Video` check shared by the handlers: the session, or the response to send.
#[allow(clippy::result_large_err)]
fn video_session(e: &Engine, r: &Request) -> Result<Arc<bad_apple_playback::Session>, Response> {
    let Some(sess) = e.pm.as_ref().and_then(|pm| pm.get_session(r.param("id"))) else {
        return Err(Response::error(404, "session not found or expired"));
    };
    if !sess.capabilities.video {
        return Err(Response::error(404, "no video stream in this session"));
    }
    Ok(sess)
}

macro_rules! tri {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
}

/// Serves the ftyp+moov init segment. Blocks until the first moof has been parsed (init size known) or the stream ends.
fn init(e: &Arc<Engine>, r: &Request) -> Response {
    let sess = tri!(video_session(e, r));
    let id = r.param("id");
    let vs = match ensure_session(e, id, &sess.asset_id) {
        Ok(v) => v,
        Err(err) => {
            eprintln!("[vseg/init] ensureVsegSession error id={id}: {err}");
            return Response::error(500, "could not start vseg producer");
        }
    };
    eprintln!("[vseg/init] id={id}");
    loop {
        if let Some(size) = vs.idx.init_size().filter(|n| *n > 0) {
            let mut out = Vec::with_capacity(size as usize);
            let mut rd = vs.spw.new_reader_at(0);
            let ok = (&mut rd).take(size as u64).read_to_end(&mut out).is_ok();
            rd.close();
            return if ok {
                Response::new(200)
                    .header("Content-Type", "video/mp4")
                    .header("Content-Length", &size.to_string())
                    .body(Body::Bytes(out))
            } else {
                Response::error(500, "read error waiting for init segment")
            };
        }
        let (done, err) = vs.state();
        if done {
            return if err.is_some() {
                Response::error(500, "vseg producer failed")
            } else {
                Response::error(404, "vseg stream ended without init segment")
            };
        }
        if wait_for_growth(&r.ctx, &vs.spw, vs.spw.written()).is_err() {
            return if r.ctx.err().is_none() {
                Response::error(500, "read error waiting for init segment")
            } else {
                Response::new(200)
            };
        }
    }
}

/// `parseSeekSeconds`: a non-negative, finite seek time. A float parse alone accepts "NaN" and "Inf", and NaN slips past a
/// "< 0" check.
pub fn parse_seek_seconds(s: &str) -> Option<f64> {
    let v: f64 = s.parse().ok()?;
    (v.is_finite() && v >= 0.0).then_some(v)
}

/// Do not stream into the next moof when the producer bursts ahead of the indexer: long GOPs produce moofs of several KiB, so
/// 64 KiB leaves ample room.
const SAFE_STREAM_MARGIN: i64 = 64 << 10;

/// Serves fragment N. Blocks until the fragment is indexed, then streams it as it is written.
fn seg(e: &Arc<Engine>, r: &Request) -> Response {
    let sess = tri!(video_session(e, r));
    let id = r.param("id").to_owned();
    let n = match r.param("n").parse::<i64>() {
        Ok(n) if n >= 0 => n,
        _ => return Response::error(400, "invalid segment index"),
    };
    let vs = match ensure_session(e, &id, &sess.asset_id) {
        Ok(v) => v,
        Err(err) => {
            eprintln!("[vseg/seg] ensureVsegSession error id={id}: {err}");
            return Response::error(500, "could not start vseg producer");
        }
    };
    eprintln!("[vseg/seg] id={id} n={n}");

    // Phase 1: wait until fragment n is indexed (its offset known). That happens as soon as FFmpeg writes the moof header for
    // fragment n, well before the mdat payload is written.
    let frag_off = loop {
        if let Some(off) = vs.idx.frag_off_by_index(n) {
            break off;
        }
        let (done, err) = vs.state();
        if done {
            if err.is_some() {
                return Response::error(500, "vseg producer failed");
            }
            if n as usize >= vs.idx.frag_count() {
                return Response::error(404, "404 page not found");
            }
        }
        if wait_for_growth(&r.ctx, &vs.spw, vs.spw.written()).is_err() {
            return if r.ctx.err().is_none() {
                Response::error(500, "read error waiting for segment")
            } else {
                Response::new(200)
            };
        }
    };

    // Phase 2: stream the response. Content-Length is omitted: chunked transfer lets the browser start decoding fragment bytes
    // as they arrive rather than buffering the whole fragment first.
    let ctx = r.ctx.clone();
    let body = pipe_body(move |w| stream_fragment(&ctx, &vs, &id, n, frag_off, w));
    Response::new(200).header("Content-Type", "video/mp4").body(body)
}

fn stream_fragment(
    ctx: &Context,
    vs: &Arc<VsegSession>,
    id: &str,
    n: i64,
    frag_off: i64,
    w: &mut dyn Write,
) -> Result<(), String> {
    let mut rd = vs.spw.new_reader_at(frag_off);
    let res = stream_fragment_inner(ctx, vs, id, n, frag_off, &mut rd, w);
    rd.close();
    res
}

fn stream_fragment_inner(
    ctx: &Context,
    vs: &Arc<VsegSession>,
    id: &str,
    n: i64,
    frag_off: i64,
    rd: &mut bad_apple_diskcache::StreamingReader,
    w: &mut dyn Write,
) -> Result<(), String> {
    let mut sent: i64 = 0;
    let mut buf = vec![0u8; 32 << 10];
    loop {
        if ctx.err().is_some() {
            return Ok(()); // the client is gone: stop copying a fragment nobody will receive
        }
        // Read the frontier BEFORE the limit. If the limit is unknown at this point, any moof inside the bytes about to be
        // sent would already have been indexed (the frontier is capped at what the indexer has parsed).
        let mut frontier = vs.spw.written();
        let mut indexer_behind = false;
        let parsed = vs.idx.parsed_bytes();
        if parsed < frontier {
            frontier = parsed;
            indexer_behind = true;
        }

        // Exact end known: send the remainder and return.
        if let Some(limit) = vs.idx.frag_limit_by_index(n) {
            let remaining = (limit - frag_off) - sent;
            if remaining > 0 {
                let mut copied = 0i64;
                while copied < remaining {
                    let want = (remaining - copied).min(buf.len() as i64) as usize;
                    match rd.read(&mut buf[..want]) {
                        Ok(0) | Err(_) => {
                            // A short body would be appended as a truncated fragment: abort the response so the client sees
                            // a failed fetch.
                            if ctx.err().is_none() {
                                eprintln!(
                                    "[vseg/seg] id={id} n={n} short read: {}/{remaining} bytes",
                                    copied + sent
                                );
                            }
                            return Err("short fragment read".into());
                        }
                        Ok(k) => {
                            if w.write_all(&buf[..k]).is_err() {
                                return Ok(());
                            }
                            copied += k as i64;
                        }
                    }
                }
            }
            return Ok(());
        }

        // End not yet known: send bytes up to (frontier - margin).
        let safe = (frontier - frag_off) - sent - SAFE_STREAM_MARGIN;
        if safe > 0 {
            let to_read = (safe as usize).min(buf.len());
            if let Ok(k) = rd.read(&mut buf[..to_read])
                && k > 0
            {
                if w.write_all(&buf[..k]).is_err() {
                    return Ok(());
                }
                sent += k as i64;
            }
            continue; // re-check the limit before blocking
        }

        // Nothing safe to send yet: block until more bytes arrive or the producer finishes.
        let (done, err) = vs.state();
        if done {
            if err.is_some() {
                return Ok(());
            }
            // Finalize has been called; the end should now be set.
            if let Some(end) = vs.idx.frag_end_by_index(n) {
                let remaining = (end - frag_off) - sent;
                let mut left = remaining.max(0);
                while left > 0 {
                    let want = left.min(buf.len() as i64) as usize;
                    match rd.read(&mut buf[..want]) {
                        Ok(0) | Err(_) => break,
                        Ok(k) => {
                            if w.write_all(&buf[..k]).is_err() {
                                return Ok(());
                            }
                            left -= k as i64;
                        }
                    }
                }
            }
            return Ok(());
        }

        // The indexer is still catching up with bytes that are already written: parsing them can reveal this fragment's end
        // without any new write, so poll briefly instead of waiting for growth.
        if indexer_behind {
            if ctx.err().is_some() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        let _ = wait_for_growth(ctx, &vs.spw, vs.spw.written());
        if ctx.err().is_some() {
            return Ok(());
        }
    }
}

#[derive(Serialize)]
struct FragJson {
    #[serde(serialize_with = "ser_go_f64")]
    t: f64,
    n: usize,
}

fn ser_go_f64<S: serde::Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        s.serialize_i64(*v as i64)
    } else {
        s.serialize_f64(*v)
    }
}

fn frags_json(v: Option<Vec<VsegFragTiming>>) -> Vec<FragJson> {
    v.unwrap_or_default()
        .into_iter()
        .map(|f| FragJson { t: f.t, n: f.n })
        .collect()
}

/// A non-blocking JSON snapshot of the current fragment index. `frags: []` is valid while the producer is starting: the
/// frontend must not treat it as EOF; `done: true` is the end.
fn manifest(e: &Arc<Engine>, r: &Request) -> Response {
    let sess = tri!(video_session(e, r));
    let codecs = extract_video_codec(&sess.capabilities.video_codec);
    let Some(vs) = state_for(e, r.param("id")).and_then(|s| s.active()) else {
        // Producer not yet started: an empty but valid manifest.
        return Response::json(
            200,
            &json!({"codecs": codecs, "timescale": 0u64, "frags": Vec::<FragJson>::new(), "done": false, "err": false}),
        );
    };
    let (done, err) = vs.state();
    Response::json(
        200,
        &json!({
            "codecs": codecs,
            "timescale": vs.idx.timescale(),
            "frags": frags_json(vs.idx.all_frag_timings()),
            "done": done,
            "err": err.is_some(),
        }),
    )
}

/// Whether `vs` has genuinely produced past `t_sec`: a later fragment is indexed, or the producer finished. A last-fragment
/// check alone would return the last available fragment when `t_sec` is far beyond it, sending the frontend to the wrong
/// position.
fn produced_past(vs: &VsegSession, t_sec: f64) -> bool {
    // A producer that failed stopped wherever it broke: that says nothing about `t_sec`.
    matches!(vs.state(), (true, None))
        || vs
            .idx
            .all_frag_timings()
            .unwrap_or_default()
            .iter()
            .any(|ft| ft.t > t_sec)
}

/// Handles a seek request. When base has already indexed the target position the active producer is switched to base at once
/// (no new process); otherwise a seek producer starts from the nearest HLS segment boundary without cancelling base. Returns
/// `{"n": fragIndex, "t": actualStart}` immediately; the frontend drains its SourceBuffer and restarts the fetch loop.
fn seek(e: &Arc<Engine>, r: &Request) -> Response {
    let sess = tri!(video_session(e, r));
    let id = r.param("id");
    let Some(t_sec) = parse_seek_seconds(&r.query("t")) else {
        return Response::error(400, "invalid t parameter");
    };
    eprintln!("[vseg/seek] id={id} t={t_sec:.3}");

    // Fast path: base has encoded past t_sec, so a fragment covering it is on disk.
    if let Some(state) = state_for(e, id)
        && let Some(base) = state.base()
        && let Some((frag_n, frag)) = base.idx.frag_index_for_time(t_sec, base.spw.written())
        && produced_past(&base, t_sec)
    {
        // Switch active to base; cancel any running seek producer.
        let old = state.lock().active.replace(base.clone());
        if let Some(old) = old
            && !Arc::ptr_eq(&old, &base)
        {
            old.cancel();
        }
        eprintln!(
            "[vseg/seek] instant from base id={id} tSec={t_sec:.3} fragN={frag_n} fragT={:.3}",
            frag.t
        );
        return Response::json(
            200,
            &json!({"n": frag_n, "t": go_num(frag.t), "reinit": state.mark_init_kind(false)}),
        );
    }

    // Active-seek fast path: a seek producer whose indexed range covers t_sec is reused directly. Direct sessions are never
    // reused: their timeline is raw and their init differs, and starting a new one is cheap.
    if let Some(state) = state_for(e, id) {
        let (active, base) = {
            let g = state.lock();
            (g.active.clone(), g.base.clone())
        };
        if let Some(active) = active
            && !base.as_ref().is_some_and(|b| Arc::ptr_eq(b, &active))
            && !active.direct
            && let Some((frag_n, frag)) = active.idx.frag_index_for_time(t_sec, active.spw.written())
            && produced_past(&active, t_sec)
        {
            eprintln!(
                "[vseg/seek] instant from active seek id={id} tSec={t_sec:.3} fragN={frag_n} fragT={:.3}",
                frag.t
            );
            return Response::json(
                200,
                &json!({"n": frag_n, "t": go_num(frag.t), "reinit": state.mark_init_kind(false)}),
            );
        }
    }

    // Fragment-level path: fetch and decrypt only the fragment holding t_sec and what follows, with no FFmpeg. Any failure
    // before the first fragment is ready falls through to the FFmpeg seek producer below.
    if direct_seek_enabled(r) && codec_is_copyable(&sess.capabilities.video_codec) {
        match start_session_direct(e, id, &sess.asset_id, t_sec) {
            Ok(info) => {
                let reinit = state_for(e, id).is_some_and(|st| st.mark_init_kind(true));
                eprintln!(
                    "[vseg/seek] direct id={id} t={t_sec:.3} startSec={:.3} tsOffset={:.3} reinit={reinit}",
                    info.start_sec, info.ts_offset
                );
                return Response::json(
                    200,
                    &json!({
                        "n": 0, "t": go_num(info.start_sec), "direct": true,
                        "tsOffset": go_num(info.ts_offset), "reinit": reinit,
                    }),
                );
            }
            Err(DirectError::Superseded) => return Response::error(409, "seek superseded"),
            Err(DirectError::Failed(err)) => {
                eprintln!("[vseg/seek] direct seek unavailable id={id} t={t_sec:.3}: {err} — falling back to FFmpeg");
            }
        }
    }

    // Slow path: base has not reached t_sec yet, so start a parallel seek producer.
    let actual = match start_session_from(e, id, &sess.asset_id, t_sec) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("[vseg/seek] startVsegSessionFrom error id={id}: {err}");
            return Response::error(500, "could not start vseg seek producer");
        }
    };
    // Return at once: the producer runs in the background, and the frontend restarts its fetch loop from seg/0.
    let reinit = state_for(e, id).is_some_and(|st| st.mark_init_kind(false));
    Response::json(200, &json!({"n": 0, "t": go_num(actual), "reinit": reinit}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, test_request};

    #[test]
    fn seek_times_must_be_finite_and_not_negative() {
        for (s, want) in [
            ("0", Some(0.0)),
            ("12.5", Some(12.5)),
            ("1e3", Some(1000.0)),
            ("-1", None),
            ("NaN", None),
            ("Inf", None),
            ("-Inf", None),
            ("", None),
            ("abc", None),
        ] {
            assert_eq!(parse_seek_seconds(s), want, "{s:?}");
        }
    }

    #[test]
    fn the_video_codec_is_the_first_of_the_codecs_string() {
        assert_eq!(extract_video_codec("avc1.64001f,mp4a.40.2"), "avc1.64001f");
        assert_eq!(extract_video_codec(" hvc1.2.4 "), "hvc1.2.4");
        assert_eq!(extract_video_codec(""), "");
        assert!(codec_is_copyable("avc3.4d401f,mp4a.40.2"));
        assert!(!codec_is_copyable("hvc1.2.4.L123.B0"));
    }

    #[test]
    fn the_init_kind_reports_only_a_flip() {
        let st = VsegState::default();
        assert!(!st.mark_init_kind(false));
        assert!(st.mark_init_kind(true));
        assert!(!st.mark_init_kind(true));
        assert!(st.mark_init_kind(false));
    }

    fn call(method: &str, path: &str) -> Response {
        // The routes need a disk cache (they answer 503 without one).
        let dir = tempfile::tempdir().expect("tempdir");
        let mut e = Engine::bare(20025);
        e.disk_cache = Some(bad_apple_diskcache::Cache::new(dir.path().join("cache")).expect("cache"));
        let e = Arc::new(e);
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        a.handle(test_request(method, path, "127.0.0.1:20025"))
    }

    #[test]
    fn unknown_sessions_are_404_and_a_stop_is_always_204() {
        for p in ["init", "manifest", "seek?t=1", "seg/0"] {
            let (path, _) = p.split_once('?').unwrap_or((p, ""));
            let r = call("GET", &format!("/api/v1/playback/s/vseg/{path}"));
            assert_eq!(
                (r.status, r.bytes()),
                (404, &b"session not found or expired\n"[..]),
                "{p}"
            );
        }
        assert_eq!(call("DELETE", "/api/v1/playback/s/vseg").status, 204);
    }

    #[test]
    fn stopping_a_session_removes_its_state() {
        let e = Arc::new(Engine::bare(20025));
        e.vseg_states
            .lock()
            .expect("lock")
            .insert("s".into(), Arc::new(VsegState::default()));
        stop_session(&e, "s");
        assert!(state_for(&e, "s").is_none());
        stop_session(&e, "s"); // again: nothing to do
    }

    #[test]
    fn waiting_for_growth_ends_with_the_client_and_wakes_on_new_bytes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dc = bad_apple_diskcache::Cache::new(dir.path()).expect("cache");
        let spw = dc.begin_streaming_put("mv", "vseg").expect("put").expect("writer");
        let (ctx, cancel) = Context::background().with_cancel();
        let (spw2, ctx2) = (spw.clone(), ctx.clone());
        let h = std::thread::spawn(move || wait_for_growth(&ctx2, &spw2, 0));
        std::thread::sleep(Duration::from_millis(20));
        cancel.cancel(); // client disconnect with no producer progress
        assert_eq!(h.join().expect("thread"), Err("context canceled".to_owned()));

        let spw3 = spw.clone();
        let h = std::thread::spawn(move || wait_for_growth(&Context::background(), &spw3, 0));
        std::thread::sleep(Duration::from_millis(20));
        spw.write(b"x").expect("write");
        assert_eq!(
            h.join().expect("thread"),
            Ok(()),
            "wait_for_growth did not wake on new bytes"
        );
        spw.discard();
    }

    /// A fragment request arriving after the producer committed must still read the bytes: without the pin the cache file is
    /// closed once the writer's own reference is dropped.
    #[test]
    fn a_pinned_cancel_keeps_the_file_readable_after_commit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dc = bad_apple_diskcache::Cache::new(dir.path()).expect("cache");
        let spw = dc
            .begin_streaming_put("asset", "mv-vseg")
            .expect("put")
            .expect("writer");
        let (_ctx, c) = Context::background().with_cancel();
        let pc = pinned_cancel(&spw, c);
        spw.write(b"0123456789").expect("write");
        spw.commit().expect("commit");
        let mut rd = spw.new_reader_at(2);
        let mut got = Vec::new();
        rd.read_to_end(&mut got).expect("read");
        rd.close();
        assert_eq!(got, b"23456789");
        pc();
        pc(); // idempotent: a second cancel must not drop another reference
    }

    // ── the handlers against producers seeded with output that is already on disk ──

    use crate::testutil::{
        DirectFixture, FakeVideoProvider, FakeVideoSource, Rig, body_of, direct_fixture, rig, song, wait_for,
    };
    use std::sync::atomic::AtomicI32;

    fn video_rig(fx: &DirectFixture, direct_ok: bool) -> (Rig, String) {
        let r = rig(FakeVideoProvider(Arc::new(FakeVideoSource {
            fx: fx.clone(),
            direct_ok,
        })));
        install_release_hook(&r.e);
        let id = r.open_video("mv-test").id.clone();
        (r, id)
    }

    /// Installs a producer whose output is already on disk, so the HTTP handlers can be exercised without starting FFmpeg.
    /// With `finish` set the producer counts as done (a clean end, or failed when `perr` is set).
    fn seed(
        r: &Rig,
        id: &str,
        asset: &str,
        fx: &DirectFixture,
        finish: bool,
        perr: Option<&str>,
    ) -> (Arc<VsegSession>, Arc<AtomicI32>) {
        let spw =
            r.e.disk_cache
                .as_ref()
                .expect("cache")
                .begin_streaming_put(asset, "mv-vseg")
                .expect("put")
                .expect("writer");
        let idx = MvLiveIndex::new();
        let put = |b: &[u8]| {
            spw.write(b).expect("write");
            idx.write(b);
        };
        put(&fx.init);
        for f in &fx.frags {
            put(f);
        }
        let cancelled = Arc::new(AtomicI32::new(0));
        let c2 = cancelled.clone();
        let vs = Arc::new(VsegSession {
            spw: spw.clone(),
            idx,
            cancel_fn: Box::new(move || {
                c2.fetch_add(1, Ordering::SeqCst);
            }),
            ephemeral: false,
            direct: false,
            fin: RwLock::default(),
        });
        if finish {
            vs.idx.finalize(spw.written());
            vs.finish(perr.map(str::to_owned));
        }
        let state = Arc::new(VsegState::default());
        {
            let mut g = state.lock();
            g.base = Some(vs.clone());
            g.active = Some(vs.clone());
        }
        r.e.vseg_states.lock().expect("lock").insert(id.to_owned(), state);
        (vs, cancelled)
    }

    fn vget(r: &Rig, id: &str, tail: &str) -> crate::app::Response {
        r.call("GET", &format!("/api/v1/playback/{id}{tail}"), "")
    }

    /// Without a disk cache the segmented-video routes answer 503, whatever the session.
    #[test]
    fn without_a_disk_cache_every_vseg_route_is_503() {
        let mut e = Engine::bare(20025);
        e.disk_cache = None;
        let e = Arc::new(e);
        let mut app = crate::app::App::new(e.port);
        crate::handlers::register_all(&e, &mut app.mux, None);
        let r = Rig {
            e,
            app,
            _dir: tempfile::tempdir().expect("tempdir"),
        };
        for tail in ["/vseg/init", "/vseg/seg/0", "/vseg/manifest", "/vseg/seek?t=1"] {
            assert_eq!(vget(&r, "any", tail).status, 503, "{tail}");
        }
        assert_eq!(r.call("DELETE", "/api/v1/playback/any/vseg", "").status, 503);
    }

    #[test]
    fn the_init_segment_is_served() {
        let fx = direct_fixture(3);
        let (r, id) = video_rig(&fx, false);
        seed(&r, &id, "mv-test", &fx, true, None);
        let resp = vget(&r, &id, "/vseg/init");
        assert_eq!((resp.status, resp.get("Content-Type")), (200, Some("video/mp4")));
        assert_eq!(body_of(resp), fx.init);
    }

    #[test]
    fn init_when_the_producer_failed_or_ended_empty() {
        let (r, id) = video_rig(&direct_fixture(1), false);
        let nothing = DirectFixture {
            init: Vec::new(),
            frags: Vec::new(),
        };
        let (vs, _) = seed(&r, &id, "mv-test", &nothing, false, None);
        {
            let mut f = vs.fin.write().expect("lock");
            f.done = true;
            f.err = Some("ffmpeg exited".into());
        }
        assert_eq!(vget(&r, &id, "/vseg/init").status, 500, "a failed producer");
        vs.fin.write().expect("lock").err = None;
        let resp = vget(&r, &id, "/vseg/init");
        assert_eq!(resp.status, 404, "a stream that ended with no init");
        assert!(String::from_utf8_lossy(resp.bytes()).contains("without init"));
    }

    #[test]
    fn init_stops_waiting_when_the_client_leaves() {
        let fx = direct_fixture(1);
        let (r, id) = video_rig(&fx, false);
        // Nothing written and never finishing: a session with an empty file.
        let spw =
            r.e.disk_cache
                .as_ref()
                .expect("cache")
                .begin_streaming_put("mv-test", "mv-vseg")
                .expect("put")
                .expect("writer");
        let vs = Arc::new(VsegSession {
            spw,
            idx: MvLiveIndex::new(),
            cancel_fn: Box::new(|| {}),
            ephemeral: false,
            direct: false,
            fin: RwLock::default(),
        });
        let state = Arc::new(VsegState::default());
        {
            let mut g = state.lock();
            g.base = Some(vs.clone());
            g.active = Some(vs);
        }
        r.e.vseg_states.lock().expect("lock").insert(id.clone(), state);
        let (ctx, cancel) = Context::background().with_cancel();
        let mut req = crate::app::test_request("GET", &format!("/api/v1/playback/{id}/vseg/init"), "127.0.0.1:20025");
        req.ctx = ctx;
        let app = Arc::new(r.app);
        let a2 = app.clone();
        let h = std::thread::spawn(move || a2.handle(req));
        std::thread::sleep(Duration::from_millis(50));
        cancel.cancel();
        let t0 = Instant::now();
        h.join().expect("thread");
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "the init handler kept waiting after its client went away"
        );
    }

    #[test]
    fn segments_are_served_by_index_and_bounds_are_checked() {
        let fx = direct_fixture(3);
        let (r, id) = video_rig(&fx, false);
        seed(&r, &id, "mv-test", &fx, true, None);
        for (i, frag) in fx.frags.iter().enumerate() {
            let resp = vget(&r, &id, &format!("/vseg/seg/{i}"));
            assert_eq!(resp.status, 200, "segment {i}");
            assert_eq!(&body_of(resp), frag, "segment {i}");
        }
        assert_eq!(vget(&r, &id, "/vseg/seg/3").status, 404, "past the last fragment");
        for bad in ["abc", "-1", "1.5"] {
            assert_eq!(vget(&r, &id, &format!("/vseg/seg/{bad}")).status, 400, "index {bad:?}");
        }
        assert_eq!(
            vget(&r, &id, "/vseg/seg/").status,
            404,
            "the route needs a segment number"
        );
    }

    #[test]
    fn the_segment_of_a_failed_producer_is_an_error() {
        let fx = direct_fixture(1);
        let (r, id) = video_rig(&fx, false);
        seed(
            &r,
            &id,
            "mv-test",
            &DirectFixture {
                init: Vec::new(),
                frags: Vec::new(),
            },
            true,
            Some("boom"),
        );
        assert_eq!(vget(&r, &id, "/vseg/seg/0").status, 500);
    }

    #[test]
    fn the_handlers_require_a_video_session() {
        let r = rig(song(""));
        let sess = r.open("audio-only");
        for tail in ["/vseg/init", "/vseg/seg/0", "/vseg/manifest", "/vseg/seek?t=1"] {
            let resp = vget(&r, &sess.id, tail);
            assert_eq!(resp.status, 404, "{tail}");
            assert!(
                String::from_utf8_lossy(resp.bytes()).contains("no video stream"),
                "{tail}"
            );
            assert_eq!(vget(&r, "nope", tail).status, 404, "{tail} on an unknown session");
        }
    }

    #[test]
    fn the_manifest() {
        let fx = direct_fixture(3);
        let (r, id) = video_rig(&fx, false);
        let m = |r: &Rig| -> serde_json::Value {
            serde_json::from_slice(vget(r, &id, "/vseg/manifest").bytes()).expect("json")
        };
        let empty = m(&r);
        assert_eq!(
            (empty["frags"].clone(), empty["done"].clone(), empty["err"].clone()),
            (serde_json::json!([]), false.into(), false.into())
        );
        let (vs, _) = seed(&r, &id, "mv-test", &fx, true, None);
        let out = m(&r);
        assert_eq!(out["frags"].as_array().map(Vec::len), Some(3));
        assert_eq!((out["done"].clone(), out["err"].clone()), (true.into(), false.into()));
        assert!(out["timescale"].as_u64().unwrap_or(0) > 0);
        vs.fin.write().expect("lock").err = Some("late failure".into());
        assert_eq!(m(&r)["err"], true, "a failed producer is reported as err:true");
    }

    #[test]
    fn seek_validation_and_an_instant_seek_from_base() {
        let fx = direct_fixture(4);
        let (r, id) = video_rig(&fx, false);
        for bad in ["", "abc", "-1", "NaN", "Inf", "-Inf"] {
            assert_eq!(vget(&r, &id, &format!("/vseg/seek?t={bad}")).status, 400, "t={bad:?}");
        }
        seed(&r, &id, "mv-test", &fx, true, None);
        let resp = vget(&r, &id, "/vseg/seek?t=0.5");
        assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(resp.bytes()));
        let v: serde_json::Value = serde_json::from_slice(resp.bytes()).expect("json");
        assert_eq!((v["n"].clone(), v["reinit"].clone()), (0.into(), false.into()), "{v}");
    }

    #[test]
    fn a_stop_cancels_the_producers_and_forgets_the_state() {
        let fx = direct_fixture(1);
        let (r, id) = video_rig(&fx, false);
        let (vs, cancelled) = seed(&r, &id, "mv-test", &fx, false, None);
        let c2 = cancelled.clone();
        let seek = Arc::new(VsegSession {
            spw: vs.spw.clone(),
            idx: MvLiveIndex::new(),
            cancel_fn: Box::new(move || {
                c2.fetch_add(10, Ordering::SeqCst);
            }),
            ephemeral: false,
            direct: false,
            fin: RwLock::default(),
        });
        state_for(&r.e, &id).expect("state").lock().active = Some(seek);
        assert_eq!(r.call("DELETE", &format!("/api/v1/playback/{id}/vseg"), "").status, 204);
        assert_eq!(
            cancelled.load(Ordering::SeqCst),
            11,
            "both the base (1) and the active seek (10) producer are cancelled"
        );
        assert!(state_for(&r.e, &id).is_none(), "the vseg state survived a stop");
        assert_eq!(
            r.call("DELETE", &format!("/api/v1/playback/{id}/vseg"), "").status,
            204,
            "stopping twice"
        );
    }

    #[test]
    fn setting_the_active_producer_replaces_only_seek_producers() {
        let fx = direct_fixture(1);
        let (r, id) = video_rig(&fx, false);
        let (_, base_cancelled) = seed(&r, &id, "mv-test", &fx, false, None);
        let counter = |n: &Arc<AtomicI32>| {
            let n = n.clone();
            Box::new(move || {
                n.fetch_add(1, Ordering::SeqCst);
            }) as Box<dyn Fn() + Send + Sync>
        };
        let spw =
            r.e.disk_cache
                .as_ref()
                .expect("cache")
                .begin_streaming_put("other", "q")
                .expect("put")
                .expect("writer");
        let make = |n: &Arc<AtomicI32>| {
            Arc::new(VsegSession {
                spw: spw.clone(),
                idx: MvLiveIndex::new(),
                cancel_fn: counter(n),
                ephemeral: false,
                direct: false,
                fin: RwLock::default(),
            })
        };
        let (c1, c2) = (Arc::new(AtomicI32::new(0)), Arc::new(AtomicI32::new(0)));
        let (first, second) = (make(&c1), make(&c2));
        set_active(&r.e, &id, &first);
        set_active(&r.e, &id, &second);
        assert_eq!(
            base_cancelled.load(Ordering::SeqCst),
            0,
            "replacing the active producer cancelled the base producer"
        );
        assert_eq!(
            (c1.load(Ordering::SeqCst), c2.load(Ordering::SeqCst)),
            (1, 0),
            "seek producers cancelled: first 1, second 0"
        );
        // A session with no state yet gets one, with the seek producer active and not cancelled.
        set_active(&r.e, "fresh", &second);
        assert_eq!(c2.load(Ordering::SeqCst), 0);
        assert!(
            state_for(&r.e, "fresh").is_some(),
            "installing the first producer lost it"
        );
        spw.discard();
    }

    #[test]
    fn a_setup_failure_marks_the_session_failed_and_discards_the_file() {
        let fx = direct_fixture(1);
        let (r, _) = video_rig(&fx, false);
        let dc = r.e.disk_cache.clone().expect("cache");
        let spw = dc
            .begin_streaming_put("finish-err", "mv-vseg")
            .expect("put")
            .expect("writer");
        let vs = Arc::new(VsegSession {
            spw,
            idx: MvLiveIndex::new(),
            cancel_fn: Box::new(|| {}),
            ephemeral: false,
            direct: false,
            fin: RwLock::default(),
        });
        finish_with_err("x", &vs, "ffmpeg start: not found".into());
        let (done, err) = vs.state();
        assert!(done && err.is_some(), "session not marked failed");
        assert!(
            dc.path("finish-err", "mv-vseg").is_none(),
            "a failed producer left a committed cache file"
        );
    }

    #[test]
    fn a_video_seek_on_a_session_with_no_video_stream_is_refused() {
        let r = rig(song(""));
        let sess = r.open("audio-only-seek");
        assert!(start_session_from(&r.e, &sess.id, &sess.asset_id, 5.0).is_err());
    }

    #[test]
    fn loading_a_missing_cached_seek_fails() {
        let fx = direct_fixture(1);
        let (r, _) = video_rig(&fx, false);
        assert!(load_cached_seek(&r.e, "never-cached", "mv-vseg-seek-1.000").is_err());
    }

    // ── fragment-level seeks ──

    #[test]
    fn a_direct_seek_serves_fragments_without_ffmpeg() {
        let fx = direct_fixture(6);
        let (r, id) = video_rig(&fx, true);
        let resp = vget(&r, &id, "/vseg/seek?t=2.4");
        assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(resp.bytes()));
        let v: serde_json::Value = serde_json::from_slice(resp.bytes()).expect("json");
        assert_eq!(
            (
                v["direct"].clone(),
                v["n"].clone(),
                v["t"].clone(),
                v["tsOffset"].clone(),
                v["reinit"].clone()
            ),
            (true.into(), 0.into(), 2.into(), (-10).into(), true.into()),
            "{v}"
        );
        assert_eq!(body_of(vget(&r, &id, "/vseg/init")), fx.init, "the decrypted init");
        for i in 0..4 {
            // fragments 2..5 of the fixture
            let got = vget(&r, &id, &format!("/vseg/seg/{i}"));
            assert_eq!(got.status, 200, "seg/{i}");
            assert_eq!(body_of(got), fx.frags[2 + i], "seg/{i}");
        }
        assert_eq!(
            vget(&r, &id, "/vseg/seg/4").status,
            404,
            "past the end is the player's end-of-stream signal"
        );
        // A second direct seek keeps the init kind: no re-append needed.
        let again: serde_json::Value = serde_json::from_slice(vget(&r, &id, "/vseg/seek?t=4.1").bytes()).expect("json");
        assert_eq!(
            (again["direct"].clone(), again["reinit"].clone(), again["t"].clone()),
            (true.into(), false.into(), 4.into()),
            "{again}"
        );
        assert_eq!(
            body_of(vget(&r, &id, "/vseg/seg/0")),
            fx.frags[4],
            "the second direct session starts at fragment 4"
        );
    }

    #[test]
    fn direct_seeks_can_be_disabled_by_request_or_environment() {
        let q = |t: &str| {
            let (p, qs) = t.split_once('?').unwrap_or((t, ""));
            let mut r = crate::app::test_request("GET", p, "h");
            r.raw_query = qs.to_owned();
            r
        };
        assert!(direct_seek_enabled_with(&q("/seek?t=1"), None), "on by default");
        assert!(
            !direct_seek_enabled_with(&q("/seek?t=1&direct=0"), None),
            "?direct=0 disables it for the request"
        );
        assert!(
            !direct_seek_enabled_with(&q("/seek?t=1"), Some("0")),
            "ADAM_MV_DIRECT_SEEK=0 disables it"
        );
        assert!(direct_seek_enabled_with(&q("/seek?t=1"), Some("1")));
    }

    #[test]
    fn a_failed_direct_plan_is_reported_so_the_handler_can_fall_back() {
        let fx = direct_fixture(3);
        let (r, id) = video_rig(&fx, false);
        assert!(start_session_direct(&r.e, &id, "mv-test", 1.0).is_err());
    }

    /// A session that goes away without a DELETE (expiry, reaper) must still stop its vseg producers: they otherwise run on,
    /// and pin the cache file, until the process exits.
    #[test]
    fn releasing_a_session_stops_its_vseg_producers() {
        let fx = direct_fixture(4);
        let (r, id) = video_rig(&fx, true);
        assert_eq!(vget(&r, &id, "/vseg/seek?t=1").status, 200);
        assert!(state_for(&r.e, &id).is_some(), "no vseg state after a seek");
        r.e.pm.as_ref().expect("pm").release(&id); // what the reaper does for an expired session
        assert!(state_for(&r.e, &id).is_none(), "vseg state survived the session");
    }

    #[test]
    fn a_producer_set_up_for_a_released_session_is_stopped() {
        let fx = direct_fixture(2);
        let (r, _) = video_rig(&fx, false);
        assert!(ensure_session(&r.e, "released", "mv-test").is_err());
        assert!(state_for(&r.e, "released").is_none(), "a producer outlived its session");
    }

    #[test]
    fn a_failed_producer_does_not_answer_a_seek_past_its_end() {
        let fx = direct_fixture(4);
        let (r, id) = video_rig(&fx, true);
        let (vs, _) = seed(&r, &id, "mv-test", &fx, true, Some("broke"));
        assert!(!produced_past(&vs, 100.0));
        assert!(produced_past(&vs, 0.5), "what it did index is still usable");
    }

    #[test]
    fn a_superseded_direct_seek_does_not_fall_back_to_ffmpeg() {
        let fx = direct_fixture(3);
        let (r, id) = video_rig(&fx, true);
        let e = r.e.clone();
        let id2 = id.clone();
        let h = std::thread::spawn(move || {
            r.call("GET", &format!("/api/v1/playback/{id2}/vseg/seek?t=1000"), "")
                .status
        });
        wait_for("the stalled seek", || state_for(&e, &id).is_some());
        stop_session(&e, &id);
        assert_eq!(h.join().expect("thread"), 409);
        assert!(
            state_for(&e, &id).is_none(),
            "the fallback brought the stopped state back"
        );
    }
}
