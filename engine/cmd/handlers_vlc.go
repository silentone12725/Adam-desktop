package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"syscall"
	"time"

	"engine/core/autoeq"
	"engine/core/diskcache"
	"engine/core/eqplay"
	"engine/core/pipeline"
	"engine/core/vlc"
	"engine/internal/vlog"
	"engine/utils/alacstream"
)

// registerVLCRoutes wires the libvlc-backed playback control endpoints.
func (s *APIServer) registerVLCRoutes(t *routeTable) {
	t.handleFunc("POST /api/v1/vlc/load", routeVLC, cors(s.handleVLCLoad))
	t.handleFunc("POST /api/v1/vlc/pause", routeVLC, cors(s.handleVLCPause))
	t.handleFunc("POST /api/v1/vlc/resume", routeVLC, cors(s.handleVLCResume))
	t.handleFunc("POST /api/v1/radio/play", routeVLC, cors(s.handleRadioPlay))
	t.handleFunc("POST /api/v1/vlc/stop", routeVLC, cors(s.handleVLCStop))
	t.handleFunc("GET /api/v1/vlc/time", routeVLC, cors(s.handleVLCTime))
	t.handleFunc("POST /api/v1/vlc/seek", routeVLC, cors(s.handleVLCSeek))
	t.handleFunc("POST /api/v1/vlc/volume", routeVLC, cors(s.handleVLCVolume))
}

// alacCacheVersion is bumped whenever a bug fix changes which bytes are written
// to the ALAC disk cache. On mismatch, all *-alac.m4a files are deleted so VLC
// never replays a fragment-0 that was written by the old, broken key path.
const alacCacheVersion = "cbcs-fairplay-upstream-v11"

// invalidateALACCacheIfStale deletes every committed ALAC cache file when the
// on-disk version marker does not match alacCacheVersion. This is a one-time
// migration on first startup after a decryption fix.
func invalidateALACCacheIfStale(cacheDir string) {
	verFile := filepath.Join(cacheDir, ".alac_ver")
	if data, err := os.ReadFile(verFile); err == nil && strings.TrimSpace(string(data)) == alacCacheVersion {
		return
	}
	entries, err := os.ReadDir(cacheDir)
	if err != nil {
		return
	}
	deleted := 0
	for _, e := range entries {
		if !e.IsDir() && (strings.HasSuffix(e.Name(), "-alac.m4a") || strings.HasSuffix(e.Name(), "-alac"+hiResQualifierSuffix+".m4a")) {
			if removeErr := os.Remove(filepath.Join(cacheDir, e.Name())); removeErr == nil {
				deleted++
			}
		}
	}
	if deleted > 0 {
		log.Printf("[vlc] invalidated %d stale ALAC cache file(s) (FairPlay key fix)", deleted)
	}
	_ = os.WriteFile(verFile, []byte(alacCacheVersion), 0o600)
}

var errLoadAbandoned = errors.New("vlc load abandoned")
var errLoadReleased = errors.New("playback session released during load")

