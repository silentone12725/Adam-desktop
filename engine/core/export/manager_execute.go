package export

import (
	"context"
	"fmt"
	"io"
	"log"
	"os"
	"path/filepath"
	"strings"
	"time"

	"engine/core/pipeline"
	"engine/core/playback"
)

// execute runs one export job through the full pipeline.
func (m *Manager) execute(item *workItem) {
	job := item.job
	req := item.req
	ctx := item.ctx

	defer func() {
		if r := recover(); r != nil {
			m.fail(job, fmt.Errorf("panic: %v", r))
		}
	}()

	// Cancelled between Pop and here: end cleanly without doing any work.
	if ctx.Err() != nil {
		m.fail(job, ctx.Err())
		return
	}

	// ── Phase 1: Resolve catalog metadata ────────────────────────────────
	m.advance(job, PhaseResolving, 0)

	sf := req.Storefront
	if sf == "" {
		sf = "us"
	}
	lang := req.Language
	if lang == "" {
		lang = "en-US"
	}

	// ── Playlist expansion (before per-track resolution) ─────────────────
	if m.expandCollection(ctx, req, job, sf, lang) {
		return
	}

	var ra resolvedAttrs
	if req.Capabilities.Video {
		var err error
		ra, err = fetchVideoAttrs(ctx, sf, req.AssetID, lang, req.Token, req.Options)
		if err != nil {
			m.fail(job, err)
			return
		}
	} else {
		var expanded bool
		var err error
		ra, expanded, err = m.fetchSongAttrsOrExpand(ctx, sf, req, job, lang)
		if expanded {
			return
		}
		if err != nil {
			m.fail(job, err)
			return
		}
	}

	codec, ext := deriveCodecExt(req.Capabilities, req.Options)

	m.mu.Lock()
	job.Title = ra.trackName
	job.ArtistName = ra.artistName
	job.ArtworkURL = ra.artworkURL
	m.mu.Unlock()

	meta := TrackMeta{
		Title:         ra.trackName,
		ArtistName:    ra.artistName,
		AlbumArtist:   ra.artistName,
		AlbumName:     ra.albumName,
		TrackNumber:   ra.trackNumber,
		TrackTotal:    ra.trackTotal,
		DiscNumber:    ra.discNumber,
		ReleaseDate:   ra.releaseDate,
		Genre:         ra.genreStr,
		Composer:      ra.composerName,
		Copyright:     ra.copyright,
		RecordLabel:   ra.recordLabel,
		Isrc:          ra.isrc,
		UPC:           ra.upc,
		ContentRating: ra.contentRating,
		DurationMs:    ra.durationMs,
		ArtworkURL:    ra.artworkURL,
		HasLyrics:     ra.hasLyrics,
	}

	quality := deriveQuality(req.Capabilities, ra.audioTraits)

	// Derive {tag} from ContentRating + Apple Digital Master flag.
	tag := ""
	switch ra.contentRating {
	case "explicit":
		tag = req.Options.ExplicitChoice
	case "clean":
		tag = req.Options.CleanChoice
	}
	if ra.isMastered {
		tag += req.Options.MasterChoice
	}

	vars := templateVar{
		Title:       ra.trackName,
		Artist:      ra.artistName,
		AlbumArtist: ra.artistName,
		Album:       ra.albumName,
		TrackNumber: ra.trackNumber,
		DiscNumber:  ra.discNumber,
		Year:        yearFromDate(ra.releaseDate),
		Genre:       ra.genreStr,
		Quality:     quality,
		Tag:         tag,
		ReleaseDate: ra.releaseDate,
		Isrc:        ra.isrc,
		SongID:      req.AssetID,
		URLArtist:   slugify(ra.artistName),
		Codec:       codec,
		Ext:         ext,
	}

	relPath := renderTemplate(req.FilenameTemplate, vars)
	outPath := filepath.Join(req.OutputDir, relPath)
	// Path traversal guard: ensure the final path is inside OutputDir.
	cleanOut := filepath.Clean(outPath)
	cleanDir := filepath.Clean(req.OutputDir)
	if !strings.HasPrefix(cleanOut, cleanDir+string(filepath.Separator)) {
		m.fail(job, fmt.Errorf("filename template escapes output directory"))
		return
	}

	// ── Phase 2: Overwrite check ──────────────────────────────────────────
	finalPath, skip := overwritePath(outPath, req.Options.OverwritePolicy)
	if skip {
		m.setOutput(job, finalPath)
		m.advance(job, PhaseDone, 100)
		return
	}

	// ── Phase 3: Download + decrypt via engine ────────────────────────────
	m.advance(job, PhaseDownloading, 0)

	tmpPath, ok := m.downloadToTemp(ctx, req, job, sf, lang, finalPath, ra.durationMs)
	if !ok {
		return
	}

	// ctx is the job's own context (not an HTTP request's), so post-processing
	// already survives client disconnects; keeping it lets Cancel/Stop end it.
	m.active.Add(1)
	go func() {
		defer m.active.Done()
		m.runPostProcess(ctx, req, job, meta, tmpPath, finalPath)
	}()
}

