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
		extraLeaves(r, init)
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

// extraLeaves adds the leaf boxes of the second tier to an init segment: an edit list, sync samples,
// composition offsets and 64-bit chunk offsets in each track, a bitrate box in each sample entry, and a movie
// extends header.
func extraLeaves(r *rand.Rand, init *mp4.InitSegment) {
	dec := func(b []byte) mp4.Box {
		box, err := mp4.DecodeBox(0, bytes.NewReader(b))
		if err != nil {
			panic(err)
		}
		return box
	}
	for _, trak := range init.Moov.Traks {
		if r.Intn(2) == 0 {
			ver := byte(r.Intn(2))
			elst := cat(vf(ver, 0), be32(1))
			if ver == 1 {
				elst = cat(elst, be64(1000), be64(0))
			} else {
				elst = cat(elst, be32(1000), be32(0))
			}
			elst = cat(elst, be16(1), be16(0))
			trak.AddChild(dec(rawBox("edts", rawBox("elst", elst))))
		}
		stbl := trak.Mdia.Minf.Stbl
		if r.Intn(2) == 0 {
			stbl.AddChild(dec(rawBox("stss", cat(vf(0, 0), be32(2), be32(1), be32(5)))))
		}
		if r.Intn(2) == 0 {
			stbl.AddChild(dec(rawBox("ctts", cat(vf(1, 0), be32(2), be32(3), be32(0xfffffffe), be32(1), be32(7)))))
		}
		if r.Intn(3) == 0 {
			stbl.AddChild(dec(rawBox("co64", cat(vf(0, 0), be32(1), be64(1<<33)))))
		}
		for _, e := range stbl.Stsd.Children {
			if a, ok := e.(*mp4.AudioSampleEntryBox); ok && r.Intn(2) == 0 {
				a.AddChild(dec(rawBox("btrt", cat(be32(1), be32(2), be32(3)))))
			}
		}
	}
	if r.Intn(2) == 0 && init.Moov.Mvex != nil {
		ver := r.Intn(2)
		if ver == 0 {
			init.Moov.Mvex.AddChild(dec(rawBox("mehd", cat(vf(0, 0), be32(9000)))))
		} else {
			init.Moov.Mvex.AddChild(dec(rawBox("mehd", cat(vf(1, 0), be64(9000)))))
		}
	}
}

