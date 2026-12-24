package prefetch

import (
	"context"
	"errors"
	"sync"
	"testing"
	"time"

	"engine/core/media"
	"engine/core/playback"
)

// scriptProvider fails the first len(errs) opens with those errors, then succeeds.
type scriptProvider struct {
	mu     sync.Mutex
	errs   []error
	opens  int
	during func()
}

func (p *scriptProvider) Open(ctx context.Context, req media.OpenRequest) (*media.Session, error) {
	p.mu.Lock()
	p.opens++
	var err error
	if len(p.errs) > 0 {
		err, p.errs = p.errs[0], p.errs[1:]
	}
	during := p.during
	p.mu.Unlock()
	if during != nil {
		during()
	}
	if err != nil {
		return nil, err
	}
	return okProvider{}.Open(ctx, req)
}

func (p *scriptProvider) count() int {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.opens
}

func scripted(t *testing.T, p *scriptProvider) (*Scheduler, *playback.Manager, chan Event) {
	t.Helper()
	events := make(chan Event, 64)
	pm := playback.NewWithProvider(p)
	s := NewScheduler(pm, func() string { return "t" }, func() string { return "m" }, func(e Event) { events <- e }, 1)
	t.Cleanup(s.Stop)
	return s, pm, events
}

func oneTrack(asset string) ContextPayload {
	var p ContextPayload
	p.Context.Reason = "album-open"
	p.Tracks = []TrackItem{{AssetID: asset}}
	return p
}

func awaitEvent(t *testing.T, events chan Event, kind EventKind) Event {
	t.Helper()
	timeout := time.After(10 * time.Second)
	for {
		select {
		case e := <-events:
			if e.Kind == kind {
				return e
			}
		case <-timeout:
			t.Fatalf("no %s event", kind)
		}
	}
}

func TestTransientFailureIsRetried(t *testing.T) {
	p := &scriptProvider{errs: []error{errors.New("connection refused")}}
	s, _, events := scripted(t, p)
	s.Submit(oneTrack("R"))
	if e := awaitEvent(t, events, EventTrackCached); e.AssetID != "R" || e.Cached != 1 {
		t.Errorf("event = %+v", e)
	}
	if p.count() != 2 || s.Stats().TotalRetries != 1 {
		t.Errorf("opens %d, retries %d", p.count(), s.Stats().TotalRetries)
	}
}

func TestPermanentFailureIsNotRetried(t *testing.T) {
	p := &scriptProvider{errs: []error{errors.New("HTTP 404 not found"), errors.New("HTTP 404 not found")}}
	s, _, events := scripted(t, p)
	s.Submit(oneTrack("P"))
	if e := awaitEvent(t, events, EventTrackFailed); e.Reason != FailReasonNotFound || e.Failed != 1 {
		t.Errorf("event = %+v", e)
	}
	if done := awaitEvent(t, events, EventJobDone); done.Failed != 1 {
		t.Errorf("done = %+v", done)
	}
	if p.count() != 1 || s.PrewarmCount() != 0 {
		t.Errorf("opens %d, prewarmed %d", p.count(), s.PrewarmCount())
	}
}

func TestCancelDuringBackoffAndDuringOpen(t *testing.T) {
	p := &scriptProvider{errs: []error{errors.New("connection refused"), errors.New("connection refused")}}
	s, _, events := scripted(t, p)
	id := s.Submit(oneTrack("B"))
	for deadline := time.Now().Add(3 * time.Second); p.count() == 0 && time.Now().Before(deadline); {
		time.Sleep(time.Millisecond)
	}
	s.Cancel(id)
	awaitEvent(t, events, EventJobDone)
	if p.count() != 1 {
		t.Errorf("opens after cancel = %d", p.count())
	}

	// cancelled while the open succeeds: the session must be released, not kept
	var jobID string
	var mu sync.Mutex
	p2 := &scriptProvider{}
	s2, _, events2 := scripted(t, p2)
	release := make(chan struct{})
	p2.during = func() {
		<-release
		mu.Lock()
		defer mu.Unlock()
		s2.Cancel(jobID)
	}
	mu.Lock()
	jobID = s2.Submit(oneTrack("C"))
	mu.Unlock()
	close(release)
	awaitEvent(t, events2, EventJobDone)
	if s2.PrewarmCount() != 0 {
		t.Error("a cancelled job left a pre-warmed session")
	}
	if s2.Cancel("nope") {
		t.Error("cancelled an unknown job")
	}
}

