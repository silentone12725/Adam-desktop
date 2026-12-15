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
	t.handleFunc("GET /api/v1/eq/cache", routeJSON, cors(s.handleEQCache))
	t.handleFunc("GET /api/v1/eq/bands", routeJSON, cors(s.handleEQBands))
	t.handleFunc("GET /api/v1/eq/response", routeJSON, cors(s.handleEQResponse))
	t.handleFunc("POST /api/v1/eq/apply", routeJSON, cors(s.handleEQApply))
	t.handleFunc("GET /api/v1/eq/export", routeJSON, cors(s.handleEQExport))
	t.handleFunc("POST /api/v1/eq/import", routeJSON, cors(s.handleEQImport))
	t.handleFunc("GET /api/v1/eq/devices", routeJSON, cors(s.handleEQDevices))
	t.handleFunc("GET /api/v1/eq/devices/{key}", routeJSON, cors(s.handleEQDeviceGet))
	t.handleFunc("PUT /api/v1/eq/devices/{key}", routeJSON, cors(s.handleEQDevicePut))
	t.handleFunc("DELETE /api/v1/eq/devices/{key}", routeJSON, cors(s.handleEQDeviceDelete))
	t.handleFunc("PUT /api/v1/eq/devices/{key}/alias", routeJSON, cors(s.handleEQDeviceAlias))
	t.handleFunc("PUT /api/v1/eq/output-settings", routeJSON, cors(s.handleEQOutputSettings))
	t.handleFunc("PUT /api/v1/eq/output", routeJSON, cors(s.handleEQOutput))
	t.handleFunc("GET /api/v1/eq/backup", routeJSON, cors(s.handleEQBackupGet))
	t.handleFunc("PUT /api/v1/eq/backup", routeJSON, cors(s.handleEQBackupPut))
	t.handleFunc("PUT /api/v1/eq/active", routeJSON, cors(s.handleEQActive))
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

// applySavedEQ is called once at start so the first lossless track already follows the active EQ.
func (s *APIServer) applySavedEQ() { s.refreshEQ("active") }

// refreshEQ re-derives the active EQ (manual EQ, device preset or bypass), puts it on the libvlc player and tells clients,
// whose WebAudio chain and Equalizer section follow the "eq" event. target is "manual", a device key or "active".
func (s *APIServer) refreshEQ(target string) {
	manual, err := autoeq.LoadSettings()
	if err != nil || manual == nil {
		manual = &autoeq.Settings{}
	}
	active, _, _, _ := autoeq.Default.Active(manual)
	if ex := s.vlcExact.Load(); ex != nil {
		// The playing track runs through the exact chain: change it there, and keep libvlc's own equalizer flat.
		ex.SetChain(active.FFmpegChain())
		s.applyEQToVLC(nil)
	} else {
		s.applyEQToVLC(active)
	}
	if s.events != nil {
		s.events.emit("eq", map[string]string{"target": target})
	}
}

// eqTarget is the optional ?device=<key> the writes use: a device preset instead of the manual EQ.
func eqTarget(r *http.Request) string { return r.URL.Query().Get("device") }

// saveEQ stores the settings in the target (the manual EQ, or a device preset) and re-derives the active EQ; it never applies
// the written settings directly, so saving a target that is not playing does not change the sound.
func (s *APIServer) saveEQ(w http.ResponseWriter, r *http.Request, set *autoeq.Settings, info *autoeq.PresetInfo) {
	if err := validateEQ(set); err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	if set.Bands == nil {
		set.Bands = []autoeq.Band{}
	}
	target := "manual"
	if dev := eqTarget(r); dev != "" {
		target = dev
		if err := autoeq.Default.PutPreset(dev, set, info); err != nil {
			eqFail(w, http.StatusBadRequest, "saving the device preset", err)
			return
		}
	} else if err := autoeq.SaveSettings(set); err != nil {
		eqFail(w, http.StatusInternalServerError, "saving the EQ", err)
		return
	}
	s.refreshEQ(target)
	writeJSON(w, http.StatusOK, set)
}

// eqState is GET /eq: the active EQ (what plays) plus where it came from and the saved manual EQ.
func eqState() (map[string]any, error) {
	manual, err := autoeq.LoadSettings()
	if err != nil {
		return nil, err
	}
	if manual == nil {
		manual = &autoeq.Settings{}
	}
	if manual.Bands == nil {
		manual.Bands = []autoeq.Band{}
	}
	active, mode, key, err := autoeq.Default.Active(manual)
	if err != nil {
		return nil, err
	}
	view, err := autoeq.Default.View()
	if err != nil {
		return nil, err
	}
	return map[string]any{
		"preamp": active.Preamp, "bands": active.Bands,
		"enabled": view.Enabled, "mode": mode, "device": key, "manual": manual,
	}, nil
}

