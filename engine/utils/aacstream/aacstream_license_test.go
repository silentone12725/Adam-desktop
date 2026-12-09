package aacstream

import (
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha1"
	"crypto/tls"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"encoding/pem"
	"errors"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/aead/cmac"
	"google.golang.org/protobuf/proto"

	wv "engine/utils/aacstream/cdm"
)

var testContentKey = []byte("0123456789ABCDEF")

// licenseServer stands in for play.itunes.apple.com. It answers acquireWebPlaybackLicense with a real Widevine
// licence for testContentKey (or an error body), counts the requests, and is wired in through licenseTransport.
type licenseServer struct {
	hits  atomic.Int32
	mode  atomic.Value // "ok" | "refuse" | "junk"
	delay time.Duration
	idDir string
}

func newLicenseServer(t *testing.T) *licenseServer {
	t.Helper()
	ls := &licenseServer{idDir: t.TempDir(), delay: 0}
	ls.mode.Store("ok")
	t.Setenv("ADAM_ADAMPLAY_DIR", ls.idDir)
	t.Setenv("ADAM_GENERATE_IDENTITY", "1")
	prevKey, prevCID := wv.DefaultPrivateKey, wv.DefaultClientID

	srv := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/WebObjects/MZPlay.woa/wa/acquireWebPlaybackLicense" {
			io.WriteString(w, "warmed") // WarmLicensePool's GET /
			return
		}
		ls.hits.Add(1)
		time.Sleep(ls.delay)
		if r.Header.Get("authorization") != "Bearer dev-token" || r.Header.Get("x-apple-music-user-token") != "user-token" {
			t.Errorf("auth headers = %v", r.Header)
		}
		var body struct {
			Challenge string `json:"challenge"`
			KeySystem string `json:"key-system"`
			AdamID    string `json:"adamId"`
			URI       string `json:"uri"`
		}
		json.NewDecoder(r.Body).Decode(&body)
		if body.KeySystem != "com.widevine.alpha" || body.AdamID != "adam-1" || body.URI == "" {
			t.Errorf("licence request body = %+v", body)
		}
		switch ls.mode.Load().(string) {
		case "refuse":
			io.WriteString(w, `{"errorCode":-1021,"status":7}`)
		case "junk":
			io.WriteString(w, `not json`)
		default:
			request, _ := base64.StdEncoding.DecodeString(body.Challenge)
			json.NewEncoder(w).Encode(map[string]any{"license": base64.StdEncoding.EncodeToString(ls.license(t, request))})
		}
	}))
	prevTransport := licenseTransport
	licenseTransport = &http.Transport{
		DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
			return (&net.Dialer{}).DialContext(ctx, "tcp", srv.Listener.Addr().String())
		},
		TLSClientConfig: &tls.Config{InsecureSkipVerify: true}, //nolint:gosec // loopback test server with a self-signed certificate
	}
	t.Cleanup(func() {
		srv.Close()
		licenseTransport = prevTransport
		wv.DefaultPrivateKey, wv.DefaultClientID = prevKey, prevCID
	})
	return ls
}

func (ls *licenseServer) license(t *testing.T, request []byte) []byte {
	t.Helper()
	pemBytes, err := os.ReadFile(filepath.Join(ls.idDir, "device_private_key"))
	if err != nil {
		t.Errorf("the generated identity was not persisted: %v", err)
		return nil
	}
	block, _ := pem.Decode(pemBytes)
	device, err := x509.ParsePKCS1PrivateKey(block.Bytes)
	if err != nil {
		t.Errorf("identity key: %v", err)
		return nil
	}
	var req wv.SignedLicenseRequest
	if err := proto.Unmarshal(request, &req); err != nil {
		t.Errorf("licence request is not a SignedLicenseRequest: %v", err)
		return nil
	}
	reqMsg, _ := proto.Marshal(req.Msg)
	sessionKey := make([]byte, 16)
	rand.Read(sessionKey)
	wrapped, _ := rsa.EncryptOAEP(sha1.New(), rand.Reader, &device.PublicKey, sessionKey, nil)
	block2, _ := aes.NewCipher(sessionKey)
	ctx := append([]byte{1, 'E', 'N', 'C', 'R', 'Y', 'P', 'T', 'I', 'O', 'N', 0}, reqMsg...)
	ctx = append(ctx, 0, 0, 0, 0x80)
	encKey, _ := cmac.Sum(ctx, block2, block2.BlockSize())
	encBlock, _ := aes.NewCipher(encKey)
	padded := append(append([]byte{}, testContentKey...), make([]byte, 16)...)
	for i := len(testContentKey); i < len(padded); i++ {
		padded[i] = 16
	}
	iv := make([]byte, 16)
	rand.Read(iv)
	enc := make([]byte, len(padded))
	cipher.NewCBCEncrypter(encBlock, iv).CryptBlocks(enc, padded)
	typ := wv.License_KeyContainer_CONTENT
	out, _ := proto.Marshal(&wv.SignedLicense{
		Msg:        &wv.License{Key: []*wv.License_KeyContainer{{Id: []byte("kid"), Iv: iv, Key: enc, Type: &typ}}},
		SessionKey: wrapped,
	})
	return out
}

func kid(seed byte) string { return base64.StdEncoding.EncodeToString(bytesOf(seed, 16)) }

func bytesOf(b byte, n int) []byte {
	out := make([]byte, n)
	for i := range out {
		out[i] = b
	}
	return out
}

