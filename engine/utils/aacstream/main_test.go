package aacstream

import (
	"os"
	"path/filepath"
	"testing"
)

// The segment caches live under the user's cache directory; no test may read or write the real one. appdir
// resolves its directories once per process, so they are redirected before any test runs.
func TestMain(m *testing.M) {
	root, err := os.MkdirTemp("", "aacstream-test-")
	if err != nil {
		panic(err)
	}
	os.Setenv("XDG_CACHE_HOME", filepath.Join(root, "cache"))
	os.Setenv("XDG_CONFIG_HOME", filepath.Join(root, "config"))
	code := m.Run()
	os.RemoveAll(root)
	os.Exit(code)
}
