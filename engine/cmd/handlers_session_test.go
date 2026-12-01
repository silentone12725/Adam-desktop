package main

import (
	"context"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"engine/core/diskcache"
	"engine/core/media"
	"engine/core/pipeline"
	"engine/core/playback"
	"engine/internal/ring"
)

// songProvider opens an AAC "song" session whose audio is produced by stream.
type songProvider struct{ stream func(io.Writer) error }

func (p songProvider) Open(context.Context, media.OpenRequest) (*media.Session, error) {
	return &media.Session{Kind: "song", Tracks: []media.Track{{
		Kind: pipeline.KindAudio, Codec: pipeline.CodecAAC,
		Open: func(context.Context) (*pipeline.Stream, error) {
			return &pipeline.Stream{Kind: pipeline.KindAudio, Source: mvAudioTestSource(p.stream)}, nil
		},
	}}}, nil
}

// errProvider fails every open with err.
type errProvider struct{ err error }

func (p errProvider) Open(context.Context, media.OpenRequest) (*media.Session, error) {
	return nil, p.err
}

func newSessionServer(t *testing.T, p media.Provider) *APIServer {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	dc, err := diskcache.New(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	return &APIServer{
		pm:          playback.NewWithProvider(p),
		events:      newTestBus(),
		diskCache:   dc,
		shutdownCtx: ctx,
		openLatency: ring.New(10),
		openCB:      newCircuitBreaker(3, time.Minute),
	}
}

func openSession(t *testing.T, s *APIServer, asset string) *playback.Session {
	t.Helper()
	sess, err := s.pm.Open(context.Background(), playback.OpenRequest{AssetID: asset})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { s.pm.Release(sess.ID) })
	return sess
}

func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(5 * time.Millisecond)
	}
	t.Fatalf("timed out waiting for %s", what)
}

func TestParseRangeStart(t *testing.T) {
	for in, want := range map[string]int64{
		"bytes=0-":         0,
		"bytes=1234-":      1234,
		"bytes=1000-2000":  1000,
		"bytes=-500":       0,
		"bytes=abc-":       0,
		"items=5-":         0,
		"":                 0,
		"bytes=":           0,
		"bytes=9999999999": 9999999999,
	} {
		if got := parseRangeStart(in); got != want {
			t.Errorf("parseRangeStart(%q) = %d, want %d", in, got, want)
		}
	}
}

func TestFirstByteWriterSetHeaderOnlyBeforeTheFirstByte(t *testing.T) {
	rec := httptest.NewRecorder()
	b := &firstByteWriter{w: rec, ct: "audio/mp4"}
	b.SetHeader("X-Early", "yes")
	if _, err := b.Write([]byte("x")); err != nil {
		t.Fatal(err)
	}
	b.SetHeader("X-Late", "no")
	if rec.Header().Get("X-Early") != "yes" {
		t.Fatal("a header set before the first byte was lost")
	}
	if rec.Header().Get("X-Late") != "" {
		t.Fatal("a header set after the headers were committed must be ignored")
	}
	if rec.Code != http.StatusOK || rec.Header().Get("Content-Type") != "audio/mp4" || rec.Header().Get("Accept-Ranges") != "none" {
		t.Fatalf("committed response: %d %v", rec.Code, rec.Header())
	}
}

// ── POST /api/v1/playback ────────────────────────────────────────────────────

func TestCreatePlaybackValidation(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return nil }})
	for name, c := range map[string]struct {
		body string
		want int
	}{
		"not json":                {`nope`, http.StatusBadRequest},
		"no asset id":             {`{"token":"t","mediaUserToken":"m"}`, http.StatusBadRequest},
		"body over 64 KB":         {`{"assetId":"1","pad":"` + strings.Repeat("x", 70<<10) + `"}`, http.StatusBadRequest},
		"no tokens anywhere":      {`{"assetId":"1"}`, http.StatusUnauthorized},
		"developer token only":    {`{"assetId":"1","token":"t"}`, http.StatusUnauthorized},
		"music user token only":   {`{"assetId":"1","mediaUserToken":"m"}`, http.StatusUnauthorized},
		"wrong capability shapes": {`{"assetId":"1","capabilities":{"lossless":"yes"}}`, http.StatusBadRequest},
	} {
		if rec := serveAPI(s, "POST", "/api/v1/playback", c.body); rec.Code != c.want {
			t.Errorf("%s: status %d, want %d (%s)", name, rec.Code, c.want, strings.TrimSpace(rec.Body.String()))
		}
	}
}

