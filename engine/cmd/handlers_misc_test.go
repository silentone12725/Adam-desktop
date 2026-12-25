package main

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"engine/core/drm"
	"engine/core/export"
	"engine/utils/aacstream"
)

// ── VLC endpoints on a machine without libvlc ────────────────────────────────

func TestEveryVLCEndpointAnswers503WithoutAPlayer(t *testing.T) {
	s := &APIServer{}
	for _, c := range []struct{ method, path, body string }{
		{"POST", "/api/v1/vlc/load", `{"sessionId":"x"}`},
		{"POST", "/api/v1/vlc/pause", ""},
		{"POST", "/api/v1/vlc/resume", ""},
		{"POST", "/api/v1/vlc/stop", ""},
		{"GET", "/api/v1/vlc/time", ""},
		{"POST", "/api/v1/vlc/seek", `{"posMs":1000,"sessionId":"x"}`},
		{"POST", "/api/v1/vlc/volume", `{"volume":50}`},
	} {
		rec := serveAPI(s, c.method, c.path, c.body)
		if rec.Code != http.StatusServiceUnavailable || !strings.Contains(rec.Body.String(), "libvlc not available") {
			t.Errorf("%s %s: %d %q, want 503 libvlc not available", c.method, c.path, rec.Code, strings.TrimSpace(rec.Body.String()))
		}
	}
}

func TestVLCSessionGateOwnership(t *testing.T) {
	var g vlcGate
	if g.owns("") || g.owns("a") {
		t.Fatal("an empty gate must own nothing, including the empty id")
	}
	g.set("a")
	if !g.owns("a") || g.owns("b") || g.owns("") {
		t.Fatal("the gate must own exactly the session it was given")
	}
	g.clear()
	if g.owns("a") {
		t.Fatal("a cleared gate still owns the old session")
	}
}

// ── where the player reads a track from ──────────────────────────────────────

func TestOpenVLCSourceWithoutADiskCacheFallsBackToHTTP(t *testing.T) {
	src, err := (&APIServer{}).openVLCSource("id", "asset", "q")
	if src != nil || err != nil {
		t.Fatalf("got (%v, %v), want (nil, nil) so the caller streams over loopback HTTP", src, err)
	}
}

func TestOpenVLCSourceReadsACommittedFile(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return errors.New("must not download") }})
	pw, err := s.diskCache.BeginPut("asset", "q")
	if err != nil || pw == nil {
		t.Fatal(err)
	}
	pw.Write([]byte("0123456789"))
	if err := pw.Commit(); err != nil {
		t.Fatal(err)
	}

	src, err := s.openVLCSource("id", "asset", "q")
	if err != nil || src == nil {
		t.Fatalf("got (%v, %v)", src, err)
	}
	if src.Size() != 10 {
		t.Fatalf("Size() = %d, want 10", src.Size())
	}
	src.Abort() // reads of a finished file never block: Abort is a no-op
	buf := make([]byte, 4)
	if _, err := src.Seek(3, io.SeekStart); err != nil {
		t.Fatal(err)
	}
	if n, err := io.ReadFull(src, buf); n != 4 || err != nil || string(buf) != "3456" {
		t.Fatalf("read after seek = %d %v %q", n, err, buf)
	}
	src.Close()
}

func TestOpenVLCSourceStartsADownloadAndStreamsItWhileItGrows(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(w io.Writer) error { _, err := io.WriteString(w, "downloaded-track"); return err }})
	sess := openSession(t, s, "dl-1")

	src, err := s.openVLCSource(sess.ID, sess.AssetID, "aac")
	if err != nil || src == nil {
		t.Fatalf("got (%v, %v)", src, err)
	}
	defer src.Close()
	waitFor(t, "the download to commit", func() bool { _, ok := s.diskCache.Path(sess.AssetID, "aac"); return ok })

	got, err := io.ReadAll(src)
	if err != nil || string(got) != "downloaded-track" {
		t.Fatalf("read %q (err %v), want the downloaded bytes", got, err)
	}
}

