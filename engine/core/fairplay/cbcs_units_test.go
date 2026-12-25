package fairplay

import (
	"bufio"
	"bytes"
	"context"
	"strings"
	"testing"

	"github.com/itouakirai/mp4ff/mp4"
)

type failAt struct{ n int }

func (w *failAt) Write(p []byte) (int, error) {
	if w.n <= 0 {
		return 0, bufio.ErrBufferFull
	}
	w.n--
	return len(p), nil
}

// smallRW writes straight through so that every write failure shows at once.
func smallRW(w *failAt) *bufio.ReadWriter {
	return bufio.NewReadWriter(bufio.NewReader(strings.NewReader("")), bufio.NewWriterSize(w, 1))
}

func TestKeyHandshakeWriteFailures(t *testing.T) {
	if err := sendKeyHandshake(smallRW(&failAt{}), "1", ""); err != nil {
		t.Errorf("no key to send: %v", err)
	}
	long := strings.Repeat("k", 40)
	var handshake, seek []string
	for n := range 100 {
		if err := sendKeyHandshake(smallRW(&failAt{n}), "123456", long); err != nil {
			handshake = append(handshake, err.Error())
		}
		s := &cbcsSkipSource{adamID: "123456", keyURIs: []string{"a", long}}
		if err := s.sendSeekFragKey(1, smallRW(&failAt{n})); err != nil {
			seek = append(seek, err.Error())
		}
	}
	for name, got := range map[string]string{"send adamID": strings.Join(handshake, ";"), "switch keys": strings.Join(seek, ";")} {
		if !strings.Contains(got, name) {
			t.Errorf("%q never reported: %q", name, got)
		}
	}
	if !strings.Contains(strings.Join(handshake, ";"), "send key") || !strings.Contains(strings.Join(seek, ";"), "send key 1") {
		t.Errorf("key write failures lost: %q %q", handshake, seek)
	}
}

func TestSkippingPastTheEndOfAFile(t *testing.T) {
	if _, _, err := skipStartFragments(bufio.NewReader(bytes.NewReader(nil)), 0, 2); err == nil {
		t.Error("skipped fragments of an empty file")
	}
	if _, _, err := skipStartFragments(bufio.NewReader(strings.NewReader("garbage that is no box")), 0, 1); err == nil {
		t.Error("skipped fragments of garbage")
	}
	if skipFragTfdtDelta(&mp4.Fragment{}) != 0 || patchAlacFragment(&mp4.Fragment{}, 7) != 7 {
		t.Error("a fragment without a moof moved the clock")
	}
}

// A fragment without a tfdt gets one in front of its samples, and the track's default duration is what counts.
func TestPatchAddsAMissingDecodeTime(t *testing.T) {
	frag := alacLikeFragment(t, 1, 3, 0)
	traf := frag.Moof.Traf
	var kept []mp4.Box
	for _, c := range traf.Children {
		if c.Type() != "tfdt" {
			kept = append(kept, c)
		}
	}
	traf.Children, traf.Tfdt = kept, nil
	traf.Tfhd.Flags |= 0x000008
	traf.Tfhd.DefaultSampleDuration = 1000
	traf.Truns[0].Flags &^= 0x000100 // durations come from the header
	want := skipFragTfdtDelta(frag)
	next := patchAlacFragment(frag, 500)
	if want != 3000 || next != 3500 {
		t.Errorf("delta = %d, next = %d", want, next)
	}
	order := ""
	for _, c := range traf.Children {
		order += c.Type() + " "
	}
	if !strings.Contains(order, "tfdt trun") || traf.Tfdt.BaseMediaDecodeTime() != 500 {
		t.Errorf("children = %s", order)
	}
}

func TestPatchDurationWithoutAMovieTimescale(t *testing.T) {
	init := mp4.CreateEmptyInit()
	init.AddEmptyTrack(44100, "audio", "en")
	init.Moov.Mvhd.Timescale = 0
	patchMoovDuration(init, 2000)
	if init.Moov.Mvhd.Duration != 2000 || init.Moov.Trak.Mdia.Mdhd.Duration != 88200 {
		t.Errorf("durations = %d %d", init.Moov.Mvhd.Duration, init.Moov.Trak.Mdia.Mdhd.Duration)
	}
}

func TestDialingNothingIsAnError(t *testing.T) {
	if _, err := DialerFromAddr("127.0.0.1:1").DialCBCS(context.Background()); err == nil || !strings.Contains(err.Error(), "cbcs dial") {
		t.Errorf("err = %v", err)
	}
}
