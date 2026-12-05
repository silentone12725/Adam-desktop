package safehttp

// Cross-engine fixture for Go's net/url behaviour as the engine uses it (parse, resolve, redact). The Rust port
// (engine-rs/crates/core, gourl) must agree on every case.
//
//	ADAM_COMPAT_WRITE=<dir> go test ./internal/safehttp -run TestURLCompatWrite

import (
	"bytes"
	"compress/gzip"
	"encoding/json"
	"fmt"
	"math/rand"
	"net/url"
	"os"
	"path/filepath"
	"testing"
)

type urlCase struct {
	Kind string `json:"kind"` // parse | resolve | redact
	Base string `json:"base,omitempty"`
	In   string `json:"in"`
	Out  string `json:"out"`
	Err  bool   `json:"err"`
}

func urlCorpus() []string {
	schemes := []string{"", "http:", "https:", "HTTP:", "ftp:", "a+b.c:", "1x:", "skd:", "data:", "mailto:", ":", "a b:"}
	auths := []string{"", "//", "///", "//host", "//host:80", "//HOST", "//u@h", "//u:p@h:1", "//[::1]", "//[::1]:8080",
		"//[fe80::1%25en0]", "//[1.2.3.4]", "//[::ffff:1.2.3.4]", "//h:a", "//h:1:2", "//%41", "//a b", "//[", "//]",
		"//h]", "//[::1", "//u@@h", "//ex ample.com", "//[::1]x", "//[fe80::1%25]", "//[1:2:3:4:5:6:7:8:9]", "//ü.test",
		"//h:", "//:80", "//u:p:q@h", "//u%40x@h", "//[::]", "//[1::2::3]", "//[::1.2.3.4]", "//%zz", "//h%41"}
	paths := []string{"", "/", "/a", "/a/b/../c", "/a/./b", "/a%2Fb", "/%zz", "/a b", "a/b", "../x", "./y", "..", ".",
		"%2e%2e/x", "/ü", "/a;b", "//x", "/a/b/", "/a/b/.", "/a/b/..", "/../..", "/a:b", "a:b/c", "/%41%42", "/a+b", "/*",
		"*", "/a%", "/a%2", "/\\x", "/a|b", "/a[b]", "/a{b}", "/%e4%b8%ad", "/a%20b", "/a%2fb%2Fc"}
	queries := []string{"", "?", "?a=b", "?a=b?c", "?a b", "?%zz", "?ü", "??"}
	frags := []string{"", "#", "#f", "#a b", "#%zz", "#ü", "#a#b", "#bytes=0-99"}
	var out []string
	r := rand.New(rand.NewSource(20260301))
	pick := func(s []string) string { return s[r.Intn(len(s))] }
	out = append(out, []string{"", " ", "x", "*", "?", "#", "http://", "http:", "//", "/", "https://example.test/a/b.m3u8?token=abc#frag",
		"https://u:p@example.test:8443/p?q#f", "http://a/b%2Fc/d", "skd://itunes.apple.com/P000000000/s1/e1", "\x01", "a\x7fb", "http://a/\t"}...)
	for _, a := range auths {
		out = append(out, "http:"+a, "https:"+a+"/p", a, a+"/p")
	}
	for i := 0; i < 5000; i++ {
		out = append(out, pick(schemes)+pick(auths)+pick(paths)+pick(queries)+pick(frags))
	}
	return out
}

func TestURLCompatWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("ADAM_COMPAT_WRITE not set")
	}
	corpus := urlCorpus()
	var cases []urlCase
	for _, in := range corpus {
		c := urlCase{Kind: "parse", In: in}
		if u, err := url.Parse(in); err != nil {
			c.Err = true
		} else {
			c.Out = u.String()
		}
		cases = append(cases, cases2(in)...)
		cases = append(cases, c)
	}
	bases := []string{"http://h/a/b/c.m3u8?x=1#f", "https://u:p@h:8443/dir/", "https://example.test", "https://example.test/", "http://h/a/b/..", "/rel/x", "rel/y", "skd://k/e", "mailto:a@b", "http://[::1]:80/p%2Fq", "http:/x/y", "http:///z", "//h/p", "https://h/a?b#c", "https://h/%7Euser/x%20y"}
	refs := []string{"", "#f", "?q", "?", "x", "./x", "../x", "../../x", "/abs", "//other/p", "//other", "http://h2/p", "https:", "https:x", "mailto:z", "a/b/../c", "x?y#z", ".", "..", "./", "../", "%2e%2e/x", "a%2Fb", "ü", "a b", "skd://x/y", "#", "x#bytes=0-9", "sub/seg-1.m4s?tk=1", "//", "///p", "a:b", "./a:b", "http://h/a/./b/../c"}
	for _, b := range bases {
		bu, err := url.Parse(b)
		if err != nil {
			continue
		}
		for _, ref := range refs {
			c := urlCase{Kind: "resolve", Base: b, In: ref}
			if u, err := bu.Parse(ref); err != nil {
				c.Err = true
			} else {
				c.Out = u.String()
			}
			cases = append(cases, c)
		}
	}
	data, err := json.MarshalIndent(cases, "", " ")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(dir, "url"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "url", "cases.json.gz"), gz(t, data), 0o644); err != nil {
		t.Fatal(err)
	}
	fmt.Println("wrote", len(cases), "cases")
}

func cases2(in string) []urlCase {
	return []urlCase{{Kind: "redact", In: in, Out: RedactURL(in)}}
}

func gz(t *testing.T, data []byte) []byte {
	var buf bytes.Buffer
	w := gzip.NewWriter(&buf)
	if _, err := w.Write(data); err != nil {
		t.Fatal(err)
	}
	if err := w.Close(); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}
