package drm

// Device identities: what Apple recognises this computer by. An identity is the device profile (the model and Android
// release shown to Apple), the random Android ID and Apple's three device record files. The active identity lives in
// the DRM data folder; saved identities are copies in a sibling "identities" folder, each in a folder named by a
// random id (never by the user's label). Nothing here reads a path from outside: file names are fixed in code.

import (
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode"
	"unicode/utf8"
)

const (
	identitiesDirName = "identities"
	identityMetaFile  = "meta.json"
	// MaxSavedIdentities matches the number of devices Apple lets one account list.
	MaxSavedIdentities = 10
	maxIdentityLabel   = 40
	// maxIdentityFile bounds one identity file. Apple's files are a few hundred bytes; the bound only exists so a
	// bad file cannot make a copy or a bundle huge.
	maxIdentityFile = 64 << 10
	maxMetaBytes    = 4 << 10
	// copyAttempts is how often a copy of live files is retried when they change while being read.
	copyAttempts = 5
)

var (
	ErrIdentityLocked    = errors.New("the device identity can only be changed while signed out")
	ErrIdentityLimit     = errors.New("too many saved identities")
	ErrIdentityNotFound  = errors.New("no such saved identity")
	ErrIdentityInvalid   = errors.New("invalid device identity")
	ErrIdentityChanged   = errors.New("the identity files changed while they were copied; try again")
	ErrIdentityEnv       = errors.New("the device profile is set by the ADAM_DEVICE_PROFILE environment variable")
	ErrIdentityLabel     = errors.New("invalid label: 1 to 40 letters, digits, spaces and . _ - ( ) ' & + # @ : characters only")
	ErrIdentityLabelUsed = errors.New("a saved identity already has that label")
	ErrIdentityDuplicate = errors.New("this identity is already saved")
)

// identityFileNames are the files of one identity, in a fixed order. Only the Android ID is required: Apple's
// three records exist once this computer has signed in.
var identityFileNames = []string{deviceIDFile, "adi.pb", "IC-Info.sids", "fsi.pdat"}

var appleRecordNames = identityFileNames[1:]

var savedIDRe = regexp.MustCompile(`^[0-9a-f]{16}$`)

func isIdentityFileName(n string) bool {
	for _, f := range identityFileNames {
		if n == f {
			return true
		}
	}
	return false
}

// ValidateIdentityLabel trims and checks a label. A label is shown in the page, so it is limited to a plain set:
// letters, digits and a few ASCII marks, single spaces inside. Control, direction, zero-width, private-use and
// other format characters are refused, so a label cannot spoof or break the UI.
func ValidateIdentityLabel(s string) (string, error) {
	s = strings.TrimSpace(s)
	if s == "" || utf8.RuneCountInString(s) > maxIdentityLabel || !utf8.ValidString(s) {
		return "", ErrIdentityLabel
	}
	prevSpace := false
	for _, r := range s {
		switch {
		case r == ' ':
			if prevSpace {
				return "", ErrIdentityLabel
			}
			prevSpace = true
			continue
		case unicode.IsLetter(r), unicode.IsDigit(r):
		case r < 0x80 && strings.ContainsRune("._-()'&+#@:", r):
		default:
			return "", ErrIdentityLabel
		}
		prevSpace = false
	}
	return s, nil
}

// IdentityInfo describes an identity without revealing the Android ID or any Apple record.
type IdentityInfo struct {
	ID      string `json:"id,omitempty"` // saved identities only
	Label   string `json:"label,omitempty"`
	Profile string `json:"profile"` // a preset name, or a model text set by hand
	Model   string `json:"model"`
	Release string `json:"release"`
	Created string `json:"created,omitempty"`
	// Registered is set on the active identity once this computer has signed in with it (any of Apple's records
	// exists), which is when changing it costs something.
	Registered bool `json:"registered,omitempty"`
	// SavedAs is the id of the saved identity that is a copy of the active one, if any.
	SavedAs string `json:"savedAs,omitempty"`
	// FromEnv is set when ADAM_DEVICE_PROFILE overrides the profile, so the file has no effect.
	FromEnv bool `json:"fromEnv,omitempty"`
}

type savedMeta struct {
	Format  int    `json:"format"`
	Label   string `json:"label"`
	Profile string `json:"profile"`
	Created string `json:"created"`
}

// IdentityStore reads and changes identities under one DRM data folder.
type IdentityStore struct {
	base string // the active identity's folder (the DRM data folder)
	dir  string // the saved identities' folder

	mu       sync.Mutex // serialises changes to the saved folder
	failures []time.Time
}

