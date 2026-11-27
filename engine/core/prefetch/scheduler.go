package prefetch

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"fmt"
	"log"
	"math"
	"regexp"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"engine/core/playback"
	"engine/internal/ring"
)

const (
	// DefaultWorkers is the number of concurrent warming goroutines.
	DefaultWorkers = 3

	// maxRetries is the number of additional attempts after the first failure.
	maxRetries = 3
)

// ── Scheduler ─────────────────────────────────────────────────────────────────

// Scheduler manages cache-warming jobs using a bounded worker pool.
// Safe for concurrent use from multiple goroutines.
type Scheduler struct {
	pm    *playback.Manager
	token func() string
	mut   func() string
	sink  EventSink

	mu         sync.RWMutex
	jobs       map[string]*WarmJob
	dedup      map[string]bool           // assetId → currently in-flight
	preWarmed  map[string]preWarmedEntry // assetId → pre-opened session (consumed on first use)
	generation atomic.Int64              // increments with each Submit call

	wq *workQueue

	// Lifetime: every job and re-warm runs under rootCtx, so Stop cancels them all.
	rootCtx   context.Context
	stopRoot  context.CancelFunc
	workerWG  sync.WaitGroup
	stopOnce  sync.Once
	rewarmSem chan struct{} // bounds concurrent background re-warms

	// Cache config set by PUT /api/v1/cache/config; zero = unlimited/default.
	prewarmLimitMB atomic.Int64
	persistLimitMB atomic.Int64
	persistTTLDays atomic.Int64

	activeWorkers  atomic.Int64
	dedupHits      atomic.Int64
	totalCached    atomic.Int64
	totalFailed    atomic.Int64
	totalCancelled atomic.Int64
	totalRetries   atomic.Int64
	playbackYields atomic.Int64 // warm jobs deferred while real playback was streaming
	latencies      *ring.Buffer // time from worker-start to opened (not streamed)
	queueWaits     *ring.Buffer // time from enqueue to worker-start
}

// NewScheduler wires a Scheduler with the given playback manager.
// token and mut are called at Submit time to capture current credentials.
// sink receives SSE lifecycle events; pass nil to disable.
func NewScheduler(pm *playback.Manager, token, mut func() string, sink EventSink, workers int) *Scheduler {
	if workers <= 0 {
		workers = DefaultWorkers
	}
	s := &Scheduler{
		pm:         pm,
		token:      token,
		mut:        mut,
		sink:       sink,
		jobs:       make(map[string]*WarmJob),
		dedup:      make(map[string]bool),
		preWarmed:  make(map[string]preWarmedEntry),
		wq:         newWorkQueue(),
		latencies:  ring.New(200),
		queueWaits: ring.New(200),
	}
	s.rootCtx, s.stopRoot = context.WithCancel(context.Background())
	s.rewarmSem = make(chan struct{}, maxConcurrentRewarms)
	for range workers {
		s.workerWG.Add(1)
		go func() {
			defer s.workerWG.Done()
			s.worker()
		}()
	}
	return s
}

// root is the context every job runs under. A Scheduler built without NewScheduler (as
// some tests do) has none and falls back to Background.
func (s *Scheduler) root() context.Context {
	if s.rootCtx != nil {
		return s.rootCtx
	}
	return context.Background()
}

// maxConcurrentRewarms caps background session re-opens. Re-warming is an optimisation;
// a burst of expired or mismatched entries must not become a burst of network calls.
const maxConcurrentRewarms = 4

// rewarmTimeout bounds one background re-open so a stalled upstream can't pin a goroutine.
const rewarmTimeout = 90 * time.Second

// Stop cancels every queued and running job, stops the workers and releases the
// pre-warmed sessions. It is safe to call more than once and returns when the workers
// have exited or after a bounded wait.
func (s *Scheduler) Stop() {
	s.stopOnce.Do(func() {
		s.stopRoot()
		s.wq.close()
		done := make(chan struct{})
		go func() { s.workerWG.Wait(); close(done) }()
		select {
		case <-done:
		case <-time.After(10 * time.Second):
			log.Printf("[prefetch] Stop: workers still running after 10s")
		}
		if s.pm != nil {
			s.ClearPreWarmed()
		}
	})
}

