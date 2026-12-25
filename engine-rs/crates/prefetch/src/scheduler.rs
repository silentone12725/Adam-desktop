//! `scheduler.go`: the scheduler, the workers, retries and track selection.
//!
//! Differences from Go, on purpose: the order of equal-scored tracks among 13 to 25 for an "open" reason follows a stable
//! sort where Go's `sort.Slice` is not stable (up to 12 tracks they agree; the set of tracks is always the same); a
//! worker waiting for playback polls its context where Go selected on `ctx.Done()`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use bad_apple_core::context::{Canceller, Context};
use bad_apple_core::ring::Buffer;
use bad_apple_playback::{Manager, OpenRequest};

use crate::job::*;
use crate::queue::WorkQueue;

/// The number of concurrent warming workers.
pub const DEFAULT_WORKERS: usize = 3;

/// The number of additional attempts after the first failure.
pub const MAX_RETRIES: u32 = 3;

/// Caps the background session re-opens. Re-warming is an optimisation; a burst of expired or mismatched entries must not
/// become a burst of network calls.
pub const MAX_CONCURRENT_REWARMS: usize = 4;

/// Bounds one background re-open so a stalled upstream cannot pin a thread.
pub const REWARM_TIMEOUT: Duration = Duration::from_secs(90);

/// Apple's Android client gates next-item caching on the active period having stopped reading from the network
/// (`PlayerLoadControl.shouldPrepareNextPeriodForCaching` ends in `return !period.isReadingFromNetwork()`). Without the
/// same rule, warming workers download in parallel with the stream the user listens to and starve it (observed as
/// music-video segments taking 11 to 22 s and the player stalling with a 2 s buffer while a 10-track warm ran). The cap
/// bounds the deferral, so a stream that never finishes cannot starve warming for ever.
pub const PLAYBACK_POLL_INTERVAL: Duration = Duration::from_millis(250);
pub const PLAYBACK_YIELD_CAP: Duration = Duration::from_secs(120);

/// `CacheConfig`: the user-set limits of `PUT /api/v1/cache/config`. Zero means unlimited, or the engine default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CacheConfig {
    #[serde(rename = "prewarmLimitMB", skip_serializing_if = "is_zero")]
    pub prewarm_limit_mb: i64,
    #[serde(rename = "persistLimitMB", skip_serializing_if = "is_zero")]
    pub persist_limit_mb: i64,
    #[serde(rename = "persistTTLDays", skip_serializing_if = "is_zero")]
    pub persist_ttl_days: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// The largest values that convert safely to bytes and to a duration.
pub const MAX_CACHE_LIMIT_MB: i64 = i64::MAX / (1024 * 1024);
pub const MAX_CACHE_TTL_DAYS: i64 = i64::MAX / (24 * 3600 * 1_000_000_000);

impl CacheConfig {
    /// `Validate`: rejects negative values and values whose unit conversion would overflow.
    pub fn validate(&self) -> Result<(), String> {
        if !(0..=MAX_CACHE_LIMIT_MB).contains(&self.prewarm_limit_mb) {
            return Err(format!("prewarmLimitMB must be between 0 and {MAX_CACHE_LIMIT_MB}"));
        }
        if !(0..=MAX_CACHE_LIMIT_MB).contains(&self.persist_limit_mb) {
            return Err(format!("persistLimitMB must be between 0 and {MAX_CACHE_LIMIT_MB}"));
        }
        if !(0..=MAX_CACHE_TTL_DAYS).contains(&self.persist_ttl_days) {
            return Err(format!("persistTTLDays must be between 0 and {MAX_CACHE_TTL_DAYS}"));
        }
        Ok(())
    }
}

type Creds = Arc<dyn Fn() -> String + Send + Sync>;

#[derive(Default)]
pub(crate) struct Inner {
    pub jobs: HashMap<String, Arc<WarmJob>>,
    /// Asset ID -> being warmed on some worker.
    pub dedup: HashMap<String, bool>,
    /// Asset ID -> a pre-opened session, consumed on first use.
    pub pre_warmed: HashMap<String, PreWarmedEntry>,
}

