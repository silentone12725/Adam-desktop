package main

import (
	"context"
	"io"
	"net/http"
	"testing"

	"engine/core/media"
	"engine/core/pipeline"
)

type seekableText struct{ from float64 }

func (s seekableText) Stream(_ context.Context, w io.Writer) error {
	body := "from-start"
	if s.from > 0 {
		body = "from-seek"
	}
	_, err := io.WriteString(w, body)
	return err
}

func (s seekableText) SourceFrom(sec float64) (pipeline.Source, float64) {
	return seekableText{sec}, float64(int(sec/10) * 10)
}

type textProvider struct{ kind string }

func (p textProvider) Open(context.Context, media.OpenRequest) (*media.Session, error) {
	return &media.Session{Kind: p.kind, Tracks: []media.Track{{
		Kind: pipeline.KindAudio, Codec: pipeline.CodecAAC,
		Open: func(context.Context) (*pipeline.Stream, error) {
			return &pipeline.Stream{Kind: pipeline.KindAudio, Source: seekableText{}}, nil
		},
	}}}, nil
}

func TestAudioRouteSeekCacheAndVideoAudio(t *testing.T) {
	s := newSessionServer(t, textProvider{"song"})
	url := "/api/v1/playback/" + openSession(t, s, "seek-1").ID + "/audio"

	rec := serveAPI(s, "GET", url+"?t=25.5", "")
	if rec.Code != 200 || rec.Body.String() != "from-seek" || rec.Header().Get("X-Actual-Start") != "20.000" {
		t.Errorf("seek: %d %q %q", rec.Code, rec.Body, rec.Header().Get("X-Actual-Start"))
	}
	// a finished cache file wins for a play from the start, with range support; a seek bypasses it
	commitBytes(t, s, "seek-1", "aac", []byte("cached-bytes"))
	if rec := serveAPI(s, "GET", url, ""); rec.Body.String() != "cached-bytes" || rec.Header().Get("Accept-Ranges") != "bytes" {
		t.Errorf("cached: %d %q", rec.Code, rec.Body)
	}
	if rec := serveAPI(s, "GET", url+"?t=1", ""); rec.Body.String() != "from-seek" {
		t.Errorf("seek with a cache file: %q", rec.Body)
	}
	for _, q := range []string{"?t=-4", "?t=junk"} {
		if rec := serveAPI(s, "GET", url+q, ""); rec.Body.String() != "cached-bytes" {
			t.Errorf("%s: %q", q, rec.Body)
		}
	}
	// without a disk cache the pipeline is streamed directly
	s.diskCache = nil
	if rec := serveAPI(s, "GET", url, ""); rec.Code != http.StatusOK || rec.Body.String() != "from-start" {
		t.Errorf("uncached: %d %q", rec.Code, rec.Body)
	}

	mv := newSessionServer(t, textProvider{"mv"})
	rec = serveAPI(mv, "GET", "/api/v1/playback/"+openSession(t, mv, "mv-1").ID+"/audio", "")
	if rec.Code != 200 || rec.Body.String() != "from-start" {
		t.Errorf("video audio: %d %q", rec.Code, rec.Body)
	}
	if _, ok := mv.diskCache.Path("mv-1", "aac"); ok {
		t.Error("a video's audio was cached under the song key")
	}
}
