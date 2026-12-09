package aacstream

import (
	"bytes"
	"context"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

func newDiskCache(t *testing.T, max int64) *SegmentCache {
	t.Helper()
	c := newSegmentCache(max)
	c.dir = t.TempDir()
	return c
}

func TestSegmentCacheRoundTripAndCounters(t *testing.T) {
	c := newDiskCache(t, 1<<20)
	if _, ok := c.Get("https://cdn/a"); ok {
		t.Fatal("an empty cache has nothing")
	}
	c.Put("https://cdn/a", []byte("segment-a"))
	got, ok := c.Get("https://cdn/a")
	if !ok || string(got) != "segment-a" {
		t.Fatalf("got %q, %v", got, ok)
	}
	if c.Hits != 1 || c.Misses != 1 {
		t.Errorf("hits=%d misses=%d, want 1/1", c.Hits, c.Misses)
	}
	c.Put("https://cdn/empty", nil)
	if _, ok := c.Get("https://cdn/empty"); ok {
		t.Error("an empty segment is never stored")
	}
	c.Put("https://cdn/a", []byte("replaced!!"))
	if got, _ := c.Get("https://cdn/a"); string(got) != "replaced!!" || c.totalSz != int64(len("replaced!!")) {
		t.Errorf("an update must replace the bytes and the accounting: %q total=%d", got, c.totalSz)
	}
}

func TestSegmentCacheDisabledAtZero(t *testing.T) {
	c := newDiskCache(t, 0)
	c.Put("u", []byte("x"))
	if _, ok := c.Get("u"); ok {
		t.Error("a zero-size cache stores nothing")
	}
	c.WarmFromDisk() // must be a no-op
	if len(c.entries) != 0 {
		t.Error("a disabled cache indexes nothing")
	}
}

func TestSegmentCacheDetectsCorruption(t *testing.T) {
	c := newDiskCache(t, 1<<20)
	c.Put("u", []byte("original bytes"))
	path := c.cachePath(cacheKey("u"))

	raw, _ := os.ReadFile(path)
	raw[len(raw)-1] ^= 0xFF
	os.WriteFile(path, raw, 0o600)
	if _, ok := c.Get("u"); ok {
		t.Error("a flipped byte must be a miss")
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Error("the corrupt file must be deleted")
	}
	if c.totalSz != 0 || len(c.entries) != 0 {
		t.Errorf("the index must forget it: total=%d entries=%d", c.totalSz, len(c.entries))
	}

	os.MkdirAll(filepath.Dir(path), 0o700)
	os.WriteFile(path, []byte("short"), 0o600)
	if _, ok := c.Get("u"); ok {
		t.Error("a file shorter than the hash prefix must be a miss")
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Error("the truncated file must be deleted")
	}
}

func TestSegmentCacheEvictsLeastRecentlyUsed(t *testing.T) {
	c := newDiskCache(t, 250)
	blob := bytes.Repeat([]byte("x"), 100)
	c.Put("old", blob)
	c.Put("mid", blob)
	if _, ok := c.Get("old"); !ok { // touch it: "mid" is now the least recently used
		t.Fatal("setup")
	}
	c.Put("new", blob) // 300 bytes > 250: one entry must go
	if _, ok := c.Get("mid"); ok {
		t.Error("the least recently used entry must be evicted")
	}
	for _, k := range []string{"old", "new"} {
		if _, ok := c.Get(k); !ok {
			t.Errorf("%q must survive", k)
		}
	}
	if c.totalSz != 200 {
		t.Errorf("total = %d, want 200", c.totalSz)
	}
	if _, err := os.Stat(c.cachePath(cacheKey("mid"))); !os.IsNotExist(err) {
		t.Error("the evicted entry's file must be deleted")
	}
}

func TestSegmentCacheWarmFromDisk(t *testing.T) {
	dir := t.TempDir()
	first := newSegmentCache(1 << 20)
	first.dir = dir
	first.Put("a", []byte("aaaa"))
	first.Put("b", []byte("bbbbbb"))
	stale := filepath.Join(dir, "ab", "leftover.tmp")
	os.MkdirAll(filepath.Dir(stale), 0o700)
	os.WriteFile(stale, []byte("junk"), 0o600)
	old := time.Now().Add(-2 * time.Hour)
	os.Chtimes(stale, old, old)
	fresh := filepath.Join(dir, "ab", "inprogress.tmp")
	os.WriteFile(fresh, []byte("junk"), 0o600)

	second := newSegmentCache(1 << 20)
	second.dir = dir
	second.WarmFromDisk()
	if second.totalSz != 10 || len(second.entries) != 2 {
		t.Errorf("a restart must re-index what is on disk: total=%d entries=%d", second.totalSz, len(second.entries))
	}
	if _, err := os.Stat(stale); !os.IsNotExist(err) {
		t.Error("a temp file older than an hour is a crash leftover and must be removed")
	}
	if _, err := os.Stat(fresh); err != nil {
		t.Error("a recent temp file may belong to a write in progress and must be kept")
	}
	if got, ok := second.Get("b"); !ok || string(got) != "bbbbbb" {
		t.Errorf("warmed entries must be readable: %q %v", got, ok)
	}
	second.WarmFromDisk() // running again must not double count
	if second.totalSz != 10 || len(second.entries) != 2 {
		t.Errorf("a second warm double counted: total=%d entries=%d", second.totalSz, len(second.entries))
	}
}

func TestGlobalCachesAndClear(t *testing.T) {
	old := MVCacheMaxBytes()
	SetMVCacheMaxBytes(1 << 20)
	t.Cleanup(func() { SetMVCacheMaxBytes(old) })

	PutCachedSegment("https://cdn/global-a", []byte("audio"))
	PutCachedMVSegment("https://cdn/global-v", []byte("video-bytes"))
	if got, ok := GetCachedSegment("https://cdn/global-a"); !ok || string(got) != "audio" {
		t.Errorf("audio cache: %q %v", got, ok)
	}
	if got, ok := GetCachedMVSegment("https://cdn/global-v"); !ok || string(got) != "video-bytes" {
		t.Errorf("mv cache: %q %v", got, ok)
	}
	if MVCacheTotalBytes() < int64(len("video-bytes")) {
		t.Errorf("MVCacheTotalBytes = %d", MVCacheTotalBytes())
	}
	WarmCache()
	time.Sleep(50 * time.Millisecond) // WarmCache indexes in the background

	if err := ClearSegmentCache(); err != nil {
		t.Fatal(err)
	}
	if _, ok := GetCachedSegment("https://cdn/global-a"); ok {
		t.Error("ClearSegmentCache must drop audio segments")
	}
	if _, ok := GetCachedMVSegment("https://cdn/global-v"); !ok {
		t.Error("ClearSegmentCache must leave the MV cache alone")
	}
	if err := ClearMVCache(); err != nil {
		t.Fatal(err)
	}
	if _, ok := GetCachedMVSegment("https://cdn/global-v"); ok {
		t.Error("ClearMVCache must drop MV segments")
	}
	if MVCacheTotalBytes() != 0 {
		t.Errorf("after clearing, usage = %d", MVCacheTotalBytes())
	}
}

func TestMVDecCacheCountsAndClears(t *testing.T) {
	dir := mvDecDirPath()
	if err := os.WriteFile(filepath.Join(dir, "track.enc"), []byte("12345"), 0o600); err != nil {
		t.Fatal(err)
	}
	mvDecTotalSz.Store(5)
	if MVDecTotalBytes() != 5 {
		t.Errorf("total = %d", MVDecTotalBytes())
	}
	if err := ClearMVDecCache(); err != nil {
		t.Fatal(err)
	}
	if MVDecTotalBytes() != 0 {
		t.Errorf("total after clear = %d", MVDecTotalBytes())
	}
	if _, err := os.Stat(filepath.Join(dir, "track.enc")); !os.IsNotExist(err) {
		t.Error("the file must be gone")
	}
	if fi, err := os.Stat(dir); err != nil || !fi.IsDir() {
		t.Error("the directory must be recreated for later writers")
	}
}

func TestDownloadSegmentsParallelKeepsPlaylistOrder(t *testing.T) {
	var inFlight, peak atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		n := inFlight.Add(1)
		for {
			p := peak.Load()
			if n <= p || peak.CompareAndSwap(p, n) {
				break
			}
		}
		defer inFlight.Add(-1)
		if r.URL.Path == "/seg0" {
			time.Sleep(60 * time.Millisecond) // the first segment arrives last
		}
		fmt.Fprint(w, "body-of-", strings.TrimPrefix(r.URL.Path, "/"))
	}))
	defer srv.Close()
	urls := []string{srv.URL + "/par-seg0", srv.URL + "/par-seg1", srv.URL + "/par-seg2", srv.URL + "/par-seg3"}
	var out bytes.Buffer
	if err := DownloadSegmentsParallel(context.Background(), urls, &out, 2); err != nil {
		t.Fatal(err)
	}
	if want := "body-of-par-seg0body-of-par-seg1body-of-par-seg2body-of-par-seg3"; out.String() != want {
		t.Errorf("out = %q", out.String())
	}
	if peak.Load() > 2 {
		t.Errorf("concurrency limit exceeded: %d in flight", peak.Load())
	}
	// A second run is served from the segment cache with no requests at all.
	before := peak.Load()
	var again bytes.Buffer
	if err := DownloadSegmentsParallel(context.Background(), urls, &again, 2); err != nil || again.String() != out.String() || peak.Load() != before {
		t.Errorf("cached run: err=%v same=%v", err, again.String() == out.String())
	}
}