/// `Scheduler`: manages cache-warming jobs on a bounded worker pool. Safe to use from several threads.
pub struct Scheduler {
    pm: Option<Arc<Manager>>,
    token: Creds,
    mut_: Creds,
    sink: Option<EventSink>,

    pub(crate) mu: RwLock<Inner>,
    /// Grows with each submit.
    generation: AtomicI64,
    pub(crate) wq: WorkQueue<WorkItem>,

    /// Every job and re-warm runs under `root`, so `stop` cancels them all.
    root: Context,
    stop_root: Mutex<Option<Canceller>>,
    workers: Mutex<Vec<JoinHandle<()>>>,
    stopped: AtomicBool,
    rewarm_active: AtomicUsize,

    prewarm_limit_mb: AtomicI64,
    persist_limit_mb: AtomicI64,
    persist_ttl_days: AtomicI64,

    pub(crate) active_workers: AtomicI64,
    pub(crate) dedup_hits: AtomicI64,
    pub(crate) total_cached: AtomicI64,
    pub(crate) total_failed: AtomicI64,
    pub(crate) total_cancelled: AtomicI64,
    pub(crate) total_retries: AtomicI64,
    /// Warm jobs deferred while real playback was streaming.
    pub(crate) playback_yields: AtomicI64,
    /// From worker start to opened (not streamed).
    latencies: Buffer,
    /// From enqueue to worker start.
    queue_waits: Buffer,
}

impl Scheduler {
    /// `NewScheduler`: a scheduler over `pm` with `workers` workers (the default when 0). `token` and `mut_` are called at
    /// submit time to capture the current credentials; `sink` receives the lifecycle events.
    pub fn new(
        pm: Arc<Manager>,
        token: impl Fn() -> String + Send + Sync + 'static,
        mut_: impl Fn() -> String + Send + Sync + 'static,
        sink: Option<EventSink>,
        workers: usize,
    ) -> Arc<Scheduler> {
        let workers = if workers == 0 { DEFAULT_WORKERS } else { workers };
        let (root, canceller) = Context::background().with_cancel();
        let s = Arc::new(Scheduler {
            stop_root: Mutex::new(Some(canceller)),
            root,
            ..Scheduler::bare(Some(pm), Arc::new(token), Arc::new(mut_), sink)
        });
        let handles = (0..workers)
            .map(|_| {
                let s = s.clone();
                std::thread::spawn(move || s.worker())
            })
            .collect();
        *s.workers.lock().unwrap_or_else(|e| e.into_inner()) = handles;
        s
    }

    /// A scheduler with no workers and no cancellation, as the Go tests build one by hand.
    pub fn bare(pm: Option<Arc<Manager>>, token: Creds, mut_: Creds, sink: Option<EventSink>) -> Scheduler {
        Scheduler {
            pm,
            token,
            mut_,
            sink,
            mu: RwLock::default(),
            generation: AtomicI64::new(0),
            wq: WorkQueue::new(),
            root: Context::background(),
            stop_root: Mutex::new(None),
            workers: Mutex::new(Vec::new()),
            stopped: AtomicBool::new(false),
            rewarm_active: AtomicUsize::new(0),
            prewarm_limit_mb: AtomicI64::new(0),
            persist_limit_mb: AtomicI64::new(0),
            persist_ttl_days: AtomicI64::new(0),
            active_workers: AtomicI64::new(0),
            dedup_hits: AtomicI64::new(0),
            total_cached: AtomicI64::new(0),
            total_failed: AtomicI64::new(0),
            total_cancelled: AtomicI64::new(0),
            total_retries: AtomicI64::new(0),
            playback_yields: AtomicI64::new(0),
            latencies: Buffer::new(200),
            queue_waits: Buffer::new(200),
        }
    }

