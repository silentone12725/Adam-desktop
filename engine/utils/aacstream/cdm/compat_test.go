package wv

// Cross-engine fixtures for the CDM. ADAM_COMPAT_WRITE=<dir> go test ./utils/aacstream/cdm -run TestCompatCDMWrite writes
// <dir>/widevine/cdm.jsonl.gz: for fixed device keys, requests Go built (the Rust test verifies their signature and
// reads them) and licence responses Go's own test server built for them, with the keys they must give. The reverse
// direction is TestRustCDMOpens: the Rust test writes testdata/compat/widevine/rust-cdm.json (ADAM_WRITE_RUST_CDM=1) and
// Go verifies the signatures and decrypts the licences Rust built.

import (
	"compress/gzip"
	"crypto"
	"crypto/rsa"
	"crypto/sha1"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"encoding/pem"
	"os"
	"path/filepath"
	"testing"

	"google.golang.org/protobuf/proto"
)

func wvB64(b []byte) string { return base64.StdEncoding.EncodeToString(b) }

func TestCompatCDMWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("set ADAM_COMPAT_WRITE to record the cross-engine fixture")
	}
	p := filepath.Join(dir, "widevine")
	os.MkdirAll(p, 0o755)
	f, err := os.Create(filepath.Join(p, "cdm.jsonl.gz"))
	if err != nil {
		t.Fatal(err)
	}
	zw, _ := gzip.NewWriterLevel(f, gzip.BestCompression)
	defer func() { zw.Close(); f.Close() }()
	enc := json.NewEncoder(zw)

	for i := 0; i < 3; i++ {
		keyPEM, cid, key := mustIdentity(t)
		for j := 0; j < 4; j++ {
			kids := [][]byte{[]byte("0123456789abcdef")}
			if j%2 == 1 {
				kids = append(kids, []byte("fedcba9876543210"))
			}
			init := initData(t, kids...)
			c, err := NewCDM(keyPEM, cid, init)
			if err != nil {
				t.Fatal(err)
			}
			req, err := c.GetLicenseRequest()
			if err != nil {
				t.Fatal(err)
			}
			content := []byte("0123456789ABCDEF")
			resp := serverResponse(t, key, req, []*License_KeyContainer{
				keyContainer("kid-1", License_KeyContainer_CONTENT, content),
				keyContainer("kid-2", License_KeyContainer_SIGNING, []byte("short")),
			}, nil)
			enc.Encode(map[string]any{"key_pem": keyPEM, "cid": wvB64(cid), "init": wvB64(init), "request": wvB64(req), "response": wvB64(resp),
				"keys": []map[string]any{{"id": "kid-1", "type": int(License_KeyContainer_CONTENT), "value": wvB64(content)},
					{"id": "kid-2", "type": int(License_KeyContainer_SIGNING), "value": wvB64([]byte("short"))}}})
		}
	}
}

func mustIdentity(t *testing.T) (string, []byte, *rsa.PrivateKey) {
	t.Helper()
	keyPEM, cid, err := generateIdentity()
	if err != nil {
		t.Fatal(err)
	}
	block, _ := pem.Decode([]byte(keyPEM))
	key, err := x509.ParsePKCS1PrivateKey(block.Bytes)
	if err != nil {
		t.Fatal(err)
	}
	return keyPEM, cid, key
}

type rustCase struct {
	KeyPEM   string `json:"key_pem"`
	CID      string `json:"cid"`
	Init     string `json:"init"`
	Request  string `json:"request"`
	Response string `json:"response"`
	Keys     []struct {
		ID    string `json:"id"`
		Type  int    `json:"type"`
		Value string `json:"value"`
	} `json:"keys"`
}

// TestRustCDMOpens: requests the Rust CDM built must carry a signature Go verifies, and licences Rust's test server
// built (wrapping a session key for the device key, deriving the key with CMAC, encrypting the content keys) must
// give the same keys through Go's GetLicenseKeys.
func TestRustCDMOpens(t *testing.T) {
	path := filepath.Join("..", "..", "..", "..", "engine-rs", "testdata", "compat", "widevine", "rust-cdm.json")
	raw, err := os.ReadFile(path)
	if os.IsNotExist(err) {
		t.Skip("no Rust-written fixture yet")
	}
	if err != nil {
		t.Fatal(err)
	}
	var cases []rustCase
	if err := json.Unmarshal(raw, &cases); err != nil {
		t.Fatal(err)
	}
	if len(cases) == 0 {
		t.Fatal("empty fixture")
	}
	for i, c := range cases {
		block, _ := pem.Decode([]byte(c.KeyPEM))
		key, err := x509.ParsePKCS1PrivateKey(block.Bytes)
		if err != nil {
			t.Fatalf("case %d: %v", i, err)
		}
		reqB, _ := base64.StdEncoding.DecodeString(c.Request)
		var req SignedLicenseRequest
		if err := proto.Unmarshal(reqB, &req); err != nil {
			t.Fatalf("case %d: Go cannot read the Rust request: %v", i, err)
		}
		msg, _ := proto.Marshal(req.Msg)
		h := sha1.Sum(msg)
		if err := rsa.VerifyPSS(&key.PublicKey, crypto.SHA1, h[:], req.Signature, &rsa.PSSOptions{SaltLength: rsa.PSSSaltLengthEqualsHash}); err != nil {
			t.Fatalf("case %d: Go rejects the Rust request signature: %v", i, err)
		}
		cid, _ := base64.StdEncoding.DecodeString(c.CID)
		init, _ := base64.StdEncoding.DecodeString(c.Init)
		cdm, err := NewCDM(c.KeyPEM, cid, init)
		if err != nil {
			t.Fatal(err)
		}
		respB, _ := base64.StdEncoding.DecodeString(c.Response)
		keys, err := cdm.GetLicenseKeys(reqB, respB)
		if err != nil {
			t.Fatalf("case %d: Go cannot open the licence Rust built: %v", i, err)
		}
		if len(keys) != len(c.Keys) {
			t.Fatalf("case %d: %d keys, want %d", i, len(keys), len(c.Keys))
		}
		for j, k := range c.Keys {
			want, _ := base64.StdEncoding.DecodeString(k.Value)
			if string(keys[j].ID) != k.ID || int(keys[j].Type) != k.Type || string(keys[j].Value) != string(want) {
				t.Fatalf("case %d key %d differs", i, j)
			}
		}
	}
}
