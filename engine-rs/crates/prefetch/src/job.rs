//! `job.go`: the event and job model.

use std::sync::Mutex;
use std::time::Instant;

use bad_apple_core::context::{Canceller, Context};
use bad_apple_playback::OpenRequest;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::queue::Scored;

// ── fail reasons ──

/// The stable reason codes of a `prefetch.failed` event, for logs and a future UI.
pub const FAIL_REASON_NETWORK: &str = "NETWORK";
pub const FAIL_REASON_TIMEOUT: &str = "TIMEOUT";
pub const FAIL_REASON_AUTH: &str = "AUTH";
pub const FAIL_REASON_NOT_FOUND: &str = "NOT_FOUND";
pub const FAIL_REASON_RETRY_EXHAUSTED: &str = "RETRY_EXHAUSTED";
pub const FAIL_REASON_CANCELLED: &str = "CANCELLED";

/// `isRetryable`: whether an error with this reason is worth retrying. Auth and not-found are permanent; retrying them
/// wastes workers.
pub fn is_retryable(reason: &str) -> bool {
    reason != FAIL_REASON_AUTH && reason != FAIL_REASON_NOT_FOUND
}

/// `EventSink`: receives the prefetch lifecycle events for forwarding to SSE clients.
pub type EventSink = std::sync::Arc<dyn Fn(Event) + Send + Sync>;

/// `EventKind`: classifies a prefetch SSE event. The text is also the SSE event name, so a client can subscribe to one
/// kind directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum EventKind {
    #[serde(rename = "prefetch.started")]
    JobStarted,
    #[serde(rename = "prefetch.cached")]
    TrackCached,
    #[serde(rename = "prefetch.failed")]
    TrackFailed,
    #[serde(rename = "prefetch.done")]
    JobDone,
    #[serde(rename = "prefetch.cancelled")]
    JobCancelled,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::JobStarted => "prefetch.started",
            EventKind::TrackCached => "prefetch.cached",
            EventKind::TrackFailed => "prefetch.failed",
            EventKind::JobDone => "prefetch.done",
            EventKind::JobCancelled => "prefetch.cancelled",
        }
    }
}

fn zero_i64(n: &i64) -> bool {
    *n == 0
}

/// `Event`: what is forwarded to SSE clients.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    pub kind: EventKind,
    #[serde(rename = "jobId")]
    pub job_id: String,
    /// Grows with every submit, so a client can drop stale events.
    pub generation: i64,
    #[serde(rename = "assetId", skip_serializing_if = "String::is_empty")]
    pub asset_id: String,
    #[serde(skip_serializing_if = "zero_i64")]
    pub total: i64,
    #[serde(skip_serializing_if = "zero_i64")]
    pub cached: i64,
    #[serde(skip_serializing_if = "zero_i64")]
    pub failed: i64,
    /// Set on `prefetch.failed`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

impl Event {
    pub fn new(kind: EventKind, job_id: &str, generation: i64) -> Event {
        Event {
            kind,
            job_id: job_id.to_owned(),
            generation,
            asset_id: String::new(),
            total: 0,
            cached: 0,
            failed: 0,
            reason: String::new(),
        }
    }
}

/// `TrackSignals`: the hints the UI sends with each track.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackSignals {
    pub favorite: bool,
    #[serde(rename = "applePopularity")]
    pub apple_popularity: f64,
    #[serde(rename = "playCount")]
    pub play_count: i64,
    #[serde(rename = "skipCount")]
    pub skip_count: i64,
    #[serde(rename = "lastPlayed")]
    pub last_played: i64,
    #[serde(rename = "queueDistance")]
    pub queue_distance: i64,
    pub visible: bool,
    #[serde(rename = "explicitSelection")]
    pub explicit_selection: bool,
    #[serde(rename = "recentInteraction")]
    pub recent_interaction: bool,
}

/// `TrackMetadata`: immutable facts about a track.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackMetadata {
    #[serde(rename = "albumTrackIndex")]
    pub album_track_index: i64,
}

/// `TrackItem`: one track of a context payload.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackItem {
    #[serde(rename = "assetId")]
    pub asset_id: String,
    pub storefront: String,
    pub metadata: TrackMetadata,
    pub signals: TrackSignals,
}

/// `ContextPayload.Context`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PayloadContext {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    pub reason: String,
}

/// `ContextPayload`: the decoded body of `PUT /api/v1/playback/context`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextPayload {
    pub context: PayloadContext,
    #[serde(rename = "currentIndex")]
    pub current_index: i64,
    pub tracks: Vec<TrackItem>,
    /// True when the renderer has lossless DRM and the quality preference.
    pub lossless: bool,
    /// With `lossless`: the hi-res tier is chosen; false caps ALAC at 48 kHz.
    #[serde(rename = "hiRes")]
    pub hi_res: bool,
}

/// `Phase`: the lifecycle state of a warm job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Queued,
    Running,
    Done,
    Cancelled,
}

/// The public view of a warm job (what Go's `WarmJob.snapshot` returns).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WarmJobView {
    #[serde(rename = "jobId")]
    pub id: String,
    pub generation: i64,
    pub status: Phase,
    pub total: i64,
    pub warming: i64,
    pub cached: i64,
    pub failed: i64,
    pub cancelled: i64,
    #[serde(rename = "createdAt", with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

#[derive(Default)]
struct Counts {
    warming: i64,
    cached: i64,
    failed: i64,
    cancelled: i64,
    /// The job's end has been announced.
    done_claimed: bool,
}

