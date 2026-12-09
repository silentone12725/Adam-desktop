// Package library provides an encrypted local metadata cache for the user's
// Apple Music library — songs, playlists, and playlist membership — mirroring
// what Android's MediaLibrary and Windows' AMPLibraryAgent do with their local
// SQLite stores.
//
// Runtime: in-memory SQLite (modernc.org/sqlite) for fast indexed queries.
// Persistence: AES-256-GCM encrypted JSON at ~/.cache/adam/library.enc.
// Key: 32-byte random key auto-generated at ~/.cache/adam/library.key.
//
// Data is populated by the JS layer via Ingest() — MusicKit JS fetches from
// Apple's API (handling auth internally) and POSTs the result to the engine.
package library

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"log"
	"os"
	"path/filepath"
	"sync"
	"time"

	_ "modernc.org/sqlite"
)

// SongInfo is the minimal metadata we cache per library song.
type SongInfo struct {
	LibraryID   string `json:"lid"`
	CatalogID   string `json:"cid,omitempty"`
	Name        string `json:"name"`
	Artist      string `json:"artist"`
	Album       string `json:"album"`
	AlbumID     string `json:"albumId,omitempty"`
	DurationMs  int    `json:"ms"`
	TrackNumber int    `json:"track,omitempty"`
	DiscNumber  int    `json:"disc,omitempty"`
}

// AlbumInfo is the minimal metadata we cache per library album.
type AlbumInfo struct {
	LibraryID  string `json:"lid"`
	CatalogID  string `json:"cid,omitempty"`
	Name       string `json:"name"`
	Artist     string `json:"artist"`
	TrackCount int    `json:"trackCount"`
}

// PlaylistInfo is the minimal metadata we cache per library playlist.
type PlaylistInfo struct {
	LibraryID  string `json:"lid"`
	Name       string `json:"name"`
	TrackCount int    `json:"trackCount"`
}

// PlaylistTrack is one entry in an ordered playlist track list.
type PlaylistTrack struct {
	LibraryID string `json:"lid"`
	CatalogID string `json:"cid,omitempty"`
}

// Store is the library cache backed by in-memory SQLite with encrypted persistence.
type Store struct {
	db      *sql.DB
	saveMu  sync.Mutex     // serialises save()
	bg      sync.WaitGroup // background saves in flight, so a test can wait for them before removing its directory
	keyPath string
	encPath string
	key     []byte // cached encryption key; loaded once in encKey()
	keyMu   sync.Mutex
}

// New creates a Store, initialises the in-memory schema, and loads any
// existing encrypted cache from disk.
func New(cacheDir string) *Store {
	db, err := sql.Open("sqlite", ":memory:")
	if err != nil {
		log.Printf("[library] open in-memory db: %v", err)
		return &Store{keyPath: filepath.Join(cacheDir, "library.key"), encPath: filepath.Join(cacheDir, "library.enc")}
	}
	// ":memory:" gives every connection its own empty database, so there must be exactly
	// one connection and it must never be recycled.
	db.SetMaxOpenConns(1)
	db.SetMaxIdleConns(1)
	db.SetConnMaxLifetime(0)
	db.SetConnMaxIdleTime(0)
	s := &Store{
		db:      db,
		keyPath: filepath.Join(cacheDir, "library.key"),
		encPath: filepath.Join(cacheDir, "library.enc"),
	}
	if err := s.initSchema(); err != nil {
		log.Printf("[library] init schema: %v — library cache disabled", err)
		db.Close() //nolint:errcheck
		s.db = nil
		return s
	}
	s.load()
	return s
}

// initSchema creates the tables. The database lives in memory and is rebuilt from the
// encrypted dump on every start, so the schema is simply its current shape; the dump
// carries its own format version (see cacheFormatVersion).
func (s *Store) initSchema() error {
	_, err := s.db.Exec(`
		CREATE TABLE IF NOT EXISTS songs (
			lid TEXT PRIMARY KEY, cid TEXT, name TEXT, artist TEXT, album TEXT, ms INTEGER,
			album_id TEXT NOT NULL DEFAULT '', track_number INTEGER NOT NULL DEFAULT 0,
			disc_number INTEGER NOT NULL DEFAULT 0
		);
		CREATE INDEX IF NOT EXISTS idx_songs_album_id ON songs(album_id);
		CREATE TABLE IF NOT EXISTS playlists (
			lid TEXT PRIMARY KEY, name TEXT, track_count INTEGER
		);
		CREATE TABLE IF NOT EXISTS playlist_tracks (
			playlist_id TEXT, position INTEGER, lid TEXT, cid TEXT,
			PRIMARY KEY (playlist_id, position)
		);
		CREATE TABLE IF NOT EXISTS albums (
			lid TEXT PRIMARY KEY, cid TEXT, name TEXT, artist TEXT, track_count INTEGER
		);
		CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
	`)
	return err
}

// ── Encryption helpers ────────────────────────────────────────────────────────

