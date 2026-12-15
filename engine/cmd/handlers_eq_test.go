package main

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"engine/core/autoeq"
)

func eqDo(t *testing.T, h http.HandlerFunc, method, target, body string) *httptest.ResponseRecorder {
	t.Helper()
	w := httptest.NewRecorder()
	h(w, loopbackReq(method, target, body))
	return w
}

func TestEQSaveReadAndReset(t *testing.T) {
	s := &APIServer{}
	good := `{"preamp":-3.5,"bands":[{"type":"PK","freq":1000,"gain":-2,"q":1,"enabled":true},{"type":"LSC","freq":80,"gain":3,"q":0.7,"enabled":true}]}`
	if w := eqDo(t, s.handleEQPut, "PUT", "/api/v1/eq", good); w.Code != 200 {
		t.Fatalf("put: %d %s", w.Code, w.Body)
	}
	var got autoeq.Settings
	w := eqDo(t, s.handleEQGet, "GET", "/api/v1/eq", "")
	if err := json.Unmarshal(w.Body.Bytes(), &got); err != nil || got.Preamp != -3.5 || len(got.Bands) != 2 {
		t.Fatalf("get: %s", w.Body)
	}
	if w := eqDo(t, s.handleEQDelete, "DELETE", "/api/v1/eq", ""); w.Code != 200 || !strings.Contains(w.Body.String(), `"bands":[]`) {
		t.Fatalf("delete: %d %s", w.Code, w.Body)
	}
}

func TestEQRejectsWhatCannotBeStored(t *testing.T) {
	s := &APIServer{}
	for name, body := range map[string]string{
		"not json": "nope",
		"bad type": `{"bands":[{"type":"XX","freq":100,"gain":0,"q":1,"enabled":true}]}`,
		"freq":     `{"bands":[{"type":"PK","freq":5,"gain":0,"q":1,"enabled":true}]}`,
		"gain":     `{"bands":[{"type":"PK","freq":100,"gain":41,"q":1,"enabled":true}]}`,
		"q":        `{"bands":[{"type":"PK","freq":100,"gain":0,"q":0,"enabled":true}]}`,
		"preamp":   `{"preamp":-61}`,
		"too many": `{"bands":[` + strings.Repeat(`{"type":"PK","freq":100,"gain":0,"q":1,"enabled":true},`, 64) + `{"type":"PK","freq":100,"gain":0,"q":1,"enabled":true}]}`,
	} {
		if w := eqDo(t, s.handleEQPut, "PUT", "/api/v1/eq", body); w.Code != 400 {
			t.Errorf("%s: %d", name, w.Code)
		}
	}
}

func TestEQImportExportRoundTrip(t *testing.T) {
	s := &APIServer{}
	apo := "Preamp: -4.2 dB\nFilter 1: ON PK Fc 1000 Hz Gain -3.0 dB Q 1.41\nFilter 2: ON HSC Fc 8000 Hz Gain 2.5 dB Q 0.70\n"
	if w := eqDo(t, s.handleEQImport, "POST", "/api/v1/eq/import", apo); w.Code != 200 {
		t.Fatalf("import: %d %s", w.Code, w.Body)
	}
	w := eqDo(t, s.handleEQExport, "GET", "/api/v1/eq/export", "")
	if w.Code != 200 || !strings.Contains(w.Header().Get("Content-Disposition"), "adam-eq-manual.txt") ||
		!strings.Contains(w.Body.String(), "Preamp: -4.20 dB") && !strings.Contains(w.Body.String(), "Preamp: -4.2") {
		t.Fatalf("export: %d %q", w.Code, w.Body)
	}
	if w := eqDo(t, s.handleEQImport, "POST", "/api/v1/eq/import", "garbage"); w.Code != 400 {
		t.Fatalf("garbage import: %d", w.Code)
	}
	_ = eqDo(t, s.handleEQDelete, "DELETE", "/api/v1/eq", "")
}

func TestEQModelPickValidation(t *testing.T) {
	s := &APIServer{}
	for _, target := range []string{"/api/v1/eq/bands", "/api/v1/eq/bands?name=x", "/api/v1/eq/bands?name=x&source=" + strings.Repeat("a", 201), "/api/v1/eq/models?limit=0", "/api/v1/eq/models?limit=1001"} {
		h := s.handleEQBands
		if strings.Contains(target, "models") {
			h = s.handleEQModels
		}
		if w := eqDo(t, h, "GET", target, ""); w.Code != 400 {
			t.Errorf("%s: %d", target, w.Code)
		}
	}
	if w := eqDo(t, s.handleEQApply, "POST", "/api/v1/eq/apply", `{"name":"x","source":"y","extra":1}`); w.Code != 400 {
		t.Errorf("unknown field: %d", w.Code)
	}
}