    /// `Stop`: cancels every queued and running job, stops the workers and releases the pre-warmed sessions. Safe to call
    /// more than once; returns when the workers have exited or after a bounded wait.
    pub fn stop(&self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(c) = self.stop_root.lock().unwrap_or_else(|e| e.into_inner()).take() {
            c.cancel();
        }
        self.wq.close();
        let handles = std::mem::take(&mut *self.workers.lock().unwrap_or_else(|e| e.into_inner()));
        let deadline = Instant::now() + Duration::from_secs(10);
        for h in handles {
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if h.is_finished() {
                let _ = h.join();
            } else {
                eprintln!("[prefetch] Stop: workers still running after 10s");
            }
        }
        if self.pm.is_some() {
            self.clear_pre_warmed();
        }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Inner> {
        self.mu.read().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn write(&self) -> std::sync::RwLockWriteGuard<'_, Inner> {
        self.mu.write().unwrap_or_else(|e| e.into_inner())
    }

    /// `SetCacheConfig`: applies each limit that is in range; an out-of-range one is ignored without discarding the valid
    /// ones next to it.
    pub fn set_cache_config(&self, cfg: CacheConfig) {
        if (0..=MAX_CACHE_LIMIT_MB).contains(&cfg.prewarm_limit_mb) {
            self.prewarm_limit_mb.store(cfg.prewarm_limit_mb, Ordering::SeqCst);
        }
        if (0..=MAX_CACHE_LIMIT_MB).contains(&cfg.persist_limit_mb) {
            self.persist_limit_mb.store(cfg.persist_limit_mb, Ordering::SeqCst);
        }
        if (0..=MAX_CACHE_TTL_DAYS).contains(&cfg.persist_ttl_days) {
            self.persist_ttl_days.store(cfg.persist_ttl_days, Ordering::SeqCst);
        }
    }

    pub fn get_cache_config(&self) -> CacheConfig {
        CacheConfig {
            prewarm_limit_mb: self.prewarm_limit_mb.load(Ordering::SeqCst),
            persist_limit_mb: self.persist_limit_mb.load(Ordering::SeqCst),
            persist_ttl_days: self.persist_ttl_days.load(Ordering::SeqCst),
        }
    }

    /// `Stats`: a point-in-time snapshot of the internal metrics.
    pub fn stats(&self) -> Stats {
        let (avg, p95) = self.latencies.stats();
        let (q_avg, q_p95) = self.queue_waits.stats();
        let cached = self.total_cached.load(Ordering::SeqCst);
        let failed = self.total_failed.load(Ordering::SeqCst);
        let ratio = if cached + failed > 0 {
            cached as f64 / (cached + failed) as f64
        } else {
            0.0
        };
        Stats {
            active_workers: self.active_workers.load(Ordering::SeqCst),
            queue_depth: self.wq.depth() as i64,
            dedup_hits: self.dedup_hits.load(Ordering::SeqCst),
            playback_yields: self.playback_yields.load(Ordering::SeqCst),
            total_cached: cached,
            total_failed: failed,
            total_cancelled: self.total_cancelled.load(Ordering::SeqCst),
            total_retries: self.total_retries.load(Ordering::SeqCst),
            avg_warm_ms: avg,
            p95_warm_ms: p95,
            avg_queue_wait_ms: q_avg,
            p95_queue_wait_ms: q_p95,
            cache_hit_ratio: ratio,
        }
    }

    /// `Submit`: enqueues a context payload for background cache warming and returns the job ID (202 Accepted semantics:
    /// the work may not be done yet).
    pub fn submit(&self, payload: &ContextPayload) -> String {
        let tracks = select_tracks(payload);
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (ctx, canceller) = self.root.with_cancel();
        let job = Arc::new(WarmJob::new(
            &new_id(),
            generation,
            tracks.len() as i64,
            Some(canceller),
        ));

        if tracks.is_empty() {
            // Nothing to warm: never registered, so it cannot leak in the jobs map (checkJobDone, which prunes jobs, only
            // runs for processed items).
            job.cancel();
            return job.id.clone();
        }
        self.write().jobs.insert(job.id.clone(), job.clone());

        let (tok, mut_) = ((self.token)(), (self.mut_)());
        let mut started = Event::new(EventKind::JobStarted, &job.id, generation);
        started.total = tracks.len() as i64;
        self.emit(started);

        let now = Instant::now();
        for t in tracks {
            let base_score = score_track(&t);
            let evicted = self.wq.push(WorkItem {
                job: job.clone(),
                track: t,
                token: tok.clone(),
                mut_: mut_.clone(),
                lossless: payload.lossless,
                hi_res: payload.lossless && payload.hi_res,
                ctx: ctx.clone(),
                base_score,
                enqueued_at: now,
            });
            if let Some(ev) = evicted {
                ev.job.skip_cancelled();
                self.total_cancelled.fetch_add(1, Ordering::SeqCst);
                self.check_job_done(&ev.job);
            }
        }
        job.id.clone()
    }

    /// `Status`: a snapshot of the job's state.
    pub fn status(&self, id: &str) -> Option<WarmJobView> {
        self.read().jobs.get(id).map(|j| j.snapshot())
    }

    /// `Cancel`: stops the remaining work of the job; false when there is no such job.
    pub fn cancel(&self, id: &str) -> bool {
        let Some(j) = self.read().jobs.get(id).cloned() else {
            return false;
        };
        j.cancel();
        self.emit(Event::new(EventKind::JobCancelled, id, j.generation));
        true
    }

    /// `TakePreWarmed`: returns and removes the pre-opened session for `asset_id` when its quality tier (AAC, lossless
    /// capped at 48 kHz, or hi-res lossless) matches the caller's request, so real playback can skip the webplayback round
    /// trip (1 to 3 s). `None` when there is no matching session or it has expired. A mismatched or expired entry is
    /// released and a background re-warm is started so the next request benefits from a fresh session.
    pub fn take_pre_warmed(self: &Arc<Self>, asset_id: &str, lossless: bool, hi_res: bool) -> Option<String> {
        let hi_res = lossless && hi_res; // hi-res is a tier of lossless
        let entry = self.write().pre_warmed.remove(asset_id)?;
        if Instant::now() > entry.expires_at {
            if let Some(pm) = &self.pm {
                pm.release(&entry.session_id);
                self.spawn_rewarm(entry);
            }
            return None;
        }
        if entry.lossless != lossless || entry.hi_res != hi_res {
            // A quality mismatch: release this session, the caller opens a fresh one, and warm again at the quality asked
            // for so the next request can benefit.
            if let Some(pm) = &self.pm {
                pm.release(&entry.session_id);
                let mut e = entry.clone();
                e.lossless = lossless;
                e.hi_res = hi_res;
                e.req.lossless = lossless;
                e.req.hi_res = hi_res;
                self.spawn_rewarm(e);
            }
            return None;
        }
        Some(entry.session_id)
    }

    fn spawn_rewarm(self: &Arc<Self>, entry: PreWarmedEntry) {
        let s = self.clone();
        std::thread::spawn(move || s.rewarm(&entry));
    }

    /// `rewarm`: opens a fresh session for an expired or mismatched pre-warmed entry and stores it.
    pub fn rewarm(&self, entry: &PreWarmedEntry) {
        let Some(pm) = &self.pm else { return };
        // Enough re-warms already running: the next claim will try again.
        let prev = self.rewarm_active.fetch_add(1, Ordering::SeqCst);
        struct Slot<'a>(&'a AtomicUsize);
        impl Drop for Slot<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let _slot = Slot(&self.rewarm_active);
        if prev >= MAX_CONCURRENT_REWARMS {
            return;
        }
        let (ctx, _cancel) = self.root.with_timeout(REWARM_TIMEOUT);
        let mut req = entry.req.clone();
        req.token = (self.token)();
        req.mut_ = (self.mut_)();
        req.private = true; // see warm(): prefetch must own its sessions exclusively
        let Ok(sess) = pm.open(&ctx, &req) else { return };
        let mut st = self.write();
        // Only if nothing else has filled this slot meanwhile.
        if !st.pre_warmed.contains_key(&entry.req.asset_id) {
            st.pre_warmed.insert(
                entry.req.asset_id.clone(),
                PreWarmedEntry {
                    session_id: sess.id.clone(),
                    expires_at: Instant::now() + PRE_WARM_TTL,
                    lossless: entry.req.lossless, // must match the request, or take_pre_warmed mismatches for ever
                    hi_res: entry.req.lossless && entry.req.hi_res,
                    req: entry.req.clone(),
                },
            );
        } else {
            pm.release(&sess.id);
        }
    }