func TestCreatePlaybackOpensASessionAndAnnouncesIt(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return nil }})
	_, ch, _, _ := s.events.subscribeAndReplay(-1)

	// Video skips the pre-warmed-session lookup, so no scheduler is needed here.
	rec := serveAPI(s, "POST", "/api/v1/playback",
		`{"assetId":"song-1","storefront":"us","token":"dev","mediaUserToken":"mut","capabilities":{"video":true}}`)
	if rec.Code != http.StatusCreated {
		t.Fatalf("status %d: %s", rec.Code, rec.Body)
	}
	var sess struct {
		ID      string `json:"sessionId"`
		AssetID string `json:"assetId"`
	}
	decodeJSON(t, rec.Body.String(), &sess)
	if sess.ID == "" || sess.AssetID != "song-1" {
		t.Fatalf("session = %+v", sess)
	}
	t.Cleanup(func() { s.pm.Release(sess.ID) })

	if s.token() != "dev" || s.musicUserToken() != "mut" {
		t.Fatalf("request tokens were not remembered: %q / %q", s.token(), s.musicUserToken())
	}
	select {
	case ev := <-ch:
		if ev.Type != "playback.created" {
			t.Fatalf("event %q, want playback.created", ev.Type)
		}
	case <-time.After(time.Second):
		t.Fatal("no playback.created event")
	}
	if got := len(s.openLatency.Snapshot()); got != 1 {
		t.Fatalf("open latency samples = %d, want 1", got)
	}
}

func TestCreatePlaybackFailureStatusesAndCircuitBreaker(t *testing.T) {
	body := `{"assetId":"x","token":"dev","mediaUserToken":"mut","capabilities":{"video":true}}`

	s := newSessionServer(t, errProvider{errors.New("catalog: song x not found")})
	if rec := serveAPI(s, "POST", "/api/v1/playback", body); rec.Code != http.StatusNotFound {
		t.Fatalf("a missing track: status %d, want 404", rec.Code)
	}
	for i := 0; i < 5; i++ { // content failures never trip the breaker
		serveAPI(s, "POST", "/api/v1/playback", body)
	}
	if !s.openCB.Allow() {
		t.Fatal("content failures tripped the circuit breaker")
	}

	s = newSessionServer(t, errProvider{errors.New("some internal failure")})
	if rec := serveAPI(s, "POST", "/api/v1/playback", body); rec.Code != http.StatusInternalServerError {
		t.Fatalf("an unclassified failure: status %d, want 500", rec.Code)
	}

	s = newSessionServer(t, errProvider{errors.New("dial tcp 17.0.0.1:443: connect: connection refused")})
	for i := 0; i < 3; i++ {
		if rec := serveAPI(s, "POST", "/api/v1/playback", body); rec.Code != http.StatusInternalServerError {
			t.Fatalf("transport failure %d: status %d, want 500", i, rec.Code)
		}
	}
	rec := serveAPI(s, "POST", "/api/v1/playback", body)
	if rec.Code != http.StatusServiceUnavailable || !strings.Contains(rec.Body.String(), "circuit open") {
		t.Fatalf("after 3 transport failures: %d %s, want 503 circuit open", rec.Code, rec.Body)
	}
}

// ── DELETE / precache / audio ────────────────────────────────────────────────

func TestDeletePlaybackReleasesAndAnnounces(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return nil }})
	sess := openSession(t, s, "del-1")
	_, ch, _, _ := s.events.subscribeAndReplay(-1)

	if rec := serveAPI(s, "DELETE", "/api/v1/playback/"+sess.ID, ""); rec.Code != http.StatusNoContent {
		t.Fatalf("status %d", rec.Code)
	}
	if _, ok := s.pm.GetSession(sess.ID); ok {
		t.Fatal("the session survived DELETE")
	}
	select {
	case ev := <-ch:
		if ev.Type != "playback.deleted" {
			t.Fatalf("event %q", ev.Type)
		}
	case <-time.After(time.Second):
		t.Fatal("no playback.deleted event")
	}

	// Deleting something that is already gone is not an error.
	if rec := serveAPI(s, "DELETE", "/api/v1/playback/never-existed", ""); rec.Code != http.StatusNoContent {
		t.Fatalf("unknown id: status %d, want 204", rec.Code)
	}
}

func TestDeletePlaybackRemovesAnEphemeralMVFile(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return nil }})
	sess := openSession(t, s, "mv-eph")
	commitCacheFile(t, s.diskCache, "mv-eph", "mv-dl")
	commitCacheFile(t, s.diskCache, "mv-keep", "mv-dl")
	s.mvEphemeral.Store("mv-eph", struct{}{})

	serveAPI(s, "DELETE", "/api/v1/playback/"+sess.ID, "")
	if _, ok := s.diskCache.Path("mv-eph", "mv-dl"); ok {
		t.Fatal("the file written under 'caching disabled' was kept")
	}
	if _, ok := s.diskCache.Path("mv-keep", "mv-dl"); !ok {
		t.Fatal("an unrelated cache file was removed")
	}
	if _, still := s.mvEphemeral.Load("mv-eph"); still {
		t.Fatal("the ephemeral marker was not cleared")
	}
}

