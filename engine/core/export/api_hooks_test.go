package export

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"

	"engine/core/media"
	"engine/core/pipeline"
	"engine/core/playback"
	"engine/internal/pq"
	"engine/utils/ampapi"
)

// ── seams and fixtures ───────────────────────────────────────────────────────

// swap replaces *p with v for the test.
func swap[T any](t *testing.T, p *T, v T) {
	t.Helper()
	old := *p
	*p = v
	t.Cleanup(func() { *p = old })
}

func decode[T any](t *testing.T, s string) *T {
	t.Helper()
	v := new(T)
	if err := json.Unmarshal([]byte(s), v); err != nil {
		t.Fatalf("fixture: %v", err)
	}
	return v
}

const songJSON = `{"data":[{"id":"s1","type":"songs","attributes":{
	"name":"Song","artistName":"Artist","albumName":"Album","durationInMillis":123000,
	"artwork":{"url":"http://art/{w}x{h}.jpg"},"isrc":"ISRC1","trackNumber":3,"discNumber":1,
	"releaseDate":"2020-05-01","contentRating":"explicit","composerName":"Comp","hasLyrics":true,
	"genreNames":["Pop","Rock"],"audioTraits":["lossless"],"isAppleDigitalMaster":true},
	"relationships":{"albums":{"data":[{"attributes":{"trackCount":12,"copyright":"(c) X","recordLabel":"Lbl","upc":"UPC1"}}]}}}]}`

const videoJSON = `{"data":[{"id":"v1","type":"music-videos","attributes":{
	"name":"Clip","artistName":"VArtist","albumName":"VAlbum","durationInMillis":200000,
	"artwork":{"url":"http://art/v.jpg"},"isrc":"VI","trackNumber":2,"discNumber":1,
	"releaseDate":"2021-01-01","contentRating":"clean","genreNames":["Dance"]},
	"relationships":{"albums":{"data":[{"attributes":{"trackCount":9,"copyright":"vc","recordLabel":"vl","upc":"vu"}}]}}}]}`

const albumJSON = `{"data":[{"id":"a1","relationships":{"tracks":{"data":[
	{"id":"t1","type":"songs"},{"id":"t2","type":"music-videos"},{"id":"t3","type":"stations"}]}}}]}`

func apiSong(t *testing.T, body string, err error) {
	swap(t, &getSongResp, func(context.Context, string, string, string, string) (*ampapi.SongResp, error) {
		if err != nil {
			return nil, err
		}
		return decode[ampapi.SongResp](t, body), nil
	})
}

func apiAlbum(t *testing.T, body string, err error) {
	swap(t, &getAlbumResp, func(context.Context, string, string, string, string) (*ampapi.AlbumResp, error) {
		if err != nil {
			return nil, err
		}
		return decode[ampapi.AlbumResp](t, body), nil
	})
}

func apiVideo(t *testing.T, body string, err error) {
	swap(t, &getMusicVideoResp, func(context.Context, string, string, string, string) (*ampapi.MusicVideoResp, error) {
		if err != nil {
			return nil, err
		}
		return decode[ampapi.MusicVideoResp](t, body), nil
	})
}

// queueOnlyManager has no worker, so Enqueue stores jobs without running them.
func queueOnlyManager() *Manager {
	return &Manager{
		jobs:     make(map[string]*ExportJob),
		requests: make(map[string]ExportRequest),
		queue:    pq.New[*workItem](),
	}
}

func requestsOf(m *Manager) []ExportRequest {
	m.mu.RLock()
	defer m.mu.RUnlock()
	var out []ExportRequest
	for _, r := range m.requests {
		out = append(out, r)
	}
	return out
}

// ── fetchVideoAttrs ──────────────────────────────────────────────────────────

