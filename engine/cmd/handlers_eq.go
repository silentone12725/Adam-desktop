package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"math"
	"net/http"
	"runtime"
	"strconv"
	"strings"
	"unicode"

	"engine/core/apple"
	"engine/core/autoeq"
	"engine/core/cavern"
	ffm "engine/core/ffmpeg"
	"engine/core/pipeline"
)

const (
	maxEQBody  = 64 << 10
	maxEQBands = 64
	maxEQField = 200
)

var cavernInstaller = cavern.NewInstaller()

// registerEQRoutes wires the AutoEQ, spatial-audio and Cavern install routes.
func (s *APIServer) registerEQRoutes(t *routeTable) {
	t.handleFunc("GET /api/v1/eq", routeJSON, cors(s.handleEQGet))
	t.handleFunc("PUT /api/v1/eq", routeJSON, cors(s.handleEQPut))
	t.handleFunc("DELETE /api/v1/eq", routeJSON, cors(s.handleEQDelete))
	t.handleFunc("GET /api/v1/eq/models", routeJSON, cors(s.handleEQModels))
	t.handleFunc("GET /api/v1/eq/targets", routeJSON, cors(s.handleEQTargets))
	t.handleFunc("GET /api/v1/eq/bands", routeJSON, cors(s.handleEQBands))
	t.handleFunc("GET /api/v1/eq/response", routeJSON, cors(s.handleEQResponse))
	t.handleFunc("POST /api/v1/eq/apply", routeJSON, cors(s.handleEQApply))
	t.handleFunc("GET /api/v1/eq/export", routeJSON, cors(s.handleEQExport))
	t.handleFunc("POST /api/v1/eq/import", routeJSON, cors(s.handleEQImport))
	t.handleFunc("GET /api/v1/spatial", routeJSON, cors(s.handleSpatialGet))
	t.handleFunc("PUT /api/v1/spatial", routeJSON, cors(s.handleSpatialPut))
	t.handleFunc("GET /api/v1/cavern", routeJSON, cors(s.handleCavernGet))
	t.handleFunc("POST /api/v1/cavern/install", routeJSON, cors(s.handleCavernInstall))
}

func eqFail(w http.ResponseWriter, status int, what string, err error) {
	log.Printf("[eq] %s: %v", what, err)
	http.Error(w, what+" failed", status)
}

// validateEQ checks what a client may store: finite numbers in a sane range, a known filter type, a bounded band count.
func validateEQ(s *autoeq.Settings) error {
	if math.IsNaN(s.Preamp) || s.Preamp < -60 || s.Preamp > 20 {
		return errors.New("preamp must be between -60 and 20 dB")
	}
	if len(s.Bands) > maxEQBands {
		return fmt.Errorf("at most %d bands", maxEQBands)
	}
	for i, b := range s.Bands {
		switch {
		case b.Type != "PK" && b.Type != "LSC" && b.Type != "HSC":
			return fmt.Errorf("band %d: type must be PK, LSC or HSC", i+1)
		case !(b.Freq >= 10 && b.Freq <= 24000):
			return fmt.Errorf("band %d: frequency must be between 10 and 24000 Hz", i+1)
		case !(b.Gain >= -40 && b.Gain <= 40):
			return fmt.Errorf("band %d: gain must be between -40 and 40 dB", i+1)
		case !(b.Q >= 0.05 && b.Q <= 100):
			return fmt.Errorf("band %d: Q must be between 0.05 and 100", i+1)
		}
	}
	return nil
}

// applyEQToVLC puts the saved EQ on the libvlc player too, so lossless playback follows it as a ten-band approximation.
func (s *APIServer) applyEQToVLC(set *autoeq.Settings) {
	if s.vlcPlayer == nil {
		return
	}
	if set == nil {
		s.vlcPlayer.SetEqualizer(0, nil)
		return
	}
	if pre, amps, ok := set.VLCEqualizer(); ok {
		s.vlcPlayer.SetEqualizer(pre, &amps)
		return
	}
	s.vlcPlayer.SetEqualizer(0, nil)
}

// applySavedEQ is called once at start so the first lossless track already follows the saved EQ.
func (s *APIServer) applySavedEQ() {
	if set, err := autoeq.LoadSettings(); err == nil {
		s.applyEQToVLC(set)
	}
}

func (s *APIServer) saveEQ(w http.ResponseWriter, set *autoeq.Settings) {
	if err := validateEQ(set); err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	if set.Bands == nil {
		set.Bands = []autoeq.Band{}
	}
	if err := autoeq.SaveSettings(set); err != nil {
		eqFail(w, http.StatusInternalServerError, "saving the EQ", err)
		return
	}
	s.applyEQToVLC(set)
	writeJSON(w, http.StatusOK, set)
}

func (s *APIServer) handleEQGet(w http.ResponseWriter, r *http.Request) {
	set, err := autoeq.LoadSettings()
	if err != nil {
		eqFail(w, http.StatusInternalServerError, "reading the EQ", err)
		return
	}
	if set == nil {
		set = &autoeq.Settings{}
	}
	if set.Bands == nil {
		set.Bands = []autoeq.Band{}
	}
	writeJSON(w, http.StatusOK, set)
}

