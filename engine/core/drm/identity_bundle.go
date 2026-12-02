package drm

// Export and import of an identity as a .zip: a plain manifest.json (so anyone can see what the file is) and
// identity.enc, an AES-256-GCM encrypted inner zip of the identity files. The key comes from a passphrase through
// PBKDF2-SHA256; the exact manifest bytes are the authenticated data, so editing the manifest breaks decryption.
//
// Import treats the file as hostile: it is size-checked, parsed only by archive/zip, held to exactly the expected
// entries, bounded in every dimension, and authenticated before anything is unpacked. Nothing in the zip chooses a
// path, a name or a permission.

import (
	"archive/zip"
	"bytes"
	"crypto/aes"
	"crypto/cipher"
	"crypto/pbkdf2"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"regexp"
	"strings"
	"time"
	"unicode/utf8"
)

const (
	bundleManifestName = "manifest.json"
	bundleCipherName   = "identity.enc"

	// MaxBundleBytes bounds a file offered to Import. A real bundle is about a kilobyte.
	MaxBundleBytes   = 256 << 10
	maxManifestBytes = 16 << 10
	maxCipherBytes   = 192 << 10

	// MinPassphraseRunes is the shortest accepted export passphrase.
	MinPassphraseRunes = 10
	maxPassphraseBytes = 256

	kdfIterations    = 600_000
	minKDFIterations = 200_000
	maxKDFIterations = 2_000_000
	saltBytes        = 16
	nonceBytes       = 12
	// maxZipRatio rejects a zip whose entries expand beyond any real identity file.
	maxZipRatio = 200
)

// ErrBundleInvalid is the single answer to a bad bundle: damaged, tampered with, wrong passphrase or a malformed
// zip all look the same from outside, so the error says nothing an attacker can use.
var ErrBundleInvalid = errors.New("this file is not a valid identity export, or the passphrase is wrong")

// ErrPassphrase is returned by Export for a passphrase that is too short or too long.
var ErrPassphrase = fmt.Errorf("the passphrase must have at least %d characters", MinPassphraseRunes)

type bundleManifest struct {
	Format  int               `json:"format"`
	Label   string            `json:"label"`
	Profile string            `json:"profile"`
	Model   string            `json:"model"`
	Release string            `json:"release"`
	Created string            `json:"created"`
	Files   map[string]string `json:"files"`
	KDF     bundleKDF         `json:"kdf"`
	Cipher  bundleCipher      `json:"cipher"`
}

type bundleKDF struct {
	Name       string `json:"name"`
	Iterations int    `json:"iterations"`
	Salt       string `json:"salt"`
}

type bundleCipher struct {
	Name  string `json:"name"`
	Nonce string `json:"nonce"`
}

var (
	hexSHA256Re = regexp.MustCompile(`^[0-9a-f]{64}$`)
	releaseRe   = regexp.MustCompile(`^[0-9]{1,2}$`)
)

func checkPassphrase(p string) error {
	if utf8.RuneCountInString(p) < MinPassphraseRunes || len(p) > maxPassphraseBytes || !utf8.ValidString(p) {
		return ErrPassphrase
	}
	return nil
}

func deriveKey(pass string, salt []byte, iterations int) ([]byte, error) {
	return pbkdf2.Key(sha256.New, pass, salt, iterations, 32)
}

// ExportActive exports the active identity (label is stored in the file), ExportSaved a saved one.
func (s *IdentityStore) ExportActive(label, pass string) ([]byte, error) {
	label, err := ValidateIdentityLabel(label)
	if err != nil {
		return nil, err
	}
	files, err := s.snapshotActive()
	if err != nil {
		return nil, err
	}
	return buildBundle(label, s.activeProfileValue(), files, pass)
}

// ExportSaved exports a saved identity.
func (s *IdentityStore) ExportSaved(id, pass string) ([]byte, error) {
	s.mu.Lock()
	meta, files, err := s.loadSaved(id)
	s.mu.Unlock()
	if err != nil {
		return nil, err
	}
	return buildBundle(meta.Label, meta.Profile, files, pass)
}