func TestFetchVideoAttrs(t *testing.T) {
	apiVideo(t, videoJSON, nil)
	ra, err := fetchVideoAttrs(context.Background(), "us", "v1", "en-US", "tok", ExportOptions{EmbedLyrics: true})
	if err != nil {
		t.Fatal(err)
	}
	if ra.trackName != "Clip" || ra.artistName != "VArtist" || ra.albumName != "VAlbum" || ra.genreStr != "Dance" ||
		ra.trackTotal != 9 || ra.copyright != "vc" || ra.recordLabel != "vl" || ra.upc != "vu" ||
		ra.durationMs != 200000 || ra.contentRating != "clean" || !ra.hasLyrics {
		t.Errorf("attrs: %+v", ra)
	}
	// Lyrics are only wanted when the options ask for them.
	if ra2, _ := fetchVideoAttrs(context.Background(), "us", "v1", "en-US", "tok", ExportOptions{}); ra2.hasLyrics {
		t.Error("hasLyrics without an option asking for lyrics")
	}
}

func TestFetchVideoAttrsFailures(t *testing.T) {
	apiVideo(t, `{"data":[]}`, nil)
	if _, err := fetchVideoAttrs(context.Background(), "us", "v1", "en", "t", ExportOptions{}); err == nil || !strings.Contains(err.Error(), "not found") || strings.Contains(err.Error(), "%!") {
		t.Errorf("empty list: %v", err)
	}
	apiVideo(t, "", errors.New("api down"))
	if _, err := fetchVideoAttrs(context.Background(), "us", "v1", "en", "t", ExportOptions{}); err == nil || !strings.Contains(err.Error(), "api down") {
		t.Errorf("api error: %v", err)
	}
}

// ── fetchSongAttrsOrExpand ───────────────────────────────────────────────────

func TestFetchSongAttrsOrExpandSong(t *testing.T) {
	apiSong(t, songJSON, nil)
	m := queueOnlyManager()
	ra, expanded, err := m.fetchSongAttrsOrExpand(context.Background(), "us", ExportRequest{AssetID: "s1"}, &ExportJob{ID: "j"}, "en")
	if err != nil || expanded {
		t.Fatalf("expanded=%v err=%v", expanded, err)
	}
	if ra.trackName != "Song" || ra.composerName != "Comp" || ra.genreStr != "Pop" || !ra.hasLyrics || !ra.isMastered ||
		ra.trackTotal != 12 || ra.upc != "UPC1" || len(ra.audioTraits) != 1 || ra.trackNumber != 3 {
		t.Errorf("attrs: %+v", ra)
	}
}

func TestFetchSongAttrsOrExpandAlbum(t *testing.T) {
	apiSong(t, `{"data":[]}`, nil)
	apiAlbum(t, albumJSON, nil)
	m := queueOnlyManager()
	job := &ExportJob{ID: "album-job"}
	m.jobs[job.ID], m.requests[job.ID] = job, ExportRequest{}
	_, expanded, err := m.fetchSongAttrsOrExpand(context.Background(), "us", ExportRequest{AssetID: "a1", OutputDir: t.TempDir()}, job, "en")
	if err != nil || !expanded {
		t.Fatalf("expanded=%v err=%v", expanded, err)
	}
	if _, ok := m.jobs[job.ID]; ok {
		t.Error("the album job itself must be removed once its tracks are queued")
	}
	reqs := requestsOf(m)
	if len(reqs) != 2 {
		t.Fatalf("%d tracks queued, want 2 (the station is skipped): %+v", len(reqs), reqs)
	}
	ids, video := map[string]bool{}, false
	for _, r := range reqs {
		ids[r.AssetID] = true
		video = video || r.Capabilities.Video
	}
	if !ids["t1"] || !ids["t2"] || !video {
		t.Errorf("queued %v video=%v", ids, video)
	}
}

func TestFetchSongAttrsOrExpandNotFound(t *testing.T) {
	apiSong(t, "", errors.New("song 404"))
	apiAlbum(t, `{"data":[]}`, nil)
	m := queueOnlyManager()
	_, expanded, err := m.fetchSongAttrsOrExpand(context.Background(), "us", ExportRequest{AssetID: "x"}, &ExportJob{ID: "j"}, "en")
	if expanded || err == nil || !strings.Contains(err.Error(), "song 404") {
		t.Fatalf("expanded=%v err=%v", expanded, err)
	}
	apiSong(t, `{"data":[]}`, nil)
	apiAlbum(t, "", errors.New("album 404"))
	if _, _, err := m.fetchSongAttrsOrExpand(context.Background(), "us", ExportRequest{AssetID: "x"}, &ExportJob{ID: "j"}, "en"); err == nil || strings.Contains(err.Error(), "%!") {
		t.Fatalf("empty song and album errors: %v", err)
	}
}

