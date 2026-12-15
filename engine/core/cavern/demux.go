package cavern

import (
	"encoding/binary"
	"errors"
	"io"
)

// ec3Demux wraps a writer. Bytes that start like an MP4 file or fragment come out as the concatenated samples of their
// fragments (a raw E-AC-3 stream); anything else passes through unchanged. Cavern's pipe server reads from a queue it cannot
// seek in, and its MP4 reader has to seek, so the Atmos track (a decrypted fragmented MP4) is unpacked here.
type ec3Demux struct {
	out     io.Writer
	buf     []byte
	pos     uint64 // absolute stream offset of buf[0]
	mode    int    // 0 unknown, 1 MP4, 2 raw
	pending []sampleRef
}

type sampleRef struct {
	off  uint64
	size uint32
}

const (
	modeUnknown = iota
	modeMP4
	modeRaw
)

var errBadBox = errors.New("mp4: bad box")

func newEC3Demux(out io.Writer) *ec3Demux { return &ec3Demux{out: out} }

func (d *ec3Demux) Write(p []byte) (int, error) {
	if d.mode == modeRaw {
		return d.out.Write(p)
	}
	d.buf = append(d.buf, p...)
	if d.mode == modeUnknown {
		if len(d.buf) < 8 {
			return len(p), nil
		}
		switch string(d.buf[4:8]) {
		case "ftyp", "styp", "moof", "moov":
			d.mode = modeMP4
		default:
			d.mode = modeRaw
			held := d.buf
			d.buf = nil
			if _, err := d.out.Write(held); err != nil {
				return 0, err
			}
			return len(p), nil
		}
	}
	if err := d.drain(); err != nil {
		return 0, err
	}
	return len(p), nil
}

// drain handles every complete box in the buffer.
func (d *ec3Demux) drain() error {
	for len(d.buf) >= 8 {
		b := d.buf
		size32 := binary.BigEndian.Uint32(b[0:4])
		typ := string(b[4:8])
		hdr, size := uint64(8), uint64(size32)
		switch size32 {
		case 1:
			if len(b) < 16 {
				return nil
			}
			hdr, size = 16, binary.BigEndian.Uint64(b[8:16])
		case 0: // to the end of the stream: only a last mdat is written so
			if typ == "mdat" {
				return d.takeMdat(hdr, uint64(len(b)))
			}
			return nil
		}
		if size < hdr {
			return errBadBox
		}
		if uint64(len(b)) < size {
			return nil
		}
		switch typ {
		case "moof":
			refs, err := parseMoof(b[hdr:size], d.pos)
			if err != nil {
				return err
			}
			d.pending = refs
		case "mdat":
			if err := d.takeMdat(hdr, size); err != nil {
				return err
			}
		}
		d.buf = d.buf[size:]
		d.pos += size
	}
	return nil
}

// takeMdat writes the pending samples that lie inside this mdat (box start = d.pos).
func (d *ec3Demux) takeMdat(hdr, size uint64) error {
	start, end := d.pos+hdr, d.pos+size
	pending := d.pending
	d.pending = nil
	for _, s := range pending {
		stop := s.off + uint64(s.size)
		if s.off >= start && stop <= end {
			a := s.off - d.pos
			if _, err := d.out.Write(d.buf[a : a+uint64(s.size)]); err != nil {
				return err
			}
		}
	}
	return nil
}

func be32(b []byte, at int) (uint32, error) {
	if at < 0 || at+4 > len(b) {
		return 0, errBadBox
	}
	return binary.BigEndian.Uint32(b[at:]), nil
}

type box struct {
	typ     string
	payload []byte
}

func children(b []byte) ([]box, error) {
	var v []box
	for len(b) >= 8 {
		n := int(binary.BigEndian.Uint32(b[0:4]))
		if n < 8 || n > len(b) {
			return nil, errBadBox
		}
		v = append(v, box{string(b[4:8]), b[8:n]})
		b = b[n:]
	}
	return v, nil
}

// parseMoof returns the samples of every track fragment of a moof payload; moofStart is the stream offset of the moof box.
func parseMoof(payload []byte, moofStart uint64) ([]sampleRef, error) {
	var out []sampleRef
	kids, err := children(payload)
	if err != nil {
		return nil, err
	}
	for _, k := range kids {
		if k.typ != "traf" {
			continue
		}
		base, defSize := moofStart, uint32(0)
		parts, err := children(k.payload)
		if err != nil {
			return nil, err
		}
		for _, c := range parts {
			p := c.payload
			switch c.typ {
			case "tfhd":
				f, err := be32(p, 0)
				if err != nil {
					return nil, err
				}
				flags := f & 0x00FFFFFF
				at := 8
				if flags&0x1 != 0 {
					if at+8 > len(p) {
						return nil, errBadBox
					}
					base = binary.BigEndian.Uint64(p[at:])
					at += 8
				}
				if flags&0x2 != 0 {
					at += 4
				}
				if flags&0x8 != 0 {
					at += 4
				}
				if flags&0x10 != 0 {
					if defSize, err = be32(p, at); err != nil {
						return nil, err
					}
				}
			case "trun":
				f, err := be32(p, 0)
				if err != nil {
					return nil, err
				}
				flags := f & 0x00FFFFFF
				count, err := be32(p, 4)
				if err != nil {
					return nil, err
				}
				at, off := 8, base
				if flags&0x1 != 0 {
					d, err := be32(p, at)
					if err != nil {
						return nil, err
					}
					off = uint64(int64(base) + int64(int32(d)))
					at += 4
				}
				if flags&0x4 != 0 {
					at += 4
				}
				for i := uint32(0); i < count; i++ {
					if flags&0x100 != 0 {
						at += 4
					}
					size := defSize
					if flags&0x200 != 0 {
						if size, err = be32(p, at); err != nil {
							return nil, err
						}
						at += 4
					}
					if flags&0x400 != 0 {
						at += 4
					}
					if flags&0x800 != 0 {
						at += 4
					}
					out = append(out, sampleRef{off, size})
					off += uint64(size)
				}
			}
		}
	}
	return out, nil
}