func TestOpenVLCSourceJoinsADownloadAlreadyInProgress(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return errors.New("must not start a second download") }})
	spw, err := s.diskCache.BeginStreamingPut("asset", "q")
	if err != nil || spw == nil {
		t.Fatal(err)
	}
	defer spw.Discard()
	spw.Write([]byte("partial"))

	src, err := s.openVLCSource("id", "asset", "q")
	if err != nil || src == nil {
		t.Fatalf("got (%v, %v)", src, err)
	}
	src.Abort()
	src.Close()
}

func TestOpenVLCSourceFallsBackWhenAPlainPrecacheHoldsTheKey(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return nil }})
	pw, err := s.diskCache.BeginPut("asset", "q") // a non-streaming writer owns the key
	if err != nil || pw == nil {
		t.Fatal(err)
	}
	defer pw.Discard()
	if src, err := s.openVLCSource("id", "asset", "q"); src != nil || err != nil {
		t.Fatalf("got (%v, %v), want (nil, nil) so the caller streams uncached", src, err)
	}
}

// The engine's port speaks only TLS, so a load that cannot have a source waits for one instead of handing libvlc a URL.
func TestAwaitVLCSourceWaitsForAPlainPrecacheToCommit(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return errors.New("must not start a download") }})
	pw, err := s.diskCache.BeginPut("asset", "q")
	if err != nil || pw == nil {
		t.Fatal(err)
	}
	go func() {
		time.Sleep(250 * time.Millisecond)
		pw.Write([]byte("committed bytes"))
		pw.Commit()
	}()
	src, err := s.awaitVLCSource(context.Background(), "id", "asset", "q")
	if err != nil || src == nil {
		t.Fatalf("got (%v, %v)", src, err)
	}
	defer src.Close()
	if src.Size() != int64(len("committed bytes")) {
		t.Fatalf("size = %d, want the committed file", src.Size())
	}
}

func TestAwaitVLCSourceGivesUpWhenTheCallerGoes(t *testing.T) {
	s := newSessionServer(t, songProvider{stream: func(io.Writer) error { return nil }})
	pw, err := s.diskCache.BeginPut("asset", "q")
	if err != nil || pw == nil {
		t.Fatal(err)
	}
	defer pw.Discard()
	ctx, cancel := context.WithTimeout(context.Background(), 150*time.Millisecond)
	defer cancel()
	if src, err := s.awaitVLCSource(ctx, "id", "asset", "q"); src != nil || !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("got (%v, %v), want the context's error", src, err)
	}
}

func TestAwaitVLCSourceWithoutADiskCacheSaysSo(t *testing.T) {
	if _, err := (&APIServer{}).awaitVLCSource(context.Background(), "id", "asset", "q"); !errors.Is(err, errNoDiskCache) {
		t.Fatalf("err = %v", err)
	}
}

// ── export: what is rejected before any work is queued ───────────────────────

func newExportServer(t *testing.T) (*APIServer, string) {
	t.Helper()
	root := t.TempDir()
	em := export.NewManager(nil, nil, export.Options{OutputRoots: []string{root}})
	t.Cleanup(em.Stop)
	s := &APIServer{em: em, session: drm.NewSessionManager(t.TempDir())}
	s.setToken("dev-token")
	return s, root
}

func TestExportCreateNeedsCredentials(t *testing.T) {
	s := &APIServer{em: export.NewManager(nil, nil, export.Options{}), session: drm.NewSessionManager(t.TempDir())}
	t.Cleanup(s.em.Stop)
	rec := serveAPI(s, "POST", "/api/v1/export", `{"assetId":"1"}`)
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("status %d, want 401", rec.Code)
	}
	rec = serveAPI(s, "POST", "/api/v1/export", `{"assetId":"1","token":"t"}`)
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("a token without a media-user token: status %d, want 401", rec.Code)
	}
}

