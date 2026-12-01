package main

import (
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// TestMain points the per-user config and cache folders at a throwaway directory before any test resolves
// them, so tests that touch MV-cache prefs, the segment cache or other app-dir state never write into the
// real user profile.
func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "adam-cmd-test-")
	if err != nil {
		fmt.Fprintln(os.Stderr, "cannot create test dir:", err)
		os.Exit(1)
	}
	os.Setenv("XDG_CONFIG_HOME", filepath.Join(dir, "config"))
	os.Setenv("XDG_CACHE_HOME", filepath.Join(dir, "cache"))
	os.Setenv("XDG_DATA_HOME", filepath.Join(dir, "data"))
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}

// loopbackReq builds a request the outermost guard accepts (loopback Host, no Origin).
func loopbackReq(method, target, body string) *http.Request {
	var r *http.Request
	if body == "" {
		r = httptest.NewRequest(method, target, nil)
	} else {
		r = httptest.NewRequest(method, target, strings.NewReader(body))
	}
	r.Host = "127.0.0.1:20025"
	return r
}

// serveAPI routes one request through the real route table behind the real guard.
func serveAPI(s *APIServer, method, target, body string) *httptest.ResponseRecorder {
	mux := http.NewServeMux()
	registerAllRoutes(s, mux)
	rec := httptest.NewRecorder()
	corsPreflightHandler(mux).ServeHTTP(rec, loopbackReq(method, target, body))
	return rec
}

func registerAllRoutes(s *APIServer, mux *http.ServeMux) {
	s.registerSystemRoutes(mux)
	s.registerPlaybackRoutes(mux)
	s.registerVsegRoutes(mux)
	s.registerCacheRoutes(mux)
	s.registerJobsRoutes(mux)
	s.registerMetadataRoutes(mux)
	s.registerAudioAnalysisRoutes(mux)
	s.registerExportRoutes(mux)
	s.registerDRMRoutes(mux)
	s.registerLibraryRoutes(mux)
	s.registerCatalogRoutes(mux)
	s.registerRecommendationsRoutes(mux)
	s.registerVLCRoutes(mux)
}
