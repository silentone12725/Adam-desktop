package main

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"engine/core/drm"
)

type identityStub struct {
	drm.DRMBackend
	events chan drm.DRMEvent
}

func (b *identityStub) SetAuthSource(drm.AuthSource)                   {}
func (b *identityStub) Events() <-chan drm.DRMEvent                    { return b.events }
func (b *identityStub) Running() bool                                  { return false }
func (b *identityStub) Start(context.Context, drm.BackendConfig) error { return nil }
func (b *identityStub) Stop() error                                    { return nil }

type identityRig struct {
	t    *testing.T
	s    *APIServer
	mux  *http.ServeMux
	base string
	stub *identityStub
}

func newIdentityRig(t *testing.T) *identityRig {
	t.Helper()
	t.Setenv("ADAM_DEVICE_PROFILE", "")
	base := filepath.Join(t.TempDir(), "files")
	if err := os.MkdirAll(base, 0o700); err != nil {
		t.Fatal(err)
	}
	stub := &identityStub{events: make(chan drm.DRMEvent, 4)}
	m := drm.NewDRMManager(stub, drm.NewSessionManager(base), nil, drm.BackendConfig{},
		drm.RestartPolicy{StartupTimeout: time.Second, AuthTimeout: time.Second})
	s := &APIServer{dm: m}
	mux := http.NewServeMux()
	s.registerIdentityRoutes(newRouteTable(mux))
	return &identityRig{t: t, s: s, mux: mux, base: base, stub: stub}
}

func (r *identityRig) put(name, content string) {
	r.t.Helper()
	if err := os.WriteFile(filepath.Join(r.base, name), []byte(content), 0o600); err != nil {
		r.t.Fatal(err)
	}
}

func (r *identityRig) setAuth(a drm.AuthState) {
	r.t.Helper()
	r.stub.events <- drm.DRMEvent{Snapshot: drm.DRMSnapshot{State: drm.DRMState{Authentication: a}}}
	deadline := time.Now().Add(2 * time.Second)
	for r.s.dm.Status().State.Authentication != a {
		if time.Now().After(deadline) {
			r.t.Fatal("the state did not change")
		}
		time.Sleep(5 * time.Millisecond)
	}
}

func (r *identityRig) call(method, path, token string, body any) *httptest.ResponseRecorder {
	r.t.Helper()
	var rd *bytes.Reader
	if body == nil {
		rd = bytes.NewReader(nil)
	} else if b, ok := body.([]byte); ok {
		rd = bytes.NewReader(b)
	} else {
		b, _ := json.Marshal(body)
		rd = bytes.NewReader(b)
	}
	req := httptest.NewRequest(method, path, rd)
	if token != "" {
		req.Header.Set(identityTokenHeader, token)
	}
	rec := httptest.NewRecorder()
	r.mux.ServeHTTP(rec, req)
	return rec
}

func (r *identityRig) state() (identityState, string) {
	r.t.Helper()
	rec := r.call("GET", "/api/v1/drm/identity", "", nil)
	if rec.Code != 200 {
		r.t.Fatalf("GET identity: %d %s", rec.Code, rec.Body)
	}
	var st identityState
	if err := json.Unmarshal(rec.Body.Bytes(), &st); err != nil {
		r.t.Fatal(err)
	}
	return st, rec.Body.String()
}

