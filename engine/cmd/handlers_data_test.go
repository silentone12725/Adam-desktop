package main

import (
	"encoding/json"
	"net/http"
	"strings"
	"testing"
	"time"

	"engine/core/diskcache"
	"engine/core/library"
	"engine/core/prefetch"
	"engine/internal/ring"
	"engine/utils/aacstream"
)

func newSchedulerServer(t *testing.T) *APIServer {
	t.Helper()
	sch := prefetch.NewScheduler(nil, func() string { return "" }, func() string { return "" }, nil, 1)
	t.Cleanup(sch.Stop)
	return &APIServer{scheduler: sch}
}

func decodeJSON(t *testing.T, body string, v any) {
	t.Helper()
	if err := json.Unmarshal([]byte(body), v); err != nil {
		t.Fatalf("response is not JSON: %v\n%s", err, body)
	}
}

func commitCacheFile(t *testing.T, dc *diskcache.Cache, asset, qualifier string) {
	t.Helper()
	pw, err := dc.BeginPut(asset, qualifier)
	if err != nil || pw == nil {
		t.Fatalf("BeginPut: %v (writer %v)", err, pw)
	}
	if _, err := pw.Write([]byte("audio")); err != nil {
		t.Fatal(err)
	}
	if err := pw.Commit(); err != nil {
		t.Fatal(err)
	}
}

// ── cache config / stats / delete ────────────────────────────────────────────

func TestCacheConfigValidation(t *testing.T) {
	s := newSchedulerServer(t)
	for name, body := range map[string]string{
		"not json":          `nope`,
		"negative limit":    `{"persistLimitMB":-1}`,
		"negative ttl":      `{"persistTTLDays":-5}`,
		"limit overflows":   `{"prewarmLimitMB":9223372036854775807}`,
		"body over 4 KB":    `{"persistLimitMB":1,"pad":"` + strings.Repeat("x", 5000) + `"}`,
		"wrong field types": `{"persistLimitMB":"big"}`,
	} {
		if rec := serveAPI(s, "PUT", "/api/v1/cache/config", body); rec.Code != http.StatusBadRequest {
			t.Errorf("%s: status %d, want 400 (%s)", name, rec.Code, strings.TrimSpace(rec.Body.String()))
		}
	}
	if got := s.scheduler.GetCacheConfig(); got != (prefetch.CacheConfig{}) {
		t.Fatalf("a rejected request changed the config: %+v", got)
	}
}

