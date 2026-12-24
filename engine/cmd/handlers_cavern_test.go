package main

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"

	"engine/core/cavern"
	"engine/internal/appdir"
)

type nopSource struct{}

func (nopSource) Stream(context.Context, io.Writer) error { return nil }

// The renderer describes exactly what it wraps the track in.
func TestSpatialRendererModes(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("Cavern is Linux only")
	}
	dir := t.TempDir()
	for _, n := range []string{"ffmpeg", "CavernPipeServer"} {
		os.WriteFile(filepath.Join(dir, n), []byte("#!/bin/sh\n"), 0o755)
	}
	os.Remove(filepath.Join(appdir.Config(), "spatial.json"))
	var r spatialRenderer

	t.Setenv("PATH", t.TempDir())
	t.Setenv("ADAM_CAVERN", "")
	if _, err := os.Stat(cavern.Binary()); err != nil {
		if k, ok := r.Kind(); ok {
			t.Errorf("no renderer, yet %+v", k)
		}
	}
	t.Setenv("PATH", dir)
	k, ok := r.Kind()
	if !ok || (k.Lossy && (k.Channels != 2 || k.Label != "binaural")) || (!k.Lossy && k.Channels < 2) {
		t.Fatalf("kind = %+v %v", k, ok)
	}
	if r.Wrap(k, nopSource{}) == nil {
		t.Error("no source")
	}
	for _, l := range cavern.Layouts {
		k.Label, k.Lossy = l.Label(), false
		if _, is := r.Wrap(k, nopSource{}).(*cavern.CavernSource); !is {
			t.Errorf("%s: not rendered by Cavern", l)
		}
	}
	k.Label = "unknown"
	if _, is := r.Wrap(k, nopSource{}).(*cavern.CavernSource); !is {
		t.Error("unknown label not rendered")
	}
	k.Lossy = true
	if _, is := r.Wrap(k, nopSource{}).(*cavern.CavernSource); is {
		t.Error("lossy mode used Cavern")
	}
}

// Status and install use fake tools only: the install fails at its first download step.
func TestCavernStatusAndInstall(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("shell scripts")
	}
	dir := t.TempDir()
	os.WriteFile(filepath.Join(dir, "git"), []byte("#!/bin/sh\n[ \"$1\" = --version ] && { echo git 1; exit 0; }\n/bin/sleep 1\nexit 1\n"), 0o755)
	os.WriteFile(filepath.Join(dir, "dotnet"), []byte("#!/bin/sh\necho 8.0.1\n"), 0o755)
	t.Setenv("PATH", dir)
	prev := cavernInstaller
	cavernInstaller = cavern.NewInstaller()
	t.Cleanup(func() { cavernInstaller = prev })
	s := &APIServer{}
	rec := httptest.NewRecorder()
	s.handleCavernGet(rec, loopbackReq("GET", "/api/v1/cavern", ""))
	if rec.Code != 200 || !strings.Contains(rec.Body.String(), "8.0.1") || !strings.Contains(rec.Body.String(), cavern.CavernCommit) {
		t.Fatalf("status: %d %s", rec.Code, rec.Body)
	}
	first := httptest.NewRecorder()
	s.handleCavernInstall(first, loopbackReq("POST", "/api/v1/cavern/install", ""))
	second := httptest.NewRecorder()
	s.handleCavernInstall(second, loopbackReq("POST", "/api/v1/cavern/install", ""))
	if first.Code != http.StatusAccepted || second.Code != http.StatusConflict {
		t.Errorf("install: %d then %d", first.Code, second.Code)
	}
	deadline := time.Now().Add(20 * time.Second)
	for cavernInstaller.Status().Phase == cavern.PhaseRunning && time.Now().Before(deadline) {
		time.Sleep(20 * time.Millisecond)
	}
	if cavernInstaller.Status().Phase == cavern.PhaseRunning {
		t.Fatal("install never ended")
	}
}

// A store that cannot be written or read is a 500 that does not leak paths.
func TestEQStoreFailuresAreServerErrors(t *testing.T) {
	wipeEQState(t)
	s := &APIServer{}
	manual := filepath.Join(appdir.Config(), "eq.json")
	if err := os.MkdirAll(filepath.Join(manual, "x"), 0o700); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(manual) })
	for name, c := range map[string]struct {
		h            http.HandlerFunc
		method, body string
	}{
		"put":     {s.handleEQPut, "PUT", `{"bands":[]}`},
		"get":     {s.handleEQGet, "GET", ""},
		"restore": {s.handleEQBackupPut, "PUT", `{"manual":{}}`},
	} {
		rec := httptest.NewRecorder()
		c.h(rec, loopbackReq(c.method, "/api/v1/eq", c.body))
		if rec.Code != http.StatusInternalServerError || strings.Contains(rec.Body.String(), appdir.Config()) {
			t.Errorf("%s: %d %s", name, rec.Code, rec.Body)
		}
	}
	// the backup still works, with an empty manual EQ
	rec := httptest.NewRecorder()
	s.handleEQBackupGet(rec, loopbackReq("GET", "/api/v1/eq/backup", ""))
	if rec.Code != 200 || !strings.Contains(rec.Body.String(), `"bands":[]`) {
		t.Errorf("backup: %d %s", rec.Code, rec.Body)
	}
}

func TestVLCLoadRefusalsAndExactEQFallback(t *testing.T) {
	wipeEQState(t)
	s, id := newVLCServer(t, nil)
	commitBytes(t, s, "song-1", "aac", []byte("not audio at all"))
	if rec := serveAPI(s, "PUT", "/api/v1/eq", `{"bands":[{"type":"PK","freq":1000,"gain":3,"q":1,"enabled":true}]}`); rec.Code != 200 {
		t.Fatalf("eq: %d %s", rec.Code, rec.Body)
	}
	// FFmpeg cannot read the file: the plain source is used
	if rec := serveAPI(s, "POST", "/api/v1/vlc/load", `{"sessionId":"`+id+`"}`); rec.Code != 200 {
		t.Errorf("load: %d %s", rec.Code, rec.Body)
	}
	if s.vlcExact.Load() != nil {
		t.Error("exact EQ on an unreadable file")
	}
	// an abandoned request replaces nothing
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	mux := http.NewServeMux()
	registerAllRoutes(s, mux)
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, loopbackReq("POST", "/api/v1/vlc/load", `{"sessionId":"`+id+`"}`).WithContext(ctx))
	if rec.Body.Len() != 0 {
		t.Errorf("abandoned load answered %d %s", rec.Code, rec.Body)
	}
}