func (s *APIServer) handleEQGet(w http.ResponseWriter, r *http.Request) {
	st, err := eqState()
	if err != nil {
		eqFail(w, http.StatusInternalServerError, "reading the EQ", err)
		return
	}
	writeJSON(w, http.StatusOK, st)
}

func (s *APIServer) handleEQPut(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, maxEQBody)
	dec := json.NewDecoder(r.Body)
	var set autoeq.Settings
	if err := dec.Decode(&set); err != nil {
		http.Error(w, "invalid JSON body", http.StatusBadRequest)
		return
	}
	s.saveEQ(w, r, &set, nil)
}

func (s *APIServer) handleEQDelete(w http.ResponseWriter, r *http.Request) {
	if dev := eqTarget(r); dev != "" {
		if err := autoeq.Default.RemovePreset(dev); err != nil {
			eqFail(w, http.StatusInternalServerError, "removing the preset", err)
			return
		}
		s.refreshEQ(dev)
		writeJSON(w, http.StatusOK, &autoeq.Settings{Bands: []autoeq.Band{}})
		return
	}
	s.saveEQ(w, r, &autoeq.Settings{}, nil)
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

// handleEQCache reports the background download of AutoEQ profiles into the local cache (for offline search and Apply).
func (s *APIServer) handleEQCache(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, autoeq.Warming())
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
	s.saveEQ(w, r, set, &autoeq.PresetInfo{Model: p.name, Source: p.source, Rig: p.rig, Target: p.target})
}

func (s *APIServer) handleEQExport(w http.ResponseWriter, r *http.Request) {
	var set *autoeq.Settings
	var err error
	name := "manual"
	if dev := eqTarget(r); dev != "" {
		d, _, derr := autoeq.Default.Device(dev)
		set, err, name = d.Settings, derr, "device"
	} else {
		set, err = autoeq.LoadSettings()
	}
	if err != nil {
		eqFail(w, http.StatusInternalServerError, "reading the EQ", err)
		return
	}
	if set == nil {
		set = &autoeq.Settings{}
	}
	w.Header().Set("Content-Type", "text/plain; charset=utf-8")
	w.Header().Set("Content-Disposition", `attachment; filename="adam-eq-`+name+`.txt"`)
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
	s.saveEQ(w, r, set, nil)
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

// ── Device presets ───────────────────────────────────────────────────────────

func (s *APIServer) handleEQDevices(w http.ResponseWriter, r *http.Request) {
	v, err := autoeq.Default.View()
	if err != nil {
		eqFail(w, http.StatusInternalServerError, "reading the device presets", err)
		return
	}
	writeJSON(w, http.StatusOK, v)
}

// handleEQDeviceGet answers 200 with blank settings for a key without a preset, so "Set up…" opens an empty editor.
func (s *APIServer) handleEQDeviceGet(w http.ResponseWriter, r *http.Request) {
	d, ok, err := autoeq.Default.Device(r.PathValue("key"))
	if err != nil {
		eqFail(w, http.StatusInternalServerError, "reading the device preset", err)
		return
	}
	blank := &autoeq.Settings{Bands: []autoeq.Band{}}
	if !ok || d.Settings == nil {
		writeJSON(w, http.StatusOK, map[string]any{"exists": false, "settings": blank, "alias": d.Alias, "preset": nil})
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"exists": true, "settings": d.Settings, "alias": d.Alias, "preset": d.Preset})
}

func (s *APIServer) handleEQDevicePut(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, maxEQBody)
	var set autoeq.Settings
	if err := json.NewDecoder(r.Body).Decode(&set); err != nil {
		http.Error(w, "invalid JSON body", http.StatusBadRequest)
		return
	}
	q := r.URL.Query()
	q.Set("device", r.PathValue("key"))
	r.URL.RawQuery = q.Encode()
	s.saveEQ(w, r, &set, nil) // a hand edit is "Custom"
}

func (s *APIServer) handleEQDeviceDelete(w http.ResponseWriter, r *http.Request) {
	key := r.PathValue("key")
	if err := autoeq.Default.RemovePreset(key); err != nil {
		eqFail(w, http.StatusInternalServerError, "removing the preset", err)
		return
	}
	s.refreshEQ(key)
	writeJSON(w, http.StatusOK, map[string]bool{"ok": true})
}