func TestExportCreateRejectsBadRequests(t *testing.T) {
	s, _ := newExportServer(t)
	outside := t.TempDir() // a real directory, but not one of the allowed roots
	for name, body := range map[string]string{
		"not json":              `nope`,
		"no asset id":           `{"token":"t","mut":"m"}`,
		"output dir off limits": `{"assetId":"1","token":"t","mut":"m","outputDir":"` + outside + `"}`,
		"ffmpeg is not ffmpeg":  `{"assetId":"1","token":"t","mut":"m","options":{"ffmpegPath":"/bin/ls"}}`,
		"vlc is not vlc":        `{"assetId":"1","token":"t","mut":"m","options":{"vlcPath":"/bin/ls"}}`,
		"body over 64 KB":       `{"assetId":"1","pad":"` + strings.Repeat("x", 70<<10) + `"}`,
	} {
		if rec := serveAPI(s, "POST", "/api/v1/export", body); rec.Code != http.StatusBadRequest {
			t.Errorf("%s: status %d, want 400 (%s)", name, rec.Code, strings.TrimSpace(rec.Body.String()))
		}
	}
}

func TestExportCreateAfterTheQueueClosedIsRejectedAndDowngradesUndecryptableQuality(t *testing.T) {
	s, root := newExportServer(t)
	s.em.Stop()
	// Lossless and Atmos are asked for, but this build has no DRM: the request is downgraded, then refused because
	// the queue is closed, which is the one outcome that needs no worker (and so no network).
	rec := serveAPI(s, "POST", "/api/v1/export",
		`{"assetId":"1","token":"t","mut":"m","outputDir":"`+root+`","capabilities":{"lossless":true,"atmos":true}}`)
	if rec.Code != http.StatusBadRequest || !strings.Contains(rec.Body.String(), "closed") {
		t.Fatalf("%d %s, want 400 export queue is closed", rec.Code, rec.Body)
	}
}

func TestExportJobLookupsForUnknownIDs(t *testing.T) {
	s, _ := newExportServer(t)
	var list []any
	rec := serveAPI(s, "GET", "/api/v1/export", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("list: status %d", rec.Code)
	}
	decodeJSON(t, rec.Body.String(), &list)
	if len(list) != 0 {
		t.Fatalf("a fresh manager lists %d jobs", len(list))
	}
	for _, c := range []struct{ method, path string }{
		{"GET", "/api/v1/export/nope"},
		{"DELETE", "/api/v1/export/nope"},
	} {
		if rec := serveAPI(s, c.method, c.path, ""); rec.Code != http.StatusNotFound {
			t.Errorf("%s %s: status %d, want 404", c.method, c.path, rec.Code)
		}
	}
}