func TestPrecacheStatuses(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return nil }})
	if rec := serveAPI(s, "POST", "/api/v1/playback/nope/precache", ""); rec.Code != http.StatusNotFound {
		t.Fatalf("unknown session: status %d, want 404", rec.Code)
	}

	sess := openSession(t, s, "pre-1")
	cache := s.diskCache
	s.diskCache = nil
	if rec := serveAPI(s, "POST", "/api/v1/playback/"+sess.ID+"/precache", ""); rec.Code != http.StatusNoContent {
		t.Fatalf("no disk cache: status %d, want 204", rec.Code)
	}
	s.diskCache = cache

	commitCacheFile(t, cache, sess.AssetID, playbackCacheQualifier(sess.Codec, sess.SampleRate))
	if rec := serveAPI(s, "POST", "/api/v1/playback/"+sess.ID+"/precache", ""); rec.Code != http.StatusNoContent {
		t.Fatalf("already cached: status %d, want 204", rec.Code)
	}
}

func TestPrecacheStartsABackgroundDownload(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(w io.Writer) error { _, err := io.WriteString(w, "audio-bytes"); return err }})
	sess := openSession(t, s, "pre-2")
	if rec := serveAPI(s, "POST", "/api/v1/playback/"+sess.ID+"/precache", ""); rec.Code != http.StatusAccepted {
		t.Fatalf("status %d, want 202", rec.Code)
	}
	q := playbackCacheQualifier(sess.Codec, sess.SampleRate)
	waitFor(t, "the precache download to commit", func() bool { _, ok := s.diskCache.Path(sess.AssetID, q); return ok })
}

func TestAudioForUnknownAndVideoOnlySessions(t *testing.T) {
	s, vid := newDirectTestServer(t, &fakeVideoSource{fx: newDirectFixture(t, 1)})
	if rec := serveAPI(s, "GET", "/api/v1/playback/nope/audio", ""); rec.Code != http.StatusNotFound {
		t.Fatalf("unknown session: status %d, want 404", rec.Code)
	}
	rec := serveAPI(s, "GET", "/api/v1/playback/"+vid+"/audio", "")
	if rec.Code != http.StatusNotFound || !strings.Contains(rec.Body.String(), "no audio stream") {
		t.Fatalf("video-only session: %d %s", rec.Code, rec.Body)
	}
}

func TestAudioServesACommittedCacheFileWithRanges(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return errors.New("must not be streamed") }})
	sess := openSession(t, s, "cached-1")
	pw, err := s.diskCache.BeginPut(sess.AssetID, playbackCacheQualifier(sess.Codec, sess.SampleRate))
	if err != nil || pw == nil {
		t.Fatal(err)
	}
	pw.Write([]byte("0123456789"))
	if err := pw.Commit(); err != nil {
		t.Fatal(err)
	}

	rec := serveAPI(s, "GET", "/api/v1/playback/"+sess.ID+"/audio", "")
	if rec.Code != http.StatusOK || rec.Body.String() != "0123456789" || rec.Header().Get("Content-Type") != "audio/mp4" {
		t.Fatalf("full read: %d %q %q", rec.Code, rec.Body, rec.Header().Get("Content-Type"))
	}

	mux := http.NewServeMux()
	registerAllRoutes(s, mux)
	req := loopbackReq("GET", "/api/v1/playback/"+sess.ID+"/audio", "")
	req.Header.Set("Range", "bytes=4-6")
	rr := httptest.NewRecorder()
	corsPreflightHandler(mux).ServeHTTP(rr, req)
	if rr.Code != http.StatusPartialContent || rr.Body.String() != "456" {
		t.Fatalf("range read: %d %q", rr.Code, rr.Body)
	}
}

