package prefetch

import (
	"context"
	"sync"
	"time"

	"engine/core/playback"
)

// ── Fail reasons ──────────────────────────────────────────────────────────────

// Stable reason codes included in EventTrackFailed for logging and future UI.
const (
	FailReasonNetwork        = "NETWORK"
	FailReasonTimeout        = "TIMEOUT"
	FailReasonAuth           = "AUTH"
	FailReasonNotFound       = "NOT_FOUND"
	FailReasonRetryExhausted = "RETRY_EXHAUSTED"
	FailReasonCancelled      = "CANCELLED"
)

// ── Public types ──────────────────────────────────────────────────────────────

// EventSink receives prefetch lifecycle events for forwarding to SSE clients.
type EventSink func(ev Event)

// EventKind classifies a prefetch SSE event.
type EventKind string

const (
	EventJobStarted   EventKind = "prefetch.started"
	EventTrackCached  EventKind = "prefetch.cached"
	EventTrackFailed  EventKind = "prefetch.failed"
	EventJobDone      EventKind = "prefetch.done"
	EventJobCancelled EventKind = "prefetch.cancelled"
)

// Event is forwarded to SSE clients.  Kind is also used as the SSE event-name
// field so clients can subscribe to specific event types directly.
type Event struct {
	Kind       EventKind `json:"kind"`
	JobID      string    `json:"jobId"`
	Generation int64     `json:"generation"` // increments per Submit; lets clients discard stale events
	AssetID    string    `json:"assetId,omitempty"`
	Total      int       `json:"total,omitempty"`
	Cached     int       `json:"cached,omitempty"`
	Failed     int       `json:"failed,omitempty"`
	Reason     string    `json:"reason,omitempty"` // set on prefetch.failed
}

// TrackSignals are UI-derived hints sent alongside each track.
type TrackSignals struct {
	Favorite          bool    `json:"favorite"`
	ApplePopularity   float64 `json:"applePopularity"`
	PlayCount         int     `json:"playCount"`
	SkipCount         int     `json:"skipCount"`
	LastPlayed        int64   `json:"lastPlayed"`
	QueueDistance     int     `json:"queueDistance"`
	Visible           bool    `json:"visible"`
	ExplicitSelection bool    `json:"explicitSelection"`
	RecentInteraction bool    `json:"recentInteraction"`
}

// TrackMetadata contains immutable facts about a track (e.g. track number).
type TrackMetadata struct {
	AlbumTrackIndex int `json:"albumTrackIndex"`
}

// TrackItem describes one track in a context payload.
type TrackItem struct {
	AssetID    string        `json:"assetId"`
	Storefront string        `json:"storefront"`
	Metadata   TrackMetadata `json:"metadata"`
	Signals    TrackSignals  `json:"signals"`
}

// ContextPayload is the decoded body of PUT /api/v1/playback/context.
type ContextPayload struct {
	Context struct {
		Type   string `json:"type"`
		ID     string `json:"id"`
		Reason string `json:"reason"`
	} `json:"context"`
	CurrentIndex int         `json:"currentIndex"`
	Tracks       []TrackItem `json:"tracks"`
	Lossless     bool        `json:"lossless"` // true when the renderer has lossless DRM + quality pref
	HiRes        bool        `json:"hiRes"`    // with Lossless: the Hi-Res tier is chosen; false caps ALAC at 48 kHz
}

// Phase describes the lifecycle state of a warm job.
type Phase string

const (
	PhaseQueued    Phase = "queued"
	PhaseRunning   Phase = "running"
	PhaseDone      Phase = "done"
	PhaseCancelled Phase = "cancelled"
)

// WarmJob is the public view of a cache-warming job.
type WarmJob struct {
	ID         string    `json:"jobId"`
	Generation int64     `json:"generation"`
	Status     Phase     `json:"status"`
	Total      int       `json:"total"`
	Warming    int       `json:"warming"`
	Cached     int       `json:"cached"`
	Failed     int       `json:"failed"`
	Cancelled  int       `json:"cancelled"`
	CreatedAt  time.Time `json:"createdAt"`

	cancel      func()
	mu          sync.Mutex
	doneClaimed bool // the job's end has been announced (guarded by mu)
}

