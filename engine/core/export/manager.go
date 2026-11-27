package export

import (
	"context"
	"errors"
	"io"
	"log"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"
	"time"

	"engine/core/playback"
	"engine/internal/pq"
)

const (
	// defaultArtworkSize is the square pixel dimension requested from Apple CDN.
	defaultArtworkSize = 3000
)

// EventSink receives export progress events.  apiserver.go injects an
// implementation that forwards them to SSE clients.
type EventSink func(ev ExportEvent)

// AudioCache is the slice of the playback disk cache that exports read from,
// so an export of a track playback already fetched (or is fetching right now)
// does not download it a second time. Implementations must only report a
// tail when a playback download for that exact asset+qualifier is actually in
// progress — never merely because a session exists.
type AudioCache interface {
	// Path returns the committed cache file for the track, if any.
	Path(assetID, qualifier string) (string, bool)
	// TailReader returns a reader over an in-progress playback download. Read
	// blocks until more bytes arrive, returns io.EOF once the producer commits
	// and a non-EOF error if it fails.
	TailReader(assetID, qualifier string) (io.ReadCloser, bool)
}

// Options configures a Manager. The zero value is valid.
type Options struct {
	// Cache, when non-nil, lets audio exports reuse bytes playback fetched.
	Cache AudioCache
	// FloorBps is the minimum export rate (bytes/s) while playback streams.
	// Zero selects the default (128 KiB/s).
	FloorBps int64
	// OutputRoots, when non-empty, confines exports: a request's OutputDir must lie
	// inside one of these directories (compared after resolving symlinks). Empty
	// means unrestricted, which is only appropriate when every caller is trusted —
	// the HTTP server sets it, because request bodies come from a web page.
	OutputRoots []string
	// MoreRoots, when non-nil, is consulted on every check for roots added after
	// start-up (the folder the user picked in a native dialog). It must read from a
	// source the web page cannot write.
	MoreRoots func() []string
}

// Manager enqueues and executes export jobs one at a time: highest priority
// first, FIFO among equal priorities. It is safe for concurrent use.
//
// A single worker is deliberate: the DRM wrapper is one process, and one
// active export keeps the bandwidth limiter's meaning simple (the maximum
// background egress rate).
type Manager struct {
	mu       sync.RWMutex
	jobs     map[string]*ExportJob
	requests map[string]ExportRequest // original request per job, for Retry — stored without credentials
	queue    *pq.Queue[*workItem]
	sink     EventSink
	manager  *playback.Manager
	cache    AudioCache // nil when the playback disk cache is disabled
	bw       *bwController
	run      func(*workItem) // test seam; nil means m.execute
	seq      atomic.Int64    // monotonically increasing enqueue counter
	roots    []string        // resolved OutputRoots
	more     func() []string // Options.MoreRoots
	confined bool            // OutputRoots was set (even if nothing resolved: then nothing is allowed)
	active   sync.WaitGroup  // the worker and every post-process goroutine, joined by Stop
}

type workItem struct {
	job *ExportJob
	req ExportRequest
	ctx context.Context
}

// NewManager creates an ExportManager that acquires media through pm and
// notifies ev on each state transition. Jobs are processed one at a time,
// highest priority first and FIFO within a priority.
func NewManager(pm *playback.Manager, ev EventSink, opts Options) *Manager {
	var roots []string
	for _, r := range opts.OutputRoots {
		if r == "" {
			continue
		}
		if real, err := resolveExisting(r); err == nil {
			roots = append(roots, real)
		}
	}
	m := &Manager{
		roots:    roots,
		more:     opts.MoreRoots,
		confined: len(opts.OutputRoots) > 0,
		jobs:     make(map[string]*ExportJob),
		requests: make(map[string]ExportRequest),
		queue:    pq.New[*workItem](),
		sink:     ev,
		manager:  pm,
		cache:    opts.Cache,
	}
	var stats fgStatsFunc
	if pm != nil {
		stats = pm.ForegroundStats
	}
	m.bw = newBWController(stats, float64(opts.FloorBps))
	m.active.Add(1)
	go func() {
		defer m.active.Done()
		m.worker()
	}()
	return m
}

// stopWait bounds how long Stop waits for running exports to end. Cancelled jobs
// stop their VLC/FFmpeg children (SIGTERM, then a kill after toolStopGrace), so
// this stays under the Electron lifecycle's kill delay; a variable so a test can
// lower it.
var stopWait = 2500 * time.Millisecond

// Stop closes the export queue, cancels every job (which also stops their VLC and
// FFmpeg children) and waits, bounded by stopWait, for the worker and every
// post-process goroutine, so no child keeps writing after the engine exits. No new
// jobs should be enqueued afterwards.
func (m *Manager) Stop() {
	m.queue.Close()
	m.mu.RLock()
	for _, j := range m.jobs {
		j.cancel()
	}
	m.mu.RUnlock()
	done := make(chan struct{})
	go func() {
		m.active.Wait()
		close(done)
	}()
	select {
	case <-done:
	case <-time.After(stopWait):
		log.Printf("export: stop timed out after %v with work still running", stopWait)
	}
}

// worker processes items one at a time, highest priority first.
func (m *Manager) worker() {
	for {
		item, ok := m.queue.Pop()
		if !ok {
			return
		}
		if m.run != nil {
			m.run(item)
			continue
		}
		m.execute(item)
	}
}

// copyFile copies src to dst through a temp file in dst's directory and renames
// it into place, so a failure never leaves a partial dst or damages an existing one.
func copyFile(src, dst string) error {
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer in.Close()
	out, err := os.CreateTemp(filepath.Dir(dst), ".am-copy-*")
	if err != nil {
		return err
	}
	name := out.Name()
	if _, err = io.Copy(out, in); err == nil {
		err = out.Sync()
	}
	if cerr := out.Close(); err == nil {
		err = cerr
	}
	if err == nil {
		err = os.Chmod(name, 0o644)
	}
	if err == nil {
		err = os.Rename(name, dst)
	}
	if err != nil {
		os.Remove(name) //nolint:errcheck
	}
	return err
}

// errFFmpegUnavailable is returned when ffmpeg is not on PATH.
var errFFmpegUnavailable = errors.New("ffmpeg not found; install ffmpeg or set FFmpegPath")
