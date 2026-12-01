package alacstream

import (
	"bufio"
	"bytes"
	"strings"
	"testing"

	"github.com/itouakirai/mp4ff/mp4"
)

func audioInit(t *testing.T, entries ...string) *mp4.InitSegment {
	t.Helper()
	init := mp4.CreateEmptyInit()
	init.AddEmptyTrack(44100, "audio", "und")
	stsd := init.Moov.Trak.Mdia.Minf.Stbl.Stsd
	for _, name := range entries {
		stsd.AddChild(mp4.CreateAudioSampleEntryBox(name, 2, 16, 44100, nil))
	}
	return init
}

func TestSanitizeInitRejectsUnusableTracks(t *testing.T) {
	two := mp4.CreateEmptyInit()
	two.AddEmptyTrack(44100, "audio", "und")
	two.AddEmptyTrack(44100, "audio", "und")
	for name, init := range map[string]*mp4.InitSegment{
		"nil":               nil,
		"no moov":           mp4.NewMP4Init(),
		"no tracks":         mp4.CreateEmptyInit(),
		"two tracks":        two,
		"differing entries": audioInit(t, "alac", "enca"),
		"three entries":     audioInit(t, "alac", "alac", "alac"),
	} {
		if err := SanitizeInit(init); err == nil {
			t.Errorf("%s: want an error", name)
		}
	}
	noStsd := audioInit(t)
	noStsd.Moov.Trak.Mdia.Minf.Stbl.Stsd = nil
	if err := SanitizeInit(noStsd); err == nil || !strings.Contains(err.Error(), "sample description") {
		t.Errorf("a track with no stsd must be refused, got %v", err)
	}
}

func TestSanitizeInitCollapsesDuplicateEntriesAndAddsMvex(t *testing.T) {
	init := audioInit(t, "alac", "alac")
	init.Moov.Mvex = nil
	var kept []mp4.Box
	for _, c := range init.Moov.Children {
		if c.Type() != "mvex" {
			kept = append(kept, c)
		}
	}
	init.Moov.Children = kept
	if err := SanitizeInit(init); err != nil {
		t.Fatal(err)
	}
	stsd := init.Moov.Trak.Mdia.Minf.Stbl.Stsd
	if stsd.SampleCount != 1 || len(stsd.Children) != 1 {
		t.Errorf("duplicate sample entries must collapse to one, got %d/%d", stsd.SampleCount, len(stsd.Children))
	}
	if init.Moov.Mvex == nil || init.Moov.Mvex.Trex == nil || init.Moov.Mvex.Trex.TrackID != init.Moov.Trak.Tkhd.TrackID || init.Moov.Mvex.Trex.DefaultSampleDuration != 4096 {
		t.Errorf("a missing mvex must be injected so players know the file is fragmented: %+v", init.Moov.Mvex)
	}

	single := audioInit(t, "alac")
	if err := SanitizeInit(single); err != nil || single.Moov.Mvex == nil {
		t.Errorf("a single entry is fine and keeps its mvex: %v", err)
	}
}

func TestFilterSbgpSgpdRemovesOnlyEncryptionGroups(t *testing.T) {
	seamSbgp := &mp4.SbgpBox{GroupingType: "seam"}
	seigSbgp := &mp4.SbgpBox{GroupingType: "seig"}
	rollSbgp := &mp4.SbgpBox{GroupingType: "roll"}
	seigSgpd := &mp4.SgpdBox{GroupingType: "seig"}
	rollSgpd := &mp4.SgpdBox{GroupingType: "roll"}
	other := &mp4.StszBox{}
	out, removed := FilterSbgpSgpd([]mp4.Box{seamSbgp, rollSbgp, seigSbgp, seigSgpd, rollSgpd, other})
	if len(out) != 3 || out[0] != mp4.Box(rollSbgp) || out[1] != mp4.Box(rollSgpd) || out[2] != mp4.Box(other) {
		t.Errorf("remaining = %v", out)
	}
	if want := seamSbgp.Size() + seigSbgp.Size() + seigSgpd.Size(); removed != want {
		t.Errorf("bytes removed = %d, want %d", removed, want)
	}
}