func (s *Store) encKey() ([]byte, error) {
	s.keyMu.Lock()
	defer s.keyMu.Unlock()
	if len(s.key) == 32 {
		return s.key, nil
	}
	read := func() ([]byte, error) {
		data, err := os.ReadFile(s.keyPath)
		if err != nil {
			return nil, err
		}
		if len(data) != 32 {
			return nil, fmt.Errorf("key file wrong length %d (expected 32) — delete %s to reset", len(data), s.keyPath)
		}
		return data, nil
	}
	data, err := read()
	if err == nil {
		s.key = data
		return s.key, nil
	}
	// Only a missing file means "no key yet". Any other failure (permissions, I/O) must
	// not mint a new key: that would overwrite the real one and orphan the cache.
	if !errors.Is(err, fs.ErrNotExist) {
		return nil, fmt.Errorf("read key: %w", err)
	}
	key := make([]byte, 32)
	if _, err := io.ReadFull(rand.Reader, key); err != nil {
		return nil, fmt.Errorf("generate key: %w", err)
	}
	// Write the key to a temp file and hard-link it into place: the link fails if another
	// process created the key first (then use theirs), and a reader never sees a
	// half-written key file.
	tmp, err := os.CreateTemp(filepath.Dir(s.keyPath), ".library.key.*")
	if err != nil {
		return nil, fmt.Errorf("write key: %w", err)
	}
	defer os.Remove(tmp.Name()) //nolint:errcheck
	if _, err := tmp.Write(key); err != nil {
		tmp.Close()
		return nil, fmt.Errorf("write key: %w", err)
	}
	if err := tmp.Close(); err != nil {
		return nil, fmt.Errorf("write key: %w", err)
	}
	if err := os.Link(tmp.Name(), s.keyPath); err != nil {
		if data, rerr := read(); rerr == nil {
			s.key = data
			return s.key, nil
		}
		return nil, fmt.Errorf("write key: %w", err)
	}
	s.key = key
	return s.key, nil
}

func (s *Store) encrypt(plain []byte) ([]byte, error) {
	key, err := s.encKey()
	if err != nil {
		return nil, err
	}
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return nil, err
	}
	nonce := make([]byte, gcm.NonceSize())
	if _, err := io.ReadFull(rand.Reader, nonce); err != nil {
		return nil, err
	}
	return gcm.Seal(nonce, nonce, plain, nil), nil
}

func (s *Store) decrypt(data []byte) ([]byte, error) {
	key, err := s.encKey()
	if err != nil {
		return nil, err
	}
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return nil, err
	}
	if len(data) < gcm.NonceSize() {
		return nil, fmt.Errorf("ciphertext too short")
	}
	return gcm.Open(nil, data[:gcm.NonceSize()], data[gcm.NonceSize():], nil)
}

// ── Persistence ───────────────────────────────────────────────────────────────

// cacheFormatVersion is the layout of the encrypted dump. A dump from a newer layout is
// ignored (and rebuilt by the next sync) rather than half-understood.
const cacheFormatVersion = 1

type diskCache struct {
	Version   int                        `json:"version,omitempty"`
	Songs     []SongInfo                 `json:"songs"`
	Albums    []AlbumInfo                `json:"albums"`
	Playlists []PlaylistInfo             `json:"playlists"`
	PlTracks  map[string][]PlaylistTrack `json:"playlistTracks"`
	SyncedAt  time.Time                  `json:"syncedAt"`
	Revision  string                     `json:"revision,omitempty"`
}

func (s *Store) load() {
	if s.db == nil {
		return
	}
	data, err := os.ReadFile(s.encPath)
	if err != nil {
		return // no cache yet
	}
	plain, err := s.decrypt(data)
	if err != nil {
		log.Printf("[library] load decrypt: %v", err)
		return
	}
	var dc diskCache
	if err := json.Unmarshal(plain, &dc); err != nil {
		log.Printf("[library] load unmarshal: %v", err)
		return
	}
	if dc.Version > cacheFormatVersion {
		log.Printf("[library] cache format v%d is newer than this build understands (v%d) — ignoring it", dc.Version, cacheFormatVersion)
		return
	}
	tx, err := s.db.Begin()
	if err != nil {
		log.Printf("[library] load begin tx: %v", err)
		return
	}
	defer tx.Rollback() //nolint:errcheck
	if err := loadTx(tx, &dc); err != nil {
		log.Printf("[library] load: %v", err)
		return
	}
	if err := tx.Commit(); err != nil {
		log.Printf("[library] load commit: %v", err)
		return
	}
	log.Printf("[library] cache loaded: %d songs, %d playlists (synced %s ago)",
		len(dc.Songs), len(dc.Playlists), time.Since(dc.SyncedAt).Round(time.Second))
}