func buildBundle(label, profile string, files identityFiles, pass string) ([]byte, error) {
	if err := checkPassphrase(pass); err != nil {
		return nil, err
	}
	p, model, release, ok := profileInfo(profile)
	if !ok {
		return nil, ErrIdentityInvalid
	}
	inner, err := writeZip(identityFileNames, func(n string) ([]byte, bool) { b, ok := files[n]; return b, ok })
	if err != nil {
		return nil, err
	}
	hashes := map[string]string{}
	for n, b := range files {
		sum := sha256.Sum256(b)
		hashes[n] = hex.EncodeToString(sum[:])
	}
	salt := make([]byte, saltBytes)
	nonce := make([]byte, nonceBytes)
	if _, err := rand.Read(salt); err != nil {
		return nil, err
	}
	if _, err := rand.Read(nonce); err != nil {
		return nil, err
	}
	m := bundleManifest{
		Format: 1, Label: label, Profile: p, Model: model, Release: release,
		Created: time.Now().UTC().Format(time.RFC3339), Files: hashes,
		KDF:    bundleKDF{Name: "pbkdf2-sha256", Iterations: kdfIterations, Salt: base64.StdEncoding.EncodeToString(salt)},
		Cipher: bundleCipher{Name: "aes-256-gcm", Nonce: base64.StdEncoding.EncodeToString(nonce)},
	}
	manifest, err := json.MarshalIndent(m, "", "  ")
	if err != nil {
		return nil, err
	}
	key, err := deriveKey(pass, salt, kdfIterations)
	if err != nil {
		return nil, err
	}
	aead, err := newGCM(key)
	if err != nil {
		return nil, err
	}
	sealed := aead.Seal(nil, nonce, inner, manifest) // the manifest bytes are the authenticated data
	return writeZip([]string{bundleManifestName, bundleCipherName}, func(n string) ([]byte, bool) {
		if n == bundleManifestName {
			return manifest, true
		}
		return sealed, true
	})
}

func newGCM(key []byte) (cipher.AEAD, error) {
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	return cipher.NewGCM(block)
}

// writeZip writes the named entries in order. Entries carry no timestamps, extra fields or comments, so what is
// written is exactly what the strict reader accepts.
func writeZip(names []string, get func(string) ([]byte, bool)) ([]byte, error) {
	var buf bytes.Buffer
	w := zip.NewWriter(&buf)
	for _, n := range names {
		b, ok := get(n)
		if !ok {
			continue
		}
		method := zip.Deflate
		if n == bundleCipherName {
			method = zip.Store // ciphertext does not compress
		}
		fw, err := w.CreateHeader(&zip.FileHeader{Name: n, Method: method})
		if err != nil {
			return nil, err
		}
		if _, err := fw.Write(b); err != nil {
			return nil, err
		}
	}
	if err := w.Close(); err != nil {
		return nil, err
	}
	return buf.Bytes(), nil
}

