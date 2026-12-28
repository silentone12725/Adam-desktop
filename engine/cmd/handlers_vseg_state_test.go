package main

import (
	"bytes"
	"context"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"engine/utils/aacstream"
)

// seedVsegSession installs a producer whose output is already on disk, so the HTTP handlers can be exercised
// without starting FFmpeg. With finish set the producer counts as done (clean EOF, or failed when perr != nil).
func seedVsegSession(t *testing.T, s *APIServer, id, assetID string, fx directFixture, finish bool, perr error) (*vsegSession, *atomic.Int32) {
	t.Helper()
	spw, err := s.diskCache.BeginStreamingPut(assetID, "mv-vseg")
	if err != nil || spw == nil {
		t.Fatalf("BeginStreamingPut: %v", err)
	}
	idx := aacstream.NewMVLiveIndex()
	w := io.MultiWriter(spw, idx)
	if _, err := w.Write(fx.init); err != nil {
		t.Fatal(err)
	}
	for _, fr := range fx.frags {
		if _, err := w.Write(fr); err != nil {
			t.Fatal(err)
		}
	}
	cancelled := &atomic.Int32{}
	vs := &vsegSession{spw: spw, idx: idx, cancel: func() { cancelled.Add(1) }}
	if finish {
		idx.Finalize(spw.Written())
		vs.done = true
		vs.err = perr
	}
	state := &vsegState{base: vs, active: vs}
	s.vsegStates.Store(id, state)
	t.Cleanup(func() { s.vsegStates.Delete(id); spw.Discard() })
	return vs, cancelled
}

func TestVsegInitServesTheInitSegment(t *testing.T) {
	fx := newDirectFixture(t, 3)
	s, id := newDirectTestServer(t, &fakeVideoSource{fx: fx})
	seedVsegSession(t, s, id, "mv-test", fx, true, nil)

	rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/init", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("status %d: %s", rec.Code, rec.Body)
	}
	if !bytes.Equal(rec.Body.Bytes(), fx.init) {
		t.Fatalf("init body is %d bytes, want the %d-byte init segment", rec.Body.Len(), len(fx.init))
	}
	if rec.Header().Get("Content-Type") != "video/mp4" {
		t.Fatalf("Content-Type = %q", rec.Header().Get("Content-Type"))
	}
}

func TestVsegInitWhenTheProducerFailedOrEndedEmpty(t *testing.T) {
	fx := newDirectFixture(t, 1)
	s, id := newDirectTestServer(t, &fakeVideoSource{fx: fx})
	vs, _ := seedVsegSession(t, s, id, "mv-test", directFixture{}, false, nil)
	vs.mu.Lock()
	vs.done, vs.err = true, errors.New("ffmpeg exited")
	vs.mu.Unlock()
	if rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/init", ""); rec.Code != http.StatusInternalServerError {
		t.Fatalf("failed producer: status %d, want 500", rec.Code)
	}

	vs.mu.Lock()
	vs.err = nil
	vs.mu.Unlock()
	rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/init", "")
	if rec.Code != http.StatusNotFound || !strings.Contains(rec.Body.String(), "without init") {
		t.Fatalf("a stream that ended with no init: %d %s, want 404", rec.Code, rec.Body)
	}
}

func TestVsegInitStopsWaitingWhenTheClientLeaves(t *testing.T) {
	fx := newDirectFixture(t, 1)
	s, id := newDirectTestServer(t, &fakeVideoSource{fx: fx})
	seedVsegSession(t, s, id, "mv-test", directFixture{}, false, nil) // nothing written, never finishes

	ctx, cancel := context.WithCancel(context.Background())
	req := loopbackReq("GET", "/api/v1/playback/"+id+"/vseg/init", "").WithContext(ctx)
	req.SetPathValue("id", id)
	done := make(chan struct{})
	go func() {
		s.handlePlaybackVsegInit(httptest.NewRecorder(), req)
		close(done)
	}()
	time.Sleep(50 * time.Millisecond)
	cancel()
	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Fatal("the init handler kept waiting after its client went away")
	}
}

func TestVsegSegmentsAreServedByIndexAndBoundsAreChecked(t *testing.T) {
	fx := newDirectFixture(t, 3)
	s, id := newDirectTestServer(t, &fakeVideoSource{fx: fx})
	seedVsegSession(t, s, id, "mv-test", fx, true, nil)

	for i := range fx.frags {
		rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/seg/"+string(rune('0'+i)), "")
		if rec.Code != http.StatusOK {
			t.Fatalf("segment %d: status %d", i, rec.Code)
		}
		if !bytes.Equal(rec.Body.Bytes(), fx.frags[i]) {
			t.Fatalf("segment %d: %d bytes served, want the %d-byte fragment", i, rec.Body.Len(), len(fx.frags[i]))
		}
	}
	if rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/seg/3", ""); rec.Code != http.StatusNotFound {
		t.Fatalf("past the last fragment: status %d, want 404", rec.Code)
	}
	for _, bad := range []string{"abc", "-1", "1.5", ""} {
		rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/seg/"+bad, "")
		if bad == "" {
			if rec.Code != http.StatusNotFound { // the route needs a segment number
				t.Errorf("empty index: status %d, want 404", rec.Code)
			}
			continue
		}
		if rec.Code != http.StatusBadRequest {
			t.Errorf("index %q: status %d, want 400", bad, rec.Code)
		}
	}
}