func TestExportRetryNeedsCredentialsThenReportsUnknownJobs(t *testing.T) {
	root := t.TempDir()
	sessionDir := t.TempDir()
	em := export.NewManager(nil, nil, export.Options{OutputRoots: []string{root}})
	t.Cleanup(em.Stop)
	s := &APIServer{em: em, session: drm.NewSessionManager(sessionDir)}

	if rec := serveAPI(s, "POST", "/api/v1/export/nope/retry", ""); rec.Code != http.StatusUnauthorized {
		t.Fatalf("no credentials: status %d, want 401", rec.Code)
	}
	s.setToken("dev-token")
	if err := os.WriteFile(filepath.Join(sessionDir, "MUSIC_TOKEN"), []byte("mut-from-file\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if rec := serveAPI(s, "POST", "/api/v1/export/nope/retry", ""); rec.Code != http.StatusNotFound {
		t.Fatalf("unknown job: status %d, want 404", rec.Code)
	}
}

// ── token and session helpers ────────────────────────────────────────────────

func TestAcceptLanguageIsReducedToTheFirstTag(t *testing.T) {
	s := &APIServer{}
	for header, want := range map[string]string{
		"":                           "en-US",
		"fr-FR":                      "fr-FR",
		"de-DE,de;q=0.9,en;q=0.8":    "de-DE",
		"ja;q=0.9":                   "ja",
		"  pt-BR  , en":              "pt-BR",
		";q=0.5":                     "en-US",
		",en":                        "en-US",
		"en-GB;q=0.7,fr;q=0.5,*;q=0": "en-GB",
	} {
		r := httptest.NewRequest("GET", "/", nil)
		if header != "" {
			r.Header.Set("Accept-Language", header)
		}
		if got := s.lang(r); got != want {
			t.Errorf("Accept-Language %q -> %q, want %q", header, got, want)
		}
	}
}

func TestMediaUserTokenAndStorefrontComeFromTheSessionFiles(t *testing.T) {
	dir := t.TempDir()
	s := &APIServer{session: drm.NewSessionManager(dir)}
	if s.mediaUserToken() != "" || s.storefront() != "" {
		t.Fatal("no files, no values")
	}
	os.WriteFile(filepath.Join(dir, "MUSIC_TOKEN"), []byte("file-mut\n"), 0o600)
	os.WriteFile(filepath.Join(dir, "STOREFRONT_ID"), []byte("143444-2,31\n"), 0o600)
	if s.mediaUserToken() != "file-mut" {
		t.Fatalf("mediaUserToken = %q", s.mediaUserToken())
	}
	if s.storefront() != "143444" {
		t.Fatalf("storefront = %q, want the platform suffix stripped (143444)", s.storefront())
	}

	if s.musicUserToken() != "file-mut" {
		t.Fatal("without a web token the session file is the Music-User-Token")
	}
	s.setMusicUserToken("web-mut")
	if s.musicUserToken() != "web-mut" {
		t.Fatal("the web player's token must win over the file")
	}
	mut, sf := s.webSessionTokens()
	if mut != "web-mut" || sf != "" {
		t.Fatalf("webSessionTokens = %q, %q; only what the page supplied, never the files", mut, sf)
	}
	s.setMusicUserToken("")
	s.setToken("")
	if s.musicUserToken() != "web-mut" || s.token() != "" {
		t.Fatal("an empty token must be ignored, not stored")
	}
}

func TestTokensSurviveConcurrentUse(t *testing.T) {
	s := &APIServer{}
	var wg sync.WaitGroup
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			for j := 0; j < 200; j++ {
				s.setToken("dev")
				s.setMusicUserToken("mut")
				_ = s.token()
				_ = s.musicUserToken()
				_, _ = s.webSessionTokens()
			}
		}(i)
	}
	wg.Wait()
	if s.token() != "dev" || s.musicUserToken() != "mut" {
		t.Fatalf("tokens = %q / %q", s.token(), s.musicUserToken())
	}
}

func TestExportRootsDefaultToHomeAndHonourTheEnvironment(t *testing.T) {
	t.Setenv("ADAM_EXPORT_ROOTS", "")
	roots := exportRoots()
	if len(roots) != 1 || roots[0] == "" {
		t.Fatalf("default roots = %v", roots)
	}
	if home, err := os.UserHomeDir(); err == nil && roots[0] != home {
		t.Fatalf("default root %q, want the home directory %q", roots[0], home)
	}
	t.Setenv("ADAM_EXPORT_ROOTS", "/a"+string(os.PathListSeparator)+"/b")
	if got := exportRoots(); len(got) != 2 || got[0] != "/a" || got[1] != "/b" {
		t.Fatalf("ADAM_EXPORT_ROOTS ignored: %v", got)
	}
}

func TestPrivateTempDirIsPrivate(t *testing.T) {
	dir := privateTempDir()
	st, err := os.Stat(dir)
	if err != nil || !st.IsDir() {
		t.Fatalf("not a directory: %v", err)
	}
	if st.Mode().Perm()&0o077 != 0 {
		t.Fatalf("mode %v lets other users in; it holds the Apple session", st.Mode().Perm())
	}
}