// CacheConfig holds user-configurable cache limits from PUT /api/v1/cache/config.
// Zero values mean unlimited/engine-default.
type CacheConfig struct {
	PrewarmLimitMB int64 `json:"prewarmLimitMB,omitempty"`
	PersistLimitMB int64 `json:"persistLimitMB,omitempty"`
	PersistTTLDays int64 `json:"persistTTLDays,omitempty"`
}

const (
	// The largest values safely convertible to bytes and time.Duration.
	MaxCacheLimitMB int64 = (1<<63 - 1) / (1024 * 1024)
	MaxCacheTTLDays int64 = (1<<63 - 1) / int64(24*time.Hour)
)

// Validate rejects negative values and values whose unit conversion would
// overflow. Zero means the engine default/unlimited value.
func (cfg CacheConfig) Validate() error {
	if cfg.PrewarmLimitMB < 0 || cfg.PrewarmLimitMB > MaxCacheLimitMB {
		return fmt.Errorf("prewarmLimitMB must be between 0 and %d", MaxCacheLimitMB)
	}
	if cfg.PersistLimitMB < 0 || cfg.PersistLimitMB > MaxCacheLimitMB {
		return fmt.Errorf("persistLimitMB must be between 0 and %d", MaxCacheLimitMB)
	}
	if cfg.PersistTTLDays < 0 || cfg.PersistTTLDays > MaxCacheTTLDays {
		return fmt.Errorf("persistTTLDays must be between 0 and %d", MaxCacheTTLDays)
	}
	return nil
}

// SetCacheConfig atomically applies user-supplied cache limits.
func (s *Scheduler) SetCacheConfig(cfg CacheConfig) {
	if cfg.PrewarmLimitMB >= 0 && cfg.PrewarmLimitMB <= MaxCacheLimitMB {
		s.prewarmLimitMB.Store(cfg.PrewarmLimitMB)
	}
	if cfg.PersistLimitMB >= 0 && cfg.PersistLimitMB <= MaxCacheLimitMB {
		s.persistLimitMB.Store(cfg.PersistLimitMB)
	}
	if cfg.PersistTTLDays >= 0 && cfg.PersistTTLDays <= MaxCacheTTLDays {
		s.persistTTLDays.Store(cfg.PersistTTLDays)
	}
}

// GetCacheConfig returns the currently applied cache config.
func (s *Scheduler) GetCacheConfig() CacheConfig {
	return CacheConfig{
		PrewarmLimitMB: s.prewarmLimitMB.Load(),
		PersistLimitMB: s.persistLimitMB.Load(),
		PersistTTLDays: s.persistTTLDays.Load(),
	}
}

// Stats returns a point-in-time snapshot of internal scheduler metrics.
func (s *Scheduler) Stats() Stats {
	avg, p95 := s.latencies.Stats()
	qAvg, qP95 := s.queueWaits.Stats()
	cached := s.totalCached.Load()
	failed := s.totalFailed.Load()
	var hitRatio float64
	if cached+failed > 0 {
		hitRatio = float64(cached) / float64(cached+failed)
	}
	return Stats{
		ActiveWorkers:  s.activeWorkers.Load(),
		QueueDepth:     s.wq.depth(),
		DedupHits:      s.dedupHits.Load(),
		PlaybackYields: s.playbackYields.Load(),
		TotalCached:    cached,
		TotalFailed:    failed,
		TotalCancelled: s.totalCancelled.Load(),
		TotalRetries:   s.totalRetries.Load(),
		AvgWarmMs:      avg,
		P95WarmMs:      p95,
		AvgQueueWaitMs: qAvg,
		P95QueueWaitMs: qP95,
		CacheHitRatio:  hitRatio,
	}
}

