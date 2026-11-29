package prefetch

import (
	"context"
	"errors"
	"math"
	"sync"
	"testing"
	"time"

	"engine/core/playback"
)

func TestCacheConfigValidateBounds(t *testing.T) {
	ok := []CacheConfig{{}, {PrewarmLimitMB: 1}, {PersistLimitMB: MaxCacheLimitMB}, {PersistTTLDays: MaxCacheTTLDays}}
	for _, c := range ok {
		if err := c.Validate(); err != nil {
			t.Errorf("%+v rejected: %v", c, err)
		}
	}
	bad := []CacheConfig{
		{PrewarmLimitMB: -1}, {PrewarmLimitMB: MaxCacheLimitMB + 1},
		{PersistLimitMB: -1}, {PersistLimitMB: MaxCacheLimitMB + 1},
		{PersistTTLDays: -1}, {PersistTTLDays: MaxCacheTTLDays + 1},
	}
	for _, c := range bad {
		if err := c.Validate(); err == nil {
			t.Errorf("%+v must be rejected", c)
		}
	}
}

func TestSetCacheConfigAppliesEachFieldIndependently(t *testing.T) {
	s, _ := newBlockingScheduler(1)
	defer s.Stop()
	s.SetCacheConfig(CacheConfig{PrewarmLimitMB: 10, PersistLimitMB: 20, PersistTTLDays: 3})
	if got := s.GetCacheConfig(); got != (CacheConfig{PrewarmLimitMB: 10, PersistLimitMB: 20, PersistTTLDays: 3}) {
		t.Fatalf("config = %+v", got)
	}
	// An out-of-range field is ignored without discarding the valid ones next to it.
	s.SetCacheConfig(CacheConfig{PrewarmLimitMB: -5, PersistLimitMB: 99, PersistTTLDays: MaxCacheTTLDays + 1})
	if got := s.GetCacheConfig(); got != (CacheConfig{PrewarmLimitMB: 10, PersistLimitMB: 99, PersistTTLDays: 3}) {
		t.Fatalf("config after a partly invalid update = %+v", got)
	}
}

func TestStatsReportsCountersAndHitRatio(t *testing.T) {
	s, _ := newBlockingScheduler(1)
	defer s.Stop()
	if st := s.Stats(); st.CacheHitRatio != 0 {
		t.Fatalf("no results yet: ratio = %v", st.CacheHitRatio)
	}
	s.totalCached.Store(3)
	s.totalFailed.Store(1)
	s.totalCancelled.Store(2)
	s.totalRetries.Store(4)
	s.dedupHits.Store(5)
	s.playbackYields.Store(6)
	st := s.Stats()
	if st.TotalCached != 3 || st.TotalFailed != 1 || st.TotalCancelled != 2 || st.TotalRetries != 4 || st.DedupHits != 5 || st.PlaybackYields != 6 {
		t.Fatalf("stats = %+v", st)
	}
	if st.CacheHitRatio != 0.75 {
		t.Fatalf("ratio = %v, want 0.75", st.CacheHitRatio)
	}
}

func payload(reason string, current, n int) ContextPayload {
	var p ContextPayload
	p.Context.Reason = reason
	p.CurrentIndex = current
	for i := 0; i < n; i++ {
		p.Tracks = append(p.Tracks, TrackItem{AssetID: string(rune('a' + i%26)), Signals: TrackSignals{PlayCount: i}})
	}
	return p
}

func ids(ts []TrackItem) string {
	out := ""
	for _, t := range ts {
		out += t.AssetID
	}
	return out
}

func TestSelectTracksByReason(t *testing.T) {
	if got := selectTracks(payload("queue-change", 0, 0)); got != nil {
		t.Fatalf("empty payload: %v", got)
	}
	// The next five after the current item.
	if got := ids(selectTracks(payload("queue-change", 1, 10))); got != "cdefg" {
		t.Fatalf("queue-change window = %q", got)
	}
	if got := ids(selectTracks(payload("manual-play", 7, 10))); got != "ij" {
		t.Fatalf("a short tail = %q", got)
	}
	if got := selectTracks(payload("queue-change", 9, 10)); got != nil {
		t.Fatalf("current is the last track: %v", got)
	}
	if got := ids(selectTracks(payload("queue-change", -7, 3))); got != "abc" {
		t.Fatalf("a negative index starts at 0, got %q", got)
	}
	if got := ids(selectTracks(payload("hover-preview", 0, 5))); got != "a" {
		t.Fatalf("hover-preview = %q", got)
	}
	if got := ids(selectTracks(payload("something-else", 0, 8))); got != "abc" {
		t.Fatalf("default takes the first three, got %q", got)
	}
	if got := ids(selectTracks(payload("", 0, 2))); got != "ab" {
		t.Fatalf("default with fewer than three = %q", got)
	}
}

func TestSelectTracksReturnsACopyWhereItSlices(t *testing.T) {
	p := payload("queue-change", 0, 8)
	got := selectTracks(p)
	got[0].AssetID = "ZZ"
	if p.Tracks[1].AssetID == "ZZ" {
		t.Fatal("the result must not alias the caller's slice")
	}
}

