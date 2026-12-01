package apple

import (
	"context"
	"errors"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"sync"
	"testing"
	"time"

	"engine/core/fairplay"
	"engine/core/hls"
	"engine/core/media"
	"engine/core/pipeline"
)

type roundTripFunc func(*http.Request) (*http.Response, error)

func (f roundTripFunc) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func fakeWebplayback(t *testing.T, h http.HandlerFunc) *[]*http.Request {
	t.Helper()
	var mu sync.Mutex
	var seen []*http.Request
	prev := webplaybackClient
	webplaybackClient = &http.Client{Timeout: time.Second, Transport: roundTripFunc(func(r *http.Request) (*http.Response, error) {
		mu.Lock()
		seen = append(seen, r)
		mu.Unlock()
		rec := httptest.NewRecorder()
		h(rec, r)
		return rec.Result(), nil
	})}
	t.Cleanup(func() { webplaybackClient = prev })
	return &seen
}

func TestAudioFormatFields(t *testing.T) {
	for _, c := range []struct {
		codec    pipeline.Codec
		bitRate  int
		channels int
		mime     string
	}{
		{pipeline.CodecAAC, 256_000, 2, `audio/mp4; codecs="mp4a.40.2"`},
		{pipeline.CodecALAC, 0, 2, `audio/mp4; codecs="alac"`},
		{pipeline.CodecAtmos, 768_000, 8, `audio/mp4; codecs="ec-3"`},
		{pipeline.Codec("unknown"), 0, 0, ""},
	} {
		br, ch, mime := audioFormatFields(c.codec, 44100)
		if br != c.bitRate || ch != c.channels || mime != c.mime {
			t.Errorf("%v: got %d/%d/%q", c.codec, br, ch, mime)
		}
	}
}

func TestFirstVideoVariantPrefersTheMastersEntry(t *testing.T) {
	m := &hls.Master{Variants: []hls.Variant{{URL: "u1", Codecs: "avc1", Resolution: "1920x1080", Bandwidth: 5}}}
	if v := firstVideoVariant(m, "u1", "ignored", "ignored"); v.Bandwidth != 5 || v.Codecs != "avc1" {
		t.Errorf("a listed variant must come from the master: %+v", v)
	}
	if v := firstVideoVariant(m, "unlisted", "hvc1", "3840x2160"); v.URL != "unlisted" || v.Codecs != "hvc1" || v.Resolution != "3840x2160" {
		t.Errorf("an unlisted variant is built from what the selection said: %+v", v)
	}
}

func TestNewProviderWithCBCS(t *testing.T) {
	var p media.Provider = NewProviderWithCBCS(nil, nil)
	if p == nil {
		t.Fatal("no provider")
	}
	if impl, ok := p.(*appleMusicProvider); !ok || impl.lp == nil || impl.cbcsDialer != nil || impl.acct != nil {
		t.Errorf("provider = %#v", p)
	}
}

const webplaybackJSON = `{"songList":[{"hls-playlist-url":"https://cdn/master.m3u8","assets":[` +
	`{"flavor":"28:ctrp256","URL":"https://cdn/ctr.m3u8"},{"flavor":"34:cbcp64","URL":"https://cdn/cbcp64.m3u8"}]}]}`

func TestWebplaybackRequestAndParsing(t *testing.T) {
	seen := fakeWebplayback(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, webplaybackJSON) })
	p := &appleMusicProvider{}
	u, err := p.webplaybackURL(context.Background(), "123", "gb", "devtok", "usertok")
	if err != nil || u != "https://cdn/master.m3u8" {
		t.Fatalf("url = %q, %v", u, err)
	}
	r := (*seen)[0]
	body, _ := io.ReadAll(r.Body)
	if r.Method != http.MethodPost || r.URL.Host != "play.music.apple.com" || r.Header.Get("Authorization") != "Bearer devtok" ||
		r.Header.Get("x-apple-music-user-token") != "usertok" || r.Header.Get("Content-Type") != "application/json" {
		t.Errorf("request = %s %s %v", r.Method, r.URL, r.Header)
	}
	if !strings.Contains(string(body), `"salableAdamId":"123"`) || !strings.Contains(string(body), `"country":"GB"`) {
		t.Errorf("body = %s (a non-us storefront must send its upper-case country)", body)
	}
	p.webplaybackURL(context.Background(), "123", "us", "t", "m")
	last, _ := io.ReadAll((*seen)[len(*seen)-1].Body)
	if strings.Contains(string(last), "country") {
		t.Errorf("the us storefront sends no country: %s", last)
	}
}

