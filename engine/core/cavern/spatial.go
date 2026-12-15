package cavern

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"

	"engine/internal/appdir"
)

const spatialFile = "spatial.json"

// Mode is the renderer an Atmos track gets: the Label is what a session reports as spatialAudio.
type Mode struct {
	Layout Layout
	Lossy  bool // FFmpeg HRTF to AAC instead of Cavern PCM
}

// Label is what the session reports as spatialAudio.
func (m Mode) Label() string {
	if m.Lossy {
		return "binaural"
	}
	return m.Layout.Label()
}

// FFmpegAvailable reports whether ffmpeg runs from PATH.
func FFmpegAvailable() bool {
	_, err := exec.LookPath("ffmpeg")
	return err == nil
}

// ModeFor picks the renderer for given availability and layout. A speaker layout needs Cavern (FFmpeg cannot place JOC
// objects on speakers); without it the headphone render is the answer.
func ModeFor(cavern, ffmpeg bool, l Layout) (Mode, bool) {
	switch {
	case cavern:
		return Mode{Layout: l}, true
	case ffmpeg:
		return Mode{Layout: Binaural, Lossy: true}, true
	}
	return Mode{}, false
}

// CurrentMode is the renderer available now.
func CurrentMode() (Mode, bool) { return ModeFor(IsAvailable(), FFmpegAvailable(), LoadLayout()) }

// LoadLayout reads the chosen output layout (~/.config/adam/spatial.json); binaural when nothing is saved or the file is unreadable.
func LoadLayout() Layout { return loadLayoutIn(appdir.Config()) }

func loadLayoutIn(dir string) Layout {
	b, err := os.ReadFile(filepath.Join(dir, spatialFile))
	if err != nil {
		return Binaural
	}
	var s struct {
		Layout string `json:"layout"`
	}
	if json.Unmarshal(b, &s) != nil {
		return Binaural
	}
	l, _ := ParseLayout(s.Layout)
	return l
}

// SaveLayout stores the chosen output layout.
func SaveLayout(l Layout) error { return saveLayoutIn(appdir.Config(), l) }

func saveLayoutIn(dir string, l Layout) error {
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return err
	}
	b, _ := json.Marshal(struct {
		Layout string `json:"layout"`
	}{string(l)})
	tmp := filepath.Join(dir, spatialFile+".tmp")
	if err := os.WriteFile(tmp, b, 0o644); err != nil {
		return err
	}
	return os.Rename(tmp, filepath.Join(dir, spatialFile))
}
