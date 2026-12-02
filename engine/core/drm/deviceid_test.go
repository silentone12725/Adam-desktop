package drm

import (
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func androidIDOf(t *testing.T, dir string) string {
	t.Helper()
	info, err := DeviceInfo(dir)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(info, deviceInfoPrefix) || strings.Count(info, "/") != 8 {
		t.Fatalf("device string %q is not the 9-field wrapper format", info)
	}
	return strings.TrimPrefix(info, deviceInfoPrefix)
}

func TestNewInstallGetsItsOwnStableDeviceID(t *testing.T) {
	a, b := t.TempDir(), t.TempDir()
	idA, idB := androidIDOf(t, a), androidIDOf(t, b)
	if !androidIDRe.MatchString(idA) || idA == legacyAndroidID {
		t.Fatalf("new install got %q, want a fresh 16-hex Android ID", idA)
	}
	if idA == idB {
		t.Fatal("two installs got the same device ID")
	}
	if again := androidIDOf(t, a); again != idA {
		t.Fatalf("device ID changed between starts: %q then %q", idA, again)
	}
	if fi, err := os.Stat(filepath.Join(a, deviceIDFile)); err != nil || (runtime.GOOS != "windows" && fi.Mode().Perm() != 0o600) {
		t.Fatalf("device-id must be stored with mode 0600: %v %v", fi, err)
	}
}

// Apple ties a saved login to its device ID: an existing session keeps the
// shared ID it was created with instead of being signed out by the upgrade.
func TestExistingSessionKeepsTheSharedID(t *testing.T) {
	dir := t.TempDir()
	os.WriteFile(filepath.Join(dir, "session-ready"), []byte("1"), 0o600)
	if id := androidIDOf(t, dir); id != legacyAndroidID {
		t.Fatalf("existing session got %q, want the shared ID it logged in with", id)
	}
}

func TestCorruptDeviceIDIsReplaced(t *testing.T) {
	dir := t.TempDir()
	os.WriteFile(filepath.Join(dir, deviceIDFile), []byte("not-an-id\n"), 0o600)
	if id := androidIDOf(t, dir); !androidIDRe.MatchString(id) {
		t.Fatalf("corrupt file produced %q", id)
	}
}

// Sign-out keeps the device ID, as Apple's own apps do (a legacy install keeps the
// legacy ID Apple already trusts); only Forget This Device gives a fresh one.
func TestLogoutKeepsTheIDAndForgetDeviceRenewsIt(t *testing.T) {
	dir := t.TempDir()
	os.WriteFile(filepath.Join(dir, "session-ready"), []byte("1"), 0o600)
	if androidIDOf(t, dir) != legacyAndroidID {
		t.Fatal("setup: expected the legacy ID")
	}
	if err := NewSessionManager(dir).ClearSession(); err != nil {
		t.Fatal(err)
	}
	if id := androidIDOf(t, dir); id != legacyAndroidID {
		t.Fatalf("sign-out changed the device ID to %q", id)
	}
	s := NewSessionManager(dir)
	if err := s.MarkLogoutPending(scopeDevice); err != nil {
		t.Fatal(err)
	}
	if err := s.CompletePendingLogout(); err != nil {
		t.Fatal(err)
	}
	if id := androidIDOf(t, dir); id == legacyAndroidID || !androidIDRe.MatchString(id) {
		t.Fatalf("after forgetting the device got %q, want a fresh unique ID", id)
	}
}

// Apple's library answers in the locale this string names. The sign-in code reads its English wording, in
// ClassifySignInError and in the account sheet's wrong-password dialog; see the note on deviceInfoPrefix.
func TestDeviceInfoPinsTheEnglishLocale(t *testing.T) {
	info, err := DeviceInfo(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(info, "/en-US/en-US/") {
		t.Fatalf("device info %q no longer pins the English locale: update ClassifySignInError and the account sheet's isWrongPasswordDialog, whose matching depends on it", info)
	}
}

func TestDeviceProfileSelectsTheModelAndNothingElse(t *testing.T) {
	dir := t.TempDir()
	t.Setenv(deviceProfileEnv, "")
	def, err := DeviceInfo(dir)
	if err != nil || !strings.HasPrefix(def, deviceInfoPrefix) {
		t.Fatalf("default device string %q (%v) must keep the Samsung S9 prefix", def, err)
	}
	id := strings.TrimPrefix(def, deviceInfoPrefix)

	for _, tc := range []struct{ value, model string }{
		{"pixel-8", "Google Pixel 8"},
		{"PIXEL-8", "Google Pixel 8"},        // preset names ignore case
		{"Google Pixel 9", "Google Pixel 9"}, // a free-form model
		{"bad/model", defaultDeviceModel},    // the field separator is refused
		{"", defaultDeviceModel},
		{strings.Repeat("a", 41), defaultDeviceModel},
		{"  samsung-s9  ", defaultDeviceModel},
	} {
		if err := os.WriteFile(filepath.Join(dir, deviceProfileFile), []byte(tc.value+"\n"), 0o600); err != nil {
			t.Fatal(err)
		}
		info, err := DeviceInfo(dir)
		if err != nil {
			t.Fatal(err)
		}
		fields := strings.Split(info, "/")
		if len(fields) != 9 || fields[4] != tc.model {
			t.Fatalf("profile %q gave %q, want model %q in a 9-field string", tc.value, info, tc.model)
		}
		if fields[8] != id || fields[0] != "Music" || fields[2] != "Android" || fields[6] != "en-US" || fields[7] != "en-US" {
			t.Fatalf("profile %q changed another field or the Android ID: %q", tc.value, info)
		}
	}
}

func TestDeviceProfileEnvOverridesTheFileAndForgetDeviceKeepsIt(t *testing.T) {
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, deviceProfileFile), []byte("galaxy-s23\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	t.Setenv(deviceProfileEnv, "pixel-8")
	if m := deviceModel(dir); m != "Google Pixel 8" {
		t.Fatalf("env gave %q, want the environment to win over the file", m)
	}
	t.Setenv(deviceProfileEnv, "")
	if m := deviceModel(dir); m != "Samsung SM-S911B" {
		t.Fatalf("file gave %q", m)
	}
	s := &SessionManager{baseDir: dir}
	for _, p := range s.deviceFiles() {
		if filepath.Base(p) == deviceProfileFile {
			t.Fatal("device-profile must survive Forget This Device")
		}
	}
	for name, model := range deviceProfiles {
		if !modelRe.MatchString(model) || strings.Contains(model, "/") {
			t.Fatalf("preset %q has an unusable model %q", name, model)
		}
	}
}