func TestIdentityStateRouteHidesSecretsAndIssuesAToken(t *testing.T) {
	r := newIdentityRig(t)
	r.put("device-id", "0123456789abcdef\n")
	r.put("adi.pb", "SECRET-RECORD")
	st, raw := r.state()
	if st.Token == "" || st.Locked || st.MaxSaved != 10 || st.MinPassphrase != 10 || len(st.Presets) < 6 || st.Presets[0].Profile != "samsung-s9" {
		t.Fatalf("state: %+v", st)
	}
	if !st.Active.Registered || st.Active.Profile != "samsung-s9" || st.Saved == nil {
		t.Fatalf("active: %+v", st.Active)
	}
	for _, secret := range []string{"0123456789abcdef", "SECRET-RECORD", "adi.pb"} {
		if strings.Contains(raw, secret) {
			t.Fatalf("the state response leaks %q: %s", secret, raw)
		}
	}
	rec := r.call("GET", "/api/v1/drm/identity", "", nil)
	if rec.Header().Get("Cache-Control") != "no-store" {
		t.Fatal("the state carries a token and must not be cached")
	}
}

func TestIdentityChangesNeedTheToken(t *testing.T) {
	r := newIdentityRig(t)
	st, _ := r.state()
	body := map[string]string{"kind": "preset", "value": "pixel-8"}
	for name, tok := range map[string]string{"none": "", "wrong": "deadbeefdeadbeefdeadbeefdeadbeef", "huge": strings.Repeat("a", 500)} {
		for _, route := range []string{"apply", "save", "delete", "export", "import"} {
			if rec := r.call("POST", "/api/v1/drm/identity/"+route, tok, body); rec.Code != http.StatusForbidden {
				t.Errorf("%s token on %s: %d", name, route, rec.Code)
			}
		}
	}
	if rec := r.call("POST", "/api/v1/drm/identity/apply", st.Token, body); rec.Code != 200 {
		t.Fatalf("the issued token must work: %d %s", rec.Code, rec.Body)
	}
}

func TestIdentityApplyPresetWipesTheOldIdentity(t *testing.T) {
	r := newIdentityRig(t)
	r.put("device-id", "aaaaaaaaaaaaaaaa\n")
	r.put("adi.pb", "x")
	r.put("MUSIC_TOKEN", "x")
	st, _ := r.state()
	rec := r.call("POST", "/api/v1/drm/identity/apply", st.Token, map[string]string{"kind": "preset", "value": "oneplus-11"})
	if rec.Code != 200 {
		t.Fatalf("%d %s", rec.Code, rec.Body)
	}
	var after identityState
	json.Unmarshal(rec.Body.Bytes(), &after)
	if after.Active.Profile != "oneplus-11" || after.Active.Registered {
		t.Fatalf("after apply: %+v", after.Active)
	}
	for _, n := range []string{"adi.pb", "device-id", "MUSIC_TOKEN"} {
		if _, err := os.Stat(filepath.Join(r.base, n)); err == nil {
			t.Errorf("%s survived", n)
		}
	}
}

func TestIdentityApplyIsRefusedWhileSignedIn(t *testing.T) {
	r := newIdentityRig(t)
	r.put("device-id", "aaaaaaaaaaaaaaaa\n")
	r.setAuth(drm.AuthSignedIn)
	st, _ := r.state()
	if !st.Locked || !strings.Contains(st.LockReason, "Sign out") {
		t.Fatalf("the state must say it is locked: %+v", st)
	}
	rec := r.call("POST", "/api/v1/drm/identity/apply", st.Token, map[string]string{"kind": "preset", "value": "pixel-8"})
	if rec.Code != http.StatusConflict {
		t.Fatalf("apply while signed in: %d %s", rec.Code, rec.Body)
	}
	if _, err := os.Stat(filepath.Join(r.base, "device-id")); err != nil {
		t.Fatal("a refused apply must not touch the identity")
	}
	// Saving is allowed while signed in (the copy is checked for consistency).
	if rec := r.call("POST", "/api/v1/drm/identity/save", st.Token, map[string]string{"label": "While signed in"}); rec.Code != 200 {
		t.Fatalf("save while signed in: %d %s", rec.Code, rec.Body)
	}
	r.setAuth(drm.AuthSignedOut)
	st, _ = r.state()
	if st.Locked {
		t.Fatal("signing out must unlock it")
	}
}

