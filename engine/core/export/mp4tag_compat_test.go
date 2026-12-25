package export

// Cross-engine fixtures for the MP4 tag writer. The Rust port (engine-rs/crates/export/src/mp4tag.rs) must write the
// same bytes as go-mp4tag, and read what it reads.
//
//	ADAM_COMPAT_WRITE=<dir> go test ./core/export -run TestMP4TagCompatWrite   Go writes inputs, outputs and a manifest
//	ADAM_COMPAT_READ=<dir>  go test ./core/export -run TestMP4TagCompatRead    Go reads <dir>/rust/<case>.m4a (Rust's output)

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"testing"

	mp4tag "github.com/zhaarey/go-mp4tag"
)

type nPic struct {
	Format int8   `json:"format"`
	Data   []byte `json:"data"`
}

// nTags is the tag set both engines are compared on, in one JSON shape.
type nTags struct {
	Album       string              `json:"album"`
	AlbumArtist string              `json:"albumArtist"`
	Artist      string              `json:"artist"`
	BPM         int16               `json:"bpm"`
	Comment     string              `json:"comment"`
	Composer    string              `json:"composer"`
	Conductor   string              `json:"conductor"`
	Copyright   string              `json:"copyright"`
	Custom      map[string]string   `json:"custom"`
	CustomGenre string              `json:"customGenre"`
	Date        string              `json:"date"`
	Description string              `json:"description"`
	DiscNumber  int16               `json:"discNumber"`
	DiscTotal   int16               `json:"discTotal"`
	Genre       int8                `json:"genre"`
	Advisory    int8                `json:"advisory"`
	AlbumID     int32               `json:"albumId"`
	ArtistID    int32               `json:"artistId"`
	Lyrics      string              `json:"lyrics"`
	OtherCustom map[string][]string `json:"otherCustom"`
	Pictures    []nPic              `json:"pictures"`
	Publisher   string              `json:"publisher"`
	Title       string              `json:"title"`
	TrackNumber int16               `json:"trackNumber"`
	TrackTotal  int16               `json:"trackTotal"`
	Year        int32               `json:"year"`
}

func (n nTags) toMP4() *mp4tag.MP4Tags {
	t := &mp4tag.MP4Tags{
		Album: n.Album, AlbumArtist: n.AlbumArtist, Artist: n.Artist, BPM: n.BPM, Comment: n.Comment,
		Composer: n.Composer, Conductor: n.Conductor, Copyright: n.Copyright, Custom: n.Custom,
		CustomGenre: n.CustomGenre, Date: n.Date, Description: n.Description, DiscNumber: n.DiscNumber,
		DiscTotal: n.DiscTotal, Genre: mp4tag.Genre(n.Genre), ItunesAdvisory: mp4tag.ItunesAdvisory(n.Advisory),
		ItunesAlbumID: n.AlbumID, ItunesArtistID: n.ArtistID, Lyrics: n.Lyrics, OtherCustom: n.OtherCustom,
		Publisher: n.Publisher, Title: n.Title, TrackNumber: n.TrackNumber, TrackTotal: n.TrackTotal, Year: n.Year,
	}
	for _, p := range n.Pictures {
		t.Pictures = append(t.Pictures, &mp4tag.MP4Picture{Format: mp4tag.ImageType(p.Format), Data: p.Data})
	}
	return t
}

func fromMP4(t *mp4tag.MP4Tags) nTags {
	n := nTags{
		Album: t.Album, AlbumArtist: t.AlbumArtist, Artist: t.Artist, BPM: t.BPM, Comment: t.Comment,
		Composer: t.Composer, Conductor: t.Conductor, Copyright: t.Copyright, Custom: t.Custom,
		CustomGenre: t.CustomGenre, Date: t.Date, Description: t.Description, DiscNumber: t.DiscNumber,
		DiscTotal: t.DiscTotal, Genre: int8(t.Genre), Advisory: int8(t.ItunesAdvisory), AlbumID: t.ItunesAlbumID,
		ArtistID: t.ItunesArtistID, Lyrics: t.Lyrics, OtherCustom: t.OtherCustom, Publisher: t.Publisher,
		Title: t.Title, TrackNumber: t.TrackNumber, TrackTotal: t.TrackTotal, Year: t.Year,
	}
	for _, p := range t.Pictures {
		n.Pictures = append(n.Pictures, nPic{Format: int8(p.Format), Data: p.Data})
	}
	return n
}

// ── a synthetic MP4 ──

func mbox(name string, parts ...[]byte) []byte {
	body := bytes.Join(parts, nil)
	out := make([]byte, 8, 8+len(body))
	binary.BigEndian.PutUint32(out, uint32(8+len(body)))
	copy(out[4:], name)
	return append(out, body...)
}

func textAtom(name string, val string) []byte {
	return mbox(name, mbox("data", []byte{0, 0, 0, 1, 0, 0, 0, 0}, []byte(val)))
}

