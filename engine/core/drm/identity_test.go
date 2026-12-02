package drm

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// newIdentityDir is a DRM data folder inside its own parent, so the saved folder (a sibling) belongs to the test.
func newIdentityDir(t testing.TB) string {
	t.Helper()
	base := filepath.Join(t.TempDir(), "files")
	if err := os.MkdirAll(base, 0o700); err != nil {
		t.Fatal(err)
	}
	return base
}

func putIdentity(t testing.TB, base, androidID, profile string, records bool) {
	t.Helper()
	put := func(name, content string) {
		if err := os.WriteFile(filepath.Join(base, name), []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	for _, n := range append([]string{"device-profile"}, appleRecordNames...) {
		os.Remove(filepath.Join(base, n)) // a new identity replaces the old one entirely
	}
	put("device-id", androidID+"\n")
	if profile != "" {
		put("device-profile", profile+"\n")
	}
	if records {
		put("adi.pb", "adi-"+androidID)
		put("IC-Info.sids", "ic-"+androidID)
		put("fsi.pdat", "fsi-"+androidID)
	}
}

func TestIdentityLabelValidation(t *testing.T) {
	good := []string{"Work laptop", "pixel-8 (test)", "A", "Dev_1.2 & co", "O'Brien #2", "Ünïcode ok", strings.Repeat("a", 40), "  trimmed  "}
	for _, s := range good {
		if _, err := ValidateIdentityLabel(s); err != nil {
			t.Errorf("%q rejected: %v", s, err)
		}
	}
	bad := map[string]string{
		"empty":          "",
		"spaces":         "   ",
		"too long":       strings.Repeat("a", 41),
		"html":           "<b>x</b>",
		"script":         "<script>alert(1)</script>",
		"quote":          `a"b`,
		"slash":          "a/b",
		"backslash":      `a\b`,
		"newline":        "a\nb",
		"tab":            "a\tb",
		"nul":            "a\x00b",
		"double space":   "a  b",
		"right-to-left":  "abc\u202edef",
		"zero width":     "a\u200bb",
		"bidi isolate":   "a\u2066b",
		"nbsp":           "a\u00a0b",
		"emoji":          "ok \U0001F600",
		"private use":    "a\ue000b",
		"invalid utf8":   "a\xffb",
		"line separator": "a\u2028b",
		"combining spam": "á̂̃b", // marks are not letters
		"backtick":       "a`b",
		"dollar":         "a$b",
		"semicolon":      "a;b",
		"percent":        "a%b",
	}
	for name, s := range bad {
		if _, err := ValidateIdentityLabel(s); !errors.Is(err, ErrIdentityLabel) {
			t.Errorf("%s: %q accepted (err %v)", name, s, err)
		}
	}
}

func TestIdentityActiveDescribesWithoutLeaking(t *testing.T) {
	base := newIdentityDir(t)
	s := NewIdentityStore(base)
	t.Setenv(deviceProfileEnv, "")
	a := s.Active()
	if a.Profile != "samsung-s9" || a.Model != "Samsung S9" || a.Release != "10" || a.Registered || a.FromEnv || a.SavedAs != "" {
		t.Fatalf("fresh install: %+v", a)
	}
	putIdentity(t, base, "0123456789abcdef", "pixel-8", true)
	a = s.Active()
	if a.Profile != "pixel-8" || a.Model != "Google Pixel 8" || a.Release != "14" || !a.Registered {
		t.Fatalf("registered pixel: %+v", a)
	}
	if strings.Contains(strings.Join([]string{a.ID, a.Label, a.Profile, a.Model, a.Release, a.Created, a.SavedAs}, "|"), "0123456789abcdef") {
		t.Fatal("the Android ID must never appear in an identity description")
	}
	t.Setenv(deviceProfileEnv, "nothing-2")
	if a := s.Active(); !a.FromEnv || a.Profile != "nothing-2" {
		t.Fatalf("environment override not reported: %+v", a)
	}
}

func TestIdentitySaveListDeleteAndLimits(t *testing.T) {
	t.Setenv(deviceProfileEnv, "")
	base := newIdentityDir(t)
	s := NewIdentityStore(base)
	putIdentity(t, base, "aaaaaaaaaaaaaaaa", "pixel-8", true)

	saved, err := s.Save("  Work laptop ")
	if err != nil || saved.Label != "Work laptop" || saved.Model != "Google Pixel 8" || len(saved.ID) != 16 {
		t.Fatalf("Save: %+v %v", saved, err)
	}
	if _, err := s.Save("work LAPTOP"); !errors.Is(err, ErrIdentityLabelUsed) {
		t.Fatalf("label reuse (case-insensitive) must fail, got %v", err)
	}
	if _, err := s.Save("Another name"); !errors.Is(err, ErrIdentityDuplicate) {
		t.Fatalf("the same Android ID twice must fail, got %v", err)
	}
	if got := s.Active().SavedAs; got != saved.ID {
		t.Fatalf("Active().SavedAs = %q, want %q", got, saved.ID)
	}
	if _, err := s.Save("bad/label"); !errors.Is(err, ErrIdentityLabel) {
		t.Fatalf("bad label must fail, got %v", err)
	}
	// The folder holds fixed names only, with private permissions, and is named by the random id.
	dir := filepath.Join(filepath.Dir(base), identitiesDirName, saved.ID)
	entries, _ := os.ReadDir(dir)
	var names []string
	for _, e := range entries {
		names = append(names, e.Name())
		if fi, _ := e.Info(); fi.Mode().Perm() != 0o600 {
			t.Errorf("%s has mode %v, want 0600", e.Name(), fi.Mode().Perm())
		}
	}
	if strings.Join(names, ",") != "IC-Info.sids,adi.pb,device-id,fsi.pdat,meta.json" {
		t.Fatalf("saved files: %v", names)
	}
	if list := s.List(); len(list) != 1 || list[0].ID != saved.ID {
		t.Fatalf("List: %+v", list)
	}

	// The limit.
	for i := 1; i < MaxSavedIdentities; i++ {
		id := strings.Repeat(string(rune('a'+i)), 16)
		putIdentity(t, base, id, "oneplus-11", false)
		if _, err := s.Save("Identity " + id[:3]); err != nil {
			t.Fatalf("save %d: %v", i, err)
		}
	}
	putIdentity(t, base, "ffffffffffffffff", "pixel-8", false)
	if _, err := s.Save("One too many"); !errors.Is(err, ErrIdentityLimit) {
		t.Fatalf("the %dth identity must be refused, got %v", MaxSavedIdentities+1, err)
	}

	if err := s.Delete(saved.ID); err != nil {
		t.Fatal(err)
	}
	if err := s.Delete(saved.ID); !errors.Is(err, ErrIdentityNotFound) {
		t.Fatalf("second delete: %v", err)
	}
	for _, bad := range []string{"", "../x", "..", "abc", strings.Repeat("g", 16), saved.ID + "/.."} {
		if err := s.Delete(bad); !errors.Is(err, ErrIdentityNotFound) {
			t.Errorf("Delete(%q) = %v, want not found", bad, err)
		}
	}
	if _, err := os.Stat(base); err != nil {
		t.Fatal("deleting a saved identity must not touch the active one")
	}
}

func TestIdentitySaveWithNoIdentityYetCreatesOne(t *testing.T) {
	t.Setenv(deviceProfileEnv, "")
	base := newIdentityDir(t)
	s := NewIdentityStore(base)
	saved, err := s.Save("Fresh")
	if err != nil || saved.Profile != "samsung-s9" {
		t.Fatalf("%+v %v", saved, err)
	}
	if id := s.activeAndroidID(); id == "" {
		t.Fatal("an Android ID should exist now")
	}
}

func TestIdentityDamagedSavedFolderIsIgnoredNotHalfLoaded(t *testing.T) {
	t.Setenv(deviceProfileEnv, "")
	base := newIdentityDir(t)
	s := NewIdentityStore(base)
	putIdentity(t, base, "aaaaaaaaaaaaaaaa", "pixel-8", false)
	saved, _ := s.Save("Good")
	root := filepath.Join(filepath.Dir(base), identitiesDirName)
	for name, content := range map[string]string{
		"1111111111111111": "{",                                                                                    // not JSON
		"2222222222222222": `{"format":2,"label":"x","profile":"pixel-8","created":"2026-01-01T00:00:00Z"}`,        // wrong format
		"3333333333333333": `{"format":1,"label":"a\u202eb","profile":"pixel-8","created":"2026-01-01T00:00:00Z"}`, // bad label
		"4444444444444444": `{"format":1,"label":"ok","profile":"evil/model","created":"2026-01-01T00:00:00Z"}`,    // bad profile
	} {
		d := filepath.Join(root, name)
		os.MkdirAll(d, 0o700)
		os.WriteFile(filepath.Join(d, "meta.json"), []byte(content), 0o600)
		os.WriteFile(filepath.Join(d, "device-id"), []byte("bbbbbbbbbbbbbbbb\n"), 0o600)
	}
	os.MkdirAll(filepath.Join(root, "not-an-id"), 0o700)
	if list := s.List(); len(list) != 1 || list[0].ID != saved.ID {
		t.Fatalf("only the good identity should list, got %+v", list)
	}
	if err := s.restore("1111111111111111"); err == nil {
		t.Fatal("restoring a damaged identity must fail")
	}
}

func TestIdentityRestoreReplacesEveryFile(t *testing.T) {
	t.Setenv(deviceProfileEnv, "")
	base := newIdentityDir(t)
	s := NewIdentityStore(base)
	putIdentity(t, base, "aaaaaaaaaaaaaaaa", "pixel-8", false) // only the Android ID: never signed in
	saved, err := s.Save("No records")
	if err != nil {
		t.Fatal(err)
	}
	// The active identity changes, and gains records.
	putIdentity(t, base, "bbbbbbbbbbbbbbbb", "xiaomi-13", true)
	if err := s.Restore(saved.ID); err != nil {
		t.Fatal(err)
	}
	if got := s.activeAndroidID(); got != "aaaaaaaaaaaaaaaa" {
		t.Fatalf("Android ID after restore: %q", got)
	}
	for _, n := range appleRecordNames {
		if exists(base, n) {
			t.Errorf("%s survived: a restore must not mix the old identity's records into the restored one", n)
		}
	}
	if a := s.Active(); a.Profile != "pixel-8" || a.SavedAs != saved.ID || a.Registered {
		t.Fatalf("Active after restore: %+v", a)
	}
	if err := s.Restore("0000000000000000"); !errors.Is(err, ErrIdentityNotFound) {
		t.Fatalf("restoring a missing identity: %v", err)
	}
}

func TestIdentitySetPreset(t *testing.T) {
	t.Setenv(deviceProfileEnv, "")
	base := newIdentityDir(t)
	s := NewIdentityStore(base)
	for _, bad := range []string{"", "Google Pixel 9", "../x", "PIXEL-8", "pixel-8\nx"} {
		if err := s.SetPreset(bad); !errors.Is(err, ErrIdentityInvalid) {
			t.Errorf("SetPreset(%q) = %v, want invalid (presets only)", bad, err)
		}
	}
	if err := s.SetPreset("nothing-2"); err != nil {
		t.Fatal(err)
	}
	if a := s.Active(); a.Profile != "nothing-2" || a.Release != "13" {
		t.Fatalf("%+v", a)
	}
	t.Setenv(deviceProfileEnv, "pixel-8")
	if err := s.SetPreset("xiaomi-13"); !errors.Is(err, ErrIdentityEnv) {
		t.Fatalf("with the environment variable set the file would be ignored: %v", err)
	}
}

func TestIdentityPresetListIsStable(t *testing.T) {
	names := PresetNames()
	if len(names) != len(deviceProfiles) || names[0] != "samsung-s9" {
		t.Fatalf("PresetNames: %v", names)
	}
	for _, n := range names {
		if info, ok := PresetInfo(n); !ok || info.Model == "" || info.Release == "" {
			t.Errorf("preset %q: %+v %v", n, info, ok)
		}
	}
}
