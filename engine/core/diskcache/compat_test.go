package diskcache

// Cross-engine compatibility fixture. The Go engine writes <dir>/cache/ plus <dir>/manifest.json; the Rust
// port (engine-rs/crates/diskcache) must read it, and Go must read what Rust writes the same way.
//
//	ADAM_COMPAT_WRITE=<dir> go test ./core/diskcache -run TestCompatWrite   Go writes the fixture
//	ADAM_COMPAT_READ=<dir>  go test ./core/diskcache -run TestCompatRead    Go verifies a fixture (Rust's too)

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

type compatEntry struct {
	Asset     string `json:"asset"`
	Qualifier string `json:"qualifier"`
	Name      string `json:"name"`
	Size      int64  `json:"size"`
	SHA256    string `json:"sha256"`
}

type compatManifest struct {
	Entries []compatEntry `json:"entries"`
	Tmp     []string      `json:"tmp"`
	Bytes   int64         `json:"bytes"`
	Count   int           `json:"count"`
}

var compatCases = []struct{ asset, qualifier, body string }{
	{"1440857781", "alac", "lossless bytes"},
	{"1440857781", "aac", "aac bytes"},
	{"1440857781", "alac_raw", "raw bytes"},
	{"i.weird/id..\\x", "../q", "sanitised name"},
	{"ünï", "atmos", "unicode id"},
}

func TestCompatWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("ADAM_COMPAT_WRITE not set")
	}
	c, err := New(filepath.Join(dir, "cache"))
	if err != nil {
		t.Fatal(err)
	}
	var m compatManifest
	for _, tc := range compatCases {
		pw, err := c.BeginPut(tc.asset, tc.qualifier)
		if err != nil || pw == nil {
			t.Fatalf("BeginPut: %v", err)
		}
		pw.Write([]byte(tc.body))
		if err := pw.Commit(); err != nil {
			t.Fatal(err)
		}
		sum := sha256.Sum256([]byte(tc.body))
		m.Entries = append(m.Entries, compatEntry{tc.asset, tc.qualifier, c.filename(tc.asset, tc.qualifier), int64(len(tc.body)), hex.EncodeToString(sum[:])})
		m.Bytes += int64(len(tc.body))
		m.Count++
	}
	if err := os.WriteFile(filepath.Join(dir, "cache", "unfinished-alac.m4a.tmp"), []byte("partial"), 0o600); err != nil {
		t.Fatal(err)
	}
	m.Tmp = []string{"unfinished-alac.m4a.tmp"}
	b, _ := json.MarshalIndent(m, "", "  ")
	if err := os.WriteFile(filepath.Join(dir, "manifest.json"), append(b, '\n'), 0o644); err != nil {
		t.Fatal(err)
	}
}

func TestCompatRead(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_READ")
	if dir == "" {
		t.Skip("ADAM_COMPAT_READ not set")
	}
	raw, err := os.ReadFile(filepath.Join(dir, "manifest.json"))
	if err != nil {
		t.Fatal(err)
	}
	var m compatManifest
	if err := json.Unmarshal(raw, &m); err != nil {
		t.Fatal(err)
	}
	c, err := New(filepath.Join(dir, "cache"))
	if err != nil {
		t.Fatal(err)
	}
	for _, e := range m.Entries {
		if got := c.filename(e.Asset, e.Qualifier); got != e.Name {
			t.Errorf("filename(%q,%q) = %q, manifest says %q", e.Asset, e.Qualifier, got, e.Name)
		}
		b, err := os.ReadFile(filepath.Join(dir, "cache", e.Name))
		if err != nil {
			t.Errorf("%s: %v", e.Name, err)
			continue
		}
		sum := sha256.Sum256(b)
		if int64(len(b)) != e.Size || hex.EncodeToString(sum[:]) != e.SHA256 {
			t.Errorf("%s: size/hash differ from the manifest", e.Name)
		}
		if _, ok := c.Path(e.Asset, e.Qualifier); !ok {
			t.Errorf("%s: Path misses a committed entry", e.Name)
		}
	}
	if n, count := c.Stats(); n != m.Bytes || count != m.Count {
		t.Errorf("Stats = %d bytes %d files, manifest says %d, %d (tmp files must not count)", n, count, m.Bytes, m.Count)
	}
}
