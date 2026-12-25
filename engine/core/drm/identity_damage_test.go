package drm

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestIdentityDamagedInputsAreRefused(t *testing.T) {
	t.Setenv(deviceProfileEnv, "")
	base := newIdentityDir(t)
	s := NewIdentityStore(base)
	putIdentity(t, base, "aaaaaaaaaaaaaaaa", "not-a-profile", true)

	// a profile nobody recognises is described, and stored, as the default
	if a := s.Active(); a.Profile != "samsung-s9" && !strings.Contains(a.Profile, "not-a-profile") {
		t.Errorf("active = %+v", a)
	}
	saved, err := s.Save("one")
	if err != nil {
		t.Fatal(err)
	}
	if got, ok := s.Get(saved.ID); !ok || got.Label != "one" {
		t.Errorf("Get = %+v %v", got, ok)
	}
	if _, ok := s.Get("ffffffffffffffff"); ok {
		t.Error("Get found a missing identity")
	}
	if _, ok := PresetInfo("nope"); ok {
		t.Error("unknown preset described")
	}
	if p, _, _, ok := profileInfo("???\n"); ok {
		t.Errorf("garbage profile accepted as %q", p)
	}

	// equal creation times order by id
	if _, err := s.add("two", "samsung-s9", identityFiles{deviceIDFile: []byte("bbbbbbbbbbbbbbbb")}); err != nil {
		t.Fatal(err)
	}
	if list := s.List(); len(list) != 2 || (list[0].Created == list[1].Created && list[0].ID > list[1].ID) {
		t.Errorf("order = %+v", list)
	}

	for name, files := range map[string]identityFiles{
		"no android id": {},
		"bad id":        {deviceIDFile: []byte("zz")},
		"foreign file":  {deviceIDFile: []byte("cccccccccccccccc"), "evil.so": []byte("x")},
	} {
		if _, err := s.add("x "+name, "samsung-s9", files); !errors.Is(err, ErrIdentityInvalid) {
			t.Errorf("%s: %v", name, err)
		}
	}
	if _, err := s.add("p", "bad profile!\n", identityFiles{deviceIDFile: []byte("cccccccccccccccc")}); !errors.Is(err, ErrIdentityInvalid) {
		t.Errorf("bad profile: %v", err)
	}

	dir := filepath.Join(s.dir, saved.ID)
	damage := func(name, content string) {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	damage(deviceIDFile, "zz")
	if _, _, err := s.loadSaved(saved.ID); !errors.Is(err, ErrIdentityInvalid) {
		t.Errorf("damaged android id: %v", err)
	}
	damage(deviceIDFile, strings.Repeat("a", int(maxIdentityFile)+1))
	if err := s.restore(saved.ID); !errors.Is(err, ErrIdentityInvalid) {
		t.Errorf("oversized file: %v", err)
	}
	damage(identityMetaFile, "{")
	if _, _, err := s.loadSaved(saved.ID); !errors.Is(err, ErrIdentityInvalid) {
		t.Errorf("damaged meta: %v", err)
	}
	damage(identityMetaFile, `{"format":2,"label":"one","profile":"samsung-s9"}`)
	if _, _, err := s.loadSaved(saved.ID); !errors.Is(err, ErrIdentityInvalid) {
		t.Errorf("unknown format: %v", err)
	}
	damage(identityMetaFile, `{"format":1,"label":"one","profile":"!"}`)
	if _, _, err := s.loadSaved(saved.ID); !errors.Is(err, ErrIdentityInvalid) {
		t.Errorf("unknown profile: %v", err)
	}
	for _, id := range []string{"../x", "ffffffffffffffff"} {
		if _, _, err := s.loadSaved(id); !errors.Is(err, ErrIdentityNotFound) {
			t.Errorf("loadSaved(%q): %v", id, err)
		}
	}
}

func TestIdentityUnreadableFilesAreErrorsNotEmptyCopies(t *testing.T) {
	t.Setenv(deviceProfileEnv, "")
	base := newIdentityDir(t)
	s := NewIdentityStore(base)
	putIdentity(t, base, "aaaaaaaaaaaaaaaa", "pixel-8", false)
	if err := os.Mkdir(filepath.Join(base, "adi.pb"), 0o700); err != nil {
		t.Fatal(err)
	}
	if _, err := s.Save("x"); err == nil || !strings.Contains(err.Error(), "adi.pb") {
		t.Errorf("save: %v", err)
	}
	if len(s.List()) != 0 {
		t.Error("a partial identity was stored")
	}
}

func TestIdentityWriteFailures(t *testing.T) {
	t.Setenv(deviceProfileEnv, "")
	base := newIdentityDir(t)
	s := NewIdentityStore(base)
	putIdentity(t, base, "aaaaaaaaaaaaaaaa", "pixel-8", false)
	saved, err := s.Save("x")
	if err != nil {
		t.Fatal(err)
	}
	// restoring removes the files the saved identity does not have, and stops if it cannot
	if err := os.MkdirAll(filepath.Join(base, "adi.pb", "inside"), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := s.restore(saved.ID); err == nil {
		t.Error("restore ignored a file it could not remove")
	}
	if err := writePrivate(filepath.Join(base, "adi.pb"), []byte("x")); err == nil {
		t.Error("wrote over a non-empty directory")
	}
	if err := writePrivate(filepath.Join(base, "none", "f"), nil); err == nil {
		t.Error("wrote into a missing directory")
	}
	// the identities folder being a file is an error, not a silent success
	other := newIdentityDir(t)
	o := NewIdentityStore(other)
	putIdentity(t, other, "aaaaaaaaaaaaaaaa", "pixel-8", false)
	os.RemoveAll(o.dir)
	if err := os.WriteFile(o.dir, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := o.Save("x"); err == nil {
		t.Error("saved into a file")
	}
}

func TestIdentityThrottleForgetsOldFailures(t *testing.T) {
	s := NewIdentityStore(t.TempDir())
	for range 5 {
		s.noteFailure()
	}
	if !s.throttled() {
		t.Fatal("five failures must throttle")
	}
	s.failures = s.failures[:4]
	if s.throttled() {
		t.Error("four failures throttled")
	}
}
