package drm

// Cross-engine fixture for the identity store: ADAM_COMPAT_WRITE=<dir> go test ./core/drm -run TestCompatIdentityWrite
// writes <dir>/drm/{identity,labels}.jsonl.gz. identity runs random operations over random folders; labels records
// ValidateIdentityLabel. The Rust port (engine-rs/crates/drm) must agree on every line.

import (
	"encoding/json"
	"math/rand"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"testing"
)

type identityCase struct {
	Active map[string]string            `json:"active"` // file name -> content in the DRM folder
	Saved  map[string]map[string]string `json:"saved"`  // saved id -> file name -> content ("meta.json" included)
	Env    string                       `json:"env"`
	Ops    [][]string                   `json:"ops"`
	Out    []string                     `json:"out"`
	After  map[string]string            `json:"after"` // path relative to the parent folder -> content
}

var labelPool = []string{"Laptop", "laptop", "My Mac (2)", "a", "", " ", "  x  ", "double  space", strings.Repeat("a", 40), strings.Repeat("a", 41), "日本語", "tab\there", "emoji 🎵", "ok.name_1-2", "a/b", "café", "a\u200bb", "\u202eevil", "x́", "Ⅻ", "٣٤", " nb", "(){}[]", "'&+#@:", "<b>", "a\nb", "�"}
var goodLabels = []string{"Laptop", "laptop", "My Mac (2)", "ok.name_1-2", "Work PC", "日本語", "'&+#@:", "Pixel 8"}

func label(r *rand.Rand) string {
	if r.Intn(6) != 0 {
		return pick(r, goodLabels)
	}
	return pick(r, labelPool)
}

var savedIDPool = []string{"0123456789abcdef", "fedcba9876543210", "aaaaaaaaaaaaaaaa", "0123456789abcdef", "fedcba9876543210", "aaaaaaaaaaaaaaaa", "0123456789ABCDEF", "short"}
var androidPool = []string{"0123456789abcdef", "fedcba9876543210", "aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "0123456789abcdef", "fedcba9876543210", "bad", "0123456789abcdef\n"}
var createdPool = []string{"2026-01-01T00:00:00Z", "2026-02-01T00:00:00Z", "2025-12-31T23:59:59Z", "2026-01-01T00:00:00Z", "", "x"}

func metaJSON(r *rand.Rand) string {
	m := map[string]any{"format": 1, "label": label(r), "profile": pick(r, []string{"samsung-s9", "pixel-8", "pixel-8", "samsung-s9", "Google Pixel 9", "bad/model", "PIXEL-8", ""}), "created": pick(r, createdPool)}
	if r.Intn(20) == 0 {
		m["format"] = 2
	}
	b, _ := json.Marshal(m)
	if r.Intn(12) == 0 {
		return string(b[:len(b)/2])
	}
	return string(b)
}

func snapshotAll(root string) map[string]string {
	out := map[string]string{}
	filepath.Walk(root, func(p string, info os.FileInfo, err error) error {
		if err != nil || p == root {
			return nil
		}
		rel, _ := filepath.Rel(root, p)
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

func TestCompatIdentityWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("set ADAM_COMPAT_WRITE to record the cross-engine fixture")
	}
	r := rand.New(rand.NewSource(20260109))

	enc, done := gzOut(t, dir, "labels.jsonl.gz")
	for _, l := range labelPool {
		got, err := ValidateIdentityLabel(l)
		enc.Encode(map[string]string{"in": l, "out": got, "err": errStr(err)})
	}
	done()

	enc, done = gzOut(t, dir, "identity.jsonl.gz")
	defer done()
	for i := 0; i < 2500; i++ {
		c := identityCase{Active: map[string]string{}, Saved: map[string]map[string]string{}}
		if r.Intn(4) != 0 {
			c.Active["device-id"] = pick(r, androidPool) + pick(r, []string{"", "\n"})
		}
		for _, n := range []string{"adi.pb", "IC-Info.sids", "fsi.pdat"} {
			if r.Intn(3) == 0 {
				c.Active[n] = pick(r, []string{"x", "", "record"})
			}
		}
		if r.Intn(2) == 0 {
			c.Active["device-profile"] = pick(r, []string{"pixel-8\n", "samsung-s9", "Google Pixel 9", "bad/model", "", "ONEPLUS-11"})
		}
		for j := 0; j < r.Intn(4); j++ {
			id := pick(r, savedIDPool)
			files := map[string]string{"meta.json": metaJSON(r)}
			if r.Intn(8) != 0 {
				files["device-id"] = pick(r, androidPool)
			}
			for _, n := range []string{"adi.pb", "IC-Info.sids", "fsi.pdat"} {
				if r.Intn(3) == 0 {
					files[n] = "rec-" + id
				}
			}
			if r.Intn(10) == 0 {
				files["stray.txt"] = "x"
			}
			c.Saved[id] = files
		}
		if r.Intn(5) == 0 {
			c.Env = pick(r, []string{"pixel-8", "bad/model", "Google Pixel 9"})
		}
		parent := t.TempDir()
		base := filepath.Join(parent, "drm")
		os.MkdirAll(base, 0o700)
		for n, v := range c.Active {
			os.WriteFile(filepath.Join(base, n), []byte(v), 0o600)
		}
		for id, files := range c.Saved {
			d := filepath.Join(parent, "identities", id)
			os.MkdirAll(d, 0o700)
			for n, v := range files {
				os.WriteFile(filepath.Join(d, n), []byte(v), 0o600)
			}
		}
		t.Setenv(deviceProfileEnv, c.Env)
		st := NewIdentityStore(base)
		for j := 0; j < 1+r.Intn(6); j++ {
			var op []string
			var res string
			switch r.Intn(9) {
			case 0:
				op = []string{"active"}
				b, _ := json.Marshal(st.Active())
				res = string(b)
			case 1:
				op = []string{"list"}
				b, _ := json.Marshal(st.List())
				res = string(b)
			case 2:
				id := pick(r, savedIDPool)
				op = []string{"get", id}
				v, ok := st.Get(id)
				b, _ := json.Marshal(v)
				res = boolStr(ok) + string(b)
			case 3, 4:
				l := label(r)
				op = []string{"save", l}
				v, err := st.Save(l)
				b, _ := json.Marshal(v)
				res = errStr(err) + "|" + string(b)
			case 5:
				id := pick(r, savedIDPool)
				op = []string{"delete", id}
				res = errStr(st.Delete(id))
			case 6:
				n := pick(r, []string{"pixel-8", "samsung-s9", "nope", "Pixel-8", "nothing-2"})
				op = []string{"preset", n}
				res = errStr(st.SetPreset(n))
			case 7:
				id := pick(r, savedIDPool)
				op = []string{"restore", id}
				res = errStr(st.Restore(id))
			case 8:
				op = []string{"presets"}
				names := PresetNames()
				b, _ := json.Marshal(names)
				info, _ := PresetInfo("pixel-8")
				ib, _ := json.Marshal(info)
				res = string(b) + string(ib)
			}
			c.Ops = append(c.Ops, op)
			c.Out = append(c.Out, res)
		}
		c.After = snapshotAll(parent)
		enc.Encode(c)
		_ = sort.Strings
	}
}
