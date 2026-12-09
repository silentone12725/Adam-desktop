package aacstream

import (
	"net/http"
	"net/url"
	"testing"
)

func TestLicenseClientUsesTheSafeRedirectPolicy(t *testing.T) {
	cl := newLicenseClient()
	check := cl.GetClient().CheckRedirect
	if check == nil {
		t.Fatal("the licence client follows redirects with the default policy")
	}
	first := &http.Request{URL: &url.URL{Scheme: "https", Host: "play.itunes.apple.com"}, Header: http.Header{}}
	// an https -> http downgrade is refused
	down := &http.Request{URL: &url.URL{Scheme: "http", Host: "play.itunes.apple.com"}, Header: http.Header{}}
	if err := check(down, []*http.Request{first}); err == nil {
		t.Error("https to http redirect was followed")
	}
	// the user token does not follow a redirect to another host
	other := &http.Request{URL: &url.URL{Scheme: "https", Host: "cdn.example.net"}, Header: http.Header{"X-Apple-Music-User-Token": {"secret"}, "Media-User-Token": {"secret"}}}
	if err := check(other, []*http.Request{first}); err != nil {
		t.Fatalf("a same-scheme redirect to another host should be allowed: %v", err)
	}
	for _, h := range []string{"X-Apple-Music-User-Token", "Media-User-Token"} {
		if v := other.Header.Get(h); v != "" {
			t.Errorf("%s survived a cross-host redirect", h)
		}
	}
}