func damage(r *rand.Rand, in []byte) [][]byte {
	var out [][]byte
	if len(in) < 12 {
		return nil
	}
	out = append(out, in[:r.Intn(len(in))])
	d := append([]byte(nil), in...)
	// corrupt a box header size or type, not leaf contents
	// Only boxes the Rust port models are damaged: it passes the others (esds, dac3, udta, ...) through by their
	// header size, where the fork decodes each by what it understands, so a corrupt header inside one reads
	// differently (see engine-rs/docs/phase2-mp4.md).
	modelled := map[string]bool{"ftyp": true, "moov": true, "mvhd": true, "trak": true, "tkhd": true, "mdia": true, "mdhd": true, "minf": true, "stbl": true, "stsd": true, "mvex": true, "trex": true, "enca": true, "mp4a": true, "ec-3": true, "ac-3": true, "Opus": true, "mha1": true,
		"hdlr": true, "smhd": true, "vmhd": true, "dinf": true, "dref": true, "url ": true, "stts": true, "stsc": true, "stsz": true, "stco": true,
		"edts": true, "elst": true, "stss": true, "ctts": true, "co64": true, "btrt": true, "mehd": true}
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
			case "moov", "trak", "mdia", "minf", "stbl", "mvex", "dinf", "edts":
				spots = append(spots, walk(i+8, i+sz)...)
			case "stsd", "dref":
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

// genTrakTree is a whole trak, which a stream never has at the top level but which the fork reads child by child
// from the stream when it does (the path of DecodeBox for trak, mdia, minf, stbl, stsd, dinf, dref, mvex, sinf,
// schi and traf, and for a top-level sample entry).
func genTrakTree(r *rand.Rand) []byte {
	init := mp4.CreateEmptyInit()
	init.AddEmptyTrack(uint32(8000+r.Intn(40000)), []string{"audio", "audio", "video"}[r.Intn(3)], "und")
	stsd := init.Moov.Trak.Mdia.Minf.Stbl.Stsd
	for e := r.Intn(3); e > 0; e-- {
		stsd.AddChild(mp4.CreateAudioSampleEntryBox([]string{"mp4a", "enca", "alac", "ec-3"}[r.Intn(4)], 2, 16, 44100, mp4.CreateUnknownBox("alac", 8+4, []byte{1, 2, 3, 4})))
	}
	var b bytes.Buffer
	_ = init.Moov.Trak.Encode(&b)
	return b.Bytes()
}

func genMvexTree(r *rand.Rand) []byte {
	m := mp4.NewMvexBox()
	for i := r.Intn(3); i >= 0; i-- {
		m.AddChild(mp4.CreateTrex(uint32(1 + i)))
	}
	var b bytes.Buffer
	_ = m.Encode(&b)
	return b.Bytes()
}

func genDinfTree(r *rand.Rand) []byte {
	d := &mp4.DinfBox{}
	d.AddChild(mp4.CreateDref())
	var b bytes.Buffer
	_ = d.Encode(&b)
	return b.Bytes()
}

// genTrafTop is a traf with tfhd, tfdt and a run, standing alone.
func genTrafTop(r *rand.Rand) []byte {
	frag := genFragment(r)
	// the traf starts after moof (8) + mfhd (16)
	if len(frag) > 24+8 && string(frag[28:32]) == "traf" {
		return frag[24 : 24+binary.BigEndian.Uint32(frag[24:])]
	}
	return rawBox("traf", genTfhd(r, 1))
}

func genEncaTop(r *rand.Rand) []byte {
	return rawBox("enca", cat(make([]byte, 6), be16(1), make([]byte, 8), be16(2), be16(16), make([]byte, 4), be32(44100<<16), genSinf(r)))
}

func encBoxStreams() [][]byte {
	r := rand.New(rand.NewSource(20260404))
	gens := []func(*rand.Rand) []byte{genFrma, genSchm, genTenc, genEncaSinf, genSinf, genTrakTree, genMvexTree, genDinfTree, genTrafTop, genEncaTop, genPssh, genSbgp, genSgpd, genSaiz, genSaio, genSenc}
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

// ── fragments ───────────────────────────────────────────────────────────────────────────────

func genTfhd(r *rand.Rand, trackID uint32) []byte {
	flags := uint32(0x20000)
	b := be32(trackID)
	if r.Intn(5) == 0 {
		flags |= 1
		b = cat(b, be64(uint64(r.Intn(100))))
	}
	if r.Intn(3) == 0 {
		flags |= 2
		b = cat(b, be32(1))
	}
	if r.Intn(2) == 0 {
		flags |= 8
		b = cat(b, be32(uint32(1024*(1+r.Intn(4)))))
	}
	if r.Intn(3) == 0 {
		flags |= 0x10
		b = cat(b, be32(uint32(4*(1+r.Intn(8)))))
	}
	if r.Intn(3) == 0 {
		flags |= 0x20
		b = cat(b, be32(0x02000000))
	}
	return rawBox("tfhd", cat(vf(0, flags), b))
}

type trunSpec struct {
	flags   uint32
	version byte
	samples [][4]uint32 // flags, dur, size, cto
	first   uint32
}

func genTrun(r *rand.Rand, tfhdHasSize bool) trunSpec {
	t := trunSpec{version: byte(r.Intn(2)), flags: 1}
	if r.Intn(4) == 0 {
		t.flags |= 4
		t.first = 0x02000000
	}
	if r.Intn(2) == 0 {
		t.flags |= 0x100
	}
	if r.Intn(4) != 0 || !tfhdHasSize {
		t.flags |= 0x200
	}
	if r.Intn(3) == 0 {
		t.flags |= 0x400
	}
	if r.Intn(4) == 0 {
		t.flags |= 0x800
	}
	if r.Intn(10) == 0 {
		t.flags &^= 1
	}
	n := r.Intn(18)
	if r.Intn(4) == 0 {
		n = 16
	}
	for i := 0; i < n; i++ {
		t.samples = append(t.samples, [4]uint32{uint32(r.Intn(2)) * 0x02000000, uint32(1024 * (1 + r.Intn(3))), uint32(8 * (1 + r.Intn(6))), uint32(r.Intn(3))})
	}
	return t
}

func (t trunSpec) bytes(dataOffset int32) []byte {
	b := cat(vf(t.version, t.flags), be32(uint32(len(t.samples))))
	if t.flags&1 != 0 {
		b = cat(b, be32(uint32(dataOffset)))
	}
	if t.flags&4 != 0 {
		b = cat(b, be32(t.first))
	}
	for _, s := range t.samples {
		if t.flags&0x100 != 0 {
			b = cat(b, be32(s[1]))
		}
		if t.flags&0x200 != 0 {
			b = cat(b, be32(s[2]))
		}
		if t.flags&0x400 != 0 {
			b = cat(b, be32(s[0]))
		}
		if t.flags&0x800 != 0 {
			b = cat(b, be32(s[3]))
		}
	}
	return rawBox("trun", b)
}

func (t trunSpec) dataSize(defSize uint32) int {
	n := 0
	for _, s := range t.samples {
		if t.flags&0x200 != 0 {
			n += int(s[2])
		} else {
			n += int(defSize)
		}
	}
	return n
}

// genFragment is a moof (mfhd, one traf with tfhd, tfdt, runs and maybe encryption boxes, maybe a pssh) and an mdat.
func genFragment(r *rand.Rand) []byte {
	trackID := uint32(1 + r.Intn(2))
	tfhd := genTfhd(r, trackID)
	tfhdHasSize := binary.BigEndian.Uint32(tfhd[8:])&0x10 != 0
	var defSize uint32
	if tfhdHasSize {
		// the default size field is the last-but-optional one; recover it by parsing the flags again
		flags := binary.BigEndian.Uint32(tfhd[8:]) & 0xffffff
		off := 16
		if flags&1 != 0 {
			off += 8
		}
		if flags&2 != 0 {
			off += 4
		}
		if flags&8 != 0 {
			off += 4
		}
		defSize = binary.BigEndian.Uint32(tfhd[off:])
	}
	nTruns := []int{1, 1, 1, 2, 3, 11}[r.Intn(6)]
	var truns []trunSpec
	for i := 0; i < nTruns; i++ {
		truns = append(truns, genTrun(r, tfhdHasSize))
	}
	tfdt := rawBox("tfdt", cat(vf(0, 0), be32(uint32(r.Intn(1e6)))))
	if r.Intn(3) == 0 {
		tfdt = rawBox("tfdt", cat(vf(1, 0), be64(uint64(r.Int63n(1<<40)))))
	}
	extras := [][]byte{}
	if r.Intn(2) == 0 {
		extras = append(extras, genSaiz(r), genSaio(r), genSenc(r))
	}
	if r.Intn(3) == 0 {
		extras = append(extras, genSbgp(r), genSgpd(r))
	}
	build := func(off int32) []byte {
		traf := cat(tfhd, tfdt)
		o := off
		for _, t := range truns {
			traf = cat(traf, t.bytes(o))
			o += int32(t.dataSize(defSize))
		}
		for _, e := range extras {
			traf = cat(traf, e)
		}
		moof := cat(rawBox("mfhd", cat(vf(0, 0), be32(uint32(1+r.Intn(1000))))), rawBox("traf", traf))
		if r.Intn(4) == 0 {
			moof = cat(moof, genPssh(r))
		}
		return rawBox("moof", moof)
	}
	seed := r.Int63()
	r2 := rand.New(rand.NewSource(seed))
	_ = r2
	probe := build(0)
	moofSize := int32(len(probe))
	// Rebuild with the real offsets; the random mfhd/pssh draws differ but the length is the same for mfhd, and a
	// pssh changes it, so measure again until stable.
	for i := 0; i < 3; i++ {
		b := build(moofSize + 8)
		if int32(len(b)) == moofSize {
			probe = b
			break
		}
		moofSize = int32(len(b))
		probe = b
	}
	total := 0
	for _, t := range truns {
		total += t.dataSize(defSize)
	}
	total += r.Intn(8) - 2
	if total < 0 {
		total = 0
	}
	_ = randPayload(r, 0) // keeps the random sequence the checked-in fixtures were made with
	data := make([]byte, total)
	r.Read(data)
	mdat := rawBox("mdat", data)
	out := cat(probe, mdat)
	if r.Intn(6) == 0 {
		out = cat(rawBox("free", []byte{1, 2, 3}), out)
	}
	if r.Intn(8) == 0 {
		out = cat(rawBox("zzzz", []byte{9}), out)
	}
	if r.Intn(10) == 0 {
		out = cat(out, genFragment(r))
	}
	return out
}

type sampleRec struct {
	Flags, Dur, Size uint32
	Cto              int32
	Time             uint64
	Data             string
}

type fragCase struct {
	In      string      `json:"in"`
	Offset  uint64      `json:"offset"`
	Read    string      `json:"read"` // ok | none | error-eof | error-unexpected-eof | error
	NewOff  uint64      `json:"new_off"`
	NChild  int         `json:"n_children,omitempty"`
	PreEnc  string      `json:"pre_enc,omitempty"`
	PreErr  bool        `json:"pre_err,omitempty"`
	Samples []sampleSet `json:"samples,omitempty"`
	Removed *removedRec `json:"removed,omitempty"`
}

type sampleSet struct {
	Trex    int         `json:"trex"` // -1 none, else the track ID
	Err     bool        `json:"err"`
	Beyond  bool        `json:"beyond,omitempty"` // a sample reaches past the mdat data, into spare capacity (zeros in the fork)
	Samples []sampleRec `json:"samples,omitempty"`
	PostEnc string      `json:"post_enc,omitempty"`
	PostErr bool        `json:"post_err,omitempty"`
}

type removedRec struct {
	Bytes    uint64 `json:"bytes"`
	PsshSize uint64 `json:"pssh_size"`
	Enc      string `json:"enc,omitempty"`
	Err      bool   `json:"err"`
}

// fnv64 is a short stand-in for a sample's bytes.
func fnv64(b []byte) string {
	h := uint64(14695981039346656037)
	for _, c := range b {
		h = (h ^ uint64(c)) * 1099511628211
	}
	return fmt.Sprintf("%d:%x", len(b), h)
}

func safe(f func()) (panicked bool) {
	defer func() {
		if recover() != nil {
			panicked = true
		}
	}()
	f()
	return false
}

func recordFragment(in []byte, offset uint64) fragCase {
	c := fragCase{In: base64.StdEncoding.EncodeToString(in), Offset: offset}
	read := func() (*mp4.Fragment, uint64, error) { return ReadNextFragment(bytes.NewReader(in), offset) }
	frag, off, err := read()
	c.NewOff = off
	switch {
	case err == io.EOF:
		c.Read = "error-eof"
		return c
	case err != nil && errors.Is(err, io.ErrUnexpectedEOF):
		c.Read = "error-unexpected-eof"
		return c
	case err != nil:
		c.Read = "error"
		return c
	case frag == nil:
		c.Read = "none"
		return c
	}
	c.Read = "ok"
	c.NChild = len(frag.Children)
	enc := func(f *mp4.Fragment) (string, bool) {
		var out string
		var failed bool
		if safe(func() {
			var b bytes.Buffer
			if err := f.Encode(&b); err != nil {
				failed = true
			} else {
				out = fnv64(b.Bytes())
			}
		}) {
			return "", true
		}
		return out, failed
	}
	f0, _, _ := read()
	c.PreEnc, c.PreErr = enc(f0)

	var trackID uint32 = 1
	if f1, _, _ := read(); f1.Moof != nil && f1.Moof.Traf != nil && f1.Moof.Traf.Tfhd != nil {
		trackID = f1.Moof.Traf.Tfhd.TrackID
	}
	for _, trexID := range []int{-1, int(trackID), 7} {
		f, _, _ := read()
		set := sampleSet{Trex: trexID}
		var trex *mp4.TrexBox
		if trexID >= 0 {
			trex = mp4.CreateTrex(uint32(trexID))
			trex.DefaultSampleDuration, trex.DefaultSampleSize = 1024, 16
		}
		var samples []mp4.FullSample
		var gerr error
		if safe(func() { samples, gerr = f.GetFullSamples(trex) }) || gerr != nil {
			set.Err = true
		} else {
			for _, s := range samples {
				if f.Mdat != nil && cap(f.Mdat.Data)-cap(s.Data)+len(s.Data) > len(f.Mdat.Data) {
					set.Beyond = true
				}
				set.Samples = append(set.Samples, sampleRec{s.Flags, s.Dur, s.Size, s.CompositionTimeOffset, s.DecodeTime, fnv64(s.Data)})
			}
		}
		set.PostEnc, set.PostErr = enc(f)
		c.Samples = append(c.Samples, set)
	}

	f, _, _ := read()
	rec := &removedRec{}
	if safe(func() {
		moof := f.Moof
		var removed uint64
		for _, traf := range moof.Trafs {
			removed += traf.RemoveEncryptionBoxes()
		}
		_, rec.PsshSize = moof.RemovePsshs()
		removed += rec.PsshSize
		rec.Bytes = removed
		for _, traf := range moof.Trafs {
			for _, trun := range traf.Truns {
				trun.DataOffset -= int32(removed)
			}
		}
	}) {
		rec.Err = true
	} else {
		rec.Enc, rec.Err = enc(f)
	}
	c.Removed = rec
	return c
}

func fragmentStreams() [][]byte {
	r := rand.New(rand.NewSource(20260406))
	var out [][]byte
	for i := 0; i < 450; i++ {
		b := genFragment(r)
		out = append(out, b)
		if len(b) > 12 {
			d := append([]byte(nil), b...)
			if p := r.Intn(len(d)); !growsACount(b, p, byte(r.Intn(256))) {
				d[p] = byte(r.Intn(256))
			}
			out = append(out, d, b[:r.Intn(len(b))])
		}
	}
	return out
}

type decryptCase struct {
	In       string `json:"in"`
	Scheme   string `json:"scheme"`
	Crypt    int    `json:"crypt"`
	Skip     int    `json:"skip"`
	IVSize   int    `json:"iv_size"`
	NoSinf   bool   `json:"no_sinf,omitempty"`
	WithTrex bool   `json:"with_trex,omitempty"`
	Err      bool   `json:"err"`
	Packets  int32  `json:"packets"`
	Enc      string `json:"enc,omitempty"`
	EncErr   bool   `json:"enc_err,omitempty"`
	Beyond   bool   `json:"beyond,omitempty"` // a sample reaches past the mdat data (see sampleSet.Beyond)
}

// recordDecrypt runs DecryptFragment on a fragment with the fake decryptor and records the outcome.
func recordDecrypt(t *testing.T, in []byte, scheme string, crypt, skip, ivSize int, noSinf, withTrex bool) decryptCase {
	c := decryptCase{In: base64.StdEncoding.EncodeToString(in), Scheme: scheme, Crypt: crypt, Skip: skip, IVSize: ivSize, NoSinf: noSinf, WithTrex: withTrex}
	frag, _, err := ReadNextFragment(bytes.NewReader(in), 0)
	if err != nil || frag == nil {
		c.Err = true
		return c
	}
	trackID := uint32(1)
	if frag.Moof != nil && frag.Moof.Traf != nil && frag.Moof.Traf.Tfhd != nil {
		trackID = frag.Moof.Traf.Tfhd.TrackID
	}
	ti := mp4.DecryptTrackInfo{TrackID: trackID}
	if !noSinf {
		ti.Sinf = &mp4.SinfBox{
			Schm: &mp4.SchmBox{SchemeType: scheme},
			Schi: &mp4.SchiBox{Tenc: &mp4.TencBox{DefaultCryptByteBlock: byte(crypt), DefaultSkipByteBlock: byte(skip), DefaultPerSampleIVSize: byte(ivSize), DefaultConstantIV: sampleIV}},
		}
	}
	if withTrex {
		ti.Trex = mp4.CreateTrex(trackID)
		ti.Trex.DefaultSampleSize = 16
	}
	if probe, _, _ := ReadNextFragment(bytes.NewReader(in), 0); probe != nil && probe.Mdat != nil {
		var trex *mp4.TrexBox
		if withTrex {
			trex = mp4.CreateTrex(trackID)
			trex.DefaultSampleSize = 16
		}
		var ss []mp4.FullSample
		if !safe(func() { ss, _ = probe.GetFullSamples(trex) }) {
			for _, s := range ss {
				if cap(probe.Mdat.Data)-cap(s.Data)+len(s.Data) > len(probe.Mdat.Data) {
					c.Beyond = true
				}
			}
		}
	}
	rw, packets := pipeDecryptor(t)
	var derr error
	if safe(func() { derr = DecryptFragment(frag, map[uint32]mp4.DecryptTrackInfo{trackID: ti}, rw) }) || derr != nil {
		c.Err = true
		return c
	}
	c.Packets = packets.Load()
	c.Enc, c.EncErr = func() (string, bool) {
		var out string
		var failed bool
		if safe(func() {
			var b bytes.Buffer
			if err := frag.Encode(&b); err != nil {
				failed = true
			} else {
				out = fnv64(b.Bytes())
			}
		}) {
			return "", true
		}
		return out, failed
	}()
	return c
}

// ── a stream the fork encrypted itself ──────────────────────────────────────────────────────

type e2eCase struct {
	Stream    string `json:"stream"`     // base64: init segment, then the encrypted fragment
	PlainMdat string `json:"plain_mdat"` // fnv64 of all the clear samples joined
	Decrypted string `json:"decrypted"`  // fnv64 of the decrypted fragment, encoded
	Packets   int32  `json:"packets"`    // key service packets used
	OK        bool   `json:"ok"`
	InitHash  string `json:"init_hash"` // the init after SanitizeInit and TransformInit
	TrackID   uint32 `json:"track_id"`
	Scheme    string `json:"scheme"`
}

// recordE2E has the fork protect an audio init segment and encrypt a fragment with cbcs (constant IV, whole
// samples, as ALAC), then runs the engine's own steps on it: ReadInitSegment, SanitizeInit, TransformInit,
// ReadNextFragment and DecryptFragment against the fake key service, which must give back the clear samples.
func recordE2E(t *testing.T, r *rand.Rand) e2eCase {
	c := e2eCase{Scheme: "cbcs", TrackID: 1}
	init := mp4.CreateEmptyInit()
	init.AddEmptyTrack(44100, "audio", "und")
	init.Moov.Trak.Mdia.Minf.Stbl.Stsd.AddChild(mp4.CreateAudioSampleEntryBox("alac", 2, 16, 44100, mp4.CreateUnknownBox("alac", 8+12, bytes.Repeat([]byte{9}, 12))))
	ipd, err := mp4.InitProtect(init, sampleKey, sampleIV, "cbcs", mp4.UUID(randPayload16(r)), nil)
	if err != nil {
		t.Fatal(err)
	}
	frag, err := mp4.CreateFragment(uint32(1+r.Intn(50)), 1)
	if err != nil {
		t.Fatal(err)
	}
	var dt uint64
	var plainAll []byte
	for i, n := 0, 1+r.Intn(6); i < n; i++ {
		size := 1 + r.Intn(400)
		if r.Intn(4) == 0 {
			size = 16 * (1 + r.Intn(24))
		}
		clear := randPayload16(r)
		clear = bytes.Repeat(clear, size/16+1)[:size]
		for j := range clear {
			clear[j] ^= byte(r.Intn(256))
		}
		plainAll = append(plainAll, clear...)
		frag.AddFullSample(mp4.FullSample{Sample: mp4.Sample{Flags: mp4.SyncSampleFlags, Dur: 4096, Size: uint32(size)}, DecodeTime: dt, Data: clear})
		dt += 4096
	}
	c.PlainMdat = fnv64(plainAll)
	if err := mp4.EncryptFragment(frag, sampleKey, sampleIV, ipd); err != nil {
		t.Fatal(err)
	}
	var stream bytes.Buffer
	if err := init.Encode(&stream); err != nil {
		t.Fatal(err)
	}
	if err := frag.Encode(&stream); err != nil {
		t.Fatal(err)
	}
	c.Stream = base64.StdEncoding.EncodeToString(stream.Bytes())

	// The engine's side.
	rd := bytes.NewReader(stream.Bytes())
	in, off, err := ReadInitSegment(rd)
	if err != nil {
		t.Logf("read init: %v", err)
		return c
	}
	if err := SanitizeInit(in); err != nil {
		t.Logf("sanitize: %v", err)
		return c
	}
	tracks, err := TransformInit(in)
	if err != nil {
		t.Logf("transform: %v", err)
		return c
	}
	var ib bytes.Buffer
	_ = in.Encode(&ib)
	c.InitHash = fnv64(ib.Bytes())
	f, _, err := ReadNextFragment(rd, off)
	if err != nil || f == nil {
		return c
	}
	rw, packets := pipeDecryptor(t)
	if err := DecryptFragment(f, tracks, rw); err != nil {
		t.Logf("decrypt: %v", err)
		return c
	}
	c.Packets = packets.Load()
	if f.Mdat == nil || fnv64(f.Mdat.Data) != c.PlainMdat {
		t.Fatalf("go did not get the clear mdat back")
	}
	var fb bytes.Buffer
	if err := f.Encode(&fb); err != nil {
		return c
	}
	c.Decrypted = fnv64(fb.Bytes())
	c.OK = true
	return c
}

// ── decrypting with a key held locally (the AAC and video path) ─────────────────────────────

var localKey = bytes.Repeat([]byte{0x42}, 16)

type localCase struct {
	Init    string `json:"init"`
	Frag    string `json:"frag"`
	KeyLen  int    `json:"key_len"`
	Err     bool   `json:"err"`
	InitErr bool   `json:"init_err"`
	Tracks  int    `json:"tracks"`
	Out     string `json:"out,omitempty"`  // the fragment after decryption, encoded
	Mdat    string `json:"mdat,omitempty"` // its clear samples
}

// genLocalInit is an init segment with one protected track, audio (enca) or video (encv), with a cenc or cbcs
// sinf.
func genLocalInit(r *rand.Rand, scheme string, video bool) []byte {
	kind := "audio"
	if video {
		kind = "video"
	}
	init := mp4.CreateEmptyInit()
	init.AddEmptyTrack(44100, kind, "und")
	stsd := init.Moov.Trak.Mdia.Minf.Stbl.Stsd
	tenc := cat(vf(byte(r.Intn(2)), 0), []byte{0, byte(r.Intn(2)) * 0x19}, []byte{1, []byte{0, 8, 16}[r.Intn(3)]}, randPayload16(r))
	if tenc[7] == 0 {
		tenc = cat(tenc, []byte{16}, sampleIV)
	}
	format := "mp4a"
	if video {
		format = "avc1"
	}
	sinfBytes := rawBox("sinf", cat(rawBox("frma", []byte(format)), rawBox("schm", cat(vf(0, 0), []byte(scheme), be32(65536))), rawBox("schi", rawBox("tenc", tenc))))
	sinf, err := mp4.DecodeBox(0, bytes.NewReader(sinfBytes))
	if err != nil {
		panic(err)
	}
	if video {
		v := mp4.CreateVisualSampleEntryBox("encv", 640, 360, nil)
		v.AddChild(sinf)
		stsd.AddChild(v)
	} else {
		a := mp4.CreateAudioSampleEntryBox("enca", 2, 16, 44100, nil)
		a.AddChild(sinf)
		stsd.AddChild(a)
	}
	var b bytes.Buffer
	if err := init.Encode(&b); err != nil {
		panic(err)
	}
	return b.Bytes()
}

// genLocalFragment is a fragment whose senc matches its samples: per-sample IVs or none, with or without one
// subsample range per sample.
func genLocalFragment(r *rand.Rand) []byte {
	n := 1 + r.Intn(5)
	sizes := make([]int, n)
	total := 0
	for i := range sizes {
		sizes[i] = 20 + r.Intn(300)
		total += sizes[i]
	}
	iv := []int{0, 8, 16}[r.Intn(3)]
	sub := r.Intn(2) == 0
	flags := uint32(0)
	if sub {
		flags = 2
	}
	senc := cat(vf(0, flags), be32(uint32(n)))
	for _, sz := range sizes {
		senc = cat(senc, bytes.Repeat([]byte{byte(sz)}, iv))
		if sub {
			clear := 4 + r.Intn(10)
			senc = cat(senc, be16(1), be16(uint16(clear)), be32(uint32(sz-clear)))
		}
	}
	build := func(off int32) []byte {
		t := cat(vf(0, 0x201), be32(uint32(n)), be32(uint32(off)))
		for _, sz := range sizes {
			t = cat(t, be32(uint32(sz)))
		}
		traf := cat(rawBox("tfhd", cat(vf(0, 0x20000), be32(1))), rawBox("tfdt", cat(vf(0, 0), be32(0))), rawBox("trun", t), rawBox("senc", senc))
		return rawBox("moof", cat(rawBox("mfhd", cat(vf(0, 0), be32(1))), rawBox("traf", traf)))
	}
	moof := build(0)
	moof = build(int32(len(moof)) + 8)
	data := make([]byte, total)
	r.Read(data)
	return cat(moof, rawBox("mdat", data))
}

func recordLocal(initB, fragB []byte, key []byte) localCase {
	c := localCase{Init: base64.StdEncoding.EncodeToString(initB), Frag: base64.StdEncoding.EncodeToString(fragB), KeyLen: len(key)}
	rd := bytes.NewReader(append(append([]byte(nil), initB...), fragB...))
	init, off, err := ReadInitSegment(rd)
	if err != nil {
		c.InitErr = true
		return c
	}
	frag, _, err := ReadNextFragment(rd, off)
	if err != nil || frag == nil {
		c.Err = true
		return c
	}
	var di mp4.DecryptInfo
	var derr error
	if safe(func() { di, derr = mp4.DecryptInit(init) }) || derr != nil {
		c.InitErr = true
		return c
	}
	c.Tracks = len(di.TrackInfos)
	if safe(func() { derr = mp4.DecryptFragment(frag, di, key) }) || derr != nil {
		c.Err = true
		return c
	}
	if frag.Mdat != nil {
		c.Mdat = fnv64(frag.Mdat.Data)
	}
	var b bytes.Buffer
	if safe(func() { derr = frag.Encode(&b) }) || derr != nil {
		c.Err = true
		return c
	}
	c.Out = fnv64(b.Bytes())
	return c
}

// ── whole files (DecodeFile) ────────────────────────────────────────────────────────────────

type fileFrag struct {
	Start    uint64   `json:"start"`
	Children []string `json:"children"`
	Lazy     uint64   `json:"lazy,omitempty"`
	Peek     string   `json:"peek,omitempty"` // ReadData of the first bytes of a lazy mdat
}

type fileSeg struct {
	Styp  bool       `json:"styp"`
	Start uint64     `json:"start"`
	Frags []fileFrag `json:"frags"`
}

type fileCase struct {
	In       string    `json:"in"`
	Mode     string    `json:"mode"` // normal | lazy | moof
	Err      bool      `json:"err"`
	Frag     bool      `json:"fragmented,omitempty"`
	HasInit  bool      `json:"has_init,omitempty"`
	Children []string  `json:"children,omitempty"`
	Mdat     int64     `json:"mdat,omitempty"` // payload size of the progressive mdat kept, or -1
	Segs     []fileSeg `json:"segs,omitempty"`
	Enc      string    `json:"enc,omitempty"`
	EncErr   bool      `json:"enc_err,omitempty"`
	Tree     string    `json:"tree,omitempty"`
}

func recordFile(in []byte, mode string) fileCase {
	c := fileCase{In: base64.StdEncoding.EncodeToString(in), Mode: mode, Mdat: -1}
	var opts []mp4.Option
	switch mode {
	case "lazy":
		opts = append(opts, mp4.WithDecodeMode(mp4.DecModeLazyMdat))
	case "moof":
		opts = append(opts, mp4.WithDecodeFlags(mp4.DecStartOnMoof))
	}
	rd := bytes.NewReader(in)
	var f *mp4.File
	var err error
	if safe(func() { f, err = mp4.DecodeFile(rd, opts...) }) || err != nil {
		c.Err = true
		return c
	}
	c.Frag, c.HasInit = len(f.Segments) > 0 || f.Init != nil, f.Init != nil
	for _, ch := range f.Children {
		c.Children = append(c.Children, hex.EncodeToString([]byte(ch.Type())))
	}
	if f.Mdat != nil {
		c.Mdat = int64(f.Mdat.Size() - f.Mdat.HeaderSize())
	}
	for _, seg := range f.Segments {
		fs := fileSeg{Styp: seg.Styp != nil, Start: seg.StartPos}
		for _, fr := range seg.Fragments {
			ff := fileFrag{Start: fr.StartPos}
			for _, ch := range fr.Children {
				ff.Children = append(ff.Children, hex.EncodeToString([]byte(ch.Type())))
			}
			if fr.Mdat != nil && fr.Mdat.IsLazy() {
				ff.Lazy = fr.Mdat.GetLazyDataSize()
				n := int64(8)
				if int64(ff.Lazy) < n {
					n = int64(ff.Lazy)
				}
				if b, err := fr.Mdat.ReadData(int64(fr.Mdat.PayloadAbsoluteOffset()), n, rd); err == nil {
					ff.Peek = fnv64(b)
				}
			}
			fs.Frags = append(fs.Frags, ff)
		}
		c.Segs = append(c.Segs, fs)
	}
	if mode != "lazy" {
		var b bytes.Buffer
		if safe(func() {
			if err := f.Encode(&b); err != nil {
				c.EncErr = true
			}
		}) {
			c.EncErr = true
		}
		if !c.EncErr {
			c.Enc = fnv64(b.Bytes())
		}
		var tb bytes.Buffer
		f.FragEncMode = mp4.EncModeBoxTree
		if !safe(func() { _ = f.Encode(&tb) }) {
			c.Tree = fnv64(tb.Bytes())
		}
	}
	return c
}

// fileStreams are whole files: fragmented ones (an init segment, then fragments, with a styp now and then) and
// progressive ones (a moov that has samples, and an mdat).
func fileStreams() [][]byte {
	r := rand.New(rand.NewSource(20260410))
	var out [][]byte
	initBytes := func(progressive bool) []byte {
		init := mp4.CreateEmptyInit()
		init.AddEmptyTrack(44100, "audio", "und")
		if progressive {
			stbl := init.Moov.Trak.Mdia.Minf.Stbl
			stbl.Stts.SampleCount = []uint32{3}
			stbl.Stts.SampleTimeDelta = []uint32{1024}
		}
		var b bytes.Buffer
		if err := init.Encode(&b); err != nil {
			panic(err)
		}
		return b.Bytes()
	}
	for i := 0; i < 220; i++ {
		var s []byte
		switch r.Intn(4) {
		case 0: // progressive
			s = cat(initBytes(true), rawBox("mdat", randPayload(r, 100)))
			if r.Intn(3) == 0 {
				s = cat(s, rawBox("mdat", randPayload(r, 100)))
			}
		default:
			s = initBytes(false)
			for n := 1 + r.Intn(3); n > 0; n-- {
				if r.Intn(4) == 0 {
					s = cat(s, rawBox("styp", cat([]byte("cmfs"), be32(0), []byte("dash"))))
				}
				s = cat(s, genFragment(r))
			}
			if r.Intn(8) == 0 {
				s = cat(s, rawBox("free", []byte{1}))
			}
		}
		out = append(out, s)
		if len(s) > 12 {
			d := append([]byte(nil), s...)
			if p := r.Intn(len(d)); !growsACount(s, p, byte(r.Intn(256))) {
				d[p] = byte(r.Intn(256))
			}
			out = append(out, d, s[:r.Intn(len(s))])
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

	var fr []any
	for i, b := range fragmentStreams() {
		fr = append(fr, recordFragment(b, 0))
		if i%3 == 0 { // the undamaged ones, read from a later position in a stream
			fr = append(fr, recordFragment(b, 1000))
		}
	}
	gzJSONL(t, "fragments", fr)

	var dec []any
	dr := rand.New(rand.NewSource(20260407))
	for _, b := range fragmentStreams() {
		for k := 0; k < 3; k++ {
			variants := [][3]int{{0, 0, 0}, {1, 0, 8}, {1, 9, 16}, {0, 0, 16}, {1, 9, 0}}
			v := variants[dr.Intn(len(variants))]
			scheme := []string{"cbcs", "cbcs", "cbcs", "cenc"}[dr.Intn(4)]
			dec = append(dec, recordDecrypt(t, b, scheme, v[0], v[1], v[2], dr.Intn(10) == 0, dr.Intn(3) == 0))
		}
	}
	gzJSONL(t, "decrypt", dec)

	var e2e []any
	er := rand.New(rand.NewSource(20260408))
	for i := 0; i < 150; i++ {
		e2e = append(e2e, recordE2E(t, er))
	}
	gzJSONL(t, "e2e", e2e)

	var local []any
	lr := rand.New(rand.NewSource(20260409))
	for i := 0; i < 900; i++ {
		scheme := []string{"cenc", "cbcs", "cenc", "cbc1"}[lr.Intn(4)]
		video := lr.Intn(3) == 0
		key := localKey
		if lr.Intn(12) == 0 {
			key = key[:15]
		}
		local = append(local, recordLocal(genLocalInit(lr, scheme, video), genLocalFragment(lr), key))
	}
	gzJSONL(t, "local", local)

	var files []any
	for _, b := range fileStreams() {
		files = append(files, recordFile(b, "normal"), recordFile(b, "lazy"), recordFile(b, "moof"))
	}
	gzJSONL(t, "files", files)
}
