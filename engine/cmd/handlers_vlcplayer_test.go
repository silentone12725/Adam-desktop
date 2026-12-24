package main

import (
	"bytes"
	"context"
	"encoding/binary"
	"io"
	"net/http"
	"os"
	"strings"
	"testing"
	"time"
	_ "unsafe" // go:linkname

	"engine/core/autoeq"
	"engine/core/vlc"
)

//go:linkname radioHTTPClient engine/utils/aacstream.radioHTTP
var radioHTTPClient *http.Client

// silence is a stereo 16-bit 48 kHz WAV of the given length in seconds.
func silence(seconds int) []byte {
	data := 48000 * 4 * seconds
	var b bytes.Buffer
	b.WriteString("RIFF")
	binary.Write(&b, binary.LittleEndian, uint32(36+data))
	b.WriteString("WAVEfmt ")
	for _, v := range []any{uint32(16), uint16(1), uint16(2), uint32(48000), uint32(192000), uint16(4), uint16(16)} {
		binary.Write(&b, binary.LittleEndian, v)
	}
	b.WriteString("data")
	binary.Write(&b, binary.LittleEndian, uint32(data))
	b.Write(make([]byte, data))
	return b.Bytes()
}

// newVLCServer has a real (silent) libvlc player and a song session whose audio is data.
func newVLCServer(t *testing.T, data []byte) (*APIServer, string) {
	t.Helper()
	player, err := vlc.New()
	if err != nil {
		t.Skipf("libvlc unavailable: %v", err)
	}
	player.SetVolume(0)
	s := newSessionServer(t, songProvider{func(w io.Writer) error { _, err := w.Write(data); return err }})
	s.vlcPlayer = player
	s.alac = newALACGate()
	t.Cleanup(player.Close)
	return s, openSession(t, s, "song-1").ID
}

func commitBytes(t *testing.T, s *APIServer, asset, qualifier string, data []byte) {
	t.Helper()
	pw, err := s.diskCache.BeginPut(asset, qualifier)
	if err != nil || pw == nil {
		t.Fatalf("BeginPut: %v", err)
	}
	pw.Write(data)
	if err := pw.Commit(); err != nil {
		t.Fatal(err)
	}
}

func TestVLCLoadPlaysSeeksAndStopsACachedTrack(t *testing.T) {
	wipeEQState(t)
	s, id := newVLCServer(t, nil)
	commitBytes(t, s, "song-1", "aac", silence(20))

	if rec := serveAPI(s, "POST", "/api/v1/vlc/load", `{"sessionId":"`+id+`","startMs":1000}`); rec.Code != 200 {
		t.Fatalf("load: %d %s", rec.Code, rec.Body)
	}
	if rec := serveAPI(s, "POST", "/api/v1/vlc/seek", `{"sessionId":"`+id+`","posMs":5000}`); rec.Code != 200 || !strings.Contains(rec.Body.String(), "5000") {
		t.Errorf("seek: %d %s", rec.Code, rec.Body)
	}
	if rec := serveAPI(s, "POST", "/api/v1/vlc/seek", `{"sessionId":"other","posMs":1}`); rec.Code != http.StatusConflict {
		t.Errorf("seek by a session that does not own the player: %d", rec.Code)
	}
	for _, p := range []string{"pause", "resume"} {
		if rec := serveAPI(s, "POST", "/api/v1/vlc/"+p, ""); rec.Code != 200 {
			t.Errorf("%s: %d", p, rec.Code)
		}
	}
	if rec := serveAPI(s, "POST", "/api/v1/vlc/volume", `{"volume":0}`); rec.Code != 200 {
		t.Errorf("volume: %d", rec.Code)
	}
	rec := serveAPI(s, "GET", "/api/v1/vlc/time", "")
	var st struct {
		State   string
		Volume  int
		PosMs   int64
		Muted   bool
		EOF     bool
		Playing int
	}
	if rec.Code != 200 {
		t.Fatalf("time: %d", rec.Code)
	}
	decodeJSON(t, rec.Body.String(), &st)
	if st.State == "" {
		t.Errorf("no state: %s", rec.Body)
	}
	for _, p := range []string{"seek", "volume", "load"} {
		if rec := serveAPI(s, "POST", "/api/v1/vlc/"+p, "nope"); rec.Code != http.StatusBadRequest {
			t.Errorf("%s with junk: %d", p, rec.Code)
		}
	}
	if rec := serveAPI(s, "POST", "/api/v1/vlc/stop", ""); rec.Code != 200 || s.vlcGate.owns(id) {
		t.Errorf("stop: %d", rec.Code)
	}
}

func TestVLCLoadValidation(t *testing.T) {
	s, id := newVLCServer(t, nil)
	for body, want := range map[string]int{
		`{}`:                   http.StatusBadRequest,
		`{"sessionId":"nope"}`: http.StatusNotFound,
		`{"sessionId":"` + id + `","startMs":-1}`: http.StatusBadRequest,
	} {
		if rec := serveAPI(s, "POST", "/api/v1/vlc/load", body); rec.Code != want {
			t.Errorf("%s: %d, want %d", body, rec.Code, want)
		}
	}
	s.diskCache = nil
	if rec := serveAPI(s, "POST", "/api/v1/vlc/load", `{"sessionId":"`+id+`"}`); rec.Code != http.StatusServiceUnavailable {
		t.Errorf("no disk cache: %d", rec.Code)
	}
}

