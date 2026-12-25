package lyrics

import (
	"context"
	"errors"
	"net/http"
	"strings"
	"testing"

	"github.com/beevik/etree"
)

// Metadata that is only partly there yields no annotation, never a panic.
func TestPartialITunesMetadata(t *testing.T) {
	for _, x := range []string{"<a/>", "<tt/>", "<tt><head/></tt>", "<tt><head><metadata/></head></tt>"} {
		doc := etree.NewDocument()
		if err := doc.ReadFromString(x); err != nil {
			t.Fatal(err)
		}
		if itunesMetadataElem(doc) != nil {
			t.Errorf("%s: metadata found", x)
		}
	}
	for _, x := range []string{"<m/>", "<m><transliterations/><translations/></m>", "<m><transliterations><transliteration/></transliterations><translations><translation/></translations></m>"} {
		doc := etree.NewDocument()
		if err := doc.ReadFromString(x); err != nil {
			t.Fatal(err)
		}
		if a, b := findTranslitText(doc.Root(), "L1"), findTransText(doc.Root(), "L1"); a != "" || b != "" {
			t.Errorf("%s: %q %q", x, a, b)
		}
	}
	if findTranslitText(nil, "L1") != "" || findTransText(nil, "L1") != "" {
		t.Error("nil metadata has text")
	}
}

type brokenBody struct{}

func (brokenBody) Read([]byte) (int, error) { return 0, errors.New("cut off") }
func (brokenBody) Close() error             { return nil }

func TestTruncatedResponseAndBrokenDocuments(t *testing.T) {
	prev := lyricsClient
	t.Cleanup(func() { lyricsClient = prev })
	lyricsClient = &http.Client{Transport: roundTripFunc(func(*http.Request) (*http.Response, error) {
		return &http.Response{StatusCode: 200, Body: brokenBody{}}, nil
	})}
	_, err := getSongLyricsContext(context.Background(), "1", "us", "t", "u", "lyrics", "en")
	if err == nil || !strings.Contains(err.Error(), "cut off") {
		t.Errorf("truncated body: %v", err)
	}
	for _, bad := range []string{"<tt><body></tt>", "<other/>", ""} {
		if s, err := TtmlToSrt(bad); err == nil && s != "" {
			t.Errorf("%q: srt %q", bad, s)
		}
		if s, err := conventSyllableTTMLToLRC(bad); err == nil && s != "" {
			t.Errorf("%q: syllable %q", bad, s)
		}
	}
}

func TestSyllableAnnotationsWithUntimedSpansAreSkipped(t *testing.T) {
	ttml := `<tt xmlns:itunes="x" itunes:timing="Word"><head><metadata><iTunesMetadata>` +
		`<translations><translation><text for="L1"><x/><span>untimed</span><span begin="zz">bad</span><span begin="1" end="2">Hi</span></text></translation></translations>` +
		`</iTunesMetadata></metadata></head><body><div><p itunes:key="L1">` +
		`<span begin="1" end="2">a</span></p></div></body></tt>`
	got, err := TtmlToLrc(ttml)
	if err != nil || !strings.Contains(got, "a") {
		t.Fatalf("%q %v", got, err)
	}
	bad := `<tt itunes:timing="Word"><body><div><p><span begin="1" end="x">a</span></p></div></body></tt>`
	if _, err := TtmlToLrc(bad); err == nil {
		t.Error("a bad end time must be an error")
	}
}
