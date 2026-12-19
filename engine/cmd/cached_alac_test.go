package main

import (
	"bytes"
	"os"
	"path/filepath"
	"testing"

	"github.com/itouakirai/mp4ff/mp4"
)

func cacheFile(t *testing.T, first byte) (*os.File, os.FileInfo) {
	t.Helper()
	init := mp4.CreateEmptyInit()
	init.AddEmptyTrack(44100, "audio", "en")
	if err := init.Moov.Trak.SetAACDescriptor(2, 44100); err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := init.Encode(&out); err != nil {
		t.Fatal(err)
	}
	frag, err := mp4.CreateFragment(1, 1)
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 20; i++ {
		data := make([]byte, 64)
		data[0] = first
		frag.AddFullSample(mp4.FullSample{Sample: mp4.Sample{Dur: 4096, Size: 64}, Data: data})
	}
	if err := frag.Encode(&out); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), "1-alac.m4a")
	if err := os.WriteFile(path, out.Bytes(), 0o600); err != nil {
		t.Fatal(err)
	}
	f, err := os.Open(path)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { f.Close() })
	fi, _ := f.Stat()
	return f, fi
}

func TestCachedALACPlayable(t *testing.T) {
	f, fi := cacheFile(t, 0x20)
	if !cachedALACPlayable(f, fi, "1", "alac") {
		t.Fatal("a good cache file was refused")
	}
	bad, bfi := cacheFile(t, 0xe0)
	if cachedALACPlayable(bad, bfi, "2", "alac") {
		t.Fatal("a cache file of noise was accepted")
	}
	// Only lossless entries are judged: AAC and other codecs are never scanned.
	if !cachedALACPlayable(bad, bfi, "2", "aac") {
		t.Fatal("a non-ALAC cache entry was scanned")
	}
	// A refused file is not remembered as good.
	if cachedALACPlayable(bad, bfi, "2", "alac") {
		t.Fatal("a refused file was remembered as good")
	}
}