// readStrictZip reads a zip that may hold only the allowed names (each at most its limit), and at least the
// required ones. Any deviation returns ErrBundleInvalid.
func readStrictZip(data []byte, limits map[string]int64, required []string) (map[string][]byte, error) {
	const eocdLen = 22
	if len(data) < eocdLen+4 || len(data) > MaxBundleBytes {
		return nil, ErrBundleInvalid
	}
	// The archive must start with a local header (no data in front) and end with its end-of-central-directory
	// record carrying no comment (no data behind), and must not be Zip64.
	if !bytes.HasPrefix(data, []byte("PK\x03\x04")) {
		return nil, ErrBundleInvalid
	}
	tail := data[len(data)-eocdLen:]
	if !bytes.HasPrefix(tail, []byte("PK\x05\x06")) || tail[20] != 0 || tail[21] != 0 {
		return nil, ErrBundleInvalid
	}
	if len(data) >= eocdLen+20 && bytes.HasPrefix(data[len(data)-eocdLen-20:], []byte("PK\x06\x07")) {
		return nil, ErrBundleInvalid
	}
	r, err := zip.NewReader(bytes.NewReader(data), int64(len(data)))
	if err != nil || r.Comment != "" || len(r.File) > len(limits) || len(r.File) < len(required) {
		return nil, ErrBundleInvalid
	}
	out := map[string][]byte{}
	var lastEnd int64
	for _, f := range r.File {
		limit, allowed := limits[f.Name]
		if !allowed || !utf8.ValidString(f.Name) || f.NonUTF8 {
			return nil, ErrBundleInvalid
		}
		if _, dup := out[f.Name]; dup {
			return nil, ErrBundleInvalid
		}
		mode := f.Mode()
		if f.FileInfo().IsDir() || mode&os.ModeSymlink != 0 || !mode.IsRegular() {
			return nil, ErrBundleInvalid
		}
		if (f.Method != zip.Store && f.Method != zip.Deflate) || f.Flags&0x1 != 0 || len(f.Extra) != 0 || f.Comment != "" {
			return nil, ErrBundleInvalid
		}
		if f.UncompressedSize64 > uint64(limit) || f.CompressedSize64 > uint64(limit)+1024 {
			return nil, ErrBundleInvalid
		}
		if f.CompressedSize64 > 0 && f.UncompressedSize64/f.CompressedSize64 > maxZipRatio {
			return nil, ErrBundleInvalid
		}
		// Entries must not overlap or share bytes (a way to make a small file claim a large one).
		off, err := f.DataOffset()
		if err != nil || off < lastEnd {
			return nil, ErrBundleInvalid
		}
		lastEnd = off + int64(f.CompressedSize64)
		rc, err := f.Open()
		if err != nil {
			return nil, ErrBundleInvalid
		}
		b, err := io.ReadAll(io.LimitReader(rc, limit+1))
		rc.Close()
		if err != nil || int64(len(b)) > limit || uint64(len(b)) != f.UncompressedSize64 {
			return nil, ErrBundleInvalid // a header that lies about the size, or a damaged entry
		}
		out[f.Name] = b
	}
	for _, n := range required {
		if _, ok := out[n]; !ok {
			return nil, ErrBundleInvalid
		}
	}
	return out, nil
}

// rejectDuplicateKeys fails when any JSON object repeats a key: encoding/json keeps the last one, so two parsers
// could otherwise read different values from the same bytes.
func rejectDuplicateKeys(raw []byte) error {
	dec := json.NewDecoder(bytes.NewReader(raw))
	var walk func() error
	walk = func() error {
		tok, err := dec.Token()
		if err != nil {
			return err
		}
		d, ok := tok.(json.Delim)
		if !ok {
			return nil
		}
		switch d {
		case '{':
			seen := map[string]bool{}
			for dec.More() {
				kt, err := dec.Token()
				if err != nil {
					return err
				}
				k, _ := kt.(string)
				if seen[k] {
					return ErrBundleInvalid
				}
				seen[k] = true
				if err := walk(); err != nil {
					return err
				}
			}
			_, err = dec.Token()
			return err
		case '[':
			for dec.More() {
				if err := walk(); err != nil {
					return err
				}
			}
			_, err = dec.Token()
			return err
		}
		return nil
	}
	if err := walk(); err != nil {
		return ErrBundleInvalid
	}
	if _, err := dec.Token(); err != io.EOF {
		return ErrBundleInvalid // anything after the object
	}
	return nil
}

func parseManifest(raw []byte) (*bundleManifest, []byte, int, error) {
	if len(raw) > maxManifestBytes {
		return nil, nil, 0, ErrBundleInvalid
	}
	if err := rejectDuplicateKeys(raw); err != nil {
		return nil, nil, 0, err
	}
	var m bundleManifest
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&m); err != nil || m.Format != 1 {
		return nil, nil, 0, ErrBundleInvalid
	}
	if label, err := ValidateIdentityLabel(m.Label); err != nil || label != m.Label {
		return nil, nil, 0, ErrBundleInvalid
	}
	profile, model, release, ok := profileInfo(m.Profile)
	if !ok || profile != m.Profile || model != m.Model || release != m.Release || !releaseRe.MatchString(m.Release) {
		return nil, nil, 0, ErrBundleInvalid
	}
	if _, err := time.Parse(time.RFC3339, m.Created); err != nil {
		return nil, nil, 0, ErrBundleInvalid
	}
	if m.KDF.Name != "pbkdf2-sha256" || m.KDF.Iterations < minKDFIterations || m.KDF.Iterations > maxKDFIterations ||
		m.Cipher.Name != "aes-256-gcm" {
		return nil, nil, 0, ErrBundleInvalid
	}
	salt, err := base64.StdEncoding.Strict().DecodeString(m.KDF.Salt)
	if err != nil || len(salt) != saltBytes {
		return nil, nil, 0, ErrBundleInvalid
	}
	nonce, err := base64.StdEncoding.Strict().DecodeString(m.Cipher.Nonce)
	if err != nil || len(nonce) != nonceBytes {
		return nil, nil, 0, ErrBundleInvalid
	}
	if len(m.Files) == 0 || len(m.Files) > len(identityFileNames) {
		return nil, nil, 0, ErrBundleInvalid
	}
	if _, ok := m.Files[deviceIDFile]; !ok {
		return nil, nil, 0, ErrBundleInvalid
	}
	for n, h := range m.Files {
		if !isIdentityFileName(n) || !hexSHA256Re.MatchString(h) {
			return nil, nil, 0, ErrBundleInvalid
		}
	}
	return &m, salt, m.KDF.Iterations, nil
}

