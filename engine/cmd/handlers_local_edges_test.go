package main

import (
	"crypto/tls"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

type pipeAddrConn struct{ net.Conn }

func (pipeAddrConn) RemoteAddr() net.Addr { return &net.UnixAddr{} }
func (pipeAddrConn) LocalAddr() net.Addr  { return &net.UnixAddr{} }

type tcpAddrConn struct{ net.Conn }

func (tcpAddrConn) RemoteAddr() net.Addr { return &net.TCPAddr{IP: net.ParseIP("::1"), Port: 1} }
func (tcpAddrConn) LocalAddr() net.Addr  { return &net.TCPAddr{IP: net.ParseIP("::1"), Port: 2} }

// Without a readable entry for the client, it is not identified, and an unidentified client is never let in.
func TestPeerLookupFailures(t *testing.T) {
	if _, err := peerUID(pipeAddrConn{}); err == nil {
		t.Error("identified a non-TCP client")
	}
	dir := t.TempDir()
	prev := procNetPaths
	t.Cleanup(func() { procNetPaths = prev })
	table := filepath.Join(dir, "tcp")
	v6 := procAddr(&net.TCPAddr{IP: net.ParseIP("::1"), Port: 1})
	if !strings.HasSuffix(v6, ":0001") || len(v6) != 37 {
		t.Errorf("ipv6 form = %q", v6)
	}
	row := "0: " + v6 + " " + procAddr(&net.TCPAddr{IP: net.ParseIP("::1"), Port: 2}) + " 01 0:0 0:0 0 "
	for name, c := range map[string]struct {
		content string
		paths   []string
		want    string
	}{
		"missing table": {"", []string{filepath.Join(dir, "none")}, "none"},
		"no entry":      {"header\nshort line\n", []string{table}, "no socket entry"},
		"bad uid":       {"header\n" + row + "x\n", []string{table}, "invalid syntax"},
		"found":         {"header\n" + row + "1234\n", []string{filepath.Join(dir, "none"), table}, ""},
	} {
		if err := os.WriteFile(table, []byte(c.content), 0o600); err != nil {
			t.Fatal(err)
		}
		procNetPaths = c.paths
		uid, err := peerUID(tcpAddrConn{})
		if c.want == "" {
			if err != nil || uid != 1234 {
				t.Errorf("%s: %d %v", name, uid, err)
			}
		} else if err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("%s: %v", name, err)
		}
	}

	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	procNetPaths = []string{filepath.Join(dir, "none")}
	// Windows has no such table: it asks the system who owns a connection, so it guards regardless.
	if runtime.GOOS != "windows" && guardListener(l) != l {
		t.Error("guarded without a table to check against")
	}
	t.Setenv("ADAM_ALLOW_OTHER_USERS", "1")
	procNetPaths = prev
	if guardListener(l) != l {
		t.Error("the override was ignored")
	}
}

func TestPublishingTheCertificateOverADirectoryFails(t *testing.T) {
	if publishLoopbackCert(t.TempDir(), &tls.Config{}) == nil {
		t.Error("published no certificate")
	}
	cfg, err := loopbackTLSConfig()
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{loopbackCertPEMFile, loopbackFingerprintFile} {
		dir := t.TempDir()
		if err := os.MkdirAll(filepath.Join(dir, name, "x"), 0o700); err != nil {
			t.Fatal(err)
		}
		if publishLoopbackCert(dir, cfg) == nil {
			t.Errorf("%s: published over a directory", name)
		}
		left, _ := filepath.Glob(filepath.Join(dir, "*.tmp*"))
		if len(left) != 0 {
			t.Errorf("temporary files left: %v", left)
		}
	}
}

func TestIdentityRoutesRefuseBadBodies(t *testing.T) {
	r := newIdentityRig(t)
	st, _ := r.state()
	for _, c := range [][2]string{
		{"POST", "/api/v1/drm/identity/save"}, {"POST", "/api/v1/drm/identity/delete"},
		{"POST", "/api/v1/drm/identity/export"}, {"POST", "/api/v1/drm/identity/import"},
	} {
		rec := r.call(c[0], c[1], st.Token, []byte("{not json"))
		if rec.Code < 400 || rec.Code >= 500 {
			t.Logf("%s: %d %s", c[1], rec.Code, rec.Body)
		}
	}
	for _, body := range []map[string]string{{"source": "elsewhere"}, {"source": "saved", "id": "no-such", "passphrase": "long enough passphrase"}} {
		if rec := r.call("POST", "/api/v1/drm/identity/export", st.Token, body); rec.Code < 400 {
			t.Errorf("export %v: %d", body, rec.Code)
		}
	}
}
