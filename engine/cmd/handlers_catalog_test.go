package main

import (
	"io"
	"net/http"
	"strings"
	"testing"
)

const (
	songJSON = `{"data":[{"id":"1","type":"songs","attributes":{"name":"Song","artistName":"Artist","albumName":"Album",
		"durationInMillis":1000,"hasLyrics":true,"audioTraits":["lossless","hi-res-lossless","atmos"],
		"artwork":{"url":"https://art.example/{w}x{h}.jpg"}}}]}`
	mvJSON = `{"data":[{"id":"1","type":"music-videos","attributes":{"name":"Video","artistName":"Artist","durationInMillis":2000,
		"has4K":true,"hasHDR":true,"artwork":{"url":"https://art.example/mv-{w}x{h}.jpg"}}}]}`
	albumJSON = `{"data":[{"id":"1","type":"albums","attributes":{"name":"LP","artistName":"Artist","artwork":{"url":"https://art.example/lp-{w}.jpg"}}}]}`
)

// tokenServer already holds a developer token, so none is scraped from the web player.
func tokenServer() *APIServer {
	s := &APIServer{}
	s.setToken("dev-token")
	return s
}

func TestMetadataFallsFromSongToVideoToAlbum(t *testing.T) {
	s := tokenServer()
	for _, c := range []struct {
		name   string
		routes map[string]string
		typ    string
		art    string
	}{
		{"song", map[string]string{"/songs/": songJSON}, "song", "https://art.example/500x500.jpg"},
		{"video", map[string]string{"/music-videos/": mvJSON}, "mv", "https://art.example/mv-500x500.jpg"},
		{"album", map[string]string{"/albums/": albumJSON}, "album", "https://art.example/lp-500.jpg"},
	} {
		fakeByPath(t, c.routes)
		rec := serveAPI(s, "GET", "/api/v1/metadata/1?sf=us", "")
		if rec.Code != http.StatusOK {
			t.Fatalf("%s: %d %s", c.name, rec.Code, rec.Body)
		}
		var got struct{ Type, ArtworkURL, Title string }
		decodeJSON(t, rec.Body.String(), &got)
		if got.Type != c.typ || got.ArtworkURL != c.art || got.Title == "" {
			t.Errorf("%s: %+v", c.name, got)
		}
	}
	fakeByPath(t, nil)
	if rec := serveAPI(s, "GET", "/api/v1/metadata/1", ""); rec.Code != http.StatusNotFound {
		t.Errorf("unknown asset: %d", rec.Code)
	}
	if rec := serveAPI(s, "GET", "/api/v1/metadata/1?sf=..", ""); rec.Code != http.StatusBadRequest {
		t.Errorf("bad storefront: %d", rec.Code)
	}
}

func TestArtworkProxiesTheCDNImage(t *testing.T) {
	s := tokenServer()
	asked := fakeNet(t, func(w http.ResponseWriter, r *http.Request) {
		switch {
		case r.URL.Host == "art.example":
			w.Header().Set("Content-Type", "image/jpeg")
			io.WriteString(w, "JPEG")
		case strings.Contains(r.URL.Path, "/songs/"):
			io.WriteString(w, songJSON)
		default:
			http.NotFound(w, r)
		}
	})
	for query, size := range map[string]string{"": "500", "?size=10": "50", "?size=99999": "3000", "?size=200": "200"} {
		rec := serveAPI(s, "GET", "/api/v1/artwork/1"+query, "")
		if rec.Code != 200 || rec.Body.String() != "JPEG" || rec.Header().Get("Content-Type") != "image/jpeg" {
			t.Fatalf("%q: %d %q", query, rec.Code, rec.Body)
		}
		urls := asked()
		if want := "https://art.example/" + size + "x" + size + ".jpg"; urls[len(urls)-1] != want {
			t.Errorf("%q: fetched %s, want %s", query, urls[len(urls)-1], want)
		}
	}

	// the video artwork is used when the id is not a song; a CDN error page is not passed off as the image
	fakeNet(t, func(w http.ResponseWriter, r *http.Request) {
		if strings.Contains(r.URL.Path, "/music-videos/") {
			io.WriteString(w, mvJSON)
			return
		}
		http.Error(w, "gone", http.StatusNotFound)
	})
	if rec := serveAPI(s, "GET", "/api/v1/artwork/1", ""); rec.Code != http.StatusBadGateway {
		t.Errorf("CDN 404: %d", rec.Code)
	}
	fakeByPath(t, nil)
	if rec := serveAPI(s, "GET", "/api/v1/artwork/1", ""); rec.Code != http.StatusNotFound {
		t.Errorf("unknown asset: %d", rec.Code)
	}
	if rec := serveAPI(s, "GET", "/api/v1/artwork/%2E%2E", ""); rec.Code == http.StatusOK {
		t.Error("a traversal id was accepted")
	}
}

