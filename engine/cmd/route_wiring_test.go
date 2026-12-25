package main

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

// Every route the engine documents, as the concrete request that must reach it and the pattern that must match.
var wiredRoutes = []struct{ method, path, pattern string }{
	{"GET", "/api/v1/status", "GET /api/v1/status"},
	{"GET", "/api/v1/tools", "GET /api/v1/tools"},
	{"GET", "/api/v1/capabilities", "GET /api/v1/capabilities"},
	{"GET", "/api/v1/events", "GET /api/v1/events"},
	{"GET", "/api/v1/metrics", "GET /api/v1/metrics"},
	{"GET", "/api/v1/diagnostics", "GET /api/v1/diagnostics"},
	{"GET", "/api/v1/debug/runtime", "GET /api/v1/debug/runtime"},

	{"POST", "/api/v1/playback", "POST /api/v1/playback"},
	{"GET", "/api/v1/playback/abc/audio", "GET /api/v1/playback/{id}/audio"},
	{"POST", "/api/v1/playback/abc/precache", "POST /api/v1/playback/{id}/precache"},
	{"POST", "/api/v1/playback/abc/touch", "POST /api/v1/playback/{id}/touch"},
	{"DELETE", "/api/v1/playback/abc", "DELETE /api/v1/playback/{id}"},
	{"PUT", "/api/v1/playback/context", "PUT /api/v1/playback/context"},

	{"GET", "/api/v1/playback/abc/vseg/init", "GET /api/v1/playback/{id}/vseg/init"},
	{"GET", "/api/v1/playback/abc/vseg/seg/3", "GET /api/v1/playback/{id}/vseg/seg/{n}"},
	{"GET", "/api/v1/playback/abc/vseg/manifest", "GET /api/v1/playback/{id}/vseg/manifest"},
	{"GET", "/api/v1/playback/abc/vseg/seek", "GET /api/v1/playback/{id}/vseg/seek"},
	{"DELETE", "/api/v1/playback/abc/vseg", "DELETE /api/v1/playback/{id}/vseg"},

	{"PUT", "/api/v1/cache/config", "PUT /api/v1/cache/config"},
	{"GET", "/api/v1/cache/stats", "GET /api/v1/cache/stats"},
	{"DELETE", "/api/v1/cache/playback", "DELETE /api/v1/cache/playback"},
	{"GET", "/api/v1/cache/mv", "GET /api/v1/cache/mv"},
	{"PUT", "/api/v1/cache/mv", "PUT /api/v1/cache/mv"},
	{"DELETE", "/api/v1/cache/mv", "DELETE /api/v1/cache/mv"},

	{"GET", "/api/v1/jobs/j1", "GET /api/v1/jobs/{id}"},
	{"DELETE", "/api/v1/jobs/j1", "DELETE /api/v1/jobs/{id}"},

	{"GET", "/api/v1/metadata/1", "GET /api/v1/metadata/{id}"},
	{"GET", "/api/v1/artwork/1", "GET /api/v1/artwork/{id}"},
	{"GET", "/api/v1/lyrics/1", "GET /api/v1/lyrics/{id}"},
	{"GET", "/api/v1/audioanalysis/1", "GET /api/v1/audioanalysis/{id}"},

	{"POST", "/api/v1/export", "POST /api/v1/export"},
	{"GET", "/api/v1/export", "GET /api/v1/export"},
	{"GET", "/api/v1/export/e1", "GET /api/v1/export/{id}"},
	{"DELETE", "/api/v1/export/e1", "DELETE /api/v1/export/{id}"},
	{"POST", "/api/v1/export/e1/retry", "POST /api/v1/export/{id}/retry"},
	{"POST", "/api/v1/export/e1/priority", "POST /api/v1/export/{id}/priority"},

	{"GET", "/api/v1/drm/status", "GET /api/v1/drm/status"},
	{"POST", "/api/v1/drm/authenticate", "POST /api/v1/drm/authenticate"},
	{"POST", "/api/v1/drm/challenge", "POST /api/v1/drm/challenge"},
	{"POST", "/api/v1/drm/authenticate/cancel", "POST /api/v1/drm/authenticate/cancel"},
	{"POST", "/api/v1/drm/logout", "POST /api/v1/drm/logout"},
	{"DELETE", "/api/v1/drm/session", "DELETE /api/v1/drm/session"},
	{"POST", "/api/v1/drm/forget-device", "POST /api/v1/drm/forget-device"},
	{"GET", "/api/v1/drm/identity", "GET /api/v1/drm/identity"},
	{"POST", "/api/v1/drm/identity/apply", "POST /api/v1/drm/identity/apply"},
	{"POST", "/api/v1/drm/identity/save", "POST /api/v1/drm/identity/save"},
	{"POST", "/api/v1/drm/identity/delete", "POST /api/v1/drm/identity/delete"},
	{"POST", "/api/v1/drm/identity/export", "POST /api/v1/drm/identity/export"},
	{"POST", "/api/v1/drm/identity/import", "POST /api/v1/drm/identity/import"},

	{"POST", "/api/v1/library/token", "POST /api/v1/library/token"},
	{"POST", "/api/v1/library/sync", "POST /api/v1/library/sync"},
	{"POST", "/api/v1/library/ingest", "POST /api/v1/library/ingest"},
	{"GET", "/api/v1/library/status", "GET /api/v1/library/status"},
	{"GET", "/api/v1/library/playlists", "GET /api/v1/library/playlists"},
	{"GET", "/api/v1/library/playlists/p1/tracks", "GET /api/v1/library/playlists/{id}/tracks"},
	{"GET", "/api/v1/library/albums/a1/tracks", "GET /api/v1/library/albums/{id}/tracks"},

	{"GET", "/api/v1/catalog/albums/1", "GET /api/v1/catalog/albums/{id}"},
	{"GET", "/api/v1/catalog/playlists/pl.1", "GET /api/v1/catalog/playlists/{id}"},
	{"GET", "/api/v1/catalog/artists/1", "GET /api/v1/catalog/artists/{id}"},

	{"GET", "/api/v1/recommendations", "GET /api/v1/recommendations"},
	{"GET", "/api/v1/recommendations/heavy-rotation", "GET /api/v1/recommendations/heavy-rotation"},
	{"GET", "/api/v1/recommendations/recently-played", "GET /api/v1/recommendations/recently-played"},

	{"POST", "/api/v1/vlc/load", "POST /api/v1/vlc/load"},
	{"POST", "/api/v1/vlc/pause", "POST /api/v1/vlc/pause"},
	{"POST", "/api/v1/vlc/resume", "POST /api/v1/vlc/resume"},
	{"POST", "/api/v1/radio/play", "POST /api/v1/radio/play"},
	{"POST", "/api/v1/vlc/stop", "POST /api/v1/vlc/stop"},
	{"GET", "/api/v1/vlc/time", "GET /api/v1/vlc/time"},
	{"POST", "/api/v1/vlc/seek", "POST /api/v1/vlc/seek"},
	{"POST", "/api/v1/vlc/volume", "POST /api/v1/vlc/volume"},

	{"GET", "/api/v1/eq", "GET /api/v1/eq"},
	{"PUT", "/api/v1/eq", "PUT /api/v1/eq"},
	{"DELETE", "/api/v1/eq", "DELETE /api/v1/eq"},
	{"GET", "/api/v1/eq/models", "GET /api/v1/eq/models"},
	{"GET", "/api/v1/eq/targets", "GET /api/v1/eq/targets"},
	{"GET", "/api/v1/eq/cache", "GET /api/v1/eq/cache"},
	{"GET", "/api/v1/eq/bands", "GET /api/v1/eq/bands"},
	{"GET", "/api/v1/eq/response", "GET /api/v1/eq/response"},
	{"POST", "/api/v1/eq/apply", "POST /api/v1/eq/apply"},
	{"GET", "/api/v1/eq/export", "GET /api/v1/eq/export"},
	{"POST", "/api/v1/eq/import", "POST /api/v1/eq/import"},
	{"GET", "/api/v1/eq/devices", "GET /api/v1/eq/devices"},
	{"GET", "/api/v1/eq/devices/k", "GET /api/v1/eq/devices/{key}"},
	{"PUT", "/api/v1/eq/devices/k", "PUT /api/v1/eq/devices/{key}"},
	{"DELETE", "/api/v1/eq/devices/k", "DELETE /api/v1/eq/devices/{key}"},
	{"PUT", "/api/v1/eq/devices/k/alias", "PUT /api/v1/eq/devices/{key}/alias"},
	{"PUT", "/api/v1/eq/output-settings", "PUT /api/v1/eq/output-settings"},
	{"PUT", "/api/v1/eq/output", "PUT /api/v1/eq/output"},
	{"PUT", "/api/v1/eq/active", "PUT /api/v1/eq/active"},
	{"GET", "/api/v1/eq/backup", "GET /api/v1/eq/backup"},
	{"PUT", "/api/v1/eq/backup", "PUT /api/v1/eq/backup"},
	{"GET", "/api/v1/spatial", "GET /api/v1/spatial"},
	{"PUT", "/api/v1/spatial", "PUT /api/v1/spatial"},
	{"GET", "/api/v1/cavern", "GET /api/v1/cavern"},
	{"POST", "/api/v1/cavern/install", "POST /api/v1/cavern/install"},
}

