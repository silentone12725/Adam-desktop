package appdir

import (
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

// Without XDG variables or a home directory the profile must still be a private, absolute directory.
func TestRootFallbacks(t *testing.T) {
	if runtime.GOOS != "linux" {
		t.Skip("XDG rules")
	}
	home := t.TempDir()
	t.Setenv("HOME", home)
	// relative XDG values are refused by the standard library; the home directory is used instead
	t.Setenv("XDG_CONFIG_HOME", "rel")
	t.Setenv("XDG_CACHE_HOME", "rel")
	if root(false) != filepath.Join(home, ".config") || root(true) != filepath.Join(home, ".cache") {
		t.Errorf("roots = %s %s", root(false), root(true))
	}
	t.Setenv("HOME", "")
	t.Setenv("XDG_CONFIG_HOME", "")
	if got := root(false); !filepath.IsAbs(got) || strings.HasPrefix(got, home) {
		t.Errorf("no home: %q", got)
	}
}

func TestMergeLeavesWhatItCannotMove(t *testing.T) {
	dir := t.TempDir()
	src, blocker := filepath.Join(dir, "old"), filepath.Join(dir, "file")
	write(t, filepath.Join(src, "a"), "1")
	write(t, blocker, "x")
	merge(src, filepath.Join(blocker, "new"))
	if read(t, filepath.Join(src, "a")) != "1" {
		t.Error("data lost when the destination cannot be created")
	}
	merge(filepath.Join(dir, "absent"), filepath.Join(dir, "x"))
	if _, err := os.Stat(filepath.Join(dir, "x")); err == nil {
		t.Error("merging nothing created a directory")
	}
	MoveInto(filepath.Join(dir, "absent"), filepath.Join(dir, "y"))
	MoveInto(src, blocker) // the new path exists: nothing moves
	if read(t, filepath.Join(src, "a")) != "1" {
		t.Error("moved over an existing path")
	}
}
