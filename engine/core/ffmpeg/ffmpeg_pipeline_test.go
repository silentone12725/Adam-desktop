package ffmpeg

import (
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"math"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"engine/core/autoeq"
)

// The config and cache directories resolve once per process, so the package points them at a throw-away
// tree first, with a user-supplied HRTF WAV in place (GetHRTFSet is cached for the process, and a custom
// WAV wins over the system SOFA file, which keeps these tests independent of the machine they run on).
func TestMain(m *testing.M) {
	root, err := os.MkdirTemp("", "ffmpeg-test-")
	if err != nil {
		panic(err)
	}
	cfg := filepath.Join(root, "config", "adam")
	os.MkdirAll(cfg, 0o700)
	os.Setenv("XDG_CONFIG_HOME", filepath.Join(root, "config"))
	os.Setenv("XDG_CACHE_HOME", filepath.Join(root, "cache"))
	hdr := make([]byte, 44)
	copy(hdr, "RIFF")
	binary.LittleEndian.PutUint32(hdr[24:], 44100)
	os.WriteFile(filepath.Join(cfg, "hrtf.wav"), hdr, 0o600)
	code := m.Run()
	os.RemoveAll(root)
	os.Exit(code)
}

// fakeFFmpeg puts a script named ffmpeg first on PATH. It records its arguments and stdin size, writes
// "FAKE-MP4" to stdout and exits with the given code (printing stderr text first when code != 0).
func fakeFFmpeg(t *testing.T, exitCode int, stderr string) (argsFile, stdinFile string) {
	t.Helper()
	dir := t.TempDir()
	argsFile = filepath.Join(dir, "args")
	stdinFile = filepath.Join(dir, "stdin")
	script := "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '" + argsFile + "'\n" +
		"cat > '" + stdinFile + "'\n" +
		"if [ " + string(rune('0'+exitCode)) + " -ne 0 ]; then echo '" + stderr + "' >&2; exit " + string(rune('0'+exitCode)) + "; fi\n" +
		"printf FAKE-MP4\n"
	if err := os.WriteFile(filepath.Join(dir, "ffmpeg"), []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", dir+string(os.PathListSeparator)+os.Getenv("PATH"))
	return argsFile, stdinFile
}

func readLines(t *testing.T, path string) []string {
	t.Helper()
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	return strings.Split(strings.TrimRight(string(b), "\n"), "\n")
}

type bytesSource struct {
	data []byte
	err  error
}

func (s bytesSource) Stream(ctx context.Context, w io.Writer) error {
	if _, err := w.Write(s.data); err != nil {
		return err
	}
	return s.err
}

func argAfter(args []string, flag string) string {
	for i, a := range args {
		if a == flag && i+1 < len(args) {
			return args[i+1]
		}
	}
	return ""
}

func writeEQ(t *testing.T, s *autoeq.Settings) {
	t.Helper()
	if err := autoeq.SaveSettings(s); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { autoeq.SaveSettings(&autoeq.Settings{}) })
}

func TestEQFilterChainAndAppendEQ(t *testing.T) {
	writeEQ(t, &autoeq.Settings{})
	if got := eqFilterChain(); got != "" {
		t.Errorf("no EQ configured: chain = %q", got)
	}
	if got := appendEQ("aresample=48000"); got != "aresample=48000" {
		t.Errorf("appendEQ without EQ must leave the base alone, got %q", got)
	}
	writeEQ(t, &autoeq.Settings{Bands: []autoeq.Band{{Type: "PK", Freq: 1000, Gain: 2, Q: 1, Enabled: true}}})
	want := "equalizer=f=1000:t=q:w=1.0000:g=2.00"
	if got := eqFilterChain(); got != want {
		t.Errorf("chain = %q, want %q", got, want)
	}
	if got := appendEQ("aresample=48000"); got != "aresample=48000,"+want {
		t.Errorf("appendEQ = %q", got)
	}
	os.WriteFile(filepath.Join(os.Getenv("XDG_CONFIG_HOME"), "adam", "eq.json"), []byte("{broken"), 0o600)
	if got := appendEQ("x"); got != "x" {
		t.Errorf("an unreadable eq.json must not break the stream, got %q", got)
	}
}

