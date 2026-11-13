package main

import (
	"net/http"
	"runtime"

	"engine/core/export"
)

const diagnosticsSchemaVersion = 1

// handleDiagnostics backs the in-app bug reporter. It is read-only and takes no parameters: nothing in the
// request reaches the filesystem or a subprocess (the ffmpeg probe always uses the one on PATH). The server is
// reachable by any local process, so the body holds only versions, booleans, state names and sizes: no paths,
// no account or token state, no environment. A probe that fails is left out rather than reported.
func (s *APIServer) handleDiagnostics(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, s.buildDiagnostics(export.ProbeFFmpeg(r.Context(), "")))
}

func (s *APIServer) buildDiagnostics(ff export.FFmpegInfo) map[string]any {
	out := map[string]any{
		"schemaVersion": diagnosticsSchemaVersion,
		"runtime": map[string]any{
			"goVersion": runtime.Version(),
			"os":        runtime.GOOS,
			"arch":      runtime.GOARCH,
		},
		"capabilities": map[string]any{
			"musicVideo": true,
			"downloads":  true,
			"lyrics":     true,
			"drm":        s.dm != nil,
			"vlc":        s.vlcPlayer != nil,
		},
	}

	if s.dm != nil {
		snap := s.dm.Status()
		out["drm"] = map[string]any{
			"process":  snap.State.Process.String(),
			"fairplay": snap.State.FairPlay.String(),
			"session":  snap.State.Session.String(),
		}
		caps := out["capabilities"].(map[string]any)
		caps["lossless"] = snap.Capabilities.ALAC
		caps["hiRes"] = snap.Capabilities.HiRes
		caps["atmos"] = snap.Capabilities.Atmos
	}

	if s.diskCache != nil {
		bytes, count := s.diskCache.Stats()
		limit, ttl := s.diskCache.Limits()
		out["cache"] = map[string]any{"bytes": bytes, "count": count, "limitBytes": limit, "ttlDays": ttl}
	}

	if ff.Available && ff.Version != "" {
		out["ffmpeg"] = map[string]any{"version": ff.Version, "encoders": ff.Encoders}
	}
	return out
}
