package ampapi

import (
	"context"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

type roundTripFunc func(*http.Request) (*http.Response, error)

func (f roundTripFunc) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

type seen struct{ reqs []*http.Request }

func (s *seen) last() *http.Request { return s.reqs[len(s.reqs)-1] }

// fakeApple replaces the package's HTTP client with one that answers from h and never touches the network.
func fakeApple(t *testing.T, h http.HandlerFunc) *seen {
	t.Helper()
	s := &seen{}
	prev := apiClient
	apiClient = &http.Client{Timeout: time.Second, Transport: roundTripFunc(func(r *http.Request) (*http.Response, error) {
		s.reqs = append(s.reqs, r)
		rec := httptest.NewRecorder()
		h(rec, r)
		return rec.Result(), nil
	})}
	t.Cleanup(func() { apiClient = prev })
	return s
}

func jsonReply(body string) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		io.WriteString(w, body)
	}
}

func TestCatalogFetchersBuildTheRequest(t *testing.T) {
	ctx := context.Background()
	cases := []struct {
		name     string
		path     string
		wantKeys map[string]string
		call     func() error
	}{
		{"album", "/v1/catalog/us/albums/1", map[string]string{"include": "tracks,artists,record-labels", "extend": "editorialVideo,extendedAssetUrls", "l": "en-US"}, func() error {
			_, err := GetAlbumResp("us", "1", "en-US", "tok")
			return err
		}},
		{"album ctx", "/v1/catalog/us/albums/1", map[string]string{"l": "en-US"}, func() error {
			_, err := GetAlbumRespContext(ctx, "us", "1", "en-US", "tok")
			return err
		}},
		{"song", "/v1/catalog/us/songs/1", map[string]string{"include": "albums,artists", "extend": "extendedAssetUrls", "l": "en-US"}, func() error {
			_, err := GetSongRespContext(ctx, "us", "1", "en-US", "tok")
			return err
		}},
		{"music video", "/v1/catalog/us/music-videos/1", map[string]string{"include": "albums,artists", "l": "en-US"}, func() error {
			_, err := GetMusicVideoRespContext(ctx, "us", "1", "en-US", "tok")
			return err
		}},
		{"playlist", "/v1/catalog/us/playlists/1", map[string]string{"include": "tracks,artists,record-labels", "l": "en-US"}, func() error {
			_, err := GetPlaylistResp("us", "1", "en-US", "tok")
			return err
		}},
		{"playlist ctx", "/v1/catalog/us/playlists/1", map[string]string{"include": "tracks,artists", "include[songs]": "artists", "l": "en-US"}, func() error {
			_, err := GetPlaylistRespContext(ctx, "us", "1", "en-US", "tok", "mut")
			return err
		}},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			s := fakeApple(t, jsonReply(`{"data":[{"id":"1","relationships":{"tracks":{"data":[{"id":"t1"}]}}}]}`))
			if err := c.call(); err != nil {
				t.Fatal(err)
			}
			r := s.reqs[0]
			if r.URL.Host != "amp-api.music.apple.com" || r.URL.Path != c.path {
				t.Errorf("url = %s, want path %s", r.URL, c.path)
			}
			if r.Header.Get("Authorization") != "Bearer tok" || r.Header.Get("Origin") != "https://music.apple.com" || r.Header.Get("User-Agent") != userAgent {
				t.Errorf("headers = %v", r.Header)
			}
			for k, v := range c.wantKeys {
				if got := r.URL.Query().Get(k); got != v {
					t.Errorf("query %s = %q, want %q", k, got, v)
				}
			}
		})
	}
}

