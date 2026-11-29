package lyrics

import (
	"testing"

	"github.com/beevik/etree"
)

const orderedMeta = `<iTunesMetadata>
  <transliterations><transliteration><text for="L1" text="konnichiwa"/></transliteration></transliterations>
  <translations><translation><text for="L1" text="hello"/></translation></translations>
</iTunesMetadata>`

func parseMeta(t *testing.T, s string) *etree.Element {
	t.Helper()
	doc := etree.NewDocument()
	if err := doc.ReadFromString(s); err != nil {
		t.Fatal(err)
	}
	return doc.Root()
}

// The translation must come from <translations> even when <transliterations> is listed first in the file.
func TestFindTransTextIgnoresTransliterationSection(t *testing.T) {
	meta := parseMeta(t, orderedMeta)
	if got := findTransText(meta, "L1"); got != "hello" {
		t.Fatalf("findTransText = %q, want %q", got, "hello")
	}
	if got := findTranslitText(meta, "L1"); got != "konnichiwa" {
		t.Fatalf("findTranslitText = %q, want %q", got, "konnichiwa")
	}
}

func TestFindTransTextMissingTranslationIsEmpty(t *testing.T) {
	meta := parseMeta(t, `<iTunesMetadata>
  <transliterations><transliteration><text for="L1" text="konnichiwa"/></transliteration></transliterations>
  <translations><translation><text for="L2" text="other"/></translation></translations>
</iTunesMetadata>`)
	if got := findTransText(meta, "L1"); got != "" {
		t.Fatalf("findTransText = %q, want empty (must not fall back to the transliteration)", got)
	}
}

func TestBuildSyllabicAnnotationsKeepsBothLines(t *testing.T) {
	meta := parseMeta(t, `<iTunesMetadata>
  <transliterations><transliteration><text for="L1"><span begin="1.5">ko</span><span begin="1.9">n</span></text></transliteration></transliterations>
  <translations><translation><text for="L1" text="hello"/></translation></translations>
</iTunesMetadata>`)
	translit, trans := buildSyllabicAnnotations(meta, "L1", "")
	if translit == "" {
		t.Fatal("transliteration line is empty")
	}
	if want := "hello"; len(trans) < len(want) || trans[len(trans)-len(want):] != want {
		t.Fatalf("translation line = %q, want it to end with %q", trans, want)
	}
	if translit == trans {
		t.Fatalf("translation and transliteration lines are identical: %q", trans)
	}
}
