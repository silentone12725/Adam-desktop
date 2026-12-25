//! `queries.go`: reading the cache, and the public queries.

use std::collections::BTreeMap;

use rusqlite::{Connection, Transaction};
use time::OffsetDateTime;

use crate::{AlbumInfo, PlaylistInfo, PlaylistTrack, SYNC_MAX_AGE, SongInfo, Store, parse_rfc3339};

/// Runs `q` and maps each row; `None` for a failed read as well as for no rows is Go's nil slice, so a failure is logged
/// and a partial list never passes for the whole library.
fn collect<T>(
    conn: &Connection,
    q: &str,
    params: impl rusqlite::Params,
    what: &str,
    row: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Option<Vec<T>> {
    let mut stmt = match conn.prepare(q) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[library] query failed: {e}");
            return None;
        }
    };
    let mut rows = match stmt.query(params) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[library] query failed: {e}");
            return None;
        }
    };
    let mut out = Vec::new();
    loop {
        match rows.next() {
            Ok(Some(r)) => match row(r) {
                Ok(v) => out.push(v),
                Err(e) => eprintln!("[library] scan {what}: {e}"),
            },
            Ok(None) => break,
            Err(e) => {
                eprintln!("[library] read {what}s: {e}");
                return None;
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

pub(crate) fn songs_in_tx(tx: &Transaction<'_>) -> Option<Vec<SongInfo>> {
    collect(
        tx,
        "SELECT lid,cid,name,artist,album,album_id,ms,track_number,disc_number FROM songs",
        [],
        "song",
        |r| {
            Ok(SongInfo {
                library_id: r.get(0)?,
                catalog_id: r.get(1)?,
                name: r.get(2)?,
                artist: r.get(3)?,
                album: r.get(4)?,
                album_id: r.get(5)?,
                duration_ms: r.get(6)?,
                track_number: r.get(7)?,
                disc_number: r.get(8)?,
            })
        },
    )
}

pub(crate) fn metadata_in_tx(tx: &Transaction<'_>) -> Option<std::collections::BTreeMap<String, serde_json::Value>> {
    let rows = collect(tx, "SELECT lid,json FROM metadata", [], "metadata", |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let map: std::collections::BTreeMap<_, _> = rows
        .into_iter()
        .filter_map(|(lid, json)| Some((lid, serde_json::from_str(&json).ok()?)))
        .collect();
    Some(map).filter(|m| !m.is_empty())
}

pub(crate) fn albums_in_tx(tx: &Transaction<'_>) -> Option<Vec<AlbumInfo>> {
    collect(
        tx,
        "SELECT lid,cid,name,artist,track_count FROM albums",
        [],
        "album",
        |r| {
            Ok(AlbumInfo {
                library_id: r.get(0)?,
                catalog_id: r.get(1)?,
                name: r.get(2)?,
                artist: r.get(3)?,
                track_count: r.get(4)?,
            })
        },
    )
}

fn playlists(conn: &Connection) -> Option<Vec<PlaylistInfo>> {
    collect(
        conn,
        "SELECT lid,name,track_count FROM playlists",
        [],
        "playlist",
        |r| {
            Ok(PlaylistInfo {
                library_id: r.get(0)?,
                name: r.get(1)?,
                track_count: r.get(2)?,
            })
        },
    )
}

pub(crate) fn playlists_in_tx(tx: &Transaction<'_>) -> Option<Vec<PlaylistInfo>> {
    playlists(tx)
}

/// Always a map (an empty one when there are no rows): the dump writes `{}`, not `null`.
pub(crate) fn all_playlist_tracks_in_tx(tx: &Transaction<'_>) -> Option<BTreeMap<String, Vec<PlaylistTrack>>> {
    let rows = collect(
        tx,
        "SELECT playlist_id,lid,cid FROM playlist_tracks ORDER BY playlist_id,position",
        [],
        "playlist track",
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                PlaylistTrack {
                    library_id: r.get(1)?,
                    catalog_id: r.get(2)?,
                },
            ))
        },
    );
    // A failed read must not look like an empty map; the row-count check in `save` refuses that dump.
    let mut out = BTreeMap::new();
    for (id, t) in rows.into_iter().flatten() {
        out.entry(id).or_insert_with(Vec::new).push(t);
    }
    Some(out)
}

pub(crate) fn synced_at_in_tx(conn: &Connection) -> Option<OffsetDateTime> {
    let val: String = conn
        .query_row("SELECT value FROM meta WHERE key='synced_at'", [], |r| r.get(0))
        .unwrap_or_default();
    parse_rfc3339(&val)
}

impl Store {
    /// `NeedsSync`: whether a sync should run. A time gate, not a count gate, so a genuinely empty library does not retry
    /// for ever: true only when no sync has completed or the last one is stale.
    pub fn needs_sync(&self) -> bool {
        let Some(conn) = self.conn() else { return true };
        match synced_at_in_tx(&conn) {
            None => true, // never synced
            Some(t) => (OffsetDateTime::now_utc() - t) > time::Duration::try_from(SYNC_MAX_AGE).unwrap_or_default(),
        }
    }

    /// `PlaylistTracks`: the ordered track list of a playlist, or `None` if it is not cached.
    pub fn playlist_tracks(&self, playlist_id: &str) -> Option<Vec<PlaylistTrack>> {
        let conn = self.conn()?;
        collect(
            &conn,
            "SELECT lid,cid FROM playlist_tracks WHERE playlist_id=? ORDER BY position",
            [playlist_id],
            "playlist track",
            |r| {
                Ok(PlaylistTrack {
                    library_id: r.get(0)?,
                    catalog_id: r.get(1)?,
                })
            },
        )
    }

    /// `SongsByAlbum`: the ordered tracks of a library album (for example `l.1OBwMCC`), or `None` when the album is not in
    /// the local database.
    pub fn songs_by_album(&self, album_id: &str) -> Option<Vec<PlaylistTrack>> {
        if album_id.is_empty() {
            return None;
        }
        let conn = self.conn()?;
        collect(
            &conn,
            "SELECT lid, cid FROM songs WHERE album_id = ? ORDER BY disc_number ASC, track_number ASC, rowid ASC",
            [album_id],
            "album track",
            |r| {
                Ok(PlaylistTrack {
                    library_id: r.get(0)?,
                    catalog_id: r.get(1)?,
                })
            },
        )
    }

    /// Every song's searchable words, split again only when the database has changed.
    fn search_rows(&self) -> Option<std::sync::Arc<Vec<SearchRow>>> {
        let conn = self.conn()?;
        let changes: i64 = conn.query_row("SELECT total_changes()", [], |r| r.get(0)).ok()?;
        let mut kept = self.inner.search.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, rows)) = kept.as_ref()
            && *at == changes
        {
            return Some(rows.clone());
        }
        let rows = collect(
            &conn,
            "SELECT s.lid, s.name, s.artist, s.album, coalesce(\
            json_extract(m.json, '$.relationships.catalog.data[0].attributes.composerName'), \
            json_extract(m.json, '$.attributes.composerName')) \
            FROM songs s LEFT JOIN metadata m ON m.lid = s.lid ORDER BY s.album, s.disc_number, s.track_number",
            [],
            "song",
            |r| {
                let text = |i| r.get::<_, Option<String>>(i).map(Option::unwrap_or_default);
                Ok((text(0)?, text(1)?, text(2)?, text(3)?, text(4)?))
            },
        )?;
        let rows: std::sync::Arc<Vec<SearchRow>> = std::sync::Arc::new(
            rows.into_iter()
                .map(|(lid, name, artist, album, composer)| {
                    (lid, [name, album, artist, composer].map(|f| search_words(&f)))
                })
                .collect(),
        );
        *kept = Some((changes, rows.clone()));
        Some(rows)
    }

    /// Library song ids matching `term`, best first: songs whose title matches, then those matching by album (a film's
    /// name finds its songs), then by artist, then by composer. Spelling is forgiving (see [`search_words`]), which Apple's search is not.
    pub fn search_songs(&self, term: &str, limit: usize) -> Option<Vec<String>> {
        let want = search_words(term);
        if want.is_empty() {
            return None;
        }
        let rows = self.search_rows()?;
        let mut hits: Vec<(usize, u8, &str)> = rows
            .iter()
            .filter_map(|(lid, fields)| {
                // How far off the spelling is, using the first `n` fields; `None` when a word is nowhere in them.
                let off = |n: usize| -> Option<usize> {
                    want.iter()
                        .map(|w| fields[..n].iter().flatten().filter_map(|h| typos(w, h)).min())
                        .sum()
                };
                let (rank, typos) = (1..=4).find_map(|n| off(n).map(|t| (n, t)))?;
                Some((typos, rank as u8, lid.as_str()))
            })
            .collect();
        // Misspellings count only when nothing matches as typed.
        let best = hits.iter().map(|h| h.0).min().unwrap_or(0);
        hits.retain(|h| best > 0 || h.0 == 0);
        hits.sort_by_key(|h| (h.0, h.1)); // stable: album and track order within a rank
        Some(hits.into_iter().take(limit).map(|h| h.2.to_owned()).collect())
    }

    /// `Playlists`: every cached playlist.
    pub fn playlists(&self) -> Option<Vec<PlaylistInfo>> {
        playlists(&*self.conn()?)
    }

    /// `Stats`: `(songs, albums, playlists, synced_at)`; zeros for a store without a database.
    pub fn stats(&self) -> (i64, i64, i64, Option<OffsetDateTime>) {
        let Some(conn) = self.conn() else {
            return (0, 0, 0, None);
        };
        let count = |t: &str| {
            conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                .unwrap_or(0)
        };
        (
            count("songs"),
            count("albums"),
            count("playlists"),
            synced_at_in_tx(&conn),
        )
    }

    /// `SetPlaylistTracks`: caches a fetched track list for a playlist.
    pub fn set_playlist_tracks(&self, playlist_id: &str, tracks: &[PlaylistTrack]) {
        let ok = {
            let Some(mut conn) = self.conn() else { return };
            let Ok(tx) = conn.transaction() else { return };
            let r = (|| -> rusqlite::Result<()> {
                tx.execute("DELETE FROM playlist_tracks WHERE playlist_id=?", [playlist_id])?;
                for (i, t) in tracks.iter().enumerate() {
                    tx.execute(
                        "INSERT INTO playlist_tracks(playlist_id,position,lid,cid) VALUES(?,?,?,?)",
                        rusqlite::params![playlist_id, i as i64, t.library_id, t.catalog_id],
                    )?;
                }
                Ok(())
            })();
            match r.and_then(|()| tx.commit()) {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("[library] set playlist tracks: {e}");
                    false
                }
            }
        };
        if ok {
            self.save_async();
        }
    }
}

