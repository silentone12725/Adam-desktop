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

// ── encryption boxes ────────────────────────────────────────────────────────────────────────

func vf(version byte, flags uint32) []byte { return be32(uint32(version)<<24 | flags) }

func cat(parts ...[]byte) []byte {
	var out []byte
	for _, p := range parts {
		out = append(out, p...)
	}
	return out
}

func genFrma(r *rand.Rand) []byte {
	return rawBox("frma", []byte([]string{"alac", "mp4a", "ec-3", "avc1"}[r.Intn(4)]))
}

func genSchm(r *rand.Rand) []byte {
	flags := []uint32{0, 0, 1}[r.Intn(3)]
	b := cat(vf(0, flags), []byte([]string{"cbcs", "cenc", "cbc1", "cens"}[r.Intn(4)]), be32(0x00010000))
	if flags&1 != 0 {
		b = cat(b, []byte("http://x.test/s"), []byte{0})
	}
	return rawBox("schm", b)
}

func genTenc(r *rand.Rand) []byte {
	ver := byte(r.Intn(2))
	prot, iv := byte(r.Intn(2)), []byte{0, 8, 16}[r.Intn(3)]
	b := cat(vf(ver, 0), []byte{0, byte(r.Intn(256))}, []byte{prot, iv}, randPayload16(r))
	if prot == 1 && iv == 0 {
		n := []int{8, 16}[r.Intn(2)]
		b = cat(b, []byte{byte(n)}, bytes.Repeat([]byte{byte(r.Intn(256))}, n))
	}
	return rawBox("tenc", b)
}

func randPayload16(r *rand.Rand) []byte {
	b := make([]byte, 16)
	r.Read(b)
	return b
}

func genSinf(r *rand.Rand) []byte {
	parts := [][]byte{genFrma(r)}
	if r.Intn(8) != 0 {
		parts = append(parts, genSchm(r))
	}
	if r.Intn(8) != 0 {
		parts = append(parts, rawBox("schi", genTenc(r)))
	}
	return rawBox("sinf", cat(parts...))
}

// genEncaSinf is a sinf where a stream has one: in an enca sample entry in a moov. Read on its own, or in a
// top-level enca, the fork decodes the boxes from the stream rather than from a slice, a different and more
// forgiving path that the engine never takes for a moov.
func genEncaSinf(r *rand.Rand) []byte {
	entry := rawBox("enca", cat(make([]byte, 6), be16(1), make([]byte, 8), be16(2), be16(16), make([]byte, 4), be32(44100<<16), genSinf(r)))
	stsd := rawBox("stsd", cat(vf(0, 0), be32(1), entry))
	return rawBox("moov", rawBox("trak", rawBox("mdia", rawBox("minf", rawBox("stbl", stsd)))))
}

func genPssh(r *rand.Rand) []byte {
	ver := byte(r.Intn(2))
	b := cat(vf(ver, 0), randPayload16(r))
	if ver > 0 {
		n := r.Intn(3)
		b = cat(b, be32(uint32(n)))
		for i := 0; i < n; i++ {
			b = cat(b, randPayload16(r))
		}
	}
	d := randPayload(r, 40)
	return rawBox("pssh", cat(b, be32(uint32(len(d))), d))
}

func genSbgp(r *rand.Rand) []byte {
	ver := byte(r.Intn(2))
	b := cat(vf(ver, 0), []byte([]string{"seig", "seam", "roll", "rap ", "zzzz"}[r.Intn(5)]))
	if ver == 1 {
		b = cat(b, be32(uint32(r.Intn(5))))
	}
	n := r.Intn(4)
	b = cat(b, be32(uint32(n)))
	for i := 0; i < n; i++ {
		b = cat(b, be32(uint32(r.Intn(100))), be32(uint32(65536+r.Intn(3))))
	}
	return rawBox("sbgp", b)
}