func TestWebplaybackAssetURL(t *testing.T) {
	fakeWebplayback(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, webplaybackJSON) })
	p := &appleMusicProvider{}
	if u, err := p.webplaybackAssetURL(context.Background(), "1", "us", "t", "m", "28:ctrp256"); err != nil || u != "https://cdn/ctr.m3u8" {
		t.Errorf("ctr asset = %q, %v", u, err)
	}
	if u, err := p.webplaybackAssetURL(context.Background(), "1", "us", "t", "m", FlavorCBCS64); err != nil || u != "https://cdn/cbcp64.m3u8" {
		t.Errorf("cbcs asset = %q, %v", u, err)
	}
	if _, err := p.webplaybackAssetURL(context.Background(), "1", "us", "t", "m", FlavorCBCS256); err == nil || !strings.Contains(err.Error(), "no asset with flavor") {
		t.Errorf("a missing flavor must be named, got %v", err)
	}
}

func TestWebplaybackFailures(t *testing.T) {
	p := &appleMusicProvider{}
	for name, h := range map[string]http.HandlerFunc{
		"401":         func(w http.ResponseWriter, r *http.Request) { http.Error(w, "expired", http.StatusUnauthorized) },
		"malformed":   func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, "{") },
		"no songList": func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, `{"songList":[]}`) },
		"no hls url": func(w http.ResponseWriter, r *http.Request) {
			io.WriteString(w, `{"songList":[{"hls-playlist-url":""}]}`)
		},
	} {
		fakeWebplayback(t, h)
		if _, err := p.webplaybackURL(context.Background(), "1", "us", "t", "m"); err == nil {
			t.Errorf("%s: webplaybackURL must fail", name)
		}
		if _, err := p.webplaybackAssetURL(context.Background(), "1", "us", "t", "m", FlavorCBCS64); err == nil {
			t.Errorf("%s: webplaybackAssetURL must fail", name)
		}
	}
	fakeWebplayback(t, func(w http.ResponseWriter, r *http.Request) { http.Error(w, "x", http.StatusServiceUnavailable) })
	if _, err := p.fetchWebplayback(context.Background(), "1", "us", "t", "m"); err == nil || !strings.Contains(err.Error(), "503") {
		t.Errorf("an HTTP error must surface its status, got %v", err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	webplaybackClient = &http.Client{Transport: roundTripFunc(func(r *http.Request) (*http.Response, error) { return nil, r.Context().Err() })}
	if _, err := p.fetchWebplayback(ctx, "1", "us", "t", "m"); err == nil {
		t.Error("a cancelled context must be an error")
	}
}

const clearPlaylist = "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:10\n#EXT-X-MEDIA-SEQUENCE:0\n" +
	"#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:9.5,\nseg0.m4s\n#EXTINF:4.25,\nseg1.m4s\n#EXT-X-ENDLIST\n"

const encryptedPlaylist = "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:10\n#EXT-X-MEDIA-SEQUENCE:0\n" +
	"#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://license.example/x,AAAAAAAAAAAAAAAAAAAAAA\",KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\",KEYFORMATVERSIONS=\"1\"\n" +
	"#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:9.5,\nseg0.m4s\n#EXT-X-ENDLIST\n"

type fakeLicense struct {
	got fairplay.LicenseRequest
	err error
}

func (f *fakeLicense) Open(_ context.Context, req fairplay.LicenseRequest) (pipeline.Decryptor, error) {
	f.got = req
	if f.err != nil {
		return nil, f.err
	}
	return fairplay.PassthroughDecryptor(), nil
}

func playlistServer(t *testing.T, body string, hdrs *http.Header) *httptest.Server {
	t.Helper()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if hdrs != nil {
			*hdrs = r.Header.Clone()
		}
		if r.URL.Path == "/missing.m3u8" {
			http.NotFound(w, r)
			return
		}
		io.WriteString(w, body)
	}))
	t.Cleanup(srv.Close)
	return srv
}

