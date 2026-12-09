package wv

import (
	"crypto"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha1"
	"crypto/x509"
	"encoding/pem"
	"sync"
	"testing"

	"github.com/aead/cmac"
	"google.golang.org/protobuf/proto"
)

var (
	idOnce   sync.Once
	idKeyPEM string
	idCID    []byte
	idKey    *rsa.PrivateKey
)

// testIdentity is one generated device identity shared by the tests in this file (RSA key generation is slow).
func testIdentity(t *testing.T) (string, []byte, *rsa.PrivateKey) {
	t.Helper()
	idOnce.Do(func() {
		var err error
		if idKeyPEM, idCID, err = generateIdentity(); err != nil {
			panic(err)
		}
		block, _ := pem.Decode([]byte(idKeyPEM))
		if idKey, err = x509.ParsePKCS1PrivateKey(block.Bytes); err != nil {
			panic(err)
		}
	})
	return idKeyPEM, idCID, idKey
}

// initData is what a PSSH box carries: a 32-byte box header and a WidevineCencHeader.
func initData(t *testing.T, keyIDs ...[]byte) []byte {
	t.Helper()
	provider := "apple"
	hdr := &WidevineCencHeader{KeyId: keyIDs, Provider: &provider}
	b, err := proto.Marshal(hdr)
	if err != nil {
		t.Fatal(err)
	}
	return append(make([]byte, 32), b...)
}

func newTestCDM(t *testing.T) (*CDM, *rsa.PrivateKey) {
	t.Helper()
	keyPEM, cid, key := testIdentity(t)
	c, err := NewCDM(keyPEM, cid, initData(t, []byte("0123456789abcdef")))
	if err != nil {
		t.Fatal(err)
	}
	return c, key
}

func TestNewCDMRejectsBadInput(t *testing.T) {
	keyPEM, cid, key := testIdentity(t)
	good := initData(t, []byte("0123456789abcdef"))
	pkcs8, _ := x509.MarshalPKCS8PrivateKey(key)
	ecKey := pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: []byte("not a key")})

	for name, c := range map[string]struct {
		key  string
		init []byte
		ok   bool
	}{
		"valid PKCS#1":     {keyPEM, good, true},
		"valid PKCS#8":     {string(pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: pkcs8})), good, true},
		"no PEM":           {"garbage", good, false},
		"unparsable key":   {string(ecKey), good, false},
		"short init data":  {keyPEM, make([]byte, 31), false},
		"empty init data":  {keyPEM, nil, false},
		"corrupt protobuf": {keyPEM, append(make([]byte, 32), 0xFF, 0xFF, 0xFF), false},
	} {
		got, err := NewCDM(c.key, cid, c.init)
		if (err == nil) != c.ok {
			t.Errorf("%s: err = %v, want ok=%v", name, err, c.ok)
		}
		if c.ok && (got == nil || got.privateKey == nil) {
			t.Errorf("%s: no CDM returned", name)
		}
	}
}

func TestNewDefaultCDMUsesTheSelectedIdentity(t *testing.T) {
	keyPEM, cid, _ := testIdentity(t)
	prevKey, prevCID := DefaultPrivateKey, DefaultClientID
	t.Cleanup(func() { DefaultPrivateKey, DefaultClientID = prevKey, prevCID })
	DefaultPrivateKey, DefaultClientID = keyPEM, cid
	if _, err := NewDefaultCDM(initData(t, []byte("0123456789abcdef"))); err != nil {
		t.Fatal(err)
	}
	DefaultPrivateKey = ""
	if _, err := NewDefaultCDM(initData(t, []byte("0123456789abcdef"))); err == nil {
		t.Error("with no identity loaded a CDM must not be created")
	}
}

func TestSessionIDShapeAndUniqueness(t *testing.T) {
	a, _ := newTestCDM(t)
	b, _ := newTestCDM(t)
	if a.sessionID == b.sessionID {
		t.Error("two CDMs must not share a session id")
	}
	if a.sessionID[16] != '0' || a.sessionID[17] != '1' {
		t.Errorf("session id layout = %q", a.sessionID[:])
	}
	for _, ch := range a.sessionID[:16] {
		if !(ch >= '0' && ch <= '9' || ch >= 'A' && ch <= 'F') {
			t.Fatalf("session id %q has a non-hex character", a.sessionID[:16])
		}
	}
}

