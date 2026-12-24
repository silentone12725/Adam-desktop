package main

import (
	"bytes"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	_ "unsafe" // go:linkname
)

// The Apple and AutoEQ clients of other packages are private; linking to them lets a test answer their requests
// in-process, so nothing is ever sent over the network.

//go:linkname ampHTTP engine/utils/ampapi.apiClient
var ampHTTP *http.Client

//go:linkname lyricsHTTP engine/utils/lyrics.lyricsClient
var lyricsHTTP *http.Client

//go:linkname autoeqHTTP engine/core/autoeq.httpClient
var autoeqHTTP *http.Client

type fakeRT func(*http.Request) (*http.Response, error)

func (f fakeRT) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

// fakeNet answers every outgoing request of the handlers with h and records the URLs asked.
func fakeNet(t *testing.T, h http.HandlerFunc) func() []string {
	t.Helper()
	var mu sync.Mutex
	var urls []string
	rt := fakeRT(func(r *http.Request) (*http.Response, error) {
		mu.Lock()
		urls = append(urls, r.URL.String())
		mu.Unlock()
		if r.Body == nil {
			r.Body = io.NopCloser(bytes.NewReader(nil))
		}
		rec := httptest.NewRecorder()
		h(rec, r)
		res := rec.Result()
		res.Request = r
		return res, nil
	})
	for _, c := range []*http.Client{ampHTTP, lyricsHTTP, autoeqHTTP, artworkClient, audioAnalysisClient} {
		prev := c.Transport
		c.Transport = rt
		t.Cleanup(func() { c.Transport = prev })
	}
	return func() []string {
		mu.Lock()
		defer mu.Unlock()
		return append([]string(nil), urls...)
	}
}

// fakeByPath answers by the first path fragment that matches, else 404.
func fakeByPath(t *testing.T, routes map[string]string) func() []string {
	t.Helper()
	return fakeNet(t, func(w http.ResponseWriter, r *http.Request) {
		for frag, body := range routes {
			if strings.Contains(r.URL.Path, frag) {
				io.WriteString(w, body)
				return
			}
		}
		http.Error(w, "nothing here", http.StatusNotFound)
	})
}
