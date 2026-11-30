package apple

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"engine/core/media"
	"engine/core/pipeline"
	"engine/utils/ampapi"
)

type apiFakes struct {
	mu      sync.Mutex
	tokens  int
	gotTok  string
	song    *ampapi.SongResp
	songErr error
	mv      *ampapi.MusicVideoResp
	mvErr   error
	tokErr  error
}

func installAPIFakes(t *testing.T) *apiFakes {
	t.Helper()
	f := &apiFakes{}
	pt, ps, pm := getToken, getSongResp, getMusicVideoResp
	getToken = func() (string, error) {
		f.mu.Lock()
		defer f.mu.Unlock()
		f.tokens++
		return "auto-token", f.tokErr
	}
	getSongResp = func(_ context.Context, _, _, _, token string) (*ampapi.SongResp, error) {
		f.mu.Lock()
		defer f.mu.Unlock()
		f.gotTok = token
		return f.song, f.songErr
	}
	getMusicVideoResp = func(_ context.Context, _, _, _, token string) (*ampapi.MusicVideoResp, error) {
		f.mu.Lock()
		defer f.mu.Unlock()
		f.gotTok = token
		return f.mv, f.mvErr
	}
	t.Cleanup(func() { getToken, getSongResp, getMusicVideoResp = pt, ps, pm })
	return f
}

func songJSON(t *testing.T, enhanced string, traits ...string) *ampapi.SongResp {
	t.Helper()
	body := map[string]any{"data": []map[string]any{{
		"id": "1", "type": "songs",
		"attributes": map[string]any{
			"name": "Song", "artistName": "Artist", "albumName": "Album", "durationInMillis": 123456, "hasLyrics": true,
			"artwork":           map[string]any{"url": "https://img/{w}x{h}.jpg"},
			"audioTraits":       traits,
			"extendedAssetUrls": map[string]any{"enhancedHls": enhanced},
		},
	}}}
	raw, _ := json.Marshal(body)
	var r ampapi.SongResp
	if err := json.Unmarshal(raw, &r); err != nil {
		t.Fatal(err)
	}
	return &r
}

func mvJSON(t *testing.T) *ampapi.MusicVideoResp {
	t.Helper()
	raw := `{"data":[{"id":"9","type":"music-videos","attributes":{"name":"Clip","artistName":"A","albumName":"B","durationInMillis":2000,"artwork":{"url":"https://img/{w}x{h}.jpg"}}}]}`
	var r ampapi.MusicVideoResp
	if err := json.Unmarshal([]byte(raw), &r); err != nil {
		t.Fatal(err)
	}
	return &r
}

const enhancedMaster = `#EXTM3U
#EXT-X-VERSION:7
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="audio-alac-stereo-44100-16",AUTOSELECT=YES,CHANNELS="2",NAME="songEnhanced",SAMPLE-RATE=44100,BIT-DEPTH=16
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="audio-alac-stereo-192000-24",AUTOSELECT=YES,CHANNELS="2",NAME="songEnhanced",SAMPLE-RATE=192000,BIT-DEPTH=24
#EXT-X-STREAM-INF:BANDWIDTH=1000000,CODECS="alac",AUDIO="audio-alac-stereo-44100-16"
alac_44.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=6500000,CODECS="alac",AUDIO="audio-alac-stereo-192000-24"
alac_192.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=3000000,CODECS="ec-3"
atmos.m3u8
`

const aacOnlyMaster = `#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=270000,CODECS="mp4a.40.2"
aac.m3u8
`

const mvMaster = `#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="audio-stereo-256",NAME="stereo",URI="audio_256.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="audio-atmos",NAME="atmos",URI="audio_atmos.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=20000000,CODECS="hvc1.2.4,mp4a.40.2",RESOLUTION=3840x2160
uhd.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=10000000,CODECS="avc1.640028,mp4a.40.2",RESOLUTION=1918x1080
hd.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1000000,CODECS="avc1.64001e,mp4a.40.2",RESOLUTION=864x486
sd.m3u8
`

func serveMaster(t *testing.T, body string, status int) string {
	t.Helper()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if status != 0 && status != http.StatusOK {
			http.Error(w, "nope", status)
			return
		}
		w.Header().Set("Content-Type", "application/vnd.apple.mpegurl")
		fmt.Fprint(w, body)
	}))
	t.Cleanup(srv.Close)
	return srv.URL + "/master.m3u8"
}