func TestGetLicenseRequestIsSignedAndComplete(t *testing.T) {
	c, key := newTestCDM(t)
	raw, err := c.GetLicenseRequest()
	if err != nil {
		t.Fatal(err)
	}
	var req SignedLicenseRequest
	if err := proto.Unmarshal(raw, &req); err != nil {
		t.Fatal(err)
	}
	if req.GetType() != SignedLicenseRequest_LICENSE_REQUEST || req.Msg == nil {
		t.Fatalf("request = %+v", &req)
	}
	msg := req.Msg
	if msg.GetType() != LicenseRequest_NEW || msg.GetRequestTime() == 0 || msg.GetProtocolVersion() != ProtocolVersion_CURRENT {
		t.Errorf("msg header = %+v", msg)
	}
	if len(msg.ContentId.CencId.RequestId) != 32 || string(msg.ContentId.CencId.RequestId) != string(c.sessionID[:]) {
		t.Errorf("request id = %q", msg.ContentId.CencId.RequestId)
	}
	if got := msg.ContentId.CencId.Pssh.KeyId; len(got) != 1 || string(got[0]) != "0123456789abcdef" {
		t.Errorf("pssh key ids = %q", got)
	}
	if msg.ClientId == nil || msg.EncryptedClientId != nil {
		t.Error("without privacy mode the client id travels in the clear")
	}
	signed, _ := proto.Marshal(msg)
	h := sha1.Sum(signed)
	if err := rsa.VerifyPSS(&key.PublicKey, crypto.SHA1, h[:], req.Signature, &rsa.PSSOptions{SaltLength: rsa.PSSSaltLengthEqualsHash}); err != nil {
		t.Errorf("the request signature must verify against the device key: %v", err)
	}
}

func TestGetLicenseRequestRejectsACorruptClientID(t *testing.T) {
	keyPEM, _, _ := testIdentity(t)
	c, err := NewCDM(keyPEM, []byte{0xFF, 0xFF, 0xFF}, initData(t, []byte("0123456789abcdef")))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := c.GetLicenseRequest(); err == nil {
		t.Error("a client id that is not a ClientIdentification must be an error")
	}
}

func TestPrivacyModeEncryptsTheClientID(t *testing.T) {
	c, _ := newTestCDM(t)
	c.privacyMode = true
	if _, err := c.GetLicenseRequest(); err == nil {
		t.Fatal("privacy mode without a service certificate must be an error")
	}
	service, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		t.Fatal(err)
	}
	serviceID := "service.example"
	c.signedDeviceCertificate = &SignedDeviceCertificate{XDeviceCertificate: &DeviceCertificate{
		PublicKey: x509.MarshalPKCS1PublicKey(&service.PublicKey), ServiceId: []byte(serviceID), SerialNumber: []byte{1, 2, 3},
	}}
	raw, err := c.GetLicenseRequest()
	if err != nil {
		t.Fatal(err)
	}
	var req SignedLicenseRequest
	proto.Unmarshal(raw, &req)
	enc := req.Msg.EncryptedClientId
	if req.Msg.ClientId != nil || enc == nil || enc.GetServiceId() != serviceID || len(enc.EncryptedClientIdIv) != 16 {
		t.Fatalf("encrypted client id = %+v (clear id present: %v)", enc, req.Msg.ClientId != nil)
	}
	privKey, err := rsa.DecryptOAEP(sha1.New(), nil, service, enc.EncryptedPrivacyKey, nil)
	if err != nil {
		t.Fatalf("the privacy key must be wrapped for the service certificate: %v", err)
	}
	block, _ := aes.NewCipher(privKey)
	plain := make([]byte, len(enc.EncryptedClientId))
	cipher.NewCBCDecrypter(block, enc.EncryptedClientIdIv).CryptBlocks(plain, enc.EncryptedClientId)
	_, cid, _ := testIdentity(t)
	if string(plain[:len(cid)]) != string(cid) {
		t.Error("the client id must decrypt back to the original")
	}

	c.signedDeviceCertificate.XDeviceCertificate.PublicKey = []byte("junk")
	if _, err := c.GetLicenseRequest(); err == nil {
		t.Error("an unparsable service key must be an error")
	}
}

// serverResponse plays the licence server: it wraps a fresh session key for the device key, derives the content
// key encryption key the same way the client does from the request, and encrypts each content key.
func serverResponse(t *testing.T, deviceKey *rsa.PrivateKey, request []byte, keys []*License_KeyContainer, mutate func(*SignedLicense)) []byte {
	t.Helper()
	var req SignedLicenseRequest
	if err := proto.Unmarshal(request, &req); err != nil {
		t.Fatal(err)
	}
	reqMsg, _ := proto.Marshal(req.Msg)
	sessionKey := make([]byte, 16)
	rand.Read(sessionKey)
	wrapped, err := rsa.EncryptOAEP(sha1.New(), rand.Reader, &deviceKey.PublicKey, sessionKey, nil)
	if err != nil {
		t.Fatal(err)
	}
	block, _ := aes.NewCipher(sessionKey)
	ctx := append([]byte{1, 'E', 'N', 'C', 'R', 'Y', 'P', 'T', 'I', 'O', 'N', 0}, reqMsg...)
	ctx = append(ctx, 0, 0, 0, 0x80)
	encKey, err := cmac.Sum(ctx, block, block.BlockSize())
	if err != nil {
		t.Fatal(err)
	}
	encBlock, _ := aes.NewCipher(encKey)
	lic := &License{}
	for _, in := range keys {
		k := proto.Clone(in).(*License_KeyContainer)
		padded := append([]byte{}, k.Key...)
		if !testNoPad {
			pad := 16 - len(k.Key)%16
			padded = append(padded, make([]byte, pad)...)
			for j := len(k.Key); j < len(padded); j++ {
				padded[j] = byte(pad)
			}
		}
		enc := make([]byte, len(padded))
		cipher.NewCBCEncrypter(encBlock, k.Iv).CryptBlocks(enc, padded)
		k.Key = enc
		lic.Key = append(lic.Key, k)
	}
	signed := &SignedLicense{Msg: lic, SessionKey: wrapped}
	if mutate != nil {
		mutate(signed)
	}
	out, err := proto.Marshal(signed)
	if err != nil {
		t.Fatal(err)
	}
	return out
}

