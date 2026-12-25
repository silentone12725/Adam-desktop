package ampapi

import (
	"context"
	"errors"
	"io"
	"net/http"
	"testing"
)

// Every fetcher must report a failure, whether it is the token scrape, the transport, the status or the body.
func TestFetchersReportEveryFailure(t *testing.T) {
	ctx := context.Background()
	calls := map[string]func(token string) error{
		"album":     func(tok string) error { _, err := GetAlbumResp("us", "1", "en", tok); return err },
		"album ctx": func(tok string) error { _, err := GetAlbumRespContext(ctx, "us", "1", "en", tok); return err },
		"video":     func(tok string) error { _, err := GetMusicVideoRespContext(ctx, "us", "1", "en", tok); return err },
		"song":      func(tok string) error { _, err := GetSongRespContext(ctx, "us", "1", "en", tok); return err },
		"playlist":  func(tok string) error { _, err := GetPlaylistResp("us", "pl.1", "en", tok); return err },
		"playlist ctx": func(tok string) error {
			_, err := GetPlaylistRespContext(ctx, "us", "pl.1", "en", tok, "mut")
			return err
		},
		"library": func(tok string) error {
			_, err := GetLibraryPlaylistTracksContext(ctx, "p.1", "en", tok, "mut")
			return err
		},
	}
	prev := apiClient
	t.Cleanup(func() { apiClient = prev })
	down := roundTripFunc(func(*http.Request) (*http.Response, error) { return nil, errors.New("offline") })
	for name, call := range calls {
		apiClient = &http.Client{Transport: down}
		if err := call(""); err == nil {
			t.Errorf("%s: token failure ignored", name)
		}
		if err := call("tok"); err == nil {
			t.Errorf("%s: transport failure ignored", name)
		}
		for what, h := range map[string]http.HandlerFunc{
			"status": func(w http.ResponseWriter, _ *http.Request) { http.Error(w, "{}", http.StatusForbidden) },
			"body":   func(w http.ResponseWriter, _ *http.Request) { io.WriteString(w, "<html>") },
			"empty":  jsonReply(`{"data":[]}`),
		} {
			fakeApple(t, h)
			if err := call("tok"); err == nil && !(what == "empty" && (name == "album ctx" || name == "video" || name == "song")) {
				t.Errorf("%s: %s accepted", name, what)
			}
		}
	}
	// the token scrape itself
	apiClient = &http.Client{Transport: roundTripFunc(func(r *http.Request) (*http.Response, error) {
		if r.URL.Path == "" || r.URL.Path == "/" {
			return &http.Response{StatusCode: 200, Body: io.NopCloser(&failReader{})}, nil
		}
		return nil, errors.New("offline")
	})}
	if _, err := GetToken(); err == nil {
		t.Error("unreadable page accepted")
	}
	step := 0
	apiClient = &http.Client{Transport: roundTripFunc(func(r *http.Request) (*http.Response, error) {
		step++
		body := io.Reader(&failReader{})
		if step == 1 {
			fakePage := "<script src=/assets/index~abc.js>"
			return &http.Response{StatusCode: 200, Body: io.NopCloser(&onceReader{fakePage, false})}, nil
		}
		if step == 2 {
			return &http.Response{StatusCode: 200, Body: io.NopCloser(body)}, nil
		}
		return nil, errors.New("offline")
	})}
	if _, err := GetToken(); err == nil {
		t.Error("unreadable script accepted")
	}
}

type failReader struct{}

func (failReader) Read([]byte) (int, error) { return 0, errors.New("cut") }

type onceReader struct {
	s    string
	done bool
}

func (r *onceReader) Read(p []byte) (int, error) {
	if r.done {
		return 0, io.EOF
	}
	r.done = true
	return copy(p, r.s), nil
}
