package alacstream

import (
	"bufio"
	"bytes"
	"io"
	"strings"
	"testing"

	"github.com/itouakirai/mp4ff/mp4"
)

// cutWriter accepts n bytes, then fails.
type cutWriter struct{ n int }

func (w *cutWriter) Write(p []byte) (int, error) {
	if len(p) > w.n {
		n := w.n
		w.n = 0
		return n, io.ErrClosedPipe
	}
	w.n -= len(p)
	return len(p), nil
}

// A decryptor connection that breaks at any point must surface as an error: a sample left partly
// encrypted and reported as success would be written to the cache as audio.
func TestBrokenDecryptorConnectionIsAlwaysAnError(t *testing.T) {
	data := bytes.Repeat([]byte{1}, 400)
	for name, c := range map[string]struct{ crypt, skip int }{"full": {0, 0}, "stripe": {16, 144}} {
		for _, accept := range []int{0, 2, 4, 20, 50} {
			rw := bufio.NewReadWriter(bufio.NewReader(strings.NewReader("")), bufio.NewWriterSize(&cutWriter{accept}, 16))
			if err := cbcsDecryptRaw(bytes.Clone(data), rw, c.crypt, c.skip); err == nil {
				t.Errorf("%s: writer breaking after %d bytes reported success", name, accept)
			}
		}
		// everything sent, but the reply is short
		for _, reply := range []string{"", "0123456789abcdef0"} {
			rw := bufio.NewReadWriter(bufio.NewReader(strings.NewReader(reply)), bufio.NewWriter(io.Discard))
			if err := cbcsDecryptRaw(bytes.Clone(data), rw, c.crypt, c.skip); err == nil {
				t.Errorf("%s: a %d byte reply reported success", name, len(reply))
			}
		}
	}
	if err := cbcsStripeDecrypt(make([]byte, 8), nil, 16, 144); err != nil {
		t.Errorf("a sample under one block needs no decryptor: %v", err)
	}
	broken := bufio.NewReadWriter(bufio.NewReader(strings.NewReader("")), bufio.NewWriterSize(&cutWriter{}, 16))
	samples := []mp4.FullSample{{Data: bytes.Clone(data)}}
	tenc := &mp4.TencBox{}
	if err := cbcsDecryptSamples(samples, broken, tenc, &mp4.SencBox{}); err == nil {
		t.Error("samples: success over a broken connection")
	}
	broken = bufio.NewReadWriter(bufio.NewReader(strings.NewReader("")), bufio.NewWriterSize(&cutWriter{}, 16))
	subs := []mp4.SubSamplePattern{{BytesOfClearData: 2, BytesOfProtectedData: 320}}
	if err := cbcsDecryptSample(bytes.Clone(data), broken, subs, tenc); err == nil {
		t.Error("subsamples: success over a broken connection")
	}
}

func TestKeySelectionWriteFailures(t *testing.T) {
	if err := SendString(&cutWriter{}, "x"); err == nil {
		t.Error("length byte failure lost")
	}
	if err := SendString(&cutWriter{1}, "xyz"); err == nil {
		t.Error("string failure lost")
	}
	if err := SendString(io.Discard, strings.Repeat("x", 256)); err == nil {
		t.Error("a 256 byte string cannot be framed")
	}
	if err := SwitchKeys(&cutWriter{}); err == nil {
		t.Error("switch failure lost")
	}
}

func TestTruncatedAndMisorderedStreams(t *testing.T) {
	box := func(name string, payload int) []byte { return makeBox(name, make([]byte, payload)) }
	free := box("free", 0)
	if _, _, err := ReadInitSegment(bytes.NewReader(bytes.Repeat(free, 70))); err == nil {
		t.Error("no moov after many boxes accepted")
	}
	whole := box("ftyp", 8)
	for _, cut := range [][]byte{whole[:3], whole[:10]} {
		if _, _, err := ReadInitSegment(bytes.NewReader(cut)); err == nil {
			t.Errorf("init cut to %d bytes accepted", len(cut))
		}
		if frag, _, err := ReadNextFragment(bytes.NewReader(cut), 0); err == nil && frag != nil {
			t.Errorf("fragment from %d bytes", len(cut))
		}
	}
	if _, _, err := ReadNextFragment(bytes.NewReader(box("mdat", 4)), 0); err == nil {
		t.Error("mdat without moof accepted")
	}
	// boxes between fragments are skipped
	if frag, _, err := ReadNextFragment(bytes.NewReader(box("free", 4)), 0); frag != nil || (err != nil && err != io.EOF) {
		t.Errorf("free only: %v %v", frag, err)
	}
}