func TestCacheConfigAppliesToSchedulerAndDiskCache(t *testing.T) {
	s := newSchedulerServer(t)
	dc, err := diskcache.New(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	s.diskCache = dc
	t.Cleanup(func() { aacstream.SetSegmentCacheMaxMB(0) })

	rec := serveAPI(s, "PUT", "/api/v1/cache/config", `{"prewarmLimitMB":64,"persistLimitMB":200,"persistTTLDays":7}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("status %d: %s", rec.Code, rec.Body)
	}
	var cfg prefetch.CacheConfig
	decodeJSON(t, rec.Body.String(), &cfg)
	if cfg != (prefetch.CacheConfig{PrewarmLimitMB: 64, PersistLimitMB: 200, PersistTTLDays: 7}) {
		t.Fatalf("echoed config %+v", cfg)
	}
	if limit, ttl := dc.Limits(); limit != 200*1024*1024 || ttl != 7 {
		t.Fatalf("disk cache limits = %d bytes / %d days", limit, ttl)
	}
	if _, limit := aacstream.SegmentCacheStats(); limit != 64<<20 {
		t.Fatalf("segment cache limit = %d", limit)
	}
	// A request naming one limit keeps the others.
	rec = serveAPI(s, "PUT", "/api/v1/cache/config", `{"persistLimitMB":300}`)
	decodeJSON(t, rec.Body.String(), &cfg)
	if cfg != (prefetch.CacheConfig{PrewarmLimitMB: 64, PersistLimitMB: 300, PersistTTLDays: 7}) {
		t.Fatalf("partial update %+v", cfg)
	}
}

func TestCacheStatsWithoutAndWithDiskCache(t *testing.T) {
	s := newSchedulerServer(t)
	aacstream.SetSegmentCacheMaxMB(0)
	t.Cleanup(func() { aacstream.SetSegmentCacheMaxMB(0) })

	var out struct {
		Persistent map[string]any `json:"persistent"`
		Prewarm    struct {
			Entries    int   `json:"entries"`
			LimitBytes int64 `json:"limitBytes"`
		} `json:"prewarm"`
	}
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/cache/stats", "").Body.String(), &out)
	if out.Persistent["available"] != false {
		t.Fatalf("persistent section without a disk cache: %v", out.Persistent)
	}
	if out.Prewarm.LimitBytes != aacstream.CacheMaxBytes {
		t.Fatalf("default pre-warm limit = %d, want the segment cache's", out.Prewarm.LimitBytes)
	}

	dc, _ := diskcache.New(t.TempDir())
	commitCacheFile(t, dc, "a1", "aac")
	s.diskCache = dc
	out.Persistent = nil
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/cache/stats", "").Body.String(), &out)
	if out.Persistent["available"] != true || out.Persistent["count"] != float64(1) || out.Persistent["sizeBytes"] != float64(5) {
		t.Fatalf("persistent section = %v", out.Persistent)
	}
	if out.Persistent["limitBytes"] != float64(500<<20) {
		t.Fatalf("default persistent limit = %v, want 500 MiB", out.Persistent["limitBytes"])
	}

	serveAPI(s, "PUT", "/api/v1/cache/config", `{"prewarmLimitMB":8,"persistLimitMB":2,"persistTTLDays":3}`)
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/cache/stats", "").Body.String(), &out)
	if out.Prewarm.LimitBytes != 8<<20 || out.Persistent["limitBytes"] != float64(2<<20) || out.Persistent["ttlDays"] != float64(3) {
		t.Fatalf("configured limits not reported: prewarm %d, persistent %v", out.Prewarm.LimitBytes, out.Persistent)
	}
}

func TestCachePlaybackDeleteClearsOnlyWhatWasAsked(t *testing.T) {
	s := newSchedulerServer(t)
	dc, _ := diskcache.New(t.TempDir())
	s.diskCache = dc

	for _, what := range []string{"prewarm", "segments", "something-else"} {
		commitCacheFile(t, dc, "keep-"+what, "aac")
		if rec := serveAPI(s, "DELETE", "/api/v1/cache/playback?what="+what, ""); rec.Code != http.StatusNoContent {
			t.Fatalf("what=%s: status %d", what, rec.Code)
		}
		if _, ok := dc.Path("keep-"+what, "aac"); !ok {
			t.Fatalf("what=%s removed the persistent cache", what)
		}
	}

	if rec := serveAPI(s, "DELETE", "/api/v1/cache/playback?what=persistent", ""); rec.Code != http.StatusNoContent {
		t.Fatalf("persistent: status %d", rec.Code)
	}
	if _, count := dc.Stats(); count != 0 {
		t.Fatalf("persistent clear left %d files", count)
	}

	commitCacheFile(t, dc, "again", "aac")
	if rec := serveAPI(s, "DELETE", "/api/v1/cache/playback", ""); rec.Code != http.StatusNoContent {
		t.Fatalf("all: status %d", rec.Code)
	}
	if _, count := dc.Stats(); count != 0 {
		t.Fatalf("clearing everything left %d files", count)
	}
}

func TestCachePlaybackDeleteWithoutDiskCache(t *testing.T) {
	s := newSchedulerServer(t)
	if rec := serveAPI(s, "DELETE", "/api/v1/cache/playback", ""); rec.Code != http.StatusNoContent {
		t.Fatalf("status %d", rec.Code)
	}
}

func TestMVCacheEndpoints(t *testing.T) {
	s := &APIServer{}
	enabled, maxBytes, _, _ := MVCacheGetInfo()
	t.Cleanup(func() {
		if maxBytes > 0 {
			MVCacheSetMaxBytes(maxBytes)
		}
		MVCacheSetEnabled(enabled)
	})

	var info struct {
		Enabled   bool  `json:"enabled"`
		MaxBytes  int64 `json:"maxBytes"`
		SizeBytes int64 `json:"sizeBytes"`
	}
	rec := serveAPI(s, "GET", "/api/v1/cache/mv", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("GET status %d", rec.Code)
	}
	decodeJSON(t, rec.Body.String(), &info)
	if info.Enabled != enabled {
		t.Fatalf("GET reports enabled=%v, package says %v", info.Enabled, enabled)
	}

	rec = serveAPI(s, "PUT", "/api/v1/cache/mv", `{"enabled":true,"maxBytes":123456}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("PUT status %d: %s", rec.Code, rec.Body)
	}
	decodeJSON(t, rec.Body.String(), &info)
	if !info.Enabled || info.MaxBytes != 123456 {
		t.Fatalf("PUT result %+v", info)
	}

	rec = serveAPI(s, "PUT", "/api/v1/cache/mv", `{"enabled":false}`)
	decodeJSON(t, rec.Body.String(), &info)
	if info.Enabled {
		t.Fatalf("cache still enabled after disabling: %+v", info)
	}

	for _, body := range []string{`nope`, `{"enabled":"yes"}`, `{"maxBytes":"big"}`, `{"pad":"` + strings.Repeat("x", 5000) + `"}`} {
		if rec := serveAPI(s, "PUT", "/api/v1/cache/mv", body); rec.Code != http.StatusBadRequest {
			t.Errorf("body %.30q: status %d, want 400", body, rec.Code)
		}
	}

	if rec := serveAPI(s, "DELETE", "/api/v1/cache/mv", ""); rec.Code != http.StatusNoContent {
		t.Fatalf("DELETE status %d", rec.Code)
	}
}

// ── jobs ─────────────────────────────────────────────────────────────────────

func TestUnknownJobIsNotFoundForStatusAndCancel(t *testing.T) {
	s := newSchedulerServer(t)
	for _, method := range []string{"GET", "DELETE"} {
		if rec := serveAPI(s, method, "/api/v1/jobs/does-not-exist", ""); rec.Code != http.StatusNotFound {
			t.Errorf("%s: status %d, want 404", method, rec.Code)
		}
	}
}

func TestPlaybackContextSubmitsAJob(t *testing.T) {
	s := newSchedulerServer(t)
	rec := serveAPI(s, "PUT", "/api/v1/playback/context", `{"context":{"type":"album","id":"1","reason":"hover"},"tracks":[]}`)
	if rec.Code != http.StatusAccepted {
		t.Fatalf("status %d: %s", rec.Code, rec.Body)
	}
	var out map[string]string
	decodeJSON(t, rec.Body.String(), &out)
	if len(out["jobId"]) == 0 {
		t.Fatalf("no job id in %s", rec.Body)
	}
}

func TestPlaybackContextRejectsBadBodies(t *testing.T) {
	s := newSchedulerServer(t)
	for _, body := range []string{`nope`, `{"tracks":"x"}`, `{"currentIndex":"first"}`} {
		if rec := serveAPI(s, "PUT", "/api/v1/playback/context", body); rec.Code != http.StatusBadRequest {
			t.Errorf("body %q: status %d, want 400", body, rec.Code)
		}
	}
	huge := `{"tracks":[` + strings.Repeat(`{"id":"1"},`, 60000) + `{"id":"1"}]}`
	if rec := serveAPI(s, "PUT", "/api/v1/playback/context", huge); rec.Code != http.StatusBadRequest {
		t.Errorf("body over 512 KB: status %d, want 400", rec.Code)
	}
}

// ── library ──────────────────────────────────────────────────────────────────

func TestLibraryEndpointsWithoutAStore(t *testing.T) {
	s := &APIServer{}
	for _, c := range []struct{ method, path, body string }{
		{"GET", "/api/v1/library/status", ""},
		{"GET", "/api/v1/library/playlists", ""},
		{"GET", "/api/v1/library/playlists/p1/tracks", ""},
		{"GET", "/api/v1/library/albums/a1/tracks", ""},
		{"POST", "/api/v1/library/ingest", `{}`},
	} {
		if rec := serveAPI(s, c.method, c.path, c.body); rec.Code != http.StatusServiceUnavailable {
			t.Errorf("%s %s: status %d, want 503", c.method, c.path, rec.Code)
		}
	}
}

func TestLibrarySyncIsGone(t *testing.T) {
	if rec := serveAPI(&APIServer{}, "POST", "/api/v1/library/sync", ""); rec.Code != http.StatusGone {
		t.Fatalf("status %d, want 410", rec.Code)
	}
}

func TestLibraryTokenStoresBothTokens(t *testing.T) {
	s := &APIServer{}
	rec := serveAPI(s, "POST", "/api/v1/library/token", `{"musicUserToken":"mut-1","developerToken":"dev-1"}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("status %d: %s", rec.Code, rec.Body)
	}
	if s.token() != "dev-1" || s.musicUserToken() != "mut-1" {
		t.Fatalf("tokens not stored: dev %q, mut %q", s.token(), s.musicUserToken())
	}

	serveAPI(s, "POST", "/api/v1/library/token", `{"musicUserToken":"mut-2"}`)
	if s.token() != "dev-1" || s.musicUserToken() != "mut-2" {
		t.Fatalf("an absent developer token must not clear the stored one: dev %q, mut %q", s.token(), s.musicUserToken())
	}

	for name, body := range map[string]string{"not json": `nope`, "over 16 KB": `{"musicUserToken":"` + strings.Repeat("a", 17<<10) + `"}`} {
		if rec := serveAPI(s, "POST", "/api/v1/library/token", body); rec.Code != http.StatusBadRequest {
			t.Errorf("%s: status %d, want 400", name, rec.Code)
		}
	}
}

func TestLibraryIngestThenQuery(t *testing.T) {
	s := &APIServer{libStore: library.New(t.TempDir())}

	payload := `{
	  "songs": [
	    {"id":"l.s1","type":"library-songs","attributes":{"name":"One","artistName":"A","albumName":"Alb","durationInMillis":1000,"playParams":{"id":"l.s1","catalogId":"c1"}},"relationships":{"albums":{"data":[{"id":"l.al1"}]},"catalog":{"data":[{"id":"c1"}]}}},
	    {"id":"l.s2","type":"library-songs","attributes":{"name":"Two","artistName":"A","albumName":"Alb","durationInMillis":2000,"playParams":{"id":"l.s2","catalogId":"c2"}},"relationships":{"albums":{"data":[{"id":"l.al1"}]},"catalog":{"data":[{"id":"c2"}]}}}
	  ],
	  "albums": [{"id":"l.al1","type":"library-albums","attributes":{"name":"Alb","artistName":"A","trackCount":2}}],
	  "playlists": [{"id":"p.1","type":"library-playlists","attributes":{"name":"Mix"}}],
	  "playlistTracks": {"p.1":[
	    {"id":"l.s1","type":"library-songs","attributes":{"playParams":{"id":"l.s1","catalogId":"c1"}},"relationships":{"catalog":{"data":[{"id":"c1"}]}}},
	    {"id":"l.s2","type":"library-songs","attributes":{"playParams":{"id":"l.s2","catalogId":"c2"}},"relationships":{"catalog":{"data":[{"id":"c2"}]}}}
	  ]},
	  "revision": "r1"
	}`
	rec := serveAPI(s, "POST", "/api/v1/library/ingest", payload)
	if rec.Code != http.StatusOK {
		t.Fatalf("ingest status %d: %s", rec.Code, rec.Body)
	}
	var counts map[string]any
	decodeJSON(t, rec.Body.String(), &counts)
	if counts["songs"] != float64(2) || counts["albums"] != float64(1) || counts["playlists"] != float64(1) {
		t.Fatalf("ingest reported %v", counts)
	}

	var status map[string]any
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/library/status", "").Body.String(), &status)
	if status["songs"] != float64(2) || status["needsSync"] != false {
		t.Fatalf("status = %v", status)
	}

	var lists struct {
		Playlists []map[string]any `json:"playlists"`
	}
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/library/playlists", "").Body.String(), &lists)
	if len(lists.Playlists) != 1 {
		t.Fatalf("playlists = %v", lists.Playlists)
	}

	var tracks struct {
		Tracks []map[string]any `json:"tracks"`
		Cached bool             `json:"cached"`
	}
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/library/playlists/p.1/tracks", "").Body.String(), &tracks)
	if !tracks.Cached || len(tracks.Tracks) != 2 {
		t.Fatalf("cached playlist tracks = %+v", tracks)
	}

	tracks.Tracks = nil
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/library/albums/al1/tracks", "").Body.String(), &tracks)
	if len(tracks.Tracks) != 2 {
		t.Fatalf("album tracks via bare id: %+v", tracks)
	}
	tracks.Tracks = nil
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/library/albums/l.al1/tracks", "").Body.String(), &tracks)
	if len(tracks.Tracks) != 2 {
		t.Fatalf("album tracks via prefixed id: %+v", tracks)
	}
	tracks.Tracks = nil
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/library/albums/unknown/tracks", "").Body.String(), &tracks)
	if tracks.Tracks == nil || len(tracks.Tracks) != 0 {
		t.Fatalf("an unknown album must answer an empty list, not null: %+v", tracks)
	}
}

func TestLibraryIngestRejectsBadBody(t *testing.T) {
	s := &APIServer{libStore: library.New(t.TempDir())}
	for _, body := range []string{`nope`, `{"songs":"x"}`} {
		if rec := serveAPI(s, "POST", "/api/v1/library/ingest", body); rec.Code != http.StatusBadRequest {
			t.Errorf("body %q: status %d, want 400", body, rec.Code)
		}
	}
}

func TestLibraryPlaylistTracksInvalidAndUncachedIDs(t *testing.T) {
	s := &APIServer{libStore: library.New(t.TempDir())}
	s.setToken("dev-token") // so the lookup never falls back to fetching a developer token over the network

	// An id that cannot be a catalog or library id never reaches the upstream request.
	if rec := serveAPI(s, "GET", "/api/v1/library/playlists/bad%20id/tracks", ""); rec.Code != http.StatusBadRequest {
		t.Fatalf("invalid id: status %d, want 400", rec.Code)
	}
	if rec := serveAPI(s, "GET", "/api/v1/library/playlists/.hidden/tracks", ""); rec.Code != http.StatusBadRequest {
		t.Fatalf("leading-dot id: status %d, want 400", rec.Code)
	}

	// A well-formed but uncached id with no user token answers an empty, uncached list instead of calling out.
	var out struct {
		Tracks []any `json:"tracks"`
		Cached bool  `json:"cached"`
	}
	rec := serveAPI(s, "GET", "/api/v1/library/playlists/p.unknown/tracks", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("uncached id: status %d: %s", rec.Code, rec.Body)
	}
	decodeJSON(t, rec.Body.String(), &out)
	if out.Cached || len(out.Tracks) != 0 {
		t.Fatalf("uncached id answered %+v", out)
	}
}

// ── DRM (a build without the DRM layer) ──────────────────────────────────────

func TestDRMEndpointsWithoutABackend(t *testing.T) {
	s := &APIServer{lifecycle: &engineLifecycle{}}
	for _, c := range []struct{ method, path, body string }{
		{"POST", "/api/v1/drm/challenge", `{"reply":"123456"}`},
		{"POST", "/api/v1/drm/authenticate/cancel", ""},
		{"POST", "/api/v1/drm/logout", ""},
		{"DELETE", "/api/v1/drm/session", ""},
		{"POST", "/api/v1/drm/forget-device", ""},
	} {
		if rec := serveAPI(s, c.method, c.path, c.body); rec.Code != http.StatusServiceUnavailable {
			t.Errorf("%s %s: status %d, want 503", c.method, c.path, rec.Code)
		}
	}
	rec := serveAPI(s, "POST", "/api/v1/drm/authenticate", `{"email":"a@b.c","password":"pw"}`)
	if rec.Code != http.StatusServiceUnavailable {
		t.Errorf("authenticate without a backend: status %d, want 503", rec.Code)
	}
}

func TestDRMRequestValidation(t *testing.T) {
	s := &APIServer{lifecycle: &engineLifecycle{}}
	big := strings.Repeat("x", 5000)
	for _, c := range []struct{ name, path, body string }{
		{"authenticate: not json", "/api/v1/drm/authenticate", `nope`},
		{"authenticate: no email", "/api/v1/drm/authenticate", `{"password":"pw"}`},
		{"authenticate: no password", "/api/v1/drm/authenticate", `{"email":"a@b.c"}`},
		{"authenticate: over 4 KB", "/api/v1/drm/authenticate", `{"email":"` + big + `","password":"pw"}`},
		{"challenge: not json", "/api/v1/drm/challenge", `nope`},
		{"challenge: empty reply", "/api/v1/drm/challenge", `{"reply":""}`},
		{"challenge: over 4 KB", "/api/v1/drm/challenge", `{"reply":"` + big + `"}`},
	} {
		if rec := serveAPI(s, "POST", c.path, c.body); rec.Code != http.StatusBadRequest {
			t.Errorf("%s: status %d, want 400", c.name, rec.Code)
		}
	}
}

func TestDRMStatusReportsSessionAgeOnceFairPlayWasReady(t *testing.T) {
	s := &APIServer{lifecycle: newEngineLifecycle(newEpochManager()), backendName: "adamplay"}
	s.lifecycle.OnFairPlayReady(func() {})
	t.Cleanup(s.lifecycle.OnFairPlayLost)

	var out struct {
		Available    bool `json:"available"`
		ReadySinceMs int64
		SessionTTLMs int64
		Backend      struct{ Selected string }
	}
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/drm/status", "").Body.String(), &out)
	if out.Available {
		t.Fatal("a server without a DRM manager must not report DRM as available")
	}
	if out.ReadySinceMs == 0 || out.SessionTTLMs != drmSessionTTL.Milliseconds() {
		t.Fatalf("session age fields missing after FairPlayReady: %+v", out)
	}
	if out.Backend.Selected != "adamplay" {
		t.Fatalf("backend = %q", out.Backend.Selected)
	}
}

// ── catalog / metadata / lyrics / audio analysis: validation before any upstream call ──

func TestCatalogRoutesRejectMalformedIDsAndStorefronts(t *testing.T) {
	s := &APIServer{}
	long := strings.Repeat("1", 65)
	for _, p := range []string{
		"/api/v1/catalog/albums/", "/api/v1/catalog/playlists/", "/api/v1/catalog/artists/",
		"/api/v1/metadata/", "/api/v1/artwork/", "/api/v1/audioanalysis/",
	} {
		for name, suffix := range map[string]string{
			"leading dot id":    ".hidden",
			"space in id":       "a%20b",
			"id over 64 chars":  long,
			"slash in sf":       "123?sf=a/b",
			"sf with query":     "123?sf=us%26x",
			"sf with traversal": "123?sf=..",
		} {
			if rec := serveAPI(s, "GET", p+suffix, ""); rec.Code != http.StatusBadRequest {
				t.Errorf("GET %s%s (%s): status %d, want 400", p, suffix, name, rec.Code)
			}
		}
	}
}

func TestLyricsRejectsAnythingThatCouldEscapeThePathSegment(t *testing.T) {
	s := &APIServer{}
	for name, target := range map[string]string{
		"id with leading dot": "/api/v1/lyrics/.x",
		"storefront slash":    "/api/v1/lyrics/123?sf=us/../x",
		"type slash":          "/api/v1/lyrics/123?type=a/b",
		"type digits":         "/api/v1/lyrics/123?type=lyrics1",
		"type too long":       "/api/v1/lyrics/123?type=" + strings.Repeat("a", 33),
	} {
		if rec := serveAPI(s, "GET", target, ""); rec.Code != http.StatusBadRequest {
			t.Errorf("%s: status %d, want 400", name, rec.Code)
		}
	}
}

// ── metrics / runtime ────────────────────────────────────────────────────────

func TestMetricsAveragesAndP95(t *testing.T) {
	s := &APIServer{openLatency: ring.New(100), openCB: newCircuitBreaker(3, time.Minute)}

	var empty struct {
		SessionOpen struct {
			Count int     `json:"count"`
			AvgMs float64 `json:"avgMs"`
		} `json:"sessionOpen"`
	}
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/metrics", "").Body.String(), &empty)
	if empty.SessionOpen.Count != 0 || empty.SessionOpen.AvgMs != 0 {
		t.Fatalf("empty ring reported %+v", empty)
	}

	for i := int64(1); i <= 100; i++ {
		s.openLatency.Record(i)
	}
	var out struct {
		SessionOpen struct {
			Count int     `json:"count"`
			AvgMs float64 `json:"avgMs"`
			P95Ms float64 `json:"p95Ms"`
		} `json:"sessionOpen"`
		CircuitBreaker struct {
			State string `json:"state"`
		} `json:"circuitBreaker"`
	}
	decodeJSON(t, serveAPI(s, "GET", "/api/v1/metrics", "").Body.String(), &out)
	if out.SessionOpen.Count != 100 || out.SessionOpen.AvgMs != 50.5 || out.SessionOpen.P95Ms != 95 {
		t.Fatalf("metrics over 1..100: %+v", out.SessionOpen)
	}
	if out.CircuitBreaker.State == "" {
		t.Fatal("circuit breaker state missing")
	}
}

func TestRuntimeStatsIncludesSchedulerOnlyWhenPresent(t *testing.T) {
	var out map[string]any
	decodeJSON(t, serveAPI(&APIServer{}, "GET", "/api/v1/debug/runtime", "").Body.String(), &out)
	if out["goroutines"].(float64) < 1 || out["heapAllocBytes"].(float64) <= 0 {
		t.Fatalf("runtime stats = %v", out)
	}
	if _, has := out["prefetch"]; has {
		t.Fatal("prefetch stats reported without a scheduler")
	}

	decodeJSON(t, serveAPI(newSchedulerServer(t), "GET", "/api/v1/debug/runtime", "").Body.String(), &out)
	if _, has := out["prefetch"]; !has {
		t.Fatal("prefetch stats missing with a scheduler")
	}
}

func TestStatusEndpoint(t *testing.T) {
	rec := serveAPI(&APIServer{}, "GET", "/api/v1/status", "")
	if rec.Code != http.StatusOK || strings.TrimSpace(rec.Body.String()) != `{"status":"ok"}` {
		t.Fatalf("status endpoint: %d %s", rec.Code, rec.Body)
	}
	if got := rec.Header().Get("Access-Control-Allow-Origin"); got != "https://music.apple.com" {
		t.Fatalf("ACAO = %q", got)
	}
}