func (s *APIServer) handleEQPut(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, maxEQBody)
	dec := json.NewDecoder(r.Body)
	var set autoeq.Settings
	if err := dec.Decode(&set); err != nil {
		http.Error(w, "invalid JSON body", http.StatusBadRequest)
		return
	}
	s.saveEQ(w, &set)
}

func (s *APIServer) handleEQDelete(w http.ResponseWriter, r *http.Request) {
	s.saveEQ(w, &autoeq.Settings{})
}

func cleanEQField(name, v string, required bool) (string, error) {
	v = strings.TrimSpace(v)
	if v == "" && required {
		return "", fmt.Errorf("%s is required", name)
	}
	if len(v) > maxEQField || strings.IndexFunc(v, unicode.IsControl) >= 0 {
		return "", fmt.Errorf("invalid %s", name)
	}
	return v, nil
}

type eqPick struct{ name, source, form, rig, target string }

func pickEQ(get func(string) string) (eqPick, error) {
	var p eqPick
	var err error
	if p.form, err = cleanEQField("form", get("form"), false); err != nil {
		return p, err
	}
	if p.form == "" {
		p.form = "over-ear"
	}
	if p.name, err = cleanEQField("name", get("name"), true); err != nil {
		return p, err
	}
	if p.source, err = cleanEQField("source", get("source"), true); err != nil {
		return p, err
	}
	if p.rig, err = cleanEQField("rig", get("rig"), false); err != nil {
		return p, err
	}
	p.target, err = cleanEQField("target", get("target"), false)
	return p, err
}

// handleEQModels filters the headphone index by a case-insensitive substring of the name (?q=); limit (default 100, at most
// 1000) bounds the answer.
func (s *APIServer) handleEQModels(w http.ResponseWriter, r *http.Request) {
	limit := 100
	if v := r.URL.Query().Get("limit"); v != "" {
		n, err := strconv.Atoi(v)
		if err != nil || n < 1 || n > 1000 {
			http.Error(w, "invalid limit", http.StatusBadRequest)
			return
		}
		limit = n
	}
	q := strings.ToLower(r.URL.Query().Get("q"))
	all, err := autoeq.FetchIndex(r.Context())
	if err != nil {
		eqFail(w, http.StatusBadGateway, "fetching the headphone list", err)
		return
	}
	hits := make([]autoeq.Model, 0, limit)
	total := 0
	for _, m := range all {
		if q != "" && !strings.Contains(strings.ToLower(m.Name), q) {
			continue
		}
		total++
		if len(hits) < limit {
			hits = append(hits, m)
		}
	}
	writeJSON(w, http.StatusOK, map[string]any{"total": total, "models": hits})
}

func (s *APIServer) handleEQTargets(w http.ResponseWriter, r *http.Request) {
	t, err := autoeq.FetchTargets(r.Context())
	if err != nil {
		eqFail(w, http.StatusBadGateway, "fetching the target curves", err)
		return
	}
	writeJSON(w, http.StatusOK, t)
}

func (s *APIServer) handleEQBands(w http.ResponseWriter, r *http.Request) {
	p, err := pickEQ(r.URL.Query().Get)
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	set, err := autoeq.FetchBands(r.Context(), p.source, p.form, p.name, p.rig, p.target)
	if err != nil {
		eqFail(w, http.StatusBadGateway, "fetching the EQ bands", err)
		return
	}
	writeJSON(w, http.StatusOK, set)
}

func (s *APIServer) handleEQResponse(w http.ResponseWriter, r *http.Request) {
	p, err := pickEQ(r.URL.Query().Get)
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	d, err := autoeq.FetchFR(r.Context(), p.source, p.form, p.name, p.rig, p.target)
	if err != nil {
		eqFail(w, http.StatusBadGateway, "fetching the frequency response", err)
		return
	}
	writeJSON(w, http.StatusOK, d)
}

// handleEQApply fetches a model's bands and stores them as the EQ.
func (s *APIServer) handleEQApply(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, maxEQBody)
	dec := json.NewDecoder(r.Body)
	dec.DisallowUnknownFields()
	var b struct{ Name, Source, Form, Rig, Target string }
	if err := dec.Decode(&b); err != nil {
		http.Error(w, "invalid JSON body", http.StatusBadRequest)
		return
	}
	p, err := pickEQ(func(k string) string {
		switch k {
		case "name":
			return b.Name
		case "source":
			return b.Source
		case "form":
			return b.Form
		case "rig":
			return b.Rig
		}
		return b.Target
	})
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	set, err := autoeq.FetchBands(r.Context(), p.source, p.form, p.name, p.rig, p.target)
	if err != nil {
		eqFail(w, http.StatusBadGateway, "fetching the EQ bands", err)
		return
	}
	s.saveEQ(w, set)
}

func (s *APIServer) handleEQExport(w http.ResponseWriter, r *http.Request) {
	set, err := autoeq.LoadSettings()
	if err != nil {
		eqFail(w, http.StatusInternalServerError, "reading the EQ", err)
		return
	}
	if set == nil {
		set = &autoeq.Settings{}
	}
	w.Header().Set("Content-Type", "text/plain; charset=utf-8")
	w.Header().Set("Content-Disposition", `attachment; filename="adam-eq.txt"`)
	_, _ = io.WriteString(w, autoeq.ExportAPO(set))
}