// downloadToTemp opens a playback session, streams to a temp file, and returns
// the temp file path. Returns ("", false) on any error (already called m.fail).
func (m *Manager) downloadToTemp(ctx context.Context, req ExportRequest, job *ExportJob, sf, lang, finalPath string, durationMs int) (string, bool) {
	// Exports are background work: they must not count as playback, or the
	// prefetcher would defer cache-warming while a download runs.
	ctx = playback.WithClass(ctx, playback.Background)
	if durationMs > 0 {
		m.mu.Lock()
		job.BytesTotal = int64(durationMs) * bitrateForCapabilities(req.Capabilities)
		m.mu.Unlock()
	}

	if err := ensureDir(filepath.Dir(finalPath)); err != nil {
		m.fail(job, fmt.Errorf("mkdir %s: %w", filepath.Dir(finalPath), err))
		return "", false
	}
	tmpPath := filepath.Join(filepath.Dir(finalPath), "."+job.ID+".am-export.tmp")

	// Prefer bytes playback already fetched: committed cache, then the tail of
	// an in-progress playback download, and only then the network.
	if !req.Capabilities.Video && m.reuseCachedAudio(ctx, req, job, tmpPath) {
		return tmpPath, true
	}
	if ctx.Err() != nil {
		m.fail(job, ctx.Err())
		return "", false
	}
	m.setSource(job, SourceNetwork)
	// Only the network path competes with playback, so only it is throttled.
	m.bw.start()
	defer m.bw.stop()

	sess, err := m.manager.Open(ctx, playback.OpenRequest{
		AssetID:     req.AssetID,
		Storefront:  sf,
		Token:       req.Token,
		MUT:         req.MUT,
		Language:    lang,
		Lossless:    req.Capabilities.Lossless,
		HiRes:       req.Capabilities.Lossless && req.Capabilities.HiRes,
		Atmos:       req.Capabilities.Atmos,
		Video:       req.Capabilities.Video,
		MVMaxHeight: req.MVMaxHeight,
		Private:     true, // our Release must never delete a session playback is serving
	})
	if err != nil {
		m.fail(job, fmt.Errorf("open session: %w", err))
		return "", false
	}

	if req.Capabilities.Video {
		if err := m.streamVideoAudio(ctx, req, job, sess.ID, tmpPath); err != nil {
			return "", false
		}
	} else {
		// Stream straight to the temp file: buffering in memory held a whole
		// track (~250 MB for hi-res ALAC) per export.
		f, err := os.OpenFile(tmpPath, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0o644)
		if err != nil {
			m.manager.Release(sess.ID)
			m.fail(job, fmt.Errorf("create temp: %w", err))
			return "", false
		}
		pw := m.bw.writer(ctx, &progressWriter{w: f, mu: &m.mu, job: job})
		streamErr := m.manager.Stream(ctx, sess.ID, pipeline.KindAudio, pw)
		m.manager.Release(sess.ID)
		closeErr := f.Close()
		if streamErr == nil {
			streamErr = closeErr
		}
		if streamErr != nil {
			os.Remove(tmpPath)
			m.fail(job, fmt.Errorf("stream: %w", streamErr))
			return "", false
		}
	}
	return tmpPath, true
}

// streamVideoAudio streams video+audio tracks to separate temp files, muxes them,
// and leaves the result at tmpPath. Returns error (already called m.fail) on failure.
func (m *Manager) streamVideoAudio(ctx context.Context, req ExportRequest, job *ExportJob, sessID, tmpPath string) error {
	videoTmp := tmpPath + ".video"
	vf, err := os.Create(videoTmp)
	if err != nil {
		m.manager.Release(sessID)
		m.fail(job, fmt.Errorf("create video tmp: %w", err))
		return err
	}
	vpw := m.bw.writer(ctx, &progressWriter{w: vf, mu: &m.mu, job: job})
	if err := m.manager.Stream(ctx, sessID, pipeline.KindVideo, vpw); err != nil {
		vf.Close()
		os.Remove(videoTmp)
		m.manager.Release(sessID)
		m.fail(job, fmt.Errorf("stream video: %w", err))
		return err
	}
	if err := vf.Close(); err != nil { // a full disk can show only here
		os.Remove(videoTmp)
		m.manager.Release(sessID)
		m.fail(job, fmt.Errorf("write video: %w", err))
		return err
	}

	audioTmp := tmpPath + ".audio"
	af, err := os.Create(audioTmp)
	if err != nil {
		os.Remove(videoTmp)
		m.manager.Release(sessID)
		m.fail(job, fmt.Errorf("create audio tmp: %w", err))
		return err
	}
	if err := m.manager.Stream(ctx, sessID, pipeline.KindAudio, m.bw.writer(ctx, af)); err != nil {
		af.Close()
		os.Remove(videoTmp)
		os.Remove(audioTmp)
		m.manager.Release(sessID)
		m.fail(job, fmt.Errorf("stream audio: %w", err))
		return err
	}
	m.manager.Release(sessID)
	if err := af.Close(); err != nil {
		os.Remove(videoTmp)
		os.Remove(audioTmp)
		m.fail(job, fmt.Errorf("write audio: %w", err))
		return err
	}

	ffPath := req.Options.FFmpegPath
	if ffPath == "" {
		ffPath = "ffmpeg"
	}
	if err := muxVideoAudio(ctx, ffPath, videoTmp, audioTmp, tmpPath); err != nil {
		os.Remove(videoTmp)
		os.Remove(audioTmp)
		os.Remove(tmpPath) // ffmpeg -y may have left a partial output
		m.fail(job, fmt.Errorf("mux video+audio: %w (ffmpeg required)", err))
		return err
	}
	os.Remove(videoTmp)
	os.Remove(audioTmp)
	return nil
}