/// The words of a title or a search, lower-cased, with apostrophes dropped and doubled letters written once, so that
/// "ranjhana" finds "Raanjhanaa".
/// A song's id and the words of its title, album, artist and composer.
pub(crate) type SearchRow = (String, [Vec<String>; 4]);

fn search_words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .replace(['\'', '’'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut out: Vec<char> = w.chars().collect();
            out.dedup_by(|a, b| a == b && a.is_alphabetic());
            out.into_iter().collect()
        })
        .collect()
}

/// How many letters of `word` are wrong when read as the start of `have` (a letter wrong, missing, extra or swapped
/// with its neighbour). `None` beyond what a word that long forgives: nothing to 3 letters, 1 to 6, 2 above.
fn typos(word: &str, have: &str) -> Option<usize> {
    if have.starts_with(word) {
        return Some(0);
    }
    let (w, h): (Vec<char>, Vec<char>) = (word.chars().collect(), have.chars().collect());
    let allowed = match w.len() {
        0..=3 => return None,
        4..=6 => 1,
        _ => 2,
    };
    // Edit distance over rows of `word`; the last row's smallest cell is the best-matching start of `have`.
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=h.len()).collect();
    for i in 1..=w.len() {
        let mut row = vec![i];
        for j in 1..=h.len() {
            let mut d = (last[j - 1] + usize::from(w[i - 1] != h[j - 1]))
                .min(last[j] + 1)
                .min(row[j - 1] + 1);
            if i > 1 && j > 1 && w[i - 1] == h[j - 2] && w[i - 2] == h[j - 1] {
                d = d.min(before[j - 2] + 1);
            }
            row.push(d);
        }
        before = std::mem::replace(&mut last, row);
    }
    last.into_iter().min().filter(|&d| d <= allowed)
}

