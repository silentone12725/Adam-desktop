package main

import (
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	_ "unsafe" // go:linkname

	"engine/core/library"
)

//go:linkname libraryAPIBase engine/core/library.apiBase
var libraryAPIBase string

func TestLibraryPlaylistTracksFallsBackToALiveFetchAndCachesIt(t *testing.T) {
	calls := 0
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		calls++
		if strings.Contains(r.URL.Path, "p.bad") {
			http.Error(w, "no", http.StatusForbidden)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		io.WriteString(w, `{"data":[{"id":"i.1","attributes":{"playParams":{"catalogId":"42"}}}]}`)
	}))
	defer srv.Close()
	prev := libraryAPIBase
	libraryAPIBase = srv.URL
	defer func() { libraryAPIBase = prev }()

	s := &APIServer{libStore: library.New(t.TempDir())}
	s.setToken("dev")
	// without a user token there is nothing to fetch with
	rec := serveAPI(s, "GET", "/api/v1/library/playlists/p.one/tracks", "")
	if rec.Code != 200 || !strings.Contains(rec.Body.String(), `"tracks":[]`) || calls != 0 {
		t.Fatalf("signed out: %d %s calls=%d", rec.Code, rec.Body, calls)
	}
	s.setMusicUserToken("mut")
	rec = serveAPI(s, "GET", "/api/v1/library/playlists/p.one/tracks", "")
	if !strings.Contains(rec.Body.String(), `"42"`) || !strings.Contains(rec.Body.String(), `"cached":false`) {
		t.Fatalf("live: %s", rec.Body)
	}
	rec = serveAPI(s, "GET", "/api/v1/library/playlists/p.one/tracks", "")
	if !strings.Contains(rec.Body.String(), `"cached":true`) || calls != 1 {
		t.Fatalf("cache: %s calls=%d", rec.Body, calls)
	}
	if rec = serveAPI(s, "GET", "/api/v1/library/playlists/p.bad/tracks", ""); !strings.Contains(rec.Body.String(), `"error"`) {
		t.Errorf("upstream failure: %s", rec.Body)
	}
	if rec = serveAPI(s, "GET", "/api/v1/library/playlists/a%3Fb/tracks", ""); rec.Code != http.StatusBadRequest {
		t.Errorf("bad id: %d", rec.Code)
	}
}

func TestResolveTokenScrapesTheWebPlayerOnce(t *testing.T) {
	asked := fakeNet(t, func(w http.ResponseWriter, r *http.Request) {
		if strings.HasSuffix(r.URL.Path, ".js") {
			io.WriteString(w, `var x="eyJh.eyJi.sig";`)
			return
		}
		io.WriteString(w, `<script src="/assets/index~abc.js"></script>`)
	})
	s := &APIServer{}
	tok, err := s.resolveToken()
	if err != nil {
		t.Fatalf("token: %v (%v)", err, asked())
	}
	if again, _ := s.resolveToken(); again != tok || len(asked()) != 2 {
		t.Errorf("the token was fetched again: %v", asked())
	}
}
