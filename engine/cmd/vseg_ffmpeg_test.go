package main

import (
	"bytes"
	"context"
	"errors"
	"io"
	"net/http"
	"net/url"
	"os/exec"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/itouakirai/mp4ff/mp4"

	"engine/core/diskcache"
	"engine/core/media"
	"engine/core/pipeline"
	"engine/core/playback"
	"engine/utils/aacstream"
)

var h264Once struct {
	sync.Once
	data []byte
	err  error
}

// h264Fragmented is six seconds of real H.264 in one-second fMP4 fragments, made by FFmpeg.
func h264Fragmented(t *testing.T) []byte {
	t.Helper()
	h264Once.Do(func() {
		h264Once.data, h264Once.err = exec.Command("ffmpeg", "-hide_banner", "-loglevel", "error",
			"-f", "lavfi", "-i", "testsrc=size=64x64:rate=10:duration=6", "-c:v", "libx264", "-g", "10", "-bf", "0",
			"-movflags", "frag_keyframe+empty_moov+default_base_moof", "-f", "mp4", "pipe:1").Output()
	})
	if h264Once.err != nil {
		t.Skipf("ffmpeg with libx264 unavailable: %v", h264Once.err)
	}
	return h264Once.data
}

// seekableVideo replays data; a seek replays the whole of it (the handlers only care that a producer runs).
type seekableVideo struct {
	data []byte
	fail error
}

func (v seekableVideo) Stream(_ context.Context, w io.Writer) error {
	if v.fail != nil {
		return v.fail
	}
	_, err := w.Write(v.data)
	return err
}
func (v seekableVideo) SourceFrom(s float64) (pipeline.Source, float64) { return v, float64(int(s)) }
func (v seekableVideo) SegmentTimings() []float64                       { return []float64{0, 2, 4} }

type videoProvider struct {
	src    pipeline.Source
	codec  string
	noKind bool
}

func (p videoProvider) Open(context.Context, media.OpenRequest) (*media.Session, error) {
	kind := pipeline.KindVideo
	if p.noKind {
		kind = pipeline.KindAudio
	}
	return &media.Session{Kind: "mv", Tracks: []media.Track{{Kind: kind, CodecString: p.codec,
		Open: func(context.Context) (*pipeline.Stream, error) {
			return &pipeline.Stream{Source: p.src, Kind: kind}, nil
		}}}}, nil
}

func newVsegServer(t *testing.T, p media.Provider) (*APIServer, *playback.Session) {
	t.Helper()
	dc, err := diskcache.New(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	s := &APIServer{pm: playback.NewWithProvider(p), diskCache: dc, shutdownCtx: ctx, events: newTestBus()}
	sess, err := s.pm.Open(ctx, playback.OpenRequest{AssetID: "vseg-asset", Video: true})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if st := s.vsegStateFor(sess.ID); st != nil {
			st.mu.Lock()
			producers := []*vsegSession{st.base, st.active}
			st.mu.Unlock()
			s.stopVsegSession(sess.ID)
			for _, vs := range producers {
				waitProducer(t, vs)
			}
		}
		cancel()
	})
	return s, sess
}

func waitProducer(t *testing.T, vs *vsegSession) {
	t.Helper()
	if vs == nil {
		return
	}
	waitFor(t, "the producer to finish", func() bool {
		vs.mu.RLock()
		defer vs.mu.RUnlock()
		return vs.done
	})
}

type vsegManifest struct {
	Codecs    string
	Timescale uint64
	Frags     []aacstream.VsegFragTiming
	Done      bool
	Err       bool
}

func manifest(t *testing.T, s *APIServer, id string) vsegManifest {
	t.Helper()
	rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/manifest", "")
	if rec.Code != 200 {
		t.Fatalf("manifest: %d %s", rec.Code, rec.Body)
	}
	var m vsegManifest
	decodeJSON(t, rec.Body.String(), &m)
	return m
}

type seekAnswer struct {
	N      int
	T      float64
	Reinit bool
}

func seek(t *testing.T, s *APIServer, id, query string) seekAnswer {
	t.Helper()
	rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg/seek?"+query, "")
	if rec.Code != 200 {
		t.Fatalf("seek %s: %d %s", query, rec.Code, rec.Body)
	}
	var a seekAnswer
	decodeJSON(t, rec.Body.String(), &a)
	return a
}

