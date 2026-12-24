package main

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"engine/core/drm"
)

// serverWithMUT is a server whose DRM session directory holds a (made-up) media user token.
func serverWithMUT(t *testing.T) *APIServer {
	t.Helper()
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "MUSIC_TOKEN"), []byte(strings.Repeat("m", 60)), 0o600); err != nil {
		t.Fatal(err)
	}
	s := &APIServer{session: drm.NewSessionManager(dir)}
	if s.mediaUserToken() == "" {
		t.Fatal("the session token was not read")
	}
	return s
}