// ── playback byte reuse ───────────────────────────────────────────────────────

// exportAudioQualifier returns the disk-cache qualifier playback would use for
// this request. Playback keys its cache by sess.Codec, which the provider
// derives from the request flags *and* the track's traits (a lossless request
// for a track without lossless audio yields AAC). The request-only mapping
// here can therefore miss a reusable entry, but never match wrong content: an
// "alac" or "atmos" entry exists only for tracks that carry that trait, so a
// miss just falls back to the network.
func exportAudioQualifier(c ExportCapabilities) string {
	switch {
	case c.Atmos:
		return string(pipeline.CodecAtmos)
	case c.Lossless && c.HiRes:
		// The Hi-Res tier caches apart from the capped one (see playbackCacheQualifier in cmd): a capped request
		// must never be served a hi-res file, nor a hi-res request a capped one.
		return string(pipeline.CodecALAC) + "-hires"
	case c.Lossless:
		return string(pipeline.CodecALAC)
	default:
		return string(pipeline.CodecAAC)
	}
}

// reuseCachedAudio tries to fill tmpPath from bytes playback already fetched.
// Order: committed cache file, then the tail of an in-progress playback
// download. It returns true only when tmpPath holds the complete track; on any
// failure the partial temp file is removed and progress reset, so the caller's
// fresh network stream never appends to a partial copy.
func (m *Manager) reuseCachedAudio(ctx context.Context, req ExportRequest, job *ExportJob, tmpPath string) bool {
	if m.cache == nil {
		return false
	}
	q := exportAudioQualifier(req.Capabilities)

	if path, ok := m.cache.Path(req.AssetID, q); ok {
		f, err := os.Open(path)
		if err == nil {
			err = m.copyToTemp(ctx, job, tmpPath, f)
		}
		if err == nil {
			m.setSource(job, SourceCache)
			return true
		}
		log.Printf("[export] %s: cache copy failed, falling back: %v", job.ID, err)
	}

	if r, ok := m.cache.TailReader(req.AssetID, q); ok {
		m.setSource(job, SourcePlayback)
		err := m.copyToTemp(ctx, job, tmpPath, r)
		if err == nil {
			return true
		}
		log.Printf("[export] %s: playback tail failed, falling back to network: %v", job.ID, err)
	}
	return false
}

// copyToTemp copies r (which it closes) into a fresh tmpPath, counting
// progress. A playback tail Read can block on its producer and is not
// context-aware, so the copy runs in a goroutine: on cancellation the temp
// file is closed and removed, which makes the goroutine's next write fail and
// exit (it closes r on the way out). Any failure leaves no temp file behind.
func (m *Manager) copyToTemp(ctx context.Context, job *ExportJob, tmpPath string, r io.ReadCloser) error {
	f, err := os.OpenFile(tmpPath, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0o644)
	if err != nil {
		r.Close()
		return err
	}
	m.resetProgress(job)
	done := make(chan error, 1)
	go func() {
		defer r.Close()
		_, copyErr := io.Copy(&progressWriter{w: f, mu: &m.mu, job: job}, r)
		// The goroutine owns f exclusively — close it here so the parent goroutine
		// never races f.Close() against an in-progress Write.
		if cerr := f.Close(); copyErr == nil {
			copyErr = cerr
		}
		// Windows cannot delete a file that is still open, so a cancelled or failed copy removes
		// the temp file here, after the close, as well as in the caller.
		if copyErr != nil || ctx.Err() != nil {
			os.Remove(tmpPath)
		}
		done <- copyErr
	}()
	select {
	case err = <-done:
	case <-ctx.Done():
		// Signal the goroutine to stop by closing the reader. This unblocks any
		// blocking Read (e.g. a live tail reader) so the goroutine can exit and
		// close f cleanly. We do not wait on <-done because some Close()
		// implementations are no-ops; the goroutine will eventually fail its
		// next write and self-exit.
		r.Close()
		err = ctx.Err()
		select { // give the goroutine a moment to close f, so the file can be removed on Windows
		case <-done:
		case <-time.After(time.Second):
		}
	}
	if err != nil {
		os.Remove(tmpPath)
		m.resetProgress(job)
	}
	return err
}