func TestVsegBaseProducerServesAPlayableStream(t *testing.T) {
	s, sess := newVsegServer(t, videoProvider{src: seekableVideo{data: h264Fragmented(t)}, codec: "avc1.64000a,mp4a.40.2"})
	base := "/api/v1/playback/" + sess.ID + "/vseg"

	if m := manifest(t, s, sess.ID); m.Done || len(m.Frags) != 0 || m.Codecs != "avc1.64000a" {
		t.Fatalf("manifest before any producer: %+v", m)
	}
	init := serveAPI(s, "GET", base+"/init", "")
	if init.Code != 200 || !bytes.Contains(init.Body.Bytes(), []byte("moov")) {
		t.Fatalf("init: %d, %d bytes", init.Code, init.Body.Len())
	}
	var m vsegManifest
	waitFor(t, "the base producer", func() bool { m = manifest(t, s, sess.ID); return m.Done })
	if m.Err || m.Timescale == 0 || len(m.Frags) != 6 {
		t.Fatalf("manifest = %+v", m)
	}
	whole := append([]byte{}, init.Body.Bytes()...)
	for i := range m.Frags {
		rec := serveAPI(s, "GET", base+"/seg/"+strconv.Itoa(i), "")
		if rec.Code != 200 {
			t.Fatalf("seg %d: %d", i, rec.Code)
		}
		whole = append(whole, rec.Body.Bytes()...)
	}
	f, err := mp4.DecodeFile(bytes.NewReader(whole))
	if err != nil {
		t.Fatalf("init + segments is not a valid fMP4: %v", err)
	}
	n := 0
	for _, seg := range f.Segments {
		n += len(seg.Fragments)
	}
	if n != 6 {
		t.Errorf("fragments = %d", n)
	}
	if rec := serveAPI(s, "GET", base+"/seg/6", ""); rec.Code != http.StatusNotFound {
		t.Errorf("past the end: %d", rec.Code)
	}
	for _, bad := range []string{"/seg/x", "/seg/-1"} {
		if rec := serveAPI(s, "GET", base+bad, ""); rec.Code != http.StatusBadRequest {
			t.Errorf("%s: %d", bad, rec.Code)
		}
	}
	// the finished base answers seeks without a new producer
	if a := seek(t, s, sess.ID, "t=3.5"); a.N != 3 || a.T != 3 || a.Reinit {
		t.Errorf("seek inside base = %+v", a)
	}
	for _, bad := range []string{"", "t=-1", "t=NaN", "t=Inf"} {
		if rec := serveAPI(s, "GET", base+"/seek?"+bad, ""); rec.Code != http.StatusBadRequest {
			t.Errorf("seek %q: %d", bad, rec.Code)
		}
	}
	if rec := serveAPI(s, "DELETE", base, ""); rec.Code != http.StatusNoContent || s.vsegStateFor(sess.ID) != nil {
		t.Errorf("stop: %d", rec.Code)
	}
}

func TestVsegSeekProducerAndItsCache(t *testing.T) {
	s, sess := newVsegServer(t, videoProvider{src: seekableVideo{data: h264Fragmented(t)}, codec: "avc1.64000a"})
	a := seek(t, s, sess.ID, "t=2.5&direct=0")
	if a.N != 0 || a.T != 2 {
		t.Fatalf("seek = %+v", a)
	}
	st := s.vsegStateFor(sess.ID)
	waitProducer(t, st.active)
	m := manifest(t, s, sess.ID)
	if !m.Done || m.Err || len(m.Frags) == 0 {
		t.Fatalf("seek producer manifest: %+v", m)
	}
	// a second seek inside what the active producer has made reuses it
	before := st.active
	if got := seek(t, s, sess.ID, "t=1.2&direct=0"); got.N != 1 || st.active != before {
		t.Errorf("seek inside the active producer = %+v", got)
	}
	// after a stop the committed seek output is replayed from disk, without FFmpeg
	serveAPI(s, "DELETE", "/api/v1/playback/"+sess.ID+"/vseg", "")
	waitFor(t, "the commit", func() bool { _, ok := s.diskCache.Path("vseg-asset", "mv-vseg-seek-2.000"); return ok })
	t.Setenv("PATH", "")
	if got := seek(t, s, sess.ID, "t=2.5&direct=0"); got.T != 2 {
		t.Errorf("cached seek = %+v", got)
	}
	if m := manifest(t, s, sess.ID); !m.Done || len(m.Frags) != 6 {
		t.Errorf("cached seek manifest: %+v", m)
	}
}

