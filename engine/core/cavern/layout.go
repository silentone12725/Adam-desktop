package cavern

import (
	"encoding/binary"
	"fmt"
	"io"
	"strings"
)

// Layout is what CavernPipeServer renders to. Binaural is the headphone virtualizer (stereo); the others place the JOC
// objects on a speaker layout, one output channel per speaker, in the order of the WAV channel mask.
type Layout string

const (
	Binaural Layout = "binaural"
	S51      Layout = "5.1"
	S71      Layout = "7.1"
	S712     Layout = "7.1.2"
	S714     Layout = "7.1.4"
)

// Layouts lists every layout, binaural first.
var Layouts = []Layout{Binaural, S51, S71, S712, S714}

// ParseLayout returns the layout named s.
func ParseLayout(s string) (Layout, bool) {
	for _, l := range Layouts {
		if string(l) == s {
			return l, true
		}
	}
	return Binaural, false
}

// speaker is a channel of Save.dat: elevation (X, negative above), azimuth (Y) and whether it carries only LFE.
type speaker struct {
	x, y int
	lfe  bool
}

var (
	spFL  = speaker{0, -30, false}
	spFR  = speaker{0, 30, false}
	spFC  = speaker{0, 0, false}
	spLFE = speaker{0, 0, true}
	spRL  = speaker{0, -150, false}
	spRR  = speaker{0, 150, false}
	spSL  = speaker{0, -110, false}
	spSR  = speaker{0, 110, false}
	spTFL = speaker{-45, -70, false}
	spTFR = speaker{-45, 70, false}
	spTRL = speaker{-45, -150, false}
	spTRR = speaker{-45, 150, false}
)

// speakers are Cavern's own standard layouts (ChannelPrototype.HomeStandardMatrix for 6, 8, 10 and 12 channels), in its order.
func (l Layout) speakers() []speaker {
	switch l {
	case S51:
		return []speaker{spFL, spFR, spFC, spLFE, spSL, spSR}
	case S71:
		return []speaker{spFL, spFR, spFC, spLFE, spRL, spRR, spSL, spSR}
	case S712:
		return []speaker{spFL, spFR, spFC, spLFE, spRL, spRR, spSL, spSR, spTFL, spTFR}
	case S714:
		return []speaker{spFL, spFR, spFC, spLFE, spRL, spRR, spSL, spSR, spTFL, spTFR, spTRL, spTRR}
	}
	return []speaker{{0, -30, false}, {0, 30, false}}
}

// Channels is the output channel count: what the pipe header says and what the WAV carries.
func (l Layout) Channels() int { return len(l.speakers()) }

// SaveDat is the Save.dat that sets this layout: the channel count, each channel's elevation, azimuth and LFE flag, the
// environment (type, size), and the HeadphoneVirtualizer flag.
func (l Layout) SaveDat() string {
	if l == Binaural {
		return minimalSaveDat
	}
	var b strings.Builder
	fmt.Fprintf(&b, "%d\n", len(l.speakers()))
	for _, s := range l.speakers() {
		lfe := "False"
		if s.lfe {
			lfe = "True"
		}
		fmt.Fprintf(&b, "%d\n%d\n%s\n", s.x, s.y, lfe)
	}
	b.WriteString("0\n10\n7\n10\nFalse\n")
	return b.String()
}

// WavMask is the WAV channel mask. Cavern's channel order is the ascending order of these bits for every layout.
func (l Layout) WavMask() uint32 {
	masks := []struct {
		s speaker
		m uint32
	}{
		{spFL, 0x1}, {spFR, 0x2}, {spFC, 0x4}, {spLFE, 0x8}, {spRL, 0x10}, {spRR, 0x20},
		{spSL, 0x200}, {spSR, 0x400}, {spTFL, 0x1000}, {spTFR, 0x4000}, {spTRL, 0x8000}, {spTRR, 0x20000},
	}
	var out uint32
	for _, s := range l.speakers() {
		for _, m := range masks {
			if m.s == s {
				out |= m.m
			}
		}
	}
	return out
}

// handshake is what the layout is rendered with: mandatory frames and update rate. Cavern's documentation recommends 24 at
// 64 for E-AC-3 with JOC; the binaural mode keeps 1 and 1024.
func (l Layout) handshake() (frames byte, rate uint32) {
	if l == Binaural {
		return 1, 1024
	}
	return 24, 64
}

// Label is what the session reports as spatialAudio.
func (l Layout) Label() string {
	if l == Binaural {
		return "binaural-lossless"
	}
	return "speakers-" + string(l)
}

// writeWAVHeaderFor writes the streaming header of this layout: the 44-byte stereo one, or a WAVE_FORMAT_EXTENSIBLE one with
// the channel mask, both with an open-ended data chunk.
func writeWAVHeaderFor(w io.Writer, l Layout) error {
	if l == Binaural {
		return writeStreamingWAVHeader(w)
	}
	const rate, bits = 48000, 32
	ch := uint16(l.Channels())
	align := ch * bits / 8
	le := binary.LittleEndian
	b := make([]byte, 68)
	copy(b[0:4], "RIFF")
	le.PutUint32(b[4:8], 0xFFFFFFFF)
	copy(b[8:12], "WAVE")
	copy(b[12:16], "fmt ")
	le.PutUint32(b[16:20], 40)
	le.PutUint16(b[20:22], 0xFFFE) // WAVE_FORMAT_EXTENSIBLE
	le.PutUint16(b[22:24], ch)
	le.PutUint32(b[24:28], rate)
	le.PutUint32(b[28:32], rate*uint32(align))
	le.PutUint16(b[32:34], align)
	le.PutUint16(b[34:36], bits)
	le.PutUint16(b[36:38], 22) // cbSize
	le.PutUint16(b[38:40], bits)
	le.PutUint32(b[40:44], l.WavMask())
	// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
	copy(b[44:60], []byte{0x03, 0, 0, 0, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71})
	copy(b[60:64], "data")
	le.PutUint32(b[64:68], 0xFFFFFFFF)
	_, err := w.Write(b)
	return err
}
