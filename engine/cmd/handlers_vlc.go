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
	"time"

	"engine/core/autoeq"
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

// errLoadAbandoned marks a load whose request was cancelled before it reached the player.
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
	s.alac.Foreground(req.SessionID, hold)
	src, err := s.awaitVLCSource(r.Context(), req.SessionID, sess.AssetID, qualifier)
	if err != nil {
		s.alac.done(req.SessionID)
		code := http.StatusInternalServerError
		switch {
		case errors.Is(err, errNoDiskCache):
			code = http.StatusServiceUnavailable
		case errors.Is(err, context.DeadlineExceeded):
			code = http.StatusGatewayTimeout
		case errors.Is(err, context.Canceled):
			code = http.StatusRequestTimeout
		}
		http.Error(w, err.Error(), code)
		return
	}
	// A newer load, or a caller that has gone away, makes this one stale: it must not
	// replace what is playing. The source it opened is only released.
	// The exact EQ reads the file with ffprobe first, so it is built before the player is locked. From here the wrapper owns
	// the file source: closing it closes both.
	playSrc, exact := s.exactEQSource(src)
	if exact != nil {
		src = playSrc
	}
	loaded, err := s.vlcLoads.runIfCurrent(loadSeq, func() error {
		if r.Context().Err() != nil {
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
		loadErr := s.vlcPlayer.LoadSource(playSrc)
		if loadErr != nil && exact != nil {
			exact.Close() // closes the file source too
			src = nil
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
	if !loaded || errors.Is(err, errLoadAbandoned) || errors.Is(err, errLoadReleased) {
		if src != nil {
			src.Abort()
			src.Close()
		}
		if errors.Is(err, errLoadAbandoned) {
			return
		}
		if errors.Is(err, errLoadReleased) {
			http.Error(w, err.Error(), http.StatusNotFound)
			return
		}
		log.Printf("[vlc] load session=%s superseded by a newer load", req.SessionID)
		http.Error(w, "superseded by a newer load", http.StatusConflict)
		return
	}
	if err != nil {
		// The player never took the track: do not keep the other downloads parked for it.
		s.alac.done(req.SessionID)
		http.Error(w, err.Error(), http.StatusInternalServerError)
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
		"eof": s.vlcPlayer.SourceEnded(),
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

var errNoDiskCache = errors.New("disk cache unavailable: nothing to play from")

// vlcSourceWait bounds how long a load waits for a pre-warm download that holds the cache key to finish.
const vlcSourceWait = 60 * time.Second

// awaitVLCSource is openVLCSource for a caller that must end up with a source. The one case that has none to give at once
// is a pre-warm download holding the cache key without letting anyone read it: the load waits for it to commit (then the
// committed file is opened) or to give the key up (then a download of its own starts). The engine's port only speaks TLS,
// so there is no loopback URL to hand libvlc instead.
func (s *APIServer) awaitVLCSource(ctx context.Context, id, assetID, codec string) (vlc.Source, error) {
	if s.diskCache == nil {
		return nil, errNoDiskCache
	}
	ctx, cancel := context.WithTimeout(ctx, vlcSourceWait)
	defer cancel()
	tick := time.NewTicker(100 * time.Millisecond)
	defer tick.Stop()
	for {
		src, err := s.openVLCSource(id, assetID, codec)
		if err != nil || src != nil {
			return src, err
		}
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-tick.C:
		}
	}
}

// openVLCSource returns a libvlc callback source for the session's audio:
// the committed cache file, a reader on the in-progress download, or a
// freshly started download. Returns (nil, nil) when no cache reader can be
// had (no disk cache, or a pre-warm download holds the key); see awaitVLCSource.
func (s *APIServer) openVLCSource(id, assetID, codec string) (vlc.Source, error) {
	if s.diskCache == nil {
		return nil, nil
	}
	// A download can commit between the checks below; retry once to pick up
	// the committed file.
	for range 2 {
		if f, ok := s.diskCache.Get(assetID, codec); ok {
			fi, err := f.Stat()
			if err != nil {
				f.Close()
				return nil, err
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
			continue
		}
		spw, err := s.diskCache.BeginStreamingPut(assetID, codec)
		if err != nil {
			return nil, err
		}
		if spw != nil {
			r := spw.NewReader()
			s.startCacheDownload(id, spw)
			return r, nil
		}
	}
	// A non-streaming precache holds the key; the HTTP endpoint streams uncached.
	return nil, nil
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