// testNoPad makes serverResponse encrypt the key bytes as given (a whole number of blocks), so a test can
// plant a padding byte that the client must reject.
var testNoPad bool

func keyContainer(id string, typ License_KeyContainer_KeyType, value []byte) *License_KeyContainer {
	iv := make([]byte, 16)
	rand.Read(iv)
	return &License_KeyContainer{Id: []byte(id), Iv: iv, Key: value, Type: &typ}
}

func TestGetLicenseKeysDecryptsContentKeys(t *testing.T) {
	c, key := newTestCDM(t)
	request, err := c.GetLicenseRequest()
	if err != nil {
		t.Fatal(err)
	}
	content := []byte("0123456789ABCDEF")
	resp := serverResponse(t, key, request, []*License_KeyContainer{
		keyContainer("kid-1", License_KeyContainer_CONTENT, content),
		keyContainer("kid-2", License_KeyContainer_SIGNING, []byte("short")),
	}, nil)
	keys, err := c.GetLicenseKeys(request, resp)
	if err != nil {
		t.Fatal(err)
	}
	if len(keys) != 2 || string(keys[0].ID) != "kid-1" || keys[0].Type != License_KeyContainer_CONTENT || string(keys[0].Value) != string(content) {
		t.Fatalf("keys = %+v", keys)
	}
	if string(keys[1].Value) != "short" || keys[1].Type != License_KeyContainer_SIGNING {
		t.Errorf("padding of a short key must be removed, got %q", keys[1].Value)
	}
}

func TestGetLicenseKeysRejectsHostileResponses(t *testing.T) {
	c, key := newTestCDM(t)
	request, _ := c.GetLicenseRequest()
	other, _ := rsa.GenerateKey(rand.Reader, 2048)
	good := []*License_KeyContainer{keyContainer("k", License_KeyContainer_CONTENT, []byte("0123456789ABCDEF"))}
	cases := map[string][]byte{
		"not a protobuf":       {0xFF, 0xFF, 0xFF, 0xFF},
		"wrong session key":    serverResponse(t, other, request, good, nil),
		"no licence message":   serverResponse(t, key, request, good, func(s *SignedLicense) { s.Msg = nil }),
		"nil key type":         serverResponse(t, key, request, good, func(s *SignedLicense) { s.Msg.Key[0].Type = nil }),
		"short IV":             serverResponse(t, key, request, good, func(s *SignedLicense) { s.Msg.Key[0].Iv = []byte{1, 2, 3} }),
		"empty key":            serverResponse(t, key, request, good, func(s *SignedLicense) { s.Msg.Key[0].Key = nil }),
		"key not whole blocks": serverResponse(t, key, request, good, func(s *SignedLicense) { s.Msg.Key[0].Key = []byte("seventeen bytes!!") }),
	}
	for name, resp := range cases {
		keys, err := c.GetLicenseKeys(request, resp)
		if err == nil {
			t.Errorf("%s: want an error, got keys %+v", name, keys)
		}
	}
	testNoPad = true
	defer func() { testNoPad = false }()
	badPad := append(bytesRepeat(0xAA, 15), 0xFF) // the last byte claims 255 bytes of padding in a 16-byte key
	resp := serverResponse(t, key, request, []*License_KeyContainer{keyContainer("k", License_KeyContainer_CONTENT, badPad)}, nil)
	if _, err := c.GetLicenseKeys(request, resp); err == nil {
		t.Error("padding longer than the key must be an error")
	}
	testNoPad = false
	if _, err := c.GetLicenseKeys([]byte{0xFF, 0xFF, 0xFF}, serverResponse(t, key, request, good, nil)); err == nil {
		t.Error("an unparsable request must be an error")
	}
}

func bytesRepeat(b byte, n int) []byte {
	out := make([]byte, n)
	for i := range out {
		out[i] = b
	}
	return out
}