func TestIdentityApplyValidatesTheTarget(t *testing.T) {
	r := newIdentityRig(t)
	st, _ := r.state()
	bad := []any{
		map[string]string{"kind": "preset", "value": "Google Pixel 9"},
		map[string]string{"kind": "preset", "value": "../x"},
		map[string]string{"kind": "preset", "value": ""},
		map[string]string{"kind": "other", "value": "pixel-8"},
		map[string]string{"kind": "saved", "value": "0000000000000000"},
		map[string]string{"kind": "saved", "value": "../../etc"},
		map[string]any{"kind": "preset", "value": "pixel-8", "extra": 1},
		[]byte(`{"kind":"preset","value":"pixel-8"} {}`),
		[]byte(`not json`),
	}
	for i, b := range bad {
		if rec := r.call("POST", "/api/v1/drm/identity/apply", st.Token, b); rec.Code < 400 || rec.Code >= 500 {
			t.Errorf("case %d: %d %s", i, rec.Code, rec.Body)
		}
	}
	t.Setenv("ADAM_DEVICE_PROFILE", "pixel-8")
	if rec := r.call("POST", "/api/v1/drm/identity/apply", st.Token, map[string]string{"kind": "preset", "value": "xiaomi-13"}); rec.Code != http.StatusConflict {
		t.Fatalf("with the environment variable set: %d", rec.Code)
	}
}

func TestIdentitySaveApplyAndRestoreFlow(t *testing.T) {
	r := newIdentityRig(t)
	r.put("device-id", "aaaaaaaaaaaaaaaa\n")
	r.put("adi.pb", "records")
	r.put("device-profile", "pixel-8\n")
	st, _ := r.state()

	// Switching away with "save current as" keeps the old identity.
	rec := r.call("POST", "/api/v1/drm/identity/apply", st.Token, map[string]string{"kind": "preset", "value": "xiaomi-13", "saveCurrentAs": "Old Pixel"})
	if rec.Code != 200 {
		t.Fatalf("%d %s", rec.Code, rec.Body)
	}
	var after identityState
	json.Unmarshal(rec.Body.Bytes(), &after)
	if len(after.Saved) != 1 || after.Saved[0].Label != "Old Pixel" || after.Active.Profile != "xiaomi-13" {
		t.Fatalf("after switching with a save: %+v", after)
	}
	// And it can be restored with its records.
	rec = r.call("POST", "/api/v1/drm/identity/apply", st.Token, map[string]string{"kind": "saved", "value": after.Saved[0].ID})
	if rec.Code != 200 {
		t.Fatalf("restore: %d %s", rec.Code, rec.Body)
	}
	json.Unmarshal(rec.Body.Bytes(), &after)
	if after.Active.Profile != "pixel-8" || !after.Active.Registered || after.Active.SavedAs != after.Saved[0].ID {
		t.Fatalf("restored: %+v", after.Active)
	}
	if b, _ := os.ReadFile(filepath.Join(r.base, "adi.pb")); string(b) != "records" {
		t.Fatalf("the restored records: %q", b)
	}
	// Deleting needs a valid id and removes only that identity.
	if rec := r.call("POST", "/api/v1/drm/identity/delete", st.Token, map[string]string{"id": "../x"}); rec.Code != http.StatusNotFound {
		t.Fatalf("delete with a path: %d", rec.Code)
	}
	rec = r.call("POST", "/api/v1/drm/identity/delete", st.Token, map[string]string{"id": after.Saved[0].ID})
	if rec.Code != 200 {
		t.Fatalf("delete: %d %s", rec.Code, rec.Body)
	}
	json.Unmarshal(rec.Body.Bytes(), &after)
	if len(after.Saved) != 0 {
		t.Fatalf("still saved: %+v", after.Saved)
	}
}