// Submit enqueues a context payload for background cache warming.
// Returns the job ID (202 Accepted semantics — work may not be done yet).
func (s *Scheduler) Submit(payload ContextPayload) string {
	tracks := selectTracks(payload)
	gen := s.generation.Add(1)

	ctx, cancel := context.WithCancel(s.root())
	job := &WarmJob{
		ID:         newID(),
		Generation: gen,
		Status:     PhaseQueued,
		Total:      len(tracks),
		CreatedAt:  time.Now(),
		cancel:     cancel,
	}

	if len(tracks) == 0 {
		// Nothing to warm: never registered, so it cannot leak in s.jobs
		// (checkJobDone, which prunes jobs, only runs for processed items).
		cancel()
		return job.ID
	}

	s.mu.Lock()
	s.jobs[job.ID] = job
	s.mu.Unlock()

	tok := s.token()
	mut := s.mut()

	s.emit(Event{Kind: EventJobStarted, JobID: job.ID, Generation: gen, Total: len(tracks)})

	now := time.Now()
	for _, t := range tracks {
		evicted := s.wq.push(&workItem{
			job:        job,
			track:      t,
			token:      tok,
			mut:        mut,
			lossless:   payload.Lossless,
			hiRes:      payload.Lossless && payload.HiRes,
			ctx:        ctx,
			baseScore:  scoreTrack(t),
			enqueuedAt: now,
		})
		if evicted != nil {
			evicted.job.skipCancelled()
			s.totalCancelled.Add(1)
			s.checkJobDone(evicted.job)
		}
	}
	return job.ID
}

// Status returns a snapshot of the job's current state.
func (s *Scheduler) Status(id string) (WarmJob, bool) {
	s.mu.RLock()
	j, ok := s.jobs[id]
	s.mu.RUnlock()
	if !ok {
		return WarmJob{}, false
	}
	return j.snapshot(), true
}

// Cancel stops remaining work for the given job.
func (s *Scheduler) Cancel(id string) bool {
	s.mu.RLock()
	j, ok := s.jobs[id]
	s.mu.RUnlock()
	if !ok {
		return false
	}
	j.cancel()
	s.emit(Event{Kind: EventJobCancelled, JobID: id, Generation: j.Generation})
	return true
}

// TakePreWarmed returns and removes the pre-opened session ID for assetID
// when its quality tier (AAC, lossless capped at 48 kHz, or hi-res lossless) matches the caller's request,
// allowing real playback to skip the webplayback API round-trip (~1–3 s).
// Returns ("", false) if no matching session exists or it has expired.
// A mismatched-quality or expired entry is released and a background re-warm
// is kicked off so subsequent requests benefit from a fresh session.
func (s *Scheduler) TakePreWarmed(assetID string, lossless, hiRes bool) (sessionID string, ok bool) {
	hiRes = lossless && hiRes // hi-res is a tier of lossless
	s.mu.Lock()
	entry, found := s.preWarmed[assetID]
	if found {
		delete(s.preWarmed, assetID)
	}
	s.mu.Unlock()
	if !found {
		return "", false
	}
	if time.Now().After(entry.expiresAt) {
		if s.pm != nil {
			s.pm.Release(entry.sessionID)
			go s.rewarm(entry)
		}
		return "", false
	}
	if entry.lossless != lossless || entry.hiRes != hiRes {
		// Quality mismatch — release this session; the caller will open fresh.
		// Re-warm with the correct quality so the next request can benefit.
		if s.pm != nil {
			s.pm.Release(entry.sessionID)
			newEntry := entry
			newEntry.lossless = lossless
			newEntry.hiRes = hiRes
			newEntry.req.Lossless = lossless
			newEntry.req.HiRes = hiRes
			go s.rewarm(newEntry)
		}
		return "", false
	}
	return entry.sessionID, true
}

// rewarm opens a fresh session for an expired pre-warmed entry and stores it.
func (s *Scheduler) rewarm(entry preWarmedEntry) {
	select {
	case s.rewarmSem <- struct{}{}:
		defer func() { <-s.rewarmSem }()
	default:
		return // enough re-warms already running; the next claim will try again
	}
	ctx, cancel := context.WithTimeout(s.root(), rewarmTimeout)
	defer cancel()
	req := entry.req
	req.Token = s.token()
	req.MUT = s.mut()
	req.Private = true // see warm(): prefetch must own its sessions exclusively
	sess, err := s.pm.Open(ctx, req)
	if err != nil {
		return
	}
	s.mu.Lock()
	// Only store if nothing else has already populated this slot (race-safe).
	if _, exists := s.preWarmed[entry.req.AssetID]; !exists {
		s.preWarmed[entry.req.AssetID] = preWarmedEntry{
			sessionID: sess.ID,
			expiresAt: time.Now().Add(preWarmTTL),
			lossless:  entry.req.Lossless, // must match req, or TakePreWarmed mismatches forever
			hiRes:     entry.req.Lossless && entry.req.HiRes,
			req:       entry.req,
		}
	} else {
		s.pm.Release(sess.ID)
	}
	s.mu.Unlock()
}