func loadTx(tx *sql.Tx, dc *diskCache) error {
	for _, sg := range dc.Songs {
		if _, err := tx.Exec("INSERT OR REPLACE INTO songs(lid,cid,name,artist,album,album_id,ms,track_number,disc_number) VALUES(?,?,?,?,?,?,?,?,?)",
			sg.LibraryID, sg.CatalogID, sg.Name, sg.Artist, sg.Album, sg.AlbumID, sg.DurationMs, sg.TrackNumber, sg.DiscNumber); err != nil {
			return fmt.Errorf("songs: %w", err)
		}
	}
	for _, al := range dc.Albums {
		if _, err := tx.Exec("INSERT OR REPLACE INTO albums(lid,cid,name,artist,track_count) VALUES(?,?,?,?,?)",
			al.LibraryID, al.CatalogID, al.Name, al.Artist, al.TrackCount); err != nil {
			return fmt.Errorf("albums: %w", err)
		}
	}
	for _, pl := range dc.Playlists {
		if _, err := tx.Exec("INSERT OR REPLACE INTO playlists(lid,name,track_count) VALUES(?,?,?)",
			pl.LibraryID, pl.Name, pl.TrackCount); err != nil {
			return fmt.Errorf("playlists: %w", err)
		}
	}
	for plID, tracks := range dc.PlTracks {
		for i, t := range tracks {
			if _, err := tx.Exec("INSERT OR REPLACE INTO playlist_tracks(playlist_id,position,lid,cid) VALUES(?,?,?,?)",
				plID, i, t.LibraryID, t.CatalogID); err != nil {
				return fmt.Errorf("playlist_tracks: %w", err)
			}
		}
	}
	if _, err := tx.Exec("INSERT OR REPLACE INTO meta(key,value) VALUES('synced_at',?)",
		dc.SyncedAt.Format(time.RFC3339)); err != nil {
		return fmt.Errorf("meta: %w", err)
	}
	if dc.Revision != "" {
		if _, err := tx.Exec("INSERT OR REPLACE INTO meta(key,value) VALUES('revision',?)", dc.Revision); err != nil {
			return fmt.Errorf("meta: %w", err)
		}
	}
	return nil
}

// saveAsync persists the cache in the background.
func (s *Store) saveAsync() {
	s.bg.Add(1)
	go func() {
		defer s.bg.Done()
		s.save()
	}()
}

func (s *Store) save() {
	if s.db == nil {
		return
	}
	s.saveMu.Lock()
	defer s.saveMu.Unlock()

	// Dump all tables inside a read transaction so a concurrent Ingest() cannot
	// delete+reinsert between our individual queries, producing a split-brain JSON.
	rtx, err := s.db.Begin()
	if err != nil {
		log.Printf("[library] save begin read tx: %v", err)
		return
	}
	defer rtx.Rollback() //nolint:errcheck — read tx, rollback is always safe
	songs := s.querySongsInTx(rtx)
	albums := queryAlbumsInTx(rtx)
	pls := s.queryPlaylistsInTx(rtx)
	plTracks := s.queryAllPlaylistTracksInTx(rtx)
	syncedAt := s.querySyncedAtInTx(rtx)
	var revision string
	rtx.QueryRow("SELECT value FROM meta WHERE key='revision'").Scan(&revision) //nolint:errcheck — absent is fine

	// The query helpers answer nil for a failed read as well as for an empty table. Writing that over the good
	// file on disk would replace the library with a truncated one, so the dump is checked against the row counts
	// in the same transaction and a short one is not saved.
	trackRows := 0
	for _, t := range plTracks {
		trackRows += len(t)
	}
	for _, c := range []struct {
		table string
		got   int
	}{{"songs", len(songs)}, {"albums", len(albums)}, {"playlists", len(pls)}, {"playlist_tracks", trackRows}} {
		var want int
		if err := rtx.QueryRow("SELECT COUNT(*) FROM " + c.table).Scan(&want); err != nil || want != c.got {
			log.Printf("[library] save skipped: %s dump has %d rows, table has %d (err=%v)", c.table, c.got, want, err)
			return
		}
	}
	rtx.Commit() //nolint:errcheck — read-only, no changes to commit

	plain, err := json.Marshal(diskCache{Version: cacheFormatVersion, Songs: songs, Albums: albums, Playlists: pls, PlTracks: plTracks, SyncedAt: syncedAt, Revision: revision})
	if err != nil {
		log.Printf("[library] save marshal: %v", err)
		return
	}
	enc, err := s.encrypt(plain)
	if err != nil {
		log.Printf("[library] save encrypt: %v", err)
		return
	}
	// Write-then-rename so a crash mid-save never leaves a truncated library.enc.
	tmp := s.encPath + ".tmp"
	if err := writeFileSync(tmp, enc, 0o600); err != nil {
		log.Printf("[library] save write: %v", err)
		os.Remove(tmp)
		return
	}
	if err := os.Rename(tmp, s.encPath); err != nil {
		os.Remove(tmp)
		log.Printf("[library] save rename: %v", err)
	}
}

// writeFileSync writes and fsyncs, so a power loss after the rename cannot leave an empty file under the final name.
func writeFileSync(path string, data []byte, perm os.FileMode) error {
	f, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, perm)
	if err != nil {
		return err
	}
	if _, err := f.Write(data); err != nil {
		f.Close()
		return err
	}
	if err := f.Sync(); err != nil {
		f.Close()
		return err
	}
	return f.Close()
}