func TestVsegSegmentOfAFailedProducerIsAnError(t *testing.T) {
	fx := newDirectFixture(t, 1)
	s, id := newDirectTestServer(t, &fakeVideoSource{fx: fx})
	seedVsegSession(t, s, id, "mv-test", directFixture{}, true, errors.New("boom"))
	if rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/seg/0", ""); rec.Code != http.StatusInternalServerError {
		t.Fatalf("status %d, want 500", rec.Code)
	}
}

func TestVsegHandlersRequireAVideoSession(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return nil }})
	sess := openSession(t, s, "audio-only")
	for _, tail := range []string{"/vseg/init", "/vseg/seg/0", "/vseg/manifest", "/vseg/seek?t=1"} {
		rec := serveAPI(s, "GET", "/api/v1/playback/"+sess.ID+tail, "")
		if rec.Code != http.StatusNotFound || !strings.Contains(rec.Body.String(), "no video stream") {
			t.Errorf("%s on an audio session: %d %s, want 404 no video stream", tail, rec.Code, rec.Body)
		}
		rec = serveAPI(s, "GET", "/api/v1/playback/nope"+tail, "")
		if rec.Code != http.StatusNotFound {
			t.Errorf("%s on an unknown session: status %d, want 404", tail, rec.Code)
		}
	}
}

func TestVsegManifest(t *testing.T) {
	fx := newDirectFixture(t, 3)
	s, id := newDirectTestServer(t, &fakeVideoSource{fx: fx})

	var empty struct {
		Frags []any `json:"frags"`
		Done  bool  `json:"done"`
		Err   bool  `json:"err"`
	}
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/manifest", "").Body.String(), &empty)
	if empty.Frags == nil || len(empty.Frags) != 0 || empty.Done || empty.Err {
		t.Fatalf("before the producer starts: %+v, want an empty-but-valid manifest", empty)
	}

	vs, _ := seedVsegSession(t, s, id, "mv-test", fx, true, nil)
	var out struct {
		Timescale uint64 `json:"timescale"`
		Frags     []any  `json:"frags"`
		Done      bool   `json:"done"`
		Err       bool   `json:"err"`
	}
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/manifest", "").Body.String(), &out)
	if len(out.Frags) != 3 || !out.Done || out.Err || out.Timescale == 0 {
		t.Fatalf("finished producer: %+v", out)
	}

	vs.mu.Lock()
	vs.err = errors.New("late failure")
	vs.mu.Unlock()
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/manifest", "").Body.String(), &out)
	if !out.Err {
		t.Fatal("a failed producer must be reported as err:true")
	}
}

func TestVsegSeekValidationAndInstantSeekFromBase(t *testing.T) {
	fx := newDirectFixture(t, 4)
	s, id := newDirectTestServer(t, &fakeVideoSource{fx: fx})

	for _, bad := range []string{"", "abc", "-1", "NaN", "Inf", "-Inf"} {
		if rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/seek?t="+bad, ""); rec.Code != http.StatusBadRequest {
			t.Errorf("t=%q: status %d, want 400", bad, rec.Code)
		}
	}

	seedVsegSession(t, s, id, "mv-test", fx, true, nil)
	var out struct {
		N      int     `json:"n"`
		T      float64 `json:"t"`
		Reinit bool    `json:"reinit"`
	}
	rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/seek?t=0.5", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("status %d: %s", rec.Code, rec.Body)
	}
	decodeJSON(t, rec.Body.String(), &out)
	if out.N != 0 || out.Reinit {
		t.Fatalf("seek inside already-indexed territory: %+v, want fragment 0 without a re-init", out)
	}
}

func TestVsegSeekDoesNotTreatAFailedProducerAsCoveringIt(t *testing.T) {
	fx := newDirectFixture(t, 4)
	s, id := newDirectTestServer(t, &fakeVideoSource{fx: fx})
	seedVsegSession(t, s, id, "mv-test", fx, true, errors.New("download broke"))
	t.Cleanup(func() { s.stopVsegSession(id) })

	rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/seek?t=3600", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("status %d: %s", rec.Code, rec.Body)
	}
	// The failed producer would answer with its last fragment; a new seek producer starts again at fragment 0.
	var out struct {
		N int `json:"n"`
	}
	decodeJSON(t, rec.Body.String(), &out)
	if out.N != 0 {
		t.Fatalf("the failed producer answered the seek: %s", rec.Body)
	}
}

