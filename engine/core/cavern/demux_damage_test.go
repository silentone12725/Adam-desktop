package cavern

import (
	"bytes"
	"encoding/binary"
	"io"
	"testing"
)

type brokenWriter struct{}

func (brokenWriter) Write([]byte) (int, error) { return 0, io.ErrClosedPipe }

func TestDemuxRefusesTruncatedTrackFragments(t *testing.T) {
	head := bx("ftyp", []byte("iso5"))
	traf := func(parts ...[]byte) []byte { return bx("moof", bx("traf", parts...)) }
	trun := func(flags uint32, words ...uint32) []byte {
		b := u32(flags)
		for _, w := range words {
			b = append(b, u32(w)...)
		}
		return bx("trun", b)
	}
	short := []byte{0, 0, 0, 40, 'a', 'b', 'c', 'd'}
	for name, moof := range map[string][]byte{
		"child larger than moof":  bx("moof", short),
		"child larger than traf":  bx("moof", bx("traf", short)),
		"empty tfhd":              traf(bx("tfhd")),
		"tfhd without base":       traf(bx("tfhd", u32(0x1), u32(1))),
		"tfhd without size":       traf(bx("tfhd", u32(0x1a), u32(1))),
		"empty trun":              traf(bx("trun")),
		"trun without count":      traf(bx("trun", u32(0))),
		"trun without offset":     traf(trun(0x1, 1)),
		"trun without size":       traf(trun(0x200, 1)),
		"trun huge count no data": traf(trun(0x200, 1<<30, 5)),
	} {
		d := newEC3Demux(io.Discard)
		if _, err := d.Write(append(bytes.Clone(head), moof...)); err == nil {
			t.Errorf("%s: accepted", name)
		}
	}
}

func TestDemuxEveryOptionalFieldAndLargeSizes(t *testing.T) {
	sample := []byte{0x0B, 0x77, 9, 9}
	moof := func(off uint32) []byte {
		tfhd := bytes.Join([][]byte{u32(0x2 | 0x8), u32(1), u32(1), u32(1000)}, nil)
		// data offset, first-sample flags, then duration, size, flags, composition offset per sample
		trun := bytes.Join([][]byte{u32(0x1 | 0x4 | 0x100 | 0x200 | 0x400 | 0x800), u32(1), u32(off), u32(0),
			u32(10), u32(uint32(len(sample))), u32(0), u32(0)}, nil)
		return bx("moof", bx("mfhd", u32(0), u32(1)), bx("traf", bx("tfhd", tfhd), bx("trun", trun)))
	}
	large := func(typ string, body []byte) []byte {
		b := append(u32(1), typ...)
		b = binary.BigEndian.AppendUint64(b, uint64(16+len(body)))
		return append(b, body...)
	}
	file := bytes.Join([][]byte{bx("styp", []byte("msdh")), moof(uint32(len(moof(0)) + 16)), large("mdat", sample)}, nil)
	if got := demux(t, file[:20], file[20:]); !bytes.Equal(got, sample) {
		t.Errorf("largesize mdat: %x", got)
	}
	// a final mdat of size 0 runs to the end of the stream
	open := bytes.Join([][]byte{bx("styp", []byte("msdh")), moof(uint32(len(moof(0)) + 8)), u32(0), []byte("mdat"), sample}, nil)
	if got := demux(t, open); !bytes.Equal(got, sample) {
		t.Errorf("open mdat: %x", got)
	}
	// any other size-0 box ends what can be read
	if got := demux(t, bytes.Join([][]byte{bx("ftyp"), u32(0), []byte("free")}, nil)); len(got) != 0 {
		t.Errorf("open free box: %x", got)
	}
	// a largesize header split across writes waits for the rest
	if got := demux(t, append(bx("ftyp"), append(u32(1), "mdat"...)...)); len(got) != 0 {
		t.Errorf("split header: %x", got)
	}
}

func TestDemuxPropagatesWriteFailures(t *testing.T) {
	d := newEC3Demux(brokenWriter{})
	if _, err := d.Write([]byte("raw stream bytes")); err == nil {
		t.Error("raw failure lost")
	}
	d = newEC3Demux(brokenWriter{})
	if _, err := d.Write(append(bx("ftyp"), fragment([][]byte{{1, 2, 3}}, false)...)); err == nil {
		t.Error("sample failure lost")
	}
}
