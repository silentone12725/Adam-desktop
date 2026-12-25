package library

import (
	"database/sql"
	"fmt"
	"log"
	"time"
)

// IngestPayload is sent by the JS library sync function.
// Items match the Apple Music API response schema.
type IngestPayload struct {
	Songs          []amItem            `json:"songs"`
	Albums         []amItem            `json:"albums"`
	Playlists      []amItem            `json:"playlists"`
	PlaylistTracks map[string][]amItem `json:"playlistTracks"` // playlistID → items
	Revision       string              `json:"revision"`       // opaque revision token for delta sync
}

// Ingest replaces the cache with pre-fetched library data from the JS layer.
// MusicKit JS owns authentication; the engine stores and encrypts the result.
func (s *Store) Ingest(p IngestPayload) {
	if s.db == nil {
		return
	}
	// An empty payload over a library that has data is a failed sync (a request that errored part-way, a
	// signed-out page), not a library that was emptied: replacing the cache with it would wipe the songs and
	// mark the cache fresh for a day. A store that is itself empty still takes it, so a genuinely empty
	// library does not retry forever.
	if len(p.Songs) == 0 && len(p.Albums) == 0 && len(p.Playlists) == 0 && len(p.PlaylistTracks) == 0 {
		if songs, albums, playlists, _ := s.Stats(); songs+albums+playlists > 0 {
			log.Printf("[library] ingest ignored: empty payload would replace %d songs, %d albums, %d playlists", songs, albums, playlists)
			return
		}
	}
	tx, err := s.db.Begin()
	if err != nil {
		log.Printf("[library] ingest begin tx: %v", err)
		return
	}
	defer tx.Rollback() //nolint:errcheck
	for _, q := range []string{"DELETE FROM songs", "DELETE FROM albums", "DELETE FROM playlists"} {
		if _, err := tx.Exec(q); err != nil {
			log.Printf("[library] ingest %s: %v", q, err)
			return
		}
	}

	if err := ingestSongs(tx, p.Songs); err != nil {
		log.Printf("[library] %v", err)
		return
	}
	if err := ingestAlbums(tx, p.Albums); err != nil {
		log.Printf("[library] %v", err)
		return
	}
	if err := ingestPlaylists(tx, p.Playlists); err != nil {
		log.Printf("[library] %v", err)
		return
	}
	if err := ingestPlaylistTracks(tx, p.PlaylistTracks); err != nil {
		log.Printf("[library] %v", err)
		return
	}

	if _, err := tx.Exec("INSERT OR REPLACE INTO meta(key,value) VALUES('synced_at',?)",
		time.Now().Format(time.RFC3339)); err != nil {
		log.Printf("[library] ingest meta: %v", err)
		return
	}
	if p.Revision != "" {
		if _, err := tx.Exec("INSERT OR REPLACE INTO meta(key,value) VALUES('revision',?)", p.Revision); err != nil {
			log.Printf("[library] ingest meta: %v", err)
			return
		}
	}
	if err := tx.Commit(); err != nil {
		log.Printf("[library] ingest commit: %v", err)
		return
	}

	log.Printf("[library] ingested: %d songs, %d albums, %d playlists", len(p.Songs), len(p.Albums), len(p.Playlists))
	s.saveAsync()
}

func ingestSongs(tx *sql.Tx, songs []amItem) error {
	stmt, err := tx.Prepare("INSERT OR REPLACE INTO songs(lid,cid,name,artist,album,album_id,ms,track_number,disc_number) VALUES(?,?,?,?,?,?,?,?,?)")
	if err != nil {
		return fmt.Errorf("ingest prepare songs: %w", err)
	}
	defer stmt.Close()
	for _, item := range songs {
		cid := item.Attributes.PlayParams.CatalogID
		if cid == "" {
			cid = item.Attributes.PlayParams.ID
		}
		if cid == "" && len(item.Relationships.Catalog.Data) > 0 {
			cid = item.Relationships.Catalog.Data[0].ID
		}
		albumID := ""
		if len(item.Relationships.Albums.Data) > 0 {
			albumID = item.Relationships.Albums.Data[0].ID
		}
		if _, err := stmt.Exec(item.ID, cid, item.Attributes.Name, item.Attributes.ArtistName,
			item.Attributes.AlbumName, albumID, item.Attributes.DurationInMillis,
			item.Attributes.TrackNumber, item.Attributes.DiscNumber); err != nil {
			return fmt.Errorf("ingest song %s: %w", item.ID, err)
		}
	}
	return nil
}

func ingestAlbums(tx *sql.Tx, albums []amItem) error {
	stmt, err := tx.Prepare("INSERT OR REPLACE INTO albums(lid,cid,name,artist,track_count) VALUES(?,?,?,?,?)")
	if err != nil {
		return fmt.Errorf("ingest prepare albums: %w", err)
	}
	defer stmt.Close()
	for _, item := range albums {
		cid := item.Attributes.PlayParams.CatalogID
		if cid == "" {
			cid = item.Attributes.PlayParams.ID
		}
		if cid == "" && len(item.Relationships.Catalog.Data) > 0 {
			cid = item.Relationships.Catalog.Data[0].ID
		}
		if _, err := stmt.Exec(item.ID, cid, item.Attributes.Name, item.Attributes.ArtistName, item.Attributes.TrackCount); err != nil {
			return fmt.Errorf("ingest album %s: %w", item.ID, err)
		}
	}
	return nil
}

func ingestPlaylists(tx *sql.Tx, playlists []amItem) error {
	stmt, err := tx.Prepare("INSERT OR REPLACE INTO playlists(lid,name,track_count) VALUES(?,?,?)")
	if err != nil {
		return fmt.Errorf("ingest prepare playlists: %w", err)
	}
	defer stmt.Close()
	for _, item := range playlists {
		if _, err := stmt.Exec(item.ID, item.Attributes.Name, item.Attributes.TrackCount); err != nil {
			return fmt.Errorf("ingest playlist %s: %w", item.ID, err)
		}
	}
	return nil
}

// ingestPlaylistTracks replaces the tracks of every playlist the sync read. A playlist that is still listed but whose
// tracks the sync could not read keeps the ones it had; one that is no longer listed loses them.
func ingestPlaylistTracks(tx *sql.Tx, tracks map[string][]amItem) error {
	if _, err := tx.Exec("DELETE FROM playlist_tracks WHERE playlist_id NOT IN (SELECT lid FROM playlists)"); err != nil {
		return fmt.Errorf("ingest drop old playlist tracks: %w", err)
	}
	for plID := range tracks {
		if _, err := tx.Exec("DELETE FROM playlist_tracks WHERE playlist_id=?", plID); err != nil {
			return fmt.Errorf("ingest clear playlist %s: %w", plID, err)
		}
	}
	stmt, err := tx.Prepare("INSERT INTO playlist_tracks(playlist_id,position,lid,cid) VALUES(?,?,?,?)")
	if err != nil {
		return fmt.Errorf("ingest prepare playlist_tracks: %w", err)
	}
	defer stmt.Close()
	for plID, items := range tracks {
		for i, item := range items {
			cid := item.Attributes.PlayParams.CatalogID
			if cid == "" {
				cid = item.Attributes.PlayParams.ID
			}
			if _, err := stmt.Exec(plID, i, item.ID, cid); err != nil {
				return fmt.Errorf("ingest playlist %s track %d: %w", plID, i, err)
			}
		}
	}
	return nil
}
