package library

import (
	"database/sql"
	"log"
	"time"
)

// syncMaxAge bounds how long a completed sync stays fresh before NeedsSync
// reports true again.
const syncMaxAge = 24 * time.Hour

// ── Query helpers ─────────────────────────────────────────────────────────────

// querySongs / queryPlaylists / queryAllPlaylistTracks / querySyncedAt all have
// *InTx variants used by save() so the full dump is one consistent snapshot.

// queryRows runs q on tx (or the store's db) and logs a failure instead of
// swallowing it: a silent nil here would make save() persist a truncated snapshot.
func (s *Store) queryRows(tx *sql.Tx, q string) *sql.Rows {
	var (
		rows *sql.Rows
		err  error
	)
	if tx != nil {
		rows, err = tx.Query(q)
	} else {
		rows, err = s.db.Query(q)
	}
	if err != nil {
		log.Printf("[library] query failed: %v", err)
		return nil
	}
	return rows
}

func (s *Store) querySongsInTx(tx *sql.Tx) []SongInfo {
	if tx == nil && s.db == nil {
		return nil
	}
	q := "SELECT lid,cid,name,artist,album,album_id,ms,track_number,disc_number FROM songs"
	rows := s.queryRows(tx, q)
	if rows == nil {
		return nil
	}
	defer rows.Close()
	var out []SongInfo
	for rows.Next() {
		var sg SongInfo
		if err := rows.Scan(&sg.LibraryID, &sg.CatalogID, &sg.Name, &sg.Artist, &sg.Album, &sg.AlbumID, &sg.DurationMs, &sg.TrackNumber, &sg.DiscNumber); err != nil {
			log.Printf("[library] scan song: %v", err)
			continue
		}
		out = append(out, sg)
	}
	if err := rows.Err(); err != nil {
		log.Printf("[library] read songs: %v", err)
		return nil
	}
	return out
}

func queryAlbumsInTx(tx *sql.Tx) []AlbumInfo {
	rows, err := tx.Query("SELECT lid,cid,name,artist,track_count FROM albums")
	if err != nil {
		return nil
	}
	defer rows.Close()
	var out []AlbumInfo
	for rows.Next() {
		var al AlbumInfo
		if err := rows.Scan(&al.LibraryID, &al.CatalogID, &al.Name, &al.Artist, &al.TrackCount); err != nil {
			log.Printf("[library] scan album: %v", err)
			continue
		}
		out = append(out, al)
	}
	if err := rows.Err(); err != nil {
		log.Printf("[library] read albums: %v", err)
		return nil
	}
	return out
}

func (s *Store) queryPlaylists() []PlaylistInfo { return s.queryPlaylistsInTx(nil) }
func (s *Store) queryPlaylistsInTx(tx *sql.Tx) []PlaylistInfo {
	if tx == nil && s.db == nil {
		return nil
	}
	q := "SELECT lid,name,track_count FROM playlists"
	rows := s.queryRows(tx, q)
	if rows == nil {
		return nil
	}
	defer rows.Close()
	var out []PlaylistInfo
	for rows.Next() {
		var pl PlaylistInfo
		if err := rows.Scan(&pl.LibraryID, &pl.Name, &pl.TrackCount); err != nil {
			log.Printf("[library] scan playlist: %v", err)
			continue
		}
		out = append(out, pl)
	}
	if err := rows.Err(); err != nil {
		log.Printf("[library] read playlists: %v", err)
		return nil // a partial list must not pass for the whole library
	}
	return out
}

func (s *Store) queryAllPlaylistTracksInTx(tx *sql.Tx) map[string][]PlaylistTrack {
	if tx == nil && s.db == nil {
		return nil
	}
	q := "SELECT playlist_id,lid,cid FROM playlist_tracks ORDER BY playlist_id,position"
	rows := s.queryRows(tx, q)
	if rows == nil {
		return nil
	}
	defer rows.Close()
	out := map[string][]PlaylistTrack{}
	for rows.Next() {
		var plID string
		var t PlaylistTrack
		if err := rows.Scan(&plID, &t.LibraryID, &t.CatalogID); err != nil {
			log.Printf("[library] scan playlist track: %v", err)
			continue
		}
		out[plID] = append(out[plID], t)
	}
	if err := rows.Err(); err != nil {
		log.Printf("[library] read playlist tracks: %v", err)
		return nil
	}
	return out
}