    /// `PruneExpiredPreWarmed`: releases the pre-warmed sessions nobody claimed. Called periodically.
    pub fn prune_expired_pre_warmed(&self) {
        let now = Instant::now();
        let ids: Vec<String> = {
            let mut st = self.write();
            let dead: Vec<String> = st
                .pre_warmed
                .iter()
                .filter(|(_, e)| now > e.expires_at)
                .map(|(k, _)| k.clone())
                .collect();
            dead.into_iter()
                .filter_map(|k| st.pre_warmed.remove(&k).map(|e| e.session_id))
                .collect()
        };
        if let Some(pm) = &self.pm {
            for id in ids {
                pm.release(&id);
            }
        }
    }

    /// `PrewarmCount`: how many sessions are pre-warmed.
    pub fn prewarm_count(&self) -> usize {
        self.read().pre_warmed.len()
    }

    /// `ClearPreWarmed`: releases every pre-warmed session and empties the map.
    pub fn clear_pre_warmed(&self) {
        let ids: Vec<String> = std::mem::take(&mut self.write().pre_warmed)
            .into_values()
            .map(|e| e.session_id)
            .collect();
        if let Some(pm) = &self.pm {
            for id in ids {
                pm.release(&id);
            }
        }
    }

    // ── workers ──

    /// `awaitPlaybackIdle`: blocks while real playback is pulling from the network, so warming never competes with it for
    /// bandwidth. Returns early when the item is cancelled or the cap passes.
    pub fn await_playback_idle(&self, ctx: &Context) {
        let Some(pm) = &self.pm else { return };
        if !pm.is_streaming() {
            return;
        }
        let deadline = Instant::now() + PLAYBACK_YIELD_CAP;
        self.playback_yields.fetch_add(1, Ordering::SeqCst);
        loop {
            if ctx.sleep(PLAYBACK_POLL_INTERVAL).is_err() || Instant::now() >= deadline {
                return; // cancelled, or the cap reached: proceed rather than starve
            }
            if !pm.is_streaming() {
                return;
            }
        }
    }

