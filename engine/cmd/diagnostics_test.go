package main

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"engine/core/diskcache"
	"engine/core/export"
)

func diagnosticsBody(t *testing.T, s *APIServer, ff export.FFmpegInfo) (map[string]any, string) {
	t.Helper()
	b, err := json.Marshal(s.buildDiagnostics(ff))
	if err != nil {
		t.Fatal(err)
	}
	var m map[string]any
	if err := json.Unmarshal(b, &m); err != nil {
		t.Fatal(err)
	}
	return m, string(b)
}

// A bare server (no DRM, cache, VLC) must still answer, with the optional sections omitted.
func TestDiagnosticsWithMissingRuntimeInfo(t *testing.T) {
	m, _ := diagnosticsBody(t, &APIServer{}, export.FFmpegInfo{Error: "not found"})
	if m["schemaVersion"] != float64(diagnosticsSchemaVersion) {
		t.Fatalf("schemaVersion = %v", m["schemaVersion"])
	}
	for _, k := range []string{"drm", "cache", "ffmpeg"} {
		if _, ok := m[k]; ok {
			t.Errorf("%q present without its source", k)
		}
	}
	caps := m["capabilities"].(map[string]any)
	if caps["drm"] != false || caps["vlc"] != false {
		t.Errorf("capabilities = %v", caps)
	}
}

// Nothing from the probe except the version and encoder booleans may reach the body, and no path-shaped value.
func TestDiagnosticsLeaksNoPathsOrProbeErrors(t *testing.T) {
	dir := t.TempDir()
	c, err := diskcache.New(dir)
	if err != nil {
		t.Fatal(err)
	}
	c.SetConfig(64, 7)
	s := &APIServer{diskCache: c}
	ff := export.FFmpegInfo{Available: true, Path: "/home/someone/bin/ffmpeg", Version: "7.1", Encoders: map[string]bool{"aac": true}}
	m, raw := diagnosticsBody(t, s, ff)
	if strings.Contains(raw, "/home/someone") || strings.Contains(raw, dir) {
		t.Fatalf("body leaks a path: %s", raw)
	}
	if got := m["ffmpeg"].(map[string]any)["version"]; got != "7.1" {
		t.Errorf("ffmpeg version = %v", got)
	}
	cache := m["cache"].(map[string]any)
	if cache["limitBytes"] != float64(64*1024*1024) || cache["ttlDays"] != float64(7) {
		t.Errorf("cache = %v", cache)
	}
	// An ffmpeg that was found but would not run is omitted, not reported.
	m, _ = diagnosticsBody(t, s, export.FFmpegInfo{Path: "/x/ffmpeg", Error: "found, but it would not run"})
	if _, ok := m["ffmpeg"]; ok {
		t.Error("failed probe reported")
	}
}

func TestDiagnosticsHandlerIsAJSONGet(t *testing.T) {
	rec := httptest.NewRecorder()
	(&APIServer{}).handleDiagnostics(rec, httptest.NewRequest(http.MethodGet, "/api/v1/diagnostics?ffmpegPath=/etc/passwd", nil))
	if rec.Code != http.StatusOK || !strings.HasPrefix(rec.Header().Get("Content-Type"), "application/json") {
		t.Fatalf("status %d, type %q", rec.Code, rec.Header().Get("Content-Type"))
	}
	if strings.Contains(rec.Body.String(), "passwd") {
		t.Error("query parameter reflected")
	}
}
