package diskcache

import (
	"io"
	"os"
	"path/filepath"
	"sync"
	"testing"
	"time"
)

func put(t *testing.T, c *Cache, id, q string, data []byte) {
	t.Helper()
	pw, err := c.BeginPut(id, q)
	if err != nil || pw == nil {
		t.Fatalf("BeginPut(%s,%s): %v, %v", id, q, pw, err)
	}
	if _, err := pw.Write(data); err != nil {
		t.Fatal(err)
	}
	if err := pw.Commit(); err != nil {
		t.Fatal(err)
	}
}

func exists(c *Cache, id, q string) bool {
	_, err := os.Stat(filepath.Join(c.dir, c.filename(id, q)))
	return err == nil
}

// eventually polls for a condition: Commit starts an eviction pass in the background, and a pass that is
// already running absorbs a second Evict call, so the effect of an explicit Evict can land a moment later.
func eventually(t *testing.T, msg string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(5 * time.Millisecond)
	}
	t.Fatal(msg)
}

func age(t *testing.T, c *Cache, id, q string, by time.Duration) {
	t.Helper()
	p := filepath.Join(c.dir, c.filename(id, q))
	old := time.Now().Add(-by)
	if err := os.Chtimes(p, old, old); err != nil {
		t.Fatal(err)
	}
}

func TestSetConfigAndLimits(t *testing.T) {
	c, _ := New(t.TempDir())
	if l, d := c.Limits(); l != 0 || d != 0 {
		t.Fatalf("defaults = %d, %d", l, d)
	}
	c.SetConfig(2, 7)
	if l, d := c.Limits(); l != 2*1024*1024 || d != 7 {
		t.Fatalf("limits = %d, %d", l, d)
	}
}

func TestStatsRemoveAndClear(t *testing.T) {
	c, _ := New(t.TempDir())
	put(t, c, "a", "q", make([]byte, 100))
	put(t, c, "b", "q", make([]byte, 50))
	pw, _ := c.BeginPut("c", "q") // an unfinished write is a .tmp and must not be counted
	defer pw.Discard()
	if n, count := c.Stats(); n != 150 || count != 2 {
		t.Fatalf("Stats = %d bytes, %d files", n, count)
	}
	c.Remove("a", "q")
	c.Remove("missing", "q") // no-op
	if n, count := c.Stats(); n != 50 || count != 1 {
		t.Fatalf("after Remove: %d, %d", n, count)
	}
	if err := c.Clear(); err != nil {
		t.Fatal(err)
	}
	if n, count := c.Stats(); n != 0 || count != 0 {
		t.Fatalf("after Clear: %d, %d", n, count)
	}
	if _, err := os.Stat(pw.File.Name()); err != nil {
		t.Fatalf("Clear must leave in-flight temp files alone: %v", err)
	}
}

func TestClearOnMissingDirErrors(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "gone")
	c, _ := New(dir)
	os.RemoveAll(dir)
	if err := c.Clear(); err == nil {
		t.Fatal("Clear of a vanished directory must report the error")
	}
}

func TestDiscardRemovesTempAndFreesKey(t *testing.T) {
	c, _ := New(t.TempDir())
	pw, _ := c.BeginPut("a", "q")
	if again, err := c.BeginPut("a", "q"); err != nil || again != nil {
		t.Fatalf("a second put for the same key must be refused, got %v %v", again, err)
	}
	name := pw.File.Name()
	pw.Discard()
	if _, err := os.Stat(name); !os.IsNotExist(err) {
		t.Fatalf("temp file survived Discard: %v", err)
	}
	pw.Discard() // idempotent
	if next, err := c.BeginPut("a", "q"); err != nil || next == nil {
		t.Fatalf("the key must be free after Discard: %v %v", next, err)
	} else {
		next.Discard()
	}
}

func TestDiscardAfterCommitKeepsTheEntry(t *testing.T) {
	c, _ := New(t.TempDir())
	pw, _ := c.BeginPut("a", "q")
	pw.Write([]byte("data"))
	if err := pw.Commit(); err != nil {
		t.Fatal(err)
	}
	pw.Discard()
	if _, ok := c.Path("a", "q"); !ok {
		t.Fatal("Discard after Commit must not delete the committed entry")
	}
}

func TestEvictExpiredHonoursTTL(t *testing.T) {
	c, _ := New(t.TempDir())
	put(t, c, "old", "q", []byte("x"))
	put(t, c, "new", "q", []byte("x"))
	age(t, c, "old", "q", 10*24*time.Hour)

	c.EvictExpired() // ttl 0 = never expire
	if !exists(c, "old", "q") {
		t.Fatal("no TTL configured: nothing may be expired")
	}
	c.SetConfig(0, 3)
	c.EvictExpired()
	if exists(c, "old", "q") {
		t.Fatal("an entry past the TTL must be removed")
	}
	if !exists(c, "new", "q") {
		t.Fatal("a fresh entry must survive")
	}
}