func TestStreamCrossfeedFilterArguments(t *testing.T) {
	writeEQ(t, &autoeq.Settings{})
	argsFile, stdinFile := fakeFFmpeg(t, 0, "")
	var out bytes.Buffer
	if err := NewBinauralStereoSource(bytesSource{data: []byte("alac-bytes")}).Stream(context.Background(), &out); err != nil {
		t.Fatal(err)
	}
	if out.String() != "FAKE-MP4" {
		t.Errorf("stdout = %q", out.String())
	}
	if in, _ := os.ReadFile(stdinFile); string(in) != "alac-bytes" {
		t.Errorf("ffmpeg stdin = %q", in)
	}
	args := readLines(t, argsFile)
	if argAfter(args, "-af") != stereoFilter || argAfter(args, "-b:a") != "256k" || argAfter(args, "-f") != "mp4" || args[len(args)-1] != "pipe:1" {
		t.Errorf("args = %q", args)
	}
	if argAfter(args, "-movflags") != "frag_keyframe+empty_moov+default_base_moof" {
		t.Errorf("fragmented MP4 flags missing: %q", args)
	}
}

func TestStreamMultichannelUsesTheCustomHRTF(t *testing.T) {
	writeEQ(t, &autoeq.Settings{Bands: []autoeq.Band{{Type: "LSC", Freq: 100, Gain: 1, Q: 0.7, Enabled: true}}})
	argsFile, _ := fakeFFmpeg(t, 0, "")
	hrtf, err := GetHRTFSet()
	if err != nil || hrtf == nil || hrtf.Mode != "multich" || hrtf.PresetName != "custom" || hrtf.SampleRate != 44100 {
		t.Fatalf("GetHRTFSet = %+v, %v", hrtf, err)
	}
	if again, _ := GetHRTFSet(); again != hrtf {
		t.Error("GetHRTFSet must return the cached set")
	}
	var out bytes.Buffer
	if err := NewBinauralSource(bytesSource{data: []byte("ec3")}).Stream(context.Background(), &out); err != nil {
		t.Fatal(err)
	}
	args := readLines(t, argsFile)
	fc := argAfter(args, "-filter_complex")
	for _, want := range []string{"[0:a][1:a]headphone=map='FL|FC|FR|BL|BR|SL|SR':hrir=multich", "loudnorm", "aresample=48000", "lowshelf=f=100"} {
		if !strings.Contains(fc, want) {
			t.Errorf("filter graph %q lacks %q", fc, want)
		}
	}
	if argAfter(args, "-i") != "pipe:0" || !strings.Contains(strings.Join(args, " "), hrtf.MultichWAV) {
		t.Errorf("inputs wrong: %q", args)
	}
}

func TestStreamHRTFStereoBuildsOneInputPerSpeaker(t *testing.T) {
	writeEQ(t, &autoeq.Settings{})
	argsFile, _ := fakeFFmpeg(t, 0, "")
	set := &HRTFSet{Mode: "stereo", IRPaths: map[string]string{}}
	for _, ch := range []string{"FL", "FR", "FC", "BL", "BR", "SL", "SR", "LFE"} {
		set.IRPaths[ch] = "/ir/" + ch + ".wav"
	}
	var out bytes.Buffer
	if err := NewBinauralSource(bytesSource{data: []byte("x")}).streamHRTF(context.Background(), &out, set); err != nil {
		t.Fatal(err)
	}
	args := readLines(t, argsFile)
	var inputs []string
	for i, a := range args {
		if a == "-i" {
			inputs = append(inputs, args[i+1])
		}
	}
	want := []string{"pipe:0", "/ir/FL.wav", "/ir/FR.wav", "/ir/FC.wav", "/ir/BL.wav", "/ir/BR.wav", "/ir/SL.wav", "/ir/SR.wav", "/ir/LFE.wav"}
	if strings.Join(inputs, ",") != strings.Join(want, ",") {
		t.Errorf("inputs = %v\nwant     %v", inputs, want)
	}
	fc := argAfter(args, "-filter_complex")
	if !strings.HasPrefix(fc, "[0:a][1:a][2:a][3:a][4:a][5:a][6:a][7:a][8:a]headphone=map='FL|FR|FC|BL|BR|SL|SR|LFE':hrir=stereo,loudnorm,aresample=48000") {
		t.Errorf("filter graph = %q", fc)
	}
}