func (j *WarmJob) snapshot() WarmJob {
	j.mu.Lock()
	id, gen, total, warming := j.ID, j.Generation, j.Total, j.Warming
	cached, failed, cancelled, createdAt := j.Cached, j.Failed, j.Cancelled, j.CreatedAt
	j.mu.Unlock()

	done := cached + failed + cancelled
	var status Phase
	switch {
	case done >= total && warming == 0:
		status = PhaseDone
	case warming > 0:
		status = PhaseRunning
	default:
		status = PhaseQueued
	}
	// Construct a fresh value — mu and cancel are intentionally left zero.
	return WarmJob{
		ID: id, Generation: gen, Status: status,
		Total: total, Warming: warming,
		Cached: cached, Failed: failed, Cancelled: cancelled,
		CreatedAt: createdAt,
	}
}

func (j *WarmJob) startOne() {
	j.mu.Lock()
	j.Warming++
	j.mu.Unlock()
}

func (j *WarmJob) finishCached() (cached, total int) {
	j.mu.Lock()
	j.Cached++
	j.Warming--
	cached, total = j.Cached, j.Total
	j.mu.Unlock()
	return
}

func (j *WarmJob) finishFailed() (failed, total int) {
	j.mu.Lock()
	j.Failed++
	j.Warming--
	failed, total = j.Failed, j.Total
	j.mu.Unlock()
	return
}

func (j *WarmJob) finishCancelled() {
	j.mu.Lock()
	j.Cancelled++
	j.Warming--
	j.mu.Unlock()
}

func (j *WarmJob) skipCancelled() {
	j.mu.Lock()
	j.Cancelled++
	j.mu.Unlock()
}

// claimDone reports whether the job is finished and this is the first call to see it so: the last two
// items of a job can finish together and both call checkJobDone, and only one may announce the end.
func (j *WarmJob) claimDone() bool {
	j.mu.Lock()
	defer j.mu.Unlock()
	if j.doneClaimed || j.Cached+j.Failed+j.Cancelled < j.Total || j.Warming != 0 {
		return false
	}
	j.doneClaimed = true
	return true
}

// Stats holds internal scheduler metrics for observability.
type Stats struct {
	ActiveWorkers  int64   `json:"activeWorkers"`
	QueueDepth     int     `json:"queueDepth"`
	DedupHits      int64   `json:"dedupHits"`
	PlaybackYields int64   `json:"playbackYields"` // warm jobs deferred to avoid competing with playback
	TotalCached    int64   `json:"totalCached"`
	TotalFailed    int64   `json:"totalFailed"`
	TotalCancelled int64   `json:"totalCancelled"`
	TotalRetries   int64   `json:"totalRetries"`   // retry attempts (not first tries)
	AvgWarmMs      float64 `json:"avgWarmMs"`      // mean warm latency over last 200 successes
	P95WarmMs      float64 `json:"p95WarmMs"`      // 95th-percentile warm latency
	AvgQueueWaitMs float64 `json:"avgQueueWaitMs"` // mean time from enqueue to worker-start
	P95QueueWaitMs float64 `json:"p95QueueWaitMs"` // 95th-percentile queue wait
	CacheHitRatio  float64 `json:"cacheHitRatio"`  // cached / (cached + failed)
}

// isRetryable reports whether an error with the given reason code is worth
// retrying.  AUTH and NOT_FOUND are permanent; retrying them wastes workers.
func isRetryable(reason string) bool {
	return reason != FailReasonAuth && reason != FailReasonNotFound
}

// workItem is one queued warm request, carrying everything a worker needs to
// process it without further lookups.
type workItem struct {
	job        *WarmJob
	track      TrackItem
	token      string
	mut        string
	lossless   bool
	hiRes      bool
	ctx        context.Context
	baseScore  float64   // computed once at Submit time via scoreTrack
	enqueuedAt time.Time // for aging calculation
}

// preWarmedEntry holds a session opened by a prefetch worker.
// Real playback can claim it to skip the webplayback API round-trip entirely.
type preWarmedEntry struct {
	sessionID string
	expiresAt time.Time
	lossless  bool                 // true when the session was opened with Lossless=true
	hiRes     bool                 // true when it was opened for the Hi-Res tier (above 48 kHz)
	req       playback.OpenRequest // stored so we can re-warm on expiry
}

const preWarmTTL = 15 * time.Minute