    fn worker(&self) {
        while let Some(item) = self.wq.pop() {
            // Yield to active playback before spending bandwidth on warming.
            self.await_playback_idle(&item.ctx);
            // One bad track (a panic in a parser, say) must not take the worker with it: the pool would run dry, the job
            // would never finish, and the queue would fill with nobody to take from it.
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.warm(&item))).is_err() {
                self.cancelled_item(&item.job, true);
            }
        }
    }

    fn cancelled_item(&self, job: &WarmJob, started: bool) {
        if started {
            job.finish_cancelled();
        } else {
            job.skip_cancelled();
        }
        self.total_cancelled.fetch_add(1, Ordering::SeqCst);
        self.check_job_done(job);
    }

    pub(crate) fn warm(&self, item: &WorkItem) {
        let job = &item.job;
        let asset = &item.track.asset_id;

        // Bail if already cancelled.
        if item.ctx.err().is_some() {
            self.cancelled_item(job, false);
            return;
        }
        // Dedup: skip when the same asset is already warming on another worker.
        {
            let mut st = self.write();
            if st.dedup.get(asset).copied().unwrap_or(false) {
                drop(st);
                self.dedup_hits.fetch_add(1, Ordering::SeqCst);
                self.cancelled_item(job, false);
                return;
            }
            st.dedup.insert(asset.clone(), true);
        }
        struct Undedup<'a>(&'a Scheduler, &'a str);
        impl Drop for Undedup<'_> {
            fn drop(&mut self) {
                self.0.write().dedup.remove(self.1);
            }
        }
        let _undedup = Undedup(self, asset);

        self.queue_waits.record(item.enqueued_at.elapsed().as_millis() as i64);
        job.start_one();
        self.active_workers.fetch_add(1, Ordering::SeqCst);
        struct Active<'a>(&'a AtomicI64);
        impl Drop for Active<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let _active = Active(&self.active_workers);

        let sf = if item.track.storefront.is_empty() {
            "us".to_owned()
        } else {
            item.track.storefront.clone()
        };
        let Some(pm) = &self.pm else { return };

        let started_at = Instant::now();
        let mut last_err: Option<anyhow::Error> = None;
        for attempt in 0..=MAX_RETRIES {
            if attempt > 0 {
                self.total_retries.fetch_add(1, Ordering::SeqCst);
                let delay = Duration::from_secs(1 << (attempt - 1));
                if item.ctx.sleep(delay).is_err() {
                    self.cancelled_item(job, true);
                    return;
                }
            }
            if item.ctx.err().is_some() {
                self.cancelled_item(job, true);
                return;
            }

            // Private: a shared open can return the very session playback is using; the scheduler later releases
            // pre-warmed sessions (expiry, quality mismatch, cache clear), which would delete it from under playback.
            let sess = match pm.open(
                &item.ctx,
                &OpenRequest {
                    asset_id: asset.clone(),
                    storefront: sf.clone(),
                    token: item.token.clone(),
                    mut_: item.mut_.clone(),
                    lossless: item.lossless,
                    hi_res: item.hi_res,
                    private: true,
                    ..Default::default()
                },
            ) {
                Ok(s) => s,
                Err(e) => {
                    let permanent = !is_retryable(classify_error(Some(&e)));
                    last_err = Some(e);
                    if item.ctx.err().is_some() {
                        self.cancelled_item(job, true);
                        return;
                    }
                    if permanent {
                        break; // permanent: do not burn the remaining retry slots
                    }
                    continue;
                }
            };

            // Keep the pre-opened session so real playback can claim it. Apple rotates the access tokens in signed segment
            // URLs between webplayback calls, so streaming to a sink would not help real playback (other URL tokens, cache
            // misses); holding the session lets the real playback request reuse it at once.
            let prev = self.write().pre_warmed.insert(
                asset.clone(),
                PreWarmedEntry {
                    session_id: sess.id.clone(),
                    expires_at: Instant::now() + PRE_WARM_TTL,
                    lossless: item.lossless,
                    hi_res: item.hi_res,
                    req: OpenRequest {
                        asset_id: asset.clone(),
                        storefront: sf.clone(),
                        lossless: item.lossless,
                        hi_res: item.hi_res,
                        ..Default::default()
                    },
                },
            );
            if let Some(prev) = prev
                && prev.session_id != sess.id
            {
                pm.release(&prev.session_id); // superseded: private, so nobody else holds it
            }

            // Guard against a cancellation that raced with the open completing.
            if item.ctx.err().is_some() {
                {
                    let mut st = self.write();
                    if st.pre_warmed.get(asset).is_some_and(|c| c.session_id == sess.id) {
                        st.pre_warmed.remove(asset);
                    }
                }
                pm.release(&sess.id);
                self.cancelled_item(job, true);
                return;
            }

            self.latencies.record(started_at.elapsed().as_millis() as i64);
            let (cached, total) = job.finish_cached();
            self.total_cached.fetch_add(1, Ordering::SeqCst);
            let mut ev = Event::new(EventKind::TrackCached, &job.id, job.generation);
            ev.asset_id = asset.clone();
            ev.cached = cached;
            ev.total = total;
            self.emit(ev);
            self.check_job_done(job);
            return;
        }

        // All retries exhausted.
        let (failed, total) = job.finish_failed();
        self.total_failed.fetch_add(1, Ordering::SeqCst);
        let mut ev = Event::new(EventKind::TrackFailed, &job.id, job.generation);
        ev.asset_id = asset.clone();
        ev.failed = failed;
        ev.total = total;
        ev.reason = classify_error(last_err.as_ref()).to_owned();
        self.emit(ev);
        self.check_job_done(job);
    }

    pub(crate) fn check_job_done(&self, job: &WarmJob) {
        if !job.claim_done() {
            return;
        }
        let snap = job.snapshot();
        let mut ev = Event::new(EventKind::JobDone, &job.id, job.generation);
        ev.total = snap.total;
        ev.cached = snap.cached;
        ev.failed = snap.failed;
        self.emit(ev);
        // Prune the finished job so the map stays bounded.
        self.write().jobs.remove(&job.id);
    }

    fn emit(&self, ev: Event) {
        if let Some(s) = &self.sink {
            s(ev);
        }
    }
}

