package lyrics

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

type roundTripFunc func(*http.Request) (*http.Response, error)

func (f roundTripFunc) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

// fakeAmp routes the package's HTTP client to h without touching the network and returns the last request seen.
func fakeAmp(t *testing.T, h http.HandlerFunc) **http.Request {
	t.Helper()
	var last *http.Request
	prev := lyricsClient
	lyricsClient = &http.Client{Timeout: time.Second, Transport: roundTripFunc(func(r *http.Request) (*http.Response, error) {
		last = r
		rec := httptest.NewRecorder()
		h(rec, r)
		return rec.Result(), nil
	})}
	t.Cleanup(func() { lyricsClient = prev })
	return &last
}

var longToken = strings.Repeat("m", 60)

const lineSynced = `<tt xmlns:itunes="http://music.apple.com/lyrics" itunes:timing="Line"><body><div>` +
	`<p begin="0:01.5" end="0:03" itunes:key="L1">Hello</p>` +
	`<p begin="1:02.25" end="1:04" itunes:key="L2">World</p></div></body></tt>`

func ttmlJSON(ttml, loc string) string {
	esc := func(s string) string { return strings.NewReplacer(`\`, `\\`, `"`, `\"`).Replace(s) }
	return `{"data":[{"id":"1","type":"syllable-lyrics","attributes":{"ttml":"` + esc(ttml) + `","ttmlLocalizations":"` + esc(loc) + `"}}]}`
}

func TestGetContextRequiresAUserToken(t *testing.T) {
	if _, err := GetContext(context.Background(), "us", "1", "lyrics", "en", "lrc", "tok", "short"); err == nil {
		t.Fatal("a missing or short media-user-token must be rejected before any request")
	}
}

func TestGetContextBuildsTheRequestAndConvertsEveryFormat(t *testing.T) {
	last := fakeAmp(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, ttmlJSON(lineSynced, "")) })
	want := map[string]string{
		"ttml": lineSynced,
		"lrc":  "[00:01.50]Hello\n[01:02.25]World",
		"srt":  "1\n00:00:01,500 --> 00:00:03,000\nHello\n\n2\n00:01:02,250 --> 00:01:04,000\nWorld\n",
		"vtt":  "WEBVTT\n\n00:00:01.500 --> 00:00:03.000\nHello\n\n00:01:02.250 --> 00:01:04.000\nWorld\n",
	}
	for format, w := range want {
		got, err := GetContext(context.Background(), "us", "123", "syllable-lyrics", "en-US", format, "devtoken", longToken)
		if err != nil || got != w {
			t.Errorf("%s: got %q, %v\nwant %q", format, got, err, w)
		}
	}
	r := *last
	if r.URL.Host != "amp-api.music.apple.com" || r.URL.Path != "/v1/catalog/us/songs/123/syllable-lyrics" || r.URL.Query().Get("l") != "en-US" || r.URL.Query().Get("extend") != "ttmlLocalizations" {
		t.Errorf("url = %s", r.URL)
	}
	if r.Header.Get("Authorization") != "Bearer devtoken" || r.Header.Get("Origin") != "https://music.apple.com" {
		t.Errorf("headers = %v", r.Header)
	}
	if c, err := r.Cookie("media-user-token"); err != nil || c.Value != longToken {
		t.Errorf("cookie = %v, %v", c, err)
	}
}

func TestGetContextEscapesPathPartsFromTheCaller(t *testing.T) {
	last := fakeAmp(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, ttmlJSON(lineSynced, "")) })
	GetContext(context.Background(), "us/../x", "1 2/3", "lyrics?x=1", "en&evil=1", "ttml", "t", longToken)
	u := (*last).URL
	if strings.Contains(u.EscapedPath(), "/../") || !strings.Contains(u.EscapedPath(), "%2F") || u.Query().Get("x") != "" || u.Query().Get("evil") != "" {
		t.Errorf("caller-supplied parts escaped their segment: %s", u)
	}
}

func TestGetContextFallsBackToLocalizations(t *testing.T) {
	fakeAmp(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, ttmlJSON("", "LOCALIZED")) })
	got, err := GetContext(context.Background(), "us", "1", "lyrics", "en", "ttml", "t", longToken)
	if err != nil || got != "LOCALIZED" {
		t.Fatalf("got %q, %v", got, err)
	}
}