// handleEQImport turns an EqualizerAPO text file in the body into the EQ.
func (s *APIServer) handleEQImport(w http.ResponseWriter, r *http.Request) {
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, maxEQBody))
	if err != nil {
		http.Error(w, "request body too large", http.StatusRequestEntityTooLarge)
		return
	}
	set, err := autoeq.ParseAPO(string(body))
	if err != nil {
		http.Error(w, "not an EqualizerAPO file", http.StatusBadRequest)
		return
	}
	s.saveEQ(w, set)
}

// ── Spatial audio and Cavern ─────────────────────────────────────────────────

// spatialStatus is what an Atmos track would be rendered to now and the output layout that is chosen. mode is the renderer
// that exists: speakers-* (Cavern to a speaker layout), binaural-lossless (Cavern to headphones), binaural (FFmpeg) or null.
func spatialStatus() map[string]any {
	layout := cavern.LoadLayout()
	cav, ff := cavern.IsAvailable(), cavern.FFmpegAvailable()
	var mode any
	if m, ok := cavern.ModeFor(cav, ff, layout); ok {
		mode = m.Label()
	}
	layouts := make([]map[string]any, 0, len(cavern.Layouts))
	for _, l := range cavern.Layouts {
		layouts = append(layouts, map[string]any{"name": string(l), "channels": l.Channels()})
	}
	return map[string]any{"mode": mode, "cavern": cav, "ffmpeg": ff, "layout": string(layout), "layouts": layouts}
}

func (s *APIServer) handleSpatialGet(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, spatialStatus())
}

// handleSpatialPut chooses the output layout of Atmos rendering: binaural or a speaker layout. It applies to tracks opened
// afterwards.
func (s *APIServer) handleSpatialPut(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, 1024)
	dec := json.NewDecoder(r.Body)
	dec.DisallowUnknownFields()
	var b struct {
		Layout string `json:"layout"`
	}
	if err := dec.Decode(&b); err != nil {
		http.Error(w, "invalid JSON body", http.StatusBadRequest)
		return
	}
	l, ok := cavern.ParseLayout(b.Layout)
	if !ok {
		http.Error(w, "unknown layout: use binaural, 5.1, 7.1, 7.1.2 or 7.1.4", http.StatusBadRequest)
		return
	}
	if err := cavern.SaveLayout(l); err != nil {
		eqFail(w, http.StatusInternalServerError, "saving the layout", err)
		return
	}
	writeJSON(w, http.StatusOK, spatialStatus())
}

// handleCavernGet reports whether Cavern rendering is there, what an install needs, and how a running install is doing.
func (s *APIServer) handleCavernGet(w http.ResponseWriter, r *http.Request) {
	var path any
	if p := cavern.Binary(); p != "" {
		path = p
	}
	var dotnet any
	if v := cavern.ToolVersion("dotnet"); v != "" {
		dotnet = v
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"supported": runtime.GOOS != "windows",
		"installed": path != nil,
		"path":      path,
		"git":       cavern.ToolVersion("git") != "",
		"dotnet":    dotnet,
		"commit":    cavern.CavernCommit,
		"install":   cavernInstaller.Status(),
	})
}

// handleCavernInstall builds CavernPipeServer from the pinned commit in the background; progress is on GET /api/v1/cavern.
// The app asks only after the user has accepted Cavern's licence.
func (s *APIServer) handleCavernInstall(w http.ResponseWriter, r *http.Request) {
	if runtime.GOOS == "windows" {
		http.Error(w, "Cavern rendering is not available on Windows", http.StatusNotImplemented)
		return
	}
	if !cavernInstaller.Start(cavern.BuildAndInstall) {
		http.Error(w, "an install is already running", http.StatusConflict)
		return
	}
	writeJSON(w, http.StatusAccepted, map[string]any{"install": cavernInstaller.Status()})
}

// spatialRenderer is the provider's Atmos renderer: Cavern JOC when CavernPipeServer is installed, FFmpeg otherwise.
type spatialRenderer struct{}

func (spatialRenderer) Kind() (apple.SpatialKind, bool) {
	m, ok := cavern.CurrentMode()
	if !ok {
		return apple.SpatialKind{}, false
	}
	ch := 2
	if !m.Lossy {
		ch = m.Layout.Channels()
	}
	return apple.SpatialKind{Label: m.Label(), Channels: ch, Lossy: m.Lossy}, true
}

func (spatialRenderer) Wrap(k apple.SpatialKind, inner pipeline.Source) pipeline.Source {
	if k.Lossy {
		return ffm.NewBinauralSource(inner)
	}
	// The layout is read again from the label, not from settings: a session opened a moment ago renders with the layout it
	// described.
	for _, l := range cavern.Layouts {
		if l.Label() == k.Label {
			return cavern.NewCavernSource(inner).WithLayout(l)
		}
	}
	return cavern.NewCavernSource(inner)
}
