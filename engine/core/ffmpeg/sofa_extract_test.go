package ffmpeg

import (
	"bytes"
	"encoding/binary"
	"math"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

// fakePython puts a python3 on PATH that prints blob (or fails), standing in for h5py.
func fakePython(t *testing.T, blob []byte, fail bool) {
	t.Helper()
	if runtime.GOOS == "windows" {
		t.Skip("shell script")
	}
	dir := t.TempDir()
	data := filepath.Join(dir, "blob")
	os.WriteFile(data, blob, 0o600)
	script := "#!/bin/sh\n/bin/cat '" + data + "'\n"
	if fail {
		script = "#!/bin/sh\necho 'no module named h5py' >&2\nexit 1\n"
	}
	if err := os.WriteFile(filepath.Join(dir, "python3"), []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", dir)
}

func sofaBlob(positions [][2]float64) []byte {
	var b bytes.Buffer
	b.WriteString("SOFA")
	binary.Write(&b, binary.LittleEndian, []int32{int32(len(positions)), 2, 44100})
	for i := range positions {
		for n := range 4 {
			binary.Write(&b, binary.LittleEndian, math.Float64bits(float64(i)+float64(n)/10))
		}
	}
	for _, p := range positions {
		binary.Write(&b, binary.LittleEndian, p)
	}
	return b.Bytes()
}

func TestExtractHRTFSetPicksTheNearestMeasurementPerSpeaker(t *testing.T) {
	sofa := filepath.Join(t.TempDir(), "set.sofa")
	os.WriteFile(sofa, []byte("hdf5"), 0o600)
	dir, err := hrtfCacheDir()
	if err != nil {
		t.Fatal(err)
	}
	os.RemoveAll(dir)
	t.Cleanup(func() { os.RemoveAll(dir) })

	if _, err := extractHRTFSet(filepath.Join(t.TempDir(), "absent")); err == nil {
		t.Error("a missing SOFA file was extracted")
	}
	fakePython(t, nil, true)
	if _, err := extractHRTFSet(sofa); err == nil || !strings.Contains(err.Error(), "h5py") {
		t.Errorf("reader failure = %v", err)
	}
	fakePython(t, []byte("junk"), false)
	if _, err := extractHRTFSet(sofa); err == nil {
		t.Error("junk accepted")
	}

	fakePython(t, sofaBlob([][2]float64{{0, 0}, {90, 0}, {270, 0}}), false)
	set, err := extractHRTFSet(sofa)
	if err != nil {
		t.Fatal(err)
	}
	if set.SampleRate != 44100 || len(set.IRPaths) != 8 || set.Mode != "stereo" {
		t.Fatalf("set = %+v", set)
	}
	// FL (30 degrees) is nearest to the front measurement, SL to the left one
	fc, _ := os.ReadFile(set.IRPaths["FC"])
	fl, _ := os.ReadFile(set.IRPaths["FL"])
	sl, _ := os.ReadFile(set.IRPaths["SL"])
	if !bytes.Equal(fc, fl) || bytes.Equal(fc, sl) {
		t.Error("speakers were mapped to the wrong measurements")
	}
	// unchanged source: served from the stamp without running the reader again
	fakePython(t, nil, true)
	if again, err := extractHRTFSet(sofa); err != nil || again.SampleRate != 44100 {
		t.Errorf("cached = %+v %v", again, err)
	}
	// a blocked output file is reported
	os.Remove(filepath.Join(dir, "stamp.json"))
	os.Remove(filepath.Join(dir, "FL.wav"))
	os.MkdirAll(filepath.Join(dir, "FL.wav", "x"), 0o700)
	fakePython(t, sofaBlob([][2]float64{{0, 0}}), false)
	if _, err := extractHRTFSet(sofa); err == nil || !strings.Contains(err.Error(), "FL") {
		t.Errorf("write failure = %v", err)
	}
}

func TestWriteStereoWAVRefusesUnevenEars(t *testing.T) {
	if err := writeStereoWAV(filepath.Join(t.TempDir(), "x.wav"), []float64{1}, nil, 1); err == nil {
		t.Error("uneven responses accepted")
	}
	if err := writeStereoWAV(filepath.Join(t.TempDir(), "no", "x.wav"), []float64{1}, []float64{1}, 1); err == nil {
		t.Error("written into a missing directory")
	}
}
