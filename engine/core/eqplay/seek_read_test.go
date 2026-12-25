package eqplay

import (
	"bytes"
	"io"
	"os"
	"path/filepath"
	"testing"
)

func TestSeekBoundsAndShortForwardRead(t *testing.T) {
	ff := ffmpegOrSkip(t)
	s, err := New(ff, sineFile(t, ff), "", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer s.Close()
	whole := readAll(t, s)

	for _, c := range []struct {
		off    int64
		whence int
		want   int64
	}{{100, io.SeekStart, 100}, {50, io.SeekCurrent, 150}, {-8, io.SeekEnd, s.Size() - 8}, {s.Size() + 99, io.SeekStart, s.Size()}} {
		if got, err := s.Seek(c.off, c.whence); err != nil || got != c.want {
			t.Errorf("Seek(%d,%d) = %d %v", c.off, c.whence, got, err)
		}
	}
	if n, err := s.Read(make([]byte, 16)); n != 0 || err != io.EOF {
		t.Errorf("read at the end = %d %v", n, err)
	}
	if n, err := s.Read(nil); n != 0 || err != nil {
		t.Errorf("empty read = %d %v", n, err)
	}
	if _, err := s.Seek(0, 9); err == nil {
		t.Error("bad whence accepted")
	}
	if _, err := s.Seek(-1, io.SeekStart); err == nil {
		t.Error("negative position accepted")
	}

	// a short forward jump reads through the running FFmpeg and lands on the same samples
	buf := make([]byte, 4096)
	s.Seek(headerLen, io.SeekStart)
	if _, err := io.ReadFull(s, buf); err != nil {
		t.Fatal(err)
	}
	s.Seek(8000, io.SeekCurrent)
	at, _ := s.Seek(0, io.SeekCurrent)
	if _, err := io.ReadFull(s, buf); err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(buf, whole[at:at+int64(len(buf))]) {
		t.Error("samples after a forward skip differ from a straight read")
	}
}

func TestProbeWithoutFFprobeAndBadFiles(t *testing.T) {
	ff := ffmpegOrSkip(t)
	f := sineFile(t, ff)
	if _, err := New(ff, filepath.Join(t.TempDir(), "absent"), "", nil); err == nil {
		t.Error("opened a missing file")
	}
	if _, err := parseProbeJSON([]byte(`{"streams":[]}`)); err == nil {
		t.Error("no stream accepted")
	}
	got, err := parseProbeJSON([]byte(`{"streams":[{"sample_rate":"44100","channels":2}],"format":{"duration":"2.0"}}`))
	if err != nil || got.Frames != 88200 {
		t.Errorf("container duration = %+v %v", got, err)
	}
	if _, err := finish(0, 2, 1); err == nil {
		t.Error("zero rate accepted")
	}
	// a path that names no ffprobe beside it falls back to the banner
	link := filepath.Join(t.TempDir(), "myffmpeg-tool")
	if err := os.Symlink(ff, link); err != nil {
		t.Skip(err)
	}
	info, err := Probe(link, f)
	if err != nil || info.Rate != 44100 || info.Channels != 2 {
		t.Errorf("banner probe = %+v %v", info, err)
	}
}