func TestEventBusIDsAreStrictlyOrdered(t *testing.T) {
	b := newTestBus()
	a, c := b.nextID(), b.nextID()
	if c != a+1 {
		t.Fatalf("ids %d then %d", a, c)
	}
	id, ch, _, _ := b.subscribeAndReplay(-1)
	b.unsubscribe(id)
	if _, open := <-ch; open {
		t.Fatal("an unsubscribed channel stayed open")
	}
	b.unsubscribe(id) // a second unsubscribe is harmless
}

func TestCORSHeadersForPrivateNetworkPreflight(t *testing.T) {
	h := corsPreflightHandler(http.HandlerFunc(func(http.ResponseWriter, *http.Request) {}))
	r := loopbackReq("OPTIONS", "/api/v1/status", "")
	r.Header.Set("Origin", "https://music.apple.com")
	r.Header.Set("Access-Control-Request-Private-Network", "true")
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, r)
	if rec.Code != http.StatusNoContent || rec.Header().Get("Access-Control-Allow-Private-Network") != "true" {
		t.Fatalf("%d %v", rec.Code, rec.Header())
	}
	if !strings.Contains(rec.Header().Get("Access-Control-Allow-Headers"), "Last-Event-ID") {
		t.Fatalf("Allow-Headers = %q; SSE reconnects need Last-Event-ID", rec.Header().Get("Access-Control-Allow-Headers"))
	}
}

func TestLoopbackHostAndOriginParsing(t *testing.T) {
	for host, want := range map[string]bool{
		"127.0.0.1": true, "127.0.0.1:20025": true, "localhost": true, "localhost:1": true,
		"[::1]": true, "[::1]:20025": true, "::1": true,
		"": false, "127.0.0.2": false, "0.0.0.0": false, "127.0.0.1.evil.test": false, "evil.test:20025": false,
	} {
		if got := isLoopbackHost(host); got != want {
			t.Errorf("isLoopbackHost(%q) = %v, want %v", host, got, want)
		}
	}
	listenPort.Store(23456)
	t.Cleanup(func() { listenPort.Store(0) })
	if enginePort() != "23456" {
		t.Fatalf("enginePort = %q", enginePort())
	}
	if !isAllowedOrigin("http://127.0.0.1:23456") || isAllowedOrigin("http://127.0.0.1:20025") {
		t.Fatal("only the engine's own port is an allowed loopback origin")
	}
	for _, bad := range []string{"ftp://127.0.0.1:23456", "http://127.0.0.1:23456/path", "://", "http://user@evil.test"} {
		if isAllowedOrigin(bad) {
			t.Errorf("origin %q was allowed", bad)
		}
	}
}

// ── start-up pieces ──────────────────────────────────────────────────────────

func TestLoadConfig(t *testing.T) {
	savedConfig := Config
	t.Cleanup(func() { Config = savedConfig })

	// t.Chdir returns to the old directory before the temp dir is removed, which Windows requires.
	t.Chdir(t.TempDir())
	if err := loadConfig(); err == nil {
		t.Fatal("a missing config.yaml was not reported")
	}

	os.WriteFile("config.yaml", []byte("storefront: [unterminated"), 0o600)
	if err := loadConfig(); err == nil {
		t.Fatal("malformed YAML was accepted")
	}

	os.WriteFile("config.yaml", []byte("storefront: gb\nlanguage: en-GB\n"), 0o600)
	if err := loadConfig(); err != nil || Config.Storefront != "gb" || Config.Language != "en-GB" {
		t.Fatalf("valid config: err=%v config=%+v", err, Config)
	}

	for _, sf := range []string{"", "usa", "u"} {
		os.WriteFile("config.yaml", []byte("storefront: \""+sf+"\"\n"), 0o600)
		if err := loadConfig(); err != nil || Config.Storefront != "us" {
			t.Fatalf("storefront %q: err=%v got %q, want the us default", sf, err, Config.Storefront)
		}
	}
}