func TestGetContextReportsTheStatusNotTheBody(t *testing.T) {
	for name, h := range map[string]http.HandlerFunc{
		"404":        func(w http.ResponseWriter, r *http.Request) { http.Error(w, "secret body detail", 404) },
		"malformed":  func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, `{"data":[`) },
		"empty data": func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, `{"data":[]}`) },
		"oversize": func(w http.ResponseWriter, r *http.Request) {
			io.WriteString(w, `{"data":[{"attributes":{"ttml":"`+strings.Repeat("a", 9<<20)+`"}}]}`)
		},
	} {
		fakeAmp(t, h)
		_, err := GetContext(context.Background(), "us", "1", "lyrics", "en", "ttml", "t", longToken)
		if err == nil || !strings.Contains(err.Error(), "failed to get lyrics") || strings.Contains(err.Error(), "secret") {
			t.Errorf("%s: got %v", name, err)
		}
	}
}

func TestGetContextTransportErrorAndCancellation(t *testing.T) {
	prev := lyricsClient
	lyricsClient = &http.Client{Transport: roundTripFunc(func(r *http.Request) (*http.Response, error) { return nil, r.Context().Err() })}
	t.Cleanup(func() { lyricsClient = prev })
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, err := GetContext(ctx, "us", "1", "lyrics", "en", "ttml", "t", longToken); err == nil {
		t.Error("a cancelled context must be an error")
	}
}

func TestContainsCJK(t *testing.T) {
	for in, want := range map[string]bool{
		"hello": false, "": false, "été": false, "你好": true, "こんにちは": true, "カタカナ": true, "안녕": true,
		"mix 世界": true, "\U00020000": true, "ｱ": true, "１２３": false,
	} {
		if got := containsCJK(in); got != want {
			t.Errorf("containsCJK(%q) = %v, want %v", in, got, want)
		}
	}
}

func TestTtmlToLrcUntimedAndMissingTimes(t *testing.T) {
	none := `<tt xmlns:itunes="x" itunes:timing="None"><body><div><p> one </p><p></p><p>two</p></div></body></tt>`
	if got, err := TtmlToLrc(none); err != nil || got != "one\ntwo" {
		t.Errorf("untimed lyrics: got %q, %v", got, err)
	}
	noBegin := `<tt><body><div><p>x</p></div></body></tt>`
	if _, err := TtmlToLrc(noBegin); err == nil || !strings.Contains(err.Error(), "synchronised") {
		t.Errorf("a line with no begin must be reported, got %v", err)
	}
	badTime := `<tt><body><div><p begin="oops">x</p></div></body></tt>`
	if _, err := TtmlToLrc(badTime); err == nil {
		t.Error("an unparsable begin must be an error")
	}
	if _, err := TtmlToLrc("<tt><body>"); err == nil {
		t.Error("malformed XML must be an error")
	}
	if got, err := TtmlToLrc(`<tt><body/></tt>`); err != nil || got != "" {
		t.Errorf("an empty body is empty lyrics, got %q, %v", got, err)
	}
	if got, err := TtmlToLrc(`<tt><body><div><p begin="1" text="from attr">ignored</p></div></body></tt>`); err != nil || got != "[00:01.00]from attr" {
		t.Errorf("the text attribute wins over children: %q, %v", got, err)
	}
}

const withTranslations = `<tt xmlns:itunes="x"><head><metadata><iTunesMetadata>` +
	`<translations><translation><text for="L1">Hello</text></translation></translations>` +
	`<transliterations><transliteration><text for="L1"><span begin="1" end="2">ni</span></text></transliteration></transliterations>` +
	`</iTunesMetadata></metadata></head><body><div>` +
	`<p begin="1" end="2" itunes:key="L1">你好</p><p begin="3" end="4" itunes:key="L2">plain</p></div></body></tt>`