// ── expandCollection ─────────────────────────────────────────────────────────

func TestExpandCollectionLibraryPlaylist(t *testing.T) {
	swap(t, &getLibraryPlaylistTracks, func(_ context.Context, id, _, _, _ string) (*ampapi.LibraryPlaylistTrackResp, error) {
		return decode[ampapi.LibraryPlaylistTrackResp](t, `{"data":[
			{"type":"library-songs","attributes":{"playParams":{"catalogId":"c1"}}},
			{"type":"library-music-videos","attributes":{"playParams":{"catalogId":"c2"}}},
			{"type":"library-songs","attributes":{"playParams":{}}}]}`), nil
	})
	m := queueOnlyManager()
	job := &ExportJob{ID: "pl"}
	m.jobs[job.ID], m.requests[job.ID] = job, ExportRequest{}
	req := ExportRequest{AssetID: "p.1", OutputDir: t.TempDir(), Capabilities: ExportCapabilities{Playlist: true, LibraryPlaylist: true}}
	if !m.expandCollection(context.Background(), req, job, "us", "en") {
		t.Fatal("a playlist must be handled")
	}
	reqs := requestsOf(m)
	if len(reqs) != 2 {
		t.Fatalf("%d queued, want 2 (a track with no catalog id is skipped)", len(reqs))
	}
	for _, r := range reqs {
		if r.Capabilities.Playlist || r.Capabilities.LibraryPlaylist {
			t.Errorf("a queued track must not expand again: %+v", r.Capabilities)
		}
		if (r.AssetID == "c2") != r.Capabilities.Video {
			t.Errorf("video flag wrong for %s", r.AssetID)
		}
	}
	if _, ok := m.jobs["pl"]; ok {
		t.Error("the playlist job must be removed")
	}
}

func TestExpandCollectionLibraryPlaylistFailures(t *testing.T) {
	for name, fn := range map[string]func(context.Context, string, string, string, string) (*ampapi.LibraryPlaylistTrackResp, error){
		"error": func(context.Context, string, string, string, string) (*ampapi.LibraryPlaylistTrackResp, error) {
			return nil, errors.New("boom")
		},
		"empty": func(context.Context, string, string, string, string) (*ampapi.LibraryPlaylistTrackResp, error) {
			return decode[ampapi.LibraryPlaylistTrackResp](t, `{"data":[]}`), nil
		},
	} {
		t.Run(name, func(t *testing.T) {
			swap(t, &getLibraryPlaylistTracks, fn)
			h := newPP(t)
			req := ExportRequest{AssetID: "p", Capabilities: ExportCapabilities{Playlist: true, LibraryPlaylist: true}}
			if !h.m.expandCollection(h.ctx, req, h.job, "us", "en") {
				t.Fatal("must report handled")
			}
			if h.phase() != PhaseFailed || !strings.Contains(h.job.Error, "library playlist") {
				t.Errorf("phase=%s err=%q", h.phase(), h.job.Error)
			}
		})
	}
}

func TestExpandCollectionCatalogPlaylist(t *testing.T) {
	swap(t, &getPlaylistResp, func(context.Context, string, string, string, string, string) (*ampapi.PlaylistResp, error) {
		return decode[ampapi.PlaylistResp](t, `{"data":[{"relationships":{"tracks":{"data":[
			{"id":"a","type":"songs"},{"id":"b","type":"music-videos"},{"id":"c","type":"albums"}]}}}]}`), nil
	})
	m := queueOnlyManager()
	job := &ExportJob{ID: "pl"}
	m.jobs[job.ID], m.requests[job.ID] = job, ExportRequest{}
	req := ExportRequest{AssetID: "pl.1", OutputDir: t.TempDir(), Capabilities: ExportCapabilities{Playlist: true}}
	if !m.expandCollection(context.Background(), req, job, "us", "en") {
		t.Fatal("must be handled")
	}
	if got := len(requestsOf(m)); got != 2 {
		t.Fatalf("%d queued, want 2", got)
	}
}

