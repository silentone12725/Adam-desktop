//go:build cgo

package vlc

import (
	"bytes"
	"errors"
	"strings"
	"sync/atomic"
	"testing"
)

// countingSource records how often the player aborts and closes it.
type countingSource struct {
	memSource
	aborts, closes atomic.Int32
	seekErr        error
}

func (c *countingSource) Abort() { c.aborts.Add(1) }
func (c *countingSource) Close() { c.closes.Add(1) }
func (c *countingSource) Seek(off int64, whence int) (int64, error) {
	if c.seekErr != nil {
		return 0, c.seekErr
	}
	return c.memSource.Seek(off, whence)
}

func newCounting(data string) *countingSource {
	return &countingSource{memSource: memSource{bytes.NewReader([]byte(data))}}
}

// A Player with no libvlc media player behind it is what Close leaves, and what every method must survive.
func TestClosedPlayerMethodsAreSafeNoOps(t *testing.T) {
	p := &Player{volume: 100}

	if err := p.Load("http://127.0.0.1/x"); err == nil || !strings.Contains(err.Error(), "player closed") {
		t.Errorf("Load on a closed player = %v", err)
	}

	src := newCounting("abc")
	if err := p.LoadSource(src); err == nil || !strings.Contains(err.Error(), "player closed") {
		t.Errorf("LoadSource on a closed player = %v", err)
	}
	if src.aborts.Load() != 1 || src.closes.Load() != 1 {
		t.Errorf("a refused source must be aborted and closed exactly once: aborts=%d closes=%d", src.aborts.Load(), src.closes.Load())
	}

	if vol, muted := p.Volume(); vol != 100 || muted {
		t.Errorf("Volume = %d, %v; want the last request and not muted", vol, muted)
	}
	if pos, length, state := p.Time(); pos != 0 || length != 0 || state != "stopped" {
		t.Errorf("Time = %d %d %q", pos, length, state)
	}
	p.Pause()
	p.Resume()
	p.SetTime(-5)
	p.SetTime(1000)
	p.Stop()
	p.Close()
	p.Close() // closing twice is harmless
}

func TestSetVolumeClampsAndRemembersWithoutAPlayer(t *testing.T) {
	p := &Player{}
	for in, want := range map[int]int{-10: 0, 0: 0, 50: 50, 200: 200, 999: 200} {
		p.SetVolume(in)
		if vol, _ := p.Volume(); vol != want {
			t.Errorf("SetVolume(%d) -> %d, want %d", in, vol, want)
		}
	}
}

func TestSourceEndedReflectsTheAttachedSource(t *testing.T) {
	p := &Player{}
	if p.SourceEnded() {
		t.Fatal("no source attached: not ended")
	}
	cm := newCallbackMedia(newCounting("ab"))
	defer cm.release()
	p.cur = cm
	if p.SourceEnded() {
		t.Error("data not yet exhausted: not ended")
	}
	buf := make([]byte, 4)
	cm.read(buf)
	cm.read(buf)
	if !p.SourceEnded() {
		t.Error("a clean EOF must read as ended")
	}
	cm.seekTo(0)
	if p.SourceEnded() {
		t.Error("a seek must clear the ended state")
	}
	p.cur = nil
}

func TestVlcStateNames(t *testing.T) {
	// libvlc_state_t: NothingSpecial, Opening, Buffering, Playing, Paused, Stopped, Ended, Error. The enum cannot be
	// named from a test file, so the values are passed as untyped constants.
	for _, c := range []struct{ got, want string }{
		{vlcStateName(0), "stopped"}, {vlcStateName(1), "opening"}, {vlcStateName(2), "buffering"}, {vlcStateName(3), "playing"},
		{vlcStateName(4), "paused"}, {vlcStateName(5), "stopped"}, {vlcStateName(6), "ended"}, {vlcStateName(7), "error"},
		{vlcStateName(42), "unknown"},
	} {
		if c.got != c.want {
			t.Errorf("state name = %q, want %q", c.got, c.want)
		}
	}
}

func TestCallbackEntryPointsOverAMemorySource(t *testing.T) {
	src := newCounting("0123456789")
	cm := newCallbackMedia(src)
	defer cm.release()

	if got := adamVlcRead(cm.opaque, nil, 0); got != 0 {
		t.Errorf("a zero-length read = %d, want 0", got)
	}
	if got := adamVlcSeek(cm.opaque, 4); got != 0 {
		t.Errorf("seek to 4 = %d, want 0", got)
	}
	buf := make([]byte, 3)
	if n := cm.read(buf); n != 3 || string(buf) != "456" {
		t.Errorf("read after seek = %d %q, want 3 \"456\"", n, buf)
	}
	adamVlcClose(cm.opaque) // libvlc closing its handle must not release the source: the player owns it
	if src.closes.Load() != 0 {
		t.Error("the libvlc close callback must not close the source")
	}

	failing := newCallbackMedia(&countingSource{memSource: memSource{bytes.NewReader(nil)}, seekErr: errors.New("seek failed")})
	defer failing.release()
	if got := adamVlcSeek(failing.opaque, 1); got != -1 {
		t.Errorf("a failing seek = %d, want -1", got)
	}
}