func (s *APIServer) handleEQDeviceAlias(w http.ResponseWriter, r *http.Request) {
	var b struct {
		Alias string `json:"alias"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 4<<10)).Decode(&b); err != nil {
		http.Error(w, "invalid JSON body", http.StatusBadRequest)
		return
	}
	if err := autoeq.Default.SetAlias(r.PathValue("key"), b.Alias); err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	s.refreshEQ(r.PathValue("key"))
	writeJSON(w, http.StatusOK, map[string]bool{"ok": true})
}

func (s *APIServer) handleEQOutputSettings(w http.ResponseWriter, r *http.Request) {
	var b struct {
		Enabled  *bool   `json:"enabled"`
		Fallback *string `json:"fallback"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 4<<10)).Decode(&b); err != nil {
		http.Error(w, "invalid JSON body", http.StatusBadRequest)
		return
	}
	if err := autoeq.Default.SetOutputSettings(b.Enabled, b.Fallback); err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	s.refreshEQ("active")
	s.handleEQDevices(w, r)
}

// handleEQOutput is the main process reporting the current system output (at start and on every change).
func (s *APIServer) handleEQOutput(w http.ResponseWriter, r *http.Request) {
	var b struct{ Key, Name string }
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 4<<10)).Decode(&b); err != nil {
		http.Error(w, "invalid JSON body", http.StatusBadRequest)
		return
	}
	before, _ := autoeq.Default.View()
	if err := autoeq.Default.ReportOutput(b.Key, b.Name); err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	if before.Key != b.Key { // the main process repeats this report; only a real change re-derives and notifies
		s.refreshEQ("active")
	}
	s.handleEQGet(w, r)
}

// handleEQActive is quick control: {"mode":"bypass"} flattens the EQ until the next output change, {"mode":"restore"} re-derives.
func (s *APIServer) handleEQActive(w http.ResponseWriter, r *http.Request) {
	var b struct {
		Mode string `json:"mode"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 4<<10)).Decode(&b); err != nil || (b.Mode != "bypass" && b.Mode != "restore") {
		http.Error(w, `mode must be "bypass" or "restore"`, http.StatusBadRequest)
		return
	}
	autoeq.Default.SetBypass(b.Mode == "bypass")
	s.refreshEQ("active")
	s.handleEQGet(w, r)
}

// ── Backup ───────────────────────────────────────────────────────────────────

// eqBackup is the EQ part of a settings backup: the manual EQ and the device presets.
type eqBackup struct {
	Manual  *autoeq.Settings   `json:"manual"`
	Devices autoeq.DeviceStore `json:"devices"`
}

const maxBackupBody = 4 << 20

func (s *APIServer) handleEQBackupGet(w http.ResponseWriter, r *http.Request) {
	manual, err := autoeq.LoadSettings()
	if err != nil || manual == nil {
		manual = &autoeq.Settings{}
	}
	if manual.Bands == nil {
		manual.Bands = []autoeq.Band{}
	}
	st, err := autoeq.Default.Snapshot()
	if err != nil {
		eqFail(w, http.StatusInternalServerError, "reading the device presets", err)
		return
	}
	writeJSON(w, http.StatusOK, eqBackup{Manual: manual, Devices: st})
}

// handleEQBackupPut restores a backup: every preset is validated first, and nothing is written when any is bad.
func (s *APIServer) handleEQBackupPut(w http.ResponseWriter, r *http.Request) {
	var b eqBackup
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxBackupBody)).Decode(&b); err != nil {
		http.Error(w, "invalid JSON body", http.StatusBadRequest)
		return
	}
	if b.Manual == nil {
		b.Manual = &autoeq.Settings{}
	}
	if err := validateEQ(b.Manual); err != nil {
		http.Error(w, "manual EQ: "+err.Error(), http.StatusBadRequest)
		return
	}
	for k, d := range b.Devices.Devices {
		if d.Settings != nil {
			if err := validateEQ(d.Settings); err != nil {
				http.Error(w, "preset "+k+": "+err.Error(), http.StatusBadRequest)
				return
			}
		}
	}
	if err := autoeq.CheckStore(b.Devices); err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest) // before anything is written
		return
	}
	if b.Manual.Bands == nil {
		b.Manual.Bands = []autoeq.Band{}
	}
	if err := autoeq.SaveSettings(b.Manual); err != nil {
		eqFail(w, http.StatusInternalServerError, "restoring the EQ", err)
		return
	}
	if err := autoeq.Default.Restore(b.Devices); err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	s.refreshEQ("active")
	s.handleEQGet(w, r)
}