func TestVsegSecondSessionOfTheSameVideoGetsItsOwnProducer(t *testing.T) {
	s, sess := newVsegServer(t, videoProvider{src: seekableVideo{data: h264Fragmented(t)}, codec: "avc1.64000a"})
	owner, err := s.diskCache.BeginStreamingPut("vseg-asset", "mv-vseg")
	if err != nil || owner == nil {
		t.Fatal(err)
	}
	defer owner.Discard()
	vs, err := s.ensureVsegSession(sess.ID, "vseg-asset")
	if err != nil || !vs.ephemeral {
		t.Fatalf("producer = %+v, %v", vs, err)
	}
	again, _ := s.ensureVsegSession(sess.ID, "vseg-asset")
	if again != vs {
		t.Error("ensure is not idempotent")
	}
	waitProducer(t, vs)
	if _, ok := s.diskCache.Path("vseg-asset", "mv-vseg"); ok {
		t.Error("an ephemeral producer committed into the cache")
	}
	// a second writer of a seek key falls back to a private file too
	other, _ := s.diskCache.BeginStreamingPut("vseg-asset", "mv-vseg-seek-4.000")
	defer other.Discard()
	if _, err := s.startVsegSessionFrom(sess.ID, "vseg-asset", 4.5); err != nil {
		t.Fatal(err)
	}
	if st := s.vsegStateFor(sess.ID); !st.active.ephemeral {
		t.Error("colliding seek producer is not ephemeral")
	} else {
		waitProducer(t, st.active)
	}
}

func TestVsegProducerFailures(t *testing.T) {
	data := h264Fragmented(t)
	t.Run("no ffmpeg", func(t *testing.T) {
		s, sess := newVsegServer(t, videoProvider{src: seekableVideo{data: data}, codec: "avc1.64000a"})
		t.Setenv("PATH", "")
		base := "/api/v1/playback/" + sess.ID + "/vseg"
		for _, p := range []string{"/init", "/seg/0"} {
			if rec := serveAPI(s, "GET", base+p, ""); rec.Code != http.StatusInternalServerError {
				t.Errorf("%s: %d", p, rec.Code)
			}
		}
		if m := manifest(t, s, sess.ID); !m.Done || !m.Err {
			t.Errorf("manifest = %+v", m)
		}
	})
	t.Run("ffmpeg rejects the input", func(t *testing.T) {
		s, sess := newVsegServer(t, videoProvider{src: seekableVideo{data: []byte("not video")}, codec: "hvc1.2"})
		if rec := serveAPI(s, "GET", "/api/v1/playback/"+sess.ID+"/vseg/init", ""); rec.Code == 200 {
			t.Errorf("init of garbage: %d", rec.Code)
		}
	})
	t.Run("source fails", func(t *testing.T) {
		s, sess := newVsegServer(t, videoProvider{src: seekableVideo{fail: errors.New("cdn down")}, codec: "avc1.64000a"})
		if rec := serveAPI(s, "GET", "/api/v1/playback/"+sess.ID+"/vseg/init", ""); rec.Code == 200 {
			t.Errorf("init with a dead source: %d", rec.Code)
		}
	})
}

func TestVsegRoutesRefuseWrongSessions(t *testing.T) {
	audio, asess := newVsegServer(t, videoProvider{src: seekableVideo{}, noKind: true})
	for _, s := range []struct {
		s  *APIServer
		id string
	}{{audio, asess.ID}, {audio, "nope"}} {
		for _, p := range []string{"init", "seg/0", "manifest", "seek?t=1"} {
			u := "/api/v1/playback/" + url.PathEscape(s.id) + "/vseg/" + p
			if rec := serveAPI(s.s, "GET", u, ""); rec.Code != http.StatusNotFound {
				t.Errorf("%s: %d", u, rec.Code)
			}
		}
	}
	if rec := serveAPI(&APIServer{}, "GET", "/api/v1/playback/x/vseg/init", ""); rec.Code != http.StatusServiceUnavailable {
		t.Errorf("no disk cache: %d", rec.Code)
	}
}

func TestVsegSeekFailsCleanlyWithoutASeekableStream(t *testing.T) {
	s, sess := newVsegServer(t, videoProvider{src: sourceFunc(func(context.Context, io.Writer) error { return nil }), codec: "avc1"})
	rec := serveAPI(s, "GET", "/api/v1/playback/"+sess.ID+"/vseg/seek?t=1", "")
	if rec.Code != http.StatusInternalServerError || !strings.Contains(rec.Body.String(), "could not start") {
		t.Errorf("%d %s", rec.Code, rec.Body)
	}
}

func TestLoadCachedSeekRejectsAFileWithoutFragments(t *testing.T) {
	s, _ := newVsegServer(t, videoProvider{src: seekableVideo{}, codec: "avc1"})
	commitCacheFile(t, s.diskCache, "a", "q")
	if _, err := s.loadCachedSeek("a", "q"); err == nil {
		t.Error("junk was accepted as a seek cache")
	}
	if _, err := s.loadCachedSeek("a", "missing"); err == nil {
		t.Error("a missing entry was accepted")
	}
}

func TestHoldBackgroundReleasesWhenTheSeekIsCancelled(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	holdBackgroundUntilPlayable(ctx, &vsegSession{idx: aacstream.NewMVLiveIndex()})
	cancel()
	done := &vsegSession{idx: aacstream.NewMVLiveIndex(), done: true}
	holdBackgroundUntilPlayable(context.Background(), done)
	time.Sleep(100 * time.Millisecond)
}
