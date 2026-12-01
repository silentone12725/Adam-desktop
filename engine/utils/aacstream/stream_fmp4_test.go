package aacstream

import (
	"bytes"
	"context"
	"encoding/binary"
	"errors"
	"io"
	"log"
	"testing"

	"engine/core/pipeline"
	"github.com/itouakirai/mp4ff/mp4"
)

const (
	testSampleDur   = 1024
	testSamplesPer  = 4
	testFragTicks   = testSampleDur * testSamplesPer
	testSampleBytes = 16
)

func quietLog(t *testing.T) {
	t.Helper()
	prev := log.Writer()
	log.SetOutput(io.Discard)
	t.Cleanup(func() { log.SetOutput(prev) })
}

// testInit encodes an init segment with one track of mediaType ("audio" or "video") and the given timescale.
func testInit(t *testing.T, mediaType string, timescale uint32, extraBoxes ...[]byte) []byte {
	t.Helper()
	init := mp4.CreateEmptyInit()
	init.AddEmptyTrack(timescale, mediaType, "und")
	var buf bytes.Buffer
	// Encode ftyp then any junk boxes then moov, the way Apple's streams interleave pssh/free boxes.
	if err := init.Ftyp.Encode(&buf); err != nil {
		t.Fatal(err)
	}
	for _, b := range extraBoxes {
		buf.Write(b)
	}
	if err := init.Moov.Encode(&buf); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

func rawBox(typ string, payload []byte) []byte {
	b := make([]byte, 8+len(payload))
	binary.BigEndian.PutUint32(b, uint32(len(b)))
	copy(b[4:], typ)
	copy(b[8:], payload)
	return b
}

// testFragment encodes one moof+mdat with testSamplesPer samples in track trackID; tfdt starts at decodeTime.
func testFragment(t *testing.T, seq, trackID uint32, decodeTime uint64) []byte {
	t.Helper()
	f, err := mp4.CreateFragment(seq, trackID)
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i < testSamplesPer; i++ {
		f.AddFullSample(mp4.FullSample{
			Sample:     mp4.Sample{Flags: mp4.SyncSampleFlags, Dur: testSampleDur, Size: testSampleBytes},
			DecodeTime: decodeTime + uint64(i*testSampleDur),
			Data:       bytes.Repeat([]byte{byte(seq)}, testSampleBytes),
		})
	}
	var buf bytes.Buffer
	if err := f.Encode(&buf); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

func concat(parts ...[]byte) []byte { return bytes.Join(parts, nil) }

func decodeOut(t *testing.T, b []byte) *mp4.File {
	t.Helper()
	f, err := mp4.DecodeFile(bytes.NewReader(b))
	if err != nil {
		t.Fatalf("output is not a valid fMP4: %v", err)
	}
	return f
}

func fragments(f *mp4.File) []*mp4.Fragment {
	var out []*mp4.Fragment
	for _, s := range f.Segments {
		out = append(out, s.Fragments...)
	}
	return out
}

func TestAudioTimescale(t *testing.T) {
	init, _, err := readInitSegment(bytes.NewReader(testInit(t, "audio", 48000)))
	if err != nil {
		t.Fatal(err)
	}
	if got := audioTimescale(init); got != 48000 {
		t.Errorf("timescale = %d, want 48000", got)
	}
	if got := audioTimescale(mp4.NewMP4Init()); got != 44100 {
		t.Errorf("an init with no moov must fall back to 44100, got %d", got)
	}
	empty := mp4.CreateEmptyInit() // moov with no tracks
	if got := audioTimescale(empty); got != 44100 {
		t.Errorf("an init with no tracks must fall back to 44100, got %d", got)
	}
}

func TestFragDurationTicks(t *testing.T) {
	if fragDurationTicks(&mp4.Fragment{}) != 0 {
		t.Error("a fragment with no moof has no duration")
	}
	frag, _ := mp4.CreateFragment(1, 1)
	if fragDurationTicks(frag) != 0 {
		t.Error("a fragment with no samples has no duration")
	}
	f, err := mp4.DecodeFile(bytes.NewReader(concat(testInit(t, "audio", 44100), testFragment(t, 1, 1, 0))))
	if err != nil {
		t.Fatal(err)
	}
	if got := fragDurationTicks(fragments(f)[0]); got != testFragTicks {
		t.Errorf("duration = %d, want %d", got, testFragTicks)
	}
}

func TestPatchFragTfdtSetsTheAccumulatedTimeAndTrackID(t *testing.T) {
	f := decodeOut(t, concat(testInit(t, "audio", 44100), testFragment(t, 1, 7, 99999)))
	frag := fragments(f)[0]
	next := patchFragTfdt(frag, 8192, 44100)
	if next != 8192+testFragTicks {
		t.Errorf("next = %d, want %d", next, 8192+testFragTicks)
	}
	if got := frag.Moof.Traf.Tfdt.BaseMediaDecodeTime(); got != 8192 || frag.Moof.Traf.Tfdt.Version != 1 {
		t.Errorf("tfdt = %d version %d", got, frag.Moof.Traf.Tfdt.Version)
	}
	if frag.Moof.Traf.Tfhd.TrackID != 1 {
		t.Errorf("track id = %d, want 1", frag.Moof.Traf.Tfhd.TrackID)
	}
	if got := patchFragTfdt(&mp4.Fragment{}, 123, 44100); got != 123 {
		t.Errorf("a fragment with no moof leaves the accumulator alone, got %d", got)
	}
}

func TestPatchFragTfdtInsertsAMissingTfdtBeforeTheTrun(t *testing.T) {
	f := decodeOut(t, concat(testInit(t, "audio", 44100), testFragment(t, 1, 1, 0)))
	frag := fragments(f)[0]
	var kept []mp4.Box
	for _, c := range frag.Moof.Traf.Children {
		if c.Type() != "tfdt" {
			kept = append(kept, c)
		}
	}
	frag.Moof.Traf.Children, frag.Moof.Traf.Tfdt = kept, nil
	sizeBefore := frag.Moof.Size()
	patchFragTfdt(frag, 4096, 44100)
	if frag.Moof.Traf.Tfdt == nil || frag.Moof.Traf.Tfdt.BaseMediaDecodeTime() != 4096 {
		t.Fatalf("tfdt = %+v", frag.Moof.Traf.Tfdt)
	}
	if frag.Moof.Size() <= sizeBefore {
		t.Error("adding a tfdt must grow the moof")
	}
	var order []string
	for _, c := range frag.Moof.Traf.Children {
		order = append(order, c.Type())
	}
	tfdtAt, trunAt := -1, -1
	for i, ty := range order {
		if ty == "tfdt" {
			tfdtAt = i
		}
		if ty == "trun" {
			trunAt = i
		}
	}
	if tfdtAt < 0 || tfdtAt > trunAt {
		t.Errorf("tfdt must come before trun, order = %v", order)
	}
}

func TestNormalizeAudioFragKeepsTheDecodeTime(t *testing.T) {
	f := decodeOut(t, concat(testInit(t, "audio", 44100), testFragment(t, 1, 5, 123456)))
	frag := fragments(f)[0]
	normalizeAudioFrag(frag)
	if frag.Moof.Traf.Tfhd.TrackID != 1 || frag.Moof.Traf.Tfdt.BaseMediaDecodeTime() != 123456 || frag.Moof.Traf.Tfdt.Version != 1 {
		t.Errorf("track=%d tfdt=%d v%d", frag.Moof.Traf.Tfhd.TrackID, frag.Moof.Traf.Tfdt.BaseMediaDecodeTime(), frag.Moof.Traf.Tfdt.Version)
	}
	normalizeAudioFrag(&mp4.Fragment{}) // no moof: must not panic
}

func TestReadInitSegment(t *testing.T) {
	junk := rawBox("free", []byte("padding")) // consumed and dropped, like a pssh
	init, off, err := readInitSegment(bytes.NewReader(testInit(t, "audio", 44100, junk, rawBox("pssh", make([]byte, 24)))))
	if err != nil || init.Moov == nil || init.Ftyp == nil {
		t.Fatalf("init=%+v err=%v", init, err)
	}
	if off == 0 {
		t.Error("the offset must advance past every consumed box")
	}
	var out bytes.Buffer
	init.Encode(&out)
	if bytes.Contains(out.Bytes(), []byte("pssh")) || bytes.Contains(out.Bytes(), []byte("free")) {
		t.Error("only ftyp and moov may reach the output")
	}
	if _, _, err := readInitSegment(bytes.NewReader(nil)); err == nil {
		t.Error("an empty stream has no init segment")
	}
	var onlyJunk []byte
	for i := 0; i < 70; i++ {
		onlyJunk = append(onlyJunk, rawBox("free", nil)...)
	}
	if _, _, err := readInitSegment(bytes.NewReader(onlyJunk)); err == nil {
		t.Error("a stream that never produces a moov must stop after a bounded number of boxes")
	}
}

func TestReadNextFragment(t *testing.T) {
	frag1 := testFragment(t, 1, 1, 0)
	var off uint64
	got, err := readNextFragment(bytes.NewReader(concat(rawBox("styp", []byte("msdh")), rawBox("sidx", make([]byte, 24)), rawBox("free", nil), frag1)), &off)
	if err != nil || got.Moof == nil || got.Mdat == nil {
		t.Fatalf("a fragment behind CMAF boxes must be read: %v", err)
	}
	if _, err := readNextFragment(bytes.NewReader(nil), new(uint64)); !errors.Is(err, io.EOF) {
		t.Errorf("a clean end between fragments is io.EOF, got %v", err)
	}
	if _, err := readNextFragment(bytes.NewReader(rawBox("mdat", []byte("orphan"))), new(uint64)); !errors.Is(err, io.EOF) {
		t.Errorf("an mdat with no moof is skipped, leaving a clean EOF, got %v", err)
	}
	// Truncation must never look like a normal end: callers treat io.EOF as "complete".
	for name, data := range map[string][]byte{
		"cut inside a box":     frag1[:len(frag1)-5],
		"moof without an mdat": frag1[:binary.BigEndian.Uint32(frag1)],
	} {
		_, err := readNextFragment(bytes.NewReader(data), new(uint64))
		if err == nil || errors.Is(err, io.EOF) && !errors.Is(err, io.ErrUnexpectedEOF) {
			t.Errorf("%s: want a truncation error, got %v", name, err)
		}
	}
}

func TestDecryptMP4StreamingPassesUnencryptedAudioThrough(t *testing.T) {
	quietLog(t)
	in := concat(testInit(t, "audio", 44100), testFragment(t, 1, 3, 0), testFragment(t, 2, 3, testFragTicks))
	var out bytes.Buffer
	if err := DecryptMP4Streaming(context.Background(), bytes.NewReader(in), []byte("0123456789abcdef"), nil, &out); err != nil {
		t.Fatal(err)
	}
	frags := fragments(decodeOut(t, out.Bytes()))
	if len(frags) != 2 {
		t.Fatalf("%d fragments written, want 2", len(frags))
	}
	for i, fr := range frags {
		if fr.Moof.Traf.Tfhd.TrackID != 1 {
			t.Errorf("fragment %d: audio track id must be normalised to 1, got %d", i, fr.Moof.Traf.Tfhd.TrackID)
		}
		if got := fr.Moof.Traf.Tfdt.BaseMediaDecodeTime(); got != uint64(i*testFragTicks) {
			t.Errorf("fragment %d: absolute tfdt must be kept, got %d", i, got)
		}
		if !bytes.Equal(fr.Mdat.Data, bytes.Repeat([]byte{byte(i + 1)}, testSamplesPer*testSampleBytes)) {
			t.Errorf("fragment %d: payload changed", i)
		}
	}
}

func TestDecryptMP4StreamingLeavesVideoFragmentsUntouched(t *testing.T) {
	quietLog(t)
	in := concat(testInit(t, "video", 90000), testFragment(t, 1, 4, 777))
	var out bytes.Buffer
	if err := DecryptMP4Streaming(context.Background(), bytes.NewReader(in), []byte("0123456789abcdef"), nil, &out); err != nil {
		t.Fatal(err)
	}
	fr := fragments(decodeOut(t, out.Bytes()))[0]
	if fr.Moof.Traf.Tfhd.TrackID != 4 || fr.Moof.Traf.Tfdt.BaseMediaDecodeTime() != 777 {
		t.Errorf("video fragments pass through untouched, got track %d tfdt %d", fr.Moof.Traf.Tfhd.TrackID, fr.Moof.Traf.Tfdt.BaseMediaDecodeTime())
	}
}

func TestDecryptMP4StreamingWithDebugLogging(t *testing.T) {
	quietLog(t)
	adamDebug = true
	t.Cleanup(func() { adamDebug = false })
	in := concat(testInit(t, "audio", 44100), testFragment(t, 1, 1, 0), testFragment(t, 2, 1, testFragTicks))
	var plain, logged bytes.Buffer
	adamDebug = false
	if err := DecryptMP4Streaming(context.Background(), bytes.NewReader(in), []byte("k"), nil, &plain); err != nil {
		t.Fatal(err)
	}
	adamDebug = true
	if err := DecryptMP4Streaming(context.Background(), bytes.NewReader(in), []byte("k"), nil, &logged); err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(plain.Bytes(), logged.Bytes()) {
		t.Error("debug logging must never change the output")
	}
}

func TestDecryptMP4StreamingErrors(t *testing.T) {
	quietLog(t)
	good := concat(testInit(t, "audio", 44100), testFragment(t, 1, 1, 0))
	key := []byte("0123456789abcdef")
	cases := map[string]struct {
		in   []byte
		want string
	}{
		"no init segment":    {nil, "init segment"},
		"truncated fragment": {good[:len(good)-4], "read fragment"},
	}
	for name, c := range cases {
		err := DecryptMP4Streaming(context.Background(), bytes.NewReader(c.in), key, nil, io.Discard)
		if err == nil || !bytes.Contains([]byte(err.Error()), []byte(c.want)) {
			t.Errorf("%s: got %v, want it to mention %q", name, err, c.want)
		}
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if err := DecryptMP4Streaming(ctx, bytes.NewReader(good), key, nil, io.Discard); !errors.Is(err, context.Canceled) {
		t.Errorf("a cancelled context must stop the stream, got %v", err)
	}
	if err := DecryptMP4Streaming(context.Background(), bytes.NewReader(good), key, nil, failWriter{}); err == nil {
		t.Error("a failing writer must be an error")
	}
	// The error from writing a fragment, not only the init segment.
	if err := DecryptMP4Streaming(context.Background(), bytes.NewReader(good), key, nil, &failAfter{n: len(testInit(t, "audio", 44100))}); err == nil {
		t.Error("a writer that fails on the first fragment must be an error")
	}
}

type failWriter struct{}

func (failWriter) Write([]byte) (int, error) { return 0, errors.New("disk full") }

type failAfter struct{ n, written int }

func (f *failAfter) Write(p []byte) (int, error) {
	if f.written >= f.n {
		return 0, errors.New("disk full")
	}
	f.written += len(p)
	return len(p), nil
}

func TestPassthroughStreamingNormalisesTfdtFromZero(t *testing.T) {
	in := concat(testInit(t, "audio", 44100), testFragment(t, 1, 9, 5000), testFragment(t, 2, 9, 5000), testFragment(t, 3, 9, 5000))
	var out bytes.Buffer
	if err := PassthroughStreaming(context.Background(), bytes.NewReader(in), &out); err != nil {
		t.Fatal(err)
	}
	for i, fr := range fragments(decodeOut(t, out.Bytes())) {
		if got := fr.Moof.Traf.Tfdt.BaseMediaDecodeTime(); got != uint64(i*testFragTicks) {
			t.Errorf("fragment %d: tfdt = %d, want %d (apple's repeated tfdts must be made monotonic)", i, got, i*testFragTicks)
		}
		if fr.Moof.Traf.Tfhd.TrackID != 1 {
			t.Errorf("fragment %d: track id = %d", i, fr.Moof.Traf.Tfhd.TrackID)
		}
	}
}

func TestPassthroughStreamingSeeksWithinTheSegment(t *testing.T) {
	var frs [][]byte
	for i := uint32(1); i <= 5; i++ {
		frs = append(frs, testFragment(t, i, 1, 0))
	}
	in := concat(append([][]byte{testInit(t, "audio", 44100)}, frs...)...)
	// The segment starts at 100 s; the user asked for 100 s + 2.5 fragments, so two fragments are dropped.
	ctx := pipeline.ContextWithActualStart(context.Background(), 100)
	ctx = pipeline.ContextWithSeekTarget(ctx, 100+2.5*testFragTicks/44100.0)
	var out bytes.Buffer
	if err := PassthroughStreaming(ctx, bytes.NewReader(in), &out); err != nil {
		t.Fatal(err)
	}
	got := fragments(decodeOut(t, out.Bytes()))
	if len(got) != 3 {
		t.Fatalf("%d fragments written, want 3 (the first two end before the seek target)", len(got))
	}
	want := uint64(100*44100 + 2*testFragTicks)
	if tf := got[0].Moof.Traf.Tfdt.BaseMediaDecodeTime(); tf != want {
		t.Errorf("first kept fragment tfdt = %d, want %d", tf, want)
	}
}

func TestPassthroughStreamingErrors(t *testing.T) {
	if err := PassthroughStreaming(context.Background(), bytes.NewReader(nil), io.Discard); err == nil {
		t.Error("no init segment must be an error")
	}
	good := concat(testInit(t, "audio", 44100), testFragment(t, 1, 1, 0))
	if err := PassthroughStreaming(context.Background(), bytes.NewReader(good[:len(good)-3]), io.Discard); err == nil {
		t.Error("a truncated fragment must be an error")
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if err := PassthroughStreaming(ctx, bytes.NewReader(good), io.Discard); !errors.Is(err, context.Canceled) {
		t.Errorf("got %v", err)
	}
	if err := PassthroughStreaming(context.Background(), bytes.NewReader(good), failWriter{}); err == nil {
		t.Error("a failing writer must be an error")
	}
	if err := PassthroughStreaming(context.Background(), bytes.NewReader(good), &failAfter{n: len(testInit(t, "audio", 44100))}); err == nil {
		t.Error("a writer failing on a fragment must be an error")
	}
}

func TestIsNoSencBox(t *testing.T) {
	if !isNoSencBox(ErrNoSencBox) || !isNoSencBox(errors.New("no senc box in traf")) || !isNoSencBox(errors.Join(errors.New("x"), ErrNoSencBox)) {
		t.Error("the sentinel must be recognised by identity, message and wrapping")
	}
	if isNoSencBox(nil) || isNoSencBox(errors.New("other")) {
		t.Error("anything else is a real error")
	}
}
