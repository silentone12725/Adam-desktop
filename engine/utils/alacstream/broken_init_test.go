package alacstream

import (
	"bufio"
	"bytes"
	"errors"
	"io"
	"strings"
	"testing"

	"github.com/itouakirai/mp4ff/mp4"
)

func TestInitChannelCountOfOddInitSegments(t *testing.T) {
	if InitChannelCount(nil) != 0 || InitChannelCount(&mp4.InitSegment{}) != 0 {
		t.Error("no moov must count 0 channels")
	}
	empty := mp4.CreateEmptyInit()
	if InitChannelCount(empty) != 0 {
		t.Error("no track")
	}
	empty.AddEmptyTrack(44100, "audio", "en")
	if InitChannelCount(empty) != 0 {
		t.Error("a track with no sample entry")
	}
	stsd := empty.Moov.Trak.Mdia.Minf.Stbl.Stsd
	stsd.Enca = &mp4.AudioSampleEntryBox{ChannelCount: 6}
	if got := InitChannelCount(empty); got != 6 {
		t.Errorf("encrypted entry: %d", got)
	}
	stsd.Enca = nil
	stsd.Children = []mp4.Box{mp4.CreateAudioSampleEntryBox("mp4a", 2, 16, 44100, nil)}
	if got := InitChannelCount(empty); got != 2 {
		t.Errorf("clear entry: %d", got)
	}
}

// ScanDecrypted reports unreadable files as such, never as bad audio.
func TestScanDecryptedStructuralErrors(t *testing.T) {
	good := plainFile(t, 2, 12, func(int, int) byte { return 0x20 })
	noMvex := mp4.CreateEmptyInit()
	noMvex.Moov.Mvex = nil
	var bare bytes.Buffer
	if err := noMvex.Encode(&bare); err != nil {
		t.Fatal(err)
	}
	for name, data := range map[string][]byte{"no defaults": bare.Bytes(), "cut fragment": good[:len(good)-20]} {
		if err := ScanDecrypted(bytes.NewReader(data)); err == nil || errors.Is(err, ErrImplausibleAudio) {
			t.Errorf("%s: %v", name, err)
		}
	}
}

func TestDecryptFragmentRefusesIncompleteBoxes(t *testing.T) {
	conn := bufio.NewReadWriter(bufio.NewReader(strings.NewReader("")), bufio.NewWriter(io.Discard))
	frag, err := mp4.CreateFragment(1, 1)
	if err != nil {
		t.Fatal(err)
	}
	frag.AddFullSample(mp4.FullSample{Sample: mp4.Sample{Dur: 1, Size: 16}, Data: make([]byte, 16)})
	sinf := func(scheme string) *mp4.SinfBox {
		return &mp4.SinfBox{Schm: &mp4.SchmBox{SchemeType: scheme}, Schi: &mp4.SchiBox{Tenc: &mp4.TencBox{}}}
	}
	for name, c := range map[string]struct {
		info mp4.DecryptTrackInfo
		want string
	}{
		"incomplete": {mp4.DecryptTrackInfo{Sinf: &mp4.SinfBox{}}, "incomplete sinf"},
		"scheme":     {mp4.DecryptTrackInfo{Sinf: sinf("cenc")}, "not supported"},
		"no senc":    {mp4.DecryptTrackInfo{Sinf: sinf("cbcs")}, "no senc"},
	} {
		err := DecryptFragment(frag, map[uint32]mp4.DecryptTrackInfo{1: c.info}, conn)
		if err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("%s: %v", name, err)
		}
	}
	if err := DecryptFragment(frag, map[uint32]mp4.DecryptTrackInfo{9: {}}, conn); err == nil {
		t.Error("unknown track accepted")
	}
	if err := DecryptFragment(&mp4.Fragment{}, nil, conn); err == nil {
		t.Error("no moof accepted")
	}
	// an unencrypted track is left alone
	if err := DecryptFragment(frag, map[uint32]mp4.DecryptTrackInfo{1: {}}, conn); err != nil {
		t.Errorf("clear track: %v", err)
	}
}
