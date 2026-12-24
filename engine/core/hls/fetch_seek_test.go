package hls

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"reflect"
	"strings"
	"testing"
)

const (
	authMaster = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1000,CODECS=\"mp4a.40.2\"\nlow.m3u8\n"
	authMedia  = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4,\na.m4s\n#EXTINF:4,\nb.m4s\n#EXTINF:2,\nc.m4s\n#EXT-X-ENDLIST\n"
)

func TestAuthenticatedFetchSendsTheAppleHeaders(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer tok" || r.Header.Get("x-apple-music-user-token") != "mut" || r.Header.Get("Origin") != "https://music.apple.com" {
			http.Error(w, "unauthorised", http.StatusUnauthorized)
			return
		}
		switch {
		case strings.HasSuffix(r.URL.Path, "master.m3u8"):
			io.WriteString(w, authMaster)
		case strings.HasSuffix(r.URL.Path, "huge.m3u8"):
			io.WriteString(w, "#EXTM3U\n"+strings.Repeat("#c\n", 1<<19))
		case strings.HasSuffix(r.URL.Path, "junk.m3u8"):
			io.WriteString(w, "not a playlist")
		default:
			io.WriteString(w, authMedia)
		}
	}))
	defer srv.Close()
	ctx := context.Background()

	m, err := OpenMasterAuth(ctx, srv.URL+"/master.m3u8", "tok", "mut")
	if err != nil || len(m.Variants) != 1 || m.Variants[0].URL != srv.URL+"/low.m3u8" {
		t.Fatalf("master = %+v, %v", m, err)
	}
	med, err := OpenMediaAuth(ctx, srv.URL+"/media.m3u8", "tok", "mut")
	if err != nil || len(med.SegmentURLs) != 3 || med.InitURL != srv.URL+"/init.mp4" {
		t.Fatalf("media = %+v, %v", med, err)
	}
	if _, err := OpenMasterAuth(ctx, srv.URL+"/master.m3u8", "bad", "mut"); err == nil || !strings.Contains(err.Error(), "401") {
		t.Errorf("master 401: %v", err)
	}
	if _, err := OpenMediaAuth(ctx, srv.URL+"/media.m3u8", "bad", "mut"); err == nil {
		t.Error("media 401 accepted")
	}
	for _, p := range []string{"/huge.m3u8", "/junk.m3u8"} {
		if _, err := OpenMasterAuth(ctx, srv.URL+p, "tok", "mut"); err == nil {
			t.Errorf("master %s accepted", p)
		}
		if _, err := OpenMediaAuth(ctx, srv.URL+p, "tok", "mut"); err == nil {
			t.Errorf("media %s accepted", p)
		}
	}
	if _, err := OpenMediaAuth(ctx, srv.URL+"/master.m3u8", "tok", "mut"); err == nil {
		t.Error("a master playlist was accepted as media")
	}
	for _, bad := range []string{":bad", srv.URL + "/x", "http://127.0.0.1:1/x"} {
		if _, err := OpenMedia(ctx, bad); err == nil {
			t.Errorf("OpenMedia(%s) succeeded", bad)
		}
		if _, err := OpenMaster(ctx, bad); err == nil {
			t.Errorf("OpenMaster(%s) succeeded", bad)
		}
		if _, err := OpenMediaCBCS(ctx, bad); err == nil {
			t.Errorf("OpenMediaCBCS(%s) succeeded", bad)
		}
	}
}

func TestSegmentSeeking(t *testing.T) {
	m := &Media{InitURL: "i", SegmentURLs: []string{"a", "b", "c"}, SegmentDurations: []float64{4, 4, 2}}

	if got := m.CumulativeSegmentTimes(); !reflect.DeepEqual(got, []float64{0, 4, 8}) {
		t.Errorf("times = %v", got)
	}
	for _, c := range []struct {
		at    float64
		idx   int
		start float64
	}{{-3, 0, 0}, {0, 0, 0}, {3.9, 0, 0}, {4, 1, 4}, {9, 2, 8}, {500, 2, 8}} {
		idx, start, ok := m.SegmentFor(c.at)
		if !ok || idx != c.idx || start != c.start {
			t.Errorf("SegmentFor(%v) = %d %v %v", c.at, idx, start, ok)
		}
	}
	urls, start := m.URLsFromExact(5)
	if !reflect.DeepEqual(urls, []string{"i", "b", "c"}) || start != 4 {
		t.Errorf("exact = %v %v", urls, start)
	}
	if urls, start := m.URLsFromExact(0); len(urls) != 4 || start != 0 {
		t.Errorf("from zero = %v %v", urls, start)
	}
	// URLsFrom steps back one segment so playback overlaps the target
	if urls, start := m.URLsFrom(9); !reflect.DeepEqual(urls, []string{"i", "b", "c"}) || start != 4 {
		t.Errorf("overlap = %v %v", urls, start)
	}
	bare := &Media{SegmentURLs: []string{"a"}}
	if urls, start := bare.URLsFrom(5); len(urls) != 1 || start != 0 {
		t.Errorf("without durations = %v %v", urls, start)
	}
	if _, _, ok := bare.SegmentFor(5); ok {
		t.Error("a segment was found without durations")
	}
}
