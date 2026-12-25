package eqplay

import (
	"io"
	"os"
	"path/filepath"
	"runtime"
	"testing"
)

func fakeTool(t *testing.T, script string) string {
	t.Helper()
	p := filepath.Join(t.TempDir(), "ffmpeg")
	if err := os.WriteFile(p, []byte("#!/bin/sh\n"+script+"\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	return p
}

func TestDecoderFailuresAfterOpen(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("shell scripts")
	}
	ff := ffmpegOrSkip(t)
	file := sineFile(t, ff)
	open := func(bin string) *Source {
		s, err := New(ff, file, "", nil)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { s.Close() })
		s.ffmpeg = bin
		s.SetChain("") // unchanged: nothing restarts
		s.Seek(headerLen, io.SeekStart)
		return s
	}
	buf := make([]byte, 64)

	if n, err := open(filepath.Join(t.TempDir(), "missing")).Read(buf); n != 0 || err == nil {
		t.Errorf("missing decoder: %d %v", n, err)
	}

	// a position inside a frame needs a skip, which a decoder with no output cannot provide
	s := open(fakeTool(t, "exit 0"))
	s.Seek(headerLen+1, io.SeekStart)
	if n, err := s.Read(buf); n != 0 || err == nil {
		t.Errorf("skip over nothing: %d %v", n, err)
	}

	// ending a few bytes early is rounding: the declared length is filled with silence
	s = open(fakeTool(t, "exit 0"))
	s.Seek(s.Size()-32, io.SeekStart)
	for i := range buf {
		buf[i] = 0xff
	}
	n, err := s.Read(buf)
	if n != 32 || err != nil || buf[0] != 0 || buf[31] != 0 {
		t.Errorf("short tail: %d %v %v", n, err, buf[:4])
	}

	// a decoder that dies before a short forward seek is restarted, not trusted
	s = open(fakeTool(t, "head -c 64 /dev/zero"))
	if _, err := io.ReadFull(s, buf); err != nil {
		t.Fatal(err)
	}
	s.Seek(1000, io.SeekCurrent)
	s.ffmpeg = fakeTool(t, "head -c 64 /dev/zero")
	if n, err := s.Read(buf); n == 0 && err == nil {
		t.Errorf("read after a lost decoder returned nothing")
	}
}

func TestBannerChannelLayouts(t *testing.T) {
	for layout, want := range map[string]int{"mono": 1, "stereo": 2} {
		i, err := parseFFmpegBanner("Duration: 00:00:01.00\n Audio: flac, 44100 Hz, " + layout + ", s16")
		if err != nil || i.Channels != want {
			t.Errorf("%s: %+v %v", layout, i, err)
		}
	}
}