func TestSeekableOpenerWithAClearPlaylist(t *testing.T) {
	srv := playlistServer(t, clearPlaylist, nil)
	lp := &fakeLicense{}
	open := makeSeekableTrackOpener(lp, "asset", "tok", "mut", srv.URL+"/p.m3u8", pipeline.KindAudio, pipeline.CodecAAC)
	st, err := open(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if st.Kind != pipeline.KindAudio || st.Codec != pipeline.CodecAAC || st.DurationMs != 13750 || st.Source == nil || len(st.Stages) != 1 {
		t.Errorf("stream = %+v", st)
	}
	if lp.got.AssetID != "" {
		t.Error("an unencrypted playlist must not ask for a licence")
	}
}

func TestSeekableOpenerAsksForALicenceWhenEncrypted(t *testing.T) {
	srv := playlistServer(t, encryptedPlaylist, nil)
	lp := &fakeLicense{}
	st, err := makeSeekableTrackOpener(lp, "asset-9", "tok", "mut", srv.URL+"/p.m3u8", pipeline.KindAudio, pipeline.CodecAAC)(context.Background())
	if err != nil || st == nil {
		t.Fatalf("%v", err)
	}
	if lp.got.AssetID != "asset-9" || lp.got.KIDBase64 != "AAAAAAAAAAAAAAAAAAAAAA" || lp.got.URIPrefix != "skd://license.example/x" || lp.got.Token != "tok" || lp.got.MediaUserToken != "mut" {
		t.Errorf("licence request = %+v", lp.got)
	}

	refused := &fakeLicense{err: fairplay.ErrLicenceRefused}
	_, err = makeSeekableTrackOpener(refused, "a", "t", "m", srv.URL+"/p.m3u8", pipeline.KindVideo, pipeline.CodecAAC)(context.Background())
	if !errors.Is(err, fairplay.ErrLicenceRefused) || !strings.Contains(err.Error(), "acquire licence") {
		t.Errorf("a refusal must keep its identity and say where it happened, got %v", err)
	}
}

func TestAuthSeekableOpenerSendsTheUserTokens(t *testing.T) {
	var hdrs http.Header
	srv := playlistServer(t, clearPlaylist, &hdrs)
	st, err := makeAuthSeekableTrackOpener(&fakeLicense{}, "a", "devtok", "usertok", srv.URL+"/p.m3u8", pipeline.KindVideo, pipeline.CodecAAC)(context.Background())
	if err != nil || st.Kind != pipeline.KindVideo {
		t.Fatalf("%+v, %v", st, err)
	}
	if hdrs.Get("Authorization") != "Bearer devtok" || (hdrs.Get("Media-User-Token") == "" && hdrs.Get("x-apple-music-user-token") == "") {
		t.Errorf("headers = %v", hdrs)
	}
}

func TestSeekableOpenerReportsAMissingPlaylist(t *testing.T) {
	srv := playlistServer(t, clearPlaylist, nil)
	_, err := makeSeekableTrackOpener(&fakeLicense{}, "a", "t", "m", srv.URL+"/missing.m3u8", pipeline.KindAudio, pipeline.CodecAAC)(context.Background())
	if err == nil || !strings.Contains(err.Error(), "open media playlist") {
		t.Errorf("got %v", err)
	}
}

type recordingDialer struct {
	mu    sync.Mutex
	calls int
}

func (d *recordingDialer) DialCBCS(context.Context) (net.Conn, error) {
	d.mu.Lock()
	d.calls++
	d.mu.Unlock()
	return nil, errors.New("no decryptor in tests")
}

const cbcsPlaylist = "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:10\n#EXT-X-MEDIA-SEQUENCE:0\n" +
	"#EXT-X-MAP:URI=\"song.m4a\",BYTERANGE=\"740@0\"\n" +
	"#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://itunes.apple.com/P000000000/s1/e1\",KEYFORMAT=\"com.apple.streamingkeydelivery\",KEYFORMATVERSIONS=\"1\"\n" +
	"#EXTINF:9.5,\n#EXT-X-BYTERANGE:1000@740\nsong.m4a\n#EXTINF:4.5,\n#EXT-X-BYTERANGE:900@1740\nsong.m4a\n#EXT-X-ENDLIST\n"

func TestCBCSOpenerBuildsALosslessStream(t *testing.T) {
	srv := playlistServer(t, cbcsPlaylist, nil)
	dialer := &recordingDialer{}
	p := &appleMusicProvider{lp: &fakeLicense{}, cbcsDialer: dialer}
	st, err := p.makeCBCSTrackOpener("asset", srv.URL+"/p.m3u8", pipeline.KindAudio, pipeline.CodecALAC, 99_000)(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if st.Source == nil || st.Kind != pipeline.KindAudio || st.Codec != pipeline.CodecALAC || st.DurationMs != 14000 || len(st.Stages) != 0 {
		t.Errorf("stream = %+v (all decryption happens in the source, so there are no stages)", st)
	}
	_, err = p.makeCBCSTrackOpener("asset", srv.URL+"/missing.m3u8", pipeline.KindAudio, pipeline.CodecALAC, 0)(context.Background())
	if err == nil || !strings.Contains(err.Error(), "CBCS media playlist") {
		t.Errorf("got %v", err)
	}
}

func TestFixtureWebplaybackResponseParses(t *testing.T) {
	raw, err := os.ReadFile("testdata/webplayback_response.json")
	if err != nil {
		t.Skip("no fixture")
	}
	fakeWebplayback(t, func(w http.ResponseWriter, r *http.Request) { w.Write(raw) })
	p := &appleMusicProvider{}
	if _, err := p.webplaybackURL(context.Background(), "1", "us", "t", "m"); err != nil && !strings.Contains(err.Error(), "no HLS playlist") {
		t.Errorf("the recorded response must parse: %v", err)
	}
}
