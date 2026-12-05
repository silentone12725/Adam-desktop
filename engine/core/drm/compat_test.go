package drm

// Cross-engine fixture: ADAM_COMPAT_WRITE=<dir> go test ./core/drm -run TestCompatWrite writes
// <dir>/drm/{deviceinfo,classify}.jsonl.gz. deviceinfo records DeviceInfo for random contents of the DRM base
// directory and of ADAM_DEVICE_PROFILE; classify records ClassifySignInError for random Apple wording. The Rust port
// (engine-rs/crates/drm) must agree on every line.

import (
	"compress/gzip"
	"encoding/json"
	"errors"
	"math/rand"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func gzOut(t *testing.T, dir, name string) (*json.Encoder, func()) {
	t.Helper()
	if err := os.MkdirAll(filepath.Join(dir, "drm"), 0o755); err != nil {
		t.Fatal(err)
	}
	f, err := os.Create(filepath.Join(dir, "drm", name))
	if err != nil {
		t.Fatal(err)
	}
	gz, _ := gzip.NewWriterLevel(f, gzip.BestCompression)
	enc := json.NewEncoder(gz)
	enc.SetEscapeHTML(false)
	return enc, func() { gz.Close(); f.Close() }
}

func pick(r *rand.Rand, p []string) string { return p[r.Intn(len(p))] }

type deviceCase struct {
	SessionReady bool    `json:"session_ready"`
	DeviceID     *string `json:"device_id"`
	Profile      *string `json:"profile"`
	Env          string  `json:"env"`
	Out          string  `json:"out"`
	Err          string  `json:"err"`
	IDAfter      string  `json:"id_after"`
	Value        string  `json:"value"`
	FromEnv      bool    `json:"from_env"`
}

var idPool = []string{"0123456789abcdef", "0123456789abcdef\n", "  0123456789abcdef  ", "0123456789ABCDEF", "0123456789abcde", "0123456789abcdef0", "not-an-id\n", "", "dc28071e981c439e", "\n\n0123456789abcdef\r\n"}
var profilePool = []string{"samsung-s9", "Pixel-8", "PIXEL-8", "oneplus-11", "moto-edge-40", "xiaomi-13", "nothing-2", " pixel-8 \n", "Google Pixel 9", "Galaxy S9", "a/b", "", " ", "x", strings.Repeat("a", 40), strings.Repeat("a", 41), "-lead", "ok.name_1-2", "café", "Samsung S9", "tab\there", "pixel-8\nextra", "\n"}

func TestCompatWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("set ADAM_COMPAT_WRITE to record the cross-engine fixture")
	}
	r := rand.New(rand.NewSource(20260108))

	enc, done := gzOut(t, dir, "deviceinfo.jsonl.gz")
	for i := 0; i < 3000; i++ {
		c := deviceCase{SessionReady: r.Intn(3) == 0, Env: ""}
		if r.Intn(2) == 0 {
			v := pick(r, idPool)
			c.DeviceID = &v
		}
		if r.Intn(2) == 0 {
			v := pick(r, profilePool)
			c.Profile = &v
		}
		if r.Intn(3) == 0 {
			c.Env = pick(r, profilePool)
		}
		base := t.TempDir()
		if c.SessionReady {
			os.WriteFile(filepath.Join(base, "session-ready"), []byte("1"), 0o600)
		}
		if c.DeviceID != nil {
			os.WriteFile(filepath.Join(base, deviceIDFile), []byte(*c.DeviceID), 0o600)
		}
		if c.Profile != nil {
			os.WriteFile(filepath.Join(base, deviceProfileFile), []byte(*c.Profile), 0o600)
		}
		t.Setenv(deviceProfileEnv, c.Env)
		out, err := DeviceInfo(base)
		c.Out = out
		if err != nil {
			c.Err = err.Error()
		}
		if b, err := os.ReadFile(filepath.Join(base, deviceIDFile)); err == nil {
			c.IDAfter = string(b)
		} else {
			c.IDAfter = "<absent>"
		}
		c.Value, c.FromEnv = deviceProfileValue(base)
		enc.Encode(c)
	}
	done()

	enc, done = gzOut(t, dir, "classify.jsonl.gz")
	frags := []string{"forgot your password", "more than once", "too many", "locked", "disabled", "temporarily locked", "terms", "agree", "not yet been used", "has not been used", "never been used", "iTunes Store", "not been set up",
		"verification code", "incorrect", "invalid", "wrong", "expired", "not valid", "check the account information", "wrong password", "verification failed", "timed out", "deadline exceeded", "did not answer",
		"authenticate: ", "FairPlay setup: ", "FairPlay setup: libs missing", "Something else", "", " ", "ÄPFEL İ", "TERMS", "Locked"}
	for i := 0; i < 6000; i++ {
		var parts []string
		for j := 0; j < r.Intn(4); j++ {
			parts = append(parts, pick(r, frags))
		}
		msg := strings.Join(parts, pick(r, []string{" ", ": ", ""}))
		f := ClassifySignInError(errors.New(msg))
		enc.Encode(map[string]any{"msg": msg, "kind": f.Kind, "message": f.Message, "url": f.URL})
	}
	done()
}
