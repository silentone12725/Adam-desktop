package library

// Cross-engine compatibility fixture. The Go engine writes <dir>/cache/{library.key,library.enc} plus
// <dir>/manifest.json; the Rust port (engine-rs/crates/library) must read it, and Go must read what Rust writes the same
// way.
//
//	ADAM_COMPAT_WRITE=<dir> go test ./core/library -run TestCompatWrite   Go writes the fixture
//	ADAM_COMPAT_READ=<dir>  go test ./core/library -run TestCompatRead    Go verifies a fixture (Rust's too)

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"testing"
)

type compatManifest struct {
	Songs     int      `json:"songs"`
	Albums    int      `json:"albums"`
	Playlists int      `json:"playlists"`
	Revision  string   `json:"revision"`
	AlbumA    []string `json:"albumA"`
	AlbumB    []string `json:"albumB"`
	Playlist  []string `json:"playlist"`
	Names     []string `json:"names"`
	Plaintext string   `json:"plaintext"` // the decrypted dump, with its syncedAt blanked
}

func compatPayload() IngestPayload {
	p := fullPayload()
	// A name with the characters Go escapes in JSON, and a non-ASCII one.
	p.Songs[0].Attributes.Name = "A & B <x>   ü日本"
	return p
}

func TestCompatWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("ADAM_COMPAT_WRITE not set")
	}
	cache := filepath.Join(dir, "cache")
	if err := os.MkdirAll(cache, 0o700); err != nil {
		t.Fatal(err)
	}
	s := New(cache)
	s.Ingest(compatPayload())
	s.bg.Wait()
	s.save()
	m := compatSummary(t, s)
	plain := compatPlain(t, s, cache)
	m.Plaintext = plain
	b, _ := json.MarshalIndent(m, "", "  ")
	if err := os.WriteFile(filepath.Join(dir, "manifest.json"), append(b, '\n'), 0o644); err != nil {
		t.Fatal(err)
	}
}

func compatSummary(t *testing.T, s *Store) compatManifest {
	t.Helper()
	songs, albums, playlists, _ := s.Stats()
	var rev string
	s.db.QueryRow("SELECT value FROM meta WHERE key='revision'").Scan(&rev) //nolint:errcheck
	ids := func(ts []PlaylistTrack) []string {
		var out []string
		for _, x := range ts {
			out = append(out, x.LibraryID+"/"+x.CatalogID)
		}
		return out
	}
	var names []string
	rows, err := s.db.Query("SELECT name FROM songs ORDER BY lid")
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	for rows.Next() {
		var n string
		rows.Scan(&n) //nolint:errcheck
		names = append(names, n)
	}
	return compatManifest{
		Songs: songs, Albums: albums, Playlists: playlists, Revision: rev,
		AlbumA: ids(s.SongsByAlbum("al.A")), AlbumB: ids(s.SongsByAlbum("al.B")), Playlist: ids(s.PlaylistTracks("p.1")),
		Names: names,
	}
}

// compatPlain decrypts library.enc and blanks the sync time, which is the one volatile field.
func compatPlain(t *testing.T, s *Store, cache string) string {
	t.Helper()
	enc, err := os.ReadFile(filepath.Join(cache, "library.enc"))
	if err != nil {
		t.Fatal(err)
	}
	plain, err := s.decrypt(enc)
	if err != nil {
		t.Fatal(err)
	}
	var m map[string]any
	if err := json.Unmarshal(plain, &m); err != nil {
		t.Fatal(err)
	}
	m["syncedAt"] = ""
	out, _ := json.Marshal(m) // sorted keys: a canonical form both engines can compare
	return string(out)
}

func TestCompatRead(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_READ")
	if dir == "" {
		t.Skip("ADAM_COMPAT_READ not set")
	}
	raw, err := os.ReadFile(filepath.Join(dir, "manifest.json"))
	if err != nil {
		t.Fatal(err)
	}
	var want compatManifest
	if err := json.Unmarshal(raw, &want); err != nil {
		t.Fatal(err)
	}
	cache := filepath.Join(dir, "cache")
	s := New(cache)
	got := compatSummary(t, s)
	got.Plaintext = compatPlain(t, s, cache)
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("the cache read as\n%+v\nwant\n%+v", got, want)
	}
}