func TestLogColorTagsOnlyOnATerminal(t *testing.T) {
	saved := ttyColors
	t.Cleanup(func() { ttyColors = saved })

	ttyColors = false
	if colorTag(_cRed, "[x]") != "[x]" || tagInfo("[x]") != "[x]" {
		t.Fatal("colour codes were emitted to a non-terminal")
	}
	ttyColors = true
	got := tagInfo("[x]")
	if !strings.HasPrefix(got, _cCyan+_cBold) || !strings.HasSuffix(got, "[x]"+_cReset) {
		t.Fatalf("tagInfo = %q", got)
	}
}

func TestMVPrefsRoundTripThroughTheirFile(t *testing.T) {
	enabled := aacstream.MVCacheEnabled()
	maxBytes := aacstream.MVCacheMaxBytes()
	prefMax := mvCachePrefMaxBytes.Load()
	t.Cleanup(func() {
		aacstream.SetMVCacheMaxBytes(maxBytes)
		mvCachePrefMaxBytes.Store(prefMax)
		_ = enabled
	})

	path := mvPrefsPath()
	if !strings.HasPrefix(path, os.Getenv("XDG_CACHE_HOME")) {
		t.Fatalf("MV prefs path %q is outside the test cache dir; the real profile would be written", path)
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		t.Fatal(err)
	}

	os.WriteFile(path, []byte(`{"enabled":true,"maxBytes":7777}`), 0o600)
	loadMVPrefs()
	if aacstream.MVCacheMaxBytes() != 7777 || mvCachePrefMaxBytes.Load() != 7777 {
		t.Fatalf("enabled prefs not applied: cache %d pref %d", aacstream.MVCacheMaxBytes(), mvCachePrefMaxBytes.Load())
	}

	os.WriteFile(path, []byte(`{"enabled":false,"maxBytes":8888}`), 0o600)
	loadMVPrefs()
	if aacstream.MVCacheEnabled() || mvCachePrefMaxBytes.Load() != 8888 {
		t.Fatalf("disabled prefs: enabled=%v pref=%d; the size is remembered but the cache is off", aacstream.MVCacheEnabled(), mvCachePrefMaxBytes.Load())
	}

	os.WriteFile(path, []byte(`{not json`), 0o600)
	loadMVPrefs() // a corrupt file keeps the current settings
	if mvCachePrefMaxBytes.Load() != 8888 {
		t.Fatal("a corrupt prefs file changed the settings")
	}

	saveMVPrefs()
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var p mvCachePrefs
	if err := json.Unmarshal(raw, &p); err != nil || p.Enabled || p.MaxBytes != 8888 {
		t.Fatalf("saved prefs %s (err %v)", raw, err)
	}
	if _, err := os.Stat(path + ".tmp"); err == nil {
		t.Fatal("the temp file from the atomic write was left behind")
	}
	if st, _ := os.Stat(path); st.Mode().Perm() != 0o600 {
		t.Fatalf("prefs mode %v, want 0600", st.Mode().Perm())
	}
}

func TestStreamingMediaNeverHangsOnAClosedContext(t *testing.T) {
	// streamMedia must stay silent (no 502) when the client already left.
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	r := httptest.NewRequest("GET", "/", nil).WithContext(ctx)
	rec := httptest.NewRecorder()
	streamMedia(rec, r, func(io.Writer) error { return errors.New("pipe closed") }, "audio/mp4")
	if rec.Body.Len() != 0 {
		t.Fatalf("wrote %q to a client that is gone", rec.Body)
	}

	rec = httptest.NewRecorder()
	streamMedia(rec, httptest.NewRequest("GET", "/", nil), func(io.Writer) error { return errors.New("upstream down") }, "audio/mp4")
	if rec.Code != http.StatusBadGateway {
		t.Fatalf("failure before any byte: status %d, want 502", rec.Code)
	}
	_ = time.Second
}
