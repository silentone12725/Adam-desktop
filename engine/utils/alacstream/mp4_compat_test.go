package alacstream

// Cross-engine oracle for the MP4 layer (engine-rs/crates/mp4): ADAM_COMPAT_WRITE=<dir> go test
// ./utils/alacstream -run TestMP4CompatWrite writes <dir>/mp4/*.jsonl.gz, recording what the mp4ff fork makes
// of generated and damaged box streams. The Rust port must agree on every case.

import (
	"bytes"
	"compress/gzip"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math/rand"
	"os"
	"path/filepath"
	"testing"

	"github.com/itouakirai/mp4ff/mp4"
)

type boxRec struct {
	Type string `json:"type"` // hex of the four type bytes
	Size uint64 `json:"size"`
	Enc  string `json:"enc"` // hex of the box encoded again; empty when Encode failed
	EncE bool   `json:"enc_err,omitempty"`
}

// streamCase is a byte stream read box by box with DecodeBox until it stops.
type streamCase struct {
	In    string   `json:"in"` // base64
	Boxes []boxRec `json:"boxes"`
	End   string   `json:"end"` // eof | unexpected-eof | error
}

func classify(err error) string {
	switch {
	case err == io.EOF:
		return "eof"
	case errors.Is(err, io.ErrUnexpectedEOF):
		return "unexpected-eof"
	}
	return "error"
}

func recordStream(in []byte) streamCase {
	c := streamCase{In: base64.StdEncoding.EncodeToString(in), Boxes: []boxRec{}}
	r := bytes.NewReader(in)
	var offset uint64
	for len(c.Boxes) < 64 {
		box, err := mp4.DecodeBox(offset, r)
		if err != nil {
			c.End = classify(err)
			return c
		}
		rec := boxRec{Type: hex.EncodeToString([]byte(box.Type())), Size: box.Size()}
		var out bytes.Buffer
		if err := box.Encode(&out); err != nil {
			rec.EncE = true
		} else {
			rec.Enc = hex.EncodeToString(out.Bytes())
		}
		c.Boxes = append(c.Boxes, rec)
		offset += box.Size()
	}
	c.End = "limit"
	return c
}

func be32(v uint32) []byte { b := make([]byte, 4); binary.BigEndian.PutUint32(b, v); return b }
func be64(v uint64) []byte { b := make([]byte, 8); binary.BigEndian.PutUint64(b, v); return b }

// rawBox is a box with a normal header.
func rawBox(typ string, payload []byte) []byte {
	return append(append(be32(uint32(8+len(payload))), typ...), payload...)
}

func largeBox(typ string, payload []byte) []byte {
	b := append(be32(1), typ...)
	b = append(b, be64(uint64(16+len(payload)))...)
	return append(b, payload...)
}

func gzJSONL(t *testing.T, name string, v []any) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	var buf bytes.Buffer
	zw := gzip.NewWriter(&buf)
	enc := json.NewEncoder(zw)
	for _, c := range v {
		if err := enc.Encode(c); err != nil {
			t.Fatal(err)
		}
	}
	zw.Close()
	if err := os.MkdirAll(filepath.Join(dir, "mp4"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "mp4", name+".jsonl.gz"), buf.Bytes(), 0o644); err != nil {
		t.Fatal(err)
	}
	fmt.Println("wrote", len(v), "cases to", name, "bytes:", buf.Len())
}

func randPayload(r *rand.Rand, max int) []byte {
	b := make([]byte, r.Intn(max+1))
	r.Read(b)
	return b
}

// framingStreams: sequences of ftyp, free, skip, mdat and unregistered boxes, plain and damaged.
func framingStreams() [][]byte {
	r := rand.New(rand.NewSource(20260401))
	unknown := []string{"zzzz", "wide", "abcd", "\xa9xyz", "ab\x00d", "Q\xffRS"}
	var out [][]byte
	one := func() []byte {
		switch r.Intn(7) {
		case 0:
			return rawBox("ftyp", append(append([]byte("isom"), be32(512)...), "isomiso2avc1mp41"[:4*r.Intn(5)]...))
		case 1:
			return rawBox("free", randPayload(r, 20))
		case 2:
			return rawBox("skip", randPayload(r, 20))
		case 3:
			return rawBox("mdat", randPayload(r, 200))
		case 4:
			return largeBox("mdat", randPayload(r, 50))
		case 5:
			return largeBox(unknown[r.Intn(len(unknown))], randPayload(r, 30))
		}
		return rawBox(unknown[r.Intn(len(unknown))], randPayload(r, 60))
	}
	for i := 0; i < 1200; i++ {
		var s []byte
		for n := 1 + r.Intn(5); n > 0; n-- {
			s = append(s, one()...)
		}
		out = append(out, s)
		// damaged copies
		if len(s) > 0 {
			cut := r.Intn(len(s))
			out = append(out, s[:cut])
			d := append([]byte(nil), s...)
			d[r.Intn(len(d))] = byte(r.Intn(256))
			out = append(out, d)
			d2 := append([]byte(nil), s...)
			if len(d2) >= 4 {
				copy(d2[:4], be32([]uint32{0, 1, 2, 7, 8, 9, 0xffffffff, uint32(len(s)) + 5}[r.Intn(8)]))
			}
			out = append(out, d2)
		}
	}
	out = append(out, nil, []byte{0}, []byte{0, 0, 0, 8}, []byte{0, 0, 0, 8, 'f', 'r', 'e', 'e'}, []byte{0, 0, 0, 1, 'm', 'd', 'a', 't'},
		append(be32(1), append([]byte("mdat"), be64(15)...)...), append(be32(1), append([]byte("mdat"), be64(16)...)...),
		append(be32(1), append([]byte("mdat"), be64(0xffffffffff)...)...), append(be32(1), []byte("mdat\x00\x00\x00")...),
		rawBox("free", nil), rawBox("ftyp", nil), rawBox("ftyp", []byte("abc")))
	return out
}

func TestMP4CompatWrite(t *testing.T) {
	if os.Getenv("ADAM_COMPAT_WRITE") == "" {
		t.Skip("ADAM_COMPAT_WRITE not set")
	}
	var framing []any
	for _, s := range framingStreams() {
		framing = append(framing, recordStream(s))
	}
	gzJSONL(t, "framing", framing)
}
