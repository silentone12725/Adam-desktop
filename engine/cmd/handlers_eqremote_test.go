package main

import (
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"engine/core/autoeq"
	"engine/internal/appdir"
)

// wipeEQState removes the saved EQ, device presets and AutoEQ cache of the test profile.
func wipeEQState(t *testing.T) {
	t.Helper()
	wipe := func() {
		os.Remove(filepath.Join(appdir.Config(), "eq.json"))
		os.Remove(filepath.Join(appdir.Config(), "eq-devices.json"))
		os.RemoveAll(filepath.Join(appdir.Cache(), "autoeq"))
		autoeq.Default.Reset()
	}
	wipe()
	t.Cleanup(wipe)
}

func fakeAutoEQSite(t *testing.T, fail bool) {
	t.Helper()
	fakeNet(t, func(w http.ResponseWriter, r *http.Request) {
		if fail {
			http.Error(w, "down", http.StatusBadGateway)
			return
		}
		switch r.URL.Path {
		case "/entries":
			io.WriteString(w, `{"HD 600":[{"form":"over-ear","rig":null,"source":"a"}],"HD 650":[{"form":"over-ear","rig":null,"source":"a"}],"Buds":[{"form":"in-ear","rig":null,"source":"b"}]}`)
		case "/targets":
			io.WriteString(w, `[{"label":"Harman over-ear 2018","compatible":[]}]`)
		case "/equalize":
			io.WriteString(w, `{"parametric_eq":{"fs":48000,"preamp":-4,"filters":[{"type":"PEAKING","fc":1000,"q":1,"gain":-2}]},
				"fr":{"frequency":"0E2AYw==","raw":"ADwAPA==","equalized_raw":"ADwAPA==","smoothed":"ADwAPA==","equalized_smoothed":"ADwAPA=="}}`)
		default:
			http.NotFound(w, r)
		}
	})
}

func TestEQRemoteRoutes(t *testing.T) {
	wipeEQState(t)
	s := &APIServer{events: newEventBus(newEpochManager())}
	fakeAutoEQSite(t, false)

	rec := serveAPI(s, "GET", "/api/v1/eq/models?q=hd&limit=1", "")
	var models struct {
		Total  int
		Models []autoeq.Model
	}
	if rec.Code != 200 {
		t.Fatalf("models: %d %s", rec.Code, rec.Body)
	}
	decodeJSON(t, rec.Body.String(), &models)
	if models.Total != 2 || len(models.Models) != 1 {
		t.Errorf("filter/limit: %+v", models)
	}
	for _, q := range []string{"limit=0", "limit=1001", "limit=x"} {
		if rec := serveAPI(s, "GET", "/api/v1/eq/models?"+q, ""); rec.Code != 400 {
			t.Errorf("%s: %d", q, rec.Code)
		}
	}
	if rec := serveAPI(s, "GET", "/api/v1/eq/targets", ""); rec.Code != 200 || !strings.Contains(rec.Body.String(), "Harman") {
		t.Errorf("targets: %d %s", rec.Code, rec.Body)
	}
	if rec := serveAPI(s, "GET", "/api/v1/eq/cache", ""); rec.Code != 200 || !strings.Contains(rec.Body.String(), `"running"`) {
		t.Errorf("cache: %d %s", rec.Code, rec.Body)
	}
	if rec := serveAPI(s, "GET", "/api/v1/eq/bands?name=HD+600&source=a", ""); rec.Code != 200 || !strings.Contains(rec.Body.String(), `"freq":1000`) {
		t.Errorf("bands: %d %s", rec.Code, rec.Body)
	}
	for _, path := range []string{"bands", "response"} {
		for _, q := range []string{"source=a", "name=x", "name=x&source=a&form=%00", "name=x&source=a&rig=" + strings.Repeat("r", 201), "name=%00&source=a", "name=x&source=%00"} {
			if rec := serveAPI(s, "GET", "/api/v1/eq/"+path+"?"+q, ""); rec.Code != 400 {
				t.Errorf("%s?%s: %d", path, q, rec.Code)
			}
		}
	}
	if rec := serveAPI(s, "GET", "/api/v1/eq/response?name=HD+600&source=a", ""); rec.Code != 200 {
		t.Errorf("response: %d %s", rec.Code, rec.Body)
	}

	apply := `{"name":"HD 600","source":"a","form":"over-ear","rig":"","target":""}`
	if rec := serveAPI(s, "POST", "/api/v1/eq/apply", apply); rec.Code != 200 {
		t.Fatalf("apply: %d %s", rec.Code, rec.Body)
	}
	if got, _ := autoeq.LoadSettings(); got.Preamp != -4 || len(got.Bands) != 1 {
		t.Errorf("applied EQ was not saved: %+v", got)
	}
	if rec := serveAPI(s, "POST", "/api/v1/eq/apply?device=usb-dac", apply); rec.Code != 200 {
		t.Fatalf("apply to device: %d %s", rec.Code, rec.Body)
	}
	if d, ok, _ := autoeq.Default.Device("usb-dac"); !ok || d.Preset == nil || d.Preset.Model != "HD 600" {
		t.Errorf("device preset: %+v %v", d, ok)
	}
	if rec := serveAPI(s, "GET", "/api/v1/eq/export?device=usb-dac", ""); rec.Code != 200 || !strings.Contains(rec.Header().Get("Content-Disposition"), "adam-eq-device.txt") {
		t.Errorf("device export: %d %v", rec.Code, rec.Header())
	}
	for _, body := range []string{"x", `{"nope":1}`, `{"name":"","source":"a"}`} {
		if rec := serveAPI(s, "POST", "/api/v1/eq/apply", body); rec.Code != 400 {
			t.Errorf("apply %s: %d", body, rec.Code)
		}
	}
	if rec := serveAPI(s, "DELETE", "/api/v1/eq?device=usb-dac", ""); rec.Code != 200 {
		t.Errorf("delete device preset: %d", rec.Code)
	}
	if d, _, _ := autoeq.Default.Device("usb-dac"); d.Settings != nil {
		t.Error("preset survived the delete")
	}
}

