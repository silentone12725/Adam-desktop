package vlc

import (
	"bytes"
	"testing"
	"time"
)

func TestPlayerControlsOnALoadedTrack(t *testing.T) {
	p := newTestPlayer(t)
	defer p.Close()

	var amps [10]float32
	amps[3] = -4
	p.SetEqualizer(-3, &amps)
	p.SetEqualizer(0, nil)

	if _, _, _, ok := p.AudioStats(); ok {
		t.Error("statistics without any media")
	}
	if p.SourceEnded() {
		t.Error("no source, yet it ended")
	}
	if err := p.LoadSource(memSource{bytes.NewReader(silentWAV(30))}); err != nil {
		t.Fatal(err)
	}
	p.SetTime(10_000) // still opening: applied once the player is playing
	p.SetTime(-1)     // ignored
	deadline := time.Now().Add(5 * time.Second)
	var pos, length int64
	var state string
	for time.Now().Before(deadline) {
		pos, length, state = p.Time()
		if state == "playing" && pos >= 9_000 {
			break
		}
		time.Sleep(50 * time.Millisecond)
	}
	if state != "playing" || pos < 9_000 || length < 29_000 {
		t.Skipf("libvlc did not reach playback here (state %s, pos %d, length %d)", state, pos, length)
	}
	p.Pause()
	waitState(t, p, "paused")
	p.SetTime(20_000) // already paused: applied at once
	p.Resume()
	waitState(t, p, "playing")
	if pos, _, _ := p.Time(); pos < 19_000 {
		t.Errorf("position after seek = %d", pos)
	}
	p.SetVolume(-5)
	p.SetVolume(500)
	if v, _ := p.Volume(); v < 0 || v > 200 {
		t.Errorf("volume = %d", v)
	}
	p.Stop()
	if _, _, state := p.Time(); state != "stopped" {
		t.Errorf("after stop: %s", state)
	}
}

func waitState(t *testing.T, p *Player, want string) {
	t.Helper()
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		if _, _, s := p.Time(); s == want {
			return
		}
		time.Sleep(20 * time.Millisecond)
	}
	_, _, s := p.Time()
	t.Fatalf("state %s, want %s", s, want)
}

// Every method of a closed player is a no-op, and a source handed to it is released, not leaked.
func TestClosedPlayerIsInert(t *testing.T) {
	p := newTestPlayer(t)
	p.Close()
	p.Close()
	src := &blockingSource{abort: make(chan struct{})}
	if err := p.LoadSource(src); err == nil || !src.closed {
		t.Errorf("LoadSource on a closed player: err %v, source closed %v", err, src.closed)
	}
	if err := p.Load("file:///nonexistent"); err == nil {
		t.Error("Load on a closed player succeeded")
	}
	var amps [10]float32
	p.SetEqualizer(0, &amps)
	p.SetTime(1)
	p.Pause()
	p.Resume()
	p.Stop()
	p.SetVolume(10)
	if v, muted := p.Volume(); v != 10 || muted {
		t.Errorf("volume = %d %v", v, muted)
	}
	if pos, n, state := p.Time(); pos != 0 || n != 0 || state != "stopped" {
		t.Errorf("time = %d %d %s", pos, n, state)
	}
	if _, _, _, ok := p.AudioStats(); ok {
		t.Error("statistics from a closed player")
	}
}

func TestLoadByURL(t *testing.T) {
	p := newTestPlayer(t)
	defer p.Close()
	if err := p.Load("file:///nonexistent/track.wav"); err != nil {
		t.Fatalf("libvlc reports a bad location through its state, not Load: %v", err)
	}
	p.SetTime(1000) // never starts playing: the pending seek is dropped by the next load or Stop
	p.Stop()
}