func TestSpatialLayoutIsChosenSavedAndReported(t *testing.T) {
	s := &APIServer{}
	read := func(w *httptest.ResponseRecorder) map[string]any {
		var v map[string]any
		_ = json.Unmarshal(w.Body.Bytes(), &v)
		return v
	}
	if v := read(eqDo(t, s.handleSpatialGet, "GET", "/api/v1/spatial", "")); v["layout"] != "binaural" {
		t.Fatalf("default: %v", v)
	}
	w := eqDo(t, s.handleSpatialPut, "PUT", "/api/v1/spatial", `{"layout":"7.1.4"}`)
	if w.Code != 200 || read(w)["layout"] != "7.1.4" {
		t.Fatalf("put: %d %s", w.Code, w.Body)
	}
	if ls := read(w)["layouts"].([]any); len(ls) != 5 || ls[4].(map[string]any)["channels"] != float64(12) {
		t.Fatalf("layouts: %v", ls)
	}
	for _, bad := range []string{`{"layout":"9.1.6"}`, `{}`, "nope", `{"layout":"5.1","x":1}`} {
		if w := eqDo(t, s.handleSpatialPut, "PUT", "/api/v1/spatial", bad); w.Code != 400 {
			t.Errorf("%s: %d", bad, w.Code)
		}
	}
	_ = eqDo(t, s.handleSpatialPut, "PUT", "/api/v1/spatial", `{"layout":"binaural"}`)
}

func TestCavernStatusReportsWhatAnInstallNeeds(t *testing.T) {
	w := eqDo(t, (&APIServer{}).handleCavernGet, "GET", "/api/v1/cavern", "")
	var v map[string]any
	if err := json.Unmarshal(w.Body.Bytes(), &v); err != nil || w.Code != 200 {
		t.Fatalf("%d %s", w.Code, w.Body)
	}
	for _, k := range []string{"supported", "installed", "git", "dotnet", "commit", "install"} {
		if _, ok := v[k]; !ok {
			t.Errorf("missing %s", k)
		}
	}
	if v["install"].(map[string]any)["phase"] != "idle" {
		t.Errorf("install: %v", v["install"])
	}
}

func eqDoKey(t *testing.T, h http.HandlerFunc, method, target, key, body string) *httptest.ResponseRecorder {
	t.Helper()
	w := httptest.NewRecorder()
	r := loopbackReq(method, target, body)
	r.SetPathValue("key", key)
	h(w, r)
	return w
}

