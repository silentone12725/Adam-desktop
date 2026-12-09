package export

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"

	"engine/internal/pq"
)

// ── fake tools ───────────────────────────────────────────────────────────────

// fakeTool writes an executable shell script named name into a new directory. It logs its arguments to
// $FAKE_LOG, exits 1 when $FAKE_FAIL is set, and otherwise copies the first -i input to the last argument.
func fakeTool(t *testing.T, name string) (path, logFile string) {
	t.Helper()
	if runtime.GOOS == "windows" {
		t.Skip("shell-script stand-ins for ffmpeg/vlc")
	}
	dir := t.TempDir()
	path = filepath.Join(dir, name)
	script := `#!/bin/sh
echo "$@" >> "$FAKE_LOG"
if [ -n "$FAKE_FAIL" ]; then exit 1; fi
src=""; prev=""
for a; do
  if [ "$prev" = "-i" ] && [ -z "$src" ]; then src="$a"; fi
  prev="$a"; last="$a"
done
if [ -n "$src" ]; then /bin/cp "$src" "$last"; fi
`
	if err := os.WriteFile(path, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	logFile = filepath.Join(dir, "calls.log")
	t.Setenv("FAKE_LOG", logFile)
	t.Setenv("FAKE_FAIL", "")
	return path, logFile
}

func readLog(t *testing.T, p string) string {
	t.Helper()
	b, _ := os.ReadFile(p)
	return string(b)
}

func writeFile(t *testing.T, p, content string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(p, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}

func fileContent(t *testing.T, p string) string {
	t.Helper()
	b, err := os.ReadFile(p)
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

func gone(p string) bool { _, err := os.Stat(p); return os.IsNotExist(err) }

// ── pure helpers ─────────────────────────────────────────────────────────────

func TestSanitizeMetaReplacesLineBreaksAndNul(t *testing.T) {
	if got := sanitizeMeta("a\nb\r\nc\x00d"); got != "a b  c d" {
		t.Fatalf("got %q", got)
	}
	if got := sanitizeMeta("plain ünïcode"); got != "plain ünïcode" {
		t.Fatalf("ordinary text must pass through, got %q", got)
	}
}

func TestDeriveCodecExt(t *testing.T) {
	cases := []struct {
		cap        ExportCapabilities
		opts       ExportOptions
		codec, ext string
	}{
		{ExportCapabilities{}, ExportOptions{}, "aac", "m4a"},
		{ExportCapabilities{Lossless: true}, ExportOptions{}, "alac", "m4a"},
		{ExportCapabilities{Lossless: true}, ExportOptions{ConvertToFLAC: true}, "alac", "flac"},
		{ExportCapabilities{Atmos: true}, ExportOptions{ConvertToFLAC: true}, "atmos", "m4a"},
		{ExportCapabilities{Video: true, Lossless: true}, ExportOptions{ConvertToFLAC: true}, "mv", "mp4"},
		{ExportCapabilities{}, ExportOptions{ConvertToFLAC: true}, "aac", "m4a"},
	}
	for i, c := range cases {
		codec, ext := deriveCodecExt(c.cap, c.opts)
		if codec != c.codec || ext != c.ext {
			t.Errorf("case %d: got %s/%s, want %s/%s", i, codec, ext, c.codec, c.ext)
		}
	}
}

func TestDeriveQuality(t *testing.T) {
	hi := []string{"lossless", "hi-res-lossless"}
	cases := []struct {
		cap    ExportCapabilities
		traits []string
		want   string
	}{
		{ExportCapabilities{Video: true, Atmos: true}, nil, "MV"},
		{ExportCapabilities{Atmos: true}, nil, "Atmos"},
		{ExportCapabilities{Lossless: true, HiRes: true}, hi, "Hi-Res Lossless"},
		{ExportCapabilities{Lossless: true, HiRes: false}, hi, "Lossless"},
		{ExportCapabilities{Lossless: true, HiRes: true}, []string{"lossless"}, "Lossless"},
		{ExportCapabilities{Lossless: true}, nil, "Lossless"},
		{ExportCapabilities{}, nil, "AAC"},
	}
	for i, c := range cases {
		if got := deriveQuality(c.cap, c.traits); got != c.want {
			t.Errorf("case %d: got %q, want %q", i, got, c.want)
		}
	}
}

func TestBitrateEstimateOrdering(t *testing.T) {
	aac := bitrateForCapabilities(ExportCapabilities{})
	alac := bitrateForCapabilities(ExportCapabilities{Lossless: true})
	atmos := bitrateForCapabilities(ExportCapabilities{Atmos: true})
	mv := bitrateForCapabilities(ExportCapabilities{Video: true})
	if !(aac < atmos && atmos < alac && alac < mv) {
		t.Fatalf("aac %d < atmos %d < alac %d < mv %d expected", aac, atmos, alac, mv)
	}
	if aac != 32 || mv != 1000 {
		t.Fatalf("aac=%d mv=%d", aac, mv)
	}
}

func TestNotFoundErr(t *testing.T) {
	if msg := notFoundErr("playlist p.1", nil).Error(); msg != "playlist p.1 not found or has no tracks" || strings.Contains(msg, "%!") {
		t.Fatalf("nil cause: %q", msg)
	}
	cause := errors.New("HTTP 500")
	err := notFoundErr("playlist p.1", cause)
	if !errors.Is(err, cause) || !strings.Contains(err.Error(), "playlist p.1") {
		t.Fatalf("the cause must be wrapped, got %v", err)
	}
}

func TestSlugify(t *testing.T) {
	cases := map[string]string{
		"Taylor Swift":         "taylor-swift",
		"AC/DC":                "acdc",
		"  Mr.  Brightside  ":  "mr-brightside",
		"Beyoncé":              "beyonc",
		"a__b..c":              "a-b-c",
		"":                     "",
		"!!!":                  "",
		"Rock & Roll - Part 2": "rock-roll-part-2",
	}
	for in, want := range cases {
		if got := slugify(in); got != want {
			t.Errorf("slugify(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestDefaultOutputDirHonoursXDGThenHome(t *testing.T) {
	t.Setenv("XDG_MUSIC_DIR", "/music/here")
	if got := defaultOutputDir(); got != filepath.Join("/music/here", "Adam-Downloads") {
		t.Fatalf("XDG dir ignored: %q", got)
	}
	if xdgMusicDir() != "/music/here" {
		t.Fatal("xdgMusicDir")
	}
	t.Setenv("XDG_MUSIC_DIR", "")
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("USERPROFILE", home)
	if got := defaultOutputDir(); got != filepath.Join(home, "Music", "Adam-Downloads") {
		t.Fatalf("home fallback = %q", got)
	}
	if h, err := userHomeDir(); err != nil || h != home {
		t.Fatalf("userHomeDir = %q, %v", h, err)
	}
	if homeDir() != home {
		t.Fatalf("homeDir = %q", homeDir())
	}
}

func TestArtworkURLSubstitutesSizeAndDefaults(t *testing.T) {
	if got := artworkURL("https://x/{w}x{h}bb.jpg", 600); got != "https://x/600x600bb.jpg" {
		t.Fatalf("got %q", got)
	}
	if got := artworkURL("https://x/{w}x{h}bb.jpg", 0); got != "https://x/3000x3000bb.jpg" {
		t.Fatalf("a missing size defaults to 3000, got %q", got)
	}
}

// ── progress, snapshots ──────────────────────────────────────────────────────

func TestEmitSetOutputAndSnapshots(t *testing.T) {
	var mu sync.Mutex
	var events []ExportEvent
	m := NewManager(nil, func(ev ExportEvent) { mu.Lock(); events = append(events, ev); mu.Unlock() }, Options{})
	t.Cleanup(m.Stop)
	job := &ExportJob{ID: "j1", AssetID: "a1", Phase: PhaseQueued, cancel: func() {}}
	m.mu.Lock()
	m.jobs[job.ID] = job
	m.mu.Unlock()

	m.advance(job, PhaseDownloading, 10)
	m.setOutput(job, "/out/x.m4a")
	m.advance(job, PhaseDone, 100)
	m.fail(job, errors.New("late")) // terminal: ignored

	mu.Lock()
	defer mu.Unlock()
	if len(events) != 2 || events[0].Phase != PhaseDownloading || events[1].Phase != PhaseDone || events[1].Output != "/out/x.m4a" || events[1].Percent != 100 {
		t.Fatalf("events = %+v", events)
	}
	got, ok := m.Get("j1")
	if !ok || got.Output != "/out/x.m4a" {
		t.Fatalf("Get = %+v, %v", got, ok)
	}
	if _, ok := m.Get("missing"); ok {
		t.Fatal("unknown id")
	}
	list := m.List()
	if len(list) != 1 || list[0].ID != "j1" {
		t.Fatalf("List = %+v", list)
	}
	list[0].Output = "tampered"
	if again, _ := m.Get("j1"); again.Output != "/out/x.m4a" {
		t.Fatal("List and Get must return copies")
	}
}

func TestConcurrentCancelAndRetryOfAFailedJob(t *testing.T) {
	m := &Manager{
		jobs:     make(map[string]*ExportJob),
		requests: make(map[string]ExportRequest),
		queue:    pq.New[*workItem](),
		bw:       newBWController(nil, 0),
	}
	m.run = func(item *workItem) { m.fail(item.job, errors.New("boom")) }
	go m.worker()
	t.Cleanup(m.queue.Close)

	j, err := m.Enqueue(ExportRequest{AssetID: "a", OutputDir: t.TempDir()})
	if err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		if got, ok := m.Get(j.ID); ok && got.Phase == PhaseFailed {
			break
		}
		time.Sleep(2 * time.Millisecond)
	}
	var wg sync.WaitGroup
	for i := 0; i < 8; i++ {
		wg.Add(2)
		go func() { defer wg.Done(); m.Cancel(j.ID) }()
		go func() { defer wg.Done(); m.Retry(j.ID, "t", "m") }()
	}
	wg.Wait()
	for _, got := range m.List() {
		if got.Phase == "" {
			t.Fatalf("job %s lost its phase", got.ID)
		}
	}
	if _, ok := m.Retry("no-such-job", "t", "m"); ok {
		t.Fatal("retrying an unknown job must fail")
	}
}

// ── file moves and copies ────────────────────────────────────────────────────

func TestMoveFileAndCopyFile(t *testing.T) {
	dir := t.TempDir()
	src := filepath.Join(dir, "src")
	writeFile(t, src, "payload")
	dst := filepath.Join(dir, "dst")
	if err := moveFile(src, dst); err != nil || fileContent(t, dst) != "payload" || !gone(src) {
		t.Fatalf("moveFile: %v", err)
	}
	if err := moveFile(filepath.Join(dir, "nope"), filepath.Join(dir, "x")); err == nil {
		t.Fatal("moving a missing file must fail")
	}
}

func TestCopyFileKeepsTheDestinationOnFailure(t *testing.T) {
	dir := t.TempDir()
	dst := filepath.Join(dir, "dst")
	writeFile(t, dst, "original")
	if err := copyFile(filepath.Join(dir, "missing"), dst); err == nil {
		t.Fatal("a missing source must fail")
	}
	if fileContent(t, dst) != "original" {
		t.Fatal("a failed copy must not touch the destination")
	}
	if err := copyFile(dst, filepath.Join(dir, "no-dir", "x")); err == nil {
		t.Fatal("an unwritable destination directory must fail")
	}
	src := filepath.Join(dir, "src")
	writeFile(t, src, "new")
	if err := copyFile(src, dst); err != nil || fileContent(t, dst) != "new" {
		t.Fatalf("copyFile over an existing file: %v", err)
	}
	entries, _ := os.ReadDir(dir)
	for _, e := range entries {
		if strings.HasPrefix(e.Name(), ".am-copy-") {
			t.Fatalf("temp file %s left behind", e.Name())
		}
	}
}

func TestCopyIntoNewClaimsTheNameOnce(t *testing.T) {
	dir := t.TempDir()
	src := filepath.Join(dir, "src")
	writeFile(t, src, "data")
	dst := filepath.Join(dir, "dst")
	if err := copyIntoNew(src, dst); err != nil || fileContent(t, dst) != "data" || !gone(src) {
		t.Fatalf("copyIntoNew: %v", err)
	}
	writeFile(t, src, "other")
	if err := copyIntoNew(src, dst); !errors.Is(err, os.ErrExist) {
		t.Fatalf("an existing destination must be refused with ErrExist, got %v", err)
	}
	if fileContent(t, dst) != "data" || fileContent(t, src) != "other" {
		t.Fatal("a refused copy must change neither file")
	}
	if err := copyIntoNew(filepath.Join(dir, "missing"), filepath.Join(dir, "fresh")); err == nil {
		t.Fatal("a missing source must fail")
	}
	if !gone(filepath.Join(dir, "fresh")) {
		t.Fatal("a failed copy must not leave a claimed empty destination")
	}
}

// ── external tools ───────────────────────────────────────────────────────────

func TestLookFFmpegAndFindVLC(t *testing.T) {
	if err := lookFFmpeg(filepath.Join(t.TempDir(), "no-such-ffmpeg")); !errors.Is(err, errFFmpegUnavailable) {
		t.Fatalf("got %v", err)
	}
	ff, _ := fakeTool(t, "ffmpeg")
	if err := lookFFmpeg(ff); err != nil {
		t.Fatal(err)
	}
	empty := t.TempDir()
	t.Setenv("PATH", empty)
	if _, ok := findVLC(""); ok {
		t.Fatal("nothing on PATH")
	}
	vlc, _ := fakeTool(t, "vlc")
	if got, ok := findVLC(vlc); !ok || got != vlc {
		t.Fatalf("an explicit path wins, got %q %v", got, ok)
	}
	dir := filepath.Dir(vlc)
	t.Setenv("PATH", dir)
	if got, ok := findVLC(""); !ok || got != "vlc" {
		t.Fatalf("falls back to vlc on PATH, got %q %v", got, ok)
	}
	cvlc := filepath.Join(dir, "cvlc")
	if err := os.WriteFile(cvlc, []byte("#!/bin/sh\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	if got, ok := findVLC(""); !ok || got != "cvlc" {
		t.Fatalf("the headless cvlc is preferred, got %q %v", got, ok)
	}
}

func TestRunFFmpegBuildsTheCommandAndReportsFailure(t *testing.T) {
	ff, logf := fakeTool(t, "ffmpeg")
	dir := t.TempDir()
	src, dst, art := filepath.Join(dir, "in.m4a"), filepath.Join(dir, "out.flac"), filepath.Join(dir, "art.jpg")
	writeFile(t, src, "audio")
	writeFile(t, art, "jpg")
	meta := TrackMeta{Title: "T\nX", ArtistName: "A", AlbumArtist: "AA", AlbumName: "Al", TrackNumber: 2, TrackTotal: 9,
		DiscNumber: 1, DiscTotal: 2, ReleaseDate: "2024-01-02", Genre: "Pop", Composer: "C", Copyright: "(c)",
		RecordLabel: "L", Isrc: "ISRC1", UPC: "UPC1"}

	if err := runFFmpeg(context.Background(), ff, src, art, dst, meta); err != nil {
		t.Fatal(err)
	}
	if fileContent(t, dst) != "audio" {
		t.Fatal("the fake copies the input to the output")
	}
	log := readLog(t, logf)
	for _, want := range []string{"-map 1:v", "title=T X", "artist=A", "track=2/9", "disc=1/2", "date=2024-01-02", "publisher=L", "isrc=ISRC1", "barcode=UPC1", "-y " + dst} {
		if !strings.Contains(log, want) {
			t.Errorf("command line lacks %q:\n%s", want, log)
		}
	}
	os.Remove(logf)
	if err := runFFmpeg(context.Background(), ff, src, "", dst, TrackMeta{}); err != nil {
		t.Fatal(err)
	}
	if log := readLog(t, logf); !strings.Contains(log, "0:v?") || strings.Contains(log, "-metadata") {
		t.Fatalf("without art the source cover is copied optionally and empty meta adds no tags:\n%s", log)
	}
	t.Setenv("FAKE_FAIL", "1")
	if err := runFFmpeg(context.Background(), ff, src, "", dst, TrackMeta{}); err == nil {
		t.Fatal("a failing ffmpeg must be reported")
	}
	if err := runFFmpeg(context.Background(), filepath.Join(dir, "absent"), src, "", dst, TrackMeta{}); !errors.Is(err, errFFmpegUnavailable) {
		t.Fatalf("a missing binary = %v", err)
	}
}

func TestTagFLACMuxAndSubtitleCommands(t *testing.T) {
	ff, logf := fakeTool(t, "ffmpeg")
	dir := t.TempDir()
	raw, out := filepath.Join(dir, "raw.flac"), filepath.Join(dir, "out.flac")
	writeFile(t, raw, "flacdata")
	if err := tagFLAC(context.Background(), ff, raw, "", out, TrackMeta{Title: "Song", TrackNumber: 1}); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(readLog(t, logf), "-compression_level 8") || fileContent(t, out) != "flacdata" {
		t.Fatal("tagFLAC command or output wrong")
	}
	art := filepath.Join(dir, "a.jpg")
	writeFile(t, art, "j")
	os.Remove(logf)
	if err := tagFLAC(context.Background(), ff, raw, art, out, TrackMeta{}); err != nil || !strings.Contains(readLog(t, logf), "attached_pic") {
		t.Fatalf("with art: %v\n%s", err, readLog(t, logf))
	}

	video, audio, mp4 := filepath.Join(dir, "v.mp4"), filepath.Join(dir, "a.m4a"), filepath.Join(dir, "mv.mp4")
	writeFile(t, video, "video")
	writeFile(t, audio, "audio")
	if err := muxVideoAudio(context.Background(), ff, video, audio, mp4); err != nil || fileContent(t, mp4) != "video" {
		t.Fatalf("mux: %v", err)
	}
	srt := filepath.Join(dir, "s.srt")
	writeFile(t, srt, "1\n")
	if err := addSubtitleTrack(context.Background(), ff, mp4, srt); err != nil {
		t.Fatalf("subtitles: %v", err)
	}
	if !gone(mp4 + ".sub.mp4") {
		t.Fatal("the intermediate subtitle file must be renamed away")
	}
	t.Setenv("FAKE_FAIL", "1")
	writeFile(t, mp4, "keep")
	if err := addSubtitleTrack(context.Background(), ff, mp4, srt); err == nil {
		t.Fatal("a failing ffmpeg must be reported")
	}
	if fileContent(t, mp4) != "keep" || !gone(mp4+".sub.mp4") {
		t.Fatal("a failed subtitle pass must leave the video untouched and clean up")
	}
	if err := muxVideoAudio(context.Background(), ff, video, audio, mp4); err == nil {
		t.Fatal("mux failure must be reported")
	}
	if err := tagFLAC(context.Background(), ff, raw, "", out, TrackMeta{}); err == nil {
		t.Fatal("tagFLAC failure must be reported")
	}
}

func TestRunVLCToFLACEscapesTheDestination(t *testing.T) {
	vlc, logf := fakeTool(t, "vlc")
	dst := filepath.Join(t.TempDir(), "a,b{1}.flac")
	if err := runVLCToFLAC(context.Background(), vlc, "/src.m4a", dst); err != nil {
		t.Fatal(err)
	}
	log := readLog(t, logf)
	if !strings.Contains(log, `a\,b\{1\}.flac`) {
		t.Fatalf("sout must escape , { }:\n%s", log)
	}
	for _, want := range []string{"--no-video", "--play-and-exit", "acodec=flac"} {
		if !strings.Contains(log, want) {
			t.Errorf("missing %q", want)
		}
	}
	t.Setenv("FAKE_FAIL", "1")
	if err := runVLCToFLAC(context.Background(), vlc, "/src.m4a", dst); err == nil {
		t.Fatal("a failing vlc must be reported")
	}
}

// ── artwork ──────────────────────────────────────────────────────────────────

func artServer(t *testing.T, status int, ctype string, body []byte, hits *int) string {
	t.Helper()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if hits != nil {
			*hits++
		}
		w.Header().Set("Content-Type", ctype)
		w.WriteHeader(status)
		w.Write(body)
	}))
	t.Cleanup(srv.Close)
	return srv.URL
}

func TestDownloadArtworkBytesAndPictureTypes(t *testing.T) {
	u := artServer(t, 200, "image/png", []byte("PNGDATA"), nil)
	data, ct, err := downloadArtworkBytes(context.Background(), u+"/{w}x{h}.png", 100)
	if err != nil || string(data) != "PNGDATA" || ct != "image/png" {
		t.Fatalf("got %q %q %v", data, ct, err)
	}
	pic, err := fetchArtworkPicture(context.Background(), u, 100)
	if err != nil || string(pic.Data) != "PNGDATA" {
		t.Fatalf("picture: %+v %v", pic, err)
	}
	jpg := artServer(t, 200, "image/jpeg", []byte("JPG"), nil)
	jp, err := fetchArtworkPicture(context.Background(), jpg, 0)
	if err != nil || jp.Format == pic.Format {
		t.Fatalf("a JPEG and a PNG must be told apart: %v %v", jp, err)
	}
}

func TestDownloadArtworkErrorsStopQuickly(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, _, err := downloadArtworkBytes(ctx, artServer(t, 500, "text/plain", nil, nil), 100); err == nil {
		t.Fatal("a cancelled context must stop the retries")
	}
	if _, _, err := fetchArtworkURL(context.Background(), artServer(t, 404, "text/plain", nil, nil)); err == nil || !strings.Contains(err.Error(), "404") {
		t.Fatalf("a non-200 must report its status, got %v", err)
	}
	if _, _, err := fetchArtworkURL(context.Background(), "http://127.0.0.1:1/x"); err == nil {
		t.Fatal("a refused connection must fail")
	}
	if _, _, err := fetchArtworkURL(context.Background(), "::bad url::"); err == nil {
		t.Fatal("a malformed URL must fail")
	}
}

func TestFetchArtworkURLRejectsOversizedBodies(t *testing.T) {
	big := make([]byte, maxArtworkBytes+10)
	if _, _, err := fetchArtworkURL(context.Background(), artServer(t, 200, "image/jpeg", big, nil)); err == nil {
		t.Fatal("an artwork body over the cap must be refused")
	}
}

func TestDownloadArtworkToTemp(t *testing.T) {
	dir := t.TempDir()
	raw := filepath.Join(dir, "raw.flac")
	u := artServer(t, 200, "image/jpeg", []byte("JPEG"), nil)
	meta := TrackMeta{ArtworkURL: u}
	var req ExportRequest

	if got := downloadArtworkToTemp(context.Background(), req, meta, raw); got != "" {
		t.Fatalf("artwork not requested: %q", got)
	}
	req.Options.EmbedArtwork = true
	if got := downloadArtworkToTemp(context.Background(), req, TrackMeta{}, raw); got != "" {
		t.Fatalf("no artwork URL: %q", got)
	}
	got := downloadArtworkToTemp(context.Background(), req, meta, raw)
	if got != raw+".art.jpg" || fileContent(t, got) != "JPEG" {
		t.Fatalf("got %q", got)
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	bad := TrackMeta{ArtworkURL: artServer(t, 500, "text/plain", nil, nil)}
	if got := downloadArtworkToTemp(ctx, req, bad, raw); got != "" {
		t.Fatalf("a failed download gives no file, got %q", got)
	}
}

func TestTagFileRejectsANonMP4(t *testing.T) {
	p := filepath.Join(t.TempDir(), "x.m4a")
	writeFile(t, p, "this is not an mp4")
	err := TagFile(p, TrackMeta{Title: "T", ContentRating: "explicit", Genre: "Pop"}, TagOptions{})
	if err == nil {
		t.Fatal("tagging a non-MP4 file must fail rather than corrupt it")
	}
	if fileContent(t, p) != "this is not an mp4" {
		t.Fatal("a failed tag must leave the file as it was")
	}
	err = TagFile(p, TrackMeta{ContentRating: "clean", ArtworkURL: artServer(t, 200, "image/png", []byte("P"), nil)}, TagOptions{EmbedArtwork: true})
	if err == nil {
		t.Fatal("still not an mp4")
	}
	if err := TagFile(filepath.Join(t.TempDir(), "absent.m4a"), TrackMeta{}, TagOptions{}); err == nil {
		t.Fatal("a missing file must fail")
	}
}

// ── FLAC conversion ──────────────────────────────────────────────────────────

func flacReq(ff, vlc string) ExportRequest {
	var r ExportRequest
	r.AssetID = "42"
	r.Options.FFmpegPath = ff
	r.Options.VLCPath = vlc
	r.Capabilities.Lossless = true
	return r
}

func TestConvertFLACWithFFmpegOnly(t *testing.T) {
	ff, _ := fakeTool(t, "ffmpeg")
	t.Setenv("PATH", t.TempDir()) // no VLC anywhere
	dir := t.TempDir()
	tmp, final := filepath.Join(dir, "x.tmp"), filepath.Join(dir, "x.flac")
	writeFile(t, tmp, "alac")

	gotTmp, gotFinal := convertFLAC(context.Background(), flacReq(ff, ""), TrackMeta{}, tmp, final)
	if gotTmp != tmp+".flac" || gotFinal != final || fileContent(t, gotTmp) != "alac" {
		t.Fatalf("got %q %q", gotTmp, gotFinal)
	}
	if !gone(tmp) {
		t.Fatal("the original is removed once converted")
	}

	writeFile(t, tmp, "alac")
	req := flacReq(ff, "")
	req.Options.KeepOriginal = true
	if gotTmp, _ = convertFLAC(context.Background(), req, TrackMeta{}, tmp, final); gone(tmp) || gotTmp != tmp+".flac" {
		t.Fatal("KeepOriginal must keep the source")
	}
}

func TestConvertFLACFallsBackToM4AWhenFFmpegFails(t *testing.T) {
	ff, _ := fakeTool(t, "ffmpeg")
	t.Setenv("PATH", t.TempDir())
	t.Setenv("FAKE_FAIL", "1")
	dir := t.TempDir()
	tmp, final := filepath.Join(dir, "x.tmp"), filepath.Join(dir, "x.flac")
	writeFile(t, tmp, "alac")
	gotTmp, gotFinal := convertFLAC(context.Background(), flacReq(ff, ""), TrackMeta{}, tmp, final)
	if gotTmp != tmp || gotFinal != filepath.Join(dir, "x.m4a") {
		t.Fatalf("a failed conversion keeps the m4a: got %q %q", gotTmp, gotFinal)
	}
	if fileContent(t, tmp) != "alac" {
		t.Fatal("the source must be untouched")
	}
}

func TestConvertFLACThroughVLCThenTag(t *testing.T) {
	ff, logf := fakeTool(t, "ffmpeg")
	vlcDir := t.TempDir()
	vlc := filepath.Join(vlcDir, "vlc")
	script := `#!/bin/sh
for a; do
  case "$a" in
    '#transcode'*) d="${a##*dst=}"; d="${d%\}}"; printf rawflac > "$d" ;;
  esac
done
`
	if err := os.WriteFile(vlc, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", t.TempDir())
	dir := t.TempDir()
	tmp, final := filepath.Join(dir, "x.tmp"), filepath.Join(dir, "x.flac")
	writeFile(t, tmp, "alac")

	req := flacReq(ff, vlc)
	gotTmp, _ := convertFLAC(context.Background(), req, TrackMeta{Title: "T"}, tmp, final)
	if gotTmp != tmp+".flac" || fileContent(t, gotTmp) != "rawflac" {
		t.Fatalf("VLC decode then ffmpeg tag: %q %q", gotTmp, readLog(t, logf))
	}
	if !gone(tmp) || !gone(tmp+".flac.raw.flac") {
		t.Fatal("source and raw intermediate must be removed")
	}

	// ffmpeg tagging fails both with and without art: the raw VLC output is kept as the result.
	writeFile(t, tmp, "alac")
	t.Setenv("FAKE_FAIL", "1")
	gotTmp, _ = convertFLAC(context.Background(), req, TrackMeta{}, tmp, final)
	if fileContent(t, gotTmp) != "rawflac" {
		t.Fatalf("with tagging unavailable the raw FLAC is kept, got %q", gotTmp)
	}
}

// ── post-processing ──────────────────────────────────────────────────────────

type ppHarness struct {
	m    *Manager
	root string
	job  *ExportJob
	ctx  context.Context
	stop context.CancelFunc
}

func newPP(t *testing.T) *ppHarness {
	t.Helper()
	root := t.TempDir()
	m := NewManager(nil, nil, Options{OutputRoots: []string{root}})
	t.Cleanup(m.Stop)
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	job := &ExportJob{ID: "j", AssetID: "1", Phase: PhaseDownloading, ctx: ctx, cancel: cancel}
	m.mu.Lock()
	m.jobs[job.ID] = job
	m.mu.Unlock()
	return &ppHarness{m: m, root: root, job: job, ctx: ctx, stop: cancel}
}

func (h *ppHarness) phase() Phase {
	h.m.mu.RLock()
	defer h.m.mu.RUnlock()
	return h.job.Phase
}

func TestPostProcessMovesTheFileAndFinishesTheJob(t *testing.T) {
	h := newPP(t)
	tmp, final := filepath.Join(h.root, "work", "x.tmp"), filepath.Join(h.root, "out", "Song.m4a")
	writeFile(t, tmp, "audio")
	if err := os.MkdirAll(filepath.Dir(final), 0o755); err != nil {
		t.Fatal(err)
	}
	var req ExportRequest
	req.AssetID = "1"
	h.m.runPostProcess(h.ctx, req, h.job, TrackMeta{Title: "Song"}, tmp, final)

	if h.phase() != PhaseDone || h.job.Percent != 100 || h.job.Output != final {
		t.Fatalf("phase %s pct %d out %q err %q", h.phase(), h.job.Percent, h.job.Output, h.job.Error)
	}
	if fileContent(t, final) != "audio" || !gone(tmp) {
		t.Fatal("the file must end at the final path with no temp left")
	}
}

func TestPostProcessOverwritePolicies(t *testing.T) {
	cases := []struct {
		policy   string
		wantPath string // relative to the out dir
		wantBody map[string]string
	}{
		{"skip", "Song.m4a", map[string]string{"Song.m4a": "existing"}},
		{"", "Song.m4a", map[string]string{"Song.m4a": "existing"}},
		{"overwrite", "Song.m4a", map[string]string{"Song.m4a": "new"}},
		{"rename", "Song (1).m4a", map[string]string{"Song.m4a": "existing", "Song (1).m4a": "new"}},
	}
	for _, c := range cases {
		t.Run("policy="+c.policy, func(t *testing.T) {
			h := newPP(t)
			out := filepath.Join(h.root, "out")
			final := filepath.Join(out, "Song.m4a")
			writeFile(t, final, "existing")
			tmp := filepath.Join(h.root, "work", "x.tmp")
			writeFile(t, tmp, "new")
			var req ExportRequest
			req.Options.OverwritePolicy = c.policy
			h.m.runPostProcess(h.ctx, req, h.job, TrackMeta{}, tmp, final)
			if h.phase() != PhaseDone || h.job.Output != filepath.Join(out, c.wantPath) {
				t.Fatalf("phase %s output %q err %q", h.phase(), h.job.Output, h.job.Error)
			}
			for name, body := range c.wantBody {
				if fileContent(t, filepath.Join(out, name)) != body {
					t.Errorf("%s = %q, want %q", name, fileContent(t, filepath.Join(out, name)), body)
				}
			}
			if !gone(tmp) {
				t.Error("the temp file must be consumed or removed")
			}
		})
	}
}

func TestPostProcessCancelledLeavesNothingBehind(t *testing.T) {
	h := newPP(t)
	tmp, final := filepath.Join(h.root, "x.tmp"), filepath.Join(h.root, "out", "Song.m4a")
	writeFile(t, tmp, "audio")
	h.stop()
	var req ExportRequest
	h.m.runPostProcess(h.ctx, req, h.job, TrackMeta{}, tmp, final)
	if h.phase() != PhaseCancelled {
		t.Fatalf("phase = %s", h.phase())
	}
	if !gone(tmp) || !gone(final) {
		t.Fatal("a cancelled export must leave no file")
	}
}

func TestPostProcessRefusesAFolderOutsideTheAllowedRoots(t *testing.T) {
	h := newPP(t)
	outside := t.TempDir()
	tmp, final := filepath.Join(h.root, "x.tmp"), filepath.Join(outside, "Song.m4a")
	writeFile(t, tmp, "audio")
	var req ExportRequest
	h.m.runPostProcess(h.ctx, req, h.job, TrackMeta{}, tmp, final)
	if h.phase() != PhaseFailed || !strings.Contains(h.job.Error, "allowed export directories") {
		t.Fatalf("phase %s err %q", h.phase(), h.job.Error)
	}
	if !gone(final) || !gone(tmp) {
		t.Fatal("nothing may land outside the roots and the temp file must go")
	}
}

func TestPostProcessMoveFailureFailsTheJob(t *testing.T) {
	h := newPP(t)
	tmp := filepath.Join(h.root, "x.tmp")
	writeFile(t, tmp, "audio")
	final := filepath.Join(h.root, "no-such-dir", "Song.m4a")
	var req ExportRequest
	h.m.runPostProcess(h.ctx, req, h.job, TrackMeta{}, tmp, final)
	if h.phase() != PhaseFailed || !strings.Contains(h.job.Error, "move to") {
		t.Fatalf("phase %s err %q", h.phase(), h.job.Error)
	}
	if !gone(tmp) {
		t.Fatal("the temp file is removed after a failed move")
	}
}

func TestPostProcessSkipsLyricsWhenTheTrackHasNone(t *testing.T) {
	h := newPP(t)
	out := filepath.Join(h.root, "out")
	final := filepath.Join(out, "Song.m4a")
	tmp := filepath.Join(h.root, "x.tmp")
	writeFile(t, tmp, "audio")
	if err := os.MkdirAll(out, 0o755); err != nil {
		t.Fatal(err)
	}
	var req ExportRequest
	req.Options.EmbedLyrics, req.Options.SaveLrcSidecar = true, true
	h.m.runPostProcess(h.ctx, req, h.job, TrackMeta{HasLyrics: false}, tmp, final) // no lyrics: no network call
	if h.phase() != PhaseDone {
		t.Fatalf("phase %s err %q", h.phase(), h.job.Error)
	}
	if entries, _ := os.ReadDir(out); len(entries) != 1 {
		t.Fatalf("no sidecar may be written, found %d files", len(entries))
	}
}

func TestPostProcessConvertsToFLAC(t *testing.T) {
	ff, _ := fakeTool(t, "ffmpeg")
	t.Setenv("PATH", t.TempDir())
	h := newPP(t)
	out := filepath.Join(h.root, "out")
	if err := os.MkdirAll(out, 0o755); err != nil {
		t.Fatal(err)
	}
	tmp, final := filepath.Join(h.root, "x.tmp"), filepath.Join(out, "Song.flac")
	writeFile(t, tmp, "alac")
	req := flacReq(ff, "")
	req.Options.ConvertToFLAC = true
	h.m.runPostProcess(h.ctx, req, h.job, TrackMeta{}, tmp, final)
	if h.phase() != PhaseDone || h.job.Output != final || fileContent(t, final) != "alac" {
		t.Fatalf("phase %s output %q err %q", h.phase(), h.job.Output, h.job.Error)
	}

	// A conversion that cannot run still delivers the m4a, under the m4a name.
	t.Setenv("FAKE_FAIL", "1")
	h2 := newPP(t)
	out2 := filepath.Join(h2.root, "out")
	if err := os.MkdirAll(out2, 0o755); err != nil {
		t.Fatal(err)
	}
	tmp2, final2 := filepath.Join(h2.root, "y.tmp"), filepath.Join(out2, "Song.flac")
	writeFile(t, tmp2, "alac")
	h2.m.runPostProcess(h2.ctx, req, h2.job, TrackMeta{}, tmp2, final2)
	if h2.phase() != PhaseDone || h2.job.Output != filepath.Join(out2, "Song.m4a") {
		t.Fatalf("fallback: phase %s output %q err %q", h2.phase(), h2.job.Output, h2.job.Error)
	}
}

func TestExpandCollectionIgnoresNonPlaylists(t *testing.T) {
	m := NewManager(nil, nil, Options{})
	t.Cleanup(m.Stop)
	job := &ExportJob{ID: "j", Phase: PhaseResolving}
	var req ExportRequest
	if m.expandCollection(context.Background(), req, job, "us", "en-US") {
		t.Fatal("a single track is not a collection")
	}
	if job.Phase != PhaseResolving {
		t.Fatal("the job must be left alone")
	}
}

func TestFetchMVLyricsWithoutLyricsReturnsEmpty(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	cancel() // the lyrics request fails at once: no network is used
	if got := fetchMVLyrics(ctx, "us", "1", "en-US", "tok", "mut", filepath.Join(t.TempDir(), "x.mp4"), ExportOptions{}); got != "" {
		t.Fatalf("got %q", got)
	}
}