func genSgpd(r *rand.Rand) []byte {
	ver := byte(r.Intn(3))
	typ := []string{"seig", "seam", "roll", "rap ", "alst", "zzzz"}[r.Intn(6)]
	entry := func() []byte {
		switch typ {
		case "seig":
			prot, iv := byte(r.Intn(2)), []byte{0, 8, 16}[r.Intn(3)]
			e := cat([]byte{0, byte(r.Intn(256)), prot, iv}, randPayload16(r))
			if prot == 1 && iv == 0 {
				e = cat(e, []byte{8}, bytes.Repeat([]byte{7}, 8))
			}
			return e
		case "roll":
			return []byte{0xff, byte(r.Intn(256))}
		case "rap ":
			return []byte{byte(r.Intn(256))}
		case "alst":
			return cat(be16(uint16(r.Intn(3))), be16(1)) // roll count, first output sample; rest filled below
		}
		return randPayload(r, 12)
	}
	n := r.Intn(3)
	b := cat(vf(ver, 0), []byte(typ))
	var defLen uint32
	entries := make([][]byte, n)
	for i := range entries {
		entries[i] = entry()
		if typ == "alst" {
			cnt := int(binary.BigEndian.Uint16(entries[i]))
			for k := 0; k < cnt; k++ {
				entries[i] = cat(entries[i], be32(uint32(k)))
			}
		}
	}
	if ver >= 1 {
		if n > 0 && r.Intn(2) == 0 {
			defLen = uint32(len(entries[0]))
			for _, e := range entries {
				if len(e) != int(defLen) {
					defLen = 0
				}
			}
		}
		b = cat(b, be32(defLen))
	}
	if ver >= 2 {
		b = cat(b, be32(uint32(r.Intn(3))))
	}
	b = cat(b, be32(uint32(n)))
	for _, e := range entries {
		if ver >= 1 && defLen == 0 {
			b = cat(b, be32(uint32(len(e))))
		}
		b = cat(b, e)
	}
	return rawBox("sgpd", b)
}

func be16(v uint16) []byte { b := make([]byte, 2); binary.BigEndian.PutUint16(b, v); return b }

func genSaiz(r *rand.Rand) []byte {
	flags := []uint32{0, 0, 1}[r.Intn(3)]
	b := vf(0, flags)
	if flags&1 != 0 {
		b = cat(b, []byte("cenc"), be32(0))
	}
	def := byte(r.Intn(3) * 8)
	n := r.Intn(6)
	b = cat(b, []byte{def}, be32(uint32(n)))
	if def == 0 {
		b = cat(b, randPayload(r, n)[:0], bytes.Repeat([]byte{byte(r.Intn(40))}, n))
	}
	return rawBox("saiz", b)
}

func genSaio(r *rand.Rand) []byte {
	ver := byte(r.Intn(2))
	flags := []uint32{0, 0, 1}[r.Intn(3)]
	b := vf(ver, flags)
	if flags&1 != 0 {
		b = cat(b, []byte("cenc"), be32(0))
	}
	n := r.Intn(3)
	b = cat(b, be32(uint32(n)))
	for i := 0; i < n; i++ {
		if ver == 0 {
			b = cat(b, be32(uint32(r.Intn(1000))))
		} else {
			b = cat(b, be64(uint64(r.Intn(1000))))
		}
	}
	return rawBox("saio", b)
}

func genSenc(r *rand.Rand) []byte {
	n := r.Intn(4)
	sub := r.Intn(2) == 0
	flags := uint32(0)
	if sub {
		flags = 2
	}
	iv := []int{0, 8, 16}[r.Intn(3)]
	b := cat(vf(0, flags), be32(uint32(n)))
	for i := 0; i < n; i++ {
		b = cat(b, bytes.Repeat([]byte{byte(i + 1)}, iv))
		if sub {
			k := r.Intn(3)
			b = cat(b, be16(uint16(k)))
			for j := 0; j < k; j++ {
				b = cat(b, be16(uint16(r.Intn(50))), be32(uint32(r.Intn(5000)*16)))
			}
		}
	}
	return rawBox("senc", b)
}

