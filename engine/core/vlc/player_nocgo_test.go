//go:build !cgo

package vlc

import (
	"bytes"
	"errors"
	"testing"
)

type nocgoSource struct{ *bytes.Reader }

func (nocgoSource) Abort()        {}
func (nocgoSource) Close()        {}
func (s nocgoSource) Size() int64 { return s.Reader.Size() }

// The engine treats a failed New as "no player" and keeps playing AAC in the browser, so the stub must fail
// the same way every time and every method on a nil-state player must be safe.
func TestWithoutCgoThereIsNoPlayer(t *testing.T) {
	p, err := New()
	if p != nil || !errors.Is(err, ErrUnavailable) {
		t.Fatalf("New() = %v, %v; want nil, ErrUnavailable", p, err)
	}
}

func TestWithoutCgoEveryMethodIsInert(t *testing.T) {
	p := &Player{}
	if err := p.Load("file:///x"); !errors.Is(err, ErrUnavailable) {
		t.Errorf("Load = %v", err)
	}
	if err := p.LoadSource(nocgoSource{bytes.NewReader([]byte("x"))}); !errors.Is(err, ErrUnavailable) {
		t.Errorf("LoadSource = %v", err)
	}
	if v, ok := p.Volume(); ok || v != 0 {
		t.Errorf("Volume = %d, %v", v, ok)
	}
	if pos, length, state := p.Time(); pos != 0 || length != 0 || state != "stopped" {
		t.Errorf("Time = %d, %d, %q", pos, length, state)
	}
	if p.SourceEnded() {
		t.Error("a stub player has no source to end")
	}
	p.SetTime(1000)
	p.Pause()
	p.Resume()
	p.SetVolume(50)
	p.Stop()
	p.Close() // none of these may panic
}