func (s *Store) querySyncedAt() time.Time { return s.querySyncedAtInTx(nil) }
func (s *Store) querySyncedAtInTx(tx *sql.Tx) time.Time {
	var val string
	if tx != nil {
		tx.QueryRow("SELECT value FROM meta WHERE key='synced_at'").Scan(&val)
	} else {
		s.db.QueryRow("SELECT value FROM meta WHERE key='synced_at'").Scan(&val)
	}
	if val == "" {
		return time.Time{}
	}
	t, _ := time.Parse(time.RFC3339, val)
	return t
}

// ── Public API ────────────────────────────────────────────────────────────────

// NeedsSync reports whether a sync should run.
// Uses a time-gate rather than a count-gate so a genuinely empty library
// (user has no Apple Music songs) doesn't trigger an infinite retry loop.
// Returns true only when no sync has ever completed or the last sync is stale.
func (s *Store) NeedsSync() bool {
	if s.db == nil {
		return true
	}
	t := s.querySyncedAt()
	if t.IsZero() {
		return true // never synced
	}
	return time.Since(t) > syncMaxAge
}

// PlaylistTracks returns the ordered track list for a playlist ID, or nil if not cached.
func (s *Store) PlaylistTracks(playlistID string) []PlaylistTrack {
	if s.db == nil {
		return nil
	}
	rows, err := s.db.Query(
		"SELECT lid,cid FROM playlist_tracks WHERE playlist_id=? ORDER BY position", playlistID)
	if err != nil {
		return nil
	}
	defer rows.Close()
	var tracks []PlaylistTrack
	for rows.Next() {
		var t PlaylistTrack
		if err := rows.Scan(&t.LibraryID, &t.CatalogID); err != nil {
			log.Printf("[library] scan playlist track: %v", err)
			return nil
		}
		tracks = append(tracks, t)
	}
	if err := rows.Err(); err != nil {
		log.Printf("[library] read playlist %s: %v", playlistID, err)
		return nil
	}
	return tracks // nil if no rows (= not cached)
}

// SongsByAlbum returns ordered tracks for a library album ID (e.g. "l.1OBwMCC").
// Returns nil when the album is not in the local DB (not yet synced or album_id absent).
func (s *Store) SongsByAlbum(albumID string) []PlaylistTrack {
	if s.db == nil || albumID == "" {
		return nil
	}
	rows, err := s.db.Query(
		"SELECT lid, cid FROM songs WHERE album_id = ? ORDER BY disc_number ASC, track_number ASC, rowid ASC", albumID)
	if err != nil || rows == nil {
		return nil
	}
	defer rows.Close()
	var out []PlaylistTrack
	for rows.Next() {
		var t PlaylistTrack
		if err := rows.Scan(&t.LibraryID, &t.CatalogID); err != nil {
			log.Printf("[library] scan album track: %v", err)
			return nil
		}
		out = append(out, t)
	}
	if err := rows.Err(); err != nil {
		log.Printf("[library] read album %s: %v", albumID, err)
		return nil
	}
	return out
}

// Playlists returns all cached playlists.
func (s *Store) Playlists() []PlaylistInfo {
	return s.queryPlaylists()
}

// Stats returns current cache size info.
func (s *Store) Stats() (songs, albums, playlists int, syncedAt time.Time) {
	if s.db == nil {
		return
	}
	s.db.QueryRow("SELECT COUNT(*) FROM songs").Scan(&songs)
	s.db.QueryRow("SELECT COUNT(*) FROM albums").Scan(&albums)
	s.db.QueryRow("SELECT COUNT(*) FROM playlists").Scan(&playlists)
	syncedAt = s.querySyncedAt()
	return
}

// SetPlaylistTracks caches a fetched track list for a playlist.
func (s *Store) SetPlaylistTracks(playlistID string, tracks []PlaylistTrack) {
	if s.db == nil {
		return
	}
	tx, err := s.db.Begin()
	if err != nil {
		return
	}
	defer tx.Rollback() //nolint:errcheck
	if _, err := tx.Exec("DELETE FROM playlist_tracks WHERE playlist_id=?", playlistID); err != nil {
		log.Printf("[library] set playlist tracks delete: %v", err)
		return
	}
	for i, t := range tracks {
		if _, err := tx.Exec("INSERT INTO playlist_tracks(playlist_id,position,lid,cid) VALUES(?,?,?,?)",
			playlistID, i, t.LibraryID, t.CatalogID); err != nil {
			log.Printf("[library] set playlist tracks insert: %v", err)
			return
		}
	}
	if err := tx.Commit(); err != nil {
		log.Printf("[library] set playlist tracks commit: %v", err)
		return
	}
	s.saveAsync()
}