func encBoxStreams() [][]byte {
	r := rand.New(rand.NewSource(20260404))
	gens := []func(*rand.Rand) []byte{genFrma, genSchm, genTenc, genEncaSinf, genPssh, genSbgp, genSgpd, genSaiz, genSaio, genSenc}
	var out [][]byte
	for _, g := range gens {
		for i := 0; i < 220; i++ {
			b := g(r)
			out = append(out, b)
			// damage: flip a byte, change the size, or cut it
			d := append([]byte(nil), b...)
			if p := r.Intn(len(d)); !growsACount(b, p, byte(r.Intn(256))) {
				d[p] = byte(r.Intn(256))
			}
			out = append(out, d)
			out = append(out, b[:r.Intn(len(b))])
			e := append([]byte(nil), b...)
			copy(e[:4], be32(uint32(len(b)+[]int{-3, 4, 9}[r.Intn(3)])))
			out = append(out, e)
		}
	}
	return out
}

// growsACount reports whether putting v at position p of b turns a small 32-bit window into a huge one: that is how
// a corrupt entry count would look, and the fork then loops or allocates for billions of entries (it cannot
// serve as an oracle there, and a real stream never has one).
func growsACount(b []byte, p int, v byte) bool {
	d := append([]byte(nil), b...)
	d[p] = v
	for w := p - 3; w <= p; w++ {
		if w < 0 || w+4 > len(b) {
			continue
		}
		if binary.BigEndian.Uint32(d[w:]) > 1<<20 && binary.BigEndian.Uint32(b[w:]) <= 1<<20 {
			return true
		}
	}
	return false
}

type sencParse struct {
	IVSize int    `json:"iv_size"`
	OK     bool   `json:"ok"`
	Out    string `json:"out,omitempty"`
	Got    int    `json:"got_iv_size"`
	Ready  bool   `json:"was_unparsed"`
}

type sencCase struct {
	streamCase
	Parse []sencParse `json:"parse,omitempty"`
}

func recordSenc(in []byte) sencCase {
	c := sencCase{streamCase: recordStream(in)}
	for _, ivs := range []int{0, 8, 16} {
		box, err := mp4.DecodeBox(0, bytes.NewReader(in))
		if err != nil {
			return c
		}
		senc, ok := box.(*mp4.SencBox)
		if !ok {
			return c
		}
		rec := sencParse{IVSize: ivs, Ready: senc.ReadButNotParsed()}
		if senc.SampleCount > 100000 {
			continue
		}
		if err := senc.ParseReadBox(byte(ivs), nil); err == nil {
			rec.OK = true
			var out bytes.Buffer
			if err := senc.Encode(&out); err == nil {
				rec.Out = hex.EncodeToString(out.Bytes())
			}
			rec.Got = senc.GetPerSampleIVSize()
		}
		c.Parse = append(c.Parse, rec)
	}
	return c
}

// ── init segments with encryption ───────────────────────────────────────────────────────────

type transformCase struct {
	streamCase
	Init *transformRec `json:"init,omitempty"`
}

type transformRec struct {
	Panic  bool                `json:"panic,omitempty"` // the fork dereferenced a missing box; only Err is meaningful
	Err    bool                `json:"err"`
	Tracks map[string]trackRec `json:"tracks"`
	Out    string              `json:"out"` // the init encoded after TransformInit
}

type trackRec struct {
	Sinf string `json:"sinf,omitempty"` // hex of the sinf, if any
	Trex string `json:"trex,omitempty"` // hex of the trex, if any
}

