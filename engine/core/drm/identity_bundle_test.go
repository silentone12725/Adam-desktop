package drm

import (
	"archive/zip"
	"bytes"
	"crypto/sha256"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"os"
	"strings"
	"testing"
	"time"
)

const testPass = "correct horse battery"

type zentry struct {
	name    string
	data    []byte
	method  uint16
	mode    os.FileMode
	extra   []byte
	comment string
	flags   uint16
}

func buildZip(t *testing.T, comment string, entries ...zentry) []byte {
	t.Helper()
	var buf bytes.Buffer
	w := zip.NewWriter(&buf)
	if comment != "" {
		if err := w.SetComment(comment); err != nil {
			t.Fatal(err)
		}
	}
	for _, e := range entries {
		h := &zip.FileHeader{Name: e.name, Method: e.method, Extra: e.extra, Comment: e.comment, Flags: e.flags}
		if e.mode != 0 {
			h.SetMode(e.mode)
		}
		fw, err := w.CreateHeader(h)
		if err != nil {
			t.Fatal(err)
		}
		if strings.HasSuffix(e.name, "/") || e.mode.IsDir() {
			continue // the writer refuses data for a directory entry; the entry itself is what a test needs
		}
		if _, err := fw.Write(e.data); err != nil {
			t.Fatal(err)
		}
	}
	if err := w.Close(); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

// bundleFixture is a valid export plus its parts, so a test can rebuild it with one thing wrong.
type bundleFixture struct {
	data     []byte
	manifest []byte
	sealed   []byte
	files    identityFiles
}

func exportFixture(t testing.TB) bundleFixture {
	t.Helper()
	t.Setenv(deviceProfileEnv, "")
	base := newIdentityDir(t)
	putIdentity(t, base, "0123456789abcdef", "pixel-8", true)
	s := NewIdentityStore(base)
	data, err := s.ExportActive("Work laptop", testPass)
	if err != nil {
		t.Fatal(err)
	}
	parts, err := readStrictZip(data, map[string]int64{bundleManifestName: maxManifestBytes, bundleCipherName: maxCipherBytes}, []string{bundleManifestName, bundleCipherName})
	if err != nil {
		t.Fatal(err)
	}
	files, _ := s.snapshotActive()
	return bundleFixture{data: data, manifest: parts[bundleManifestName], sealed: parts[bundleCipherName], files: files}
}

func (f bundleFixture) rebuild(t *testing.T, comment string, tweak func(entries []zentry) []zentry) []byte {
	t.Helper()
	entries := []zentry{
		{name: bundleManifestName, data: f.manifest, method: zip.Deflate},
		{name: bundleCipherName, data: f.sealed, method: zip.Store},
	}
	if tweak != nil {
		entries = tweak(entries)
	}
	return buildZip(t, comment, entries...)
}

func TestBundleRoundTripLeavesTheActiveIdentityAlone(t *testing.T) {
	fx := exportFixture(t)
	other := NewIdentityStore(newIdentityDir(t))
	info, err := other.Import(fx.data, testPass)
	if err != nil {
		t.Fatal(err)
	}
	if info.Label != "Work laptop" || info.Profile != "pixel-8" || info.Model != "Google Pixel 8" {
		t.Fatalf("imported: %+v", info)
	}
	_, files, err := other.loadSaved(info.ID)
	if err != nil {
		t.Fatal(err)
	}
	if len(files) != len(fx.files) {
		t.Fatalf("file count %d, want %d", len(files), len(fx.files))
	}
	for n, b := range fx.files {
		if !bytes.Equal(files[n], b) {
			t.Errorf("%s differs after the round trip", n)
		}
	}
	if exists(other.base, "device-id") || exists(other.base, "adi.pb") {
		t.Fatal("an import must only add a saved identity, never write the active one")
	}
	// Importing the same file again is refused as a duplicate, not stored twice.
	if _, err := other.Import(fx.data, testPass); !errors.Is(err, ErrIdentityDuplicate) {
		t.Fatalf("second import: %v", err)
	}
}

func TestBundleExportOfASavedIdentityAndAnIdentityWithoutRecords(t *testing.T) {
	t.Setenv(deviceProfileEnv, "")
	base := newIdentityDir(t)
	putIdentity(t, base, "aaaaaaaaaaaaaaaa", "nothing-2", false)
	s := NewIdentityStore(base)
	saved, err := s.Save("Never signed in")
	if err != nil {
		t.Fatal(err)
	}
	data, err := s.ExportSaved(saved.ID, testPass)
	if err != nil {
		t.Fatal(err)
	}
	other := NewIdentityStore(newIdentityDir(t))
	info, err := other.Import(data, testPass)
	if err != nil || info.Label != "Never signed in" || info.Profile != "nothing-2" {
		t.Fatalf("%+v %v", info, err)
	}
	if _, err := s.ExportSaved("0000000000000000", testPass); !errors.Is(err, ErrIdentityNotFound) {
		t.Fatalf("exporting a missing identity: %v", err)
	}
}

func TestBundleImportRenamesATakenLabel(t *testing.T) {
	fx := exportFixture(t)
	other := NewIdentityStore(newIdentityDir(t))
	putIdentity(t, other.base, "bbbbbbbbbbbbbbbb", "pixel-8", false)
	if _, err := other.Save("Work laptop"); err != nil {
		t.Fatal(err)
	}
	info, err := other.Import(fx.data, testPass)
	if err != nil || info.Label != "Work laptop (2)" {
		t.Fatalf("taken label: %+v %v", info, err)
	}
}

func TestBundlePassphraseRules(t *testing.T) {
	t.Setenv(deviceProfileEnv, "")
	s := NewIdentityStore(newIdentityDir(t))
	for _, bad := range []string{"", "short", "123456789", strings.Repeat("x", maxPassphraseBytes+1)} {
		if _, err := s.ExportActive("Label", bad); !errors.Is(err, ErrPassphrase) {
			t.Errorf("passphrase %q accepted: %v", bad, err)
		}
	}
	if _, err := s.ExportActive("bad/label", testPass); !errors.Is(err, ErrIdentityLabel) {
		t.Fatalf("a bad label must be refused before anything is written: %v", err)
	}
}

// Every way a file can be wrong gives the same answer, so a probe learns nothing from the wording.
func TestBundleAllFailuresLookTheSame(t *testing.T) {
	fx := exportFixture(t)
	other := NewIdentityStore(newIdentityDir(t))
	tamperedCipher := append([]byte(nil), fx.sealed...)
	tamperedCipher[len(tamperedCipher)/2] ^= 1
	tamperedManifest := bytes.Replace(fx.manifest, []byte("Work laptop"), []byte("Work laptoq"), 1)
	cases := map[string][]byte{
		"wrong passphrase": fx.data,
		"tampered cipher":  fx.rebuild(t, "", func(e []zentry) []zentry { e[1].data = tamperedCipher; return e }),
		"tampered label":   fx.rebuild(t, "", func(e []zentry) []zentry { e[0].data = tamperedManifest; return e }),
		"not a zip":        []byte("hello"),
		"empty":            nil,
	}
	var msgs []string
	for name, data := range cases {
		pass := testPass
		if name == "wrong passphrase" {
			pass = "another passphrase!"
		}
		_, err := other.Import(data, pass)
		if !errors.Is(err, ErrBundleInvalid) {
			t.Errorf("%s: got %v", name, err)
			continue
		}
		msgs = append(msgs, err.Error())
	}
	for _, m := range msgs[1:] {
		if m != msgs[0] {
			t.Fatalf("failure messages differ: %q vs %q", m, msgs[0])
		}
	}
}

func TestBundleThrottlesRepeatedFailures(t *testing.T) {
	fx := exportFixture(t)
	other := NewIdentityStore(newIdentityDir(t))
	for i := 0; i < 5; i++ {
		if _, err := other.Import(fx.data, "wrong passphrase!"); !errors.Is(err, ErrBundleInvalid) {
			t.Fatalf("attempt %d: %v", i, err)
		}
	}
	if _, err := other.Import(fx.data, testPass); !errors.Is(err, ErrThrottled) {
		t.Fatalf("the sixth attempt must be throttled even with the right passphrase, got %v", err)
	}
	// A minute later the failures have aged out.
	other.mu.Lock()
	for i := range other.failures {
		other.failures[i] = time.Now().Add(-2 * time.Minute)
	}
	other.mu.Unlock()
	if _, err := other.Import(fx.data, testPass); err != nil {
		t.Fatalf("after the window: %v", err)
	}
}

// patch writes b at the first central-directory entry's field (offset into that header).
func patchCD(t *testing.T, data []byte, nth, field int, b []byte) []byte {
	t.Helper()
	out := append([]byte(nil), data...)
	at := -1
	for i, found := 0, 0; i+4 <= len(out); i++ {
		if bytes.Equal(out[i:i+4], []byte("PK\x01\x02")) {
			if found == nth {
				at = i
				break
			}
			found++
		}
	}
	if at < 0 {
		t.Fatal("no central directory entry")
	}
	copy(out[at+field:], b)
	return out
}

func u32(v uint32) []byte { b := make([]byte, 4); binary.LittleEndian.PutUint32(b, v); return b }
func u16(v uint16) []byte { b := make([]byte, 2); binary.LittleEndian.PutUint16(b, v); return b }

func TestBundleRejectsHostileZips(t *testing.T) {
	fx := exportFixture(t)
	rename := func(i int, name string) func([]zentry) []zentry {
		return func(e []zentry) []zentry { e[i].name = name; return e }
	}
	cases := map[string][]byte{
		// Container.
		"data in front":    append([]byte("junk"), fx.data...),
		"data behind":      append(append([]byte(nil), fx.data...), 'x'),
		"truncated":        fx.data[:len(fx.data)-10],
		"half":             fx.data[:len(fx.data)/2],
		"just a signature": []byte("PK\x03\x04"),
		"archive comment":  fx.rebuild(t, "hello", nil),
		"zip64 locator":    append(append(append([]byte(nil), fx.data[:len(fx.data)-22]...), append([]byte("PK\x06\x07"), make([]byte, 16)...)...), fx.data[len(fx.data)-22:]...),
		"too large":        append(append([]byte(nil), fx.data...), make([]byte, MaxBundleBytes)...),
		// Names.
		"zip slip":     fx.rebuild(t, "", rename(1, "../identity.enc")),
		"absolute":     fx.rebuild(t, "", rename(1, "/identity.enc")),
		"nested path":  fx.rebuild(t, "", rename(1, "sub/identity.enc")),
		"backslash":    fx.rebuild(t, "", rename(1, `..\identity.enc`)),
		"directory":    fx.rebuild(t, "", rename(1, "identity.enc/")),
		"wrong case":   fx.rebuild(t, "", rename(0, "Manifest.json")),
		"trailing dot": fx.rebuild(t, "", rename(0, "manifest.json.")),
		"NUL in name":  fx.rebuild(t, "", rename(0, "manifest.json\x00x")),
		"unknown name": fx.rebuild(t, "", rename(1, "identity.bin")),
		"drive letter": fx.rebuild(t, "", rename(1, "C:identity.enc")),
		// Entries.
		"extra entry": fx.rebuild(t, "", func(e []zentry) []zentry {
			return append(e, zentry{name: "extra.txt", data: []byte("x"), method: zip.Deflate})
		}),
		"missing cipher":     fx.rebuild(t, "", func(e []zentry) []zentry { return e[:1] }),
		"missing manifest":   fx.rebuild(t, "", func(e []zentry) []zentry { return e[1:] }),
		"duplicate":          fx.rebuild(t, "", func(e []zentry) []zentry { return append(e, e[0]) }),
		"duplicate only":     fx.rebuild(t, "", func(e []zentry) []zentry { return []zentry{e[0], e[0]} }),
		"symlink":            fx.rebuild(t, "", func(e []zentry) []zentry { e[1].mode = os.ModeSymlink | 0o777; return e }),
		"directory mode":     fx.rebuild(t, "", func(e []zentry) []zentry { e[0].mode = os.ModeDir | 0o755; e[0].data = nil; return e }),
		"extra field":        fx.rebuild(t, "", func(e []zentry) []zentry { e[0].extra = []byte{0xff, 0xff, 0, 0}; return e }),
		"entry comment":      fx.rebuild(t, "", func(e []zentry) []zentry { e[0].comment = "hi"; return e }),
		"encrypted flag":     patchCD(t, fx.data, 0, 8, u16(1)),
		"unsupported method": patchCD(t, fx.data, 0, 10, u16(12)),
		// Sizes.
		"lying small size":  patchCD(t, fx.data, 0, 24, u32(1)),
		"lying large size":  patchCD(t, fx.data, 0, 24, u32(maxManifestBytes-1)),
		"lying huge size":   patchCD(t, fx.data, 1, 24, u32(0x7fffffff)),
		"zip bomb":          fx.rebuild(t, "", func(e []zentry) []zentry { e[0].data = bytes.Repeat([]byte("a"), 8<<20); return e }),
		"oversize manifest": fx.rebuild(t, "", func(e []zentry) []zentry { e[0].data = bytes.Repeat([]byte("a"), maxManifestBytes+1); return e }),
		"oversize cipher":   fx.rebuild(t, "", func(e []zentry) []zentry { e[1].data = make([]byte, maxCipherBytes+1); return e }),
		"compressed ratio": fx.rebuild(t, "", func(e []zentry) []zentry {
			e[0].data = bytes.Repeat([]byte{'a'}, maxManifestBytes)
			e[0].method = zip.Deflate
			return e
		}),
	}
	other := NewIdentityStore(newIdentityDir(t))
	for name, data := range cases {
		other.mu.Lock()
		other.failures = nil // each case is judged on its own, not by the throttle
		other.mu.Unlock()
		if _, err := other.Import(data, testPass); !errors.Is(err, ErrBundleInvalid) {
			t.Errorf("%s: accepted or wrong error: %v", name, err)
		}
	}
	if list := other.List(); len(list) != 0 {
		t.Fatalf("a rejected bundle left saved identities behind: %+v", list)
	}
	root := other.dir
	if entries, err := os.ReadDir(root); err == nil && len(entries) != 0 {
		t.Fatalf("a rejected bundle left files behind: %v", entries)
	}
}

// craft builds a bundle whose inner zip and manifest are chosen by the test, correctly sealed, so the checks after
// decryption are exercised.
func craft(t *testing.T, mutate func(m *bundleManifest), inner []zentry) []byte {
	t.Helper()
	files := map[string][]byte{}
	for _, e := range inner {
		files[e.name] = e.data
	}
	hashes := map[string]string{}
	for n, b := range files {
		sum := sha256.Sum256(b)
		hashes[n] = hex.EncodeToString(sum[:])
	}
	salt := bytes.Repeat([]byte{1}, saltBytes)
	nonce := bytes.Repeat([]byte{2}, nonceBytes)
	m := bundleManifest{
		Format: 1, Label: "Crafted", Profile: "pixel-8", Model: "Google Pixel 8", Release: "14",
		Created: time.Now().UTC().Format(time.RFC3339), Files: hashes,
		KDF:    bundleKDF{Name: "pbkdf2-sha256", Iterations: minKDFIterations, Salt: base64.StdEncoding.EncodeToString(salt)},
		Cipher: bundleCipher{Name: "aes-256-gcm", Nonce: base64.StdEncoding.EncodeToString(nonce)},
	}
	if mutate != nil {
		mutate(&m)
	}
	manifest, err := json.MarshalIndent(m, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	return sealCrafted(t, manifest, buildZip(t, "", inner...), m.KDF.Iterations, salt, nonce)
}

func sealCrafted(t *testing.T, manifest, innerZip []byte, iterations int, salt, nonce []byte) []byte {
	t.Helper()
	key, err := deriveKey(testPass, salt, iterations)
	if err != nil {
		t.Fatal(err)
	}
	aead, err := newGCM(key)
	if err != nil {
		t.Fatal(err)
	}
	sealed := aead.Seal(nil, nonce, innerZip, manifest)
	return buildZip(t, "", zentry{name: bundleManifestName, data: manifest, method: zip.Deflate}, zentry{name: bundleCipherName, data: sealed, method: zip.Store})
}

func goodInner() []zentry {
	return []zentry{
		{name: "device-id", data: []byte("0123456789abcdef\n"), method: zip.Deflate},
		{name: "adi.pb", data: []byte("adi"), method: zip.Deflate},
	}
}

func TestBundleCraftedButValidIsAccepted(t *testing.T) {
	other := NewIdentityStore(newIdentityDir(t))
	info, err := other.Import(craft(t, nil, goodInner()), testPass)
	if err != nil || info.Label != "Crafted" {
		t.Fatalf("the crafting helper must produce an acceptable bundle: %+v %v", info, err)
	}
}

func TestBundleRejectsBadInnerContent(t *testing.T) {
	big := bytes.Repeat([]byte{'a'}, maxIdentityFile+1)
	cases := map[string][]byte{
		"unknown inner file":   craft(t, nil, append(goodInner(), zentry{name: "evil.sh", data: []byte("x"), method: zip.Deflate})),
		"inner path traversal": craft(t, nil, append(goodInner(), zentry{name: "../adi.pb.bak", data: []byte("x"), method: zip.Deflate})),
		"inner subfolder":      craft(t, nil, []zentry{{name: "sub/device-id", data: []byte("0123456789abcdef"), method: zip.Deflate}}),
		"missing android id":   craft(t, nil, []zentry{{name: "adi.pb", data: []byte("x"), method: zip.Deflate}}),
		"bad android id":       craft(t, nil, []zentry{{name: "device-id", data: []byte("not-hex-not-hex!"), method: zip.Deflate}}),
		"android id too long":  craft(t, nil, []zentry{{name: "device-id", data: []byte("0123456789abcdef0123"), method: zip.Deflate}}),
		"oversize inner file":  craft(t, nil, []zentry{{name: "device-id", data: []byte("0123456789abcdef"), method: zip.Deflate}, {name: "adi.pb", data: big, method: zip.Deflate}}),
		"inner symlink":        craft(t, nil, []zentry{{name: "device-id", data: []byte("0123456789abcdef"), method: zip.Deflate, mode: os.ModeSymlink | 0o777}}),
		"inner duplicate":      craft(t, nil, []zentry{{name: "device-id", data: []byte("0123456789abcdef"), method: zip.Deflate}, {name: "device-id", data: []byte("fedcba9876543210"), method: zip.Deflate}}),
		"inner extra field":    craft(t, nil, []zentry{{name: "device-id", data: []byte("0123456789abcdef"), method: zip.Deflate, extra: []byte{1, 2, 0, 0}}}),
		"hash mismatch": craft(t, func(m *bundleManifest) {
			m.Files["adi.pb"] = strings.Repeat("0", 64)
		}, goodInner()),
		"hash for a file that is not there": craft(t, func(m *bundleManifest) {
			m.Files["fsi.pdat"] = strings.Repeat("1", 64)
		}, goodInner()),
		"a file the manifest does not list": craft(t, func(m *bundleManifest) {
			delete(m.Files, "adi.pb")
		}, goodInner()),
		"inner is not a zip": sealCrafted(t, mustManifest(t, nil), []byte("not a zip at all"), minKDFIterations, bytes.Repeat([]byte{1}, saltBytes), bytes.Repeat([]byte{2}, nonceBytes)),
	}
	other := NewIdentityStore(newIdentityDir(t))
	for name, data := range cases {
		other.mu.Lock()
		other.failures = nil
		other.mu.Unlock()
		if _, err := other.Import(data, testPass); !errors.Is(err, ErrBundleInvalid) {
			t.Errorf("%s: %v", name, err)
		}
	}
	if len(other.List()) != 0 {
		t.Fatal("a rejected bundle must leave nothing saved")
	}
}

func mustManifest(t *testing.T, mutate func(m *bundleManifest)) []byte {
	t.Helper()
	m := bundleManifest{
		Format: 1, Label: "Crafted", Profile: "pixel-8", Model: "Google Pixel 8", Release: "14",
		Created: time.Now().UTC().Format(time.RFC3339), Files: map[string]string{"device-id": strings.Repeat("a", 64)},
		KDF:    bundleKDF{Name: "pbkdf2-sha256", Iterations: minKDFIterations, Salt: base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{1}, saltBytes))},
		Cipher: bundleCipher{Name: "aes-256-gcm", Nonce: base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{2}, nonceBytes))},
	}
	if mutate != nil {
		mutate(&m)
	}
	b, err := json.MarshalIndent(m, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func TestManifestStrictness(t *testing.T) {
	if _, _, _, err := parseManifest(mustManifest(t, nil)); err != nil {
		t.Fatalf("the baseline manifest must parse: %v", err)
	}
	cases := map[string]func(m *bundleManifest){
		"format 2":             func(m *bundleManifest) { m.Format = 2 },
		"format 0":             func(m *bundleManifest) { m.Format = 0 },
		"label RLO":            func(m *bundleManifest) { m.Label = "a\u202eb" },
		"label html":           func(m *bundleManifest) { m.Label = "<img src=x onerror=1>" },
		"label empty":          func(m *bundleManifest) { m.Label = "" },
		"profile with a slash": func(m *bundleManifest) { m.Profile = "evil/model"; m.Model = "evil/model"; m.Release = "10" },
		"profile with html":    func(m *bundleManifest) { m.Profile = "<b>x</b>"; m.Model = "<b>x</b>"; m.Release = "10" },
		"profile too long":     func(m *bundleManifest) { m.Profile = strings.Repeat("a", 41); m.Model = m.Profile; m.Release = "10" },
		"model mismatch":       func(m *bundleManifest) { m.Model = "Samsung S9" },
		"release mismatch":     func(m *bundleManifest) { m.Release = "9" },
		"slash in release":     func(m *bundleManifest) { m.Profile = "samsung-s9"; m.Model = "Samsung S9"; m.Release = "1/0" },
		"bad time":             func(m *bundleManifest) { m.Created = "yesterday" },
		"iterations 1":         func(m *bundleManifest) { m.KDF.Iterations = 1 },
		"iterations too low":   func(m *bundleManifest) { m.KDF.Iterations = minKDFIterations - 1 },
		"iterations too high":  func(m *bundleManifest) { m.KDF.Iterations = maxKDFIterations + 1 },
		"iterations huge":      func(m *bundleManifest) { m.KDF.Iterations = 1 << 30 },
		"negative iterations":  func(m *bundleManifest) { m.KDF.Iterations = -5 },
		"other kdf":            func(m *bundleManifest) { m.KDF.Name = "md5" },
		"other cipher":         func(m *bundleManifest) { m.Cipher.Name = "rc4" },
		"short salt":           func(m *bundleManifest) { m.KDF.Salt = base64.StdEncoding.EncodeToString([]byte("abc")) },
		"bad base64 salt":      func(m *bundleManifest) { m.KDF.Salt = "!!!" },
		"short nonce":          func(m *bundleManifest) { m.Cipher.Nonce = base64.StdEncoding.EncodeToString([]byte("abc")) },
		"no files":             func(m *bundleManifest) { m.Files = map[string]string{} },
		"no android id":        func(m *bundleManifest) { m.Files = map[string]string{"adi.pb": strings.Repeat("a", 64)} },
		"file traversal":       func(m *bundleManifest) { m.Files["../etc/passwd"] = strings.Repeat("a", 64) },
		"bad hash":             func(m *bundleManifest) { m.Files["device-id"] = "xyz" },
		"upper hash":           func(m *bundleManifest) { m.Files["device-id"] = strings.Repeat("A", 64) },
	}
	for name, mutate := range cases {
		if _, _, _, err := parseManifest(mustManifest(t, mutate)); !errors.Is(err, ErrBundleInvalid) {
			t.Errorf("%s accepted: %v", name, err)
		}
	}
	raw := string(mustManifest(t, nil))
	raws := map[string]string{
		"duplicate key":        strings.Replace(raw, `"format": 1,`, `"format": 1, "format": 1,`, 1),
		"duplicate nested key": strings.Replace(raw, `"name": "pbkdf2-sha256",`, `"name": "pbkdf2-sha256", "name": "pbkdf2-sha256",`, 1),
		"unknown field":        strings.Replace(raw, `"format": 1,`, `"format": 1, "admin": true,`, 1),
		"trailing data":        raw + " {}",
		"trailing garbage":     raw + "x",
		"array":                "[" + raw + "]",
		"not json":             "hello",
		"empty":                "",
		"too big":              raw + strings.Repeat(" ", maxManifestBytes),
	}
	for name, s := range raws {
		if _, _, _, err := parseManifest([]byte(s)); !errors.Is(err, ErrBundleInvalid) {
			t.Errorf("%s accepted: %v", name, err)
		}
	}
}

func TestBundleExportIsAParsableZipWithAReadableManifest(t *testing.T) {
	fx := exportFixture(t)
	r, err := zip.NewReader(bytes.NewReader(fx.data), int64(len(fx.data)))
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, f := range r.File {
		names = append(names, f.Name)
	}
	if strings.Join(names, ",") != "manifest.json,identity.enc" {
		t.Fatalf("entries: %v", names)
	}
	var m bundleManifest
	if err := json.Unmarshal(fx.manifest, &m); err != nil {
		t.Fatal(err)
	}
	if m.Format != 1 || m.Label != "Work laptop" || m.Model != "Google Pixel 8" || m.KDF.Iterations != kdfIterations {
		t.Fatalf("manifest: %+v", m)
	}
	// Nothing secret is readable without the passphrase.
	for _, secret := range [][]byte{[]byte("0123456789abcdef"), []byte("adi-0123456789abcdef"), []byte("ic-0123456789abcdef")} {
		if bytes.Contains(fx.data, secret) {
			t.Fatalf("the export contains %q in the clear", secret)
		}
	}
	// A file exported twice differs: the salt and nonce are fresh each time.
	again, _ := NewIdentityStore(newIdentityDir(t)).ExportActive("x", testPass)
	if bytes.Equal(again, fx.data) {
		t.Fatal("two exports must not be identical")
	}
}

func FuzzOpenBundle(f *testing.F) {
	fx := exportFixture(f)
	f.Add(fx.data)
	f.Add(fx.data[:len(fx.data)/2])
	f.Add([]byte("PK\x03\x04"))
	f.Add([]byte("not a zip"))
	f.Add([]byte{})
	f.Fuzz(func(t *testing.T, data []byte) {
		if len(data) > MaxBundleBytes+10 {
			return
		}
		m, files, err := openBundle(data, testPass)
		if err != nil {
			if !errors.Is(err, ErrBundleInvalid) {
				t.Fatalf("unexpected error type: %v", err)
			}
			return
		}
		// Anything accepted must satisfy every invariant the importer promises.
		if _, err := ValidateIdentityLabel(m.Label); err != nil {
			t.Fatalf("accepted a bad label %q", m.Label)
		}
		for n, b := range files {
			if !isIdentityFileName(n) || len(b) > maxIdentityFile {
				t.Fatalf("accepted file %q (%d bytes)", n, len(b))
			}
		}
		if !androidIDRe.MatchString(strings.TrimSpace(string(files[deviceIDFile]))) {
			t.Fatal("accepted a bad Android ID")
		}
	})
}

// A direct test of the zip reader, so each of its limits is exercised on its own rather than hidden behind the
// authentication that follows it.
func TestStrictZipLimitsOnTheirOwn(t *testing.T) {
	limits := map[string]int64{"a": 1 << 20}
	ok := buildZip(t, "", zentry{name: "a", data: []byte("hello"), method: zip.Deflate})
	if got, err := readStrictZip(ok, limits, []string{"a"}); err != nil || string(got["a"]) != "hello" {
		t.Fatalf("baseline: %v", err)
	}
	// An entry that expands more than maxZipRatio-fold is a bomb even when it is within its size limit.
	bomb := buildZip(t, "", zentry{name: "a", data: make([]byte, 200<<10), method: zip.Deflate})
	if _, err := readStrictZip(bomb, limits, []string{"a"}); !errors.Is(err, ErrBundleInvalid) {
		t.Fatalf("a highly compressible entry must be refused by ratio: %v", err)
	}
	// A header that claims a different size than the data has.
	for _, claim := range []uint32{1, 4, 6, 1000} {
		if _, err := readStrictZip(patchCD(t, ok, 0, 24, u32(claim)), limits, []string{"a"}); !errors.Is(err, ErrBundleInvalid) {
			t.Fatalf("a header claiming %d bytes for 5 must be refused: %v", claim, err)
		}
	}
	// Entries listed out of order or overlapping are refused.
	two := buildZip(t, "", zentry{name: "a", data: []byte("aaaa"), method: zip.Store}, zentry{name: "b", data: []byte("bbbb"), method: zip.Store})
	both := map[string]int64{"a": 100, "b": 100}
	if _, err := readStrictZip(two, both, []string{"a", "b"}); err != nil {
		t.Fatalf("two plain entries: %v", err)
	}
	overlap := patchCD(t, two, 1, 42, u32(0)) // the second entry's local header offset now points at the first
	if _, err := readStrictZip(overlap, both, []string{"a", "b"}); !errors.Is(err, ErrBundleInvalid) {
		t.Fatalf("overlapping entries must be refused: %v", err)
	}
	// The end-of-archive record must carry no comment, even before the standard reader is asked.
	withComment := buildZip(t, "x", zentry{name: "a", data: []byte("hello"), method: zip.Deflate})
	if _, err := readStrictZip(withComment, limits, []string{"a"}); !errors.Is(err, ErrBundleInvalid) {
		t.Fatalf("an archive comment must be refused: %v", err)
	}
	commentField := append([]byte(nil), ok...)
	binary.LittleEndian.PutUint16(commentField[len(commentField)-2:], 3) // claims a comment that is not there
	if _, err := readStrictZip(commentField, limits, []string{"a"}); !errors.Is(err, ErrBundleInvalid) {
		t.Fatalf("a comment-length field must be refused: %v", err)
	}
}