func TestVsegStopCancelsProducersAndForgetsTheState(t *testing.T) {
	fx := newDirectFixture(t, 1)
	s, id := newDirectTestServer(t, &fakeVideoSource{fx: fx})
	vs, cancelled := seedVsegSession(t, s, id, "mv-test", fx, false, nil)

	seek := &vsegSession{spw: vs.spw, idx: aacstream.NewMVLiveIndex(), cancel: func() { cancelled.Add(10) }}
	state := s.vsegStateFor(id)
	state.mu.Lock()
	state.active = seek
	state.mu.Unlock()

	if rec := serveAPI(s, "DELETE", "/api/v1/playback/"+id+"/vseg", ""); rec.Code != http.StatusNoContent {
		t.Fatalf("status %d", rec.Code)
	}
	if got := cancelled.Load(); got != 11 {
		t.Fatalf("cancel tally %d: both the base (1) and the active seek (10) producer must be cancelled", got)
	}
	if s.vsegStateFor(id) != nil {
		t.Fatal("the vseg state survived a stop")
	}
	if rec := serveAPI(s, "DELETE", "/api/v1/playback/"+id+"/vseg", ""); rec.Code != http.StatusNoContent {
		t.Fatalf("stopping twice: status %d, want 204", rec.Code)
	}
}

func TestSetActiveVsegSessionReplacesOnlySeekProducers(t *testing.T) {
	fx := newDirectFixture(t, 1)
	s, id := newDirectTestServer(t, &fakeVideoSource{fx: fx})
	_, baseCancelled := seedVsegSession(t, s, id, "mv-test", fx, false, nil)

	var firstCancelled, secondCancelled atomic.Int32
	first := &vsegSession{cancel: func() { firstCancelled.Add(1) }}
	second := &vsegSession{cancel: func() { secondCancelled.Add(1) }}

	s.setActiveVsegSession(id, first)
	s.setActiveVsegSession(id, second)
	if baseCancelled.Load() != 0 {
		t.Fatal("replacing the active producer cancelled the base producer")
	}
	if firstCancelled.Load() != 1 || secondCancelled.Load() != 0 {
		t.Fatalf("seek producers cancelled: first %d, second %d; want 1 and 0", firstCancelled.Load(), secondCancelled.Load())
	}

	// A session with no state yet gets one, with the seek producer active and not cancelled.
	s.setActiveVsegSession("fresh", second)
	t.Cleanup(func() { s.vsegStates.Delete("fresh") })
	if secondCancelled.Load() != 0 || s.vsegStateFor("fresh") == nil {
		t.Fatal("installing the first producer for a session cancelled it or lost it")
	}
}

func TestVsegFinishWithErrMarksTheSessionFailedAndDiscardsTheFile(t *testing.T) {
	fx := newDirectFixture(t, 1)
	s, _ := newDirectTestServer(t, &fakeVideoSource{fx: fx})
	spw, err := s.diskCache.BeginStreamingPut("finish-err", "mv-vseg")
	if err != nil || spw == nil {
		t.Fatal(err)
	}
	vs := &vsegSession{spw: spw, idx: aacstream.NewMVLiveIndex(), cancel: func() {}}
	s.vsegFinishWithErr("x", vs, errors.New("ffmpeg start: not found"))
	vs.mu.RLock()
	defer vs.mu.RUnlock()
	if !vs.done || vs.err == nil {
		t.Fatalf("session not marked failed: done=%v err=%v", vs.done, vs.err)
	}
	if _, ok := s.diskCache.Path("finish-err", "mv-vseg"); ok {
		t.Fatal("a failed producer left a committed cache file")
	}
}

func TestVsegInitKindFlipsOnlyWhenTheKindChanges(t *testing.T) {
	st := &vsegState{}
	if st.markInitKind(false) {
		t.Fatal("the default kind is the FFmpeg init; staying on it is not a change")
	}
	if !st.markInitKind(true) {
		t.Fatal("moving to a direct init must report a change so the player re-appends it")
	}
	if st.markInitKind(true) {
		t.Fatal("repeating the same kind reported a change")
	}
	if !st.markInitKind(false) {
		t.Fatal("moving back must report a change")
	}
}

func TestStartVsegSessionFromWithoutASeekableStream(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return nil }})
	sess := openSession(t, s, "audio-only-seek")
	if _, err := s.startVsegSessionFrom(sess.ID, sess.AssetID, 5); err == nil {
		t.Fatal("a session with no video stream accepted a video seek")
	}
}

func TestLoadCachedSeekOfAMissingEntryFails(t *testing.T) {
	fx := newDirectFixture(t, 1)
	s, _ := newDirectTestServer(t, &fakeVideoSource{fx: fx})
	if _, err := s.loadCachedSeek("never-cached", "mv-vseg-seek-1.000"); err == nil {
		t.Fatal("loading a seek entry that is not on disk succeeded")
	}
}
