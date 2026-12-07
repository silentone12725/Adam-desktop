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