func TestExpandCollectionCatalogPlaylistFailures(t *testing.T) {
	for name, fn := range map[string]func(context.Context, string, string, string, string, string) (*ampapi.PlaylistResp, error){
		"error": func(context.Context, string, string, string, string, string) (*ampapi.PlaylistResp, error) {
			return nil, errors.New("boom")
		},
		"no data": func(context.Context, string, string, string, string, string) (*ampapi.PlaylistResp, error) {
			return decode[ampapi.PlaylistResp](t, `{"data":[]}`), nil
		},
		"no tracks": func(context.Context, string, string, string, string, string) (*ampapi.PlaylistResp, error) {
			return decode[ampapi.PlaylistResp](t, `{"data":[{"relationships":{"tracks":{"data":[]}}}]}`), nil
		},
	} {
		t.Run(name, func(t *testing.T) {
			swap(t, &getPlaylistResp, fn)
			h := newPP(t)
			if !h.m.expandCollection(h.ctx, ExportRequest{AssetID: "p", Capabilities: ExportCapabilities{Playlist: true}}, h.job, "us", "en") {
				t.Fatal("must report handled")
			}
			if h.phase() != PhaseFailed || !strings.Contains(h.job.Error, "playlist") {
				t.Errorf("phase=%s err=%q", h.phase(), h.job.Error)
			}
		})
	}
}

// ── fetchMVLyrics ────────────────────────────────────────────────────────────

const ttmlSample = `<tt xmlns="http://www.w3.org/ns/ttml" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" itunes:timing="Line"><body><div>` +
	`<p begin="00:00:01.000" end="00:00:03.000">Hello world</p><p begin="00:00:04.000" end="00:00:06.000">Second line</p></div></body></tt>`

func lyricsReturning(t *testing.T, body string, err error) {
	swap(t, &getLyrics, func(_ context.Context, _, _, _, _, format, _, _ string) (string, error) {
		if format != "ttml" && format == "" {
			t.Errorf("unexpected format %q", format)
		}
		return body, err
	})
}

func TestFetchMVLyricsFormatsAndEmbeds(t *testing.T) {
	ff, log := fakeTool(t, "ffmpeg")
	tmp := filepath.Join(t.TempDir(), "mv.mp4")
	writeFile(t, tmp, "MV")
	lyricsReturning(t, ttmlSample, nil)

	if got := fetchMVLyrics(context.Background(), "us", "v1", "en", "t", "m", tmp, ExportOptions{LrcFormat: "ttml", FFmpegPath: ff}); got != ttmlSample {
		t.Errorf("ttml: %q", got)
	}
	if !strings.Contains(readLog(t, log), ".srt") {
		t.Errorf("the subtitle track was not muxed: %q", readLog(t, log))
	}
	if srt := fetchMVLyrics(context.Background(), "us", "v1", "en", "t", "m", tmp, ExportOptions{LrcFormat: "srt", FFmpegPath: ff}); !strings.Contains(srt, "Hello world") || !strings.Contains(srt, "-->") {
		t.Errorf("srt: %q", srt)
	}
	if vtt := fetchMVLyrics(context.Background(), "us", "v1", "en", "t", "m", tmp, ExportOptions{LrcFormat: "vtt", FFmpegPath: ff}); !strings.HasPrefix(vtt, "WEBVTT") {
		t.Errorf("vtt: %q", vtt)
	}
	if lrc := fetchMVLyrics(context.Background(), "us", "v1", "en", "t", "m", tmp, ExportOptions{FFmpegPath: ff}); !strings.Contains(lrc, "[00:01") || !strings.Contains(lrc, "Hello world") {
		t.Errorf("lrc: %q", lrc)
	}
	if _, err := os.Stat(tmp + ".srt"); !os.IsNotExist(err) {
		t.Error("the temporary .srt must be removed")
	}
}