func TestTtmlToLrcAddsTranslationAndTransliteration(t *testing.T) {
	got, err := TtmlToLrc(withTranslations)
	if err != nil {
		t.Fatal(err)
	}
	lines := strings.Split(got, "\n")
	// L1 has a translation (own line) and, because the lyric is CJK, its transliteration replaces the lyric text.
	if len(lines) != 3 || lines[0] != "[00:01.00]Hello" || lines[1] != "[00:01.00]ni" || lines[2] != "[00:03.00]plain" {
		t.Errorf("lines = %q", lines)
	}
}

func TestSyllableLyricsWithAnnotations(t *testing.T) {
	ttml := `<tt xmlns:itunes="x" itunes:timing="Word"><head><metadata><iTunesMetadata>` +
		`<translations><translation><text for="L1">Hello</text></translation></translations>` +
		`<transliterations><transliteration><text for="L1"><span begin="1" end="2">ni</span><span begin="2" end="3">hao</span></text></transliteration></transliterations>` +
		`</iTunesMetadata></metadata></head><body><div><p itunes:key="L1">` +
		`<span begin="1" end="2">你</span> <span begin="2" end="3">好</span></p></div></body></tt>`
	got, err := TtmlToLrc(ttml)
	if err != nil {
		t.Fatal(err)
	}
	lines := strings.Split(got, "\n")
	if len(lines) != 2 || lines[0] != "[00:01.00]Hello" || !strings.HasPrefix(lines[1], "[00:01.00]<00:01.00>ni") || !strings.Contains(lines[1], "<00:02.00>hao") {
		t.Errorf("lines = %q", lines)
	}
	bad := `<tt itunes:timing="Word"><body><div><p><span begin="x" end="2">a</span></p></div></body></tt>`
	if _, err := TtmlToLrc(bad); err == nil {
		t.Error("a bad syllable time must be an error")
	}
}

func TestTextForRefusesKeysThatWouldBreakThePath(t *testing.T) {
	for _, key := range []string{`a'b`, `a"b`, `a[b`, `a]b`, `a\b`} {
		if textFor(nil, "", key) != nil {
			t.Errorf("key %q must not be looked up", key)
		}
	}
}

func TestSubtitleConvertersEdgeCases(t *testing.T) {
	untimed := `<tt xmlns:itunes="x" itunes:timing="None"><body><div><p begin="1" end="2">x</p></div></body></tt>`
	for _, f := range []func(string) (string, error){TtmlToSrt, TtmlToVtt} {
		if got, err := f(untimed); err != nil || got != "" {
			t.Errorf("untimed lyrics have no subtitles: %q, %v", got, err)
		}
		if got, err := f(`<tt><body><div><p begin="1">no end</p><p begin="1" end="2"></p></div></body></tt>`); err != nil || got != "" {
			t.Errorf("lines without an end or text are skipped: %q, %v", got, err)
		}
	}
	got, err := TtmlToSrt(`<tt><body><div><p begin="3661.5" end="3662"><span>nested</span> text</p></div></body></tt>`)
	if err != nil || !strings.Contains(got, "00:01:01,500") && !strings.Contains(got, "01:01:01,500") {
		t.Errorf("hour rollover: %q, %v", got, err)
	}
}

func TestMsToSubTime(t *testing.T) {
	for _, c := range []struct {
		ms   int
		sep  byte
		want string
	}{{0, ',', "00:00:00,000"}, {3661500, '.', "01:01:01.500"}, {59999, ',', "00:00:59,999"}, {36000000, '.', "10:00:00.000"}} {
		if got := msToSubTime(c.ms, c.sep); got != c.want {
			t.Errorf("msToSubTime(%d) = %q, want %q", c.ms, got, c.want)
		}
	}
}

func TestParseSyllableTimeFormats(t *testing.T) {
	for _, c := range []struct {
		n    int
		want string
	}{{0, "[00:01.50]<00:01.50>"}, {-1, "[00:01.50]"}, {1, "<00:01.50>"}, {2, "<00:01.50>"}} {
		if got, err := parseSyllableTime("1.5", c.n); err != nil || got != c.want {
			t.Errorf("newLine=%d: %q, %v", c.n, got, err)
		}
	}
	if _, err := parseSyllableTime("", 0); err == nil {
		t.Error("an empty time must be an error")
	}
}