func TestCatalogFetchersEscapeCallerValuesAndReportFailures(t *testing.T) {
	s := fakeApple(t, jsonReply(`{"data":[{"id":"1"}]}`))
	if _, err := GetSongRespContext(context.Background(), "us/../x", "a b/c", "en", "tok"); err != nil {
		t.Fatal(err)
	}
	if p := s.reqs[0].URL.EscapedPath(); strings.Contains(p, "/../") || !strings.Contains(p, "us%2F..%2Fx") || !strings.Contains(p, "a%20b%2Fc") {
		t.Errorf("path = %s", p)
	}

	for name, call := range map[string]func() error{
		"album":     func() error { _, err := GetAlbumResp("us", "1", "en", "tok"); return err },
		"album ctx": func() error { _, err := GetAlbumRespContext(context.Background(), "us", "1", "en", "tok"); return err },
		"song":      func() error { _, err := GetSongRespContext(context.Background(), "us", "1", "en", "tok"); return err },
		"music video": func() error {
			_, err := GetMusicVideoRespContext(context.Background(), "us", "1", "en", "tok")
			return err
		},
		"playlist": func() error { _, err := GetPlaylistResp("us", "1", "en", "tok"); return err },
		"playlist ctx": func() error {
			_, err := GetPlaylistRespContext(context.Background(), "us", "1", "en", "tok", "")
			return err
		},
	} {
		fakeApple(t, func(w http.ResponseWriter, r *http.Request) { http.Error(w, "nope", http.StatusNotFound) })
		if err := call(); err == nil || !strings.Contains(err.Error(), "404") {
			t.Errorf("%s: HTTP 404 must surface with its status, got %v", name, err)
		}
		fakeApple(t, jsonReply(`{"data":`))
		if err := call(); err == nil {
			t.Errorf("%s: malformed JSON must be an error", name)
		}
	}
}

func TestAlbumAndPlaylistRejectEmptyData(t *testing.T) {
	fakeApple(t, jsonReply(`{"data":[]}`))
	if _, err := GetAlbumResp("us", "1", "en", "tok"); err == nil || !strings.Contains(err.Error(), "empty") {
		t.Errorf("album: %v", err)
	}
	if _, err := GetPlaylistResp("us", "1", "en", "tok"); err == nil || !strings.Contains(err.Error(), "empty") {
		t.Errorf("playlist: %v", err)
	}
	if _, err := GetPlaylistRespContext(context.Background(), "us", "1", "en", "tok", ""); err == nil || !strings.Contains(err.Error(), "empty") {
		t.Errorf("playlist ctx: %v", err)
	}
}

func TestAlbumFollowsTrackPagination(t *testing.T) {
	s := fakeApple(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1/catalog/us/albums/1" {
			io.WriteString(w, `{"data":[{"id":"1","relationships":{"tracks":{"next":"/more","data":[{"id":"t1"}]}}}]}`)
			return
		}
		io.WriteString(w, `{"data":[{"id":"t2"}]}`)
	})
	got, err := GetAlbumResp("us", "1", "en", "tok")
	if err != nil {
		t.Fatal(err)
	}
	tracks := got.Data[0].Relationships.Tracks.Data
	if len(tracks) != 2 || tracks[1].ID != "t2" || len(s.reqs) != 2 || s.reqs[1].URL.Path != "/more" {
		t.Errorf("tracks = %+v, %d requests", tracks, len(s.reqs))
	}
	// A failing second page fails the album (a half album would be exported as if complete).
	fakeApple(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/more" {
			http.Error(w, "x", 500)
			return
		}
		io.WriteString(w, `{"data":[{"id":"1","relationships":{"tracks":{"next":"/more","data":[]}}}]}`)
	})
	if _, err := GetAlbumResp("us", "1", "en", "tok"); err == nil {
		t.Error("album: a failed track page must be an error")
	}
}

func TestPlaylistKeepsPartialTracksWhenALaterPageFails(t *testing.T) {
	s := fakeApple(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/p2" {
			http.Error(w, "x", 500)
			return
		}
		io.WriteString(w, `{"data":[{"id":"p","relationships":{"tracks":{"next":"/p2","data":[{"id":"t1"}]}}}]}`)
	})
	got, err := GetPlaylistRespContext(context.Background(), "us", "p", "en", "tok", "usermut")
	if err != nil || len(got.Data[0].Relationships.Tracks.Data) != 1 {
		t.Fatalf("a partial playlist is better than none: %+v, %v", got, err)
	}
	if s.last().Header.Get("Media-User-Token") != "usermut" {
		t.Error("the user token must accompany every page")
	}
}