func TestVLCLoadStartsADownloadWhenNothingIsCached(t *testing.T) {
	wipeEQState(t)
	s, id := newVLCServer(t, silence(2))
	if rec := serveAPI(s, "POST", "/api/v1/vlc/load", `{"sessionId":"`+id+`"}`); rec.Code != 200 {
		t.Fatalf("load: %d %s", rec.Code, rec.Body)
	}
	waitFor(t, "the download to commit", func() bool { _, ok := s.diskCache.Path("song-1", "aac"); return ok })
}

// A pre-warm download that holds the key without a readable stream makes the load wait; a caller that gives
// up gets 408 and nothing is loaded.
func TestVLCLoadWaitsForAPrewarmAndHonoursCancellation(t *testing.T) {
	s, id := newVLCServer(t, nil)
	pw, err := s.diskCache.BeginPut("song-1", "aac")
	if err != nil || pw == nil {
		t.Fatal(err)
	}
	defer pw.Discard()
	ctx, cancel := context.WithTimeout(context.Background(), 250*time.Millisecond)
	defer cancel()
	if _, err := s.awaitVLCSource(ctx, id, "song-1", "aac"); err != context.DeadlineExceeded {
		t.Fatalf("err = %v", err)
	}
	cancel()
	if _, err := s.awaitVLCSource(ctx, id, "song-1", "aac"); err == nil {
		t.Fatal("a cancelled caller got a source")
	}
}

func TestVLCLoadUsesTheExactEQChainWhenAnEQIsActive(t *testing.T) {
	wipeEQState(t)
	s, id := newVLCServer(t, nil)
	s.events = newTestBus()
	commitBytes(t, s, "song-1", "aac", silence(10))
	set := &autoeq.Settings{Preamp: -3, Bands: []autoeq.Band{{Type: "PK", Freq: 1000, Gain: 3, Q: 1, Enabled: true}}}
	if err := autoeq.SaveSettings(set); err != nil {
		t.Fatal(err)
	}
	if rec := serveAPI(s, "POST", "/api/v1/vlc/load", `{"sessionId":"`+id+`"}`); rec.Code != 200 {
		t.Fatalf("load: %d %s", rec.Code, rec.Body)
	}
	if s.vlcExact.Load() == nil {
		t.Skip("ffmpeg exact EQ unavailable")
	}
	s.refreshEQ("active") // a change while playing goes to the exact chain
	serveAPI(s, "POST", "/api/v1/vlc/stop", "")

	t.Setenv("ADAM_EXACT_EQ", "0")
	if rec := serveAPI(s, "POST", "/api/v1/vlc/load", `{"sessionId":"`+id+`"}`); rec.Code != 200 {
		t.Fatalf("approximate load: %d", rec.Code)
	}
	if s.vlcExact.Load() != nil {
		t.Error("the exact chain was used although disabled")
	}
	s.applySavedEQ()
}

func TestCachedALACPlayableKeepsUnreadableFiles(t *testing.T) {
	f, err := os.CreateTemp(t.TempDir(), "x")
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	f.WriteString("not an mp4")
	fi, _ := f.Stat()
	if !cachedALACPlayable(f, fi, "a", "alac") || !cachedALACPlayable(f, fi, "a", "aac") {
		t.Error("only a positive finding of noise may condemn a cache file")
	}
}

func TestRadioPlayValidationAndFailure(t *testing.T) {
	s, _ := newVLCServer(t, nil)
	for _, b := range []string{"x", `{}`} {
		if rec := serveAPI(s, "POST", "/api/v1/radio/play", b); rec.Code != http.StatusBadRequest {
			t.Errorf("%s: %d", b, rec.Code)
		}
	}
	prev := radioHTTPClient.Transport
	defer func() { radioHTTPClient.Transport = prev }()
	radioHTTPClient.Transport = fakeRT(func(r *http.Request) (*http.Response, error) {
		return &http.Response{StatusCode: 403, Body: io.NopCloser(strings.NewReader("")), Header: http.Header{}}, nil
	})
	if rec := serveAPI(s, "POST", "/api/v1/radio/play", `{"stationId":"ra.1","token":"t","mediaUserToken":"m"}`); rec.Code != http.StatusBadGateway {
		t.Errorf("assets refused: %d %s", rec.Code, rec.Body)
	}

	// a station whose stream starts is handed to the player
	radioHTTPClient.Transport = fakeRT(func(r *http.Request) (*http.Response, error) {
		body, code := "", 404
		if strings.Contains(r.URL.Path, "play/assets") {
			body, code = `{"results":{"assets":[{"url":"https://cdn.example/m.m3u8","keyServerUrl":"https://k.example/"}]}}`, 200
		}
		return &http.Response{StatusCode: code, Body: io.NopCloser(strings.NewReader(body)), Header: http.Header{}}, nil
	})
	s.setToken("dev")
	if rec := serveAPI(s, "POST", "/api/v1/radio/play", `{"stationId":"ra.1"}`); rec.Code != 200 {
		t.Errorf("play: %d %s", rec.Code, rec.Body)
	}
	serveAPI(s, "POST", "/api/v1/vlc/stop", "")
	if rec := serveAPI(&APIServer{}, "POST", "/api/v1/radio/play", `{}`); rec.Code != http.StatusServiceUnavailable {
		t.Errorf("no libvlc: %d", rec.Code)
	}
}
