package drm

// Cross-engine fixture for identity bundles: ADAM_COMPAT_WRITE=<dir> go test ./core/drm -run TestCompatBundleWrite writes
// <dir>/drm/bundle.jsonl.gz: bundles (good, damaged and hostile) with what OpenBundle makes of them. The Rust port
// must accept and reject the same ones and unpack the same files. TestRustBundlesOpen reads the other direction.

import (
	"archive/zip"
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"io"
	"math/rand"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

type bundleCase struct {
	Bundle []byte            `json:"bundle"`
	Pass   string            `json:"pass"`
	Err    string            `json:"err"`
	Label  string            `json:"label"`
	Prof   string            `json:"profile"`
	Files  map[string]string `json:"files"` // name -> sha256 hex of the unpacked file
	Kind   string            `json:"kind"`
}

const fixedIter = 200_000

func randFiles(r *rand.Rand) identityFiles {
	f := identityFiles{deviceIDFile: []byte(pick(r, []string{"0123456789abcdef\n", "fedcba9876543210", "  aaaaaaaaaaaaaaaa "}))}
	for _, n := range appleRecordNames {
		if r.Intn(2) == 0 {
			f[n] = []byte(strings.Repeat("rec", r.Intn(50)))
		}
	}
	return f
}

// craft builds a bundle like buildBundle but lets a test edit the manifest map or the raw text, and the zips.
func craftBundle(r *rand.Rand, files identityFiles, pass string, edit func(m map[string]any), rawEdit func(string) string, outer func(manifest, sealed []byte) []byte, inner func([]bundleEntry) []byte) []byte {
	var entries []bundleEntry
	for _, n := range identityFileNames {
		if b, ok := files[n]; ok {
			entries = append(entries, bundleEntry{n, b})
		}
	}
	var innerZip []byte
	if inner != nil {
		innerZip = inner(entries)
	} else {
		innerZip, _ = writeZip(identityFileNames, func(n string) ([]byte, bool) { b, ok := files[n]; return b, ok })
	}
	hashes := map[string]string{}
	for n, b := range files {
		sum := sha256.Sum256(b)
		hashes[n] = hex.EncodeToString(sum[:])
	}
	salt, nonce := make([]byte, 16), make([]byte, 12)
	r.Read(salt)
	r.Read(nonce)
	p := pick(r, []string{"samsung-s9", "pixel-8", "Google Pixel 9"})
	prof, model, release, _ := profileInfo(p)
	m := map[string]any{"format": 1, "label": pick(r, goodLabels), "profile": prof, "model": model, "release": release, "created": "2026-01-02T03:04:05Z", "files": hashes,
		"kdf": map[string]any{"name": "pbkdf2-sha256", "iterations": fixedIter, "salt": base64.StdEncoding.EncodeToString(salt)}, "cipher": map[string]any{"name": "aes-256-gcm", "nonce": base64.StdEncoding.EncodeToString(nonce)}}
	if edit != nil {
		edit(m)
	}
	manifest, _ := json.MarshalIndent(m, "", "  ")
	if rawEdit != nil {
		manifest = []byte(rawEdit(string(manifest)))
	}
	iters := fixedIter
	if k, ok := m["kdf"].(map[string]any); ok {
		if n, ok := k["iterations"].(int); ok && n >= 1 && n <= 2_000_000 {
			iters = n
		}
	}
	if s, ok := m["kdf"].(map[string]any); ok {
		if str, ok := s["salt"].(string); ok {
			if d, err := base64.StdEncoding.DecodeString(str); err == nil && len(d) > 0 {
				salt = d
			}
		}
	}
	if c, ok := m["cipher"].(map[string]any); ok {
		if str, ok := c["nonce"].(string); ok {
			if d, err := base64.StdEncoding.DecodeString(str); err == nil && len(d) == 12 {
				nonce = d
			}
		}
	}
	key, _ := deriveKey(pass, salt, iters)
	aead, _ := newGCM(key)
	sealed := aead.Seal(nil, nonce, innerZip, manifest)
	if outer != nil {
		return outer(manifest, sealed)
	}
	b, _ := writeZip([]string{bundleManifestName, bundleCipherName}, func(n string) ([]byte, bool) {
		if n == bundleManifestName {
			return manifest, true
		}
		return sealed, true
	})
	return b
}

type bundleEntry struct {
	name string
	data []byte
}

// zipWith writes entries with a header tweak.
func zipWith(entries []bundleEntry, tweak func(h *zip.FileHeader, i int), after func(w *zip.Writer)) []byte {
	var buf bytes.Buffer
	w := zip.NewWriter(&buf)
	for i, e := range entries {
		h := &zip.FileHeader{Name: e.name, Method: zip.Store}
		if tweak != nil {
			tweak(h, i)
		}
		fw, err := w.CreateHeader(h)
		if err != nil {
			continue
		}
		fw.Write(e.data)
	}
	if after != nil {
		after(w)
	}
	w.Close()
	return buf.Bytes()
}

func summarize(c *bundleCase) {
	m, files, err := openBundle(c.Bundle, c.Pass)
	if err != nil {
		c.Err = err.Error()
		return
	}
	c.Label, c.Prof = m.Label, m.Profile
	c.Files = map[string]string{}
	for n, b := range files {
		sum := sha256.Sum256(b)
		c.Files[n] = hex.EncodeToString(sum[:])
	}
}

func TestCompatBundleWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("set ADAM_COMPAT_WRITE to record the cross-engine fixture")
	}
	r := rand.New(rand.NewSource(20260110))
	enc, done := gzOut(t, dir, "bundle.jsonl.gz")
	defer done()
	emit := func(kind string, b []byte, pass string) {
		c := bundleCase{Bundle: b, Pass: pass, Kind: kind}
		summarize(&c)
		enc.Encode(c)
	}
	const pass = "correct horse battery"

	// good bundles through the real export path, and raw damage to them
	for i := 0; i < 40; i++ {
		files := randFiles(r)
		prof := pick(r, []string{"samsung-s9", "pixel-8", "Google Pixel 9"})
		b, err := buildBundle(pick(r, goodLabels), prof, files, pass)
		if err != nil {
			t.Fatal(err)
		}
		emit("good", b, pass)
		emit("wrong-pass", b, "another passphrase")
		for k := 0; k < 5; k++ {
			m := append([]byte(nil), b...)
			switch r.Intn(6) {
			case 0:
				m[r.Intn(len(m))] ^= byte(1 << r.Intn(8))
			case 1:
				m = m[:r.Intn(len(m))]
			case 2:
				j := r.Intn(len(m))
				m = append(m[:j:j], m[j+1:]...)
			case 3:
				j := r.Intn(len(m))
				m = append(m[:j:j], append([]byte{byte(r.Intn(256))}, m[j:]...)...)
			case 4:
				m = append(m, pick(r, []string{"x", "PK\x05\x06", "\x00\x00"})...)
			case 5:
				m = append([]byte(pick(r, []string{"x", "MZ", "PK\x03\x04"})), m...)
			}
			emit("damaged", m, pass)
		}
	}

	// valid crypto, odd manifest
	good := randFiles(r)
	type edit struct {
		name string
		f    func(m map[string]any)
		raw  func(string) string
	}
	setKDF := func(k string, v any) func(m map[string]any) {
		return func(m map[string]any) { m["kdf"].(map[string]any)[k] = v }
	}
	edits := []edit{
		{"format2", func(m map[string]any) { m["format"] = 2 }, nil},
		{"format-str", func(m map[string]any) { m["format"] = "1" }, nil},
		{"format-float", nil, func(s string) string { return strings.Replace(s, `"format": 1`, `"format": 1.0`, 1) }},
		{"format-null", func(m map[string]any) { m["format"] = nil }, nil},
		{"label-bad", func(m map[string]any) { m["label"] = "a/b" }, nil},
		{"label-padded", func(m map[string]any) { m["label"] = " Laptop " }, nil},
		{"label-empty", func(m map[string]any) { m["label"] = "" }, nil},
		{"profile-case", func(m map[string]any) { m["profile"] = "PIXEL-8" }, nil},
		{"model-wrong", func(m map[string]any) { m["model"] = "Other" }, nil},
		{"release-wrong", func(m map[string]any) { m["release"] = "99" }, nil},
		{"release-long", func(m map[string]any) { m["release"] = "100" }, nil},
		{"created-bad", func(m map[string]any) { m["created"] = "yesterday" }, nil},
		{"created-frac", func(m map[string]any) { m["created"] = "2026-01-02T03:04:05.123456789+02:00" }, nil},
		{"created-lower", func(m map[string]any) { m["created"] = "2026-01-02t03:04:05z" }, nil},
		{"created-day", func(m map[string]any) { m["created"] = "2026-02-30T03:04:05Z" }, nil},
		{"created-leap", func(m map[string]any) { m["created"] = "2024-02-29T23:59:59Z" }, nil},
		{"created-sec60", func(m map[string]any) { m["created"] = "2026-01-02T03:04:60Z" }, nil},
		{"created-h24", func(m map[string]any) { m["created"] = "2026-01-02T24:00:00Z" }, nil},
		{"created-off", func(m map[string]any) { m["created"] = "2026-01-02T03:04:05-07:30" }, nil},
		{"created-offbad", func(m map[string]any) { m["created"] = "2026-01-02T03:04:05+25:00" }, nil},
		{"created-nozone", func(m map[string]any) { m["created"] = "2026-01-02T03:04:05" }, nil},
		{"unknown-field", func(m map[string]any) { m["extra"] = 1 }, nil},
		{"unknown-kdf-field", func(m map[string]any) { m["kdf"].(map[string]any)["extra"] = 1 }, nil},
		{"case-key", nil, func(s string) string { return strings.Replace(s, `"format"`, `"FORMAT"`, 1) }},
		{"dup-key", nil, func(s string) string { return strings.Replace(s, `"format": 1,`, `"format": 1, "format": 1,`, 1) }},
		{"dup-nested", nil, func(s string) string {
			return strings.Replace(s, `"name": "aes-256-gcm"`, `"name": "aes-256-gcm", "name": "aes-256-gcm"`, 1)
		}},
		{"trailing", nil, func(s string) string { return s + " {}" }},
		{"ws-trailing", nil, func(s string) string { return s + "\n\n" }},
		{"array", nil, func(s string) string { return "[" + s + "]" }},
		{"null", nil, func(s string) string { return "null" }},
		{"kdf-name", setKDF("name", "scrypt"), nil},
		{"iter-low", setKDF("iterations", 199_999), nil},
		{"iter-high", setKDF("iterations", 2_000_001), nil},
		{"iter-str", setKDF("iterations", "200000"), nil},
		{"iter-float", nil, func(s string) string { return strings.Replace(s, "200000", "200000.0", 1) }},
		{"salt-short", setKDF("salt", base64.StdEncoding.EncodeToString(make([]byte, 15))), nil},
		{"salt-nopad", setKDF("salt", "AAAAAAAAAAAAAAAAAAAAAA"), nil},
		{"salt-nl", nil, func(s string) string { return strings.Replace(s, `"salt": "`, `"salt": "\n`, 1) }},
		{"salt-bits", setKDF("salt", "AAAAAAAAAAAAAAAAAAAAAB=="), nil},
		{"cipher-name", func(m map[string]any) { m["cipher"].(map[string]any)["name"] = "aes-128-gcm" }, nil},
		{"nonce-short", func(m map[string]any) {
			m["cipher"].(map[string]any)["nonce"] = base64.StdEncoding.EncodeToString(make([]byte, 11))
		}, nil},
		{"files-empty", func(m map[string]any) { m["files"] = map[string]string{} }, nil},
		{"files-noid", func(m map[string]any) { delete(m["files"].(map[string]string), deviceIDFile) }, nil},
		{"files-extra-name", func(m map[string]any) { m["files"].(map[string]string)["evil"] = strings.Repeat("a", 64) }, nil},
		{"files-bad-hash", func(m map[string]any) { m["files"].(map[string]string)[deviceIDFile] = "zz" }, nil},
		{"files-upper-hash", func(m map[string]any) {
			h := m["files"].(map[string]string)
			h[deviceIDFile] = strings.ToUpper(h[deviceIDFile])
		}, nil},
		{"files-wrong-hash", func(m map[string]any) { m["files"].(map[string]string)[deviceIDFile] = strings.Repeat("0", 64) }, nil},
		{"files-null", func(m map[string]any) { m["files"] = nil }, nil},
		{"files-dropped-record", func(m map[string]any) {
			h := m["files"].(map[string]string)
			for _, n := range appleRecordNames {
				delete(h, n)
			}
		}, nil},
		{"missing-kdf", func(m map[string]any) { delete(m, "kdf") }, nil},
		{"none", nil, nil},
	}
	for _, e := range edits {
		for k := 0; k < 3; k++ {
			files := good
			if k > 0 {
				files = randFiles(r)
			}
			b := craftBundle(r, files, pass, e.f, e.raw, nil, nil)
			emit("manifest:"+e.name, b, pass)
		}
	}

	// zip structure, outer and inner, with valid crypto where the structure gets that far
	man := func() ([]byte, []byte) {
		var manifest, sealed []byte
		craftBundle(r, good, pass, nil, nil, func(m, s []byte) []byte { manifest, sealed = m, s; return nil }, nil)
		return manifest, sealed
	}
	manifest, sealed := man()
	outerCases := map[string][]byte{
		"outer-deflate-manifest": zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) {
			if i == 0 {
				h.Method = zip.Deflate
			}
		}, nil),
		"outer-order-swapped": zipWith([]bundleEntry{{bundleCipherName, sealed}, {bundleManifestName, manifest}}, nil, nil),
		"outer-extra-entry":   zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}, {"x.txt", []byte("x")}}, nil, nil),
		"outer-dup-name":      zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleManifestName, manifest}, {bundleCipherName, sealed}}, nil, nil),
		"outer-missing":       zipWith([]bundleEntry{{bundleManifestName, manifest}}, nil, nil),
		"outer-comment":       zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.Comment = "hi" }, nil),
		"outer-extra-field":   zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.Extra = []byte{0x55, 0x54, 0x01, 0x00, 0x01} }, nil),
		"outer-flags-enc":     zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.Flags |= 1 }, nil),
		"outer-flags-desc":    zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.Flags |= 8 }, nil),
		"outer-method99":      zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.Method = 99 }, nil),
		"outer-symlink":       zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.SetMode(os.ModeSymlink | 0o777) }, nil),
		"outer-dir-attr":      zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.SetMode(os.ModeDir | 0o755) }, nil),
		"outer-exec":          zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.SetMode(0o755) }, nil),
		"outer-setuid":        zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.SetMode(os.ModeSetuid | 0o755) }, nil),
		"outer-device":        zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.SetMode(os.ModeDevice | 0o600) }, nil),
		"outer-ntfs":          zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.CreatorVersion = 11 << 8; h.ExternalAttrs = 0x10 }, nil),
		"outer-fat-readonly":  zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.CreatorVersion = 0; h.ExternalAttrs = 0x01 }, nil),
		"outer-modified":      zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.Modified = h.Modified.AddDate(2026, 0, 0) }, nil),
		"outer-eocd-comment": func() []byte {
			b := zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, nil, func(w *zip.Writer) { w.SetComment("c") })
			return b
		}(),
		"outer-utf8-flag": zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, func(h *zip.FileHeader, i int) { h.NonUTF8 = false; h.Flags |= 0x800 }, nil),
	}
	for name, b := range outerCases {
		emit(name, b, pass)
		if len(b) > 40 {
			g := append([]byte(nil), b...)
			g[len(g)-1-r.Intn(20)] ^= 0x40
			emit(name+"-tailflip", g, pass)
		}
	}
	// header-level lies: sizes, crc, local header names, data offsets
	base := zipWith([]bundleEntry{{bundleManifestName, manifest}, {bundleCipherName, sealed}}, nil, nil)
	for i := 0; i < 150; i++ {
		b := append([]byte(nil), base...)
		eocd := len(b) - 22
		cdOff := int(uint32(b[eocd+16]) | uint32(b[eocd+17])<<8 | uint32(b[eocd+18])<<16 | uint32(b[eocd+19])<<24)
		switch r.Intn(7) {
		case 0: // flip a byte in the central directory
			j := cdOff + r.Intn(eocd-cdOff)
			b[j] ^= byte(1 << r.Intn(8))
		case 1: // flip a byte in a local header
			j := r.Intn(30)
			b[j] ^= byte(1 << r.Intn(8))
		case 2: // change the directory offset
			b[eocd+16] += byte(1 + r.Intn(5))
		case 3: // claim a different record count
			b[eocd+10] = byte(r.Intn(4))
			b[eocd+8] = b[eocd+10]
		case 4: // flip a byte in the data
			b[30+len(bundleManifestName)+r.Intn(len(manifest))] ^= 0x20
		case 5: // change a size in the central directory
			b[cdOff+24] += byte(1 + r.Intn(3))
		case 6: // change the crc
			b[cdOff+16] ^= 0xff
		}
		emit("header-flip", b, pass)
	}
	// inner zip variants with valid crypto
	innerVariants := map[string]func([]bundleEntry) []byte{
		"inner-deflate": func(e []bundleEntry) []byte {
			return zipWith(e, func(h *zip.FileHeader, i int) { h.Method = zip.Deflate }, nil)
		},
		"inner-extra":    func(e []bundleEntry) []byte { return zipWith(append(e, bundleEntry{"evil", []byte("x")}), nil, nil) },
		"inner-dir":      func(e []bundleEntry) []byte { return zipWith(append(e, bundleEntry{"dir/", nil}), nil, nil) },
		"inner-traverse": func(e []bundleEntry) []byte { return zipWith([]bundleEntry{{"../device-id", e[0].data}}, nil, nil) },
		"inner-comment": func(e []bundleEntry) []byte {
			return zipWith(e, func(h *zip.FileHeader, i int) { h.Comment = "c" }, nil)
		},
		"inner-symlink": func(e []bundleEntry) []byte {
			return zipWith(e, func(h *zip.FileHeader, i int) { h.SetMode(os.ModeSymlink | 0o777) }, nil)
		},
		"inner-big": func(e []bundleEntry) []byte {
			return zipWith([]bundleEntry{{deviceIDFile, bytes.Repeat([]byte("a"), 70<<10)}}, func(h *zip.FileHeader, i int) { h.Method = zip.Deflate }, nil)
		},
		"inner-noid":    func(e []bundleEntry) []byte { return zipWith(e[1:], nil, nil) },
		"inner-empty":   func(e []bundleEntry) []byte { return zipWith(nil, nil, nil) },
		"inner-garbage": func(e []bundleEntry) []byte { return []byte("not a zip at all, but long enough to be looked at") },
	}
	for name, f := range innerVariants {
		for k := 0; k < 3; k++ {
			files := good
			if k > 0 {
				files = randFiles(r)
			}
			emit(name, craftBundle(r, files, pass, nil, nil, nil, f), pass)
		}
	}
	// a zip bomb: tiny compressed, large expanded
	bomb := zipWith([]bundleEntry{{deviceIDFile, bytes.Repeat([]byte("a"), 60<<10)}}, func(h *zip.FileHeader, i int) { h.Method = zip.Deflate }, nil)
	emit("inner-ratio", craftBundle(r, good, pass, nil, nil, nil, func([]bundleEntry) []byte { return bomb }), pass)
	_ = filepath.Join
	_ = gzip.BestSpeed
	_ = io.EOF
}

