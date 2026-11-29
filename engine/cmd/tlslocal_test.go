package main

import (
	"crypto/sha256"
	"crypto/x509"
	"encoding/hex"
	"encoding/pem"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func TestPublishLoopbackCertMatchesTheServedCertificate(t *testing.T) {
	cfg, err := loopbackTLSConfig()
	if err != nil {
		t.Fatal(err)
	}
	dir := t.TempDir()
	if err := publishLoopbackCert(dir, cfg); err != nil {
		t.Fatal(err)
	}
	der := cfg.Certificates[0].Certificate[0]
	sum := sha256.Sum256(der)

	fp, err := os.ReadFile(filepath.Join(dir, loopbackFingerprintFile))
	if err != nil {
		t.Fatal(err)
	}
	if got, want := strings.TrimSpace(string(fp)), hex.EncodeToString(sum[:]); got != want {
		t.Fatalf("fingerprint %q, want %q", got, want)
	}

	pemBytes, err := os.ReadFile(filepath.Join(dir, loopbackCertPEMFile))
	if err != nil {
		t.Fatal(err)
	}
	block, _ := pem.Decode(pemBytes)
	if block == nil || block.Type != "CERTIFICATE" {
		t.Fatalf("not a certificate PEM: %q", pemBytes)
	}
	if _, err := x509.ParseCertificate(block.Bytes); err != nil {
		t.Fatal(err)
	}
	if hex.EncodeToString(func() []byte { s := sha256.Sum256(block.Bytes); return s[:] }()) != hex.EncodeToString(sum[:]) {
		t.Fatal("the PEM is not the served certificate")
	}
	if runtime.GOOS != "windows" {
		for _, n := range []string{loopbackFingerprintFile, loopbackCertPEMFile} {
			st, err := os.Stat(filepath.Join(dir, n))
			if err != nil {
				t.Fatal(err)
			}
			if st.Mode().Perm() != 0o600 {
				t.Fatalf("%s mode %v, want 0600", n, st.Mode().Perm())
			}
		}
	}
}

func TestPublishLoopbackCertReplacesThePreviousRunAndLeavesNoTempFiles(t *testing.T) {
	dir := t.TempDir()
	var prints []string
	for i := 0; i < 2; i++ {
		cfg, err := loopbackTLSConfig()
		if err != nil {
			t.Fatal(err)
		}
		if err := publishLoopbackCert(dir, cfg); err != nil {
			t.Fatal(err)
		}
		fp, _ := os.ReadFile(filepath.Join(dir, loopbackFingerprintFile))
		prints = append(prints, string(fp))
	}
	if prints[0] == prints[1] {
		t.Fatal("a new start must publish a new fingerprint")
	}
	entries, _ := os.ReadDir(dir)
	if len(entries) != 2 {
		t.Fatalf("want exactly the two published files, got %d entries", len(entries))
	}
}

func TestPublishLoopbackCertFailsOnAMissingDirectory(t *testing.T) {
	cfg, err := loopbackTLSConfig()
	if err != nil {
		t.Fatal(err)
	}
	if err := publishLoopbackCert(filepath.Join(t.TempDir(), "nope"), cfg); err == nil {
		t.Fatal("expected an error")
	}
}
