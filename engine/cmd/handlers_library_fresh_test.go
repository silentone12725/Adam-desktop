package main

import (
	"net/http"
	"strings"
	"testing"

	"engine/core/library"
)

// Without a music token a fresh=1 request answers from the cache, as a plain one does.
func TestPlaylistTracksFreshFallsBackToTheCache(t *testing.T) {
	store := library.New(t.TempDir())
	store.SetPlaylistTracks("p.abc", []library.PlaylistTrack{{LibraryID: "i.1", CatalogID: "123456"}})
	s := &APIServer{libStore: store}
	rec := serveAPI(s, "GET", "/api/v1/library/playlists/p.abc/tracks?fresh=1", "")
	if rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), `"cached":true`) || !strings.Contains(rec.Body.String(), "123456") {
		t.Fatalf("%d %s", rec.Code, rec.Body)
	}
}