func TestLibraryPlaylistTracks(t *testing.T) {
	if _, err := GetLibraryPlaylistTracksContext(context.Background(), "p.1", "en", "tok", ""); err == nil || !strings.Contains(err.Error(), "MUT") {
		t.Errorf("a library playlist without a user token must be refused, got %v", err)
	}
	s := fakeApple(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1/me/library/playlists/p.1/tracks" && r.URL.Query().Get("page") == "" {
			io.WriteString(w, `{"data":[{"id":"l1","attributes":{"playParams":{"catalogId":"c1","kind":"song"}}}],"next":"/v1/me/library/playlists/p.1/tracks?page=2"}`)
			return
		}
		io.WriteString(w, `{"data":[{"id":"l2","type":"library-music-videos","attributes":{"playParams":{"catalogId":"c2","kind":"musicVideo"}}}]}`)
	})
	got, err := GetLibraryPlaylistTracksContext(context.Background(), "p.1", "en", "tok", "mut")
	if err != nil || len(got.Data) != 2 || got.Data[0].Attributes.PlayParams.CatalogId != "c1" || got.Data[1].Attributes.PlayParams.Kind != "musicVideo" {
		t.Fatalf("got %+v, %v", got, err)
	}
	first := s.reqs[0]
	if first.Header.Get("Media-User-Token") != "mut" || first.URL.Query().Get("limit") != "100" || first.URL.Query().Get("include[library-songs]") != "catalog" {
		t.Errorf("first request = %s %v", first.URL, first.Header)
	}

	fakeApple(t, jsonReply(`{"data":[]}`))
	if _, err := GetLibraryPlaylistTracksContext(context.Background(), "p.1", "en", "tok", "mut"); err == nil || !strings.Contains(err.Error(), "no tracks") {
		t.Errorf("an empty playlist must be reported, got %v", err)
	}
	fakeApple(t, func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusUnauthorized)
		io.WriteString(w, `{"data":[]}`)
	})
	if _, err := GetLibraryPlaylistTracksContext(context.Background(), "p.1", "en", "tok", "mut"); err == nil || !strings.Contains(err.Error(), "401") {
		t.Errorf("HTTP 401 must be reported, got %v", err)
	}
	fakeApple(t, jsonReply(`nope`))
	if _, err := GetLibraryPlaylistTracksContext(context.Background(), "p.1", "en", "tok", "mut"); err == nil {
		t.Error("malformed JSON must be an error")
	}
}

