//! `manager.go`, `manager_queue.go` and `manager_progress.go`: the export manager's queue, job table and bookkeeping.
//!
//! The manager runs export jobs one at a time, highest priority first and FIFO among equal priorities. A single worker is
//! deliberate: the DRM wrapper is one process, and one active export keeps the bandwidth limiter's meaning simple (the
//! maximum background egress rate).

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_core::pq::Queue;
use bad_apple_playback::Manager as Playback;
use time::OffsetDateTime;

use crate::api::{AppleApi, ExportApi};
use crate::fs::{default_output_dir, normalize_output_dir, path_within, resolve_existing};
use crate::job::*;
use crate::tagger::{KeptArtwork, artwork_client};
use crate::throttle::{BwController, FgStatsFunc};
use crate::tools::{resolve_tool_executable, valid_tool_path};
use bad_apple_http::HttpGet;

/// How many finished jobs the manager remembers.
const MAX_FINISHED_JOBS: usize = 500;

/// The square pixel size requested from Apple's CDN when none is given.
pub const DEFAULT_ARTWORK_SIZE: i64 = 3000;

/// `EventSink`: receives export progress events; the server forwards them to SSE clients.
pub type EventSink = Arc<dyn Fn(ExportEvent) + Send + Sync>;

/// `AudioCache`: the slice of the playback disk cache that exports read from, so an export of a track playback already
/// fetched (or is fetching right now) does not download it twice. An implementation must only report a tail when a
/// playback download for that exact asset and qualifier is actually in progress, never merely because a session exists.
pub trait AudioCache: Send + Sync {
    /// The committed cache file for the track, if any.
    fn path(&self, asset_id: &str, qualifier: &str) -> Option<String>;
    /// A reader over an in-progress playback download. A read blocks until more bytes arrive, returns end of file once the
    /// producer commits and an error if it fails.
    fn tail_reader(&self, asset_id: &str, qualifier: &str) -> Option<Box<dyn Read + Send>>;
}

/// `MoreRoots`: consulted on every check for folders added after start-up (the one the user picked in a native dialog).
pub type MoreRoots = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// `Options`: configures a [`Manager`]. The default is valid.
#[derive(Default, Clone)]
pub struct Options {
    /// Lets audio exports reuse bytes playback fetched.
    pub cache: Option<Arc<dyn AudioCache>>,
    /// The minimum export rate (bytes/s) while playback streams; 0 selects the default (128 KiB/s).
    pub floor_bps: i64,
    /// When not empty, confines exports: a request's output folder must lie inside one of these (compared after resolving
    /// symlinks). Empty means unrestricted, which is only right when every caller is trusted; the HTTP server sets it,
    /// because request bodies come from a web page.
    pub output_roots: Vec<String>,
    /// Consulted on every check for roots added after start-up. It must read from a source the web page cannot write.
    pub more_roots: Option<MoreRoots>,
    /// The Apple API calls; `None` is the real ones.
    pub api: Option<Arc<dyn ExportApi>>,
    /// The artwork download client; `None` is the real one (a test points it at a fixture server).
    pub artwork: Option<Arc<dyn HttpGet>>,
}

/// `workItem`: one job waiting for the worker.
#[derive(Clone)]
pub struct WorkItem {
    pub job: Arc<JobHandle>,
    pub req: ExportRequest,
    pub ctx: Context,
}

pub(crate) struct Entry {
    pub job: ExportJob,
    pub handle: Arc<JobHandle>,
}

#[derive(Default)]
pub(crate) struct State {
    pub jobs: HashMap<String, Entry>,
    /// The original request per job, for retry, stored without credentials.
    pub requests: HashMap<String, ExportRequest>,
}

/// A count of running pieces of work that `stop` waits for.
#[derive(Default)]
pub(crate) struct WaitGroup {
    n: Mutex<usize>,
    cv: Condvar,
}