func TestAcquireKeyFetchesCachesAndRefreshes(t *testing.T) {
	ls := newLicenseServer(t)
	k := kid(0x11)
	t.Cleanup(func() { InvalidateKey(k, "skd://a") })
	ctx := context.Background()

	got, err := AcquireKey(ctx, "adam-1", k, "skd://a", "dev-token", "user-token", false)
	if err != nil || string(got.Key) != string(testContentKey) || len(got.IV) != 16 {
		t.Fatalf("key=%q iv=%x err=%v", got.Key, got.IV, err)
	}
	if again, err := AcquireKey(ctx, "adam-1", k, "skd://a", "dev-token", "user-token", false); err != nil || string(again.Key) != string(got.Key) || ls.hits.Load() != 1 {
		t.Fatalf("a second open must come from the cache: hits=%d err=%v", ls.hits.Load(), err)
	}
	if _, err := AcquireKey(ctx, "adam-1", k, "skd://a", "dev-token", "user-token", true); err != nil || ls.hits.Load() != 2 {
		t.Fatalf("forceRefresh must bypass the cache: hits=%d err=%v", ls.hits.Load(), err)
	}
	InvalidateKey(k, "skd://a")
	if _, err := AcquireKey(ctx, "adam-1", k, "skd://a", "dev-token", "user-token", false); err != nil || ls.hits.Load() != 3 {
		t.Fatalf("an invalidated key must be fetched again: hits=%d err=%v", ls.hits.Load(), err)
	}
}

func TestAcquireKeyDoesNotCacheFailures(t *testing.T) {
	ls := newLicenseServer(t)
	k := kid(0x22)
	ls.mode.Store("refuse")
	_, err := AcquireKey(context.Background(), "adam-1", k, "skd://b", "dev-token", "user-token", false)
	if !errors.Is(err, ErrLicenceRefused) {
		t.Fatalf("a refused licence must be ErrLicenceRefused, got %v", err)
	}
	ls.mode.Store("junk")
	if _, err := AcquireKey(context.Background(), "adam-1", k, "skd://b", "dev-token", "user-token", false); err == nil {
		t.Fatal("an unparsable licence answer must be an error")
	}
	ls.mode.Store("ok")
	if got, err := AcquireKey(context.Background(), "adam-1", k, "skd://b", "dev-token", "user-token", false); err != nil || len(got.Key) == 0 {
		t.Fatalf("a failure must not be remembered: %v", err)
	}
	t.Cleanup(func() { InvalidateKey(k, "skd://b") })
	if _, err := AcquireKey(context.Background(), "adam-1", "%%%", "skd://b", "dev-token", "user-token", true); err == nil {
		t.Error("an undecodable key id must be an error")
	}
}

func TestAcquireKeyCollapsesConcurrentRequests(t *testing.T) {
	ls := newLicenseServer(t)
	ls.delay = 150 * time.Millisecond
	k := kid(0x33)
	t.Cleanup(func() { InvalidateKey(k, "skd://c") })
	var wg sync.WaitGroup
	results := make([]KeyAndIV, 4)
	for i := range results {
		wg.Add(1)
		go func() {
			defer wg.Done()
			r, err := AcquireKey(context.Background(), "adam-1", k, "skd://c", "dev-token", "user-token", false)
			if err != nil {
				t.Error(err)
			}
			results[i] = r
		}()
	}
	wg.Wait()
	if ls.hits.Load() != 1 {
		t.Errorf("four simultaneous opens of one track must ask Apple once, asked %d times", ls.hits.Load())
	}
	for i, r := range results {
		if string(r.Key) != string(testContentKey) {
			t.Errorf("caller %d got key %q", i, r.Key)
		}
	}
}

func TestAcquireKeyWaiterStopsWhenItsContextEnds(t *testing.T) {
	ls := newLicenseServer(t)
	ls.delay = 150 * time.Millisecond
	k := kid(0x44)
	t.Cleanup(func() { InvalidateKey(k, "skd://d") })
	leader := make(chan error, 1)
	go func() {
		_, err := AcquireKey(context.Background(), "adam-1", k, "skd://d", "dev-token", "user-token", false)
		leader <- err
	}()
	time.Sleep(40 * time.Millisecond) // let the leader register its flight
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Millisecond)
	defer cancel()
	if _, err := AcquireKey(ctx, "adam-1", k, "skd://d", "dev-token", "user-token", false); !errors.Is(err, context.DeadlineExceeded) {
		t.Errorf("a waiter must give up with its own context error, got %v", err)
	}
	if err := <-leader; err != nil {
		t.Errorf("the leader is unaffected: %v", err)
	}
}

func TestWarmLicensePoolDoesNotFailWithoutANetwork(t *testing.T) {
	newLicenseServer(t)
	WarmLicensePool(context.Background()) // reaches the fake server over the replaced transport
	prev := licenseTransport
	licenseTransport = &http.Transport{DialContext: func(context.Context, string, string) (net.Conn, error) { return nil, errors.New("offline") }}
	t.Cleanup(func() { licenseTransport = prev })
	WarmLicensePool(context.Background()) // an unreachable server is ignored
}

func TestRetryHelpers(t *testing.T) {
	cancelled, cancel := context.WithCancel(context.Background())
	cancel()
	if retryBackoff(cancelled, 0) {
		t.Error("retryBackoff must stop at once when the context is done")
	}
	if mvRetry(context.Background(), 2, 3) {
		t.Error("the last attempt is never retried")
	}
	if mvRetry(cancelled, 0, 3) {
		t.Error("a cancelled context is never retried")
	}
}