#[cfg(test)]
mod search_tests {
    use super::*;

    #[test]
    fn everything_apple_sent_is_kept_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let payload: crate::IngestPayload = serde_json::from_str(
            r#"{"songs":[{"id":"i.1","type":"library-songs","attributes":{"name":"Tum Tak","genreNames":["Bollywood"]},
            "relationships":{"catalog":{"data":[{"id":"9","attributes":{"composerName":"A. R. Rahman","isrc":"X1"}}]}}}]}"#,
        )
        .unwrap();
        let store = Store::new(dir.path());
        store.ingest(&payload);
        store.wait_background();
        let again = Store::new(dir.path());
        assert_eq!(again.search_songs("rahman", 50).unwrap(), ["i.1"]);
        assert!(!again.needs_sync());
        let conn = again.conn().unwrap();
        let json: String = conn
            .query_row("SELECT json FROM metadata WHERE lid='i.1'", [], |r| r.get(0))
            .unwrap();
        assert!(json.contains("Bollywood") && json.contains("X1"), "{json}");
    }

    #[test]
    fn a_films_name_finds_its_songs_however_it_is_spelled() {
        let want = search_words("Ranjhana");
        assert_eq!(want, search_words("Raanjhanaa"));
        assert_eq!(search_words("Don't Stop 1999"), ["dont", "stop", "1999"]);
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        {
            let conn = store.conn().unwrap();
            conn.execute_batch(
                "INSERT INTO songs (lid, name, artist, album, track_number) VALUES
                 ('i.tum', 'Tum Tak', 'A. R. Rahman', 'Raanjhanaa (Original Motion Picture Soundtrack)', 2),
                 ('i.title', 'Raanjhanaa', 'Jaswinder Singh', 'Raanjhanaa (Original Motion Picture Soundtrack)', 1),
                 ('i.other', 'Kesariya', 'Arijit Singh', 'Brahmastra', 1);
                 INSERT INTO metadata (lid, json) VALUES ('i.other',
                 '{\"relationships\":{\"catalog\":{\"data\":[{\"attributes\":{\"composerName\":\"Pritam & Amitabh Bhattacharya\"}}]}}}');",
            )
            .unwrap();
        }
        assert_eq!(store.search_songs("ranjhana", 50).unwrap(), ["i.title", "i.tum"]);
        assert_eq!(store.search_songs("tum rahman", 50).unwrap(), ["i.tum"]);
        assert_eq!(store.search_songs("pritam", 50).unwrap(), ["i.other"]);
        // A wrong, missing or swapped letter.
        assert_eq!(store.search_songs("kesraiya", 50).unwrap(), ["i.other"]);
        assert_eq!(store.search_songs("arjit sing", 50).unwrap(), ["i.other"]);
        assert_eq!(store.search_songs("ranjhna", 50).unwrap(), ["i.title", "i.tum"]);
        assert_eq!((typos("tum", "tun"), typos("kesari", "kesariya")), (None, Some(0)));
        assert!(store.search_songs("zzz", 50).unwrap().is_empty());
        assert!(store.search_songs("  ", 50).is_none());
    }
}
