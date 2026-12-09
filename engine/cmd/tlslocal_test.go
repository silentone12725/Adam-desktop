package main

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/hex"
	"encoding/pem"
	"math/big"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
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

// Electron's main-process TLS stack accepts a self-signed certificate as a trust anchor only when it is a CA, so
// the loopback certificate is one, limited to path length 0 so it can issue nothing below itself.
func TestLoopbackCertIsASelfSignedCAWithPathLengthZero(t *testing.T) {
	cfg, err := loopbackTLSConfig()
	if err != nil {
		t.Fatal(err)
	}
	cert, err := x509.ParseCertificate(cfg.Certificates[0].Certificate[0])
	if err != nil {
		t.Fatal(err)
	}
	if !cert.IsCA || cert.MaxPathLen != 0 || !cert.MaxPathLenZero {
		t.Fatalf("IsCA=%v MaxPathLen=%d MaxPathLenZero=%v, want a CA with path length 0", cert.IsCA, cert.MaxPathLen, cert.MaxPathLenZero)
	}
	if cert.KeyUsage&x509.KeyUsageCertSign == 0 {
		t.Fatal("certificate lacks KeyUsageCertSign")
	}
	pool := x509.NewCertPool()
	pool.AddCert(cert)
	if _, err := cert.Verify(x509.VerifyOptions{Roots: pool, DNSName: "localhost", KeyUsages: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}}); err != nil {
		t.Fatalf("the certificate does not verify against itself as the only root: %v", err)
	}
}

// A leaf signed by the loopback CA for the given names, to see what the CA is allowed to vouch for.
func leafSignedByLoopbackCA(t *testing.T, cfg *tls.Config, dns []string, ips []net.IP) *x509.Certificate {
	t.Helper()
	ca, err := x509.ParseCertificate(cfg.Certificates[0].Certificate[0])
	if err != nil {
		t.Fatal(err)
	}
	leafKey, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	tmpl := &x509.Certificate{
		SerialNumber: big.NewInt(7), Subject: pkix.Name{CommonName: "leaf"},
		NotBefore: time.Now().Add(-time.Minute), NotAfter: time.Now().Add(time.Hour),
		KeyUsage: x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
		DNSNames: dns, IPAddresses: ips,
	}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, ca, &leafKey.PublicKey, cfg.Certificates[0].PrivateKey)
	if err != nil {
		t.Fatal(err)
	}
	leaf, err := x509.ParseCertificate(der)
	if err != nil {
		t.Fatal(err)
	}
	return leaf
}

func TestLoopbackCAOnlyVouchesForLoopbackNames(t *testing.T) {
	cfg, err := loopbackTLSConfig()
	if err != nil {
		t.Fatal(err)
	}
	ca, _ := x509.ParseCertificate(cfg.Certificates[0].Certificate[0])
	if !ca.PermittedDNSDomainsCritical || len(ca.PermittedDNSDomains) != 1 || ca.PermittedDNSDomains[0] != "localhost" {
		t.Fatalf("DNS constraint = %v critical=%v, want only localhost, critical", ca.PermittedDNSDomains, ca.PermittedDNSDomainsCritical)
	}
	if ca.KeyUsage&x509.KeyUsageKeyEncipherment != 0 {
		t.Error("key encipherment is meaningless for an ECDSA key and must not be set")
	}
	pool := x509.NewCertPool()
	pool.AddCert(ca)
	verify := func(leaf *x509.Certificate, name string) error {
		_, err := leaf.Verify(x509.VerifyOptions{Roots: pool, DNSName: name, KeyUsages: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}})
		return err
	}
	if err := verify(leafSignedByLoopbackCA(t, cfg, []string{"localhost"}, []net.IP{net.IPv4(127, 0, 0, 1)}), "localhost"); err != nil {
		t.Errorf("a loopback leaf must verify: %v", err)
	}
	if err := verify(leafSignedByLoopbackCA(t, cfg, []string{"music.apple.com"}, nil), "music.apple.com"); err == nil {
		t.Error("a leaf for music.apple.com must NOT verify against the loopback CA")
	}
	if err := verify(leafSignedByLoopbackCA(t, cfg, nil, []net.IP{net.IPv4(203, 0, 113, 9)}), "203.0.113.9"); err == nil {
		t.Error("a leaf for a non-loopback IP must NOT verify against the loopback CA")
	}
}