// TestRustBundlesOpen opens bundles the Rust engine wrote (engine-rs/testdata/compat/drm/rust-bundles.json, written by
// its test with ADAM_WRITE_RUST_BUNDLES=1): they must open here and hold the files the Rust test says they hold.
func TestRustBundlesOpen(t *testing.T) {
	b, err := os.ReadFile("../../../engine-rs/testdata/compat/drm/rust-bundles.json")
	if err != nil {
		t.Skip("no Rust bundles recorded")
	}
	var cases []struct {
		Bundle []byte            `json:"bundle"`
		Pass   string            `json:"pass"`
		Label  string            `json:"label"`
		Files  map[string][]byte `json:"files"`
	}
	if err := json.Unmarshal(b, &cases); err != nil {
		t.Fatal(err)
	}
	if len(cases) == 0 {
		t.Fatal("empty fixture")
	}
	for i, c := range cases {
		m, files, err := openBundle(c.Bundle, c.Pass)
		if err != nil {
			t.Fatalf("case %d: %v", i, err)
		}
		if m.Label != c.Label || len(files) != len(c.Files) {
			t.Fatalf("case %d: label %q files %d", i, m.Label, len(files))
		}
		for n, want := range c.Files {
			if !bytes.Equal(files[n], want) {
				t.Fatalf("case %d: file %s differs", i, n)
			}
		}
	}
}
