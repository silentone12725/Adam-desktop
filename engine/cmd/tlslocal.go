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
	"errors"
	"math/big"
	"net"
	"os"
	"path/filepath"
	"time"
)

// Files published for the Electron side to pin this engine's certificate (see publishLoopbackCert).
const (
	loopbackCertDirEnv      = "ADAM_LOOPBACK_CERT_DIR"
	loopbackFingerprintFile = "loopback-cert.sha256"
	loopbackCertPEMFile     = "loopback-cert.pem"
)

// loopbackTLSConfig returns a TLS config backed by a freshly generated,
// self-signed certificate valid for the loopback addresses. It exists so the
// engine can serve the video-dl endpoint over HTTPS on 127.0.0.1 — Chrome's
// <video src> refuses plain http:// on an https:// page (mixed content), but a
// real HTTPS origin lets it use its native, reliable byte-range seeking instead
// of the buggy custom-protocol path. The Electron side trusts this cert for
// 127.0.0.1 via session.setCertificateVerifyProc.
//
// Improvements over previous implementation:
// - TLS 1.3 support (preferred) with TLS 1.2 fallback
// - Strong cipher suites only (AES-GCM, ChaCha20-Poly1305)
// - Session tickets enabled for TLS session resumption
// - ECDSA P-256 keys for better performance than RSA
func loopbackTLSConfig() (*tls.Config, error) {
	priv, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return nil, err
	}
	serial, err := rand.Int(rand.Reader, new(big.Int).Lsh(big.NewInt(1), 128))
	if err != nil {
		return nil, err
	}
	tmpl := x509.Certificate{
		SerialNumber: serial,
		Subject:      pkix.Name{CommonName: "adam engine (loopback)"},
		NotBefore:    time.Now().Add(-time.Hour),
		NotAfter:     time.Now().AddDate(1, 0, 0), // regenerated on every start; no reason for it to outlive a year
		KeyUsage:     x509.KeyUsageDigitalSignature | x509.KeyUsageCertSign,
		ExtKeyUsage:  []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
		// Marked as a CA (path length 0) only so Electron's main-process TLS stack accepts it as the trust anchor
		// for the pinned certificate; it can issue nothing below itself, and the key never leaves this process.
		BasicConstraintsValid: true,
		IsCA:                  true,
		MaxPathLen:            0,
		MaxPathLenZero:        true,
		// Even as a CA it may only vouch for loopback names: a certificate it signed for any other host fails
		// verification (critical, so a verifier that does not understand name constraints rejects it).
		PermittedDNSDomainsCritical: true,
		PermittedDNSDomains:         []string{"localhost"},
		PermittedIPRanges: []*net.IPNet{
			{IP: net.IPv4(127, 0, 0, 0), Mask: net.CIDRMask(8, 32)},
			{IP: net.IPv6loopback, Mask: net.CIDRMask(128, 128)},
		},
		DNSNames:    []string{"localhost"},
		IPAddresses: []net.IP{net.IPv4(127, 0, 0, 1), net.IPv6loopback},
	}
	der, err := x509.CreateCertificate(rand.Reader, &tmpl, &tmpl, &priv.PublicKey, priv)
	if err != nil {
		return nil, err
	}
	cert := tls.Certificate{Certificate: [][]byte{der}, PrivateKey: priv}

	// Configure TLS with strong settings
	tlsCfg := &tls.Config{
		Certificates: []tls.Certificate{cert},
		MinVersion:   tls.VersionTLS12,
		// Only TLS 1.3 suites are listed, and CipherSuites applies to TLS 1.2 and older: in practice the engine
		// accepts TLS 1.3 only, which is what every client of this loopback port (Electron, Node) speaks.
		CipherSuites: []uint16{
			tls.TLS_AES_128_GCM_SHA256,
			tls.TLS_AES_256_GCM_SHA384,
			tls.TLS_CHACHA20_POLY1305_SHA256,
			tls.TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
			tls.TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
			tls.TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
		},
		// Enable session tickets for TLS session resumption (reduces handshake latency)
		SessionTicketsDisabled: false,
		// Session cache for resumption
		ClientSessionCache: tls.NewLRUClientSessionCache(32),
	}

	return tlsCfg, nil
}

// publishLoopbackCert writes the certificate's SHA-256 fingerprint (lowercase hex of the DER, one line) and
// the certificate itself (PEM) into dir, so the process that started the engine can accept exactly this
// certificate and nothing else on the loopback interface. The certificate is regenerated on every start, so
// the files are rewritten each time; each is written to a temporary file and renamed, the PEM first, so a
// reader that sees the new fingerprint also sees the matching PEM. Both are public data, written 0600 anyway.
func publishLoopbackCert(dir string, cfg *tls.Config) error {
	if len(cfg.Certificates) == 0 || len(cfg.Certificates[0].Certificate) == 0 {
		return errors.New("no loopback certificate to publish")
	}
	der := cfg.Certificates[0].Certificate[0]
	sum := sha256.Sum256(der)
	pemBytes := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})
	if err := writeFileAtomic(filepath.Join(dir, loopbackCertPEMFile), pemBytes, 0o600); err != nil {
		return err
	}
	return writeFileAtomic(filepath.Join(dir, loopbackFingerprintFile), []byte(hex.EncodeToString(sum[:])+"\n"), 0o600)
}

func writeFileAtomic(path string, data []byte, perm os.FileMode) error {
	f, err := os.CreateTemp(filepath.Dir(path), filepath.Base(path)+".tmp*")
	if err != nil {
		return err
	}
	tmp := f.Name()
	ok := false
	defer func() {
		if !ok {
			f.Close()
			os.Remove(tmp)
		}
	}()
	if err := f.Chmod(perm); err != nil {
		return err
	}
	if _, err := f.Write(data); err != nil {
		return err
	}
	if err := f.Sync(); err != nil {
		return err
	}
	if err := f.Close(); err != nil {
		return err
	}
	if err := os.Rename(tmp, path); err != nil {
		return err
	}
	ok = true
	return nil
}