func TestSelectTracksRanksByScoreForOpenReasons(t *testing.T) {
	p := payload("album-open", 0, 6)
	p.Tracks[3].Signals.Favorite = true
	p.Tracks[1].Signals.ExplicitSelection = true
	got := selectTracks(p)
	if len(got) != 6 {
		t.Fatalf("up to 25 tracks all come back, got %d", len(got))
	}
	if got[0].AssetID != p.Tracks[3].AssetID {
		t.Fatalf("a favourite must rank first, got %q", got[0].AssetID)
	}
	for i := 1; i < len(got); i++ {
		if scoreTrack(got[i]) > scoreTrack(got[i-1]) {
			t.Fatalf("not sorted by descending score at %d", i)
		}
	}
}

func TestSelectTracksKeepsTheTopFiveOfALongList(t *testing.T) {
	p := payload("playlist-open", 0, 60)
	for i := range p.Tracks {
		p.Tracks[i].AssetID = string(rune(0x100 + i))
		p.Tracks[i].Signals.PlayCount = 0
	}
	best := []int{50, 7, 33, 21, 58}
	for _, i := range best {
		p.Tracks[i].Signals.Favorite = true
		p.Tracks[i].Signals.ApplePopularity = float64(i) / 100
	}
	got := selectTracks(p)
	if len(got) != 5 {
		t.Fatalf("a long list is cut to 5, got %d", len(got))
	}
	want := map[string]bool{}
	for _, i := range best {
		want[p.Tracks[i].AssetID] = true
	}
	for _, g := range got {
		if !want[g.AssetID] {
			t.Fatalf("track %q is not one of the five best", g.AssetID)
		}
	}
	for i := 1; i < len(got); i++ {
		if scoreTrack(got[i]) > scoreTrack(got[i-1]) {
			t.Fatal("the five must come back best first")
		}
	}
}

func TestScoreTrackComponents(t *testing.T) {
	near := func(a, b float64) bool { return math.Abs(a-b) < 1e-9 }
	if s := scoreTrack(TrackItem{}); !near(s, 0.35) {
		t.Fatalf("queue distance 0 alone = %v, want 0.35", s)
	}
	far := TrackItem{Signals: TrackSignals{QueueDistance: 9}}
	if s := scoreTrack(far); s != 0 {
		t.Fatalf("beyond five away scores nothing for distance, got %v", s)
	}
	back := TrackItem{Signals: TrackSignals{QueueDistance: -2}}
	fwd := TrackItem{Signals: TrackSignals{QueueDistance: 2}}
	if scoreTrack(back) != scoreTrack(fwd) {
		t.Fatal("distance is symmetric")
	}
	fav := TrackItem{Signals: TrackSignals{QueueDistance: 9, Favorite: true}}
	if s := scoreTrack(fav); !near(s, 0.40) {
		t.Fatalf("favourite = %v", s)
	}
	plays := TrackItem{Signals: TrackSignals{QueueDistance: 9, PlayCount: 1000}}
	if s := scoreTrack(plays); !near(s, 0.10) {
		t.Fatalf("play count is capped, got %v", s)
	}
	skips := TrackItem{Signals: TrackSignals{QueueDistance: 9, SkipCount: 1000}}
	if s := scoreTrack(skips); !near(s, -0.10) {
		t.Fatalf("skip penalty is capped, got %v", s)
	}
	recent := TrackItem{Signals: TrackSignals{QueueDistance: 9, RecentInteraction: true}}
	if s := scoreTrack(recent); !near(s, 0.05) {
		t.Fatalf("recent interaction = %v", s)
	}
}

func TestClassifyErrorCategories(t *testing.T) {
	cases := []struct {
		err  error
		want string
	}{
		{nil, FailReasonRetryExhausted},
		{errors.New("HTTP 401 from upstream"), FailReasonAuth},
		{errors.New("Forbidden"), FailReasonAuth},
		{errors.New("catalog item not found"), FailReasonNotFound},
		{errors.New("status 404"), FailReasonNotFound},
		{context.DeadlineExceeded, FailReasonTimeout},
		{errors.New("read: connection reset by peer"), FailReasonNetwork},
		{errors.New("dial tcp: lookup failed"), FailReasonNetwork},
		{errors.New("something odd"), FailReasonRetryExhausted},
	}
	for _, c := range cases {
		if got := classifyError(c.err); got != c.want {
			t.Errorf("classifyError(%v) = %s, want %s", c.err, got, c.want)
		}
	}
}

func TestIsRetryable(t *testing.T) {
	for _, r := range []string{FailReasonNetwork, FailReasonTimeout, FailReasonRetryExhausted, FailReasonCancelled} {
		if !isRetryable(r) {
			t.Errorf("%s should be retried", r)
		}
	}
	for _, r := range []string{FailReasonAuth, FailReasonNotFound} {
		if isRetryable(r) {
			t.Errorf("%s is permanent", r)
		}
	}
}