func TestFetchMVLyricsTolerates(t *testing.T) {
	tmp := filepath.Join(t.TempDir(), "mv.mp4")
	writeFile(t, tmp, "MV")
	lyricsReturning(t, "", errors.New("no lyrics"))
	if got := fetchMVLyrics(context.Background(), "us", "v", "en", "t", "m", tmp, ExportOptions{}); got != "" {
		t.Errorf("error → %q", got)
	}
	lyricsReturning(t, "", nil)
	if got := fetchMVLyrics(context.Background(), "us", "v", "en", "t", "m", tmp, ExportOptions{}); got != "" {
		t.Errorf("empty → %q", got)
	}
	// A failing ffmpeg only warns: the lyrics are still returned.
	ff, _ := fakeTool(t, "ffmpeg")
	t.Setenv("FAKE_FAIL", "1")
	lyricsReturning(t, ttmlSample, nil)
	if got := fetchMVLyrics(context.Background(), "us", "v", "en", "t", "m", tmp, ExportOptions{LrcFormat: "ttml", FFmpegPath: ff}); got != ttmlSample {
		t.Errorf("a failed embed must not drop the lyrics: %q", got)
	}
}

func TestPostProcessWritesALyricsSidecar(t *testing.T) {
	h := newPP(t)
	var gotFormat string
	swap(t, &getLyrics, func(_ context.Context, _, _, _, _, format, _, _ string) (string, error) {
		gotFormat = format
		return "[00:01.00]hi", nil
	})
	tmp := filepath.Join(h.root, ".j.tmp")
	writeFile(t, tmp, "AUDIO")
	final := filepath.Join(h.root, "song.m4a")
	req := ExportRequest{AssetID: "1", OutputDir: h.root, Options: ExportOptions{SaveLrcSidecar: true, LrcFormat: "lrc"}}
	h.m.runPostProcess(h.ctx, req, h.job, TrackMeta{HasLyrics: true}, tmp, final)
	if gotFormat != "lrc" {
		t.Errorf("asked for %q", gotFormat)
	}
	b, err := os.ReadFile(filepath.Join(h.root, "song.lrc"))
	if err != nil || string(b) != "[00:01.00]hi" {
		t.Fatalf("sidecar: %q %v", b, err)
	}
	if h.phase() != PhaseDone {
		t.Errorf("phase=%s err=%s", h.phase(), h.job.Error)
	}
}

// ── execute, end to end with a fake provider ────────────────────────────────

type srcFn func(context.Context, io.Writer) error

func (f srcFn) Stream(ctx context.Context, w io.Writer) error { return f(ctx, w) }

// scriptedProvider serves a song, or a music video with separate video and audio tracks.
type scriptedProvider struct {
	mu                 sync.Mutex
	opens              int
	openErr            error
	video              bool
	audioErr, videoErr error
}

func (p *scriptedProvider) Open(context.Context, media.OpenRequest) (*media.Session, error) {
	p.mu.Lock()
	p.opens++
	p.mu.Unlock()
	if p.openErr != nil {
		return nil, p.openErr
	}
	track := func(kind pipeline.StreamKind, payload string, err error) media.Track {
		return media.Track{Kind: kind, Codec: pipeline.CodecAAC, Open: func(context.Context) (*pipeline.Stream, error) {
			return &pipeline.Stream{Kind: kind, Codec: pipeline.CodecAAC, Source: srcFn(func(_ context.Context, w io.Writer) error {
				if err != nil {
					return err
				}
				_, werr := w.Write([]byte(payload))
				return werr
			})}, nil
		}}
	}
	s := &media.Session{Kind: "song", Tracks: []media.Track{track(pipeline.KindAudio, "AUDIO-PAYLOAD", p.audioErr)}}
	if p.video {
		s.Kind = "mv"
		s.Tracks = append(s.Tracks, track(pipeline.KindVideo, "VIDEO-PAYLOAD", p.videoErr))
	}
	return s, nil
}

type execHarness struct {
	m    *Manager
	p    *scriptedProvider
	out  string
	job  *ExportJob
	req  ExportRequest
	stop context.CancelFunc
	ctx  context.Context
}

