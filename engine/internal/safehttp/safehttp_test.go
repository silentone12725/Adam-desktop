package safehttp

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestRedactURL(t *testing.T) {
	got := RedactURL("https://u:p@cdn.example/a/b.m3u8?token=SECRET&x=1#bytes=0-9")
	if got != "https://cdn.example/a/b.m3u8" {
		t.Fatalf("got %q", got)
	}
	if RedactURL("http://[::1") != "<unparsable url>" {
		t.Fatal("an unparsable url must not be echoed")
	}
}

func TestCheckRedirectStripsTokensOnHostChange(t *testing.T) {
	first, _ := http.NewRequest("GET", "https://amp.example/x", nil)
	next, _ := http.NewRequest("GET", "https://elsewhere.example/y", nil)
	next.Header.Set("Media-User-Token", "secret")
	if err := CheckRedirect(next, []*http.Request{first}); err != nil {
		t.Fatal(err)
	}
	if next.Header.Get("Media-User-Token") != "" {
		t.Fatal("token followed a cross-host redirect")
	}
	same, _ := http.NewRequest("GET", "https://amp.example/z", nil)
	same.Header.Set("Media-User-Token", "secret")
	_ = CheckRedirect(same, []*http.Request{first})
	if same.Header.Get("Media-User-Token") == "" {
		t.Fatal("token dropped on a same-host redirect")
	}
}

func TestCheckRedirectRefusesDowngradeAndLoops(t *testing.T) {
	first, _ := http.NewRequest("GET", "https://a.example/", nil)
	plain, _ := http.NewRequest("GET", "http://a.example/", nil)
	if CheckRedirect(plain, []*http.Request{first}) == nil {
		t.Fatal("https to http must be refused")
	}
	via := make([]*http.Request, maxRedirects)
	for i := range via {
		via[i] = first
	}
	if CheckRedirect(first, via) == nil {
		t.Fatal("redirect loop not stopped")
	}
}

func TestClientEndToEndStripsToken(t *testing.T) {
	var got string
	dst := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { got = r.Header.Get("Media-User-Token") }))
	defer dst.Close()
	src := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, dst.URL, http.StatusFound)
	}))
	defer src.Close()
	req, _ := http.NewRequest("GET", src.URL, nil)
	req.Header.Set("Media-User-Token", "secret")
	resp, err := (&http.Client{CheckRedirect: CheckRedirect}).Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if got != "" {
		t.Fatalf("token reached another host: %q", got)
	}
}