impl WaitGroup {
    pub fn add(&self) {
        *self.n.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    }

    pub fn done(&self) {
        let mut n = self.n.lock().unwrap_or_else(|e| e.into_inner());
        *n -= 1;
        self.cv.notify_all();
    }

    /// Whether the count reached zero within `d`.
    pub fn wait_timeout(&self, d: Duration) -> bool {
        let deadline = Instant::now() + d;
        let mut n = self.n.lock().unwrap_or_else(|e| e.into_inner());
        while *n > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            n = self.cv.wait_timeout(n, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        true
    }
}

/// How long `stop` waits for running exports to end, in milliseconds. Cancelled jobs stop their VLC and FFmpeg children
/// (SIGTERM, then a kill after the grace period), so this stays under the Electron lifecycle's kill delay; a variable so a
/// test can lower it.
pub static STOP_WAIT_MS: AtomicU64 = AtomicU64::new(2500);

type RunFn = Arc<dyn Fn(&Arc<Manager>, &WorkItem) + Send + Sync>;

/// `Manager`: enqueues and executes export jobs. Safe to use from several threads.
pub struct Manager {
    pub(crate) mu: RwLock<State>,
    pub(crate) queue: Queue<WorkItem>,
    pub(crate) sink: Option<EventSink>,
    pub(crate) playback: Option<Arc<Playback>>,
    /// None when the playback disk cache is disabled.
    pub(crate) cache: Option<Arc<dyn AudioCache>>,
    pub(crate) api: Arc<dyn ExportApi>,
    pub(crate) artwork: Arc<dyn HttpGet>,
    pub(crate) bw: Arc<BwController>,
    /// A test seam: when set, the worker runs this instead of `execute`.
    pub(crate) run: Mutex<Option<RunFn>>,
    /// The enqueue counter.
    seq: AtomicI64,
    /// The resolved output roots.
    roots: Vec<PathBuf>,
    more: Option<MoreRoots>,
    /// `output_roots` was set (even when nothing resolved: then nothing is allowed).
    confined: bool,
    /// The worker and every post-process thread, joined by `stop`.
    pub(crate) active: WaitGroup,
    /// How many finished downloads may be tagged and converted at a time.
    pub(crate) post_turns: Turns,
}

/// A count of places; [`Turns::take`] waits for one and gives it back when dropped.
pub(crate) struct Turns {
    free: std::sync::Mutex<usize>,
    freed: std::sync::Condvar,
}

impl Default for Turns {
    fn default() -> Self {
        Turns {
            free: std::sync::Mutex::new(3),
            freed: Default::default(),
        }
    }
}

pub(crate) struct Turn<'a>(&'a Turns);

impl Turns {
    pub(crate) fn take(&self) -> Turn<'_> {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        while *free == 0 {
            free = self.freed.wait(free).unwrap_or_else(|e| e.into_inner());
        }
        *free -= 1;
        Turn(self)
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.freed.notify_one();
    }
}

impl Manager {
    /// `NewManager`: a manager that acquires media through `pm` and reports each state change to `ev`. Jobs are processed
    /// one at a time, highest priority first and FIFO within a priority.
    pub fn new(pm: Option<Arc<Playback>>, ev: Option<EventSink>, opts: Options) -> Arc<Manager> {
        let m = Arc::new(Manager::bare(pm, ev, opts));
        m.start_worker();
        m
    }

