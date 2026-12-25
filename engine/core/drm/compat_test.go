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
	"sort"
	"strings"
	"testing"
	"time"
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

	writeSessionCases(t, dir, r)
}

type sessionCase struct {
	Files map[string]string `json:"files"` // relative path -> content; a trailing "/" is a directory
	Old   []string          `json:"old"`   // files whose mtime is made old
	Web   [2]string         `json:"web"`
	Ops   []string          `json:"ops"`
	Out   []string          `json:"out"`
	After map[string]string `json:"after"`
}

var sessionNames = []string{"mpl_db/", "mpl_db/accounts.sqlitedb", "STOREFRONT_ID", "MUSIC_TOKEN", "drm-state", "session-ready", "2fa.txt", "device-id", "adi.pb", "IC-Info.sids", "fsi.pdat", "device-profile", "signin-pause",
	"logout-pending", "logout-pending.backstop-0123456789abcdef0123456789abcdef", "logout-pending.backstop-fedcba9876543210fedcba9876543210", "logout-pending.backstop-0123456789abcdef0123456789abcdef.tmp", "logout-pending.backstop-XYZ", "logout-pending.backstop-0123456789ABCDEF0123456789ABCDEF", "logout-pending.tmp",
	"33F633BF6AC7D676168B84C3594A7941AF2BEC09", "33f633bf6ac7d676168b84c3594a7941af2bec09", "33F633BF6AC7D676168B84C3594A7941AF2BEC0", "keys/", "engine-session.lock", "other.txt"}
var contentPool = []string{"", "device", "account", "device\n", " device ", "1", "garbage", "143467-2,31", "usertoken\n", "  tok  ", "x"}

func snapshot(dir string) map[string]string {
	out := map[string]string{}
	filepath.Walk(dir, func(p string, info os.FileInfo, err error) error {
		if err != nil || p == dir {
			return nil
		}
		rel, _ := filepath.Rel(dir, p)
		if info.IsDir() {
			out[rel+"/"] = ""
		} else {
			b, _ := os.ReadFile(p)
			out[rel] = string(b)
		}
		return nil
	})
	return out
}

func writeSessionCases(t *testing.T, dir string, r *rand.Rand) {
	enc, done := gzOut(t, dir, "session.jsonl.gz")
	defer done()
	for i := 0; i < 2500; i++ {
		c := sessionCase{Files: map[string]string{}}
		for _, n := range sessionNames {
			if r.Intn(3) == 0 {
				if strings.HasSuffix(n, "/") {
					c.Files[n] = ""
				} else {
					c.Files[n] = pick(r, contentPool)
				}
			}
		}
		for n := range c.Files {
			if !strings.HasSuffix(n, "/") && r.Intn(3) == 0 {
				c.Old = append(c.Old, n)
			}
		}
		sort.Strings(c.Old)
		if r.Intn(3) == 0 {
			c.Web = [2]string{pick(r, []string{"", "webtok", " webtok\n"}), pick(r, []string{"", "us", "143467-2,31"})}
		}
		base := filepath.Join(t.TempDir(), "drm")
		os.MkdirAll(base, 0o700)
		names := make([]string, 0, len(c.Files))
		for n := range c.Files {
			names = append(names, n)
		}
		sort.Strings(names)
		for _, n := range names { // directories first, since "a/" sorts before "a/b"
			if strings.HasSuffix(n, "/") {
				os.MkdirAll(filepath.Join(base, n), 0o700)
			}
		}
		for _, n := range names {
			if !strings.HasSuffix(n, "/") {
				os.MkdirAll(filepath.Dir(filepath.Join(base, n)), 0o700)
				os.WriteFile(filepath.Join(base, n), []byte(c.Files[n]), 0o600)
			}
		}
		for _, n := range c.Old {
			old := time.Now().Add(-time.Hour)
			os.Chtimes(filepath.Join(base, n), old, old)
		}
		s := NewSessionManager(base)
		if c.Web != [2]string{} {
			w := c.Web
			s.SetWebSession(func() (string, string) { return w[0], w[1] })
		}
		ops := []string{"has", "storefront", "token", "mark-account", "mark-device", "has", "complete", "has", "clear", "has", "info", "pending"}
		for j := 0; j < 1+r.Intn(5); j++ {
			op := pick(r, ops)
			c.Ops = append(c.Ops, op)
			res := ""
			switch op {
			case "has":
				res = boolStr(s.HasSession())
			case "storefront":
				res = s.ReadStorefrontID()
			case "token":
				res = s.ReadMusicToken()
			case "mark-account":
				res = errStr(s.MarkLogoutPending(scopeAccount))
			case "mark-device":
				res = errStr(s.MarkLogoutPending(scopeDevice))
			case "complete":
				res = errStr(s.CompletePendingLogout())
			case "clear":
				res = errStr(s.ClearSession())
			case "info":
				if si := s.SessionInfo(); si != nil {
					res = si.StorefrontID + "|" + si.MusicToken
				} else {
					res = "<nil>"
				}
			case "pending":
				p, err := s.pending()
				res = p.scope.String() + "|" + errStr(err) + "|" + boolStr(p.any())
			}
			c.Out = append(c.Out, res)
		}
		c.After = snapshot(base)
		enc.Encode(c)
	}
}

func boolStr(b bool) string {
	if b {
		return "true"
	}
	return "false"
}

func errStr(err error) string {
	if err == nil {
		return ""
	}
	return err.Error()
}
