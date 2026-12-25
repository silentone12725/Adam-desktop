package autoeq

import (
	"context"
	"net/http"
	"os"
	"strings"
	"testing"
)

// A damaged device store must be reported by every operation and never overwritten.
func TestCorruptDeviceStoreIsNeverOverwritten(t *testing.T) {
	p, err := devicesPath()
	if err != nil {
		t.Fatal(err)
	}
	os.WriteFile(p, []byte("{broken"), 0o600)
	t.Cleanup(func() { os.Remove(p) })
	c := &Controller{}
	manual := &Settings{Bands: []Band{{Enabled: true}}}
	on := true

	if s, mode, _, err := c.Active(manual); err == nil || mode != ModeManual || s != manual {
		t.Errorf("active = %v %s %v: the manual EQ should still play", s, mode, err)
	}
	_, viewErr := c.View()
	_, _, devErr := c.Device("k")
	_, snapErr := c.Snapshot()
	for name, err := range map[string]error{
		"view": viewErr, "device": devErr, "snapshot": snapErr,
		"put":     c.PutPreset("k", manual, nil),
		"remove":  c.RemovePreset("k"),
		"alias":   c.SetAlias("k", "a"),
		"output":  c.SetOutputSettings(&on, nil),
		"report":  c.ReportOutput("k", "n"),
		"restore": c.Restore(DeviceStore{}),
	} {
		if err == nil || !strings.Contains(err.Error(), "eq-devices.json") {
			t.Errorf("%s: %v", name, err)
		}
	}
	if b, _ := os.ReadFile(p); string(b) != "{broken" {
		t.Errorf("store overwritten: %q", b)
	}
}

func TestDeviceStoreValidationAndRefresh(t *testing.T) {
	p, err := devicesPath()
	if err != nil {
		t.Fatal(err)
	}
	os.WriteFile(p, []byte(`{"version":1,"fallback":"nonsense"}`), 0o600)
	t.Cleanup(func() { os.Remove(p) })
	c := &Controller{}
	v, err := c.View()
	if err != nil || v.Fallback != FallbackOff || v.Devices == nil {
		t.Fatalf("view = %+v %v", v, err)
	}
	long := strings.Repeat("x", 201)
	for name, st := range map[string]DeviceStore{
		"key":    {Devices: map[string]Device{"a\nb": {}}},
		"alias":  {Devices: map[string]Device{"k": {Alias: long}}},
		"name":   {Devices: map[string]Device{"k": {Name: long}}},
		"preset": {Devices: map[string]Device{"k": {Preset: &PresetInfo{Rig: long}}}},
	} {
		if err := c.Restore(st); err == nil {
			t.Errorf("restore accepted a bad %s", name)
		}
	}
	for _, key := range []string{"", long, "a\x00"} {
		if c.PutPreset(key, nil, nil) == nil || c.SetAlias(key, "a") == nil || c.ReportOutput(key, "") == nil {
			t.Errorf("key %q accepted", key)
		}
	}
	if c.SetAlias("k", long) == nil {
		t.Error("long alias accepted")
	}
	bad := "loud"
	if c.SetOutputSettings(nil, &bad) == nil {
		t.Error("bad fallback accepted")
	}
	if err := c.RemovePreset("unknown"); err != nil {
		t.Error(err)
	}
	// the friendly name of a known device follows what the system reports
	if err := c.SetAlias("k", "mine"); err != nil {
		t.Fatal(err)
	}
	if err := c.ReportOutput("k", "Speakers"); err != nil {
		t.Fatal(err)
	}
	c.Reset()
	if d, ok, _ := c.Device("k"); !ok || d.Name != "Speakers" || d.Alias != "mine" {
		t.Errorf("device = %+v", d)
	}
}

func TestWarmGivesUpAfterRepeatedFailures(t *testing.T) {
	calls := fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) {
		http.Error(w, "down", http.StatusBadGateway)
	})
	Warm(context.Background(), 0) // no model list at all
	if *calls != 1 {
		t.Errorf("calls without an index = %d", *calls)
	}
	dir, err := cacheDir()
	if err != nil {
		t.Fatal(err)
	}
	var models []string
	for _, n := range []string{"a", "b", "c", "d", "e", "f", "g", "h"} {
		models = append(models, `{"name":"`+n+`","source":"s","form":"over-ear","rig":"r"}`)
	}
	os.WriteFile(dir+"/index.json", []byte("["+strings.Join(models, ",")+"]"), 0o600)
	Warm(context.Background(), 0)
	if st := Warming(); st.Running || st.Total != 8 || st.Failed != 5 || st.Done != 0 {
		t.Errorf("status = %+v", st)
	}
}

// The site lists a few models it cannot equalise; they must not stop the run.
func TestWarmGoesPastModelsTheSiteCannotEqualise(t *testing.T) {
	fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) {
		http.Error(w, "Measurement is required", http.StatusUnprocessableEntity)
	})
	dir, err := cacheDir()
	if err != nil {
		t.Fatal(err)
	}
	var models []string
	for _, n := range []string{"a", "b", "c", "d", "e", "f", "g", "h"} {
		models = append(models, `{"name":"`+n+`","source":"s","form":"over-ear","rig":"r"}`)
	}
	os.WriteFile(dir+"/index.json", []byte("["+strings.Join(models, ",")+"]"), 0o600)
	Warm(context.Background(), 0)
	if st := Warming(); st.Running || st.Total != 8 || st.Failed != 8 {
		t.Errorf("status = %+v", st)
	}
}