func newExec(t *testing.T, p *scriptedProvider) *execHarness {
	t.Helper()
	pm := playback.NewWithProvider(p)
	t.Cleanup(pm.Close)
	m := &Manager{
		jobs:     make(map[string]*ExportJob),
		requests: make(map[string]ExportRequest),
		manager:  pm,
		queue:    pq.New[*workItem](),
		bw:       newBWController(pm.ForegroundStats, 0),
	}
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	job := &ExportJob{ID: "job1", AssetID: "s1", Phase: PhaseQueued, ctx: ctx, cancel: cancel}
	m.jobs[job.ID] = job
	out := t.TempDir()
	return &execHarness{m: m, p: p, out: out, job: job, ctx: ctx, stop: cancel, req: ExportRequest{
		AssetID: "s1", OutputDir: out, FilenameTemplate: "{album_artist}/{title}", Token: "tok",
	}}
}

func (h *execHarness) run() {
	h.m.requests[h.job.ID] = h.req
	h.m.execute(&workItem{job: h.job, req: h.req, ctx: h.ctx})
	h.m.active.Wait()
}

func (h *execHarness) state() (Phase, string, string) {
	h.m.mu.RLock()
	defer h.m.mu.RUnlock()
	return h.job.Phase, h.job.Error, h.job.Output
}

func TestExecuteExportsASong(t *testing.T) {
	apiSong(t, songJSON, nil)
	h := newExec(t, &scriptedProvider{})
	h.run()
	phase, errMsg, out := h.state()
	if phase != PhaseDone {
		t.Fatalf("phase=%s err=%s", phase, errMsg)
	}
	b, err := os.ReadFile(out)
	if err != nil || string(b) != "AUDIO-PAYLOAD" {
		t.Fatalf("output %q: %q %v", out, b, err)
	}
	if !strings.HasPrefix(out, filepath.Join(h.out, "Artist")) || filepath.Ext(out) != ".m4a" {
		t.Errorf("output path %q", out)
	}
	if h.job.Title != "Song" || h.job.ArtistName != "Artist" || h.job.Source != SourceNetwork {
		t.Errorf("job: %+v", h.job)
	}
	if h.job.BytesTotal <= 0 {
		t.Error("the estimated size should be set from the duration")
	}
	leftovers, _ := filepath.Glob(filepath.Join(h.out, "*", ".*.tmp"))
	if len(leftovers) != 0 {
		t.Errorf("temp files left: %v", leftovers)
	}
}

func TestExecuteExportsALyricsSidecarForASong(t *testing.T) {
	apiSong(t, songJSON, nil)
	swap(t, &getLyrics, func(context.Context, string, string, string, string, string, string, string) (string, error) {
		return "[00:00.50]la la", nil
	})
	h := newExec(t, &scriptedProvider{})
	h.req.Options = ExportOptions{SaveLrcSidecar: true, LrcFormat: "lrc"}
	h.run()
	if phase, e, out := h.state(); phase != PhaseDone {
		t.Fatalf("phase=%s err=%s", phase, e)
	} else if b, err := os.ReadFile(strings.TrimSuffix(out, filepath.Ext(out)) + ".lrc"); err != nil || string(b) != "[00:00.50]la la" {
		t.Errorf("sidecar: %q %v", b, err)
	}
}

func TestExecuteExportsAMusicVideo(t *testing.T) {
	apiVideo(t, videoJSON, nil)
	ff, log := fakeTool(t, "ffmpeg")
	h := newExec(t, &scriptedProvider{video: true})
	h.req.AssetID = "v1"
	h.req.Capabilities.Video = true
	h.req.Options = ExportOptions{FFmpegPath: ff}
	h.run()
	phase, errMsg, out := h.state()
	if phase != PhaseDone {
		t.Fatalf("phase=%s err=%s", phase, errMsg)
	}
	if b, _ := os.ReadFile(out); string(b) != "VIDEO-PAYLOAD" { // the fake ffmpeg copies the first input
		t.Errorf("muxed output %q", b)
	}
	if l := readLog(t, log); !strings.Contains(l, ".video") || !strings.Contains(l, ".audio") {
		t.Errorf("ffmpeg inputs: %q", l)
	}
	for _, leftover := range []string{".video", ".audio"} {
		if m, _ := filepath.Glob(filepath.Join(h.out, "*", "*"+leftover)); len(m) != 0 {
			t.Errorf("%s temp left: %v", leftover, m)
		}
	}
}

