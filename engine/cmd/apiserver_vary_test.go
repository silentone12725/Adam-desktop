package main

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

// The allowed origin depends on the request's, so every response that carries it must say so.
func TestCORSHeadersVaryByOrigin(t *testing.T) {
	r := httptest.NewRequest(http.MethodGet, "/api/v1/status", nil)
	r.Header.Set("Origin", "https://music.apple.com")
	w := httptest.NewRecorder()
	setCORSHeaders(w, r)
	if got := w.Header().Values("Vary"); len(got) != 1 || got[0] != "Origin" {
		t.Fatalf("Vary = %v, want [Origin]", got)
	}
}

// Without a disk cache the segmented-video routes answer 503 instead of panicking.
func TestVsegRoutesAnswer503WithoutADiskCache(t *testing.T) {
	s := &APIServer{}
	called := false
	h := s.needDiskCache(func(w http.ResponseWriter, r *http.Request) { called = true })
	w := httptest.NewRecorder()
	h(w, httptest.NewRequest(http.MethodGet, "/api/v1/playback/x/vseg/init", nil))
	if w.Code != http.StatusServiceUnavailable || called {
		t.Fatalf("code=%d called=%v", w.Code, called)
	}
}