func trknAtom(name string, n, total uint16, trailer bool) []byte {
	d := make([]byte, 10, 16)
	d = binary.BigEndian.AppendUint16(d, n)
	d = binary.BigEndian.AppendUint16(d, total)
	if trailer {
		d = append(d, 0, 0)
	}
	return mbox(name, mbox("data", d))
}

func covrAtom(typ byte, imgs ...[]byte) []byte {
	var kids [][]byte
	for _, img := range imgs {
		kids = append(kids, mbox("data", []byte{0, 0, 0, typ, 0, 0, 0, 0}, img))
	}
	return mbox("covr", kids...)
}

func customAtom(name, val string, more ...string) []byte {
	kids := [][]byte{
		mbox("mean", []byte{0, 0, 0, 0}, []byte("com.apple.iTunes")),
		mbox("name", []byte{0, 0, 0, 0}, []byte(name)),
		mbox("data", []byte{0, 0, 0, 1, 0, 0, 0, 0}, []byte(val)),
	}
	for _, m := range more {
		kids = append(kids, mbox("data", []byte{0, 0, 0, 1, 0, 0, 0, 0}, []byte(m)))
	}
	return mbox("----", kids...)
}

type synth struct {
	brand   string
	ilst    [][]byte // nil: no ilst box at all
	noMdat  bool
	mdatLen int
}

func (s synth) build() []byte {
	ftyp := mbox("ftyp", []byte(s.brand), []byte{0, 0, 0, 0}, []byte(s.brand))
	buildMoov := func(base uint32) []byte {
		stco := mbox("stco", []byte{0, 0, 0, 0, 0, 0, 0, 2},
			binary.BigEndian.AppendUint32(nil, base), binary.BigEndian.AppendUint32(nil, base+100))
		trak := mbox("trak", mbox("mdia", mbox("minf", mbox("stbl", stco))))
		metaKids := [][]byte{{0, 0, 0, 0}, mbox("hdlr", make([]byte, 25))}
		if s.ilst != nil {
			metaKids = append(metaKids, mbox("ilst", s.ilst...))
		}
		udta := mbox("udta", mbox("meta", metaKids...))
		return mbox("moov", trak, udta)
	}
	moov := buildMoov(0)
	moov = buildMoov(uint32(len(ftyp) + len(moov) + 8))
	out := append(append([]byte{}, ftyp...), moov...)
	if !s.noMdat {
		out = append(out, mbox("mdat", bytes.Repeat([]byte("AUDIO"), s.mdatLen/5+1))...)
	}
	return out
}

type mp4Case struct {
	Name      string `json:"name"`
	Input     string `json:"input"`
	Tags      nTags  `json:"tags"`
	Output    string `json:"output,omitempty"`    // Go's file: byte-exact when ByteExact
	ByteExact bool   `json:"byteExact"`           // false when Go's random custom-tag order makes bytes differ
	Error     string `json:"error,omitempty"`     // what Write returned
	ReadBack  *nTags `json:"readBack,omitempty"`  // what Go reads from its own output
	ReadInput *nTags `json:"readInput,omitempty"` // what Go reads from the input
}