func TestWarmJobAccountingAndSnapshot(t *testing.T) {
	j := &WarmJob{ID: "j", Total: 3}
	if st := j.snapshot().Status; st != PhaseQueued {
		t.Fatalf("fresh job = %s", st)
	}
	j.startOne()
	if st := j.snapshot().Status; st != PhaseRunning {
		t.Fatalf("a job with work in flight = %s", st)
	}
	if c, total := j.finishCached(); c != 1 || total != 3 {
		t.Fatalf("finishCached = %d/%d", c, total)
	}
	j.startOne()
	if f, total := j.finishFailed(); f != 1 || total != 3 {
		t.Fatalf("finishFailed = %d/%d", f, total)
	}
	if j.claimDone() {
		t.Fatal("one item is still outstanding")
	}
	j.startOne()
	j.finishCancelled()
	snap := j.snapshot()
	if snap.Status != PhaseDone || snap.Cached != 1 || snap.Failed != 1 || snap.Cancelled != 1 || snap.Warming != 0 {
		t.Fatalf("snapshot = status %s cached %d failed %d cancelled %d warming %d", snap.Status, snap.Cached, snap.Failed, snap.Cancelled, snap.Warming)
	}
	if !j.claimDone() {
		t.Fatal("the first caller sees the end")
	}
	if j.claimDone() {
		t.Fatal("the end is announced once")
	}
	j2 := &WarmJob{Total: 2}
	j2.skipCancelled()
	j2.skipCancelled()
	if !j2.claimDone() {
		t.Fatal("skipped items count toward completion")
	}
}

func TestStatusAndCancelOfARunningJob(t *testing.T) {
	prov := &blockingProvider{started: make(chan struct{}, 8)}
	var mu sync.Mutex
	var kinds []EventKind
	sink := func(ev Event) { mu.Lock(); kinds = append(kinds, ev.Kind); mu.Unlock() }
	s := NewScheduler(playback.NewWithProvider(prov), func() string { return "t" }, func() string { return "m" }, sink, 1)
	defer s.Stop()

	if _, ok := s.Status("nope"); ok {
		t.Fatal("an unknown job has no status")
	}
	if s.Cancel("nope") {
		t.Fatal("cancelling an unknown job must report false")
	}

	id := s.Submit(payload("queue-change", 0, 4))
	select {
	case <-prov.started:
	case <-time.After(3 * time.Second):
		t.Fatal("the worker never started")
	}
	snap, ok := s.Status(id)
	if !ok || snap.Total != 3 || snap.Status == PhaseDone {
		t.Fatalf("status = %s total %d, ok=%v", snap.Status, snap.Total, ok)
	}
	if !s.Cancel(id) {
		t.Fatal("Cancel of a live job must report true")
	}
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		if _, live := s.Status(id); !live {
			break
		}
		time.Sleep(5 * time.Millisecond)
	}
	if _, live := s.Status(id); live {
		t.Fatal("a cancelled job must finish and be pruned")
	}
	mu.Lock()
	defer mu.Unlock()
	seen := map[EventKind]bool{}
	for _, k := range kinds {
		seen[k] = true
	}
	if !seen[EventJobStarted] || !seen[EventJobCancelled] {
		t.Fatalf("events = %v", kinds)
	}
}

func TestSubmitWithNoTracksRegistersNothing(t *testing.T) {
	s, _ := newBlockingScheduler(1)
	defer s.Stop()
	id := s.Submit(ContextPayload{})
	if id == "" {
		t.Fatal("a job id is still returned")
	}
	if _, ok := s.Status(id); ok {
		t.Fatal("an empty job must not be registered")
	}
}

func TestPrewarmCountAndClear(t *testing.T) {
	s, _ := newBlockingScheduler(1)
	defer s.Stop()
	if s.PrewarmCount() != 0 {
		t.Fatal("starts empty")
	}
	s.mu.Lock()
	s.preWarmed["a"] = preWarmedEntry{sessionID: "s1"}
	s.preWarmed["b"] = preWarmedEntry{sessionID: "s2"}
	s.mu.Unlock()
	if s.PrewarmCount() != 2 {
		t.Fatalf("count = %d", s.PrewarmCount())
	}
	s.ClearPreWarmed()
	if s.PrewarmCount() != 0 {
		t.Fatal("ClearPreWarmed must empty the map")
	}
}

func TestAwaitPlaybackIdleReturnsImmediatelyWithoutPlayback(t *testing.T) {
	s := &Scheduler{}
	done := make(chan struct{})
	go func() { s.awaitPlaybackIdle(context.Background()); close(done) }()
	select {
	case <-done:
	case <-time.After(time.Second):
		t.Fatal("with no playback manager there is nothing to yield to")
	}
	s2, _ := newBlockingScheduler(1)
	defer s2.Stop()
	done2 := make(chan struct{})
	go func() { s2.awaitPlaybackIdle(context.Background()); close(done2) }()
	select {
	case <-done2:
	case <-time.After(time.Second):
		t.Fatal("an idle playback manager must not delay warming")
	}
	if s2.playbackYields.Load() != 0 {
		t.Fatal("no yield may be counted when playback is idle")
	}
}
