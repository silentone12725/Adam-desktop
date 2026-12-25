package library

import "testing"

// A failure at any step of an ingest leaves the previous library in place.
func TestIngestIsAllOrNothing(t *testing.T) {
	trigger := func(table string) string {
		return "CREATE TRIGGER boom BEFORE INSERT ON " + table + " BEGIN SELECT RAISE(ABORT, 'boom'); END"
	}
	next := fullPayload()
	next.Revision = "next"
	next.Songs = next.Songs[:1]
	for name, stmts := range map[string][]string{
		"songs":           {trigger("songs")},
		"albums":          {trigger("albums")},
		"playlists":       {trigger("playlists")},
		"playlist tracks": {trigger("playlist_tracks")},
		"meta":            {trigger("meta")},
		"revision":        {"CREATE TRIGGER boom BEFORE INSERT ON meta WHEN NEW.key='revision' BEGIN SELECT RAISE(ABORT, 'boom'); END"},
		"delete":          {"CREATE TRIGGER boom BEFORE DELETE ON songs BEGIN SELECT RAISE(ABORT, 'boom'); END"},
	} {
		s := tempStore(t)
		s.Ingest(fullPayload())
		s.bg.Wait()
		for _, q := range stmts {
			if _, err := s.db.Exec(q); err != nil {
				t.Fatal(err)
			}
		}
		s.Ingest(next)
		if n, _, _, _ := s.Stats(); n != 5 {
			t.Errorf("%s: %d songs after a failed ingest, want the previous 5", name, n)
		}
	}
	// a prepare that cannot succeed
	for _, table := range []string{"songs", "albums", "playlists", "playlist_tracks"} {
		s := tempStore(t)
		if _, err := s.db.Exec("ALTER TABLE " + table + " RENAME COLUMN lid TO other"); err != nil {
			if _, err := s.db.Exec("ALTER TABLE " + table + " RENAME COLUMN playlist_id TO other"); err != nil {
				t.Fatal(err)
			}
		}
		s.Ingest(fullPayload())
		if n, a, p, _ := s.Stats(); n+a+p != 0 {
			t.Errorf("%s: partial ingest %d/%d/%d", table, n, a, p)
		}
	}
}

func TestQueriesOverUnreadableRows(t *testing.T) {
	s := tempStore(t)
	s.Ingest(fullPayload())
	s.bg.Wait()
	for _, q := range []string{"UPDATE playlist_tracks SET cid=NULL", "UPDATE songs SET lid=NULL"} {
		if _, err := s.db.Exec(q); err != nil {
			t.Fatal(err)
		}
	}
	if got := s.PlaylistTracks("p.1"); got != nil {
		t.Errorf("tracks = %v", got)
	}
	if got := s.SongsByAlbum("al.A"); got != nil {
		t.Errorf("album = %v", got)
	}
	if got := s.SongsByAlbum(""); got != nil {
		t.Errorf("no album = %v", got)
	}
	s.db.Exec("CREATE TRIGGER boom BEFORE INSERT ON playlist_tracks BEGIN SELECT RAISE(ABORT, 'boom'); END")
	s.SetPlaylistTracks("p.9", []PlaylistTrack{{LibraryID: "x"}})
	s.db.Exec("CREATE TRIGGER boom2 BEFORE DELETE ON playlist_tracks BEGIN SELECT RAISE(ABORT, 'boom'); END")
	s.SetPlaylistTracks("p.1", nil)

	s.db.Close()
	s.SetPlaylistTracks("p.1", nil)
	s.Ingest(fullPayload())
	if s.PlaylistTracks("p.1") != nil || s.SongsByAlbum("al.A") != nil || s.Playlists() != nil {
		t.Error("a closed database returned rows")
	}
	empty := &Store{}
	empty.SetPlaylistTracks("p", nil)
	empty.Ingest(fullPayload())
	if n, _, _, _ := empty.Stats(); n != 0 || empty.PlaylistTracks("p") != nil || empty.SongsByAlbum("a") != nil {
		t.Error("a store without a database returned data")
	}
}
