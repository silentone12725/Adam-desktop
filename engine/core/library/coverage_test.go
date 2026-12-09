package library

import (
	"context"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/go-resty/resty/v2"
)

func item(id, cid string) amItem {
	var it amItem
	it.ID = id
	it.Attributes.PlayParams.CatalogID = cid
	return it
}

func fullPayload() IngestPayload {
	s1 := song("l.1", "100", "al.A", 1, 2)
	s2 := song("l.2", "200", "al.A", 1, 1)
	s3 := song("l.3", "300", "al.A", 2, 1)
	s4 := song("l.4", "", "al.B", 1, 1)
	s4.Attributes.PlayParams.ID = "444" // catalogId missing: falls back to playParams.id
	s5 := amItem{ID: "l.5"}
	s5.Relationships.Catalog.Data = append(s5.Relationships.Catalog.Data, struct {
		ID string `json:"id"`
	}{ID: "555"}) // and then to the catalog relationship
	alb := item("al.A", "9001")
	alb.Attributes.Name = "Album A"
	alb.Attributes.TrackCount = 3
	pl := amItem{ID: "p.1"}
	pl.Attributes.Name = "Mix"
	pl.Attributes.TrackCount = 2
	return IngestPayload{
		Songs:     []amItem{s1, s2, s3, s4, s5},
		Albums:    []amItem{alb},
		Playlists: []amItem{pl},
		PlaylistTracks: map[string][]amItem{
			"p.1": {item("l.2", "200"), item("l.1", "100")},
		},
		Revision: "rev-1",
	}
}

func TestIngestStoresEverythingAndResolvesCatalogIDs(t *testing.T) {
	s := tempStore(t)
	s.Ingest(fullPayload())

	songs, albums, playlists, at := s.Stats()
	if songs != 5 || albums != 1 || playlists != 1 || at.IsZero() {
		t.Fatalf("stats = %d/%d/%d at %v", songs, albums, playlists, at)
	}
	// Disc, then track, number order across discs.
	got := s.SongsByAlbum("al.A")
	if len(got) != 3 || got[0].LibraryID != "l.2" || got[1].LibraryID != "l.1" || got[2].LibraryID != "l.3" {
		t.Fatalf("album order = %+v", got)
	}
	if got := s.SongsByAlbum("al.B"); len(got) != 1 || got[0].CatalogID != "444" {
		t.Fatalf("playParams.id fallback = %+v", got)
	}
	var cid string
	if err := s.db.QueryRow("SELECT cid FROM songs WHERE lid='l.5'").Scan(&cid); err != nil || cid != "555" {
		t.Fatalf("catalog relationship fallback = %q, %v", cid, err)
	}
	pt := s.PlaylistTracks("p.1")
	if len(pt) != 2 || pt[0].LibraryID != "l.2" || pt[1].LibraryID != "l.1" {
		t.Fatalf("playlist order must follow position, got %+v", pt)
	}
	pls := s.Playlists()
	if len(pls) != 1 || pls[0].Name != "Mix" || pls[0].TrackCount != 2 {
		t.Fatalf("playlists = %+v", pls)
	}
}

func TestIngestReplacesPreviousContents(t *testing.T) {
	s := tempStore(t)
	s.Ingest(fullPayload())
	s.Ingest(IngestPayload{Songs: []amItem{song("l.9", "900", "al.Z", 1, 1)}})
	songs, albums, playlists, _ := s.Stats()
	if songs != 1 || albums != 0 || playlists != 0 {
		t.Fatalf("a new payload replaces the old one, got %d/%d/%d", songs, albums, playlists)
	}
	if s.PlaylistTracks("p.1") != nil {
		t.Fatal("playlist tracks of the old payload must be gone")
	}
}

func TestEmptyIngestKeepsAPopulatedLibrary(t *testing.T) {
	s := tempStore(t)
	s.Ingest(fullPayload())
	s.Ingest(IngestPayload{})
	if songs, _, _, _ := s.Stats(); songs != 5 {
		t.Fatalf("an empty payload must not wipe the library, %d songs left", songs)
	}
}

func TestEmptyIngestIntoEmptyStoreMarksItSynced(t *testing.T) {
	s := tempStore(t)
	if !s.NeedsSync() {
		t.Fatal("a never-synced store needs a sync")
	}
	s.Ingest(IngestPayload{})
	if s.NeedsSync() {
		t.Fatal("a genuinely empty library must not retry forever")
	}
}

// tempStore is a store on a private directory. Ingest saves in the background, so the store's saves are waited for
// before the directory is removed (cleanups run last-in first-out: this one runs before TempDir's RemoveAll).
func tempStore(t *testing.T) *Store {
	t.Helper()
	s := New(t.TempDir())
	t.Cleanup(s.bg.Wait)
	return s
}

func TestNeedsSyncExpiresAfterAWindow(t *testing.T) {
	s := tempStore(t)
	s.Ingest(fullPayload())
	if s.NeedsSync() {
		t.Fatal("a fresh sync is current")
	}
	stale := time.Now().Add(-(syncMaxAge + time.Hour)).Format(time.RFC3339)
	if _, err := s.db.Exec("INSERT OR REPLACE INTO meta(key,value) VALUES('synced_at',?)", stale); err != nil {
		t.Fatal(err)
	}
	if !s.NeedsSync() {
		t.Fatal("a sync older than the window needs repeating")
	}
	if _, err := s.db.Exec("INSERT OR REPLACE INTO meta(key,value) VALUES('synced_at','not a time')"); err != nil {
		t.Fatal(err)
	}
	if !s.NeedsSync() {
		t.Fatal("an unreadable timestamp counts as never synced")
	}
}