func TestIdentitySaveRejectsBadLabels(t *testing.T) {
	r := newIdentityRig(t)
	r.put("device-id", "aaaaaaaaaaaaaaaa\n")
	st, _ := r.state()
	for _, label := range []string{"", "<script>", "a\u202eb", strings.Repeat("a", 41), "x/y"} {
		if rec := r.call("POST", "/api/v1/drm/identity/save", st.Token, map[string]string{"label": label}); rec.Code != http.StatusBadRequest {
			t.Errorf("label %q: %d", label, rec.Code)
		}
	}
}

func TestIdentityExportImportOverHTTP(t *testing.T) {
	r := newIdentityRig(t)
	r.put("device-id", "aaaaaaaaaaaaaaaa\n")
	r.put("adi.pb", "records")
	st, _ := r.state()
	pass := "a long enough passphrase"
	rec := r.call("POST", "/api/v1/drm/identity/export", st.Token, map[string]string{"source": "active", "label": "Mine", "passphrase": pass})
	if rec.Code != 200 || rec.Header().Get("Content-Type") != "application/zip" || !bytes.HasPrefix(rec.Body.Bytes(), []byte("PK")) {
		t.Fatalf("export: %d %s %q", rec.Code, rec.Header().Get("Content-Type"), rec.Body.Bytes()[:min(8, rec.Body.Len())])
	}
	data := rec.Body.Bytes()
	if rec := r.call("POST", "/api/v1/drm/identity/export", st.Token, map[string]string{"source": "active", "label": "Mine", "passphrase": "short"}); rec.Code != http.StatusBadRequest {
		t.Fatalf("a short passphrase: %d", rec.Code)
	}
	imp := func(pass string, data []byte) *httptest.ResponseRecorder {
		return r.call("POST", "/api/v1/drm/identity/import", st.Token, map[string]string{"passphrase": pass, "data": base64.StdEncoding.EncodeToString(data)})
	}
	if rec := imp("wrong passphrase!!", data); rec.Code != http.StatusBadRequest || !strings.Contains(rec.Body.String(), "not a valid identity export") {
		t.Fatalf("wrong passphrase: %d %s", rec.Code, rec.Body)
	}
	if rec := imp(pass, append([]byte("junk"), data...)); rec.Code != http.StatusBadRequest {
		t.Fatalf("junk in front: %d", rec.Code)
	}
	if rec := r.call("POST", "/api/v1/drm/identity/import", st.Token, map[string]string{"passphrase": pass, "data": "!!!not base64"}); rec.Code != http.StatusBadRequest {
		t.Fatalf("bad base64: %d", rec.Code)
	}
	if rec := imp(pass, bytes.Repeat([]byte("a"), drm.MaxBundleBytes+10)); rec.Code != http.StatusBadRequest {
		t.Fatalf("oversize: %d", rec.Code)
	}
	// The same active identity is not importable as a second copy once saved, but a clean import works.
	r2 := newIdentityRig(t)
	st2, _ := r2.state()
	rec = r2.call("POST", "/api/v1/drm/identity/import", st2.Token, map[string]string{"passphrase": pass, "data": base64.StdEncoding.EncodeToString(data)})
	if rec.Code != 200 {
		t.Fatalf("import: %d %s", rec.Code, rec.Body)
	}
	var after identityState
	json.Unmarshal(rec.Body.Bytes(), &after)
	if len(after.Saved) != 1 || after.Saved[0].Label != "Mine" {
		t.Fatalf("after import: %+v", after.Saved)
	}
	if _, err := os.Stat(filepath.Join(r2.base, "device-id")); err == nil {
		t.Fatal("an import must not write the active identity")
	}
	for i := 0; i < 5; i++ {
		r2.call("POST", "/api/v1/drm/identity/import", st2.Token, map[string]string{"passphrase": "wrong passphrase!!", "data": base64.StdEncoding.EncodeToString(data)})
	}
	if rec := r2.call("POST", "/api/v1/drm/identity/import", st2.Token, map[string]string{"passphrase": pass, "data": base64.StdEncoding.EncodeToString(data)}); rec.Code != http.StatusTooManyRequests {
		t.Fatalf("repeated failures must be throttled: %d", rec.Code)
	}
}