func TestRunFFmpegReportsFailures(t *testing.T) {
	writeEQ(t, &autoeq.Settings{})
	fakeFFmpeg(t, 1, "Unrecognized option")
	err := NewBinauralStereoSource(bytesSource{data: []byte("x")}).Stream(context.Background(), io.Discard)
	if err == nil || !strings.Contains(err.Error(), "Unrecognized option") || !strings.Contains(err.Error(), "binaural: ffmpeg") {
		t.Errorf("ffmpeg's stderr must reach the caller, got %v", err)
	}
	fakeFFmpeg(t, 0, "")
	boom := errors.New("upstream broke")
	err = NewBinauralStereoSource(bytesSource{data: []byte("x"), err: boom}).Stream(context.Background(), io.Discard)
	if !errors.Is(err, boom) {
		t.Errorf("an inner-source failure must be reported, got %v", err)
	}
}

func TestStreamWithoutFFmpegOnPath(t *testing.T) {
	t.Setenv("PATH", t.TempDir())
	err := NewBinauralSource(bytesSource{}).Stream(context.Background(), io.Discard)
	if err == nil || !strings.Contains(err.Error(), "ffmpeg not found") {
		t.Errorf("got %v", err)
	}
}

func TestRunFFmpegStopsWhenTheContextIsCancelled(t *testing.T) {
	dir := t.TempDir()
	os.WriteFile(filepath.Join(dir, "ffmpeg"), []byte("#!/bin/sh\nexec sleep 30\n"), 0o755)
	t.Setenv("PATH", dir+string(os.PathListSeparator)+os.Getenv("PATH"))
	ctx, cancel := context.WithTimeout(context.Background(), 150*time.Millisecond)
	defer cancel()
	done := make(chan error, 1)
	go func() { done <- NewBinauralStereoSource(bytesSource{data: []byte("x")}).Stream(ctx, io.Discard) }()
	select {
	case err := <-done:
		if err == nil {
			t.Error("a cancelled stream must report an error")
		}
	case <-time.After(5 * time.Second):
		t.Fatal("Stream did not return after the context was cancelled")
	}
}

func TestNearestSOFAMeasurement(t *testing.T) {
	pos := [][2]float64{{0, 0}, {30, 0}, {330, 0}, {90, 40}, {359, 0}}
	cases := []struct {
		az, el float64
		want   int
	}{
		{0, 0, 0}, {28, 3, 1}, {-30 + 360, 0, 2}, {100, 30, 3},
		{358, 0, 4}, // 358° is one degree from 359° and not 358° away from 0°
	}
	for _, c := range cases {
		if got := nearestSOFAMeasurement(pos, c.az, c.el); got != c.want {
			t.Errorf("nearest(%v,%v) = %d, want %d", c.az, c.el, got, c.want)
		}
	}
	if got := nearestSOFAMeasurement(nil, 10, 0); got != 0 {
		t.Errorf("no measurements must give index 0, got %d", got)
	}
}

func TestWriteStereoWAVHeaderAndData(t *testing.T) {
	path := filepath.Join(t.TempDir(), "ir.wav")
	if err := writeStereoWAV(path, []float64{0.5, -0.25}, []float64{1, 0}, 48000); err != nil {
		t.Fatal(err)
	}
	b, _ := os.ReadFile(path)
	le := binary.LittleEndian
	if string(b[0:4]) != "RIFF" || string(b[8:12]) != "WAVE" || string(b[12:16]) != "fmt " || string(b[38:42]) != "data" {
		t.Fatalf("bad chunk ids in %q", b[:46])
	}
	if le.Uint16(b[20:]) != 3 || le.Uint16(b[22:]) != 2 || le.Uint32(b[24:]) != 48000 || le.Uint16(b[34:]) != 32 {
		t.Errorf("fmt: format=%d channels=%d rate=%d bits=%d", le.Uint16(b[20:]), le.Uint16(b[22:]), le.Uint32(b[24:]), le.Uint16(b[34:]))
	}
	if le.Uint32(b[4:]) != uint32(len(b)-8) || le.Uint32(b[42:]) != 16 {
		t.Errorf("sizes: riff=%d (file %d) data=%d", le.Uint32(b[4:]), len(b), le.Uint32(b[42:]))
	}
	got := []float32{}
	for i := 46; i+4 <= len(b); i += 4 {
		got = append(got, math.Float32frombits(le.Uint32(b[i:])))
	}
	want := []float32{0.5, 1, -0.25, 0} // interleaved L,R,L,R
	for i := range want {
		if got[i] != want[i] {
			t.Fatalf("samples = %v, want %v", got, want)
		}
	}
	if _, err := os.Stat(path + ".tmp"); !os.IsNotExist(err) {
		t.Error("the temp file must not be left behind")
	}
	if err := writeStereoWAV(filepath.Join(t.TempDir(), "x.wav"), []float64{1}, []float64{1, 2}, 48000); err == nil {
		t.Error("channels of different length must be an error")
	}
	if err := writeStereoWAV(filepath.Join(t.TempDir(), "no", "such", "dir.wav"), []float64{1}, []float64{1}, 48000); err == nil {
		t.Error("an unwritable path must be an error")
	}
}