/// `WarmJob`: a cache-warming job and its counters.
pub struct WarmJob {
    pub id: String,
    pub generation: i64,
    pub total: i64,
    pub created_at: OffsetDateTime,
    canceller: Option<Canceller>,
    counts: Mutex<Counts>,
}

impl WarmJob {
    pub fn new(id: &str, generation: i64, total: i64, canceller: Option<Canceller>) -> WarmJob {
        WarmJob {
            id: id.to_owned(),
            generation,
            total,
            created_at: OffsetDateTime::now_utc(),
            canceller,
            counts: Mutex::default(),
        }
    }

    fn counts(&self) -> std::sync::MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Cancels the job's context, and with it every queued and running item.
    pub fn cancel(&self) {
        if let Some(c) = &self.canceller {
            c.cancel();
        }
    }

    pub fn snapshot(&self) -> WarmJobView {
        let c = self.counts();
        let done = c.cached + c.failed + c.cancelled;
        let status = if done >= self.total && c.warming == 0 {
            Phase::Done
        } else if c.warming > 0 {
            Phase::Running
        } else {
            Phase::Queued
        };
        WarmJobView {
            id: self.id.clone(),
            generation: self.generation,
            status,
            total: self.total,
            warming: c.warming,
            cached: c.cached,
            failed: c.failed,
            cancelled: c.cancelled,
            created_at: self.created_at,
        }
    }

    pub fn start_one(&self) {
        self.counts().warming += 1;
    }

    /// `(cached, total)` after one more item is cached.
    pub fn finish_cached(&self) -> (i64, i64) {
        let mut c = self.counts();
        c.cached += 1;
        c.warming -= 1;
        (c.cached, self.total)
    }

    /// `(failed, total)` after one more item fails.
    pub fn finish_failed(&self) -> (i64, i64) {
        let mut c = self.counts();
        c.failed += 1;
        c.warming -= 1;
        (c.failed, self.total)
    }

    pub fn finish_cancelled(&self) {
        let mut c = self.counts();
        c.cancelled += 1;
        c.warming -= 1;
    }

    /// An item that was cancelled before it started.
    pub fn skip_cancelled(&self) {
        self.counts().cancelled += 1;
    }

    /// `claimDone`: whether the job is finished and this is the first call to see it so. The last two items of a job can
    /// finish together and both ask; only one may announce the end.
    pub fn claim_done(&self) -> bool {
        let mut c = self.counts();
        if c.done_claimed || c.cached + c.failed + c.cancelled < self.total || c.warming != 0 {
            return false;
        }
        c.done_claimed = true;
        true
    }

    /// Sets the counters (tests).
    pub fn set_cached(&self, n: i64) {
        self.counts().cached = n;
    }
}

/// `Stats`: the scheduler's internal metrics.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Stats {
    #[serde(rename = "activeWorkers")]
    pub active_workers: i64,
    #[serde(rename = "queueDepth")]
    pub queue_depth: i64,
    #[serde(rename = "dedupHits")]
    pub dedup_hits: i64,
    /// Warm jobs deferred to avoid competing with playback.
    #[serde(rename = "playbackYields")]
    pub playback_yields: i64,
    #[serde(rename = "totalCached")]
    pub total_cached: i64,
    #[serde(rename = "totalFailed")]
    pub total_failed: i64,
    #[serde(rename = "totalCancelled")]
    pub total_cancelled: i64,
    /// Retry attempts (not first tries).
    #[serde(rename = "totalRetries")]
    pub total_retries: i64,
    /// Mean warm latency over the last 200 successes.
    #[serde(rename = "avgWarmMs")]
    pub avg_warm_ms: f64,
    #[serde(rename = "p95WarmMs")]
    pub p95_warm_ms: f64,
    #[serde(rename = "avgQueueWaitMs")]
    pub avg_queue_wait_ms: f64,
    #[serde(rename = "p95QueueWaitMs")]
    pub p95_queue_wait_ms: f64,
    /// `cached / (cached + failed)`.
    #[serde(rename = "cacheHitRatio")]
    pub cache_hit_ratio: f64,
}

/// `workItem`: one queued warm request with everything a worker needs.
pub struct WorkItem {
    pub job: std::sync::Arc<WarmJob>,
    pub track: TrackItem,
    pub token: String,
    pub mut_: String,
    pub lossless: bool,
    pub hi_res: bool,
    pub ctx: Context,
    /// Computed once at submit time.
    pub base_score: f64,
    pub enqueued_at: Instant,
}

impl Scored for WorkItem {
    fn base_score(&self) -> f64 {
        self.base_score
    }
}

/// `preWarmedEntry`: a session opened by a prefetch worker. Real playback can claim it to skip the webplayback round trip.
#[derive(Clone)]
pub struct PreWarmedEntry {
    pub session_id: String,
    pub expires_at: Instant,
    /// True when the session was opened with lossless.
    pub lossless: bool,
    /// True when it was opened for the hi-res tier (above 48 kHz).
    pub hi_res: bool,
    /// Kept so it can be warmed again on expiry.
    pub req: OpenRequest,
}

impl PreWarmedEntry {
    pub fn with_session(id: &str, expires_at: Instant) -> PreWarmedEntry {
        PreWarmedEntry {
            session_id: id.to_owned(),
            expires_at,
            lossless: false,
            hi_res: false,
            req: OpenRequest::default(),
        }
    }
}

pub const PRE_WARM_TTL: std::time::Duration = std::time::Duration::from_secs(15 * 60);
