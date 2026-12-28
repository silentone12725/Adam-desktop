package main

import (
	"context"
	"encoding/json"
	"net/http"

	"engine/internal/vlog"
	"engine/utils/aacstream"
)

// handleRadioPlay starts a live station (Widevine CMAF AAC) in the in-process player. It leaves the lossless path
// alone: the stream is its own libvlc source and a stop goes through /vlc/stop like any other track.
func (s *APIServer) handleRadioPlay(w http.ResponseWriter, r *http.Request) {
	if s.vlcPlayer == nil {
		http.Error(w, "libvlc not available", http.StatusServiceUnavailable)
		return
	}
	var req struct {
		StationID      string `json:"stationId"`
		StationHash    string `json:"stationHash"`
		Token          string `json:"token"`
		MediaUserToken string `json:"mediaUserToken"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 8<<10)).Decode(&req); err != nil || req.StationID == "" {
		http.Error(w, "stationId required", http.StatusBadRequest)
		return
	}
	tok, mut := req.Token, req.MediaUserToken
	if tok == "" {
		var err error
		if tok, err = s.resolveToken(); err != nil {
			http.Error(w, "no developer token: "+err.Error(), http.StatusUnauthorized)
			return
		}
	}
	if mut == "" {
		mut = s.musicUserToken() // the web player's token first, as for a song
	}
	loadSeq := s.vlcLoads.begin()
	// The stream outlives this request, so it must not hang on the request's context.
	rs, err := aacstream.StartRadio(context.Background(), req.StationID, req.StationHash, tok, mut)
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadGateway)
		return
	}
	loaded, err := s.vlcLoads.runIfCurrent(loadSeq, func() error {
		vlog.Printf("[radio] play %s", req.StationID)
		s.vlcPlayer.SetEqualizer(0, nil)
		if err := s.vlcPlayer.LoadSource(rs); err != nil {
			return err
		}
		s.vlcExact.Store(nil)
		s.vlcGate.clear()
		return nil
	})
	if !loaded || err != nil {
		rs.Abort()
		code := http.StatusConflict
		msg := "superseded by a newer load"
		if err != nil {
			code, msg = http.StatusInternalServerError, err.Error()
		}
		http.Error(w, msg, code)
		return
	}
	w.WriteHeader(http.StatusOK)
}
