package wv

import (
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha1"
	"crypto/x509"
	"encoding/base64"
	"encoding/hex"
	"encoding/pem"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/aead/cmac"
	"github.com/go-resty/resty/v2"
	"google.golang.org/protobuf/proto"

	cdm "engine/utils/aacstream/cdm"
)

// useGeneratedIdentity makes the package-level default device identity a freshly generated one.
func useGeneratedIdentity(t *testing.T) *rsa.PrivateKey {
	t.Helper()
	t.Setenv("ADAM_ADAMPLAY_DIR", t.TempDir())
	t.Setenv("ADAM_GENERATE_IDENTITY", "1")
	prevKey, prevCID := cdm.DefaultPrivateKey, cdm.DefaultClientID
	t.Cleanup(func() { cdm.DefaultPrivateKey, cdm.DefaultClientID = prevKey, prevCID })
	(&Key{}).CdmInit()
	block, _ := pem.Decode([]byte(cdm.DefaultPrivateKey))
	if block == nil {
		t.Fatal("CdmInit selected no identity")
	}
	key, err := x509.ParsePKCS1PrivateKey(block.Bytes)
	if err != nil {
		t.Fatalf("CdmInit must select a generated RSA identity: %v", err)
	}
	return key
}

func pssh(t *testing.T, keyID []byte) string {
	t.Helper()
	provider := "apple"
	b, err := proto.Marshal(&cdm.WidevineCencHeader{KeyId: [][]byte{keyID}, Provider: &provider})
	if err != nil {
		t.Fatal(err)
	}
	return base64.StdEncoding.EncodeToString(append(make([]byte, 32), b...))
}

// licenseFor plays the licence server for one content key.
func licenseFor(t *testing.T, device *rsa.PrivateKey, request, content []byte) []byte {
	t.Helper()
	var req cdm.SignedLicenseRequest
	if err := proto.Unmarshal(request, &req); err != nil {
		t.Fatal(err)
	}
	reqMsg, _ := proto.Marshal(req.Msg)
	sessionKey := make([]byte, 16)
	rand.Read(sessionKey)
	wrapped, err := rsa.EncryptOAEP(sha1.New(), rand.Reader, &device.PublicKey, sessionKey, nil)
	if err != nil {
		t.Fatal(err)
	}
	block, _ := aes.NewCipher(sessionKey)
	ctx := append([]byte{1, 'E', 'N', 'C', 'R', 'Y', 'P', 'T', 'I', 'O', 'N', 0}, reqMsg...)
	ctx = append(ctx, 0, 0, 0, 0x80)
	encKey, _ := cmac.Sum(ctx, block, block.BlockSize())
	encBlock, _ := aes.NewCipher(encKey)
	padded := append(append([]byte{}, content...), make([]byte, 16)...)
	for i := len(content); i < len(padded); i++ {
		padded[i] = 16
	}
	iv := make([]byte, 16)
	rand.Read(iv)
	enc := make([]byte, len(padded))
	cipher.NewCBCEncrypter(encBlock, iv).CryptBlocks(enc, padded)
	typ := cdm.License_KeyContainer_CONTENT
	out, err := proto.Marshal(&cdm.SignedLicense{
		Msg:        &cdm.License{Key: []*cdm.License_KeyContainer{{Id: []byte("kid"), Iv: iv, Key: enc, Type: &typ}}},
		SessionKey: wrapped,
	})
	if err != nil {
		t.Fatal(err)
	}
	return out
}

func TestGetKeyRejectsBadInit(t *testing.T) {
	useGeneratedIdentity(t)
	k := &Key{ReqCli: resty.New()}
	if _, _, _, err := k.GetKey(context.Background(), "http://unused", "%%%not base64", nil); err == nil {
		t.Error("an undecodable PSSH must be an error")
	}
	if _, _, _, err := k.GetKey(context.Background(), "http://unused", base64.StdEncoding.EncodeToString([]byte("tiny")), nil); err == nil {
		t.Error("a PSSH that is too short must be an error")
	}
}

func TestGetKeyUsesTheHooksAndReturnsTheContentKey(t *testing.T) {
	device := useGeneratedIdentity(t)
	content := []byte("0123456789ABCDEF")
	var sent []byte
	k := &Key{
		ReqCli: resty.New(),
		BeforeRequest: func(_ *resty.Client, _ context.Context, url string, body []byte) (*resty.Response, error) {
			if url != "https://license.example/acquire" {
				t.Errorf("url = %q", url)
			}
			sent = body
			return &resty.Response{}, nil
		},
		AfterRequest: func(*resty.Response) ([]byte, []byte, error) {
			return licenseFor(t, device, sent, content), []byte("iv-from-server!!"), nil
		},
	}
	command, key, iv, err := k.GetKey(context.Background(), "https://license.example/acquire", pssh(t, []byte("0123456789abcdef")), nil)
	if err != nil {
		t.Fatal(err)
	}
	if string(key) != string(content) || command != hex.EncodeToString(content) || string(iv) != "iv-from-server!!" {
		t.Errorf("command=%q key=%q iv=%q", command, key, iv)
	}
}

func TestGetKeyPostsTheRequestWithoutHooks(t *testing.T) {
	device := useGeneratedIdentity(t)
	content := []byte("FEDCBA9876543210")
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		if r.Method != http.MethodPost || len(body) == 0 {
			t.Errorf("method=%s body=%d bytes", r.Method, len(body))
		}
		w.Write(licenseFor(t, device, body, content))
	}))
	defer srv.Close()
	k := &Key{ReqCli: resty.New()}
	_, key, iv, err := k.GetKey(context.Background(), srv.URL, pssh(t, []byte("0123456789abcdef")), nil)
	if err != nil || string(key) != string(content) || len(iv) != 16 {
		t.Fatalf("key=%q iv=%x err=%v", key, iv, err)
	}
}

func TestGetKeyPropagatesServerAndHookFailures(t *testing.T) {
	useGeneratedIdentity(t)
	p := pssh(t, []byte("0123456789abcdef"))
	boom := errors.New("network down")

	k := &Key{ReqCli: resty.New(), BeforeRequest: func(*resty.Client, context.Context, string, []byte) (*resty.Response, error) { return nil, boom }}
	if _, _, _, err := k.GetKey(context.Background(), "x", p, nil); !errors.Is(err, boom) {
		t.Errorf("a failed request must be reported, got %v", err)
	}

	k = &Key{ReqCli: resty.New(),
		BeforeRequest: func(*resty.Client, context.Context, string, []byte) (*resty.Response, error) {
			return &resty.Response{}, nil
		},
		AfterRequest: func(*resty.Response) ([]byte, []byte, error) { return nil, nil, boom }}
	if _, _, _, err := k.GetKey(context.Background(), "x", p, nil); !errors.Is(err, boom) {
		t.Errorf("a failing AfterRequest must be reported, got %v", err)
	}

	k.AfterRequest = func(*resty.Response) ([]byte, []byte, error) { return []byte{0xFF, 0xFF, 0xFF}, nil, nil }
	if _, _, _, err := k.GetKey(context.Background(), "x", p, nil); err == nil || !strings.Contains(err.Error(), "parse license keys") {
		t.Errorf("a garbage licence must be reported as unparsable, got %v", err)
	}
}