func webplaybackFor(t *testing.T, masterURL, ctrURL string) {
	t.Helper()
	fakeWebplayback(t, func(w http.ResponseWriter, r *http.Request) {
		fmt.Fprintf(w, `{"songList":[{"hls-playlist-url":%q,"assets":[{"flavor":"28:ctrp256","URL":%q}]}]}`, masterURL, ctrURL)
	})
}

type noDialer struct{}

func (noDialer) DialCBCS(context.Context) (net.Conn, error) {
	return nil, errors.New("no dial in tests")
}

func TestOpenRoutesVideoRequestsToTheMVPath(t *testing.T) {
	f := installAPIFakes(t)
	f.mvErr = errors.New("mv boom")
	f.songErr = errors.New("song boom")
	p := &appleMusicProvider{}
	_, err := p.Open(context.Background(), media.OpenRequest{AssetID: "9", Storefront: "us", Token: "t", Video: true})
	if err == nil || !strings.Contains(err.Error(), "MV catalog lookup us/9") {
		t.Fatalf("video request error = %v, want the MV lookup", err)
	}
	_, err = p.Open(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us", Token: "t"})
	if err == nil || !strings.Contains(err.Error(), "song 1 not found in us") {
		t.Fatalf("song request error = %v, want the song lookup", err)
	}
}

func TestOpenSongTokenHandling(t *testing.T) {
	f := installAPIFakes(t)
	f.songErr = errors.New("stop here")
	p := &appleMusicProvider{}

	p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us", Token: "Bearer abc"})
	if f.gotTok != "abc" || f.tokens != 0 {
		t.Errorf("a supplied token must be used without the Bearer prefix and without a fetch: tok=%q fetches=%d", f.gotTok, f.tokens)
	}
	p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us"})
	if f.gotTok != "auto-token" || f.tokens != 1 {
		t.Errorf("a missing token must be fetched once: tok=%q fetches=%d", f.gotTok, f.tokens)
	}
	f.tokErr = errors.New("no network")
	if _, err := p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us"}); err == nil || !strings.Contains(err.Error(), "auto-fetch developer token") {
		t.Errorf("token failure = %v", err)
	}
	if _, err := p.openMV(context.Background(), media.OpenRequest{AssetID: "9", Storefront: "us"}); err == nil || !strings.Contains(err.Error(), "auto-fetch developer token") {
		t.Errorf("mv token failure = %v", err)
	}
}

func TestOpenSongNotFoundVariants(t *testing.T) {
	f := installAPIFakes(t)
	p := &appleMusicProvider{}
	f.songErr = errors.New("HTTP 404")
	if _, err := p.openSong(context.Background(), media.OpenRequest{AssetID: "7", Storefront: "gb", Token: "t"}); err == nil ||
		!strings.Contains(err.Error(), "song 7 not found in gb") || !strings.Contains(err.Error(), "HTTP 404") {
		t.Errorf("catalog error must be wrapped with the id and storefront: %v", err)
	}
	f.songErr = nil
	f.song = &ampapi.SongResp{}
	_, err := p.openSong(context.Background(), media.OpenRequest{AssetID: "7", Storefront: "gb", Token: "t"})
	if err == nil || !strings.Contains(err.Error(), "song 7 not found in gb") || strings.Contains(err.Error(), "%!w") {
		t.Errorf("an empty list must say not found without a nil wrap: %v", err)
	}
}

func TestOpenSongAACGoesThroughWebplayback(t *testing.T) {
	f := installAPIFakes(t)
	f.song = songJSON(t, "", "lossless") // no enhanced HLS: AAC even though lossless is asked for
	webplaybackFor(t, "unused", "https://cdn.example/ctr.m3u8")
	p := &appleMusicProvider{}
	sess, err := p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us", Token: "t", Lossless: true})
	if err != nil {
		t.Fatal(err)
	}
	if sess.Kind != "song" || len(sess.Tracks) != 1 {
		t.Fatalf("session = %+v", sess)
	}
	tr := sess.Tracks[0]
	if tr.Codec != pipeline.CodecAAC || tr.BitRate != 256_000 || tr.ChannelCount != 2 || tr.Open == nil || tr.SampleRate != 0 {
		t.Errorf("track = %+v", tr)
	}
	m := sess.Metadata
	if m.Title != "Song" || m.ArtistName != "Artist" || m.AlbumName != "Album" || m.DurationMs != 123456 || !m.HasLyrics || m.ArtworkURL != "https://img/500x500.jpg" {
		t.Errorf("metadata = %+v", m)
	}
}