func TestAudioCacheMissStreamsWhileCachingThenReplaysFromCache(t *testing.T) {
	calls := 0
	s := newSessionServer(t, songProvider{stream: func(w io.Writer) error {
		calls++
		_, err := io.WriteString(w, "fresh-from-upstream")
		return err
	}})
	sess := openSession(t, s, "miss-1")

	rec := serveAPI(s, "GET", "/api/v1/playback/"+sess.ID+"/audio", "")
	if rec.Code != http.StatusOK || rec.Body.String() != "fresh-from-upstream" {
		t.Fatalf("first play: %d %q", rec.Code, rec.Body)
	}
	q := playbackCacheQualifier(sess.Codec, sess.SampleRate)
	waitFor(t, "the background download to commit", func() bool { _, ok := s.diskCache.Path(sess.AssetID, q); return ok })

	rec = serveAPI(s, "GET", "/api/v1/playback/"+sess.ID+"/audio", "")
	if rec.Code != http.StatusOK || rec.Body.String() != "fresh-from-upstream" {
		t.Fatalf("replay: %d %q", rec.Code, rec.Body)
	}
	if calls != 1 {
		t.Fatalf("upstream was asked %d times, want 1 (the replay must come from the cache)", calls)
	}
}

func TestAudioCacheMissFailureBeforeAnyByteIsABadGatewayAndCachesNothing(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return errors.New("upstream failed") }})
	sess := openSession(t, s, "miss-fail")

	rec := serveAPI(s, "GET", "/api/v1/playback/"+sess.ID+"/audio", "")
	if rec.Code != http.StatusBadGateway || !strings.Contains(rec.Body.String(), `"error"`) {
		t.Fatalf("status %d body %q, want a 502 JSON error", rec.Code, rec.Body)
	}
	if _, count := s.diskCache.Stats(); count != 0 {
		t.Fatalf("a failed download left %d cache file(s)", count)
	}
}

func TestAudioWhileAnotherSessionIsCachingTheSameTrackStreamsUncached(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(w io.Writer) error { _, err := io.WriteString(w, "direct"); return err }})
	sess := openSession(t, s, "busy-1")
	q := playbackCacheQualifier(sess.Codec, sess.SampleRate)
	hold, err := s.diskCache.BeginStreamingPut(sess.AssetID, q) // someone else owns the key
	if err != nil || hold == nil {
		t.Fatal(err)
	}
	t.Cleanup(hold.Discard)

	rec := serveAPI(s, "GET", "/api/v1/playback/"+sess.ID+"/audio", "")
	if rec.Code != http.StatusOK || rec.Body.String() != "direct" {
		t.Fatalf("%d %q, want the track streamed without caching", rec.Code, rec.Body)
	}
}

// alacProvider opens an ALAC "song" session; its audio is never streamed in these tests.
type alacProvider struct{}

func (alacProvider) Open(context.Context, media.OpenRequest) (*media.Session, error) {
	return &media.Session{Kind: "song", Tracks: []media.Track{{
		Kind: pipeline.KindAudio, Codec: pipeline.CodecALAC,
		Open: func(context.Context) (*pipeline.Stream, error) {
			return &pipeline.Stream{Kind: pipeline.KindAudio, Source: mvAudioTestSource(func(io.Writer) error { return nil })}, nil
		},
	}}}, nil
}

func TestALACRangeRequestsDuringADownloadInProgress(t *testing.T) {
	s := newSessionServer(t, alacProvider{})
	sess := openSession(t, s, "alac-range")
	q := playbackCacheQualifier(sess.Codec, sess.SampleRate)
	spw, err := s.diskCache.BeginStreamingPut(sess.AssetID, q)
	if err != nil || spw == nil {
		t.Fatal(err)
	}
	t.Cleanup(spw.Discard)
	if _, err := spw.Write([]byte("0123456789")); err != nil {
		t.Fatal(err)
	}

	get := func(rangeHdr string) *httptest.ResponseRecorder {
		mux := http.NewServeMux()
		registerAllRoutes(s, mux)
		req := loopbackReq("GET", "/api/v1/playback/"+sess.ID+"/audio", "")
		req.Header.Set("Range", rangeHdr)
		rec := httptest.NewRecorder()
		corsPreflightHandler(mux).ServeHTTP(rec, req)
		return rec
	}

	rec := get("bytes=50-")
	if rec.Code != http.StatusRequestedRangeNotSatisfiable || rec.Header().Get("Content-Range") != "bytes */10" {
		t.Fatalf("a range past the downloaded bytes: %d %q, want 416 with the written length so the player reloads", rec.Code, rec.Header().Get("Content-Range"))
	}

	// An offset that is already on disk is a 206 that starts there; finish the download so the body ends.
	go func() {
		time.Sleep(50 * time.Millisecond)
		spw.Commit()
	}()
	rec = get("bytes=4-")
	if rec.Code != http.StatusPartialContent || rec.Body.String() != "456789" {
		t.Fatalf("a range inside the downloaded bytes: %d %q, want 206 456789", rec.Code, rec.Body)
	}
	if got := rec.Header().Get("Content-Range"); !strings.HasPrefix(got, "bytes 4-") {
		t.Fatalf("Content-Range = %q", got)
	}
}