func TestEveryDocumentedRouteIsRegisteredWithItsMethod(t *testing.T) {
	t.Setenv("ADAM_DEBUG", "")
	mux := http.NewServeMux()
	registerAllRoutes(&APIServer{}, mux)
	for _, rt := range wiredRoutes {
		_, pattern := mux.Handler(httptest.NewRequest(rt.method, rt.path, nil))
		if pattern != rt.pattern {
			t.Errorf("%s %s routed to %q, want %q", rt.method, rt.path, pattern, rt.pattern)
		}
	}
}

func TestRoutesRejectTheWrongMethod(t *testing.T) {
	mux := http.NewServeMux()
	registerAllRoutes(&APIServer{}, mux)
	for _, rt := range wiredRoutes {
		wrong := "PATCH"
		_, pattern := mux.Handler(httptest.NewRequest(wrong, rt.path, nil))
		if pattern != "" {
			t.Errorf("%s %s matched %q; only the documented method may match", wrong, rt.path, pattern)
		}
	}
}

func TestPprofIsRegisteredOnlyInDebugMode(t *testing.T) {
	probe := func() string {
		mux := http.NewServeMux()
		(&APIServer{}).registerSystemRoutes(newRouteTable(mux))
		_, pattern := mux.Handler(httptest.NewRequest("GET", "/debug/pprof/cmdline", nil))
		return pattern
	}
	t.Setenv("ADAM_DEBUG", "")
	if p := probe(); p != "" {
		t.Fatalf("pprof reachable without ADAM_DEBUG=1: %q", p)
	}
	t.Setenv("ADAM_DEBUG", "1")
	if p := probe(); p != "GET /debug/pprof/cmdline" {
		t.Fatalf("pprof not registered in debug mode: %q", p)
	}
}

func TestUnknownRoutesAreNotFoundBehindTheGuard(t *testing.T) {
	rec := serveAPI(&APIServer{}, "GET", "/api/v1/nope", "")
	if rec.Code != http.StatusNotFound {
		t.Fatalf("status %d, want 404", rec.Code)
	}
	if got := rec.Header().Get("X-Content-Type-Options"); got != "nosniff" {
		t.Fatalf("X-Content-Type-Options = %q, want nosniff on every response", got)
	}
}

func TestGuardWrapsEveryRoute(t *testing.T) {
	mux := http.NewServeMux()
	registerAllRoutes(&APIServer{}, mux)
	h := corsPreflightHandler(mux)
	for _, rt := range wiredRoutes {
		r := httptest.NewRequest(rt.method, rt.path, nil)
		r.Host = "rebind.attacker.example"
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, r)
		if rec.Code != http.StatusForbidden {
			t.Errorf("%s %s with a foreign Host: status %d, want 403", rt.method, rt.path, rec.Code)
		}
	}
}
