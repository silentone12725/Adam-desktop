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

// initCase is an init segment (ftyp + moov) read with ReadInitSegment, then SanitizeInit and encoded again.
type initCase struct {
	streamCase
	Init *initRec `json:"init,omitempty"` // absent when ReadInitSegment failed
}

type initRec struct {
	Offset      uint64 `json:"offset"`
	SanitizeErr bool   `json:"sanitize_err"`
	Out         string `json:"out"` // hex of the whole init after SanitizeInit
	EncErr      bool   `json:"enc_err,omitempty"`
}

func recordInit(in []byte) initCase {
	c := initCase{streamCase: recordStream(in)}
	init, off, err := ReadInitSegment(bytes.NewReader(in))
	if err != nil {
		return c
	}
	rec := &initRec{Offset: off, SanitizeErr: SanitizeInit(init) != nil}
	var out bytes.Buffer
	if err := init.Encode(&out); err != nil {
		rec.EncErr = true
	} else {
		rec.Out = hex.EncodeToString(out.Bytes())
	}
	c.Init = rec
	return c
}

// builtInits are init segments made with the fork's own builders, with seeded variation.
func builtInits() [][]byte {
	r := rand.New(rand.NewSource(20260402))
	names := []string{"alac", "enca", "mp4a", "ec-3", "ac-3", "zzzz", "Opus", "mha1"}
	var out [][]byte
	enc := func(init *mp4.InitSegment) {
		var b bytes.Buffer
		if err := init.Encode(&b); err == nil {
			out = append(out, b.Bytes())
		}
	}
	for i := 0; i < 700; i++ {
		init := mp4.CreateEmptyInit()
		for n := r.Intn(4); n > 0; n-- {
			kind := []string{"audio", "audio", "audio", "video"}[r.Intn(4)]
			init.AddEmptyTrack(uint32(8000+r.Intn(90000)), kind, []string{"und", "eng", "sv"}[r.Intn(3)])
		}
		for _, trak := range init.Moov.Traks {
			stsd := trak.Mdia.Minf.Stbl.Stsd
			for e := r.Intn(4); e > 0; e-- {
				var child mp4.Box
				switch r.Intn(3) {
				case 0:
					child = mp4.CreateUnknownBox("alac", 8+12, bytes.Repeat([]byte{byte(r.Intn(256))}, 12))
				case 1:
					child = mp4.CreateUnknownBox("zzzz", 8+3, []byte{1, 2, 3})
				}
				stsd.AddChild(mp4.CreateAudioSampleEntryBox(names[r.Intn(len(names))], uint16(1+r.Intn(8)), uint16(8*(1+r.Intn(4))), uint16(8000*(1+r.Intn(12))), child))
			}
			if r.Intn(5) == 0 {
				trak.Tkhd.Version = 1
				trak.Tkhd.Duration = uint64(r.Int63())
			}
			if r.Intn(5) == 0 {
				trak.Mdia.Mdhd.Version = 1
				trak.Mdia.Mdhd.Duration = uint64(r.Int63())
			}
		}
		if r.Intn(5) == 0 {
			init.Moov.Mvhd.Version = 1
			init.Moov.Mvhd.Duration = uint64(r.Int63())
		}
		if r.Intn(4) == 0 {
			var kept []mp4.Box
			for _, c := range init.Moov.Children {
				if c.Type() != "mvex" {
					kept = append(kept, c)
				}
			}
			init.Moov.Children, init.Moov.Mvex = kept, nil
		}
		enc(init)
	}
	return out
}

func damage(r *rand.Rand, in []byte) [][]byte {
	var out [][]byte
	if len(in) < 12 {
		return nil
	}
	out = append(out, in[:r.Intn(len(in))])
	d := append([]byte(nil), in...)
	// corrupt a box header size or type, not leaf contents
	// Only boxes the Rust port models are damaged: it passes the others through by their header size, where the
	// fork decodes each by what it understands, so a corrupt header inside one reads differently (see
	// engine-rs/docs/phase2-mp4.md).
	modelled := map[string]bool{"ftyp": true, "moov": true, "mvhd": true, "trak": true, "tkhd": true, "mdia": true, "mdhd": true, "minf": true, "stbl": true, "stsd": true, "mvex": true, "trex": true, "enca": true, "mp4a": true, "ec-3": true, "ac-3": true, "Opus": true, "mha1": true}
	var walk func(lo, hi int) []int
	walk = func(lo, hi int) []int {
		var spots []int
		for i := lo; i+8 <= hi; {
			sz := int(binary.BigEndian.Uint32(d[i:]))
			if sz < 8 || i+sz > hi {
				break
			}
			name := string(d[i+4 : i+8])
			if modelled[name] {
				spots = append(spots, i)
			}
			switch name {
			case "moov", "trak", "mdia", "minf", "stbl", "mvex":
				spots = append(spots, walk(i+8, i+sz)...)
			case "stsd":
				spots = append(spots, walk(i+16, i+sz)...)
			}
			i += sz
		}
		return spots
	}
	if spots := walk(0, len(d)); len(spots) > 0 {
		d[spots[r.Intn(len(spots))]+r.Intn(8)] = byte(r.Intn(256))
	}
	out = append(out, d)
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

	r := rand.New(rand.NewSource(20260403))
	var inits []any
	for _, b := range builtInits() {
		inits = append(inits, recordInit(b))
		for _, d := range damage(r, b) {
			inits = append(inits, recordInit(d))
		}
	}
	gzJSONL(t, "init", inits)
}