func TestTransformInitOnAClearInit(t *testing.T) {
	init := audioInit(t, "alac")
	tracks, err := TransformInit(init)
	if err != nil {
		t.Fatal(err)
	}
	ti, ok := tracks[init.Moov.Trak.Tkhd.TrackID]
	if !ok || ti.Sinf != nil {
		t.Errorf("a clear track must be listed without sinf: %+v", tracks)
	}
}

func fragmentBytes(t *testing.T, trackID uint32) *mp4.Fragment {
	t.Helper()
	f, err := mp4.CreateFragment(1, trackID)
	if err != nil {
		t.Fatal(err)
	}
	f.AddFullSample(mp4.FullSample{Sample: mp4.Sample{Flags: mp4.SyncSampleFlags, Dur: 4096, Size: 8}, Data: bytes.Repeat([]byte{7}, 8)})
	var buf bytes.Buffer
	if err := f.Encode(&buf); err != nil {
		t.Fatal(err)
	}
	dec, err := mp4.DecodeFile(bytes.NewReader(append(encodedInit(t, trackID), buf.Bytes()...)))
	if err != nil {
		t.Fatal(err)
	}
	return dec.Segments[0].Fragments[0]
}

func encodedInit(t *testing.T, trackID uint32) []byte {
	t.Helper()
	init := mp4.CreateEmptyInit()
	for i := uint32(0); i < trackID; i++ {
		init.AddEmptyTrack(44100, "audio", "und")
	}
	var buf bytes.Buffer
	if err := init.Encode(&buf); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

func nullConn() *bufio.ReadWriter {
	return bufio.NewReadWriter(bufio.NewReader(bytes.NewReader(nil)), bufio.NewWriter(&bytes.Buffer{}))
}

func sinf(scheme string, withTenc bool) *mp4.SinfBox {
	s := &mp4.SinfBox{Schm: &mp4.SchmBox{SchemeType: scheme}, Schi: &mp4.SchiBox{}}
	if withTenc {
		s.Schi.Tenc = &mp4.TencBox{DefaultCryptByteBlock: 1}
	}
	return s
}

func TestDecryptFragmentRejectsMalformedInput(t *testing.T) {
	conn := nullConn()
	if err := DecryptFragment(&mp4.Fragment{}, nil, conn); err == nil || !strings.Contains(err.Error(), "no moof") {
		t.Errorf("a fragment with no moof must be refused, got %v", err)
	}
	frag := fragmentBytes(t, 1)
	if err := DecryptFragment(frag, map[uint32]mp4.DecryptTrackInfo{}, conn); err == nil || !strings.Contains(err.Error(), "could not find decryption info") {
		t.Errorf("an unknown track must be refused, got %v", err)
	}
	for name, ti := range map[string]mp4.DecryptTrackInfo{
		"incomplete sinf":    {TrackID: 1, Sinf: sinf("cbcs", false)},
		"unsupported scheme": {TrackID: 1, Sinf: sinf("cenc", true)},
		"no senc":            {TrackID: 1, Sinf: sinf("cbcs", true)},
	} {
		err := DecryptFragment(fragmentBytes(t, 1), map[uint32]mp4.DecryptTrackInfo{1: ti}, conn)
		if err == nil {
			t.Errorf("%s: want an error", name)
		}
	}
	noTfhd := fragmentBytes(t, 1)
	noTfhd.Moof.Traf.Tfhd = nil
	if err := DecryptFragment(noTfhd, map[uint32]mp4.DecryptTrackInfo{1: {TrackID: 1}}, conn); err == nil || !strings.Contains(err.Error(), "tfhd") {
		t.Errorf("a traf with no tfhd must be refused, got %v", err)
	}
}

func TestDecryptFragmentLeavesAnUnencryptedTrackAlone(t *testing.T) {
	frag := fragmentBytes(t, 1)
	before := frag.Moof.Traf.Trun.DataOffset
	if err := DecryptFragment(frag, map[uint32]mp4.DecryptTrackInfo{1: {TrackID: 1}}, nullConn()); err != nil {
		t.Fatal(err)
	}
	if frag.Moof.Traf.Trun.DataOffset != before {
		t.Errorf("with nothing removed the data offset must not move (%d -> %d)", before, frag.Moof.Traf.Trun.DataOffset)
	}
}