// A second warm of the same asset replaces, and releases, the first session.
func TestSupersededSessionIsReleased(t *testing.T) {
	s, pm, events := scripted(t, &scriptProvider{})
	s.Submit(oneTrack("S"))
	awaitEvent(t, events, EventJobDone)
	first := waitPreWarmed(t, s, "S").sessionID
	s.Submit(oneTrack("S"))
	awaitEvent(t, events, EventJobDone)
	second := waitPreWarmed(t, s, "S").sessionID
	if first == second {
		t.Fatal("same session")
	}
	if _, held := pm.GetSession(first); held {
		t.Error("superseded session still held")
	}
}

func TestExpiryAndMismatchReWarm(t *testing.T) {
	s, _, events := scripted(t, &scriptProvider{})
	s.Submit(oneTrack("E"))
	awaitEvent(t, events, EventJobDone)
	old := waitPreWarmed(t, s, "E")

	// asked for another quality: refused now, opened afresh in that quality
	if _, ok := s.TakePreWarmed("E", true, true); ok {
		t.Fatal("mismatched quality was handed out")
	}
	renewed := waitPreWarmed(t, s, "E")
	if !renewed.lossless || !renewed.hiRes || renewed.sessionID == old.sessionID {
		t.Errorf("renewed = %+v", renewed)
	}

	s.mu.Lock()
	renewed.expiresAt = time.Now().Add(-time.Second)
	s.preWarmed["E"] = renewed
	s.mu.Unlock()
	if _, ok := s.TakePreWarmed("E", true, true); ok {
		t.Fatal("expired session handed out")
	}
	fresh := waitPreWarmed(t, s, "E")
	if fresh.sessionID == renewed.sessionID || !fresh.hiRes {
		t.Errorf("fresh = %+v", fresh)
	}

	// prune drops only what has expired
	s.mu.Lock()
	s.preWarmed["old"] = preWarmedEntry{sessionID: "gone", expiresAt: time.Now().Add(-time.Second)}
	s.mu.Unlock()
	s.PruneExpiredPreWarmed()
	if s.PrewarmCount() != 1 {
		t.Errorf("count = %d", s.PrewarmCount())
	}

	// a re-warm that finds the slot taken drops its own session; one that fails stores nothing
	s.rewarm(fresh)
	if got := waitPreWarmed(t, s, "E"); got.sessionID != fresh.sessionID {
		t.Error("an occupied slot was overwritten")
	}
}

func TestRewarmFailureStoresNothing(t *testing.T) {
	s, _, _ := scripted(t, &scriptProvider{errs: []error{errors.New("HTTP 401")}})
	s.rewarm(preWarmedEntry{req: playback.OpenRequest{AssetID: "F", Storefront: "us"}})
	if s.PrewarmCount() != 0 {
		t.Error("a failed re-warm stored a session")
	}
}

func TestDuplicateAssetInFlightIsSkipped(t *testing.T) {
	s, _, events := scripted(t, &scriptProvider{})
	s.mu.Lock()
	s.dedup["D"] = true
	s.mu.Unlock()
	s.Submit(oneTrack("D"))
	awaitEvent(t, events, EventJobDone)
	if s.Stats().DedupHits != 1 || s.PrewarmCount() != 0 {
		t.Errorf("stats = %+v", s.Stats())
	}
}