// NewIdentityStore roots a store at the DRM data folder; saved identities go beside it, in "identities".
func NewIdentityStore(baseDir string) *IdentityStore {
	return &IdentityStore{base: baseDir, dir: filepath.Join(filepath.Dir(baseDir), identitiesDirName)}
}

// profileInfo resolves a profile value into display fields. ok is false when the value is neither a preset nor a
// well-formed model text.
func profileInfo(value string) (profile, model, release string, ok bool) {
	if p, found := deviceProfiles[strings.ToLower(value)]; found {
		return strings.ToLower(value), p.model, p.release, true
	}
	if modelRe.MatchString(value) {
		return value, value, defaultAndroidRelease, true
	}
	return "", "", "", false
}

// PresetNames lists the built-in profiles, the default first.
func PresetNames() []string {
	names := make([]string, 0, len(deviceProfiles))
	for n := range deviceProfiles {
		names = append(names, n)
	}
	sort.Strings(names)
	for i, n := range names {
		if n == "samsung-s9" {
			names[0], names[i] = names[i], names[0]
			break
		}
	}
	return names
}

// PresetInfo describes a preset for the Settings dropdown.
func PresetInfo(name string) (IdentityInfo, bool) {
	p, ok := deviceProfiles[name]
	if !ok {
		return IdentityInfo{}, false
	}
	return IdentityInfo{Profile: name, Model: p.model, Release: p.release}, true
}

// Active describes the active identity.
func (s *IdentityStore) Active() IdentityInfo {
	v, fromEnv := deviceProfileValue(s.base)
	profile, model, release, ok := profileInfo(v)
	if !ok {
		profile, model, release, _ = profileInfo("samsung-s9")
	}
	info := IdentityInfo{Profile: profile, Model: model, Release: release, FromEnv: fromEnv}
	for _, n := range appleRecordNames {
		if _, err := os.Stat(filepath.Join(s.base, n)); err == nil {
			info.Registered = true
		}
	}
	if id := s.activeAndroidID(); id != "" {
		s.mu.Lock()
		defer s.mu.Unlock()
		for _, sv := range s.listLocked() {
			if b, err := os.ReadFile(filepath.Join(s.dir, sv.ID, deviceIDFile)); err == nil && strings.TrimSpace(string(b)) == id {
				info.SavedAs = sv.ID
				break
			}
		}
	}
	return info
}

func (s *IdentityStore) activeAndroidID() string {
	b, err := os.ReadFile(filepath.Join(s.base, deviceIDFile))
	if err != nil {
		return ""
	}
	if id := strings.TrimSpace(string(b)); androidIDRe.MatchString(id) {
		return id
	}
	return ""
}

// List returns the saved identities, newest first.
func (s *IdentityStore) List() []IdentityInfo {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.listLocked()
}

func (s *IdentityStore) listLocked() []IdentityInfo {
	entries, err := os.ReadDir(s.dir)
	if err != nil {
		return nil
	}
	var out []IdentityInfo
	for _, e := range entries {
		if !e.IsDir() || !savedIDRe.MatchString(e.Name()) {
			continue
		}
		meta, err := readSavedMeta(filepath.Join(s.dir, e.Name()))
		if err != nil {
			continue // a damaged folder is ignored, never half-loaded
		}
		profile, model, release, _ := profileInfo(meta.Profile)
		out = append(out, IdentityInfo{ID: e.Name(), Label: meta.Label, Profile: profile, Model: model, Release: release, Created: meta.Created})
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].Created != out[j].Created {
			return out[i].Created > out[j].Created
		}
		return out[i].ID < out[j].ID
	})
	return out
}

func readSavedMeta(dir string) (savedMeta, error) {
	var meta savedMeta
	b, err := readLimited(filepath.Join(dir, identityMetaFile), maxMetaBytes)
	if err != nil {
		return meta, err
	}
	if err := json.Unmarshal(b, &meta); err != nil {
		return meta, err
	}
	label, err := ValidateIdentityLabel(meta.Label)
	if err != nil || label != meta.Label || meta.Format != 1 {
		return meta, ErrIdentityInvalid
	}
	if _, _, _, ok := profileInfo(meta.Profile); !ok {
		return meta, ErrIdentityInvalid
	}
	return meta, nil
}

// readLimited reads a regular file of at most max bytes.
func readLimited(path string, max int64) ([]byte, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	fi, err := f.Stat()
	if err != nil {
		return nil, err
	}
	if !fi.Mode().IsRegular() || fi.Size() > max {
		return nil, ErrIdentityInvalid
	}
	b, err := io.ReadAll(io.LimitReader(f, max+1))
	if err != nil {
		return nil, err
	}
	if int64(len(b)) > max {
		return nil, ErrIdentityInvalid
	}
	return b, nil
}