// PruneExpiredPreWarmed releases pre-warmed sessions that were never claimed.
// Called periodically so abandoned sessions don't linger.
func (s *Scheduler) PruneExpiredPreWarmed() {
	now := time.Now()
	s.mu.Lock()
	var ids []string
	for assetID, entry := range s.preWarmed {
		if now.After(entry.expiresAt) {
			ids = append(ids, entry.sessionID)
			delete(s.preWarmed, assetID)
		}
	}
	s.mu.Unlock()
	for _, id := range ids {
		s.pm.Release(id)
	}
}

// PrewarmCount returns the number of currently pre-warmed sessions.
func (s *Scheduler) PrewarmCount() int {
	s.mu.RLock()
	n := len(s.preWarmed)
	s.mu.RUnlock()
	return n
}

// ClearPreWarmed releases all pre-warmed sessions and removes them from the map.
func (s *Scheduler) ClearPreWarmed() {
	s.mu.Lock()
	ids := make([]string, 0, len(s.preWarmed))
	for _, entry := range s.preWarmed {
		ids = append(ids, entry.sessionID)
	}
	s.preWarmed = make(map[string]preWarmedEntry)
	s.mu.Unlock()
	for _, id := range ids {
		s.pm.Release(id)
	}
}

// ── Workers ───────────────────────────────────────────────────────────────────

// Bandwidth yielding to real playback.
//
// Apple's Android client gates next-item caching on the active period having
// stopped reading from the network (PlayerLoadControl.shouldPrepareNextPeriod-
// ForCaching ends in `return !period.isReadingFromNetwork()`). Without the
// equivalent, warming workers download segments in parallel with the stream the
// user is listening to and starve it — observed as MV segments taking 11-22 s
// and the player stalling with a 2 s buffer while a 10-track warm ran.
//
// playbackYieldCap bounds the deferral so a stream that never finishes (a stuck
// or very long download) cannot starve warming indefinitely.
const (
	playbackPollInterval = 250 * time.Millisecond
	playbackYieldCap     = 2 * time.Minute
)

// awaitPlaybackIdle blocks while real playback is pulling from the network, so
// background warming never competes with it for bandwidth. Returns early if the
// item is cancelled or the cap elapses.
func (s *Scheduler) awaitPlaybackIdle(ctx context.Context) {
	if s.pm == nil || !s.pm.IsStreaming() {
		return
	}
	deadline := time.NewTimer(playbackYieldCap)
	defer deadline.Stop()
	tick := time.NewTicker(playbackPollInterval)
	defer tick.Stop()
	s.playbackYields.Add(1)
	for {
		select {
		case <-ctx.Done():
			return
		case <-deadline.C:
			return // cap reached — proceed rather than starve
		case <-tick.C:
			if !s.pm.IsStreaming() {
				return
			}
		}
	}
}

func (s *Scheduler) worker() {
	for {
		item, ok := s.wq.pop()
		if !ok {
			return // queue closed (shutdown)
		}
		// Yield to active playback before spending bandwidth on warming.
		s.awaitPlaybackIdle(item.ctx)
		s.warm(item)
	}
}