// openBundle authenticates and unpacks a bundle. Every failure is ErrBundleInvalid.
func openBundle(data []byte, pass string) (*bundleManifest, identityFiles, error) {
	if len(pass) == 0 || len(pass) > maxPassphraseBytes {
		return nil, nil, ErrBundleInvalid
	}
	outer, err := readStrictZip(data,
		map[string]int64{bundleManifestName: maxManifestBytes, bundleCipherName: maxCipherBytes},
		[]string{bundleManifestName, bundleCipherName})
	if err != nil {
		return nil, nil, err
	}
	raw := outer[bundleManifestName]
	m, salt, iterations, err := parseManifest(raw)
	if err != nil {
		return nil, nil, err
	}
	nonce, _ := base64.StdEncoding.DecodeString(m.Cipher.Nonce)
	key, err := deriveKey(pass, salt, iterations)
	if err != nil {
		return nil, nil, ErrBundleInvalid
	}
	aead, err := newGCM(key)
	if err != nil {
		return nil, nil, ErrBundleInvalid
	}
	inner, err := aead.Open(nil, nonce, outer[bundleCipherName], raw)
	if err != nil {
		return nil, nil, ErrBundleInvalid // wrong passphrase and a tampered file are indistinguishable
	}
	limits := map[string]int64{}
	for _, n := range identityFileNames {
		limits[n] = maxIdentityFile
	}
	got, err := readStrictZip(inner, limits, []string{deviceIDFile})
	if err != nil {
		return nil, nil, err
	}
	if len(got) != len(m.Files) {
		return nil, nil, ErrBundleInvalid
	}
	files := identityFiles{}
	for n, b := range got {
		want, ok := m.Files[n]
		sum := sha256.Sum256(b)
		if !ok || subtle.ConstantTimeCompare([]byte(hex.EncodeToString(sum[:])), []byte(want)) != 1 {
			return nil, nil, ErrBundleInvalid
		}
		files[n] = b
	}
	if !androidIDRe.MatchString(strings.TrimSpace(string(files[deviceIDFile]))) {
		return nil, nil, ErrBundleInvalid
	}
	return m, files, nil
}

// Import adds the identity in a bundle to the saved list. It never touches the active identity. Failed passphrase
// attempts are throttled.
func (s *IdentityStore) Import(data []byte, pass string) (IdentityInfo, error) {
	if s.throttled() {
		return IdentityInfo{}, ErrThrottled
	}
	m, files, err := openBundle(data, pass)
	if err != nil {
		s.noteFailure()
		return IdentityInfo{}, err
	}
	label := m.Label
	for n := 2; n < 100; n++ { // a label that is taken gets a number instead of failing the import
		if s.labelFree(label) {
			break
		}
		suffix := fmt.Sprintf(" (%d)", n)
		base := m.Label
		if r := []rune(base); len(r)+len(suffix) > maxIdentityLabel {
			base = string(r[:maxIdentityLabel-len(suffix)])
		}
		label = strings.TrimSpace(base) + suffix
	}
	return s.add(label, m.Profile, files)
}

func (s *IdentityStore) labelFree(label string) bool {
	for _, e := range s.List() {
		if strings.EqualFold(e.Label, label) {
			return false
		}
	}
	return true
}