// identityFiles is the content of an identity's files by name; an absent file has no entry.
type identityFiles map[string][]byte

func readIdentityFiles(dir string) (identityFiles, error) {
	files := identityFiles{}
	for _, n := range identityFileNames {
		b, err := readLimited(filepath.Join(dir, n), maxIdentityFile)
		switch {
		case err == nil:
			files[n] = b
		case errors.Is(err, os.ErrNotExist):
		default:
			return nil, fmt.Errorf("%s: %w", n, err)
		}
	}
	return files, nil
}

func (f identityFiles) digest() [sha256.Size]byte {
	h := sha256.New()
	for _, n := range identityFileNames {
		b, ok := f[n]
		fmt.Fprintf(h, "%s:%v:%d:", n, ok, len(b))
		h.Write(b)
	}
	var out [sha256.Size]byte
	copy(out[:], h.Sum(nil))
	return out
}

// snapshotActive copies the active files so that they are consistent: Apple's library may be writing them, so the
// files are read twice and a copy is only accepted when both reads agree.
func (s *IdentityStore) snapshotActive() (identityFiles, error) {
	if _, err := androidID(s.base); err != nil { // makes sure an identity exists; a new install has none until it starts
		return nil, err
	}
	for i := 0; i < copyAttempts; i++ {
		a, err := readIdentityFiles(s.base)
		if err != nil {
			return nil, err
		}
		b, err := readIdentityFiles(s.base)
		if err != nil {
			return nil, err
		}
		if a.digest() == b.digest() {
			if _, ok := a[deviceIDFile]; !ok {
				return nil, ErrIdentityInvalid
			}
			return a, nil
		}
		time.Sleep(80 * time.Millisecond)
	}
	return nil, ErrIdentityChanged
}

func randomHex(n int) (string, error) {
	b := make([]byte, n)
	if _, err := rand.Read(b); err != nil {
		return "", err
	}
	return hex.EncodeToString(b), nil
}

// activeProfileValue is the profile text to store with an identity: the preset name, or the model text.
func (s *IdentityStore) activeProfileValue() string {
	v, _ := deviceProfileValue(s.base)
	if profile, _, _, ok := profileInfo(v); ok {
		return profile
	}
	return "samsung-s9"
}

// Save stores a copy of the active identity under a label. It works while signed in: the copy is checked for
// consistency instead of pausing Apple's library.
func (s *IdentityStore) Save(label string) (IdentityInfo, error) {
	label, err := ValidateIdentityLabel(label)
	if err != nil {
		return IdentityInfo{}, err
	}
	files, err := s.snapshotActive()
	if err != nil {
		return IdentityInfo{}, err
	}
	return s.add(label, s.activeProfileValue(), files)
}

