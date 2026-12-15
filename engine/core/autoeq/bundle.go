package autoeq

import (
	"compress/gzip"
	"embed"
	"encoding/json"
	"io"
	"sort"
	"strings"
	"sync"
)

// The baked-in presets: every AutoEQ model with its parametric profile for the default target, so search and Apply work offline
// and for a model AutoEQ later removes. The file is optional (see bundle/README.txt); without it nothing here is used.
//
//go:embed bundle
var bundleFS embed.FS

const bundleFile = "bundle/autoeq-presets.bin.gz"

// BundleEntry is one model with its default-target profile.
type BundleEntry struct {
	Name   string       `json:"name"`
	Source string       `json:"source"`
	Rig    string       `json:"rig,omitempty"`
	Form   string       `json:"form"`
	Preamp float64      `json:"preamp"`
	Bands  [][3]float64 `json:"-"`
	Raw    [][]any      `json:"bands"` // [type, freq, gain, q]
}

// Bundle is the decoded file.
type Bundle struct {
	Date    string        `json:"date"`
	Entries []BundleEntry `json:"models"`
}

var (
	bundleOnce sync.Once
	bundleData *Bundle
	bundleSrc  = func() (io.ReadCloser, error) { return bundleFS.Open(bundleFile) } // replaced in tests
)

// LoadBundle returns the baked-in presets, or nil when this build has none.
func LoadBundle() *Bundle {
	bundleOnce.Do(func() {
		f, err := bundleSrc()
		if err != nil {
			return
		}
		defer f.Close()
		zr, err := gzip.NewReader(f)
		if err != nil {
			return
		}
		var b Bundle
		if json.NewDecoder(zr).Decode(&b) == nil && len(b.Entries) > 0 {
			bundleData = &b
		}
	})
	return bundleData
}

// ResetBundleForTest forgets the decoded bundle and swaps its source.
func ResetBundleForTest(src func() (io.ReadCloser, error)) {
	bundleOnce = sync.Once{}
	bundleData = nil
	if src == nil {
		src = func() (io.ReadCloser, error) { return bundleFS.Open(bundleFile) }
	}
	bundleSrc = src
}

// Models lists the bundle's models in the same shape the live index has.
func (b *Bundle) Models() []Model {
	out := make([]Model, 0, len(b.Entries))
	for _, e := range b.Entries {
		out = append(out, Model{Name: e.Name, Source: e.Source, Rig: e.Rig, Form: e.Form})
	}
	sort.Slice(out, func(i, j int) bool { return strings.ToLower(out[i].Name) < strings.ToLower(out[j].Name) })
	return out
}

// Settings is the stored default-target profile of a model (ok false when the model is not in the bundle).
func (b *Bundle) Settings(source, form, name, rig string) (*Settings, bool) {
	for _, e := range b.Entries {
		if e.Name == name && e.Source == source && e.Form == form && e.Rig == rig {
			s := &Settings{Preamp: e.Preamp, Bands: make([]Band, 0, len(e.Raw))}
			for _, r := range e.Raw {
				if len(r) != 4 {
					return nil, false
				}
				t, _ := r[0].(string)
				f, _ := r[1].(float64)
				g, _ := r[2].(float64)
				q, _ := r[3].(float64)
				s.Bands = append(s.Bands, Band{Type: t, Freq: f, Gain: g, Q: q, Enabled: true})
			}
			return s, true
		}
	}
	return nil, false
}