    /// A manager with no worker thread (tests start their own).
    pub fn bare(pm: Option<Arc<Playback>>, ev: Option<EventSink>, opts: Options) -> Manager {
        let roots = opts
            .output_roots
            .iter()
            .filter(|r| !r.is_empty())
            .filter_map(|r| resolve_existing(r).ok())
            .collect();
        let stats: Option<FgStatsFunc> = pm.clone().map(|p| {
            let f: FgStatsFunc = Arc::new(move || p.foreground_stats());
            f
        });
        Manager {
            mu: RwLock::default(),
            queue: Queue::new(),
            sink: ev,
            playback: pm,
            cache: opts.cache,
            api: opts.api.unwrap_or_else(AppleApi::shared),
            artwork: opts
                .artwork
                .unwrap_or_else(|| Arc::new(KeptArtwork::new(artwork_client()))),
            bw: BwController::new(stats, opts.floor_bps as f64),
            run: Mutex::new(None),
            seq: AtomicI64::new(0),
            roots,
            more: opts.more_roots,
            confined: !opts.output_roots.is_empty(),
            active: WaitGroup::default(),
            post_turns: Turns::default(),
        }
    }

    /// Replaces the bandwidth controller (tests).
    #[cfg(test)]
    pub(crate) fn with_bw(mut self, bw: Arc<BwController>) -> Manager {
        self.bw = bw;
        self
    }

    pub(crate) fn start_worker(self: &Arc<Self>) {
        self.active.add();
        let m = self.clone();
        std::thread::spawn(move || {
            m.worker();
            m.active.done();
        });
    }

    pub(crate) fn read(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.mu.read().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn write(&self) -> std::sync::RwLockWriteGuard<'_, State> {
        self.mu.write().unwrap_or_else(|e| e.into_inner())
    }

    /// `Stop`: closes the queue, cancels every job (which also stops their VLC and FFmpeg children) and waits, bounded by
    /// [`STOP_WAIT_MS`], for the worker and every post-process thread, so no child keeps writing after the engine exits.
    /// No new jobs should be enqueued afterwards.
    pub fn stop(&self) {
        self.queue.close();
        for e in self.read().jobs.values() {
            e.handle.cancel();
        }
        let wait = Duration::from_millis(STOP_WAIT_MS.load(Ordering::SeqCst));
        if !self.active.wait_timeout(wait) {
            eprintln!("export: stop timed out after {wait:?} with work still running");
        }
    }

    /// `worker`: processes items one at a time, highest priority first.
    pub fn worker(self: &Arc<Self>) {
        while let Some(item) = self.queue.pop() {
            let run = self.run.lock().unwrap_or_else(|e| e.into_inner()).clone();
            match run {
                Some(f) => f(self, &item),
                None => self.execute(&item),
            }
        }
    }

    // ── queue ──

