package library

import (
	"encoding/json"
	"testing"
)

// The catalog ID is taken from whichever field Apple filled in.
func TestIngestCatalogIDFallbacks(t *testing.T) {
	s := New(t.TempDir())
	t.Cleanup(s.bg.Wait) // the background save must finish before the temp dir is removed
	item := func(raw string) (it amItem) {
		if err := json.Unmarshal([]byte(raw), &it); err != nil {
			t.Fatal(err)
		}
		return it
	}
	s.Ingest(IngestPayload{
		Albums: []amItem{
			item(`{"id":"l.a","attributes":{"name":"A","playParams":{"id":"play-id"}}}`),
			item(`{"id":"l.b","attributes":{"name":"B"},"relationships":{"catalog":{"data":[{"id":"rel-id"}]}}}`),
		},
		PlaylistTracks: map[string][]amItem{"p.1": {item(`{"id":"i.1","attributes":{"playParams":{"id":"track-play-id"}}}`)}},
	})
	got := s.PlaylistTracks("p.1")
	if len(got) != 1 || got[0].CatalogID != "track-play-id" {
		t.Errorf("tracks = %+v", got)
	}
	var cids []string
	rows, err := s.db.Query("SELECT cid FROM albums ORDER BY lid")
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	for rows.Next() {
		var c string
		rows.Scan(&c)
		cids = append(cids, c)
	}
	if len(cids) != 2 || cids[0] != "play-id" || cids[1] != "rel-id" {
		t.Errorf("album catalog ids = %v", cids)
	}
}

// A store whose database could not be opened answers every read with nothing.
func TestStoreWithoutADatabase(t *testing.T) {
	s := &Store{}
	if s.querySongsInTx(nil) != nil || s.queryAllPlaylistTracksInTx(nil) != nil {
		t.Error("rows from no database")
	}
}

// A dump that cannot be loaded completely is not loaded at all.
func TestLoadIsAllOrNothingPerTable(t *testing.T) {
	full, _ := savedStore(t)
	full.db.Exec("INSERT OR REPLACE INTO meta(key,value) VALUES('revision','r1')")
	full.save()
	for _, table := range []string{"songs", "albums", "playlists", "playlist_tracks", "meta"} {
		s := New(t.TempDir())
		t.Cleanup(s.bg.Wait) // the background save must finish before the temp dir is removed
		s.keyPath, s.encPath = full.keyPath, full.encPath
		if _, err := s.db.Exec("DROP TABLE " + table); err != nil {
			t.Fatal(err)
		}
		s.load()
		for _, other := range []string{"songs", "albums", "playlists"} {
			if other == table {
				continue
			}
			var n int
			if err := s.db.QueryRow("SELECT COUNT(*) FROM " + other).Scan(&n); err != nil || n != 0 {
				t.Errorf("without %s: %s holds %d rows (%v)", table, other, n, err)
			}
		}
	}
}

// An error part way through a table is reported and does not stop the store answering.
func TestReadErrorPartWayThroughATable(t *testing.T) {
	s := New(t.TempDir())
	t.Cleanup(s.bg.Wait) // the background save must finish before the temp dir is removed
	const bad = "abs(-9223372036854775807-1)"
	for _, q := range []string{
		"DROP TABLE songs",
		"CREATE VIEW songs(lid,cid,name,artist,album,album_id,ms,track_number,disc_number) AS " +
			"SELECT 'a','c','n','r','al','1',1,1,1 UNION ALL SELECT " + bad + ",'','','','','',1,1,1",
		"DROP TABLE albums",
		"CREATE VIEW albums(lid,cid,name,artist,track_count) AS SELECT 'a','c','n','r',1 UNION ALL SELECT " + bad + ",'','','',1",
		"DROP TABLE playlists",
		"CREATE VIEW playlists(lid,name,track_count) AS SELECT 'p','n',1 UNION ALL SELECT " + bad + ",'',1",
	} {
		if _, err := s.db.Exec(q); err != nil {
			t.Fatal(err)
		}
	}
	tx, err := s.db.Begin()
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Rollback()
	if got := s.querySongsInTx(tx); len(got) > 1 {
		t.Errorf("songs = %+v", got)
	}
	if got := queryAlbumsInTx(tx); len(got) > 1 {
		t.Errorf("albums = %+v", got)
	}
	if got := s.queryPlaylistsInTx(tx); len(got) > 1 {
		t.Errorf("playlists = %+v", got)
	}
}
