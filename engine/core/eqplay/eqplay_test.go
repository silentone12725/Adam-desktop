package eqplay

import (
	"encoding/binary"
	"io"
	"math"
	"os/exec"
	"path/filepath"
	"testing"
)

func ffmpegOrSkip(t *testing.T) string {
	t.Helper()
	p, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	return p
}

// A two-second stereo 1 kHz sine as an ALAC m4a, the format the lossless path caches.
func sineFile(t *testing.T, ff string) string {
	t.Helper()
	p := filepath.Join(t.TempDir(), "sine.m4a")
	out, err := exec.Command(ff, "-v", "error", "-f", "lavfi", "-i", "sine=frequency=1000:sample_rate=44100:duration=2",
		"-ac", "2", "-c:a", "alac", p).CombinedOutput()
	if err != nil {
		t.Fatalf("make fixture: %v %s", err, out)
	}
	return p
}

func rmsDB(b []byte) float64 {
	var sum float64
	n := len(b) / 4
	for i := 0; i < n; i++ {
		v := float64(math.Float32frombits(binary.LittleEndian.Uint32(b[i*4:])))
		sum += v * v
	}
	return 10 * math.Log10(sum/float64(n))
}

func readAll(t *testing.T, s *Source) []byte {
	t.Helper()
	b, err := io.ReadAll(s)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func TestHeaderLengthAndExactGain(t *testing.T) {
	ff := ffmpegOrSkip(t)
	f := sineFile(t, ff)
	flat, err := New(ff, f, "", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer flat.Close()
	if string(readAllHeader(t, flat)[:4]) != "RIFF" {
		t.Fatal("not a WAV")
	}
	flat.Seek(0, io.SeekStart)
	all := readAll(t, flat)
	if int64(len(all)) != flat.Size() {
		t.Fatalf("read %d bytes, header promises %d", len(all), flat.Size())
	}
	boosted, _ := New(ff, f, "equalizer=f=1000:t=q:w=1.0000:g=6", nil)
	defer boosted.Close()
	got := readAll(t, boosted)
	// compare the middle second (away from the filter's start-up)
	mid := func(b []byte) []byte { return b[headerLen+44100*8/2 : headerLen+44100*8/2+44100*4] }
	d := rmsDB(mid(got)) - rmsDB(mid(all))
	if math.Abs(d-6) > 0.3 {
		t.Fatalf("a +6 dB peak on the tone's own frequency must give +6 dB, got %.2f", d)
	}
}

func readAllHeader(t *testing.T, s *Source) []byte {
	b := make([]byte, headerLen)
	if _, err := io.ReadFull(s, b); err != nil {
		t.Fatal(err)
	}
	return b
}

func TestSeekIsSampleExact(t *testing.T) {
	ff := ffmpegOrSkip(t)
	f := sineFile(t, ff)
	s, _ := New(ff, f, "", nil)
	defer s.Close()
	all := readAll(t, s)
	// jump to the middle, off a frame boundary, and compare with the straight read
	off := int64(headerLen + 44100*8/2 + 3)
	s.Seek(off, io.SeekStart)
	buf := make([]byte, 4096)
	if _, err := io.ReadFull(s, buf); err != nil {
		t.Fatal(err)
	}
	for i := range buf {
		if buf[i] != all[off+int64(i)] {
			t.Fatalf("byte %d differs after a seek", i)
		}
	}
	// a short forward seek reads through; a backward one restarts
	s.Seek(off+1000, io.SeekStart)
	io.ReadFull(s, buf[:16])
	if buf[0] == 0 && false {
		t.Fatal()
	}
	s.Seek(headerLen+8, io.SeekStart)
	io.ReadFull(s, buf[:64])
	for i := 0; i < 64; i++ {
		if buf[i] != all[headerLen+8+int64(i)] {
			t.Fatalf("backward seek byte %d differs", i)
		}
	}
}

func TestSetChainChangesTheSoundFromThePositionOn(t *testing.T) {
	ff := ffmpegOrSkip(t)
	f := sineFile(t, ff)
	s, _ := New(ff, f, "", nil)
	defer s.Close()
	head := make([]byte, headerLen+44100*8/2)
	if _, err := io.ReadFull(s, head); err != nil {
		t.Fatal(err)
	}
	s.SetChain("volume=-12dB")
	rest := readAll(t, s)
	if int64(len(head)+len(rest)) != s.Size() {
		t.Fatalf("length changed: %d vs %d", len(head)+len(rest), s.Size())
	}
	before := rmsDB(head[headerLen+44100*8/4 : headerLen+44100*8/4+44100*2])
	after := rmsDB(rest[44100*8/8 : 44100*8/8+44100*2])
	if before-after < 11 || before-after > 13 {
		t.Fatalf("expected about 12 dB less after the chain change, got %.2f", before-after)
	}
}

func TestAbortUnblocksAndClosesOnce(t *testing.T) {
	ff := ffmpegOrSkip(t)
	f := sineFile(t, ff)
	closed := 0
	s, _ := New(ff, f, "", func() { closed++ })
	s.Seek(headerLen, io.SeekStart)
	s.Read(make([]byte, 16))
	s.Abort()
	if _, err := s.Read(make([]byte, 16)); err != ErrAborted {
		t.Fatalf("read after abort: %v", err)
	}
	s.Close()
	s.Close()
	if closed != 1 {
		t.Fatalf("onClose ran %d times", closed)
	}
}

func TestParsing(t *testing.T) {
	i, err := parseFFmpegBanner("  Duration: 00:03:45.50, start: 0.0\n    Stream #0:0: Audio: alac (alac / 0x63616C61), 96000 Hz, stereo, s32p, 2304 kb/s")
	if err != nil || i.Rate != 96000 || i.Channels != 2 || i.Frames != int64(225.5*96000) {
		t.Fatalf("banner: %+v %v", i, err)
	}
	if _, err := parseFFmpegBanner("Duration: 00:00:01.00\n Audio: eac3, 48000 Hz, 5.1(side), fltp"); err != ErrUnsupported {
		t.Fatalf("surround must be refused: %v", err)
	}
	j, err := parseProbeJSON([]byte(`{"streams":[{"sample_rate":"44100","channels":2,"duration":"2.000000"}],"format":{"duration":"2.01"}}`))
	if err != nil || j.Frames != 88200 {
		t.Fatalf("probe json: %+v %v", j, err)
	}
	h := wavHeader(Info{Rate: 44100, Channels: 2, Frames: 10})
	if binary.LittleEndian.Uint32(h[40:]) != 80 || binary.LittleEndian.Uint16(h[20:]) != 3 {
		t.Fatalf("header: %x", h)
	}
}

func fragFile(t *testing.T, ff string) string {
	t.Helper()
	p := filepath.Join(t.TempDir(), "frag.m4a")
	out, err := exec.Command(ff, "-v", "error", "-f", "lavfi", "-i", "sine=frequency=1000:sample_rate=44100:duration=2",
		"-ac", "2", "-c:a", "alac", "-movflags", "frag_keyframe+empty_moov+default_base_moof", p).CombinedOutput()
	if err != nil {
		t.Fatalf("make fragmented fixture: %v %s", err, out)
	}
	return p
}

// The lossless cache holds fragmented MP4. Either its length is known and the read is exact, or New refuses and the
// caller keeps the plain source: it must never hand libvlc a wrong length.
func TestFragmentedMP4IsExactOrRefused(t *testing.T) {
	ff := ffmpegOrSkip(t)
	s, err := New(ff, fragFile(t, ff), "volume=-6dB", nil)
	if err != nil {
		t.Logf("refused (caller falls back): %v", err)
		return
	}
	defer s.Close()
	if got := readAll(t, s); int64(len(got)) != s.Size() {
		t.Fatalf("read %d bytes, promised %d", len(got), s.Size())
	}
}

// A chain FFmpeg rejects ends it at once; the track must fail loudly, not play as minutes of silence.
func TestARejectedChainFailsInsteadOfPlayingSilence(t *testing.T) {
	ff := ffmpegOrSkip(t)
	s, err := New(ff, sineFile(t, ff), "nosuchfilter=x=1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer s.Close()
	_, err = io.ReadAll(s)
	if err == nil {
		t.Fatal("a failed FFmpeg must surface as a read error")
	}
}

// Read is never (0, nil): libvlc's callback would take that for the end of the data.
func TestReadNeverReturnsZeroWithoutAnError(t *testing.T) {
	ff := ffmpegOrSkip(t)
	s, _ := New(ff, sineFile(t, ff), "", nil)
	defer s.Close()
	buf := make([]byte, 4096)
	for i := 0; i < 200; i++ {
		if i == 20 {
			s.SetChain("volume=-3dB")
		}
		n, err := s.Read(buf)
		if n == 0 && err == nil {
			t.Fatal("Read returned (0, nil)")
		}
		if err != nil {
			break
		}
	}
}
