package aacstream

import (
	"bytes"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rsa"
	"crypto/sha1"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"encoding/pem"
	"errors"
	"io"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/aead/cmac"
	"github.com/itouakirai/mp4ff/mp4"
	"google.golang.org/protobuf/proto"

	wv "engine/utils/aacstream/cdm"
)

var (
	radioTestKey  = []byte("content-key-0001")
	radioTestIV   = []byte("0123456789abcdef")
	radioTestPSSH = base64.StdEncoding.EncodeToString(append(make([]byte, 32), mustMarshalPssh()...))
)

func mustMarshalPssh() []byte {
	b, err := proto.Marshal(&wv.WidevineCencHeader{KeyId: [][]byte{[]byte("kid-kid-kid-kid-")}})
	if err != nil {
		panic(err)
	}
	return b
}

type rtFunc func(*http.Request) (*http.Response, error)

func (f rtFunc) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func resp(code int, body []byte) *http.Response {
	return &http.Response{StatusCode: code, Body: io.NopCloser(bytes.NewReader(body)), Header: http.Header{}}
}

// fakeRadioNet serves every radio request from routes keyed by host+path; nothing leaves the process.
func fakeRadioNet(t *testing.T, handler func(*http.Request) (*http.Response, error)) {
	t.Helper()
	prev := radioHTTP.Transport
	radioHTTP.Transport = rtFunc(handler)
	t.Cleanup(func() { radioHTTP.Transport = prev })
}

// licenseFor answers a key request the way a Widevine licence server does, for the engine's own device key.
func licenseFor(t *testing.T, req *http.Request, key []byte) []byte {
	t.Helper()
	var body struct {
		Challenge, URI, Event string
		KeySystem             string `json:"key-system"`
	}
	if err := json.NewDecoder(req.Body).Decode(&body); err != nil {
		t.Errorf("licence request: %v", err)
	}
	if body.Event != "beats1" || body.KeySystem != "com.widevine.alpha" || !strings.HasPrefix(body.URI, "data:") {
		t.Errorf("licence request body = %+v", body)
	}
	challenge, _ := base64.StdEncoding.DecodeString(body.Challenge)
	var signed wv.SignedLicenseRequest
	if err := proto.Unmarshal(challenge, &signed); err != nil {
		t.Errorf("challenge: %v", err)
	}
	msg, _ := proto.Marshal(signed.Msg)
	block, _ := pem.Decode([]byte(wv.DefaultPrivateKey))
	priv, err := x509.ParsePKCS1PrivateKey(block.Bytes)
	if err != nil {
		k8, err8 := x509.ParsePKCS8PrivateKey(block.Bytes)
		if err8 != nil {
			t.Fatal(err)
		}
		priv = k8.(*rsa.PrivateKey)
	}
	sessionKey := []byte("session-key-1234")
	wrapped, err := rsa.EncryptOAEP(sha1.New(), strings.NewReader(strings.Repeat("r", 64)), &priv.PublicKey, sessionKey, nil)
	if err != nil {
		t.Fatal(err)
	}
	sb, _ := aes.NewCipher(sessionKey)
	derive := append([]byte{1, 'E', 'N', 'C', 'R', 'Y', 'P', 'T', 'I', 'O', 'N', 0}, msg...)
	derive = append(derive, 0, 0, 0, 0x80)
	encKey, _ := cmac.Sum(derive, sb, sb.BlockSize())
	eb, _ := aes.NewCipher(encKey)
	padded := append(append([]byte{}, key...), bytes.Repeat([]byte{16}, 16)...)
	out := make([]byte, len(padded))
	cipher.NewCBCEncrypter(eb, radioTestIV).CryptBlocks(out, padded)
	kt := wv.License_KeyContainer_CONTENT
	lic, _ := proto.MarshalOptions{AllowPartial: true}.Marshal(&wv.SignedLicense{
		SessionKey: wrapped,
		Msg:        &wv.License{Key: []*wv.License_KeyContainer{{Type: &kt, Iv: radioTestIV, Key: out}}},
	})
	b, _ := json.Marshal(map[string]any{"license": base64.StdEncoding.EncodeToString(lic)})
	return b
}

