package aacstream

import (
	"context"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/itouakirai/mp4ff/mp4"
)

func TestMemRangeAndVideoTimescaleEdges(t *testing.T) {
	r := memRange([]byte("0123456789"))
	if b, total, err := r(context.Background(), 8, 99); err != nil || total != 10 || string(b) != "89" {
		t.Errorf("clamped range: %q %d %v", b, total, err)
	}
	if _, total, err := r(context.Background(), 10, 12); !errors.Is(err, io.EOF) || total != 10 {
		t.Errorf("past the end: %d %v", total, err)
	}
	if videoTimescale(nil) != 0 || videoTimescale(&mp4.InitSegment{}) != 0 || videoTimescale(mp4.CreateEmptyInit()) != 0 {
		t.Error("a timescale with no track")
	}
	if _, err := PlanDirectSeek(context.Background(), "http://x/i#bytes=0-1", "http://x/s", nil, 0); !errors.Is(err, ErrDirectUnsupported) {
		t.Errorf("byte-range playlist: %v", err)
	}
}

// A background read waits while playback holds the link, and gives up when its request does.
func TestGatedReadStopsWithItsContext(t *testing.T) {
	release := HoldBackground(time.Minute)
	defer release()
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Millisecond)
	defer cancel()
	n, err := gate(ctx, strings.NewReader("data")).Read(make([]byte, 4))
	if n != 0 || !errors.Is(err, context.DeadlineExceeded) {
		t.Errorf("held read: %d %v", n, err)
	}
	if b, err := io.ReadAll(gate(WithSeekPriority(context.Background()), strings.NewReader("now"))); err != nil || string(b) != "now" {
		t.Errorf("a seek was held: %q %v", b, err)
	}
}

// A segment that cannot be stored is dropped without leaving a temporary file.
func TestSegmentCachePutFailuresLeaveNothing(t *testing.T) {
	ensureCacheDirs()
	c := newSegmentCache(1 << 20)
	c.dir = filepath.Join(t.TempDir(), "seg")
	const url = "https://example.invalid/seg-1"
	if err := os.MkdirAll(filepath.Join(c.cachePath(cacheKey(url)), "x"), 0o700); err != nil {
		t.Fatal(err)
	}
	c.Put(url, []byte("payload"))
	left, _ := filepath.Glob(filepath.Join(filepath.Dir(c.cachePath(cacheKey(url))), "*.tmp"))
	if len(left) != 0 || c.totalSz != 0 {
		t.Errorf("left %v, size %d", left, c.totalSz)
	}
	file := filepath.Join(t.TempDir(), "file")
	os.WriteFile(file, nil, 0o600)
	c.dir = filepath.Join(file, "sub")
	c.Put(url, []byte("payload"))
	if c.totalSz != 0 {
		t.Error("counted a segment that was never written")
	}
}
