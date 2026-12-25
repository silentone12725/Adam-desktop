package library

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func savedStore(t *testing.T) (*Store, []byte) {
	t.Helper()
	s := tempStore(t)
	s.Ingest(fullPayload())
	s.bg.Wait()
	b, err := os.ReadFile(s.encPath)
	if err != nil {
		t.Fatal(err)
	}
	return s, b
}

// A dump that cannot be read completely must never replace the good file on disk.
func TestSaveKeepsTheGoodFileWhenATableCannotBeRead(t *testing.T) {
	for name, stmt := range map[string]string{
		"songs":          "DROP TABLE songs",
		"albums":         "DROP TABLE albums",
		"playlists":      "DROP TABLE playlists",
		"tracks":         "DROP TABLE playlist_tracks",
		"null song":      "UPDATE songs SET name=NULL",
		"null album":     "UPDATE albums SET name=NULL",
		"null playlist":  "UPDATE playlists SET name=NULL",
		"null track row": "UPDATE playlist_tracks SET lid=NULL",
	} {
		s, good := savedStore(t)
		if _, err := s.db.Exec(stmt); err != nil {
			t.Fatal(err)
		}
		s.save()
		if now, _ := os.ReadFile(s.encPath); string(now) != string(good) {
			t.Errorf("%s: the cache file was overwritten with a truncated dump", name)
		}
	}
}

func TestSaveFailuresLeaveNoTempFile(t *testing.T) {
	s, _ := savedStore(t)
	os.Remove(s.encPath)
	if err := os.MkdirAll(filepath.Join(s.encPath, "in-the-way"), 0o700); err != nil {
		t.Fatal(err)
	}
	s.save() // rename onto a non-empty directory fails
	if _, err := os.Stat(s.encPath + ".tmp"); !os.IsNotExist(err) {
		t.Errorf("temp file left behind: %v", err)
	}
	os.RemoveAll(s.encPath)
	if err := os.MkdirAll(s.encPath+".tmp", 0o700); err != nil {
		t.Fatal(err)
	}
	s.save() // the temp path cannot be opened
	if _, err := os.Stat(s.encPath); !os.IsNotExist(err) {
		t.Error("a cache file appeared although the write failed")
	}
	s.db.Close()
	s.save() // closed database: nothing to do, no panic
}

func TestLoadRejectsUnreadableDumps(t *testing.T) {
	for name, plain := range map[string][]byte{"not json": []byte("nope"), "short": nil} {
		s := tempStore(t)
		enc := []byte("abc")
		if plain != nil {
			var err error
			if enc, err = s.encrypt(plain); err != nil {
				t.Fatal(err)
			}
		}
		os.WriteFile(s.encPath, enc, 0o600)
		s.load()
		if n, _, _, _ := s.Stats(); n != 0 {
			t.Errorf("%s: loaded %d songs", name, n)
		}
	}
	// a failing insert rolls the whole load back
	for _, table := range []string{"songs", "albums", "playlists", "playlist_tracks", "meta"} {
		s := tempStore(t)
		dc := diskCache{
			Version: 1, Revision: "r",
			Songs: []SongInfo{{LibraryID: "1"}}, Albums: []AlbumInfo{{LibraryID: "a"}},
			Playlists: []PlaylistInfo{{LibraryID: "p"}},
			PlTracks:  map[string][]PlaylistTrack{"p": {{LibraryID: "1"}}},
		}
		plain, _ := json.Marshal(dc)
		enc, err := s.encrypt(plain)
		if err != nil {
			t.Fatal(err)
		}
		os.WriteFile(s.encPath, enc, 0o600)
		if _, err := s.db.Exec("DROP TABLE " + table); err != nil {
			t.Fatal(err)
		}
		s.load()
		if table != "songs" && len(s.queryPlaylists()) != 0 {
			t.Errorf("%s: a partial load was committed", table)
		}
	}
}

func TestKeyFileOfTheWrongSizeIsReportedNotReplaced(t *testing.T) {
	dir := t.TempDir()
	os.WriteFile(filepath.Join(dir, "library.key"), []byte("short"), 0o600)
	s := New(dir)
	t.Cleanup(s.bg.Wait)
	if _, err := s.encrypt([]byte("x")); err == nil {
		t.Error("encrypted with a damaged key")
	}
	if _, err := s.decrypt([]byte("x")); err == nil {
		t.Error("decrypted with a damaged key")
	}
	s.Ingest(fullPayload())
	s.bg.Wait()
	if b, _ := os.ReadFile(filepath.Join(dir, "library.key")); string(b) != "short" {
		t.Errorf("the key file was replaced: %q", b)
	}
	missing := New(filepath.Join(dir, "no", "such"))
	if _, err := missing.encKey(); err == nil {
		t.Error("a key appeared in a directory that does not exist")
	}
}