// protectedAAC builds a cbcs-protected init segment and one media segment of n known samples.
func protectedAAC(t *testing.T, n int) (initSeg, media []byte, plain [][]byte) {
	t.Helper()
	init := mp4.CreateEmptyInit()
	init.AddEmptyTrack(48000, "audio", "und")
	if err := init.Moov.Trak.SetAACDescriptor(2, 48000); err != nil {
		t.Fatal(err)
	}
	var kid mp4.UUID = []byte("kid-kid-kid-kid-")
	ipd, err := mp4.InitProtect(init, radioTestKey, radioTestIV, "cbcs", kid, nil)
	if err != nil {
		t.Fatal(err)
	}
	var ib bytes.Buffer
	if err := init.Encode(&ib); err != nil {
		t.Fatal(err)
	}
	frag, err := mp4.CreateFragment(1, 1)
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i < n; i++ {
		data := bytes.Repeat([]byte{byte('a' + i)}, 48)
		plain = append(plain, append([]byte{}, data...))
		frag.AddFullSample(mp4.FullSample{Sample: mp4.Sample{Flags: mp4.SyncSampleFlags, Dur: 1024, Size: 48}, DecodeTime: uint64(i * 1024), Data: data})
	}
	if err := mp4.EncryptFragment(frag, radioTestKey, radioTestIV, ipd); err != nil {
		t.Fatal(err)
	}
	var mb bytes.Buffer
	if err := frag.Encode(&mb); err != nil {
		t.Fatal(err)
	}
	return ib.Bytes(), mb.Bytes(), plain
}

// adtsPayloads splits an ADTS stream (7-byte headers) back into its frames.
func adtsPayloads(t *testing.T, b []byte) [][]byte {
	t.Helper()
	var out [][]byte
	for len(b) > 0 {
		if len(b) < 7 || b[0] != 0xFF || b[1]&0xF0 != 0xF0 {
			t.Fatalf("not an ADTS header: % x", b[:min(len(b), 7)])
		}
		n := int(b[3]&3)<<11 | int(b[4])<<3 | int(b[5])>>5
		if n < 7 || n > len(b) {
			t.Fatalf("bad ADTS length %d of %d", n, len(b))
		}
		out = append(out, b[7:n])
		b = b[n:]
	}
	return out
}

func radioMediaText(seq int, names []string) string {
	s := "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:" + itoa(seq) + "\n" +
		`#EXT-X-KEY:METHOD=SAMPLE-AES,URI="data:text/plain;base64,` + radioTestPSSH + `",KEYFORMAT="urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed"` + "\n" +
		`#EXT-X-MAP:URI="init.mp4"` + "\n"
	for _, n := range names {
		s += "#EXTINF:6.0,\n" + n + "\n"
	}
	return s
}

func itoa(i int) string { b, _ := json.Marshal(i); return string(b) }

// quickRetries shortens the pause before a failed request is made again.
func quickRetries(t *testing.T) {
	prev := radioRetryDelay
	radioRetryDelay = time.Millisecond
	t.Cleanup(func() { radioRetryDelay = prev })
}

func TestParseRadioMedia(t *testing.T) {
	base, _ := url.Parse("https://cdn.example/live/var.m3u8")
	got := parseRadioMedia(base, radioMediaText(40, []string{"a.m4s", "https://other.example/b.m4s"}))
	if len(got) != 2 {
		t.Fatalf("segments = %+v", got)
	}
	a, b := got[0], got[1]
	if a.seq != 40 || b.seq != 41 || a.uri != "https://cdn.example/live/a.m4s" || b.uri != "https://other.example/b.m4s" {
		t.Errorf("sequence/uri: %+v %+v", a, b)
	}
	if a.initURI != "https://cdn.example/live/init.mp4" || a.pssh != radioTestPSSH || a.duration != 6 || !strings.HasPrefix(a.keyURI, "data:text/plain;") {
		t.Errorf("segment state: %+v", a)
	}
	if segs := parseRadioMedia(base, "#EXTM3U\n#EXTINF:6,\na.m4s\n"); len(segs) != 0 {
		t.Errorf("segments without a media sequence cannot be ordered: %+v", segs)
	}
}

