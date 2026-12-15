package cavern

import (
	"bytes"
	"os"
	"strconv"
	"strings"
	"testing"
	"time"
)

func TestLayoutChannelsMasksAndSaveDat(t *testing.T) {
	want := map[Layout]struct {
		ch   int
		mask uint32
	}{Binaural: {2, 0x3}, S51: {6, 0x60F}, S71: {8, 0x63F}, S712: {10, 0x563F}, S714: {12, 0x2D63F}}
	for _, l := range Layouts {
		w := want[l]
		if l.Channels() != w.ch {
			t.Errorf("%s: %d channels", l, l.Channels())
		}
		if l != Binaural && l.WavMask() != w.mask {
			t.Errorf("%s: mask %#x, want %#x", l, l.WavMask(), w.mask)
		}
		first, _, _ := strings.Cut(l.SaveDat(), "\n")
		if first != strconv.Itoa(w.ch) {
			t.Errorf("%s: Save.dat starts %q", l, first)
		}
		if l != Binaural && !strings.HasSuffix(l.SaveDat(), "False\n") {
			t.Errorf("%s: the virtualizer must be off", l)
		}
	}
	if Binaural.SaveDat() != minimalSaveDat {
		t.Error("binaural uses the virtualizer Save.dat")
	}
}

func TestWAVHeaders(t *testing.T) {
	var a, b bytes.Buffer
	_ = writeWAVHeaderFor(&a, Binaural)
	_ = writeStreamingWAVHeader(&b)
	if !bytes.Equal(a.Bytes(), b.Bytes()) || a.Len() != 44 {
		t.Fatal("binaural keeps the 44-byte header")
	}
	var c bytes.Buffer
	_ = writeWAVHeaderFor(&c, S714)
	h := c.Bytes()
	if len(h) != 68 || h[22] != 12 || h[40] != 0x3F || h[41] != 0xD6 || h[42] != 0x02 {
		t.Fatalf("7.1.4 header: % x", h)
	}
}

func TestModeSelectionAndSavedLayout(t *testing.T) {
	if m, ok := ModeFor(true, true, Binaural); !ok || m.Label() != "binaural-lossless" {
		t.Fatal("cavern binaural")
	}
	if m, _ := ModeFor(true, true, S714); m.Label() != "speakers-7.1.4" {
		t.Fatal("cavern speakers")
	}
	if m, _ := ModeFor(false, true, S714); m.Label() != "binaural" || !m.Lossy {
		t.Fatal("ffmpeg fallback")
	}
	if _, ok := ModeFor(false, false, S71); ok {
		t.Fatal("nothing to render with")
	}
	d := t.TempDir()
	if loadLayoutIn(d) != Binaural {
		t.Fatal("default")
	}
	for _, l := range Layouts {
		if err := saveLayoutIn(d, l); err != nil || loadLayoutIn(d) != l {
			t.Fatalf("round trip %s", l)
		}
	}
	_ = os.WriteFile(d+"/"+spatialFile, []byte(`{"layout":"9.1.6"}`), 0o644)
	if loadLayoutIn(d) != Binaural {
		t.Fatal("unknown layout")
	}
}

func TestEmbeddedPatchEqualsScriptsCopy(t *testing.T) {
	b, err := os.ReadFile("../../../scripts/cavern-pipe.patch")
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(b, pipePatch) {
		t.Fatal("engine/core/cavern/cavern-pipe.patch differs from scripts/cavern-pipe.patch: copy one over the other")
	}
}

func TestInstallerRunsOneAtATime(t *testing.T) {
	i := NewInstaller()
	release := make(chan struct{})
	if !i.Start(func(note func(string)) (string, error) { note("busy"); <-release; return "/x", nil }) {
		t.Fatal("first start")
	}
	if i.Start(func(func(string)) (string, error) { return "", nil }) {
		t.Fatal("second start while running")
	}
	close(release)
	for n := 0; n < 200 && i.Status().Phase == PhaseRunning; n++ {
		sleepMs(10)
	}
	if s := i.Status(); s.Phase != PhaseDone || s.Message != "/x" {
		t.Fatalf("%+v", s)
	}
	i.Start(func(func(string)) (string, error) { return "", os.ErrNotExist })
	for n := 0; n < 200 && i.Status().Phase == PhaseRunning; n++ {
		sleepMs(10)
	}
	if s := i.Status(); s.Phase != PhaseFailed || s.Message == "" {
		t.Fatalf("%+v", s)
	}
}

func TestDotnetMajor(t *testing.T) {
	if n, ok := dotnetMajor("8.0.100"); !ok || n != 8 {
		t.Fatal("8")
	}
	if _, ok := dotnetMajor("nope"); ok {
		t.Fatal("bad")
	}
}

func sleepMs(n int) { time.Sleep(time.Duration(n) * time.Millisecond) }
