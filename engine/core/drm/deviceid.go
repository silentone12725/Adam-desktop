package drm

import (
	"crypto/rand"
	"encoding/hex"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

// The wrapper's default 9-field device string. Only the last field, the Android
// ID, identifies the device to Apple; it used to be the same for every install.
const (
	// The locale and language (en-US twice) are part of this string and are what Apple's library answers in:
	// its dialogs ("Retry", "Cancel", "Sign In") and its error text are English whatever language the page is in.
	// ClassifySignInError and the account sheet's wrong-password dialog match that English text, so changing the
	// locale here means changing them too; TestDeviceInfoPinsTheEnglishLocale fails until you do.
	deviceInfoPrefix = "Music/4.9/Android/10/Samsung S9/7663313/en-US/en-US/"
	legacyAndroidID  = "dc28071e981c439e"
	deviceIDFile     = "device-id"

	// deviceProfileFile holds the device profile this install presents (a preset name or a model text); it is not
	// a device file, so Forget This Device keeps it. ADAM_DEVICE_PROFILE overrides it.
	deviceProfileFile  = "device-profile"
	deviceProfileEnv   = "ADAM_DEVICE_PROFILE"
	defaultDeviceModel = "Samsung S9"
)

// deviceProfiles are named shortcuts for the model field of the device string, so a user can move to another
// identity from a file or an environment variable if Apple stops accepting the current one. Only the default has
// been used with Apple; the others are untested. The model text is "Manufacturer Model" like Apple's own device
// list shows it. It must never contain "/" (the field separator).
var deviceProfiles = map[string]string{
	"samsung-s9":   defaultDeviceModel,
	"pixel-8":      "Google Pixel 8",
	"galaxy-s23":   "Samsung SM-S911B",
	"oneplus-11":   "OnePlus CPH2449",
	"moto-edge-40": "motorola XT2303-2",
}

// modelRe limits a free-form model to what an Android Build.MODEL looks like, with no field separator.
var modelRe = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9 ._-]{0,39}$`)

// deviceModel resolves the model field: ADAM_DEVICE_PROFILE, else baseDir/device-profile, else the default. The
// value is a preset name or a model text; anything else falls back to the default.
func deviceModel(baseDir string) string {
	v := strings.TrimSpace(os.Getenv(deviceProfileEnv))
	if v == "" {
		if b, err := os.ReadFile(filepath.Join(baseDir, deviceProfileFile)); err == nil {
			v = strings.TrimSpace(string(b))
		}
	}
	if m, ok := deviceProfiles[strings.ToLower(v)]; ok {
		return m
	}
	if modelRe.MatchString(v) {
		return v
	}
	return defaultDeviceModel
}

var androidIDRe = regexp.MustCompile(`^[0-9a-f]{16}$`)

// DeviceInfo returns this install's device string for the FairPlay session.
//
// The Android ID is generated once (64 random bits, like a real Android ID) and
// kept in baseDir/device-id. Apple ties a saved login to the ID it was created
// with, so an install that already has a working session keeps the old shared
// ID instead of being signed out by the upgrade. A plain sign-out keeps the file
// (the account is signed out, the device stays known to Apple); only "Forget
// This Device" removes it, and the next DeviceInfo call then generates a new ID.
func DeviceInfo(baseDir string) (string, error) {
	id, err := androidID(baseDir)
	if err != nil {
		return "", err
	}
	return strings.Replace(deviceInfoPrefix, defaultDeviceModel, deviceModel(baseDir), 1) + id, nil
}

func androidID(baseDir string) (string, error) {
	path := filepath.Join(baseDir, deviceIDFile)
	if b, err := os.ReadFile(path); err == nil {
		if id := strings.TrimSpace(string(b)); androidIDRe.MatchString(id) {
			return id, nil
		}
	}
	id := legacyAndroidID
	if _, err := os.Stat(filepath.Join(baseDir, "session-ready")); err != nil {
		var b [8]byte
		if _, err := rand.Read(b[:]); err != nil {
			return "", err
		}
		id = hex.EncodeToString(b[:])
	}
	if err := os.MkdirAll(baseDir, 0o700); err != nil {
		return "", err
	}
	// Publish with a hard link, which fails when another caller got there first; then both use that caller's ID
	// instead of the later rename silently replacing it and leaving this session on an ID the file no longer holds.
	f, err := os.CreateTemp(baseDir, deviceIDFile+".tmp-*")
	if err != nil {
		return "", err
	}
	tmp := f.Name()
	defer os.Remove(tmp)
	if _, err := f.WriteString(id + "\n"); err != nil {
		f.Close()
		return "", err
	}
	if err := f.Chmod(0o600); err != nil {
		f.Close()
		return "", err
	}
	if err := f.Close(); err != nil {
		return "", err
	}
	if err := os.Link(tmp, path); err != nil {
		if b, rerr := os.ReadFile(path); rerr == nil {
			if existing := strings.TrimSpace(string(b)); androidIDRe.MatchString(existing) {
				return existing, nil
			}
		}
		// No hard links here (or the file is unusable): fall back to replacing it.
		if err := os.Rename(tmp, path); err != nil {
			return "", err
		}
	}
	return id, nil
}