func TestExpiredEntryIsAMissForGetAndPath(t *testing.T) {
	c, _ := New(t.TempDir())
	c.SetConfig(0, 1)
	put(t, c, "a", "q", []byte("x"))
	age(t, c, "a", "q", 48*time.Hour)
	if f, ok := c.Get("a", "q"); ok {
		f.Close()
		t.Fatal("Get must treat an expired entry as a miss")
	}
	put(t, c, "b", "q", []byte("x"))
	age(t, c, "b", "q", 48*time.Hour)
	if _, ok := c.Path("b", "q"); ok {
		t.Fatal("Path must treat an expired entry as a miss")
	}
}

func TestEvictRemovesOldestFirstUntilUnderLimit(t *testing.T) {
	c, _ := New(t.TempDir())
	mb := make([]byte, 1024*1024)
	put(t, c, "oldest", "q", mb)
	put(t, c, "middle", "q", mb)
	put(t, c, "newest", "q", mb)
	age(t, c, "oldest", "q", 3*time.Hour)
	age(t, c, "middle", "q", 2*time.Hour)
	age(t, c, "newest", "q", time.Hour)
	c.SetConfig(2, 0)
	c.Evict()
	eventually(t, "the oldest entry must go first", func() bool { return !exists(c, "oldest", "q") })
	if !exists(c, "middle", "q") {
		t.Fatal("the middle entry must stay once under the limit")
	}
	if !exists(c, "newest", "q") {
		t.Fatal("the newest entry must stay")
	}
}

func TestEvictWithoutLimitIsNoOp(t *testing.T) {
	c, _ := New(t.TempDir())
	put(t, c, "a", "q", make([]byte, 1024))
	c.Evict()
	time.Sleep(20 * time.Millisecond) // let the pass Commit started finish
	if _, count := c.Stats(); count != 1 {
		t.Fatalf("no limit set: nothing may be evicted, %d left", count)
	}
}

func TestGetDuringConcurrentEvictionNeverReturnsHalfAFile(t *testing.T) {
	c, _ := New(t.TempDir())
	c.SetConfig(1, 0)
	payload := make([]byte, 600*1024)
	for i := range payload {
		payload[i] = byte(i)
	}
	var wg sync.WaitGroup
	stop := make(chan struct{})
	for g := 0; g < 4; g++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for {
				select {
				case <-stop:
					return
				default:
				}
				for _, id := range []string{"a", "b", "c"} {
					f, ok := c.Get(id, "q")
					if !ok {
						continue
					}
					b, err := io.ReadAll(f)
					f.Close()
					if err == nil && len(b) != 0 && len(b) != len(payload) {
						t.Errorf("read %d bytes of a %d byte entry", len(b), len(payload))
						return
					}
				}
			}
		}()
	}
	for i := 0; i < 30; i++ {
		id := []string{"a", "b", "c"}[i%3]
		pw, err := c.BeginPut(id, "q")
		if err != nil || pw == nil {
			continue
		}
		pw.Write(payload)
		pw.Commit()
		c.Evict()
	}
	close(stop)
	wg.Wait()
}

func TestStreamingWrittenAndReaderSizeAndSeek(t *testing.T) {
	c, _ := New(t.TempDir())
	sw, err := c.BeginStreamingPut("a", "q")
	if err != nil || sw == nil {
		t.Fatal(err)
	}
	r := sw.NewReader()
	defer r.Close()
	if sw.Written() != 0 || r.Size() != -1 {
		t.Fatalf("fresh writer: written=%d size=%d", sw.Written(), r.Size())
	}
	sw.Write([]byte("hello world"))
	if sw.Written() != 11 {
		t.Fatalf("Written = %d", sw.Written())
	}
	if pos, err := r.Seek(6, io.SeekStart); err != nil || pos != 6 {
		t.Fatalf("SeekStart: %d %v", pos, err)
	}
	if pos, err := r.Seek(2, io.SeekCurrent); err != nil || pos != 8 {
		t.Fatalf("SeekCurrent: %d %v", pos, err)
	}
	if _, err := r.Seek(0, io.SeekEnd); err == nil {
		t.Fatal("SeekEnd must be refused while the length is unknown")
	}
	if _, err := r.Seek(-1, io.SeekStart); err == nil {
		t.Fatal("a negative offset must be refused")
	}
	if err := sw.Commit(); err != nil {
		t.Fatal(err)
	}
	if r.Size() != 11 {
		t.Fatalf("Size after commit = %d", r.Size())
	}
}

func TestCommitRenameFailureCleansUp(t *testing.T) {
	dir := t.TempDir()
	if err := commitRename(filepath.Join(dir, "missing.tmp"), filepath.Join(dir, "final")); err == nil {
		t.Fatal("renaming a missing file must fail")
	}
	tmp := filepath.Join(dir, "x.tmp")
	os.WriteFile(tmp, []byte("a"), 0o600)
	final := filepath.Join(dir, "final")
	if err := commitRename(tmp, final); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(final); err != nil {
		t.Fatal(err)
	}
}
