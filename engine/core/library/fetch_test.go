package library

import (
	"context"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// pointAPIAt aims FetchPlaylistTracksOnce at a local server for the test.
func pointAPIAt(t *testing.T, url string) {
	t.Helper()
	old := apiBase
	apiBase = url
	t.Cleanup(func() { apiBase = old })
}

// jsonOK answers like Apple does: a JSON content type, which the client needs before it decodes the body.
func jsonOK(w http.ResponseWriter, body string) {
	w.Header().Set("Content-Type", "application/json")
	fmt.Fprint(w, body)
}

type seenReq struct {
	path, query, auth, mut string
}

func TestFetchPlaylistTracksOnceSendsTheTokensAndPages(t *testing.T) {
	var mu sync.Mutex
	var seen []seenReq
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		seen = append(seen, seenReq{r.URL.Path, r.URL.RawQuery, r.Header.Get("Authorization"), r.Header.Get("Music-User-Token")})
		mu.Unlock()
		if r.URL.Query().Get("offset") == "100" {
			jsonOK(w, `{"data":[{"id":"l3","attributes":{"playParams":{"id":"fallback3"}}}]}`)
			return
		}
		jsonOK(w, `{"data":[
			{"id":"l1","attributes":{"playParams":{"catalogId":"c1","id":"x"}}},
			{"id":"l2","attributes":{"playParams":{"id":"c2"}}}],
			"next":"/v1/me/library/playlists/p.1/tracks?offset=100"}`)
	}))
	defer srv.Close()
	pointAPIAt(t, srv.URL)

	got, err := FetchPlaylistTracksOnce(context.Background(), "tok", "mut", "p.1")
	if err != nil {
		t.Fatal(err)
	}
	want := []PlaylistTrack{{LibraryID: "l1", CatalogID: "c1"}, {LibraryID: "l2", CatalogID: "c2"}, {LibraryID: "l3", CatalogID: "fallback3"}}
	if len(got) != len(want) {
		t.Fatalf("got %+v, want %+v", got, want)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Errorf("track %d = %+v, want %+v", i, got[i], want[i])
		}
	}
	if len(seen) != 2 {
		t.Fatalf("%d requests, want 2", len(seen))
	}
	if seen[0].path != "/v1/me/library/playlists/p.1/tracks" || !strings.Contains(seen[0].query, "limit=100") {
		t.Errorf("first request %+v", seen[0])
	}
	// Apple's next link omits limit; it is put back.
	if !strings.Contains(seen[1].query, "offset=100") || !strings.Contains(seen[1].query, "limit=100") {
		t.Errorf("second request lost the limit: %+v", seen[1])
	}
	for _, s := range seen {
		if s.auth != "Bearer tok" || s.mut != "mut" {
			t.Errorf("tokens not sent: %+v", s)
		}
	}
}

func TestFetchPlaylistTracksOnceErrors(t *testing.T) {
	cases := map[string]http.HandlerFunc{
		"404": func(w http.ResponseWriter, r *http.Request) { http.NotFound(w, r) },
		"500": func(w http.ResponseWriter, r *http.Request) { http.Error(w, "boom", 500) },
		"bad json": func(w http.ResponseWriter, r *http.Request) {
			w.Header().Set("Content-Type", "application/json")
			jsonOK(w, `{"data":[`)
		},
		"cursor loop": func(w http.ResponseWriter, r *http.Request) {
			jsonOK(w, `{"data":[],"next":"/v1/me/library/playlists/p/tracks"}`)
		},
	}
	for name, h := range cases {
		t.Run(name, func(t *testing.T) {
			srv := httptest.NewServer(h)
			defer srv.Close()
			pointAPIAt(t, srv.URL)
			if tracks, err := FetchPlaylistTracksOnce(context.Background(), "t", "m", "p"); err == nil {
				t.Fatalf("expected an error, got %v", tracks)
			}
		})
	}
}