func mp4Cases() []struct {
	name  string
	s     synth
	tags  nTags
	exact bool
} {
	jpg := []byte("\xff\xd8\xff\xe0JPEGDATA")
	png := []byte("\x89PNG\r\n\x1a\nPNGDATA")
	existing := [][]byte{
		textAtom("\xa9nam", "Old Title"), textAtom("\xa9alb", "Old Album"), textAtom("\xa9day", "2020"),
		trknAtom("trkn", 3, 12, true), trknAtom("disk", 1, 2, false),
		customAtom("iTunNORM", "000001A2", "second"), customAtom("isrc", "OLDISRC"),
		covrAtom(13, jpg), textAtom("\xa9too", "Lavf"), textAtom("soal", "sorted album"),
	}
	return []struct {
		name  string
		s     synth
		tags  nTags
		exact bool
	}{
		{"plain", synth{brand: "M4A ", ilst: [][]byte{textAtom("\xa9nam", "x")}, mdatLen: 300},
			nTags{Title: "Song", Artist: "An Artist", Album: "The Album", AlbumArtist: "AA", TrackNumber: 2,
				TrackTotal: 10, DiscNumber: 1, DiscTotal: 2, Date: "2024-03-14", CustomGenre: "Pop", Composer: "C",
				Copyright: "(c) X", Publisher: "Label", Lyrics: "[00:01.00]hi\nthere", Advisory: 1,
				Custom: map[string]string{"ISRC": "USX123"}}, true},
		{"merge", synth{brand: "M4A ", ilst: existing, mdatLen: 500},
			nTags{Title: "New Title", Date: "2024-03-14", Genre: 14, Advisory: 2, BPM: 120, AlbumID: 77, ArtistID: 88,
				Custom: map[string]string{"UPC": "123", "ISRC": "NEWISRC"}, OtherCustom: map[string][]string{"UPC": {"x", "y"}},
				Pictures: []nPic{{Format: 14, Data: png}}}, false},
		{"merge-one-custom", synth{brand: "M4A ", ilst: existing, mdatLen: 500},
			nTags{Title: "New Title", Year: 1999, Custom: map[string]string{"PERFORMER": "P"}, Pictures: []nPic{{Format: 15, Data: png}}}, false},
		{"five-custom", synth{brand: "M4A ", ilst: [][]byte{textAtom("\xa9nam", "x")}, mdatLen: 100},
			nTags{Title: "Song", Custom: map[string]string{"ISRC": "I", "UPC": "U", "LABEL": "L", "RELEASETIME": "R", "PERFORMER": "P"}}, false},
		{"unicode", synth{brand: "M4A ", ilst: [][]byte{textAtom("\xa9nam", "x")}, mdatLen: 100},
			nTags{Title: "日本語 ü", Artist: "A & B <x>", Custom: map[string]string{"ünï": "日本"}}, true},
		{"mp42", synth{brand: "mp42", ilst: [][]byte{}, mdatLen: 10}, nTags{Title: "empty ilst"}, true},
		{"no-ilst", synth{brand: "M4A ", mdatLen: 10}, nTags{Title: "x"}, true},
		{"no-mdat", synth{brand: "M4A ", ilst: [][]byte{textAtom("\xa9nam", "x")}, noMdat: true}, nTags{Title: "x"}, true},
		{"bad-brand", synth{brand: "abcd", ilst: [][]byte{}, mdatLen: 10}, nTags{Title: "x"}, true},
		{"year-overflow", synth{brand: "M4A ", ilst: [][]byte{textAtom("\xa9day", "99999999999")}, mdatLen: 10}, nTags{Title: "x"}, true},
	}
}

func TestMP4TagCompatWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("ADAM_COMPAT_WRITE not set")
	}
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	var cases []mp4Case
	for _, c := range mp4Cases() {
		in := c.s.build()
		if c.name == "bad-magic" {
			in = []byte("12345678free0000")
		}
		inName, outName := "input-"+c.name+".m4a", "expected-"+c.name+".m4a"
		if err := os.WriteFile(filepath.Join(dir, inName), in, 0o644); err != nil {
			t.Fatal(err)
		}
		work := filepath.Join(t.TempDir(), "w.m4a")
		os.WriteFile(work, in, 0o644) //nolint:errcheck
		mc := mp4Case{Name: c.name, Input: inName, Tags: c.tags, ByteExact: c.exact}
		if f, err := mp4tag.Open(work); err == nil {
			if ti, err := f.Read(); err == nil {
				n := fromMP4(ti)
				mc.ReadInput = &n
			}
			if err := f.Write(c.tags.toMP4(), []string{}); err != nil {
				mc.Error = err.Error()
			} else {
				f.Close()
				out, _ := os.ReadFile(work)
				os.WriteFile(filepath.Join(dir, outName), out, 0o644) //nolint:errcheck
				mc.Output = outName
				if g, err := mp4tag.Open(work); err == nil {
					if back, err := g.Read(); err == nil {
						n := fromMP4(back)
						mc.ReadBack = &n
					}
					g.Close()
				}
			}
			f.Close()
		} else {
			mc.Error = err.Error()
		}
		cases = append(cases, mc)
	}
	b, _ := json.MarshalIndent(cases, "", "  ")
	if err := os.WriteFile(filepath.Join(dir, "manifest.json"), append(b, '\n'), 0o644); err != nil {
		t.Fatal(err)
	}
}

func TestMP4TagCompatRead(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_READ")
	if dir == "" {
		t.Skip("ADAM_COMPAT_READ not set")
	}
	raw, err := os.ReadFile(filepath.Join(dir, "manifest.json"))
	if err != nil {
		t.Fatal(err)
	}
	var cases []mp4Case
	if err := json.Unmarshal(raw, &cases); err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		if c.Output == "" {
			continue
		}
		p := filepath.Join(dir, "rust", c.Name+".m4a")
		if _, err := os.Stat(p); err != nil {
			t.Errorf("%s: no Rust output", c.Name)
			continue
		}
		f, err := mp4tag.Open(p)
		if err != nil {
			t.Errorf("%s: Go cannot open Rust's output: %v", c.Name, err)
			continue
		}
		got, err := f.Read()
		f.Close()
		if err != nil {
			t.Errorf("%s: Go cannot read Rust's output: %v", c.Name, err)
			continue
		}
		n := fromMP4(got)
		if !reflect.DeepEqual(n, *c.ReadBack) {
			t.Errorf("%s: Go reads different tags from Rust's file:\n got %+v\nwant %+v", c.Name, n, *c.ReadBack)
		}
	}
}
