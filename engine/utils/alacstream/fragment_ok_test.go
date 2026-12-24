package alacstream

import (
	"bufio"
	"bytes"
	"errors"
	"io"
	"testing"

	"github.com/itouakirai/mp4ff/mp4"
)

// zeroDecryptor answers every chunk it is sent with the same number of zero bytes, so a decrypted sample is recognisable.
type zeroDecryptor struct{ pending []byte }

func (z *zeroDecryptor) Write(p []byte) (int, error) {
	if len(p) > 4 {
		z.pending = append(z.pending, make([]byte, len(p)-4)...)
	}
	return len(p), nil
}

func (z *zeroDecryptor) Read(p []byte) (int, error) {
	if len(z.pending) == 0 {
		return 0, io.EOF
	}
	n := copy(p, z.pending)
	z.pending = z.pending[n:]
	return n, nil
}

// A protected fragment comes out decrypted, with its encryption boxes removed and offsets still pointing at the data.
func TestDecryptFragmentAndTransformInit(t *testing.T) {
	key, iv := bytes.Repeat([]byte{7}, 16), bytes.Repeat([]byte{9}, 16)
	init := mp4.CreateEmptyInit()
	init.AddEmptyTrack(44100, "audio", "en")
	if err := init.Moov.Trak.SetAACDescriptor(2, 44100); err != nil {
		t.Fatal(err)
	}
	ipd, err := mp4.InitProtect(init, key, iv, "cbcs", make(mp4.UUID, 16), nil)
	if err != nil {
		t.Fatal(err)
	}
	frag, err := mp4.CreateFragment(1, 1)
	if err != nil {
		t.Fatal(err)
	}
	for range 12 {
		frag.AddFullSample(mp4.FullSample{Sample: mp4.Sample{Dur: 4096, Size: 37}, Data: bytes.Repeat([]byte{0x20}, 37)})
	}
	if err := mp4.EncryptFragment(frag, key, iv, ipd); err != nil {
		t.Fatal(err)
	}
	var enc bytes.Buffer
	if err := frag.Encode(&enc); err != nil {
		t.Fatal(err)
	}
	tracks, err := TransformInit(init)
	if err != nil || len(tracks) != 1 {
		t.Fatalf("TransformInit: %v %v", tracks, err)
	}
	for name, check := range map[string]int{"plain": 0, "checked": 2} {
		got, _, err := ReadNextFragment(bytes.NewReader(enc.Bytes()), 0)
		if err != nil {
			t.Fatal(err)
		}
		z := &zeroDecryptor{}
		err = DecryptFragment(got, tracks, bufio.NewReadWriter(bufio.NewReader(z), bufio.NewWriter(z)), WithFrameCheck(check))
		if check == 2 {
			// all-zero samples start with element tag 0, which is a plausible mono element
			if err != nil && !errors.Is(err, ErrImplausibleAudio) {
				t.Fatalf("%s: %v", name, err)
			}
			continue
		}
		if err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		if got.Moof.Traf.Senc != nil {
			t.Errorf("%s: encryption boxes left", name)
		}
		// the rewritten offsets are for the re-encoded fragment
		var out bytes.Buffer
		if err := got.Encode(&out); err != nil {
			t.Fatal(err)
		}
		if got, _, err = ReadNextFragment(bytes.NewReader(out.Bytes()), 0); err != nil {
			t.Fatal(err)
		}
		samples, err := got.GetFullSamples(tracks[1].Trex)
		if err != nil || len(samples) != 12 {
			t.Fatalf("%s: %d samples %v", name, len(samples), err)
		}
		if data := samples[0].Data; data[0] != 0 || data[31] != 0 || data[36] != 0x20 {
			t.Errorf("%s: whole blocks must be decrypted and the tail left clear: %x", name, data)
		}
	}
}