func (s *APIServer) handleVLCLoad(w http.ResponseWriter, r *http.Request) {
	if s.vlcPlayer == nil {
		http.Error(w, "libvlc not available", http.StatusServiceUnavailable)
		return
	}
	var req struct {
		SessionID string `json:"sessionId"`
		AssetID   string `json:"assetId"`
		StartMs   int64  `json:"startMs"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 4<<10)).Decode(&req); err != nil {
		http.Error(w, "invalid JSON: "+err.Error(), http.StatusBadRequest)
		return
	}
	if req.SessionID == "" {
		http.Error(w, "sessionId required", http.StatusBadRequest)
		return
	}
	sess, ok := s.pm.GetSession(req.SessionID)
	if !ok {
		http.Error(w, "session not found or expired", http.StatusNotFound)
		return
	}
	if req.StartMs < 0 || (sess.DurationMs > 0 && req.StartMs > int64(sess.DurationMs)) {
		http.Error(w, "startMs outside track duration", http.StatusBadRequest)
		return
	}
	loadSeq := s.vlcLoads.begin()
	qualifier := playbackCacheQualifier(sess.Codec, sess.SampleRate)
	// The player is about to wait on this session's bytes: let its download go first.
	// Nothing to protect when the file is cached or the download is already well ahead.
	hold := true
	if s.diskCache != nil {
		if _, cached := s.diskCache.Path(sess.AssetID, qualifier); cached {
			hold = false
		} else if spw := s.diskCache.GetStreaming(sess.AssetID, qualifier); spw != nil && spw.Written() >= alacStartBytes {
			hold = false
		}
	}
	// Taking the foreground is ordered with the loads: a request already overtaken must not take it from the newer one.
	var foreground uint64
	abandoned := false
	if !s.vlcLoads.whileCurrent(loadSeq, func() {
		if abandoned = s.vlcSourceContextErr(r.Context()) != nil; !abandoned {
			foreground = s.alac.Foreground(req.SessionID, hold)
		}
	}) {
		http.Error(w, "superseded by a newer load", http.StatusConflict)
		return
	}
	if abandoned {
		respondLoadAbandoned(w, r)
		return
	}
	src, err := s.openVLCSource(r.Context(), req.SessionID, sess.AssetID, qualifier, foreground)
	if err != nil {
		s.alac.release(foreground)
		switch {
		case !s.vlcLoads.whileCurrent(loadSeq, func() {}):
			http.Error(w, "superseded by a newer load", http.StatusConflict)
		case s.vlcSourceContextErr(r.Context()) != nil:
			respondLoadAbandoned(w, r)
		default:
			logVLCLoadFailure("open", err)
			http.Error(w, openFailureMessage(err), http.StatusInternalServerError)
		}
		return
	}
	// The gate holds other downloads until this one is far enough ahead; a cached file needs no hold.
	if reader, ok := src.(*diskcache.StreamingReader); ok {
		writer := reader.Writer()
		s.alac.bindWriter(foreground, writer, hold)
		// Checked after binding: a completion either releases this selection through done(), or is visible here already.
		if writer.Written() >= alacStartBytes || writer.Finished() {
			s.alac.release(foreground)
		}
	} else if _, cached := src.(*fileSource); cached {
		s.alac.release(foreground)
	}
	// A newer load, or a caller that has gone away, makes this one stale: it must not
	// replace what is playing. The source it opened is only released.
	// The exact EQ reads the file with ffprobe first, so it is built before the player is locked. From here the wrapper owns
	// the file source: closing it closes both.
	playSrc, exact := s.exactEQSource(src)
	if exact != nil {
		src = playSrc
	}
	handedOff := false // from LoadSource on the source is the player's, failures included
	loaded, err := s.vlcLoads.runIfCurrent(loadSeq, func() error {
		if s.vlcSourceContextErr(r.Context()) != nil {
			return errLoadAbandoned
		}
		if _, live := s.pm.GetSession(req.SessionID); !live {
			return errLoadReleased
		}
		vlog.Printf("[vlc] load in-process session=%s startMs=%d", req.SessionID, req.StartMs)
		if exact != nil {
			s.vlcPlayer.SetEqualizer(0, nil) // the exact chain does the EQ: libvlc's own must stay flat
		} else {
			s.applyEQToVLC(activeEQ()) // a track after an exact one goes back to the ten-band approximation
		}
		handedOff = true
		loadErr := s.vlcPlayer.LoadSource(playSrc)
		if loadErr != nil && exact != nil {
			exact.Close() // closes the file source too
		}
		if loadErr == nil {
			s.vlcExact.Store(exact)
			s.vlcGate.set(req.SessionID)
			if req.StartMs > 0 {
				s.vlcPlayer.SetTime(req.StartMs)
			}
		}
		return loadErr
	})
	if !handedOff {
		src.Abort()
		src.Close()
	}
	if !loaded || err != nil {
		// The player never took the track: do not keep the other downloads parked for it.
		s.alac.release(foreground)
		switch {
		case !loaded:
			log.Printf("[vlc] load session=%s superseded by a newer load", req.SessionID)
			http.Error(w, "superseded by a newer load", http.StatusConflict)
		case errors.Is(err, errLoadAbandoned):
			respondLoadAbandoned(w, r)
		case errors.Is(err, errLoadReleased):
			http.Error(w, err.Error(), http.StatusNotFound)
		default:
			logVLCLoadFailure("player", err)
			http.Error(w, "playback load failed", http.StatusInternalServerError)
		}
		return
	}
	w.WriteHeader(http.StatusOK)
}

func (s *APIServer) handleVLCPause(w http.ResponseWriter, r *http.Request) {
	if s.vlcPlayer == nil {
		http.Error(w, "libvlc not available", http.StatusServiceUnavailable)
		return
	}
	s.vlcPlayer.Pause()
	w.WriteHeader(http.StatusOK)
}

func (s *APIServer) handleVLCResume(w http.ResponseWriter, r *http.Request) {
	if s.vlcPlayer == nil {
		http.Error(w, "libvlc not available", http.StatusServiceUnavailable)
		return
	}
	s.vlcPlayer.Resume()
	w.WriteHeader(http.StatusOK)
}

func (s *APIServer) handleVLCTime(w http.ResponseWriter, r *http.Request) {
	if s.vlcPlayer == nil {
		http.Error(w, "libvlc not available", http.StatusServiceUnavailable)
		return
	}
	posMs, lengthMs, state := s.vlcPlayer.Time()
	volume, muted := s.vlcPlayer.Volume()
	resp := map[string]any{
		"posMs":    posMs,
		"lengthMs": lengthMs,
		"state":    state,
		"volume":   volume, // live mixer state, from PR #1 (https://github.com/silentone12725/apple-music-linux/pull/1)
		"muted":    muted,
		// eof: the source ended cleanly, so an "ended" state is the real end of the data, not a failed read.
		"eof":    s.vlcPlayer.SourceEnded(),
		"failed": s.vlcPlayer.SourceFailed(),
	}
	// audioPlayed is libvlc's count of audio buffers handed to the output. It stops while posMs advances when the decoder is
	// failing, which is playback with no sound; absent when libvlc has no statistics.
	if _, played, _, ok := s.vlcPlayer.AudioStats(); ok {
		resp["audioPlayed"] = played
	}
	writeJSON(w, http.StatusOK, resp)
}

func (s *APIServer) handleVLCSeek(w http.ResponseWriter, r *http.Request) {
	if s.vlcPlayer == nil {
		http.Error(w, "libvlc not available", http.StatusServiceUnavailable)
		return
	}
	var req struct {
		PosMs     int64  `json:"posMs"`
		SessionID string `json:"sessionId"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 4<<10)).Decode(&req); err != nil {
		http.Error(w, "invalid JSON: "+err.Error(), http.StatusBadRequest)
		return
	}
	log.Printf("[vlc seek] API recv posMs=%d sessionId=%s", req.PosMs, req.SessionID)
	owned := false
	s.vlcLoads.withPlayer(func() {
		owned = s.vlcGate.owns(req.SessionID)
		if owned {
			s.vlcPlayer.SetTime(req.PosMs)
		}
	})
	if !owned {
		http.Error(w, "session does not own the player", http.StatusConflict)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"actualStartMs": req.PosMs})
}