func TestOpenSongWebplaybackFailure(t *testing.T) {
	f := installAPIFakes(t)
	f.song = songJSON(t, "")
	fakeWebplayback(t, func(w http.ResponseWriter, r *http.Request) { http.Error(w, "x", http.StatusServiceUnavailable) })
	p := &appleMusicProvider{}
	if _, err := p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us", Token: "t"}); err == nil || !strings.Contains(err.Error(), "webplayback AAC asset") {
		t.Errorf("err = %v", err)
	}
}

func TestOpenSongLosslessSelection(t *testing.T) {
	f := installAPIFakes(t)
	master := serveMaster(t, enhancedMaster, 0)
	f.song = songJSON(t, master, "lossless", "hi-res-lossless", "atmos")
	p := &appleMusicProvider{cbcsDialer: noDialer{}}

	sess, err := p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us", Token: "t", Lossless: true})
	if err != nil {
		t.Fatal(err)
	}
	tr := sess.Tracks[0]
	if tr.Codec != pipeline.CodecALAC || tr.SampleRate != 44100 || tr.BitDepth != 16 || tr.CodecMIMEType != `audio/mp4; codecs="alac"` {
		t.Errorf("standard lossless track = %+v", tr)
	}
	sess, err = p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us", Token: "t", Lossless: true, HiRes: true})
	if err != nil {
		t.Fatal(err)
	}
	if tr := sess.Tracks[0]; tr.SampleRate != 192000 || tr.BitDepth != 24 {
		t.Errorf("hi-res lossless must report the playlist's real format: %+v", tr)
	}
}

func TestOpenSongAtmosAndFallbacks(t *testing.T) {
	f := installAPIFakes(t)
	master := serveMaster(t, enhancedMaster, 0)
	p := &appleMusicProvider{cbcsDialer: noDialer{}}

	f.song = songJSON(t, master, "atmos", "lossless")
	sess, err := p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us", Token: "t", Atmos: true, Lossless: true})
	if err != nil {
		t.Fatal(err)
	}
	if tr := sess.Tracks[0]; tr.Codec != pipeline.CodecAtmos || tr.ChannelCount != 8 || tr.BitRate != 768_000 {
		t.Errorf("atmos track = %+v", tr)
	}

	// Atmos asked for but the track has no atmos trait: lossless wins.
	f.song = songJSON(t, master, "lossless")
	sess, err = p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us", Token: "t", Atmos: true, Lossless: true})
	if err != nil || sess.Tracks[0].Codec != pipeline.CodecALAC {
		t.Errorf("a track without the atmos trait must fall back to lossless: %v %+v", err, sess)
	}
}

func TestOpenSongLosslessNeedsADialer(t *testing.T) {
	f := installAPIFakes(t)
	f.song = songJSON(t, serveMaster(t, enhancedMaster, 0), "lossless")
	p := &appleMusicProvider{}
	if _, err := p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us", Token: "t", Lossless: true}); err == nil ||
		!strings.Contains(err.Error(), "no CBCSDialer configured") {
		t.Errorf("err = %v", err)
	}
}

func TestOpenSongMasterPlaylistFailures(t *testing.T) {
	f := installAPIFakes(t)
	p := &appleMusicProvider{cbcsDialer: noDialer{}}

	f.song = songJSON(t, serveMaster(t, "", http.StatusNotFound), "lossless")
	if _, err := p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us", Token: "t", Lossless: true}); err == nil || !strings.Contains(err.Error(), "open master playlist") {
		t.Errorf("a missing master playlist: %v", err)
	}
	f.song = songJSON(t, serveMaster(t, aacOnlyMaster, 0), "lossless")
	if _, err := p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us", Token: "t", Lossless: true}); err == nil || !strings.Contains(err.Error(), `no HLS variant matching codec "alac"`) {
		t.Errorf("a master without ALAC: %v", err)
	}
	f.song = songJSON(t, serveMaster(t, aacOnlyMaster, 0), "atmos")
	sess, err := p.openSong(context.Background(), media.OpenRequest{AssetID: "1", Storefront: "us", Token: "t", Atmos: true})
	if err != nil {
		t.Fatalf("atmos with only an aac variant falls back to the highest-bandwidth variant: %v", err)
	}
	if sess.Tracks[0].Codec != pipeline.CodecAtmos {
		t.Errorf("track = %+v", sess.Tracks[0])
	}
}