func TestEQDevicePresetsFlow(t *testing.T) {
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())
	autoeq.Default.Reset()
	t.Cleanup(autoeq.Default.Reset)
	s := &APIServer{}
	manual := `{"preamp":-2,"bands":[{"type":"PK","freq":1000,"gain":2,"q":1,"enabled":true}]}`
	preset := `{"preamp":-6,"bands":[{"type":"LSC","freq":100,"gain":4,"q":0.7,"enabled":true}]}`
	state := func() map[string]any {
		var m map[string]any
		if err := json.Unmarshal(eqDo(t, s.handleEQGet, "GET", "/api/v1/eq", "").Body.Bytes(), &m); err != nil {
			t.Fatal(err)
		}
		return m
	}
	eqDo(t, s.handleEQPut, "PUT", "/api/v1/eq", manual)

	// Master switch is off by default: the manual EQ plays whatever the output.
	eqDo(t, s.handleEQOutput, "PUT", "/api/v1/eq/output", `{"key":"bt:AA","name":"Headset"}`)
	if st := state(); st["mode"] != "manual" || st["enabled"] != false {
		t.Fatalf("manual expected with the switch off, got %v", st)
	}

	// A blank device gives an empty editor, and a PUT creates the preset.
	if w := eqDoKey(t, s.handleEQDeviceGet, "GET", "/x", "bt:AA", ""); !strings.Contains(w.Body.String(), `"exists":false`) {
		t.Fatalf("blank preset expected: %s", w.Body)
	}
	if w := eqDoKey(t, s.handleEQDevicePut, "PUT", "/x", "bt:AA", preset); w.Code != 200 {
		t.Fatalf("put preset: %d %s", w.Code, w.Body)
	}
	// Saving a device preset never changes what plays while the switch is off.
	if st := state(); st["mode"] != "manual" || st["preamp"] != float64(-2) {
		t.Fatalf("saving must not change the active EQ, got %v", st)
	}
	eqDo(t, s.handleEQOutputSettings, "PUT", "/api/v1/eq/output-settings", `{"enabled":true}`)
	if st := state(); st["mode"] != "device" || st["device"] != "bt:AA" || st["preamp"] != float64(-6) {
		t.Fatalf("device preset expected, got %v", st)
	}

	// Quick control bypass and restore.
	eqDo(t, s.handleEQActive, "PUT", "/api/v1/eq/active", `{"mode":"bypass"}`)
	if st := state(); st["mode"] != "bypass" {
		t.Fatalf("bypass expected, got %v", st)
	}
	if w := eqDo(t, s.handleEQActive, "PUT", "/api/v1/eq/active", `{"mode":"nope"}`); w.Code != 400 {
		t.Fatalf("bad mode must be 400, got %d", w.Code)
	}
	eqDo(t, s.handleEQActive, "PUT", "/api/v1/eq/active", `{"mode":"restore"}`)
	if st := state(); st["mode"] != "device" {
		t.Fatalf("restore expected, got %v", st)
	}

	// Editing the manual EQ while a device preset plays does not change the sound.
	eqDo(t, s.handleEQPut, "PUT", "/api/v1/eq", `{"preamp":-9,"bands":[{"type":"PK","freq":500,"gain":1,"q":1,"enabled":true}]}`)
	if st := state(); st["mode"] != "device" || st["preamp"] != float64(-6) {
		t.Fatalf("manual edit must not play on a device output, got %v", st)
	}

	// Alias, then Remove preset keeps the alias; the unplugged entry stays listed.
	eqDoKey(t, s.handleEQDeviceAlias, "PUT", "/x", "bt:AA", `{"alias":"My buds"}`)
	eqDoKey(t, s.handleEQDeviceDelete, "DELETE", "/x", "bt:AA", "")
	if w := eqDo(t, s.handleEQDevices, "GET", "/api/v1/eq/devices", ""); !strings.Contains(w.Body.String(), "My buds") {
		t.Fatalf("alias-only entry must stay listed: %s", w.Body)
	}
	if st := state(); st["mode"] != "bypass" {
		t.Fatalf("no preset + fallback off is flat, got %v", st)
	}
	// Export of a device and of the manual EQ are different files.
	if w := eqDo(t, s.handleEQExport, "GET", "/api/v1/eq/export?device=bt:AA", ""); !strings.Contains(w.Header().Get("Content-Disposition"), "adam-eq-device.txt") {
		t.Fatalf("device export name: %v", w.Header())
	}
}

func TestEQBackupRoundTripAndRejectsBadPreset(t *testing.T) {
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())
	autoeq.Default.Reset()
	t.Cleanup(autoeq.Default.Reset)
	s := &APIServer{}
	good := `{"preamp":-2,"bands":[{"type":"PK","freq":1000,"gain":2,"q":1,"enabled":true}]}`
	eqDo(t, s.handleEQPut, "PUT", "/api/v1/eq", good)
	eqDoKey(t, s.handleEQDevicePut, "PUT", "/x", "bt:AA", good)
	eqDoKey(t, s.handleEQDeviceAlias, "PUT", "/x", "bt:AA", `{"alias":"Buds"}`)
	bk := eqDo(t, s.handleEQBackupGet, "GET", "/api/v1/eq/backup", "").Body.String()

	eqDo(t, s.handleEQDelete, "DELETE", "/api/v1/eq", "")
	eqDoKey(t, s.handleEQDeviceDelete, "DELETE", "/x", "bt:AA", "")
	eqDoKey(t, s.handleEQDeviceAlias, "PUT", "/x", "bt:AA", `{"alias":""}`)
	if w := eqDo(t, s.handleEQBackupPut, "PUT", "/api/v1/eq/backup", bk); w.Code != 200 {
		t.Fatalf("restore: %d %s", w.Code, w.Body)
	}
	w := eqDo(t, s.handleEQDevices, "GET", "/api/v1/eq/devices", "")
	if !strings.Contains(w.Body.String(), "Buds") || !strings.Contains(w.Body.String(), `"freq":1000`) {
		t.Fatalf("device preset not restored: %s", w.Body)
	}
	bad := strings.Replace(bk, `"gain":2`, `"gain":99`, 1)
	if w := eqDo(t, s.handleEQBackupPut, "PUT", "/api/v1/eq/backup", bad); w.Code != 400 {
		t.Fatalf("an out-of-range preset must be rejected, got %d", w.Code)
	}
}