func (s *APIServer) handleVLCStop(w http.ResponseWriter, r *http.Request) {
	if s.vlcPlayer == nil {
		http.Error(w, "libvlc not available", http.StatusServiceUnavailable)
		return
	}
	s.vlcLoads.stop(func() {
		s.vlcGate.clear()
		s.vlcPlayer.Stop()
	})
	w.WriteHeader(http.StatusOK)
}

func (s *APIServer) handleVLCVolume(w http.ResponseWriter, r *http.Request) {
	if s.vlcPlayer == nil {
		http.Error(w, "libvlc not available", http.StatusServiceUnavailable)
		return
	}
	var req struct {
		Volume int `json:"volume"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 4<<10)).Decode(&req); err != nil {
		http.Error(w, "invalid JSON: "+err.Error(), http.StatusBadRequest)
		return
	}
	s.vlcPlayer.SetVolume(req.Volume)
	w.WriteHeader(http.StatusOK)
}

// openVLCSource returns a libvlc callback source for the session's audio:
// the committed cache file, a reader on the in-progress download, or a
// freshly started download. Without a usable persistent cache, a private
// temporary spool supplies the same read/seek callbacks and is removed on close.
func (s *APIServer) openVLCSource(ctx context.Context, id, assetID, codec string, foreground uint64) (vlc.Source, error) {
	if err := s.vlcSourceContextErr(ctx); err != nil {
		return nil, err
	}
	if s.diskCache == nil {
		return s.transientVLCSourceForRequest(ctx, id, nil, foreground)
	}
	waitCtx, cancel := context.WithTimeout(ctx, 2*time.Second)
	defer cancel()
	stopShutdown := context.AfterFunc(s.shutdownCtx, cancel)
	defer stopShutdown()
	var waitErr error
	// Notifications cover writer publication and completion. Bound churn too:
	// no spinning if other producers repeatedly claim and release this key.
	for range 4 {
		if err := s.vlcSourceContextErr(ctx); err != nil {
			return nil, err
		}
		if seriousVLCCacheError(waitErr) {
			return nil, fmt.Errorf("wait for audio cache: %w", waitErr)
		}
		if err := waitCtx.Err(); err != nil {
			return s.transientVLCSourceForRequest(ctx, id, errors.Join(waitErr, err), foreground)
		}
		if f, ok := s.diskCache.Get(assetID, codec); ok {
			fi, err := f.Stat()
			if err != nil {
				f.Close()
				return s.transientVLCSourceForRequest(ctx, id, err, foreground)
			}
			if !cachedALACPlayable(f, fi, assetID, codec) || !cachedAtmosPlayable(f, fi, assetID, codec) {
				// Noise decrypts "fine" and plays as silence, and a bad Atmos render ends at once; drop it so the loop makes it again.
				f.Close()
				s.diskCache.Remove(assetID, codec)
				continue
			}
			return &fileSource{File: f, size: fi.Size()}, nil
		}
		if spw := s.diskCache.GetStreaming(assetID, codec); spw != nil {
			if r := spw.NewReaderIfActive(); r != nil {
				return r, nil
			}
			waitErr = s.diskCache.WaitForWriter(waitCtx, assetID, codec)
			// Failed owners release the key before notifying; recheck/claim on
			// the next bounded iteration. Request/shutdown cancellation wins.
			if waitErr != nil && waitCtx.Err() == nil && !seriousVLCCacheError(waitErr) {
				logVLCCacheRecovery(waitErr)
			}
			continue
		}
		spw, f, err := s.diskCache.BeginStreamingPutOrGet(assetID, codec)
		if err != nil {
			return s.transientVLCSourceForRequest(ctx, id, err, foreground)
		}
		if f != nil {
			fi, err := f.Stat()
			if err != nil {
				f.Close()
				return s.transientVLCSourceForRequest(ctx, id, err, foreground)
			}
			return &fileSource{File: f, size: fi.Size()}, nil
		}
		if spw != nil {
			if err := s.vlcSourceContextErr(ctx); err != nil {
				spw.Discard()
				return nil, err
			}
			r := spw.NewReader()
			s.startCacheDownload(id, spw)
			return r, nil
		}
		waitErr = s.diskCache.WaitForWriter(waitCtx, assetID, codec)
		if waitErr != nil && waitCtx.Err() == nil && !seriousVLCCacheError(waitErr) {
			logVLCCacheRecovery(waitErr)
		}
	}
	return s.transientVLCSourceForRequest(ctx, id, errors.Join(waitErr, errors.New("audio cache writer changed repeatedly")), foreground)
}

// A source may outlive the load HTTP request, but creation must respect both
// that request and shutdown. Producer ownership stays with the cache or VLC.
func (s *APIServer) vlcSourceContextErr(ctx context.Context) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	return s.shutdownCtx.Err()
}

// respondLoadAbandoned ends a load that was cut short. A caller that went away is not
// waiting for an answer, so nothing is written. When the engine itself is shutting
// down the caller is still connected, and an empty reply would read as a 200.
func respondLoadAbandoned(w http.ResponseWriter, r *http.Request) {
	if r.Context().Err() != nil {
		return
	}
	http.Error(w, "engine is shutting down", http.StatusServiceUnavailable)
}

// openFailureMessage is what the caller is told when no audio source could be opened.
// The underlying error can wrap CDN URLs and file paths, and the renderer shows the
// reply text in its console and logs, so only a fixed message goes out.
func openFailureMessage(err error) string {
	if seriousVLCCacheError(err) {
		return "audio cache unavailable"
	}
	return "audio source unavailable"
}

// logVLCLoadFailure records why a load failed without the text of errors that can
// carry signed URLs or paths: the errno or the error type is kept. Errors raised by the
// player itself are fixed strings and are logged as they are.
func logVLCLoadFailure(stage string, err error) {
	var errno syscall.Errno
	switch {
	case stage == "player":
		log.Printf("[vlc] load failed: stage=%s: %v", stage, err)
	case errors.As(err, &errno):
		log.Printf("[vlc] load failed: stage=%s cause=%v", stage, errno)
	default:
		log.Printf("[vlc] load failed: stage=%s (error type %T)", stage, err)
	}
}

func seriousVLCCacheError(err error) bool {
	return errors.Is(err, syscall.ENOSPC) || errors.Is(err, syscall.EIO) || errors.Is(err, os.ErrPermission)
}

func logVLCCacheRecovery(err error) {
	// Do not print arbitrary producer errors (which can contain signed URLs).
	// Filesystem errno retains useful diagnostics without paths or URLs.
	var errno syscall.Errno
	if errors.As(err, &errno) {
		log.Printf("[vlc] audio cache recovery: cause=%v", errno)
	} else if errors.Is(err, context.DeadlineExceeded) {
		log.Printf("[vlc] audio cache wait timed out; using private source")
	} else {
		log.Printf("[vlc] audio cache owner failed; rechecking source (error type %T)", err)
	}
}

func (s *APIServer) transientVLCSourceForRequest(ctx context.Context, id string, cacheErr error, foreground uint64) (vlc.Source, error) {
	if err := s.vlcSourceContextErr(ctx); err != nil {
		return nil, err
	}
	// These indicate a real storage failure, rather than an unavailable cache
	// directory or writer contention. Do not mask them with another download.
	if seriousVLCCacheError(cacheErr) {
		return nil, fmt.Errorf("audio cache: %w", cacheErr)
	}
	if cacheErr != nil {
		logVLCCacheRecovery(cacheErr)
	}
	src, err := s.transientVLCSource(id, foreground)
	if err != nil {
		return nil, fmt.Errorf("private audio source: %w", errors.Join(cacheErr, err))
	}
	if err := s.vlcSourceContextErr(ctx); err != nil {
		src.Abort()
		src.Close()
		return nil, err
	}
	return src, nil
}

func (s *APIServer) transientVLCSource(id string, foreground uint64) (vlc.Source, error) {
	return newTransientVLCSource(s.shutdownCtx, func(ctx context.Context, w io.Writer) error {
		defer func() {
			if foreground != 0 {
				s.alac.release(foreground)
			} else {
				s.alac.done(id)
			}
		}()
		return s.pm.Stream(ctx, id, pipeline.KindAudio, s.alac.writer(ctx, id, w))
	})
}

// checkedALAC remembers the cache files (path, size, modification time) that already passed the audio check, so a
// replay does not read the whole file again.
var checkedALAC sync.Map

// cachedALACPlayable reports whether a committed ALAC cache file holds real audio. A file that cannot be read as
// fragments is kept: only a positive finding of noise (alacstream.ErrImplausibleAudio) condemns it.
func cachedALACPlayable(f *os.File, fi os.FileInfo, assetID, codec string) bool {
	if !strings.HasPrefix(codec, string(pipeline.CodecALAC)) {
		return true
	}
	key := fmt.Sprintf("%s|%d|%d", f.Name(), fi.Size(), fi.ModTime().UnixNano())
	if _, ok := checkedALAC.Load(key); ok {
		return true
	}
	err := alacstream.ScanDecrypted(io.NewSectionReader(f, 0, fi.Size()))
	if errors.Is(err, alacstream.ErrImplausibleAudio) {
		log.Printf("[vlc] cached ALAC asset %s failed the audio check (%v); downloading it again", assetID, err)
		return false
	}
	checkedALAC.Store(key, struct{}{})
	return true
}

// fileSource adapts a committed cache file to vlc.Source. Reads never block,
// so Abort is a no-op.
type fileSource struct {
	*os.File
	size int64
}

func (f *fileSource) Size() int64 { return f.size }
func (f *fileSource) Abort()      {}
func (f *fileSource) Close()      { f.File.Close() }

var _ vlc.Source = (*fileSource)(nil)

// activeEQ is the EQ that should play now (the manual EQ, a device preset, or flat).
func activeEQ() *autoeq.Settings {
	manual, err := autoeq.LoadSettings()
	if err != nil || manual == nil {
		manual = &autoeq.Settings{}
	}
	a, _, _, _ := autoeq.Default.Active(manual)
	return a
}

// exactEQSource wraps a committed lossless file so FFmpeg applies the parametric EQ at full precision instead of libvlc's ten
// fixed bands. It is used only when an EQ is active, the track is a finished cache file, FFmpeg is installed and the file is
// mono or stereo; anything else keeps the plain source and the approximation. ADAM_EXACT_EQ=0 turns it off.
func (s *APIServer) exactEQSource(src vlc.Source) (vlc.Source, *eqplay.Source) {
	fs, ok := src.(*fileSource)
	if !ok || os.Getenv("ADAM_EXACT_EQ") == "0" {
		return src, nil
	}
	chain := activeEQ().FFmpegChain()
	if chain == "" {
		return src, nil
	}
	ff, err := exec.LookPath("ffmpeg")
	if err != nil {
		return src, nil
	}
	var ex *eqplay.Source
	ex, err = eqplay.New(ff, fs.File.Name(), chain, func() {
		fs.Close()
		s.vlcExact.CompareAndSwap(ex, nil)
	})
	if err != nil {
		log.Printf("[vlc] exact EQ unavailable for this track, using the ten-band approximation: %v", err)
		return src, nil
	}
	return ex, ex
}
