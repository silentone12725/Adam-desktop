package main

import (
	"context"
	"net/http"
	"os"
	"testing"

	"engine/core/diskcache"
)

// A cache directory that cannot be written is a 500, not a hung segment request.
func TestVsegRoutesReportAnUnusableCache(t *testing.T) {
	s, sess := newVsegServer(t, videoProvider{src: seekableVideo{}, codec: "avc1"})
	id := sess.ID
	dir := t.TempDir()
	dc, err := diskcache.New(dir)
	if err != nil {
		t.Fatal(err)
	}
	s.diskCache = dc
	if err := os.RemoveAll(dir); err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{"/init", "/seg/0"} {
		rec := serveAPI(s, "GET", "/api/v1/playback/"+id+"/vseg"+path, "")
		if rec.Code != http.StatusInternalServerError {
			t.Errorf("%s: %d %s", path, rec.Code, rec.Body)
		}
	}
}

// With a session lock held, a second server on the same session directory refuses to start.
func TestStartLocksTheSession(t *testing.T) {
	t.Setenv("ADAM_AUTOEQ_WARM", "1")
	dir := t.TempDir()
	mk := func() *APIServer {
		s := newLifecycleServer(t, freePort(t))
		s.drmReady, s.sessionDir = true, dir
		s.session = serverWithMUT(t).session
		return s
	}
	first := mk()
	if first.session.HasSession() {
		t.Fatal("fixture has a session: Start would need a DRM manager")
	}
	if err := first.Start(); err != nil {
		t.Fatal(err)
	}
	second := mk()
	if err := second.Start(); err == nil {
		second.Stop()
		t.Error("two servers own one session")
	}
	second.shutdownStop()
	first.Stop()
	if first.sessionLock != nil || first.shutdownCtx.Err() != context.Canceled {
		t.Error("stop kept the lock or the context")
	}
	third := mk()
	if err := third.Start(); err != nil {
		t.Fatalf("the lock was not released: %v", err)
	}
	third.Stop()
}
