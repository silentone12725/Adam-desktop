//go:build !windows

package export

import (
	"context"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"testing"
)

// keepOriginal with FLAC conversion leaves the FLAC and the .m4a, and no hidden temp file.
func TestKeepOriginalKeepsTheM4A(t *testing.T) {
	bin := t.TempDir()
	// Stands in for ffmpeg: writes its last argument.
	if err := os.WriteFile(filepath.Join(bin, "ffmpeg"), []byte("#!/bin/sh\nfor last; do :; done\necho flac > \"$last\"\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin)
	dir := t.TempDir()
	tmp := filepath.Join(dir, ".job.am-export.tmp")
	if err := os.WriteFile(tmp, []byte("alac"), 0o644); err != nil {
		t.Fatal(err)
	}
	m := &Manager{}
	job := &ExportJob{ID: "job", Phase: PhaseDownloading}
	req := ExportRequest{OutputDir: dir, Capabilities: ExportCapabilities{Lossless: true}, Options: ExportOptions{ConvertToFLAC: true, KeepOriginal: true}}
	m.runPostProcess(context.Background(), req, job, TrackMeta{}, tmp, filepath.Join(dir, "song.flac"))
	entries, err := os.ReadDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, e := range entries {
		names = append(names, e.Name())
	}
	sort.Strings(names)
	if got := strings.Join(names, " "); got != "song.flac song.m4a" || job.Phase != PhaseDone {
		t.Fatalf("files %q, phase %s (%s)", got, job.Phase, job.Error)
	}
}