func TestOpenMVLookupFailures(t *testing.T) {
	f := installAPIFakes(t)
	p := &appleMusicProvider{}
	f.mvErr = errors.New("HTTP 500")
	if _, err := p.openMV(context.Background(), media.OpenRequest{AssetID: "9", Storefront: "us", Token: "t"}); err == nil || !strings.Contains(err.Error(), "MV catalog lookup us/9") {
		t.Errorf("err = %v", err)
	}
	f.mvErr = nil
	f.mv = &ampapi.MusicVideoResp{}
	if _, err := p.openMV(context.Background(), media.OpenRequest{AssetID: "9", Storefront: "us", Token: "t"}); err == nil || !strings.Contains(err.Error(), "MV 9 not found in us") {
		t.Errorf("err = %v", err)
	}
	f.mv = mvJSON(t)
	fakeWebplayback(t, func(w http.ResponseWriter, r *http.Request) { http.Error(w, "x", http.StatusUnauthorized) })
	if _, err := p.openMV(context.Background(), media.OpenRequest{AssetID: "9", Storefront: "us", Token: "t"}); err == nil || !strings.Contains(err.Error(), "webplayback API") {
		t.Errorf("err = %v", err)
	}
	webplaybackFor(t, serveMaster(t, "", http.StatusNotFound), "")
	if _, err := p.openMV(context.Background(), media.OpenRequest{AssetID: "9", Storefront: "us", Token: "t"}); err == nil || !strings.Contains(err.Error(), "open MV master playlist") {
		t.Errorf("err = %v", err)
	}
	webplaybackFor(t, serveMaster(t, "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1,CODECS=\"avc1.64001e\",RESOLUTION=864x486\nsd.m3u8\n", 0), "")
	if _, err := p.openMV(context.Background(), media.OpenRequest{AssetID: "9", Storefront: "us", Token: "t"}); err == nil || !strings.Contains(err.Error(), "select audio variant") {
		t.Errorf("a master with no audio alternative: %v", err)
	}
}

func TestOpenMVBuildsAVideoAndAudioSession(t *testing.T) {
	f := installAPIFakes(t)
	f.mv = mvJSON(t)
	const id = "mv-open-1"
	defer refusals.Delete(id)
	webplaybackFor(t, serveMaster(t, mvMaster, 0), "")
	p := &appleMusicProvider{}
	sess, err := p.openMV(context.Background(), media.OpenRequest{AssetID: id, Storefront: "us", Token: "t", MUT: "m"})
	if err != nil {
		t.Fatal(err)
	}
	if sess.Kind != "mv" || len(sess.Tracks) != 2 {
		t.Fatalf("session = %+v", sess)
	}
	v, a := sess.Tracks[0], sess.Tracks[1]
	if v.Kind != pipeline.KindVideo || v.Codec != pipeline.CodecH264 || !strings.Contains(v.CodecString, "avc1") || v.Open == nil {
		t.Errorf("video track = %+v (the default 1080p cap must pick the H.264 variant)", v)
	}
	if a.Kind != pipeline.KindAudio || a.Codec != pipeline.CodecAAC || a.Open == nil {
		t.Errorf("audio track = %+v", a)
	}
	if len(sess.VideoHeights) == 0 || sess.Metadata.Title != "Clip" || sess.Metadata.ArtworkURL != "https://img/500x500.jpg" {
		t.Errorf("heights=%v metadata=%+v", sess.VideoHeights, sess.Metadata)
	}
}