func recordTransform(in []byte) transformCase {
	c := transformCase{streamCase: recordStream(in)}
	init, _, err := ReadInitSegment(bytes.NewReader(in))
	if err != nil {
		return c
	}
	_ = SanitizeInit(init)
	if init.Moov == nil || init.Moov.Mvex == nil {
		return c // the Go code would panic here; the engine always sanitises first
	}
	rec := &transformRec{Tracks: map[string]trackRec{}}
	func() {
		defer func() {
			if recover() != nil {
				rec.Err, rec.Panic = true, true
			}
		}()
		tracks, err := TransformInit(init)
		rec.Err = err != nil
		for id, ti := range tracks {
			tr := trackRec{}
			if ti.Sinf != nil {
				var b bytes.Buffer
				_ = ti.Sinf.Encode(&b)
				tr.Sinf = hex.EncodeToString(b.Bytes())
			}
			if ti.Trex != nil {
				var b bytes.Buffer
				_ = ti.Trex.Encode(&b)
				tr.Trex = hex.EncodeToString(b.Bytes())
			}
			rec.Tracks[fmt.Sprint(id)] = tr
		}
	}()
	var out bytes.Buffer
	_ = init.Encode(&out)
	rec.Out = hex.EncodeToString(out.Bytes())
	c.Init = rec
	return c
}

// encryptedInits builds init segments whose tracks carry enca entries with sinf boxes, plus stbl sample groups
// and moov pssh boxes.
func encryptedInits() [][]byte {
	r := rand.New(rand.NewSource(20260405))
	var out [][]byte
	for i := 0; i < 600; i++ {
		init := mp4.CreateEmptyInit()
		for n := 1 + r.Intn(2); n > 0; n-- {
			init.AddEmptyTrack(44100, "audio", "und")
		}
		for _, trak := range init.Moov.Traks {
			stbl := trak.Mdia.Minf.Stbl
			stsd := stbl.Stsd
			for e := 1 + r.Intn(2); e > 0; e-- {
				name := []string{"enca", "enca", "enca", "alac", "mp4a", "ec-3"}[r.Intn(6)]
				var kids []mp4.Box
				if name == "enca" {
					sinfs := 1
					switch r.Intn(10) {
					case 0:
						sinfs = 0
					case 1:
						sinfs = 2
					}
					for k := 0; k < sinfs; k++ {
						b, _ := mp4.DecodeBox(0, bytes.NewReader(genSinf(r)))
						kids = append(kids, b)
					}
				}
				entry := mp4.CreateAudioSampleEntryBox(name, 2, 16, 44100, mp4.CreateUnknownBox("alac", 8+4, []byte{1, 2, 3, 4}))
				for _, k := range kids {
					entry.AddChild(k)
				}
				stsd.AddChild(entry)
			}
			for g := r.Intn(4); g > 0; g-- {
				var gen func(*rand.Rand) []byte = genSbgp
				if r.Intn(2) == 0 {
					gen = genSgpd
				}
				b, err := mp4.DecodeBox(0, bytes.NewReader(gen(r)))
				if err == nil {
					stbl.AddChild(b)
				}
			}
		}
		for p := r.Intn(3); p > 0; p-- {
			b, _ := mp4.DecodeBox(0, bytes.NewReader(genPssh(r)))
			init.Moov.AddChild(b)
		}
		if r.Intn(6) == 0 {
			var kept []mp4.Box
			for _, c := range init.Moov.Children {
				if c.Type() != "mvex" {
					kept = append(kept, c)
				}
			}
			init.Moov.Children, init.Moov.Mvex = kept, nil
		}
		var b bytes.Buffer
		if err := init.Encode(&b); err == nil {
			out = append(out, b.Bytes())
		}
	}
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

	var enc []any
	for _, b := range encBoxStreams() {
		if len(b) >= 8 && string(b[4:8]) == "senc" {
			enc = append(enc, recordSenc(b))
		} else {
			enc = append(enc, recordStream(b))
		}
	}
	gzJSONL(t, "encboxes", enc)

	var tr []any
	for _, b := range encryptedInits() {
		tr = append(tr, recordTransform(b))
		for _, d := range damage(r, b) {
			tr = append(tr, recordTransform(d))
		}
	}
	gzJSONL(t, "transform", tr)
}
