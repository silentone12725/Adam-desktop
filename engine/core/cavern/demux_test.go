package cavern

import (
	"bytes"
	"context"
	"encoding/binary"
	"io"
	"os"
	"testing"
)

func bx(t string, body ...[]byte) []byte {
	b := bytes.Join(body, nil)
	out := make([]byte, 8, 8+len(b))
	binary.BigEndian.PutUint32(out, uint32(len(b)+8))
	copy(out[4:], t)
	return append(out, b...)
}

func u32(v uint32) []byte { return binary.BigEndian.AppendUint32(nil, v) }

// fragment builds a moof+mdat whose data offsets are relative to the moof, as Apple and ffmpeg write them.
func fragment(samples [][]byte, defaultSize bool) []byte {
	tfhd := []byte{0, 0x02, 0, 0x20}
	if defaultSize {
		tfhd = []byte{0, 0x02, 0, 0x30}
	}
	tfhd = append(tfhd, u32(1)...)
	if defaultSize {
		tfhd = append(tfhd, u32(uint32(len(samples[0])))...)
	}
	flags := uint32(0x201)
	if defaultSize {
		flags = 0x1
	}
	mk := func(off uint32) []byte {
		trun := append(u32(flags), u32(uint32(len(samples)))...)
		trun = append(trun, u32(off)...)
		if !defaultSize {
			for _, s := range samples {
				trun = append(trun, u32(uint32(len(s)))...)
			}
		}
		return bx("moof", bx("traf", bx("tfhd", tfhd), bx("trun", trun)))
	}
	off := uint32(len(mk(0)) + 8)
	return append(mk(off), bx("mdat", samples...)...)
}

func demux(t *testing.T, chunks ...[]byte) []byte {
	t.Helper()
	var out bytes.Buffer
	d := newEC3Demux(&out)
	for _, c := range chunks {
		if _, err := d.Write(c); err != nil {
			t.Fatal(err)
		}
	}
	return out.Bytes()
}

func TestDemuxSamplesOfEveryFragmentInOrder(t *testing.T) {
	s1, s2, s3 := []byte{0x0B, 0x77, 1, 2, 3}, []byte{0x0B, 0x77, 4, 5}, []byte{0x0B, 0x77, 6}
	file := bytes.Join([][]byte{bx("ftyp", []byte("iso5")), bx("moov", []byte("xx")),
		fragment([][]byte{s1, s2}, false), fragment([][]byte{s3}, true)}, nil)
	want := bytes.Join([][]byte{s1, s2, s3}, nil)
	if got := demux(t, file); !bytes.Equal(got, want) {
		t.Fatalf("whole: %x != %x", got, want)
	}
	for _, n := range []int{1, 7} {
		var chunks [][]byte
		for i := 0; i < len(file); i += n {
			chunks = append(chunks, file[i:min(i+n, len(file))])
		}
		if got := demux(t, chunks...); !bytes.Equal(got, want) {
			t.Fatalf("pieces of %d: %x != %x", n, got, want)
		}
	}
}

func TestDemuxRawStreamPassesThrough(t *testing.T) {
	raw := []byte{0x0B, 0x77, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9}
	if got := demux(t, raw[:3], raw[3:]); !bytes.Equal(got, raw) {
		t.Fatalf("%x", got)
	}
}

func TestDemuxDamagedBox(t *testing.T) {
	var out bytes.Buffer
	d := newEC3Demux(&out)
	bad := append(bx("ftyp", []byte("iso5")), 0, 0, 0, 4, 'm', 'o', 'o', 'f')
	if _, err := d.Write(bad); err == nil {
		t.Fatal("a box smaller than its header must fail")
	}
}

type fileSource struct{ data []byte }

func (f fileSource) Stream(_ context.Context, w io.Writer) error {
	_, err := w.Write(f.data)
	return err
}

// TestRealServer renders a file through a real, patched CavernPipeServer ($ADAM_CAVERN, see scripts/cavern-pipe.patch):
// ADAM_TEST_EC3 is an E-AC-3 stream or fragmented MP4 of it.
func TestRealServer(t *testing.T) {
	file := os.Getenv("ADAM_TEST_EC3")
	if file == "" || os.Getenv("ADAM_CAVERN") == "" {
		t.Skip("set ADAM_CAVERN and ADAM_TEST_EC3")
	}
	data, err := os.ReadFile(file)
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv("HOME", t.TempDir())
	var out bytes.Buffer
	if err := NewCavernSource(fileSource{data}).Stream(context.Background(), &out); err != nil {
		t.Fatal(err)
	}
	pcm := out.Bytes()[44:]
	if d := os.Getenv("ADAM_TEST_DUMP"); d != "" {
		_ = os.WriteFile(d, out.Bytes(), 0o644)
	}
	secs := float64(len(pcm)) / 8 / 48000
	t.Logf("%.2f s of stereo float32, %d bytes", secs, len(pcm))
	if secs < 3 || len(pcm)%8 != 0 {
		t.Fatalf("expected whole stereo frames of about 3.7 s, got %d bytes", len(pcm))
	}
}