func TestEQRemoteFailuresAre502(t *testing.T) {
	wipeEQState(t)
	s := &APIServer{}
	fakeAutoEQSite(t, true)
	for _, p := range []string{"models", "targets", "bands?name=x&source=a", "response?name=x&source=a"} {
		rec := serveAPI(s, "GET", "/api/v1/eq/"+p, "")
		if rec.Code != http.StatusBadGateway {
			t.Errorf("%s: %d", p, rec.Code)
		}
		if strings.Contains(rec.Body.String(), "down") {
			t.Errorf("%s: the upstream error leaked: %s", p, rec.Body)
		}
	}
	if rec := serveAPI(s, "POST", "/api/v1/eq/apply", `{"name":"x","source":"a"}`); rec.Code != http.StatusBadGateway {
		t.Errorf("apply: %d", rec.Code)
	}
}

func TestEQDeviceRoutesAndOutput(t *testing.T) {
	wipeEQState(t)
	s := &APIServer{events: newEventBus(newEpochManager())}
	one := `{"preamp":-1,"bands":[{"type":"PK","freq":100,"gain":1,"q":1,"enabled":true}]}`
	for _, c := range []struct {
		method, path, body string
		status             int
		contains           string
	}{
		{"GET", "devices", "", 200, `"devices"`},
		{"GET", "devices/k", "", 200, `"exists":false`},
		{"PUT", "devices/k", one, 200, `"preamp":-1`},
		{"PUT", "devices/k", "x", 400, ""},
		{"PUT", "devices/k", `{"preamp":99}`, 400, ""},
		{"GET", "devices/k", "", 200, `"exists":true`},
		{"PUT", "devices/k/alias", `{"alias":"DAC"}`, 200, `"ok":true`},
		{"PUT", "devices/k/alias", "x", 400, ""},
		{"PUT", "devices/k/alias", `{"alias":"` + strings.Repeat("a", 121) + `"}`, 400, ""},
		{"PUT", "output-settings", `{"enabled":true,"fallback":"manual"}`, 200, `"fallback":"manual"`},
		{"PUT", "output-settings", `{"fallback":"loud"}`, 400, ""},
		{"PUT", "output-settings", "x", 400, ""},
		{"PUT", "output", `{"key":"k","name":"Speakers"}`, 200, `"mode":"device"`},
		{"PUT", "output", `{"key":"k","name":"Speakers"}`, 200, `"device":"k"`},
		{"PUT", "output", `{"key":""}`, 400, ""},
		{"PUT", "output", "x", 400, ""},
		{"PUT", "active", `{"mode":"bypass"}`, 200, `"mode":"bypass"`},
		{"PUT", "active", `{"mode":"restore"}`, 200, `"mode":"device"`},
		{"PUT", "active", `{"mode":"loud"}`, 400, ""},
		{"DELETE", "devices/k", "", 200, `"ok":true`},
		{"PUT", "devices/bad%0Akey", one, 400, ""},
		{"PUT", "devices/bad%0Akey/alias", `{"alias":"x"}`, 400, ""},
	} {
		rec := serveAPI(s, c.method, "/api/v1/eq/"+c.path, c.body)
		if rec.Code != c.status || !strings.Contains(rec.Body.String(), c.contains) {
			t.Errorf("%s %s %s: %d %s", c.method, c.path, c.body, rec.Code, rec.Body)
		}
	}
}

// A corrupt store must surface as 500 from every route that reads it, never be silently replaced.
func TestEQCorruptStoreIs500(t *testing.T) {
	wipeEQState(t)
	s := &APIServer{}
	os.MkdirAll(appdir.Config(), 0o700)
	path := filepath.Join(appdir.Config(), "eq-devices.json")
	os.WriteFile(path, []byte("{corrupt"), 0o600)
	autoeq.Default.Reset()
	for _, c := range [][2]string{
		{"GET", "eq"}, {"GET", "eq/devices"}, {"GET", "eq/devices/k"}, {"GET", "eq/export?device=k"},
		{"DELETE", "eq?device=k"}, {"DELETE", "eq/devices/k"}, {"GET", "eq/backup"},
	} {
		if rec := serveAPI(s, c[0], "/api/v1/"+c[1], ""); rec.Code != http.StatusInternalServerError {
			t.Errorf("%s %s: %d %s", c[0], c[1], rec.Code, rec.Body)
		}
	}
	if b, _ := os.ReadFile(path); string(b) != "{corrupt" {
		t.Errorf("the corrupt store was overwritten: %q", b)
	}
}

func TestEQBackupValidation(t *testing.T) {
	wipeEQState(t)
	s := &APIServer{}
	for name, body := range map[string]string{
		"not json":   "x",
		"bad manual": `{"manual":{"preamp":99}}`,
		"bad preset": `{"devices":{"devices":{"k":{"settings":{"preamp":99}}}}}`,
		"bad key":    `{"devices":{"devices":{"":{}}}}`,
	} {
		if rec := serveAPI(s, "PUT", "/api/v1/eq/backup", body); rec.Code != 400 {
			t.Errorf("%s: %d %s", name, rec.Code, rec.Body)
		}
	}
	if rec := serveAPI(s, "PUT", "/api/v1/eq/backup", `{}`); rec.Code != 200 {
		t.Errorf("empty backup: %d %s", rec.Code, rec.Body)
	}
}
