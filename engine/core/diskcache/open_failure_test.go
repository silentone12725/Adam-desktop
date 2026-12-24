package diskcache

import (
	"os"
	"path/filepath"
	"testing"
)

// Filesystem failures surface as errors or misses, and a failed write leaves the key free for the next attempt.
func TestUnusableDirectoryAndEntries(t *testing.T) {
	file := filepath.Join(t.TempDir(), "f")
	if err := os.WriteFile(file, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := New(filepath.Join(file, "sub")); err == nil {
		t.Error("a cache under a file was created")
	}

	dir := t.TempDir()
	c, err := New(dir)
	if err != nil {
		t.Fatal(err)
	}
	if _, ok := c.Path("none", "aac"); ok {
		t.Error("missing entry has a path")
	}
	if _, err := c.NewFromCommitted("none", "aac"); err == nil {
		t.Error("missing entry was opened")
	}

	// a directory squatting on the temp name makes the open fail, twice: the in-flight mark is released
	tmp := filepath.Join(dir, c.filename("a", "aac")+".tmp")
	if err := os.MkdirAll(tmp, 0o700); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		if pw, err := c.BeginPut("a", "aac"); err == nil || pw != nil {
			t.Errorf("BeginPut = %v %v", pw, err)
		}
		if sw, err := c.BeginStreamingPut("a", "aac"); err == nil || sw != nil {
			t.Errorf("BeginStreamingPut = %v %v", sw, err)
		}
	}

	// a directory squatting on the final name makes the commit fail and removes the temp file
	final := filepath.Join(dir, c.filename("b", "aac"))
	if err := os.MkdirAll(filepath.Join(final, "x"), 0o700); err != nil {
		t.Fatal(err)
	}
	pw, err := c.BeginPut("b", "aac")
	if err != nil || pw == nil {
		t.Fatal(pw, err)
	}
	pw.WriteString("data")
	if err := pw.Commit(); err == nil {
		t.Error("committed over a directory")
	}
	if _, err := os.Stat(final + ".tmp"); !os.IsNotExist(err) {
		t.Errorf("temp file left: %v", err)
	}
	if again, err := c.BeginPut("b", "aac"); err != nil || again == nil {
		t.Errorf("key still marked in flight: %v %v", again, err)
	} else {
		again.Discard()
	}
}