func TestDownloadSegmentsParallelEdgeCases(t *testing.T) {
	var out bytes.Buffer
	if err := DownloadSegmentsParallel(context.Background(), nil, &out, 3); err != nil || out.Len() != 0 {
		t.Errorf("no URLs is a successful no-op: %v", err)
	}
	blocked := make(chan struct{})
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		select {
		case <-r.Context().Done():
		case <-blocked:
		}
	}))
	defer srv.Close()
	defer close(blocked)
	ctx, cancel := context.WithTimeout(context.Background(), 80*time.Millisecond)
	defer cancel()
	err := DownloadSegmentsParallel(ctx, []string{srv.URL + "/stuck-0", srv.URL + "/stuck-1", srv.URL + "/stuck-2"}, &out, 1)
	if err == nil || !strings.Contains(err.Error(), "segment 0") {
		t.Errorf("a cancelled download must report the first failed segment, got %v", err)
	}
}

func TestDownloadSegmentsParallelStopsOnAWriterError(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { fmt.Fprint(w, "data") }))
	defer srv.Close()
	err := DownloadSegmentsParallel(context.Background(), []string{srv.URL + "/we-0", srv.URL + "/we-1"}, failWriter{}, 2)
	if err == nil {
		t.Error("a writer error must stop the download")
	}
}