// ── track selection and scoring ──

/// `selectTracks`: which tracks of a payload to warm, by the reason the renderer gave.
pub fn select_tracks(payload: &ContextPayload) -> Vec<TrackItem> {
    let tracks = &payload.tracks;
    if tracks.is_empty() {
        return Vec::new();
    }
    let current = payload.current_index;
    match payload.context.reason.as_str() {
        "queue-change" | "manual-play" => {
            let start = (current + 1).max(0) as usize;
            if start >= tracks.len() {
                return Vec::new();
            }
            let end = (start + 5).min(tracks.len());
            tracks[start..end].to_vec()
        }
        "hover-preview" => tracks[..1].to_vec(),
        "startup" | "album-open" | "playlist-open" | "radio" => {
            if tracks.len() > 25 {
                // The five best, kept in a sorted window of five (an insertion into five is constant time).
                let mut top: Vec<(TrackItem, f64)> = Vec::with_capacity(6);
                for t in tracks {
                    let sc = score_track(t);
                    if top.len() < 5 || sc > top[top.len() - 1].1 {
                        top.push((t.clone(), sc));
                        let mut i = top.len() - 1;
                        while i > 0 && top[i].1 > top[i - 1].1 {
                            top.swap(i, i - 1);
                            i -= 1;
                        }
                        top.truncate(5);
                    }
                }
                return top.into_iter().map(|(t, _)| t).collect();
            }
            let mut ss: Vec<(TrackItem, f64)> = tracks.iter().map(|t| (t.clone(), score_track(t))).collect();
            ss.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            ss.into_iter().map(|(t, _)| t).collect()
        }
        _ => tracks[..tracks.len().min(3)].to_vec(),
    }
}