// add writes a new saved identity: into a temporary folder first, then renamed into place, so a crash never
// leaves a half-written identity under a real id.
func (s *IdentityStore) add(label, profile string, files identityFiles) (IdentityInfo, error) {
	androidIDOfNew := strings.TrimSpace(string(files[deviceIDFile]))
	if !androidIDRe.MatchString(androidIDOfNew) {
		return IdentityInfo{}, ErrIdentityInvalid
	}
	if _, _, _, ok := profileInfo(profile); !ok {
		return IdentityInfo{}, ErrIdentityInvalid
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	existing := s.listLocked()
	if len(existing) >= MaxSavedIdentities {
		return IdentityInfo{}, ErrIdentityLimit
	}
	for _, e := range existing {
		if strings.EqualFold(e.Label, label) {
			return IdentityInfo{}, ErrIdentityLabelUsed
		}
		if b, err := os.ReadFile(filepath.Join(s.dir, e.ID, deviceIDFile)); err == nil && strings.TrimSpace(string(b)) == androidIDOfNew {
			return IdentityInfo{}, ErrIdentityDuplicate
		}
	}
	if err := os.MkdirAll(s.dir, 0o700); err != nil {
		return IdentityInfo{}, err
	}
	id, err := randomHex(8)
	if err != nil {
		return IdentityInfo{}, err
	}
	tmp, err := os.MkdirTemp(s.dir, ".tmp-")
	if err != nil {
		return IdentityInfo{}, err
	}
	defer os.RemoveAll(tmp)
	created := time.Now().UTC().Format(time.RFC3339)
	for n, b := range files {
		if !isIdentityFileName(n) {
			return IdentityInfo{}, ErrIdentityInvalid
		}
		if err := writePrivate(filepath.Join(tmp, n), b); err != nil {
			return IdentityInfo{}, err
		}
	}
	meta, _ := json.Marshal(savedMeta{Format: 1, Label: label, Profile: profile, Created: created})
	if err := writePrivate(filepath.Join(tmp, identityMetaFile), meta); err != nil {
		return IdentityInfo{}, err
	}
	if err := os.Rename(tmp, filepath.Join(s.dir, id)); err != nil {
		return IdentityInfo{}, err
	}
	p, m, r, _ := profileInfo(profile)
	return IdentityInfo{ID: id, Label: label, Profile: p, Model: m, Release: r, Created: created}, nil
}

// writePrivate writes a file 0600 and syncs it, replacing any existing file atomically.
func writePrivate(path string, b []byte) error {
	tmp, err := os.CreateTemp(filepath.Dir(path), ".w-*")
	if err != nil {
		return err
	}
	name := tmp.Name()
	defer os.Remove(name)
	if err := tmp.Chmod(0o600); err != nil {
		tmp.Close()
		return err
	}
	if _, err := tmp.Write(b); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Sync(); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	return os.Rename(name, path)
}

// Delete removes a saved identity. It cannot be undone.
func (s *IdentityStore) Delete(id string) error {
	if !savedIDRe.MatchString(id) {
		return ErrIdentityNotFound
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	dir := filepath.Join(s.dir, id)
	if _, err := os.Stat(dir); err != nil {
		return ErrIdentityNotFound
	}
	return os.RemoveAll(dir)
}

// loadSaved reads one saved identity.
func (s *IdentityStore) loadSaved(id string) (savedMeta, identityFiles, error) {
	if !savedIDRe.MatchString(id) {
		return savedMeta{}, nil, ErrIdentityNotFound
	}
	dir := filepath.Join(s.dir, id)
	meta, err := readSavedMeta(dir)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return meta, nil, ErrIdentityNotFound
		}
		return meta, nil, ErrIdentityInvalid
	}
	files, err := readIdentityFiles(dir)
	if err != nil {
		return meta, nil, ErrIdentityInvalid
	}
	b, ok := files[deviceIDFile]
	if !ok || !androidIDRe.MatchString(strings.TrimSpace(string(b))) {
		return meta, nil, ErrIdentityInvalid
	}
	return meta, files, nil
}

// SetPreset writes the profile of the active identity. Only the built-in presets are accepted.
func (s *IdentityStore) SetPreset(name string) error {
	if _, ok := deviceProfiles[name]; !ok {
		return ErrIdentityInvalid
	}
	if _, fromEnv := deviceProfileValue(s.base); fromEnv {
		return ErrIdentityEnv
	}
	return writePrivate(filepath.Join(s.base, deviceProfileFile), []byte(name+"\n"))
}

// restore replaces the active identity with a saved one. The caller has already wiped the device files and holds
// the manager's gate, so nothing starts meanwhile.
func (s *IdentityStore) restore(id string) error {
	meta, files, err := s.loadSaved(id)
	if err != nil {
		return err
	}
	if err := os.MkdirAll(s.base, 0o700); err != nil {
		return err
	}
	for _, n := range identityFileNames {
		path := filepath.Join(s.base, n)
		if b, ok := files[n]; ok {
			if err := writePrivate(path, b); err != nil {
				return err
			}
		} else if err := os.Remove(path); err != nil && !errors.Is(err, os.ErrNotExist) {
			return err
		}
	}
	if _, fromEnv := deviceProfileValue(s.base); fromEnv {
		return nil // the environment decides the profile; the files still restore the Android ID
	}
	return writePrivate(filepath.Join(s.base, deviceProfileFile), []byte(meta.Profile+"\n"))
}

// failedAttempt records a failed passphrase and reports whether further attempts are being throttled.
func (s *IdentityStore) throttled() bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	cut := time.Now().Add(-time.Minute)
	kept := s.failures[:0]
	for _, t := range s.failures {
		if t.After(cut) {
			kept = append(kept, t)
		}
	}
	s.failures = kept
	return len(s.failures) >= 5
}

func (s *IdentityStore) noteFailure() {
	s.mu.Lock()
	s.failures = append(s.failures, time.Now())
	s.mu.Unlock()
}

var errThrottled = errors.New("too many failed attempts; wait a minute and try again")

// ErrThrottled is returned while failed passphrase attempts are being slowed down.
var ErrThrottled = errThrottled

// Get returns one saved identity's description.
func (s *IdentityStore) Get(id string) (IdentityInfo, bool) {
	for _, e := range s.List() {
		if e.ID == id {
			return e, true
		}
	}
	return IdentityInfo{}, false
}

// Restore replaces the active identity with a saved one. Call it only from ChangeIdentity's step, after the wipe.
func (s *IdentityStore) Restore(id string) error { return s.restore(id) }