func TestKickMVSegmentBackgroundCachesAndDeduplicates(t *testing.T) {
	old := MVCacheMaxBytes()
	SetMVCacheMaxBytes(1 << 20)
	t.Cleanup(func() { SetMVCacheMaxBytes(old) })

	var hits atomic.Int32
	release := make(chan struct{})
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		<-release
		if r.Header.Get("Range") != "" {
			w.WriteHeader(http.StatusPartialContent)
		}
		fmt.Fprint(w, "bg-bytes")
	}))
	defer srv.Close()

	key := "bg-test-key-ranged"
	kickMVSegmentBackground(key, srv.URL+"/bg", "bytes=0-7")
	kickMVSegmentBackground(key, srv.URL+"/bg", "bytes=0-7") // already in flight: a no-op
	close(release)
	waitFor(t, func() bool { b, ok := GetCachedMVSegment(key); return ok && string(b) == "bg-bytes" })
	if hits.Load() != 1 {
		t.Errorf("the second kick must not start another download, saw %d requests", hits.Load())
	}
	waitFor(t, func() bool { _, busy := mvBgDownloads.Load(key); return !busy })
}

func TestKickMVSegmentBackgroundIgnoresBadResponses(t *testing.T) {
	old := MVCacheMaxBytes()
	SetMVCacheMaxBytes(1 << 20)
	t.Cleanup(func() { SetMVCacheMaxBytes(old) })
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { http.Error(w, "no", 500) }))
	defer srv.Close()
	kickMVSegmentBackground("bg-bad-status", srv.URL, "")
	kickMVSegmentBackground("bg-bad-url", "http://127.0.0.1:1/unreachable", "")
	kickMVSegmentBackground("bg-bad-req", "://bad url", "")
	for _, k := range []string{"bg-bad-status", "bg-bad-url", "bg-bad-req"} {
		k := k
		waitFor(t, func() bool { _, busy := mvBgDownloads.Load(k); return !busy })
		if _, ok := GetCachedMVSegment(k); ok {
			t.Errorf("%s: nothing may be cached from a failed download", k)
		}
	}
}

func waitFor(t *testing.T, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatal("condition not met in time")
}

// A consumer that stops reading must not let the whole track pile up in memory: only `concurrency` segments are
// ever fetched ahead of what has been written.
func TestDownloadSegmentsParallelFetchesNoMoreThanItsWindowAhead(t *testing.T) {
	var fetched atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		fetched.Add(1)
		fmt.Fprint(w, "x-", r.URL.Path)
	}))
	defer srv.Close()
	var urls []string
	for i := 0; i < 12; i++ {
		urls = append(urls, fmt.Sprintf("%s/win-seg%d", srv.URL, i))
	}
	release := make(chan struct{})
	done := make(chan error, 1)
	go func() {
		done <- DownloadSegmentsParallel(context.Background(), urls, &blockingWriter{release: release}, 3)
	}()
	time.Sleep(300 * time.Millisecond) // the writer is blocked on segment 0
	if n := fetched.Load(); n > 3 {
		t.Errorf("%d segments fetched while nothing was consumed, want at most 3", n)
	}
	close(release)
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	if n := fetched.Load(); n != 12 {
		t.Errorf("fetched %d of 12", n)
	}
}

// blockingWriter blocks its first write until released.
type blockingWriter struct {
	release chan struct{}
	once    sync.Once
}

func (b *blockingWriter) Write(p []byte) (int, error) {
	b.once.Do(func() { <-b.release })
	return len(p), nil
}