func TestFetchPlaylistTracksOnceEmptyPlaylist(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { jsonOK(w, `{"data":[]}`) }))
	defer srv.Close()
	pointAPIAt(t, srv.URL)
	got, err := FetchPlaylistTracksOnce(context.Background(), "t", "m", "p")
	if err != nil || len(got) != 0 {
		t.Fatalf("got %v, %v", got, err)
	}
}

func TestFetchPlaylistTracksOnceStopsWhenCancelled(t *testing.T) {
	release := make(chan struct{})
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { <-release }))
	defer srv.Close()
	defer close(release)
	pointAPIAt(t, srv.URL)
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	start := time.Now()
	if _, err := FetchPlaylistTracksOnce(ctx, "t", "m", "p"); err == nil {
		t.Fatal("expected an error")
	}
	if time.Since(start) > 3*time.Second {
		t.Error("did not stop at the deadline")
	}
}

// A redirect to another host must not carry the user token (nor the bearer token) along.
func TestFetchPlaylistTracksOnceDropsTokensOnACrossHostRedirect(t *testing.T) {
	var gotMUT, gotAuth string
	other := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotMUT, gotAuth = r.Header.Get("Music-User-Token"), r.Header.Get("Authorization")
		jsonOK(w, `{"data":[{"id":"l1","attributes":{"playParams":{"id":"c1"}}}]}`)
	}))
	defer other.Close()
	// "localhost" is a different host name from the 127.0.0.1 the first server is reached on.
	target := strings.Replace(other.URL, "127.0.0.1", "localhost", 1)
	first := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, target+r.URL.Path, http.StatusFound)
	}))
	defer first.Close()
	pointAPIAt(t, first.URL)

	got, err := FetchPlaylistTracksOnce(context.Background(), "secret-bearer", "secret-mut", "p")
	if err != nil || len(got) != 1 {
		t.Fatalf("got %v, %v", got, err)
	}
	if gotMUT != "" || gotAuth != "" {
		t.Errorf("tokens followed the redirect: Music-User-Token=%q Authorization=%q", gotMUT, gotAuth)
	}
}

func TestFetchPlaylistTracksOnceKeepsTokensOnASameHostRedirect(t *testing.T) {
	var gotMUT string
	mux := http.NewServeMux()
	mux.HandleFunc("/v1/me/library/playlists/p/tracks", func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, "/moved", http.StatusFound)
	})
	mux.HandleFunc("/moved", func(w http.ResponseWriter, r *http.Request) {
		gotMUT = r.Header.Get("Music-User-Token")
		jsonOK(w, `{"data":[]}`)
	})
	srv := httptest.NewServer(mux)
	defer srv.Close()
	pointAPIAt(t, srv.URL)
	if _, err := FetchPlaylistTracksOnce(context.Background(), "t", "mut", "p"); err != nil {
		t.Fatal(err)
	}
	if gotMUT != "mut" {
		t.Errorf("same-host redirect lost the token: %q", gotMUT)
	}
}

func TestFetchPlaylistTracksOnceStopsAnEndlessRedirect(t *testing.T) {
	var n int
	var mu sync.Mutex
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		n++
		mu.Unlock()
		http.Redirect(w, r, r.URL.Path+"x", http.StatusFound)
	}))
	defer srv.Close()
	pointAPIAt(t, srv.URL)
	if _, err := FetchPlaylistTracksOnce(context.Background(), "t", "m", "p"); err == nil {
		t.Fatal("expected an error")
	}
	if n > 12 {
		t.Errorf("followed %d redirects", n)
	}
}

func TestFetchPlaylistTracksOnceRefusesANextPageThatIsNotAPath(t *testing.T) {
	var hits atomic.Int32
	other := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		jsonOK(w, `{"data":[]}`)
	}))
	defer other.Close()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		jsonOK(w, `{"data":[],"next":"`+other.URL+`/v1/next?offset=100"}`)
	}))
	defer srv.Close()
	pointAPIAt(t, srv.URL)
	if _, err := FetchPlaylistTracksOnce(context.Background(), "dev", "user", "p.1"); err == nil || hits.Load() != 0 {
		t.Fatalf("err = %v, requests to the other host = %d", err, hits.Load())
	}
}