    /// `Enqueue`: adds a new export job to the queue and returns its descriptor.
    pub fn enqueue(&self, req: ExportRequest) -> Result<ExportJob> {
        let mut req = req;
        if req.asset_id.is_empty() {
            return Err(anyhow!("assetId is required"));
        }
        if !valid_tool_path(&req.options.ffmpeg_path, &["ffmpeg"]) {
            return Err(anyhow!("options.ffmpegPath must name an ffmpeg binary"));
        }
        if !valid_tool_path(&req.options.vlc_path, &["vlc", "cvlc"]) {
            return Err(anyhow!("options.vlcPath must name a vlc or cvlc binary"));
        }
        // The job runs the file that was checked, not the path that could point somewhere else by then.
        req.options.ffmpeg_path = resolve_tool_executable(&req.options.ffmpeg_path, &["ffmpeg"])
            .map_err(|e| anyhow!("options.ffmpegPath: {e}"))?;
        req.options.vlc_path = resolve_tool_executable(&req.options.vlc_path, &["vlc", "cvlc"])
            .map_err(|e| anyhow!("options.vlcPath: {e}"))?;
        if req.output_dir.is_empty() {
            req.output_dir = default_output_dir();
        }
        req.output_dir = normalize_output_dir(&req.output_dir).map_err(|e| anyhow!("{e}"))?;
        self.check_output_dir(&req.output_dir)?;
        if req.options.artwork_size <= 0 {
            req.options.artwork_size = DEFAULT_ARTWORK_SIZE;
        }
        if req.options.overwrite_policy.is_empty() {
            req.options.overwrite_policy = "skip".into();
        }
        if req.options.lrc_format.is_empty() {
            req.options.lrc_format = "lrc".into();
        }
        if req.options.lrc_type.is_empty() {
            req.options.lrc_type = "lyrics".into();
        }

        let (ctx, canceller) = Context::background().with_cancel();
        let id = new_export_id();
        let handle = Arc::new(JobHandle {
            id: id.clone(),
            asset_id: req.asset_id.clone(),
            ctx: ctx.clone(),
            canceller,
        });
        let mut job = ExportJob::new(&id, &req.asset_id);
        job.queue_pos = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        job.priority = req.priority;
        job.title = req.hint_title.clone();
        job.artist_name = req.hint_artist.clone();
        job.artwork_url = req.hint_artwork.clone();

        // Keep credentials only in the queued work item: finished jobs can sit in the list for ever, and a retry is given
        // fresh tokens anyway.
        let mut stored = req.clone();
        stored.token.clear();
        stored.mut_.clear();
        let snapshot;
        {
            let mut st = self.write();
            let item = WorkItem {
                job: handle.clone(),
                req,
                ctx,
            };
            if !self.queue.push(&id, item, job.priority) {
                drop(st);
                handle.cancel();
                return Err(anyhow!("export queue is closed"));
            }
            snapshot = job.clone();
            st.jobs.insert(id.clone(), Entry { job, handle });
            st.requests.insert(id.clone(), stored);
            // Finished jobs are kept to be listed and retried, but not without end: the oldest go first.
            let mut done: Vec<(i64, String)> = st
                .jobs
                .iter()
                .filter(|(_, e)| e.job.phase.is_terminal())
                .map(|(k, e)| (e.job.queue_pos, k.clone()))
                .collect();
            if done.len() > MAX_FINISHED_JOBS {
                done.sort();
                for (_, k) in &done[..done.len() - MAX_FINISHED_JOBS] {
                    st.jobs.remove(k);
                    st.requests.remove(k);
                }
            }
        }
        self.emit(&id, 0, "");
        Ok(snapshot)
    }

    /// `Prioritize`: changes the priority of a queued job and returns its updated snapshot. A job already running (or
    /// finished) is never reordered.
    pub fn prioritize(&self, id: &str, prio: i64) -> std::result::Result<ExportJob, PrioritizeError> {
        let mut st = self.write();
        if !st.jobs.contains_key(id) {
            return Err(PrioritizeError::NotFound);
        }
        if !self.queue.update(id, prio) {
            return Err(PrioritizeError::NotQueued);
        }
        let e = st.jobs.get_mut(id).expect("checked above");
        e.job.priority = prio;
        e.job.updated_at = OffsetDateTime::now_utc();
        let pos = self.queue_positions();
        Ok(self.snapshot_locked(&st.jobs[id].job, &pos))
    }

    /// `queuePositions`: maps queued job IDs to their 1-based run order, from one sorted snapshot of the queue.
    fn queue_positions(&self) -> HashMap<String, i64> {
        self.queue
            .snapshot()
            .into_iter()
            .enumerate()
            .map(|(i, e)| (e.id, i as i64 + 1))
            .collect()
    }

    /// `Get`: a snapshot of a job's current state; a copy, so the caller can serialise it without holding the lock.
    pub fn get(&self, id: &str) -> Option<ExportJob> {
        let st = self.read();
        let e = st.jobs.get(id)?;
        Some(self.snapshot_locked(&e.job, &self.queue_positions()))
    }

    /// `List`: snapshots of every known job.
    pub fn list(&self) -> Vec<ExportJob> {
        let st = self.read();
        let pos = self.queue_positions();
        st.jobs.values().map(|e| self.snapshot_locked(&e.job, &pos)).collect()
    }