func TestWavSampleRate(t *testing.T) {
	dir := t.TempDir()
	mk := func(name string, sr uint32, n int) string {
		b := make([]byte, n)
		if n >= 28 {
			binary.LittleEndian.PutUint32(b[24:], sr)
		}
		p := filepath.Join(dir, name)
		os.WriteFile(p, b, 0o600)
		return p
	}
	if sr, err := wavSampleRate(mk("ok.wav", 96000, 44)); err != nil || sr != 96000 {
		t.Errorf("got %d, %v", sr, err)
	}
	if _, err := wavSampleRate(mk("zero.wav", 0, 44)); err == nil {
		t.Error("a zero sample rate must be an error")
	}
	if _, err := wavSampleRate(mk("short.wav", 0, 10)); err == nil {
		t.Error("a truncated header must be an error")
	}
	if _, err := wavSampleRate(filepath.Join(dir, "missing.wav")); err == nil {
		t.Error("a missing file must be an error")
	}
}

func TestCollectWAVPathsNeedsAllEightChannels(t *testing.T) {
	dir := t.TempDir()
	if _, ok := collectWAVPaths(dir); ok {
		t.Fatal("an empty directory is not a complete set")
	}
	for _, sp := range hrtf7dot1 {
		os.WriteFile(filepath.Join(dir, sp.name+".wav"), []byte("x"), 0o600)
	}
	paths, ok := collectWAVPaths(dir)
	if !ok || len(paths) != 8 || paths["LFE"] != filepath.Join(dir, "LFE.wav") {
		t.Fatalf("paths = %v ok=%v", paths, ok)
	}
	os.Remove(filepath.Join(dir, "SR.wav"))
	if _, ok := collectWAVPaths(dir); ok {
		t.Error("a missing channel must make the set incomplete")
	}
}

func TestExtractHRTFSetReusesAMatchingStamp(t *testing.T) {
	cache, err := hrtfCacheDir()
	if err != nil {
		t.Fatal(err)
	}
	sofa := filepath.Join(t.TempDir(), "fake.sofa")
	os.WriteFile(sofa, []byte("not a real sofa"), 0o600)
	fi, _ := os.Stat(sofa)
	for _, sp := range hrtf7dot1 {
		os.WriteFile(filepath.Join(cache, sp.name+".wav"), []byte("x"), 0o600)
	}
	stamp := filepath.Join(cache, "stamp.json")
	rec, _ := json.Marshal(stampRecord{SofaPath: sofa, ModNS: fi.ModTime().UnixNano(), SR: 44100})
	os.WriteFile(stamp, rec, 0o600)
	t.Cleanup(func() { os.RemoveAll(cache) })

	set, err := extractHRTFSet(sofa)
	if err != nil || set.Mode != "stereo" || set.SampleRate != 44100 || len(set.IRPaths) != 8 {
		t.Fatalf("a valid stamp must short-circuit the Python extraction: %+v, %v", set, err)
	}
	if _, err := extractHRTFSet(filepath.Join(t.TempDir(), "absent.sofa")); err == nil {
		t.Error("a missing SOFA file must be an error")
	}
}
