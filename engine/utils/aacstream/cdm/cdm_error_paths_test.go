package wv

import (
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha1"
	"os"
	"path/filepath"
	"testing"
)

func TestGetLicenseKeysRejectsAnUnusableSessionKey(t *testing.T) {
	c, key := newTestCDM(t)
	request, _ := c.GetLicenseRequest()
	good := []*License_KeyContainer{keyContainer("k", License_KeyContainer_CONTENT, []byte("0123456789ABCDEF"))}
	// A session key that unwraps fine but is not 16, 24 or 32 bytes cannot key AES.
	wrapped, err := rsa.EncryptOAEP(sha1.New(), rand.Reader, &key.PublicKey, []byte("short"), nil)
	if err != nil {
		t.Fatal(err)
	}
	resp := serverResponse(t, key, request, good, func(s *SignedLicense) { s.SessionKey = wrapped })
	if keys, err := c.GetLicenseKeys(request, resp); err == nil {
		t.Fatalf("a 5-byte session key must be an error, got %+v", keys)
	}
	// The response is not a signed licence at all.
	if _, err := c.GetLicenseKeys(request, []byte{0x0a, 0xff}); err == nil {
		t.Error("a truncated licence must be an error")
	}
}

func TestPersistIdentityReportsEachFailingStep(t *testing.T) {
	root := t.TempDir()

	blocker := filepath.Join(root, "file")
	if err := os.WriteFile(blocker, []byte("x"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := persistIdentity(filepath.Join(blocker, "sub"), "key", []byte("cid")); err == nil {
		t.Error("a directory that cannot be created must be an error")
	}

	// The client id is written first: a directory where its file should be stops there, before any key exists.
	d1 := filepath.Join(root, "d1")
	if err := os.MkdirAll(filepath.Join(d1, "device_client_id_blob", "keep"), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := persistIdentity(d1, "key", []byte("cid")); err == nil {
		t.Error("a failing client-id write must be an error")
	}
	if _, err := os.Stat(filepath.Join(d1, "device_private_key")); err == nil {
		t.Error("the key must not be written when the client id could not be, or the pair would look complete")
	}

	// Then the key.
	d2 := filepath.Join(root, "d2")
	if err := os.MkdirAll(filepath.Join(d2, "device_private_key", "keep"), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := persistIdentity(d2, "key", []byte("cid")); err == nil {
		t.Error("a failing key write must be an error")
	}
	if _, _, ok := readIdentity(d2); ok {
		t.Error("a half-written identity must not count as present")
	}

	d3 := filepath.Join(root, "d3")
	if err := persistIdentity(d3, "key", []byte("cid")); err != nil {
		t.Fatal(err)
	}
	for _, f := range []string{"device_private_key", "device_client_id_blob"} {
		st, err := os.Stat(filepath.Join(d3, f))
		if err != nil || st.Mode().Perm() != 0o600 {
			t.Errorf("%s: %v mode=%v, want 0600", f, err, st)
		}
	}
}

func TestWriteFileAtomicLeavesNoTempFileWhenTheRenameFails(t *testing.T) {
	dir := t.TempDir()
	target := filepath.Join(dir, "target")
	if err := os.MkdirAll(filepath.Join(target, "occupied"), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := writeFileAtomic(target, []byte("data"), 0o600); err == nil {
		t.Fatal("renaming over a non-empty directory must fail")
	}
	entries, _ := os.ReadDir(dir)
	for _, e := range entries {
		if e.Name() != "target" {
			t.Errorf("leftover file %q after a failed write", e.Name())
		}
	}
}