func TestGetRecommendations(t *testing.T) {
	s := fakeApple(t, jsonReply(`{"data":[{"id":"r"}],"extra":{"kept":true}}`))
	raw, err := GetRecommendations(context.Background(), KindHeavyRotation, "tok", "usertoken",
		RecommendationsOptions{Language: "en-GB", Limit: 5, Offset: 10, Types: "albums,playlists"})
	if err != nil || !strings.Contains(string(raw), `"extra"`) {
		t.Fatalf("the body must come back verbatim: %s, %v", raw, err)
	}
	r := s.reqs[0]
	if r.URL.Path != "/v1/me/history/heavy-rotation" || r.Header.Get("Music-User-Token") != "usertoken" || r.Header.Get("Authorization") != "Bearer tok" {
		t.Errorf("request = %s %v", r.URL, r.Header)
	}
	q := r.URL.Query()
	if q.Get("l") != "en-GB" || q.Get("limit") != "5" || q.Get("offset") != "10" || q.Get("types") != "albums,playlists" {
		t.Errorf("query = %v", q)
	}
	GetRecommendations(context.Background(), KindRecentlyPlayed, "tok", "u", RecommendationsOptions{})
	if s.last().URL.RawQuery != "" || s.last().URL.Path != "/v1/me/recent/played" {
		t.Errorf("zero options must add no parameters: %s", s.last().URL)
	}
	GetRecommendations(context.Background(), KindRecommendations, "tok", "u", RecommendationsOptions{})
	if s.last().URL.Path != "/v1/me/recommendations" {
		t.Errorf("path = %s", s.last().URL.Path)
	}

	if _, err := GetRecommendations(context.Background(), "bogus", "tok", "u", RecommendationsOptions{}); err == nil {
		t.Error("an unknown kind must be refused")
	}
	if _, err := GetRecommendations(context.Background(), KindRecommendations, "tok", "", RecommendationsOptions{}); err == nil {
		t.Error("a missing user token must be refused")
	}
	fakeApple(t, func(w http.ResponseWriter, r *http.Request) { http.Error(w, "expired", http.StatusForbidden) })
	_, err = GetRecommendations(context.Background(), KindRecommendations, "tok", "u", RecommendationsOptions{})
	var se *StatusError
	if !errors.As(err, &se) || se.Status != 403 || !strings.Contains(se.Error(), "403") || !strings.Contains(string(se.Body), "expired") {
		t.Errorf("a non-200 must be a *StatusError carrying the status and body, got %v", err)
	}
}

func TestGetTokenScrapesTheDeveloperToken(t *testing.T) {
	const jwt = "eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJ4In0.c2ln-_="
	s := fakeApple(t, func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "", "/":
			io.WriteString(w, `<script src="/assets/index~abc123.js"></script>`)
		case "/assets/index~abc123.js":
			io.WriteString(w, `var x=1;const t="`+jwt+`";`)
		}
	})
	got, err := GetToken()
	if err != nil || got != jwt {
		t.Fatalf("token = %q, %v", got, err)
	}
	if len(s.reqs) != 2 || s.reqs[1].URL.Host != "music.apple.com" {
		t.Errorf("requests = %d", len(s.reqs))
	}
	// The same token is used when a fetcher is called without one.
	fakeApple(t, func(w http.ResponseWriter, r *http.Request) {
		switch {
		case r.URL.Host == "music.apple.com" && (r.URL.Path == "" || r.URL.Path == "/"):
			io.WriteString(w, `/assets/index~z.js`)
		case r.URL.Host == "music.apple.com":
			io.WriteString(w, jwt)
		default:
			if r.Header.Get("Authorization") != "Bearer "+jwt {
				t.Errorf("fetched token not used: %q", r.Header.Get("Authorization"))
			}
			io.WriteString(w, `{"data":[{"id":"1"}]}`)
		}
	})
	if _, err := GetSongRespContext(context.Background(), "us", "1", "en", ""); err != nil {
		t.Errorf("an empty token must be fetched: %v", err)
	}
}

func TestGetTokenFailures(t *testing.T) {
	fakeApple(t, jsonReply(`<html>no script here</html>`))
	if _, err := GetToken(); err == nil || !strings.Contains(err.Error(), "script not found") {
		t.Errorf("got %v", err)
	}
	fakeApple(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "" || r.URL.Path == "/" {
			io.WriteString(w, `/assets/index~a.js`)
			return
		}
		io.WriteString(w, `no token in here`)
	})
	if _, err := GetToken(); err == nil || !strings.Contains(err.Error(), "no developer token") {
		t.Errorf("got %v", err)
	}
	prev := apiClient
	apiClient = &http.Client{Transport: roundTripFunc(func(r *http.Request) (*http.Response, error) { return nil, errors.New("offline") })}
	t.Cleanup(func() { apiClient = prev })
	if _, err := GetToken(); err == nil {
		t.Error("a transport error must be an error")
	}
	if _, err := GetAlbumResp("us", "1", "en", ""); err == nil {
		t.Error("a token fetch failure must stop the album fetch")
	}
}
