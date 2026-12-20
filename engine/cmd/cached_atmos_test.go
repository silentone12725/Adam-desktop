package main

import (
	"encoding/binary"
	"math"
	"os"
	"path/filepath"
	"testing"
)

func atmosWAV(t *testing.T, samples int, fill func(i int) float32) (*os.File, os.FileInfo) {
	t.Helper()
	h := make([]byte, 44)
	copy(h[0:], "RIFF")
	binary.LittleEndian.PutUint32(h[4:], 0xFFFFFFFF)
	copy(h[8:], "WAVEfmt ")
	binary.LittleEndian.PutUint32(h[16:], 16)
	binary.LittleEndian.PutUint16(h[20:], 3)
	binary.LittleEndian.PutUint16(h[22:], 2)
	copy(h[36:], "data")
	binary.LittleEndian.PutUint32(h[40:], 0xFFFFFFFF)
	b := make([]byte, 0, 44+4*samples)
	b = append(b, h...)
	for i := 0; i < samples; i++ {
		b = binary.LittleEndian.AppendUint32(b, math.Float32bits(fill(i)))
	}
	p := filepath.Join(t.TempDir(), "x-atmos.m4a")
	if err := os.WriteFile(p, b, 0o600); err != nil {
		t.Fatal(err)
	}
	f, err := os.Open(p)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { f.Close() })
	fi, _ := f.Stat()
	return f, fi
}

func TestCachedAtmosPlayable(t *testing.T) {
	good, gfi := atmosWAV(t, 200000, func(i int) float32 { return float32(math.Sin(float64(i) / 20)) })
	if !cachedAtmosPlayable(good, gfi, "1", "atmos") {
		t.Fatal("real audio was condemned")
	}
	silent, sfi := atmosWAV(t, 200000, func(int) float32 { return 0 })
	if cachedAtmosPlayable(silent, sfi, "2", "atmos") {
		t.Fatal("silent file was kept")
	}
	noise, nfi := atmosWAV(t, 200000, func(int) float32 { return float32(math.NaN()) })
	if cachedAtmosPlayable(noise, nfi, "3", "atmos") {
		t.Fatal("non-float data was kept")
	}
	if !cachedAtmosPlayable(silent, sfi, "2", "alac") {
		t.Fatal("other codecs must not be checked here")
	}
	short, shfi := atmosWAV(t, 100, func(int) float32 { return 0.5 })
	if cachedAtmosPlayable(short, shfi, "4", "atmos") {
		t.Fatal("truncated file was kept")
	}
	raw := filepath.Join(t.TempDir(), "r")
	os.WriteFile(raw, make([]byte, 100000), 0o600)
	rf, _ := os.Open(raw)
	defer rf.Close()
	rfi, _ := rf.Stat()
	if cachedAtmosPlayable(rf, rfi, "5", "atmos") {
		t.Fatal("non-WAV was kept")
	}
}