func (s *Scheduler) warm(item *workItem) {
	job := item.job

	// Fast-path: bail if already cancelled.
	select {
	case <-item.ctx.Done():
		job.skipCancelled()
		s.totalCancelled.Add(1)
		s.checkJobDone(job)
		return
	default:
	}

	// Dedup: skip if the same asset is already warming on another worker.
	s.mu.Lock()
	if s.dedup[item.track.AssetID] {
		s.mu.Unlock()
		job.skipCancelled()
		s.dedupHits.Add(1)
		s.totalCancelled.Add(1)
		s.checkJobDone(job)
		return
	}
	s.dedup[item.track.AssetID] = true
	s.mu.Unlock()

	defer func() {
		s.mu.Lock()
		delete(s.dedup, item.track.AssetID)
		s.mu.Unlock()
	}()

	s.queueWaits.Record(time.Since(item.enqueuedAt).Milliseconds())
	job.startOne()
	s.activeWorkers.Add(1)
	defer s.activeWorkers.Add(-1)

	sf := item.track.Storefront
	if sf == "" {
		sf = "us"
	}

	startedAt := time.Now()
	var lastErr error
	for attempt := 0; attempt <= maxRetries; attempt++ {
		if attempt > 0 {
			s.totalRetries.Add(1)
			delay := time.Duration(1<<uint(attempt-1)) * time.Second
			select {
			case <-item.ctx.Done():
				job.finishCancelled()
				s.totalCancelled.Add(1)
				s.checkJobDone(job)
				return
			case <-time.After(delay):
			}
		}

		select {
		case <-item.ctx.Done():
			job.finishCancelled()
			s.totalCancelled.Add(1)
			s.checkJobDone(job)
			return
		default:
		}

		// Private: a shared Open can return the very session playback is using;
		// the scheduler later Releases pre-warmed sessions (expiry, quality
		// mismatch, cache clear), which would delete it from under playback.
		sess, err := s.pm.Open(item.ctx, playback.OpenRequest{
			AssetID:    item.track.AssetID,
			Storefront: sf,
			Token:      item.token,
			MUT:        item.mut,
			Lossless:   item.lossless,
			HiRes:      item.hiRes,
			Private:    true,
		})
		if err != nil {
			lastErr = err
			if item.ctx.Err() != nil {
				job.finishCancelled()
				s.totalCancelled.Add(1)
				s.checkJobDone(job)
				return
			}
			if !isRetryable(classifyError(err)) {
				break // permanent error — don't burn remaining retry slots
			}
			continue
		}

		// Store the pre-opened session so real playback can claim it.
		// Apple rotates access tokens in signed segment URLs between webplayback
		// API calls, so streaming to io.Discard does not benefit real playback
		// (different URL tokens → cache misses). Instead we hold the session open
		// so the real POST /api/v1/playback handler can reuse it immediately,
		// skipping its own webplayback API round-trip.
		s.mu.Lock()
		prev, hadPrev := s.preWarmed[item.track.AssetID]
		s.preWarmed[item.track.AssetID] = preWarmedEntry{
			sessionID: sess.ID,
			expiresAt: time.Now().Add(preWarmTTL),
			lossless:  item.lossless,
			hiRes:     item.hiRes,
			req: playback.OpenRequest{
				AssetID:    item.track.AssetID,
				Storefront: sf,
				Lossless:   item.lossless,
				HiRes:      item.hiRes,
			},
		}
		s.mu.Unlock()
		if hadPrev && prev.sessionID != sess.ID {
			s.pm.Release(prev.sessionID) // superseded: private, so nobody else holds it
		}

		// Guard against a cancellation that raced with the Open completion.
		select {
		case <-item.ctx.Done():
			// Job was cancelled — release the session we just opened.
			s.mu.Lock()
			if cur, ok := s.preWarmed[item.track.AssetID]; ok && cur.sessionID == sess.ID {
				delete(s.preWarmed, item.track.AssetID)
			}
			s.mu.Unlock()
			s.pm.Release(sess.ID)
			job.finishCancelled()
			s.totalCancelled.Add(1)
			s.checkJobDone(job)
			return
		default:
		}

		s.latencies.Record(time.Since(startedAt).Milliseconds())
		cached, total := job.finishCached()
		s.totalCached.Add(1)
		s.emit(Event{
			Kind:       EventTrackCached,
			JobID:      job.ID,
			Generation: job.Generation,
			AssetID:    item.track.AssetID,
			Cached:     cached,
			Total:      total,
		})
		s.checkJobDone(job)
		return
	}

	// All retries exhausted.
	failed, total := job.finishFailed()
	s.totalFailed.Add(1)
	s.emit(Event{
		Kind:       EventTrackFailed,
		JobID:      job.ID,
		Generation: job.Generation,
		AssetID:    item.track.AssetID,
		Failed:     failed,
		Total:      total,
		Reason:     classifyError(lastErr),
	})
	s.checkJobDone(job)
}

func (s *Scheduler) checkJobDone(job *WarmJob) {
	if !job.claimDone() {
		return
	}
	snap := job.snapshot()
	s.emit(Event{
		Kind:       EventJobDone,
		JobID:      job.ID,
		Generation: job.Generation,
		Total:      snap.Total,
		Cached:     snap.Cached,
		Failed:     snap.Failed,
	})
	// Prune completed job so the map stays bounded.
	s.mu.Lock()
	delete(s.jobs, job.ID)
	s.mu.Unlock()
}