/// `scoreTrack`: how worth warming a track is, from its signals.
pub fn score_track(t: &TrackItem) -> f64 {
    let s = &t.signals;
    let mut score = 0.0;
    if s.favorite {
        score += 0.40;
    }
    let dist = s.queue_distance.abs();
    if dist == 0 {
        score += 0.35;
    } else if dist <= 5 {
        score += 0.35 * (1.0 - dist as f64 / 6.0);
    }
    score += s.apple_popularity * 0.15;
    score += (s.play_count as f64 / 10.0).min(1.0) * 0.10;
    if s.recent_interaction {
        score += 0.05;
    }
    score -= (s.skip_count as f64 / 5.0).min(1.0) * 0.10;
    score
}

/// Whether `msg` has `word` standing alone: not part of a longer run of letters, digits or underscores. Status codes must
/// stand alone because error messages carry catalog IDs such as 1440340123, which contain "401".
fn has_word(msg: &str, word: &str) -> bool {
    let is_w = |c: char| c.is_ascii_alphanumeric() || c == '_';
    msg.match_indices(word).any(|(i, _)| {
        let before = msg[..i].chars().next_back();
        let after = msg[i + word.len()..].chars().next();
        !before.is_some_and(is_w) && !after.is_some_and(is_w)
    })
}

/// `classifyError`: maps an error to a stable fail reason.
pub fn classify_error(err: Option<&anyhow::Error>) -> &'static str {
    let Some(err) = err else {
        return FAIL_REASON_RETRY_EXHAUSTED;
    };
    let msg = err.to_string().to_lowercase();
    let has = |s: &str| msg.contains(s);
    if has("unauthorized") || has("forbidden") || has_word(&msg, "401") || has_word(&msg, "403") {
        FAIL_REASON_AUTH
    } else if has("not found") || has_word(&msg, "404") {
        FAIL_REASON_NOT_FOUND
    } else if has("timeout") || has("deadline exceeded") {
        FAIL_REASON_TIMEOUT
    } else if has("connection") || has("network") || has("dial") || has("reset by peer") {
        FAIL_REASON_NETWORK
    } else {
        FAIL_REASON_RETRY_EXHAUSTED
    }
}

fn new_id() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}