func TestIdentityRoutesAnswer503WithoutDRM(t *testing.T) {
	s := &APIServer{}
	mux := http.NewServeMux()
	s.registerIdentityRoutes(newRouteTable(mux))
	for _, c := range []struct{ m, p string }{{"GET", "/api/v1/drm/identity"}, {"POST", "/api/v1/drm/identity/apply"}} {
		rec := httptest.NewRecorder()
		mux.ServeHTTP(rec, httptest.NewRequest(c.m, c.p, strings.NewReader("{}")))
		if rec.Code != http.StatusServiceUnavailable {
			t.Errorf("%s %s: %d", c.m, c.p, rec.Code)
		}
	}
}

func TestIdentityTokenRotatesButTheLastOneStillWorks(t *testing.T) {
	var a identityAPI
	first := a.token()
	if first == "" || !a.valid(first) || a.valid("") || a.valid("x") {
		t.Fatal("token basics")
	}
	a.mu.Lock()
	a.issued = time.Now().Add(-2 * identityTokenTTL)
	a.mu.Unlock()
	second := a.token()
	if second == first || !a.valid(second) || !a.valid(first) {
		t.Fatal("the new token is valid and the previous one still works for one more period")
	}
	a.mu.Lock()
	a.issued = time.Now().Add(-2 * identityTokenTTL)
	a.mu.Unlock()
	a.token()
	if a.valid(first) {
		t.Fatal("a token two rotations old must be refused")
	}
}

// Nobody asking for a new token must not leave the old one valid forever.
func TestIdentityTokenLapsesWithoutARenewal(t *testing.T) {
	var a identityAPI
	tok := a.token()
	a.mu.Lock()
	a.issued = time.Now().Add(-2*identityTokenTTL - time.Second)
	a.mu.Unlock()
	if a.valid(tok) {
		t.Fatal("a token two periods past its issue must be refused even if no new one was requested")
	}
	if a.valid("") {
		t.Fatal("empty token")
	}
}

func TestIdentityFailuresNeverEchoInternalDetail(t *testing.T) {
	r := newIdentityRig(t)
	st, _ := r.state()
	// Make the identities folder unusable so Save fails inside the store with a filesystem error.
	root := filepath.Join(filepath.Dir(r.base), "identities")
	if err := os.WriteFile(root, []byte("a file where a folder should be"), 0o600); err != nil {
		t.Fatal(err)
	}
	r.put("device-id", "aaaaaaaaaaaaaaaa\n")
	rec := r.call("POST", "/api/v1/drm/identity/save", st.Token, map[string]string{"label": "X"})
	if rec.Code != http.StatusInternalServerError || strings.Contains(rec.Body.String(), root) || strings.Contains(rec.Body.String(), "/tmp") {
		t.Fatalf("an internal failure must not reveal paths: %d %q", rec.Code, rec.Body)
	}
}

// The page calls these routes with fetch from music.apple.com, so the preflight must allow the token header or
// the browser blocks every change before it is sent.
func TestPreflightAllowsTheIdentityTokenHeader(t *testing.T) {
	rec := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodOptions, "/api/v1/drm/identity/apply", nil)
	req.Header.Set("Origin", "https://music.apple.com")
	req.Header.Set("Access-Control-Request-Method", "POST")
	req.Header.Set("Access-Control-Request-Headers", "content-type, x-adam-identity-token")
	setCORSHeaders(rec, req)
	allowed := rec.Header().Get("Access-Control-Allow-Headers")
	if !strings.Contains(allowed, identityTokenHeader) {
		t.Fatalf("Access-Control-Allow-Headers = %q, must include %s", allowed, identityTokenHeader)
	}
}