// radioSite is a whole station: play/assets, master, variant, init, segments and the key server.
type radioSite struct {
	mu       sync.Mutex
	init     []byte
	media    []byte
	licences int
	variant  []func() *http.Response // successive answers; the last repeats
	override map[string]*http.Response
}

func (s *radioSite) serve(t *testing.T) {
	fakeRadioNet(t, func(r *http.Request) (*http.Response, error) {
		s.mu.Lock()
		defer s.mu.Unlock()
		if o, ok := s.override[r.URL.Path]; ok {
			body, _ := io.ReadAll(o.Body)
			o.Body = io.NopCloser(bytes.NewReader(body)) // a retried request gets the same answer
			return resp(o.StatusCode, body), nil
		}
		switch r.URL.Path {
		case "/v1/play/assets":
			q := r.URL.Query()
			if r.Header.Get("Authorization") != "Bearer tok" || r.Header.Get("Media-User-Token") != "mut" || q.Get("stationHash") != "hash" || q.Get("id") != "ra.1" {
				t.Errorf("assets request: %v %v", r.URL, r.Header)
			}
			return resp(200, []byte(`{"results":{"assets":[{"url":"https://cdn.example/live/master.m3u8","keyServerUrl":"https://keys.example/key"}]}}`)), nil
		case "/live/master.m3u8":
			return resp(200, []byte("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nvar.m3u8\n")), nil
		case "/live/var.m3u8":
			f := s.variant[0]
			if len(s.variant) > 1 {
				s.variant = s.variant[1:]
			}
			return f(), nil
		case "/live/init.mp4":
			return resp(200, s.init), nil
		case "/key":
			s.licences++
			return resp(200, licenseFor(t, r, radioTestKey)), nil
		default:
			return resp(200, s.media), nil
		}
	})
}

func TestRadioStreamDecryptsTheLiveEdgeToADTS(t *testing.T) {
	quietLog(t)
	quickRetries(t)
	initSeg, media, plain := protectedAAC(t, 3)
	site := &radioSite{init: initSeg, media: media, variant: []func() *http.Response{
		func() *http.Response {
			return resp(200, []byte(radioMediaText(10, []string{"s10", "s11", "s12", "s13", "s14"})))
		},
		func() *http.Response { return resp(503, nil) },
	}}
	site.serve(t)

	rs, err := StartRadio(context.Background(), "ra.1", "hash", "tok", "mut")
	if err != nil {
		t.Fatal(err)
	}
	defer rs.Close()
	got, err := io.ReadAll(rs)
	if err == nil || !strings.Contains(err.Error(), "HTTP 503") {
		t.Fatalf("a failing playlist refresh must surface: %v", err)
	}
	frames := adtsPayloads(t, got)
	// three segments behind the live edge, three samples each
	if len(frames) != 9 {
		t.Fatalf("frames = %d, want 9", len(frames))
	}
	for i, f := range frames {
		if !bytes.Equal(f, plain[i%3]) {
			t.Fatalf("frame %d is not the clear sample", i)
		}
	}
	if site.licences != 1 {
		t.Errorf("an unchanged key line must be licensed once, got %d", site.licences)
	}
	if rs.Size() != -1 {
		t.Error("a live stream has no size")
	}
	if pos, err := rs.Seek(0, io.SeekCurrent); err != nil || pos != int64(len(got)) {
		t.Errorf("tell = %d, %v", pos, err)
	}
	if _, err := rs.Seek(int64(len(got)), io.SeekStart); err != nil {
		t.Errorf("seek to the current position: %v", err)
	}
	if _, err := rs.Seek(0, io.SeekStart); err == nil {
		t.Error("a live stream must refuse to seek backwards")
	}
}

func TestRadioStreamAbortUnblocksAReader(t *testing.T) {
	quietLog(t)
	rs := &RadioStream{cancel: func() {}}
	rs.cond = sync.NewCond(&rs.mu)
	done := make(chan error, 1)
	go func() {
		_, err := rs.Read(make([]byte, 8))
		done <- err
	}()
	rs.Abort()
	if err := <-done; !errors.Is(err, io.EOF) {
		t.Fatalf("Read after Abort = %v", err)
	}
}