func TestExecuteMusicVideoWithLyricsEmbedsAndWritesASidecar(t *testing.T) {
	apiVideo(t, videoJSON, nil)
	lyricsReturning(t, ttmlSample, nil)
	ff, log := fakeTool(t, "ffmpeg")
	h := newExec(t, &scriptedProvider{video: true})
	h.req.AssetID = "v1"
	h.req.Capabilities.Video = true
	h.req.Options = ExportOptions{FFmpegPath: ff, EmbedLyrics: true, SaveLrcSidecar: true, LrcFormat: "srt"}
	h.run()
	phase, errMsg, out := h.state()
	if phase != PhaseDone {
		t.Fatalf("phase=%s err=%s", phase, errMsg)
	}
	if b, err := os.ReadFile(strings.TrimSuffix(out, filepath.Ext(out)) + ".srt"); err != nil || !strings.Contains(string(b), "Hello world") {
		t.Errorf("srt sidecar: %q %v", b, err)
	}
	if !strings.Contains(readLog(t, log), ".srt") {
		t.Error("no subtitle embed")
	}
}

func TestExecuteFailures(t *testing.T) {
	t.Run("catalog lookup fails", func(t *testing.T) {
		apiSong(t, "", errors.New("api down"))
		apiAlbum(t, "", errors.New("api down"))
		h := newExec(t, &scriptedProvider{})
		h.run()
		if phase, e, _ := h.state(); phase != PhaseFailed || !strings.Contains(e, "api down") {
			t.Errorf("phase=%s err=%q", phase, e)
		}
		if h.p.opens != 0 {
			t.Error("no session may be opened when the lookup failed")
		}
	})
	t.Run("video lookup fails", func(t *testing.T) {
		apiVideo(t, `{"data":[]}`, nil)
		h := newExec(t, &scriptedProvider{video: true})
		h.req.Capabilities.Video = true
		h.run()
		if phase, e, _ := h.state(); phase != PhaseFailed || !strings.Contains(e, "music video") {
			t.Errorf("phase=%s err=%q", phase, e)
		}
	})
	t.Run("template escapes the output folder", func(t *testing.T) {
		apiSong(t, songJSON, nil)
		h := newExec(t, &scriptedProvider{})
		h.req.FilenameTemplate = "../../escape/{title}"
		h.run()
		if phase, e, _ := h.state(); phase != PhaseFailed || !strings.Contains(e, "escapes") {
			t.Errorf("phase=%s err=%q", phase, e)
		}
		if h.p.opens != 0 {
			t.Error("must fail before downloading")
		}
	})
	t.Run("cancelled before it starts", func(t *testing.T) {
		apiSong(t, songJSON, nil)
		h := newExec(t, &scriptedProvider{})
		h.stop()
		h.run()
		if phase, _, _ := h.state(); phase != PhaseCancelled {
			t.Errorf("phase=%s", phase)
		}
		if h.p.opens != 0 {
			t.Error("a cancelled job must not open a session")
		}
	})
	t.Run("session cannot be opened", func(t *testing.T) {
		apiSong(t, songJSON, nil)
		h := newExec(t, &scriptedProvider{openErr: errors.New("no licence")})
		h.run()
		if phase, e, _ := h.state(); phase != PhaseFailed || !strings.Contains(e, "open session") || !strings.Contains(e, "no licence") {
			t.Errorf("phase=%s err=%q", phase, e)
		}
	})
	t.Run("audio stream fails and leaves no temp file", func(t *testing.T) {
		apiSong(t, songJSON, nil)
		h := newExec(t, &scriptedProvider{audioErr: errors.New("cdn reset")})
		h.run()
		if phase, e, _ := h.state(); phase != PhaseFailed || !strings.Contains(e, "stream") || !strings.Contains(e, "cdn reset") {
			t.Errorf("phase=%s err=%q", phase, e)
		}
		if m, _ := filepath.Glob(filepath.Join(h.out, "*", ".*")); len(m) != 0 {
			t.Errorf("temp left: %v", m)
		}
	})
	t.Run("output folder cannot be created", func(t *testing.T) {
		apiSong(t, songJSON, nil)
		h := newExec(t, &scriptedProvider{})
		blocker := filepath.Join(h.out, "Artist")
		writeFile(t, blocker, "a file where the artist folder should be")
		h.run()
		if phase, e, _ := h.state(); phase != PhaseFailed || !strings.Contains(e, "mkdir") {
			t.Errorf("phase=%s err=%q", phase, e)
		}
	})
}

