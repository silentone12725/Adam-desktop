package export

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"time"
)

// Enqueue adds a new export job to the queue and returns its descriptor.
func (m *Manager) Enqueue(req ExportRequest) (*ExportJob, error) {
	if req.AssetID == "" {
		return nil, fmt.Errorf("assetId is required")
	}
	if !validToolPath(req.Options.FFmpegPath, "ffmpeg") {
		return nil, fmt.Errorf("options.ffmpegPath must name an ffmpeg binary")
	}
	if !validToolPath(req.Options.VLCPath, "vlc", "cvlc") {
		return nil, fmt.Errorf("options.vlcPath must name a vlc or cvlc binary")
	}
	if err := checkToolExecutable(req.Options.FFmpegPath, "ffmpeg"); err != nil {
		return nil, fmt.Errorf("options.ffmpegPath: %w", err)
	}
	if err := checkToolExecutable(req.Options.VLCPath, "vlc", "cvlc"); err != nil {
		return nil, fmt.Errorf("options.vlcPath: %w", err)
	}
	if req.OutputDir == "" {
		req.OutputDir = defaultOutputDir()
	}
	absDir, err := normalizeOutputDir(req.OutputDir)
	if err != nil {
		return nil, err
	}
	req.OutputDir = absDir
	if err := m.checkOutputDir(req.OutputDir); err != nil {
		return nil, err
	}
	if req.Options.ArtworkSize <= 0 {
		req.Options.ArtworkSize = defaultArtworkSize
	}
	if req.Options.OverwritePolicy == "" {
		req.Options.OverwritePolicy = "skip"
	}
	if req.Options.LrcFormat == "" {
		req.Options.LrcFormat = "lrc"
	}
	if req.Options.LrcType == "" {
		req.Options.LrcType = "lyrics"
	}

	jobCtx, cancel := context.WithCancel(context.Background())
	job := &ExportJob{
		ID:         newExportID(),
		AssetID:    req.AssetID,
		Phase:      PhaseQueued,
		QueuePos:   m.seq.Add(1),
		Priority:   req.Priority,
		Title:      req.HintTitle,
		ArtistName: req.HintArtist,
		ArtworkURL: req.HintArtwork,
		CreatedAt:  time.Now(),
		UpdatedAt:  time.Now(),
		ctx:        jobCtx,
		cancel:     cancel,
	}

	// Keep credentials only in the queued work item: finished jobs can sit in
	// the list indefinitely, and Retry is given fresh tokens anyway.
	stored := req
	stored.Token, stored.MUT = "", ""
	m.mu.Lock()
	if !m.queue.Push(job.ID, &workItem{job: job, req: req, ctx: jobCtx}, req.Priority) {
		m.mu.Unlock()
		cancel()
		return nil, fmt.Errorf("export queue is closed")
	}
	m.jobs[job.ID] = job
	m.requests[job.ID] = stored
	m.mu.Unlock()

	m.emit(job, 0, "")
	return job, nil
}

// Errors returned by Prioritize.
var (
	ErrJobNotFound = errors.New("job not found")
	ErrNotQueued   = errors.New("job is not queued")
)

// Prioritize changes the priority of a queued job and returns its updated
// snapshot. A job that is already running (or finished) is never reordered.
func (m *Manager) Prioritize(id string, prio int) (*ExportJob, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	j, ok := m.jobs[id]
	if !ok {
		return nil, ErrJobNotFound
	}
	if !m.queue.Update(id, prio) {
		return nil, ErrNotQueued
	}
	j.Priority = prio
	j.UpdatedAt = time.Now()
	return m.snapshotLocked(j, m.queuePositions()), nil
}

// queuePositions maps queued job IDs to their 1-based run order, from one
// sorted snapshot of the queue.
func (m *Manager) queuePositions() map[string]int {
	snap := m.queue.Snapshot()
	pos := make(map[string]int, len(snap))
	for i, e := range snap {
		pos[e.ID] = i + 1
	}
	return pos
}

// Get returns a snapshot of a job's current state, or (nil, false) if unknown.
// Returns a copy so the caller can safely serialise it without holding the lock.
func (m *Manager) Get(id string) (*ExportJob, bool) {
	m.mu.RLock()
	defer m.mu.RUnlock()
	j, ok := m.jobs[id]
	if !ok {
		return nil, false
	}
	return m.snapshotLocked(j, m.queuePositions()), true
}

// List returns snapshots of all known jobs.
// Returns copies so callers can safely serialise them without holding the lock.
func (m *Manager) List() []*ExportJob {
	m.mu.RLock()
	defer m.mu.RUnlock()
	out := make([]*ExportJob, 0, len(m.jobs))
	pos := m.queuePositions()
	for _, j := range m.jobs {
		out = append(out, m.snapshotLocked(j, pos))
	}
	return out
}

// Cancel cancels or removes a job by id.
//   - queued:   removed from the queue immediately and marked cancelled.
//   - running:  its context is cancelled; the worker observes it and the job
//     ends in the cancelled phase. (A job the worker has just popped is
//     running: the queue no longer holds it, so Remove reports false.)
//   - terminal (done/failed/cancelled): removed from the map entirely — this
//     is what the "Clear done" button uses.
//
// Returns false if the job is not found.
func (m *Manager) Cancel(id string) bool {
	m.mu.Lock()
	j, ok := m.jobs[id]
	if !ok {
		m.mu.Unlock()
		return false
	}
	switch j.Phase {
	case PhaseDone, PhaseFailed, PhaseCancelled:
		delete(m.jobs, id)
		delete(m.requests, id)
		m.mu.Unlock()
		return true
	}
	if _, queued := m.queue.Remove(id); queued {
		j.Phase = PhaseCancelled
		j.UpdatedAt = time.Now()
		m.mu.Unlock()
		j.cancel()
		m.emit(j, 0, "")
		return true
	}
	m.mu.Unlock()
	j.cancel()
	return true
}

// Retry re-enqueues the original request for a failed or cancelled job with
// the given current credentials (stored requests carry none).
// Returns (newJob, true) on success, or (nil, false) if the job is unknown
// or not in a retryable state (failed or cancelled).
func (m *Manager) Retry(id, token, mut string) (*ExportJob, bool) {
	m.mu.RLock()
	j, ok := m.jobs[id]
	req, hasReq := m.requests[id]
	var phase Phase
	if j != nil {
		phase = j.Phase
	}
	m.mu.RUnlock()

	if !ok || !hasReq {
		return nil, false
	}
	if phase != PhaseFailed && phase != PhaseCancelled {
		return nil, false
	}
	req.Token, req.MUT = token, mut
	newJob, err := m.Enqueue(req)
	if err != nil {
		return nil, false
	}
	return newJob, true
}

func newExportID() string {
	b := make([]byte, 6)
	rand.Read(b) //nolint:errcheck
	return hex.EncodeToString(b)
}