func TestStartRadioAssetFailures(t *testing.T) {
	for name, c := range map[string]struct {
		code int
		body string
		err  error
	}{
		"http error": {403, "", nil},
		"not json":   {200, "nope", nil},
		"no assets":  {200, `{"results":{"assets":[]}}`, nil},
		"transport":  {0, "", errors.New("down")},
	} {
		fakeRadioNet(t, func(*http.Request) (*http.Response, error) {
			if c.err != nil {
				return nil, c.err
			}
			return resp(c.code, []byte(c.body)), nil
		})
		if rs, err := StartRadio(context.Background(), "ra.1", "", "tok", "mut"); err == nil || rs != nil {
			t.Errorf("%s: stream started", name)
		}
	}
}

func TestRadioStreamFailuresReachTheReader(t *testing.T) {
	quietLog(t)
	quickRetries(t)
	initSeg, media, _ := protectedAAC(t, 1)
	ok := func() *http.Response { return resp(200, []byte(radioMediaText(1, []string{"s1"}))) }
	text := func(s string) []func() *http.Response {
		return []func() *http.Response{func() *http.Response { return resp(200, []byte(s)) }}
	}
	keyAnswer := func(s string) map[string]*http.Response {
		return map[string]*http.Response{"/key": resp(200, []byte(s))}
	}
	for name, c := range map[string]struct {
		variant  []func() *http.Response
		override map[string]*http.Response
		want     string
	}{
		"master unavailable":  {nil, map[string]*http.Response{"/live/master.m3u8": resp(404, nil)}, "HTTP 404"},
		"no variant":          {nil, map[string]*http.Response{"/live/master.m3u8": resp(200, []byte("#EXTM3U\n"))}, "no variant"},
		"empty playlist":      {text("#EXTM3U\n"), nil, "empty playlist"},
		"no key line":         {text("#EXT-X-MEDIA-SEQUENCE:1\n#EXTINF:6,\ns1\n"), nil, "without a Widevine key"},
		"licence refused":     {[]func() *http.Response{ok}, keyAnswer(`{"errorCode":-1021}`), "code -1021"},
		"licence not base64":  {[]func() *http.Response{ok}, keyAnswer(`{"license":"!!"}`), "illegal base64"},
		"licence garbage":     {[]func() *http.Response{ok}, keyAnswer(`{"license":"////"}`), "radio licence"},
		"init unavailable":    {[]func() *http.Response{ok}, map[string]*http.Response{"/live/init.mp4": resp(500, nil)}, "HTTP 500"},
		"segment unavailable": {[]func() *http.Response{ok}, map[string]*http.Response{"/live/s1": resp(500, nil)}, "HTTP 500"},
		"segment corrupt":     {[]func() *http.Response{ok}, map[string]*http.Response{"/live/s1": resp(200, []byte("garbage-garbage"))}, "radio decrypt"},
	} {
		site := &radioSite{init: initSeg, media: media, variant: c.variant, override: c.override}
		site.serve(t)
		rs, err := StartRadio(context.Background(), "ra.1", "hash", "tok", "mut")
		if err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		_, err = io.ReadAll(rs)
		if err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("%s: err = %v, want %q", name, err, c.want)
		}
		rs.Close()
	}
}

func TestRadioKeyRejectsABadPSSH(t *testing.T) {
	for _, p := range []string{"!!!", base64.StdEncoding.EncodeToString([]byte("short"))} {
		if _, err := radioKey(context.Background(), "https://keys.example/key", p, "u", "t", "m"); err == nil {
			t.Errorf("pssh %q accepted", p)
		}
	}
}

func TestDecryptToADTSRejectsNonMP4(t *testing.T) {
	if err := decryptToADTS(context.Background(), strings.NewReader("not an mp4 stream"), radioTestKey, io.Discard); err == nil {
		t.Fatal("garbage accepted")
	}
}