func TestOpenMVHonoursACapAndARefusal(t *testing.T) {
	f := installAPIFakes(t)
	f.mv = mvJSON(t)
	const id = "mv-open-2"
	defer refusals.Delete(id)
	webplaybackFor(t, serveMaster(t, mvMaster, 0), "")
	p := &appleMusicProvider{}

	sess, err := p.openMV(context.Background(), media.OpenRequest{AssetID: id, Storefront: "us", Token: "t", MVMaxHeight: 500, MVAudioPriorities: []string{"audio-atmos"}})
	if err != nil {
		t.Fatal(err)
	}
	if got := sess.Tracks[0].CodecString; !strings.Contains(got, "avc1.64001e") {
		t.Errorf("a 500p cap must pick the 486p variant, got codecs %q", got)
	}
	if _, err := p.openMV(context.Background(), media.OpenRequest{AssetID: id, Storefront: "us", Token: "t", MVMaxHeight: 100}); err == nil || !strings.Contains(err.Error(), "select video variant") {
		t.Errorf("a cap below every variant must fail: %v", err)
	}

	rememberRefusal(id, 1080) // a licence for 1080p was refused before: the next open starts below it
	sess, err = p.openMV(context.Background(), media.OpenRequest{AssetID: id, Storefront: "us", Token: "t", MVMaxHeight: 1080})
	if err != nil {
		t.Fatal(err)
	}
	if got := sess.Tracks[0].CodecString; !strings.Contains(got, "avc1.64001e") {
		t.Errorf("after a refusal at 1080p the open must drop to the 486p variant, got %q", got)
	}
}

type fakeAccount struct {
	url, key string
	err      error
	calls    int
}

func (a *fakeAccount) GetMusicToken(context.Context) (string, string, error) { return "", "", nil }
func (a *fakeAccount) GetProgressiveMVURL(context.Context, uint64) (string, string, error) {
	a.calls++
	return a.url, a.key, a.err
}
func (a *fakeAccount) DecryptItunSamples(context.Context, uint64, [][]byte) ([][]byte, error) {
	return nil, nil
}

func TestOpenMVProgressiveURLIsOptIn(t *testing.T) {
	f := installAPIFakes(t)
	f.mv = mvJSON(t)
	webplaybackFor(t, serveMaster(t, mvMaster, 0), "")

	acct := &fakeAccount{url: "https://prog/clip.mp4", key: "k"}
	p := &appleMusicProvider{acct: acct}
	sess, err := p.openMV(context.Background(), media.OpenRequest{AssetID: "123", Storefront: "us", Token: "t"})
	if err != nil || acct.calls != 0 || sess.MVProgressiveURL != "" {
		t.Fatalf("without ADAM_MV_PROGRESSIVE the progressive URL is never requested: err=%v calls=%d url=%q", err, acct.calls, sess.MVProgressiveURL)
	}

	t.Setenv("ADAM_MV_PROGRESSIVE", "1")
	sess, err = p.openMV(context.Background(), media.OpenRequest{AssetID: "123", Storefront: "us", Token: "t"})
	if err != nil || sess.MVProgressiveURL != "https://prog/clip.mp4" || sess.MVDownloadKey != "k" {
		t.Errorf("progressive = %q/%q err=%v", sess.MVProgressiveURL, sess.MVDownloadKey, err)
	}
	acct.err = errors.New("unsupported")
	acct.url = ""
	sess, err = p.openMV(context.Background(), media.OpenRequest{AssetID: "123", Storefront: "us", Token: "t"})
	if err != nil || sess.MVProgressiveURL != "" {
		t.Errorf("a failing progressive lookup is not fatal: %v %q", err, sess.MVProgressiveURL)
	}
	sess, err = p.openMV(context.Background(), media.OpenRequest{AssetID: "not-a-number", Storefront: "us", Token: "t"})
	if err != nil || sess.MVProgressiveURL != "" {
		t.Errorf("a non-numeric id skips the lookup: %v", err)
	}
}

func TestRememberRefusalSweepsExpiredEntries(t *testing.T) {
	refusals.Store("old-refusal", refusal{height: 480, at: time.Now().Add(-2 * refusalTTL)})
	defer refusals.Delete("old-refusal")
	defer refusals.Delete("new-refusal")
	rememberRefusal("new-refusal", 720)
	if _, ok := refusals.Load("old-refusal"); ok {
		t.Error("an expired refusal must be swept when another is recorded")
	}
	if capByRefusal("new-refusal", 1080) >= 720 {
		t.Error("the fresh refusal must still cap the height")
	}
	rememberRefusal("zero", 0) // ignored
	if _, ok := refusals.Load("zero"); ok {
		t.Error("a non-positive height is not remembered")
	}
}
