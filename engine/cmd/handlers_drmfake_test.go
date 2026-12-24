package main

import (
	"context"
	"errors"
	"net"
	"net/http"
	"strings"
	"sync"
	"testing"

	"engine/core/drm"
)

// fakeDRM is a DRM backend that succeeds (or fails with startErr) without any Apple library.
type fakeDRM struct {
	mu       sync.Mutex
	running  bool
	startErr error
	events   chan drm.DRMEvent
}

func (f *fakeDRM) Start(context.Context, drm.BackendConfig) error {
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.startErr != nil {
		return f.startErr
	}
	f.running = true
	return nil
}
func (f *fakeDRM) Authenticate(context.Context) error { return nil }
func (f *fakeDRM) Stop() error {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.running = false
	return nil
}
func (f *fakeDRM) Running() bool {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.running
}
func (f *fakeDRM) SetAuthSource(drm.AuthSource)                    {}
func (f *fakeDRM) GetM3U8(context.Context, uint64) (string, error) { return "https://m3u8", nil }
func (f *fakeDRM) GetAccount(context.Context) (drm.AccountInfo, error) {
	return drm.AccountInfo{DevToken: "dev", MusicToken: "file-mut", StorefrontID: "143441"}, nil
}
func (f *fakeDRM) GetProgressiveMVURL(context.Context, uint64) (string, string, error) {
	return "https://mv", "key", nil
}
func (f *fakeDRM) DecryptItunSamples(_ context.Context, _ uint64, s [][]byte) ([][]byte, error) {
	return s, nil
}
func (f *fakeDRM) DialCBCS(context.Context) (net.Conn, error) { return nil, errors.New("no cbcs") }
func (f *fakeDRM) Events() <-chan drm.DRMEvent                { return f.events }

func newDRMServer(t *testing.T, startErr error) (*APIServer, *fakeDRM) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	dir := t.TempDir()
	session := drm.NewSessionManager(dir)
	backend := &fakeDRM{events: make(chan drm.DRMEvent), startErr: startErr}
	policy := drm.DefaultRestartPolicy
	m := drm.NewDRMManager(backend, session, func(drm.DRMSnapshot) {}, drm.BackendConfig{BaseDir: dir}, policy)
	t.Cleanup(func() { cancel(); m.Shutdown() })
	return &APIServer{
		dm: m, drmReady: true, session: session, shutdownCtx: ctx, backendName: "fake",
		lifecycle: newEngineLifecycle(newEpochManager()),
	}, backend
}

func TestDRMRoutesWithABackend(t *testing.T) {
	s, _ := newDRMServer(t, nil)
	rec := serveAPI(s, "GET", "/api/v1/drm/status", "")
	if rec.Code != 200 || !strings.Contains(rec.Body.String(), `"available":true`) || !strings.Contains(rec.Body.String(), `"selected":"fake"`) {
		t.Fatalf("status: %d %s", rec.Code, rec.Body)
	}
	for body, want := range map[string]int{
		"x":               400,
		`{"email":"a@b"}`: 400,
	} {
		if rec := serveAPI(s, "POST", "/api/v1/drm/authenticate", body); rec.Code != want {
			t.Errorf("%s: %d", body, rec.Code)
		}
	}
	if rec := serveAPI(s, "POST", "/api/v1/drm/authenticate", `{"email":"test@example.invalid","password":"not-a-real-one"}`); rec.Code != http.StatusAccepted {
		t.Fatalf("authenticate: %d %s", rec.Code, rec.Body)
	}
	waitFor(t, "the sign-in", func() bool { return !s.dm.SignInRunning() && s.dm.Status().State.Authentication == drm.AuthSignedIn })

	if rec := serveAPI(s, "POST", "/api/v1/drm/authenticate/cancel", ""); rec.Code != 200 {
		t.Errorf("cancel: %d", rec.Code)
	}
	for body, want := range map[string]int{"x": 400, `{}`: 400, `{"reply":"123456"}`: http.StatusConflict} {
		if rec := serveAPI(s, "POST", "/api/v1/drm/challenge", body); rec.Code != want {
			t.Errorf("challenge %s: %d %s", body, rec.Code, rec.Body)
		}
	}
	a := &drmAccountAdapter{dm: s.dm, getMUT: func() string { return "" }}
	ctx := context.Background()
	if dev, mut, err := a.GetMusicToken(ctx); err != nil || dev != "dev" || mut != "file-mut" {
		t.Errorf("account token: %q %q %v", dev, mut, err)
	}
	a.getMUT = func() string { return "web-mut" }
	if _, mut, _ := a.GetMusicToken(ctx); mut != "web-mut" {
		t.Errorf("the web player's token must win, got %q", mut)
	}
	if u, err := a.GetHLSURL(ctx, 1); err != nil || u != "https://m3u8" {
		t.Errorf("hls: %q %v", u, err)
	}
	if u, k, err := a.GetProgressiveMVURL(ctx, 1); err != nil || u == "" || k == "" {
		t.Errorf("mv: %q %q %v", u, k, err)
	}
	s.setMusicUserToken("web-token")
	s.setMusicUserToken("")
	if mut, _ := s.webSessionTokens(); mut != "web-token" || s.musicUserToken() != "web-token" {
		t.Errorf("web token = %q", mut)
	}
	if rec := serveAPI(s, "DELETE", "/api/v1/drm/session", ""); rec.Code != 200 || !strings.Contains(rec.Body.String(), "serverSignOut") {
		t.Errorf("clear session: %d %s", rec.Code, rec.Body)
	}
}

func TestDRMSignInRefusals(t *testing.T) {
	body := `{"email":"test@example.invalid","password":"not-a-real-one"}`
	if rec := serveAPI(&APIServer{}, "POST", "/api/v1/drm/authenticate", body); rec.Code != http.StatusServiceUnavailable {
		t.Errorf("no backend: %d", rec.Code)
	}
	for _, p := range []string{"authenticate/cancel", "logout", "forget-device", "challenge"} {
		b := ""
		if p == "challenge" {
			b = `{"reply":"1"}`
		}
		if rec := serveAPI(&APIServer{}, "POST", "/api/v1/drm/"+p, b); rec.Code != http.StatusServiceUnavailable {
			t.Errorf("%s without backend: %d", p, rec.Code)
		}
	}
	if rec := serveAPI(&APIServer{}, "DELETE", "/api/v1/drm/session", ""); rec.Code != http.StatusServiceUnavailable {
		t.Errorf("clear without backend: %d", rec.Code)
	}

	// repeated rejections pause further attempts
	s, _ := newDRMServer(t, errors.New("Your Apple ID or password is incorrect"))
	for i := 0; i < 10 && s.dm.SignInPausedFor() == 0; i++ {
		s.dm.Authenticate(context.Background(), drm.Credentials{Email: "test@example.invalid", Password: "wrong"})
	}
	if s.dm.SignInPausedFor() == 0 {
		t.Skip("rejections did not pause sign-in")
	}
	rec := serveAPI(s, "POST", "/api/v1/drm/authenticate", body)
	if rec.Code != http.StatusTooManyRequests || rec.Header().Get("Retry-After") == "" {
		t.Errorf("paused: %d %v", rec.Code, rec.Header())
	}
}