func TestCatalogAlbumPlaylistArtist(t *testing.T) {
	s := tokenServer()
	asked := fakeByPath(t, map[string]string{
		"/albums/":    albumJSON,
		"/playlists/": `{"data":[{"id":"pl.1","type":"playlists","attributes":{"name":"Mix"}}]}`,
		"/artists/":   `{"data":[{"id":"9"}]}`,
	})
	for path, want := range map[string]string{
		"/api/v1/catalog/albums/1":       "LP",
		"/api/v1/catalog/playlists/pl.1": "Mix",
		"/api/v1/catalog/artists/9":      `"9"`,
	} {
		rec := serveAPI(s, "GET", path, "")
		if rec.Code != 200 || !strings.Contains(rec.Body.String(), want) {
			t.Errorf("%s: %d %s", path, rec.Code, rec.Body)
		}
	}
	if urls := strings.Join(asked(), " "); !strings.Contains(urls, "/v1/catalog/us/artists/9?") {
		t.Errorf("artist URL: %s", urls)
	}

	fakeNet(t, func(w http.ResponseWriter, r *http.Request) { http.Error(w, "no", http.StatusUnauthorized) })
	if rec := serveAPI(s, "GET", "/api/v1/catalog/albums/1", ""); rec.Code != http.StatusBadGateway {
		t.Errorf("album upstream failure: %d", rec.Code)
	}
	if rec := serveAPI(s, "GET", "/api/v1/catalog/playlists/pl.1", ""); rec.Code != http.StatusBadGateway {
		t.Errorf("playlist upstream failure: %d", rec.Code)
	}
	if rec := serveAPI(s, "GET", "/api/v1/catalog/artists/9", ""); rec.Code != http.StatusUnauthorized {
		t.Errorf("the artist status is passed through: %d", rec.Code)
	}
	for _, p := range []string{"albums", "playlists", "artists"} {
		if rec := serveAPI(s, "GET", "/api/v1/catalog/"+p+"/a%3Fb", ""); rec.Code != http.StatusBadRequest {
			t.Errorf("%s: invalid id accepted: %d", p, rec.Code)
		}
	}
}

func TestLyricsFormatsAndValidation(t *testing.T) {
	s := &APIServer{}
	ttml := `<tt xmlns=\"http://www.w3.org/ns/ttml\" xmlns:itunes=\"http://music.apple.com/lyric-ttml-internal\" itunes:timing=\"Line\"><head></head><body><div><p begin=\"1.000\" end=\"2.000\">hello</p></div></body></tt>`
	fakeByPath(t, map[string]string{"/lyrics": `{"data":[{"attributes":{"ttml":"` + ttml + `"}}]}`})
	// without a user token nothing is asked of Apple
	if rec := serveAPI(s, "GET", "/api/v1/lyrics/1?sf=us", ""); rec.Code != http.StatusNotFound {
		t.Fatalf("no token: %d %s", rec.Code, rec.Body)
	}
	s = serverWithMUT(t)
	for format, c := range map[string]struct{ ctype, want string }{
		"":     {"text/plain; charset=utf-8", "hello"},
		"ttml": {"application/xml; charset=utf-8", "<tt "},
		"vtt":  {"text/vtt; charset=utf-8", "WEBVTT"},
	} {
		rec := serveAPI(s, "GET", "/api/v1/lyrics/1?sf=us&format="+format, "")
		if rec.Code != 200 || rec.Header().Get("Content-Type") != c.ctype || !strings.Contains(rec.Body.String(), c.want) {
			t.Errorf("format %q: %d %s %q", format, rec.Code, rec.Header().Get("Content-Type"), rec.Body)
		}
	}
	for _, q := range []string{"sf=a/b", "sf=us&type=../x"} {
		if rec := serveAPI(s, "GET", "/api/v1/lyrics/1?"+q, ""); rec.Code != http.StatusBadRequest {
			t.Errorf("%s: %d", q, rec.Code)
		}
	}
}

func TestAudioAnalysisProxy(t *testing.T) {
	s := &APIServer{}
	full := `{"data":[{"relationships":{"audio-analysis":{"data":[{"attributes":{"fadeIn":{"startInMilliseconds":0,"endInMilliseconds":500},
		"fadeOut":{"startInMilliseconds":9000,"endInMilliseconds":10000},"bpm":120,"key":"C","loudness":{"beginning":-1,"main":-2,"ending":-3}}}]}}}]}`
	asked := fakeByPath(t, map[string]string{"/songs/": full})
	rec := serveAPI(s, "GET", "/api/v1/audioanalysis/1?sf=us&token=Bearer+abc", "")
	if rec.Code != 200 {
		t.Fatalf("%d %s", rec.Code, rec.Body)
	}
	var got AudioAnalysisResponse
	decodeJSON(t, rec.Body.String(), &got)
	if got.AssetID != "1" || got.FadeIn.EndMs != 500 || got.FadeOut.StartMs != 9000 || got.BPM != 120 || got.Key != "C" || got.Loudness.Ending != -3 {
		t.Fatalf("%+v", got)
	}
	if u := asked()[0]; !strings.Contains(u, "include=audio-analysis") {
		t.Errorf("url %s", u)
	}

	s.setToken("cached")
	for name, c := range map[string]struct {
		status int
		body   string
		want   int
	}{
		"no data":         {200, `{"data":[]}`, http.StatusNoContent},
		"no relationship": {200, `{"data":[{}]}`, http.StatusNoContent},
		"upstream error":  {500, "", http.StatusBadGateway},
		"bad json":        {200, "{", http.StatusBadGateway},
	} {
		fakeNet(t, func(w http.ResponseWriter, r *http.Request) {
			if r.Header.Get("Authorization") != "Bearer cached" {
				t.Errorf("%s: auth %q", name, r.Header.Get("Authorization"))
			}
			w.WriteHeader(c.status)
			io.WriteString(w, c.body)
		})
		if rec := serveAPI(s, "GET", "/api/v1/audioanalysis/1", ""); rec.Code != c.want {
			t.Errorf("%s: %d, want %d", name, rec.Code, c.want)
		}
	}
	if rec := serveAPI(s, "GET", "/api/v1/audioanalysis/a%2Fb", ""); rec.Code != http.StatusBadRequest {
		t.Errorf("bad id: %d", rec.Code)
	}
}