    /// `Cancel`: cancels or removes a job by ID. A queued job leaves the queue at once and is marked cancelled; a running
    /// one has its context cancelled, and the worker ends it in the cancelled phase (one the worker has just popped is
    /// running: the queue no longer holds it, so removal reports false); a finished one is removed from the table, which
    /// is what "Clear done" uses. False when the job is not found.
    pub fn cancel(&self, id: &str) -> bool {
        let handle = {
            let mut st = self.write();
            let Some(e) = st.jobs.get(id) else { return false };
            if e.job.phase.is_terminal() {
                st.jobs.remove(id);
                st.requests.remove(id);
                return true;
            }
            let handle = e.handle.clone();
            if self.queue.remove(id).is_some() {
                let e = st.jobs.get_mut(id).expect("checked above");
                e.job.phase = Phase::Cancelled;
                e.job.updated_at = OffsetDateTime::now_utc();
                drop(st);
                handle.cancel();
                self.emit(id, 0, "");
                return true;
            }
            handle
        };
        handle.cancel();
        true
    }

    /// `Retry`: re-enqueues the original request of a failed or cancelled job with the current credentials (stored
    /// requests carry none). `None` when the job is unknown or not in a retryable state.
    pub fn retry(&self, id: &str, token: &str, mut_: &str) -> Option<ExportJob> {
        self.retry_checked(id, token, mut_).ok().flatten()
    }

    /// [`Manager::retry`] that says why when the request cannot be queued again (the tool path is gone, the queue closed),
    /// instead of reporting it as a job that was not retryable.
    pub fn retry_checked(&self, id: &str, token: &str, mut_: &str) -> Result<Option<ExportJob>> {
        let (phase, mut req) = {
            let st = self.read();
            let (Some(e), Some(r)) = (st.jobs.get(id), st.requests.get(id)) else {
                return Ok(None);
            };
            (e.job.phase, r.clone())
        };
        if phase != Phase::Failed && phase != Phase::Cancelled {
            return Ok(None);
        }
        req.token = token.to_owned();
        req.mut_ = mut_.to_owned();
        self.enqueue(req).map(Some)
    }

    // ── confinement ──

    /// `checkOutputDir`: enforces the output roots.
    pub fn check_output_dir(&self, dir: &str) -> Result<()> {
        if !self.confined {
            return Ok(());
        }
        let real = resolve_existing(dir).map_err(|e| anyhow!("outputDir: {e}"))?;
        // A hidden folder below a default root (~/.config, ~/.ssh) takes a folder the user picked by hand.
        let hidden_below = |root: &std::path::PathBuf| {
            std::path::Path::new(&real)
                .strip_prefix(root)
                .is_ok_and(|rel| rel.iter().any(|part| part.to_string_lossy().starts_with('.')))
        };
        let default = self
            .roots
            .iter()
            .any(|root| path_within(&real, root) && !hidden_below(root));
        let picked = self.more.as_ref().is_some_and(|more| {
            more()
                .iter()
                .filter_map(|r| resolve_existing(r).ok())
                .any(|root| path_within(&real, &root))
        });
        if default || picked {
            return Ok(());
        }
        Err(anyhow!(
            "outputDir must be inside one of the allowed export directories"
        ))
    }

    // ── bookkeeping ──

    /// `snapshotLocked`: a copy of a job for API clients. The limit is the one in force at snapshot time; only a job
    /// streaming from the network is throttled.
    pub(crate) fn snapshot_locked(&self, j: &ExportJob, pos: &HashMap<String, i64>) -> ExportJob {
        let mut cp = j.clone();
        cp.queue_index = pos.get(&j.id).copied().unwrap_or(0);
        cp.limit_bps = None;
        if cp.phase == Phase::Downloading && cp.source == SOURCE_NETWORK {
            cp.limit_bps = self.bw.current_limit();
        }
        cp.throttled = cp.limit_bps.is_some();
        cp
    }

