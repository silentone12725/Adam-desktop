package alacstream

import (
	"bytes"
	"errors"
	"math/rand"
	"strings"
	"testing"

	"github.com/itouakirai/mp4ff/mp4"
)

func samplesWith(n int, first func(i int) byte) []mp4.FullSample {
	out := make([]mp4.FullSample, n)
	for i := range out {
		data := make([]byte, 64)
		data[0] = first(i)
		out[i] = mp4.FullSample{Data: data}
	}
	return out
}

func TestCheckALACFrames(t *testing.T) {
	rng := rand.New(rand.NewSource(7))
	cpe := func(int) byte { return 0x20 | byte(rng.Intn(32)) }
	sce := func(int) byte { return byte(rng.Intn(32)) }
	noise := func(int) byte { return byte(rng.Intn(256)) }
	someOdd := func(i int) byte {
		if i%10 == 0 { // 10% outliers stay under the limit
			return 0xe0
		}
		return 0x20
	}
	mostlyBad := func(i int) byte {
		if i%2 == 0 {
			return 0xe0
		}
		return 0x20
	}
	cases := []struct {
		name string
		n    int
		gen  func(int) byte
		bad  bool
	}{
		{"stereo", 161, cpe, false},
		{"mono", 161, sce, false},
		{"noise", 161, noise, true},
		{"noise in a short fragment", 8, func(int) byte { return 0xe0 }, true},
		{"too few samples to judge", 7, func(int) byte { return 0xe0 }, false},
		{"a few outliers", 100, someOdd, false},
		{"half wrong", 100, mostlyBad, true},
	}
	for _, c := range cases {
		err := checkALACFrames(samplesWith(c.n, c.gen), nil)
		if c.bad != errors.Is(err, ErrImplausibleAudio) {
			t.Errorf("%s: err = %v, want bad=%v", c.name, err, c.bad)
		}
	}
}

func TestCheckALACFramesSkipsSamplesWithAClearPrefix(t *testing.T) {
	s := samplesWith(50, func(int) byte { return 0xe0 })
	senc := &mp4.SencBox{SubSamples: make([][]mp4.SubSamplePattern, 50)}
	for i := range senc.SubSamples {
		senc.SubSamples[i] = []mp4.SubSamplePattern{{BytesOfClearData: 8, BytesOfProtectedData: 56}}
	}
	if err := checkALACFrames(s, senc); err != nil {
		t.Fatalf("samples whose first bytes are clear were judged: %v", err)
	}
}

func TestCheckALACFramesSkipsTinySamples(t *testing.T) {
	s := make([]mp4.FullSample, 50)
	for i := range s {
		s[i].Data = []byte{0xe0, 0, 0}
	}
	if err := checkALACFrames(s, nil); err != nil {
		t.Fatal(err)
	}
}

func TestWithFrameCheckOnlyForMonoAndStereo(t *testing.T) {
	for ch, want := range map[int]bool{0: false, 1: true, 2: true, 6: false} {
		var c decryptConfig
		WithFrameCheck(ch)(&c)
		if c.checkFrames != want {
			t.Errorf("channels %d: check = %v, want %v", ch, c.checkFrames, want)
		}
	}
}

// plainFile builds a decrypted fMP4 whose samples start with the tag first(i).
func plainFile(t *testing.T, frags, perFrag int, first func(frag, s int) byte) []byte {
	t.Helper()
	init := mp4.CreateEmptyInit()
	init.AddEmptyTrack(44100, "audio", "en")
	if err := init.Moov.Trak.SetAACDescriptor(2, 44100); err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := init.Encode(&out); err != nil {
		t.Fatal(err)
	}
	for f := 0; f < frags; f++ {
		frag, err := mp4.CreateFragment(uint32(f+1), 1)
		if err != nil {
			t.Fatal(err)
		}
		for s := 0; s < perFrag; s++ {
			data := make([]byte, 64)
			data[0] = first(f, s)
			frag.AddFullSample(mp4.FullSample{Sample: mp4.Sample{Dur: 4096, Size: 64}, Data: data})
		}
		if err := frag.Encode(&out); err != nil {
			t.Fatal(err)
		}
	}
	return out.Bytes()
}

func TestScanDecrypted(t *testing.T) {
	good := func(int, int) byte { return 0x20 }
	if err := ScanDecrypted(bytes.NewReader(plainFile(t, 4, 12, good))); err != nil {
		t.Fatalf("a good file was refused: %v", err)
	}

	// The reported failure: the first fragment is fine, every later one is noise.
	rng := rand.New(rand.NewSource(3))
	late := func(f, s int) byte {
		if f == 0 {
			return 0x20
		}
		return 0xe0 | byte(rng.Intn(32))
	}
	err := ScanDecrypted(bytes.NewReader(plainFile(t, 4, 12, late)))
	if !errors.Is(err, ErrImplausibleAudio) || !strings.Contains(err.Error(), "fragment 1") {
		t.Fatalf("noise after the first fragment: err = %v, want ErrImplausibleAudio at fragment 1", err)
	}
}

func TestScanDecryptedKeepsUnreadableFiles(t *testing.T) {
	err := ScanDecrypted(bytes.NewReader([]byte("not an mp4 file at all")))
	if err == nil || errors.Is(err, ErrImplausibleAudio) {
		t.Fatalf("err = %v, want a read error that does not condemn the audio", err)
	}
}