func (s *Scheduler) emit(ev Event) {
	if s.sink != nil {
		s.sink(ev)
	}
}

// ── Track selection & scoring ─────────────────────────────────────────────────

func selectTracks(payload ContextPayload) []TrackItem {
	tracks := payload.Tracks
	if len(tracks) == 0 {
		return nil
	}

	reason := payload.Context.Reason
	current := payload.CurrentIndex

	switch reason {
	case "queue-change", "manual-play":
		start := current + 1
		if start < 0 {
			start = 0
		}
		if start >= len(tracks) {
			return nil
		}
		end := start + 5
		if end > len(tracks) {
			end = len(tracks)
		}
		return append([]TrackItem{}, tracks[start:end]...)

	case "hover-preview":
		return tracks[:1]

	case "startup", "album-open", "playlist-open", "radio":
		type scored struct {
			t TrackItem
			s float64
		}
		if len(tracks) > 25 {
			// O(n) top-5 selection: maintain a sorted window of 5 best via
			// insertion into a 5-element slice (inner sort is O(5) = O(1)).
			top := make([]scored, 0, 5)
			for _, t := range tracks {
				sc := scoreTrack(t)
				if len(top) < 5 || sc > top[len(top)-1].s {
					top = append(top, scored{t, sc})
					for i := len(top) - 1; i > 0 && top[i].s > top[i-1].s; i-- {
						top[i], top[i-1] = top[i-1], top[i]
					}
					if len(top) > 5 {
						top = top[:5]
					}
				}
			}
			out := make([]TrackItem, len(top))
			for i, s := range top {
				out[i] = s.t
			}
			return out
		}
		ss := make([]scored, len(tracks))
		for i, t := range tracks {
			ss[i] = scored{t, scoreTrack(t)}
		}
		sort.Slice(ss, func(a, b int) bool { return ss[a].s > ss[b].s })
		out := make([]TrackItem, len(ss))
		for i, s := range ss {
			out[i] = s.t
		}
		return out

	default:
		end := 3
		if end > len(tracks) {
			end = len(tracks)
		}
		return append([]TrackItem{}, tracks[:end]...)
	}
}

func scoreTrack(t TrackItem) float64 {
	s := t.Signals
	score := 0.0
	if s.Favorite {
		score += 0.40
	}
	dist := s.QueueDistance
	if dist < 0 {
		dist = -dist
	}
	switch {
	case dist == 0:
		score += 0.35
	case dist <= 5:
		score += 0.35 * (1.0 - float64(dist)/6.0)
	}
	score += s.ApplePopularity * 0.15
	score += math.Min(float64(s.PlayCount)/10.0, 1.0) * 0.10
	if s.RecentInteraction {
		score += 0.05
	}
	score -= math.Min(float64(s.SkipCount)/5.0, 1.0) * 0.10
	return score
}

// Status codes must stand alone: error messages carry catalog IDs such as
// 1440340123, which contain "401" as a substring.
var (
	authStatusRe     = regexp.MustCompile(`\b(401|403)\b`)
	notFoundStatusRe = regexp.MustCompile(`\b404\b`)
)

// classifyError maps an error to a stable FailReason* constant.
func classifyError(err error) string {
	if err == nil {
		return FailReasonRetryExhausted
	}
	msg := strings.ToLower(err.Error())
	switch {
	case strings.Contains(msg, "unauthorized") || strings.Contains(msg, "forbidden") ||
		authStatusRe.MatchString(msg):
		return FailReasonAuth
	case strings.Contains(msg, "not found") || notFoundStatusRe.MatchString(msg):
		return FailReasonNotFound
	case strings.Contains(msg, "timeout") || strings.Contains(msg, "deadline exceeded"):
		return FailReasonTimeout
	case strings.Contains(msg, "connection") || strings.Contains(msg, "network") ||
		strings.Contains(msg, "dial") || strings.Contains(msg, "reset by peer"):
		return FailReasonNetwork
	default:
		return FailReasonRetryExhausted
	}
}

func newID() string {
	b := make([]byte, 8)
	rand.Read(b) //nolint:errcheck
	return hex.EncodeToString(b)
}