    pub(crate) fn reset_progress(&self, id: &str) {
        if let Some(e) = self.write().jobs.get_mut(id) {
            e.job.bytes_done = 0;
            e.job.percent = 0;
        }
    }

    pub(crate) fn set_source(&self, id: &str, src: &str) {
        if let Some(e) = self.write().jobs.get_mut(id) {
            e.job.source = src.to_owned();
        }
    }

    /// `advance`: moves a job to `phase`. A late update from a thread that lost a race (cancel, failure) must not revive
    /// or rewind a job.
    pub fn advance(&self, id: &str, phase: Phase, pct: i64) {
        {
            let mut st = self.write();
            let Some(e) = st.jobs.get_mut(id) else { return };
            if !can_transition(e.job.phase, phase) {
                return;
            }
            e.job.phase = phase;
            e.job.percent = pct;
            e.job.updated_at = OffsetDateTime::now_utc();
        }
        self.emit(id, pct, "");
    }

    /// `fail`: ends a job. One whose context was cancelled (cancel of a running job) ends cancelled rather than failed.
    pub fn fail(&self, id: &str, err: &str) {
        {
            let mut st = self.write();
            let Some(e) = st.jobs.get_mut(id) else { return };
            if e.job.phase.is_terminal() {
                return; // already finished: a late error must not overwrite the outcome
            }
            e.job.phase = if e.handle.ctx.err().is_some() {
                Phase::Cancelled
            } else {
                Phase::Failed
            };
            e.job.error = err.to_owned();
            e.job.updated_at = OffsetDateTime::now_utc();
        }
        self.emit(id, 0, err);
    }

    pub(crate) fn set_output(&self, id: &str, path: &str) {
        if let Some(e) = self.write().jobs.get_mut(id) {
            e.job.output = path.to_owned();
            e.job.updated_at = OffsetDateTime::now_utc();
        }
    }

    pub(crate) fn emit(&self, id: &str, pct: i64, err: &str) {
        let Some(sink) = &self.sink else { return };
        let ev = {
            let st = self.read();
            let Some(e) = st.jobs.get(id) else { return };
            ExportEvent {
                job_id: e.job.id.clone(),
                asset_id: e.job.asset_id.clone(),
                phase: e.job.phase,
                percent: pct,
                output: e.job.output.clone(),
                error: err.to_owned(),
            }
        };
        sink(ev);
    }

    /// Runs `f` on a job's public state under the lock (tests, and the stages that update several fields at once).
    pub(crate) fn with_job<R>(&self, id: &str, f: impl FnOnce(&mut ExportJob) -> R) -> Option<R> {
        self.write().jobs.get_mut(id).map(|e| f(&mut e.job))
    }
}

/// `ErrJobNotFound` and `ErrNotQueued`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrioritizeError {
    NotFound,
    NotQueued,
}

impl std::fmt::Display for PrioritizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PrioritizeError::NotFound => "job not found",
            PrioritizeError::NotQueued => "job is not queued",
        })
    }
}

impl std::error::Error for PrioritizeError {}

fn new_export_id() -> String {
    let mut b = [0u8; 6];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `progressWriter`: counts what is written into the job's byte total and percentage, so the UI shows live byte-based
/// progress (the download is the first 79%).
pub struct ProgressWriter<W: Write> {
    pub w: W,
    pub m: Arc<Manager>,
    pub id: String,
}

impl<W: Write> Write for ProgressWriter<W> {
    fn write(&mut self, p: &[u8]) -> io::Result<usize> {
        let n = self.w.write(p)?;
        if n > 0 {
            self.m.with_job(&self.id, |j| {
                j.bytes_done += n as i64;
                if j.bytes_total > 0 {
                    j.percent = (j.bytes_done * 79 / j.bytes_total).min(79);
                }
            });
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

/// `errFFmpegUnavailable`.
pub const ERR_FFMPEG_UNAVAILABLE: &str = "ffmpeg not found; install ffmpeg or set FFmpegPath";
