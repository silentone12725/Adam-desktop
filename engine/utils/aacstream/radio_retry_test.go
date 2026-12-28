package aacstream

import (
	"context"
	"io"
	"net/http"
	"testing"
)

// One failed request must not end a live station: the playlist is asked again and playback goes on where it was.
func TestRadioStreamSurvivesAFailedRequest(t *testing.T) {
	quietLog(t)
	quickRetries(t)

	initSeg, media, plain := protectedAAC(t, 2)
	playlist := func() *http.Response { return resp(200, []byte(radioMediaText(1, []string{"s1", "s2", "s3"}))) }
	site := &radioSite{init: initSeg, media: media, variant: []func() *http.Response{playlist}}
	site.serve(t)
	var inits, s2 int
	served := radioHTTP.Transport
	radioHTTP.Transport = rtFunc(func(r *http.Request) (*http.Response, error) {
		switch r.URL.Path {
		case "/live/init.mp4":
			inits++
		case "/live/s2":
			if s2++; s2 == 1 {
				return resp(503, nil), nil
			}
		}
		return served.RoundTrip(r)
	})

	rs, err := StartRadio(context.Background(), "ra.1", "hash", "tok", "mut")
	if err != nil {
		t.Fatal(err)
	}
	// All three segments arrive: 2 samples each, 7 header bytes per frame.
	want := 3 * len(plain) * (7 + len(plain[0]))
	got := make([]byte, want)
	if _, err := io.ReadFull(rs, got); err != nil {
		t.Fatalf("the station ended after one failed request: %v", err)
	}
	rs.Close()
	if frames := adtsPayloads(t, got); len(frames) != 6 {
		t.Fatalf("frames = %d, want 6 (none repeated, none lost)", len(frames))
	}
	if inits != 1 {
		t.Errorf("an unchanged init map was fetched %d times", inits)
	}
}