func TestSetPlaylistTracksReplacesAndClears(t *testing.T) {
	s := tempStore(t)
	s.SetPlaylistTracks("p.9", []PlaylistTrack{{"a", "1"}, {"b", "2"}, {"c", "3"}})
	got := s.PlaylistTracks("p.9")
	if len(got) != 3 || got[0].LibraryID != "a" || got[2].CatalogID != "3" {
		t.Fatalf("tracks = %+v", got)
	}
	s.SetPlaylistTracks("p.9", []PlaylistTrack{{"z", "26"}})
	if got := s.PlaylistTracks("p.9"); len(got) != 1 || got[0].LibraryID != "z" {
		t.Fatalf("a second set replaces the first, got %+v", got)
	}
	s.SetPlaylistTracks("p.9", nil)
	if s.PlaylistTracks("p.9") != nil {
		t.Fatal("an empty list clears the playlist")
	}
	s.SetPlaylistTracks("other", []PlaylistTrack{{"q", "1"}})
	s.SetPlaylistTracks("p.9", nil)
	if len(s.PlaylistTracks("other")) != 1 {
		t.Fatal("clearing one playlist must not touch another")
	}
}

func TestQueriesOnUnknownIDsAndNilStore(t *testing.T) {
	s := tempStore(t)
	if s.PlaylistTracks("nope") != nil || s.SongsByAlbum("nope") != nil || s.SongsByAlbum("") != nil {
		t.Fatal("unknown ids give nil")
	}
	var dead Store // no database
	dead.Ingest(fullPayload())
	dead.SetPlaylistTracks("p", []PlaylistTrack{{"a", "1"}})
	if dead.PlaylistTracks("p") != nil || dead.SongsByAlbum("a") != nil {
		t.Fatal("a store without a database returns nothing")
	}
	if songs, _, _, _ := dead.Stats(); songs != 0 || !dead.NeedsSync() {
		t.Fatal("a store without a database reports empty and needing sync")
	}
}

func TestIngestPersistsAcrossRestartAndTolerantOfConcurrentReads(t *testing.T) {
	dir := t.TempDir()
	s := New(dir)
	t.Cleanup(s.bg.Wait) // Ingest saves in the background; it must finish before the temp dir is removed
	var wg sync.WaitGroup
	stop := make(chan struct{})
	for i := 0; i < 3; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for {
				select {
				case <-stop:
					return
				default:
					s.SongsByAlbum("al.A")
					s.PlaylistTracks("p.1")
					s.Stats()
				}
			}
		}()
	}
	for i := 0; i < 20; i++ {
		s.Ingest(fullPayload())
	}
	close(stop)
	wg.Wait()
	s.save()
	again := New(dir)
	t.Cleanup(again.bg.Wait)
	if songs, _, _, _ := again.Stats(); songs != 5 {
		t.Fatalf("after a restart %d songs, want 5", songs)
	}
	if got := again.SongsByAlbum("al.A"); len(got) != 3 {
		t.Fatalf("album tracks after restart = %+v", got)
	}
}

func pagedServer(t *testing.T, handler http.HandlerFunc) *resty.Client {
	t.Helper()
	srv := httptest.NewServer(handler)
	t.Cleanup(srv.Close)
	return resty.New().SetBaseURL(srv.URL)
}

func TestFetchPlaylistTracksMapsIDsAndReattachesLimit(t *testing.T) {
	var limits []string
	c := pagedServer(t, func(w http.ResponseWriter, r *http.Request) {
		limits = append(limits, r.URL.Query().Get("limit"))
		w.Header().Set("Content-Type", "application/json")
		if r.URL.Query().Get("offset") == "" {
			fmt.Fprint(w, `{"data":[{"id":"i.1","attributes":{"playParams":{"catalogId":"c1"}}},`+
				`{"id":"i.2","attributes":{"playParams":{"id":"c2"}}}],"next":"/v1/me/library/playlists/p/tracks?offset=100"}`)
			return
		}
		fmt.Fprint(w, `{"data":[{"id":"i.3"}]}`)
	})
	got, err := fetchPlaylistTracks(context.Background(), c, "p")
	if err != nil || len(got) != 3 {
		t.Fatalf("got %+v, %v", got, err)
	}
	if got[0].CatalogID != "c1" || got[1].CatalogID != "c2" || got[2].CatalogID != "" {
		t.Fatalf("catalog ids = %+v", got)
	}
	if len(limits) != 2 || limits[0] != "100" || limits[1] != "100" {
		t.Fatalf("the page limit must be sent on every page, got %v", limits)
	}
}

func TestFetchPlaylistTracksReportsHTTPErrorsAndCancellation(t *testing.T) {
	c := pagedServer(t, func(w http.ResponseWriter, r *http.Request) {
		http.Error(w, "nope", http.StatusForbidden)
	})
	if _, err := fetchPlaylistTracks(context.Background(), c, "p"); err == nil || !strings.Contains(err.Error(), "403") {
		t.Fatalf("an API error must surface its status, got %v", err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, err := fetchPlaylistTracks(ctx, c, "p"); err == nil {
		t.Fatal("a cancelled context must stop the fetch")
	}
}

func TestFetchPlaylistTracksStopsAtThePageCap(t *testing.T) {
	n := 0
	c := pagedServer(t, func(w http.ResponseWriter, r *http.Request) {
		n++
		w.Header().Set("Content-Type", "application/json")
		fmt.Fprintf(w, `{"data":[],"next":"/v1/me/library/playlists/p/tracks?offset=%d"}`, n)
	})
	if _, err := fetchPlaylistTracks(context.Background(), c, "p"); err == nil {
		t.Fatal("an endless chain of fresh cursors must be cut off")
	}
	if n > maxPlaylistPages+1 {
		t.Fatalf("%d requests, the cap is %d", n, maxPlaylistPages)
	}
}
