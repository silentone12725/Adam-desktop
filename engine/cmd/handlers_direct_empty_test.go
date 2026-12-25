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

	"engine/core/media"
	"engine/core/pipeline"
)

type failingDirect struct{ sourceFunc }

func (f failingDirect) SourceFrom(sec float64) (pipeline.Source, float64) { return f.sourceFunc, sec }

func (f failingDirect) DirectSourceFrom(context.Context, float64) (pipeline.Source, pipeline.DirectInfo, error) {
	return f.sourceFunc, pipeline.DirectInfo{}, nil
}

// A direct seek whose stream yields nothing is reported, so the caller can fall back to FFmpeg.
func TestDirectSeekWithoutAFragmentIsAnError(t *testing.T) {
	boom := errors.New("cdn closed")
	for _, want := range []error{boom, nil} {
		src := failingDirect{func(context.Context, io.Writer) error { return want }}
		s, sess := newVsegServer(t, videoProvider{src: src, codec: "avc1.64000a"})
		_, err := s.startVsegSessionDirect(sess.ID, sess.AssetID, 3)
		if err == nil || (want != nil && !errors.Is(err, boom)) {
			t.Errorf("stream result %v: err = %v", want, err)
		}
	}
}

type slowALACProvider struct{ release chan struct{} }

func (p slowALACProvider) Open(context.Context, media.OpenRequest) (*media.Session, error) {
	return &media.Session{Kind: "song", Tracks: []media.Track{{
		Kind: pipeline.KindAudio, Codec: pipeline.CodecALAC,
		Open: func(context.Context) (*pipeline.Stream, error) {
			return &pipeline.Stream{Kind: pipeline.KindAudio, Source: sourceFunc(func(_ context.Context, w io.Writer) error {
				if _, err := io.WriteString(w, "0123456789"); err != nil {
					return err
				}
				<-p.release
				_, err := io.WriteString(w, "abcdef")
				return err
			})}, nil
		},
	}}}, nil
}

// While an ALAC file is still downloading, a range inside what has arrived is served as partial content and one beyond it
// is refused at once.
func TestALACRangeDuringDownload(t *testing.T) {
	p := slowALACProvider{release: make(chan struct{})}
	s := newSessionServer(t, p)
	sess := openSession(t, s, "alac-range")
	url := "/api/v1/playback/" + sess.ID + "/audio"

	mux := http.NewServeMux()
	registerAllRoutes(s, mux)
	get := func(rng string) *httptest.ResponseRecorder {
		rec := httptest.NewRecorder()
		req := loopbackReq("GET", url, "")
		if rng != "" {
			req.Header.Set("Range", rng)
		}
		mux.ServeHTTP(rec, req)
		return rec
	}
	first := make(chan *httptest.ResponseRecorder, 1)
	go func() { first <- get("") }()
	qualifier := playbackCacheQualifier(sess.Codec, sess.SampleRate)
	waitFor(t, "the first bytes", func() bool {
		spw := s.diskCache.GetStreaming(sess.AssetID, qualifier)
		return spw != nil && spw.Written() >= 10
	})

	if rec := get("bytes=500-"); rec.Code != http.StatusRequestedRangeNotSatisfiable || rec.Header().Get("Content-Range") != "bytes */10" {
		t.Errorf("beyond: %d %q", rec.Code, rec.Header().Get("Content-Range"))
	}
	ranged := make(chan *httptest.ResponseRecorder, 1)
	go func() { ranged <- get("bytes=4-") }()
	time.Sleep(50 * time.Millisecond)
	close(p.release)
	for name, c := range map[string]struct {
		ch   chan *httptest.ResponseRecorder
		code int
		body string
	}{"full": {first, 200, "0123456789abcdef"}, "range": {ranged, 206, "456789abcdef"}} {
		select {
		case rec := <-c.ch:
			if rec.Code != c.code || rec.Body.String() != c.body {
				t.Errorf("%s: %d %q", name, rec.Code, rec.Body)
			}
			if c.code == 206 && !strings.HasPrefix(rec.Header().Get("Content-Range"), "bytes 4-") {
				t.Errorf("content range %q", rec.Header().Get("Content-Range"))
			}
		case <-time.After(10 * time.Second):
			t.Fatalf("%s: no response", name)
		}
	}
}