func TestExecuteSkipsAnExistingFileWithTheSkipPolicy(t *testing.T) {
	apiSong(t, songJSON, nil)
	h := newExec(t, &scriptedProvider{})
	h.req.Options.OverwritePolicy = "skip"
	existing := filepath.Join(h.out, "Artist", "Song.m4a")
	writeFile(t, existing, "OLD")
	h.run()
	phase, e, out := h.state()
	if phase != PhaseDone {
		t.Fatalf("phase=%s err=%s", phase, e)
	}
	if out != existing {
		t.Errorf("output %q, want the existing file", out)
	}
	if b, _ := os.ReadFile(existing); string(b) != "OLD" {
		t.Error("the existing file was overwritten")
	}
	if h.p.opens != 0 {
		t.Error("a skipped export must not download")
	}
}

func TestExecuteExpandsACollection(t *testing.T) {
	swap(t, &getPlaylistResp, func(context.Context, string, string, string, string, string) (*ampapi.PlaylistResp, error) {
		return decode[ampapi.PlaylistResp](t, `{"data":[{"relationships":{"tracks":{"data":[{"id":"a","type":"songs"}]}}}]}`), nil
	})
	h := newExec(t, &scriptedProvider{})
	h.req.Capabilities.Playlist = true
	h.run()
	if _, ok := h.m.jobs[h.job.ID]; ok {
		t.Error("the playlist job must be replaced by its tracks")
	}
	if p, _, _ := h.state(); p == PhaseFailed {
		t.Errorf("expansion must not fail the job")
	}
	if h.p.opens != 0 {
		t.Error("the collection itself is never downloaded")
	}
}

func TestExecuteRecoversFromAPanic(t *testing.T) {
	swap(t, &getSongResp, func(context.Context, string, string, string, string) (*ampapi.SongResp, error) {
		panic("decoder blew up")
	})
	h := newExec(t, &scriptedProvider{})
	h.run()
	if phase, e, _ := h.state(); phase != PhaseFailed || !strings.Contains(e, "panic") {
		t.Errorf("phase=%s err=%q", phase, e)
	}
}

// ── streamVideoAudio failure branches ───────────────────────────────────────

func TestStreamVideoAudioFailures(t *testing.T) {
	cases := map[string]struct {
		p     *scriptedProvider
		fail  bool
		wants string
	}{
		"video stream": {&scriptedProvider{video: true, videoErr: errors.New("v boom")}, false, "stream video"},
		"audio stream": {&scriptedProvider{video: true, audioErr: errors.New("a boom")}, false, "stream audio"},
		"mux":          {&scriptedProvider{video: true}, true, "mux video+audio"},
	}
	for name, c := range cases {
		t.Run(name, func(t *testing.T) {
			apiVideo(t, videoJSON, nil)
			ff, _ := fakeTool(t, "ffmpeg")
			if c.fail {
				t.Setenv("FAKE_FAIL", "1")
			}
			h := newExec(t, c.p)
			h.req.AssetID = "v1"
			h.req.Capabilities.Video = true
			h.req.Options = ExportOptions{FFmpegPath: ff}
			h.run()
			phase, e, _ := h.state()
			if phase != PhaseFailed || !strings.Contains(e, c.wants) {
				t.Errorf("phase=%s err=%q, want %q", phase, e, c.wants)
			}
			if m, _ := filepath.Glob(filepath.Join(h.out, "*", ".*")); len(m) != 0 {
				t.Errorf("temp files left: %v", m)
			}
		})
	}
}
