package autoeq

import "testing"

func eqOf(preamp float64, on bool) *Settings {
	return &Settings{Preamp: preamp, Bands: []Band{{Type: "PK", Freq: 1000, Gain: 3, Q: 1, Enabled: on}}}
}

func TestOffBypassesPreamp(t *testing.T) {
	if got := eqOf(-5, false).Effective(); got.Preamp != 0 || len(got.Bands) != 0 {
		t.Fatalf("a preamp-only EQ must be flat, got %+v", got)
	}
	if got := eqOf(-5, true).Effective(); got.Preamp != -5 {
		t.Fatalf("an EQ with an enabled band keeps its preamp, got %+v", got)
	}
}

func TestActiveDerivation(t *testing.T) {
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())
	c := &Controller{}
	manual := eqOf(-2, true)
	hp := eqOf(-6, true)

	if _, mode, _, _ := c.Active(manual); mode != ModeManual {
		t.Fatalf("disabled master switch plays the manual EQ, got %s", mode)
	}
	if err := c.PutPreset("bt:AA", hp, &PresetInfo{Model: "HD 650"}); err != nil {
		t.Fatal(err)
	}
	on := true
	_ = c.SetOutputSettings(&on, nil)
	_ = c.ReportOutput("bt:AA", "Headset")
	if s, mode, key, _ := c.Active(manual); mode != ModeDevice || key != "bt:AA" || s.Preamp != -6 {
		t.Fatalf("device preset expected, got %s %s %+v", mode, key, s)
	}
	_ = c.ReportOutput("usb:speakers", "Speakers")
	if s, mode, _, _ := c.Active(manual); mode != ModeBypass || len(s.Bands) != 0 {
		t.Fatalf("an output with no preset is flat under fallback off, got %s", mode)
	}
	fb := FallbackManual
	_ = c.SetOutputSettings(nil, &fb)
	if _, mode, _, _ := c.Active(manual); mode != ModeManual {
		t.Fatalf("fallback manual plays the manual EQ, got %s", mode)
	}

	// quick control bypass, cleared by an output change and by the master switch
	_ = c.ReportOutput("bt:AA", "Headset")
	c.SetBypass(true)
	if _, mode, _, _ := c.Active(manual); mode != ModeBypass {
		t.Fatal("bypass expected")
	}
	_ = c.ReportOutput("usb:speakers", "")
	if _, mode, _, _ := c.Active(manual); mode == ModeBypass {
		t.Fatal("an output change clears a bypass")
	}
	c.SetBypass(true)
	_ = c.SetOutputSettings(&on, nil)
	if _, mode, _, _ := c.Active(manual); mode == ModeBypass {
		t.Fatal("changing the master switch clears a bypass")
	}
}

func TestAliasAndRemovePreset(t *testing.T) {
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())
	c := &Controller{}
	if err := c.SetAlias("k", "Desk"); err != nil {
		t.Fatal(err)
	}
	d, ok, _ := c.Device("k")
	if !ok || d.Settings != nil || d.Alias != "Desk" {
		t.Fatalf("alias-only entry expected, got %+v", d)
	}
	_ = c.PutPreset("k", eqOf(0, true), nil)
	_ = c.RemovePreset("k")
	if d, ok, _ := c.Device("k"); !ok || d.Settings != nil || d.Alias != "Desk" {
		t.Fatalf("Remove preset keeps the alias, got %+v %v", d, ok)
	}
	_ = c.SetAlias("k", "")
	if _, ok, _ := c.Device("k"); ok {
		t.Fatal("an entry with neither preset nor alias is deleted")
	}
	// persisted across a fresh controller
	_ = c.PutPreset("p", eqOf(0, true), &PresetInfo{Model: "X"})
	c2 := &Controller{}
	if d, ok, _ := c2.Device("p"); !ok || d.Preset == nil || d.Preset.Model != "X" {
		t.Fatalf("preset must survive a restart, got %+v", d)
	}
	if err := c.SetAlias("", "x"); err == nil {
		t.Fatal("empty key must be rejected")
	}
}
