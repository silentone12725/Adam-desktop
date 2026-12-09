package export

import (
	"strings"
	"testing"
	"unicode/utf8"
)

func TestLimitComponentBytes(t *testing.T) {
	long := strings.Repeat("日", 85) // 255 bytes
	got := sanitizePathComponent(long)
	if len(got) > maxComponentBytes || !utf8.ValidString(got) || got == "" {
		t.Fatalf("len=%d valid=%v", len(got), utf8.ValidString(got))
	}
	withExt := limitComponentBytes(strings.Repeat("a", 300)+".m4a", 200)
	if len(withExt) != 200 || !strings.HasSuffix(withExt, ".m4a") {
		t.Fatalf("extension must survive: %d %q", len(withExt), withExt[len(withExt)-6:])
	}
	if short := "Song title"; sanitizePathComponent(short) != short {
		t.Fatal("short names are untouched")
	}
}
