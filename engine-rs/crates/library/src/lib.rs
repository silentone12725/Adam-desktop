//! Port of `engine/core/library`: an encrypted local metadata cache for the user's Apple Music library (songs, albums,
//! playlists and playlist membership), mirroring what Android's MediaLibrary and Windows' AMPLibraryAgent do with their
//! local SQLite stores.
//!
//! Runtime: an in-memory SQLite database (one connection, never recycled: each connection of `:memory:` is its own
//! database) for fast indexed queries. Persistence: AES-256-GCM encrypted JSON at `library.enc`, with a 32-byte random key
//! at `library.key`, both in the cache folder. The data comes from the renderer, which fetches it through MusicKit JS
//! (handling authentication itself) and posts it to the engine.
//!
//! A result that Go returns as a nil slice is `None` here (the JSON of a nil slice is `null`, of an empty one `[]`).

mod fetch;
mod ingest;
mod queries;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{Result, anyhow};
use bad_apple_core::gojson;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

pub use fetch::{fetch_playlist_tracks_once, set_api_base};
pub use ingest::{AmAttributes, AmItem, AmPlayParams, AmRelationships, IngestPayload};

fn zero_i64(n: &i64) -> bool {
    *n == 0
}

/// `SongInfo`: the minimal metadata cached per library song.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SongInfo {
    #[serde(rename = "lid")]
    pub library_id: String,
    #[serde(rename = "cid", skip_serializing_if = "String::is_empty")]
    pub catalog_id: String,
    pub name: String,
    pub artist: String,
    pub album: String,
    #[serde(rename = "albumId", skip_serializing_if = "String::is_empty")]
    pub album_id: String,
    #[serde(rename = "ms")]
    pub duration_ms: i64,
    #[serde(rename = "track", skip_serializing_if = "zero_i64")]
    pub track_number: i64,
    #[serde(rename = "disc", skip_serializing_if = "zero_i64")]
    pub disc_number: i64,
}

/// `AlbumInfo`: the minimal metadata cached per library album.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlbumInfo {
    #[serde(rename = "lid")]
    pub library_id: String,
    #[serde(rename = "cid", skip_serializing_if = "String::is_empty")]
    pub catalog_id: String,
    pub name: String,
    pub artist: String,
    #[serde(rename = "trackCount")]
    pub track_count: i64,
}

/// `PlaylistInfo`: the minimal metadata cached per library playlist.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaylistInfo {
    #[serde(rename = "lid")]
    pub library_id: String,
    pub name: String,
    #[serde(rename = "trackCount")]
    pub track_count: i64,
}

/// `PlaylistTrack`: one entry of an ordered playlist track list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaylistTrack {
    #[serde(rename = "lid")]
    pub library_id: String,
    #[serde(rename = "cid", skip_serializing_if = "String::is_empty")]
    pub catalog_id: String,
}

/// The layout of the encrypted dump. A dump from a newer layout is ignored (and rebuilt by the next sync) rather than
/// half understood.
pub const CACHE_FORMAT_VERSION: i64 = 1;

/// How long a completed sync stays fresh before [`Store::needs_sync`] reports true again.
pub const SYNC_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

fn is_zero_version(n: &i64) -> bool {
    *n == 0
}

/// Go's zero `time.Time`, which `encoding/json` writes as this.
const ZERO_TIME: &str = "0001-01-01T00:00:00Z";

mod rfc3339_or_zero {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(t: &Option<OffsetDateTime>, s: S) -> Result<S::Ok, S::Error> {
        match t {
            None => s.serialize_str(ZERO_TIME),
            Some(t) => s.serialize_str(&super::format_rfc3339(*t)),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<OffsetDateTime>, D::Error> {
        let s = String::deserialize(d)?;
        Ok(super::parse_rfc3339(&s))
    }
}

/// `diskCache`: the plaintext of `library.enc`.
#[derive(Debug, Serialize, Deserialize)]
struct DiskCache {
    /// Library id -> the item as Apple sent it. Absent in a cache saved before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    metadata: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "is_zero_version")]
    version: i64,
    #[serde(default, deserialize_with = "gojson::opt_vec")]
    songs: Option<Vec<SongInfo>>,
    #[serde(default, deserialize_with = "gojson::opt_vec")]
    albums: Option<Vec<AlbumInfo>>,
    #[serde(default, deserialize_with = "gojson::opt_vec")]
    playlists: Option<Vec<PlaylistInfo>>,
    #[serde(rename = "playlistTracks", default, deserialize_with = "gojson::opt_map")]
    pl_tracks: Option<BTreeMap<String, Vec<PlaylistTrack>>>,
    #[serde(rename = "syncedAt", default, with = "rfc3339_or_zero")]
    synced_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    revision: String,
}

/// `time.Format(time.RFC3339)`: seconds precision, in the time's own zone (`Z` for UTC, else `+05:30`).
pub fn format_rfc3339(t: OffsetDateTime) -> String {
    let off = t.offset().whole_seconds();
    let zone = if off == 0 {
        "Z".to_owned()
    } else {
        format!(
            "{}{:02}:{:02}",
            if off < 0 { '-' } else { '+' },
            off.abs() / 3600,
            off.abs() % 3600 / 60
        )
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{zone}",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// `time.Parse(time.RFC3339, s)`; the zero time (and anything unparsable) is `None`.
pub(crate) fn parse_rfc3339(s: &str) -> Option<OffsetDateTime> {
    let t = OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()?;
    (format_rfc3339(t) != ZERO_TIME).then_some(t)
}

pub(crate) struct Inner {
    db: Option<Mutex<Connection>>,
    /// Serialises `save`.
    save_mu: Mutex<()>,
    /// Background saves in flight, so a test can wait for them before it removes its folder.
    bg: (Mutex<usize>, Condvar),
    key_path: PathBuf,
    enc_path: PathBuf,
    /// The encryption key, loaded once.
    key: Mutex<Option<Vec<u8>>>,
    /// The songs split into words for searching, with the database's change count they were read at.
    pub(crate) search: Mutex<Option<(i64, Arc<Vec<queries::SearchRow>>)>>,
}

/// `Store`: the library cache over in-memory SQLite with encrypted persistence. Cheap to clone.
#[derive(Clone)]
pub struct Store {
    pub(crate) inner: Arc<Inner>,
}

const SCHEMA: &str = "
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
    CREATE TABLE IF NOT EXISTS metadata (lid TEXT PRIMARY KEY, json TEXT NOT NULL);
";

impl Store {
    /// `New`: a store whose in-memory schema is created and whose encrypted cache, if there is one in `cache_dir`, is
    /// loaded. A store whose database cannot open still works as an always-empty one.
    pub fn new(cache_dir: &Path) -> Store {
        let key_path = cache_dir.join("library.key");
        let enc_path = cache_dir.join("library.enc");
        let db = Connection::open_in_memory()
            .map_err(|e| eprintln!("[library] open in-memory db: {e}"))
            .ok()
            .and_then(|c| match c.execute_batch(SCHEMA) {
                Ok(()) => Some(Mutex::new(c)),
                Err(e) => {
                    eprintln!("[library] init schema: {e} — library cache disabled");
                    None
                }
            });
        let store = Store {
            inner: Arc::new(Inner {
                search: Default::default(),
                db,
                save_mu: Mutex::new(()),
                bg: (Mutex::new(0), Condvar::new()),
                key_path,
                enc_path,
                key: Mutex::new(None),
            }),
        };
        store.inner.load();
        store
    }

    /// A store with no database, as the Go tests build one with `&Store{}`.
    pub fn without_database() -> Store {
        Store {
            inner: Arc::new(Inner {
                search: Default::default(),
                db: None,
                save_mu: Mutex::new(()),
                bg: (Mutex::new(0), Condvar::new()),
                key_path: PathBuf::new(),
                enc_path: PathBuf::new(),
                key: Mutex::new(None),
            }),
        }
    }

    /// `saveAsync`: persists the cache in the background.
    pub(crate) fn save_async(&self) {
        *self.inner.bg.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            inner.save();
            *inner.bg.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
            inner.bg.1.notify_all();
        });
    }

    /// Waits for the background saves in flight.
    pub fn wait_background(&self) {
        let mut n = self.inner.bg.0.lock().unwrap_or_else(|e| e.into_inner());
        while *n > 0 {
            n = self.inner.bg.1.wait(n).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// `save`, synchronously (tests).
    pub fn save(&self) {
        self.inner.save();
    }

    /// `encKey`: the key (tests).
    pub fn enc_key(&self) -> Result<Vec<u8>> {
        self.inner.enc_key()
    }

    pub fn encrypt(&self, plain: &[u8]) -> Result<Vec<u8>> {
        self.inner.encrypt(plain)
    }

    pub(crate) fn conn(&self) -> Option<MutexGuard<'_, Connection>> {
        self.inner
            .db
            .as_ref()
            .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(crate) fn has_db(&self) -> bool {
        self.inner.db.is_some()
    }
}

impl Inner {
    // ── encryption ──

    fn enc_key(&self) -> Result<Vec<u8>> {
        let mut cached = self.key.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(k) = cached.as_ref().filter(|k| k.len() == 32) {
            return Ok(k.clone());
        }
        let read = || -> std::io::Result<Vec<u8>> {
            let data = fs::read(&self.key_path)?;
            if data.len() != 32 {
                return Err(std::io::Error::other(format!(
                    "key file wrong length {} (expected 32) — delete {} to reset",
                    data.len(),
                    self.key_path.display()
                )));
            }
            Ok(data)
        };
        match read() {
            Ok(k) => {
                *cached = Some(k.clone());
                return Ok(k);
            }
            // Only a missing file means "no key yet". Any other failure (permissions, I/O) must not mint a new key: that
            // would overwrite the real one and orphan the cache.
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(anyhow!("read key: {e}")),
            Err(_) => {}
        }
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|e| anyhow!("generate key: {e}"))?;
        // Write the key to a temp file and hard-link it into place: the link fails if another process created the key
        // first (then use theirs), and a reader never sees a half-written key file.
        let dir = self.key_path.parent().unwrap_or(Path::new("."));
        let mut tmp = tempfile::Builder::new()
            .prefix(".library.key.")
            .tempfile_in(dir)
            .map_err(|e| anyhow!("write key: {e}"))?;
        tmp.write_all(&key)
            .and_then(|()| tmp.flush())
            .and_then(|()| tmp.as_file().sync_all()) // a crash must not leave a zero-length key behind the link
            .map_err(|e| anyhow!("write key: {e}"))?;
        match fs::hard_link(tmp.path(), &self.key_path) {
            Ok(()) => {
                *cached = Some(key.to_vec());
                Ok(key.to_vec())
            }
            Err(e) => match read() {
                Ok(k) => {
                    *cached = Some(k.clone());
                    Ok(k)
                }
                Err(_) => Err(anyhow!("write key: {e}")),
            },
        }
    }

    fn cipher(&self) -> Result<Aes256Gcm> {
        let key = self.enc_key()?;
        Aes256Gcm::new_from_slice(&key).map_err(|e| anyhow!("{e}"))
    }

    fn encrypt(&self, plain: &[u8]) -> Result<Vec<u8>> {
        let gcm = self.cipher()?;
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(|e| anyhow!("{e}"))?;
        let ct = gcm
            .encrypt(Nonce::from_slice(&nonce), Payload { msg: plain, aad: &[] })
            .map_err(|e| anyhow!("{e}"))?;
        let mut out = nonce.to_vec();
        out.extend(ct);
        Ok(out)
    }

    pub(crate) fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>> {
        let gcm = self.cipher()?;
        if data.len() < 12 {
            return Err(anyhow!("ciphertext too short"));
        }
        gcm.decrypt(
            Nonce::from_slice(&data[..12]),
            Payload {
                msg: &data[12..],
                aad: &[],
            },
        )
        .map_err(|_| anyhow!("cipher: message authentication failed"))
    }

    // ── persistence ──

    fn load(&self) {
        let Some(db) = &self.db else { return };
        let Ok(data) = fs::read(&self.enc_path) else {
            return; // no cache yet
        };
        let plain = match self.decrypt(&data) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("[library] load decrypt: {e}");
                return;
            }
        };
        let dc: DiskCache = match serde_json::from_slice(&plain) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("[library] load unmarshal: {e}");
                return;
            }
        };
        if dc.version > CACHE_FORMAT_VERSION {
            eprintln!(
                "[library] cache format v{} is newer than this build understands (v{CACHE_FORMAT_VERSION}) — ignoring it",
                dc.version
            );
            return;
        }
        let mut conn = db.lock().unwrap_or_else(|e| e.into_inner());
        let result = conn.transaction().and_then(|tx| {
            load_tx(&tx, &dc)?;
            tx.commit()
        });
        match result {
            Ok(()) => eprintln!(
                "[library] cache loaded: {} songs, {} playlists",
                dc.songs.as_ref().map_or(0, Vec::len),
                dc.playlists.as_ref().map_or(0, Vec::len)
            ),
            Err(e) => eprintln!("[library] load: {e}"),
        }
    }

    fn save(&self) {
        let Some(db) = &self.db else { return };
        let _g = self.save_mu.lock().unwrap_or_else(|e| e.into_inner());
        // Dump every table inside one read transaction so a concurrent ingest cannot delete and reinsert between the
        // queries and produce a split-brain file; the connection lock is held for its whole life.
        let mut conn = db.lock().unwrap_or_else(|e| e.into_inner());
        let tx = match conn.transaction() {
            Ok(t) => t,
            Err(e) => {
                eprintln!("[library] save begin read tx: {e}");
                return;
            }
        };
        let songs = queries::songs_in_tx(&tx);
        let albums = queries::albums_in_tx(&tx);
        let pls = queries::playlists_in_tx(&tx);
        let pl_tracks = queries::all_playlist_tracks_in_tx(&tx);
        let synced_at = queries::synced_at_in_tx(&tx);
        let metadata = queries::metadata_in_tx(&tx);
        let revision: String = tx
            .query_row("SELECT value FROM meta WHERE key='revision'", [], |r| r.get(0))
            .unwrap_or_default();

        // The query helpers answer nil for a failed read as well as for an empty table. Writing that over the good file
        // on disk would replace the library with a truncated one, so the dump is checked against the row counts of the
        // same transaction and a short one is not saved.
        let track_rows: usize = pl_tracks.as_ref().map_or(0, |m| m.values().map(Vec::len).sum());
        for (table, got) in [
            ("songs", songs.as_ref().map_or(0, Vec::len)),
            ("albums", albums.as_ref().map_or(0, Vec::len)),
            ("playlists", pls.as_ref().map_or(0, Vec::len)),
            ("playlist_tracks", track_rows),
        ] {
            let want: rusqlite::Result<i64> = tx.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0));
            match want {
                Ok(w) if w as usize == got => {}
                other => {
                    eprintln!("[library] save skipped: {table} dump has {got} rows, table has {other:?}");
                    return;
                }
            }
        }
        let _ = tx.commit(); // read-only: nothing to commit
        drop(conn);

        let plain = match gojson::marshal(&DiskCache {
            version: CACHE_FORMAT_VERSION,
            songs,
            albums,
            playlists: pls,
            pl_tracks,
            synced_at,
            metadata,
            revision,
        }) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("[library] save marshal: {e}");
                return;
            }
        };
        let enc = match self.encrypt(&plain) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("[library] save encrypt: {e}");
                return;
            }
        };
        // Write then rename, so a crash mid-save never leaves a truncated `library.enc`.
        let mut tmp = self.enc_path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        if let Err(e) = write_private(&tmp, &enc) {
            eprintln!("[library] save write: {e}");
            let _ = fs::remove_file(&tmp);
            return;
        }
        if let Err(e) = fs::rename(&tmp, &self.enc_path) {
            let _ = fs::remove_file(&tmp);
            eprintln!("[library] save rename: {e}");
        }
    }
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path)?;
    f.write_all(data)?;
    f.sync_all() // before the rename: a power cut must not leave a renamed file whose data never reached the disk
}

fn load_tx(tx: &rusqlite::Transaction<'_>, dc: &DiskCache) -> rusqlite::Result<()> {
    for sg in dc.songs.iter().flatten() {
        tx.execute(
            "INSERT OR REPLACE INTO songs(lid,cid,name,artist,album,album_id,ms,track_number,disc_number) VALUES(?,?,?,?,?,?,?,?,?)",
            rusqlite::params![
                sg.library_id,
                sg.catalog_id,
                sg.name,
                sg.artist,
                sg.album,
                sg.album_id,
                sg.duration_ms,
                sg.track_number,
                sg.disc_number
            ],
        )?;
    }
    for (lid, json) in dc.metadata.iter().flatten() {
        tx.execute(
            "INSERT OR REPLACE INTO metadata(lid,json) VALUES(?,?)",
            rusqlite::params![lid, json.to_string()],
        )?;
    }
    for al in dc.albums.iter().flatten() {
        tx.execute(
            "INSERT OR REPLACE INTO albums(lid,cid,name,artist,track_count) VALUES(?,?,?,?,?)",
            rusqlite::params![al.library_id, al.catalog_id, al.name, al.artist, al.track_count],
        )?;
    }
    for pl in dc.playlists.iter().flatten() {
        tx.execute(
            "INSERT OR REPLACE INTO playlists(lid,name,track_count) VALUES(?,?,?)",
            rusqlite::params![pl.library_id, pl.name, pl.track_count],
        )?;
    }
    for (pl_id, tracks) in dc.pl_tracks.iter().flatten() {
        for (i, t) in tracks.iter().enumerate() {
            tx.execute(
                "INSERT OR REPLACE INTO playlist_tracks(playlist_id,position,lid,cid) VALUES(?,?,?,?)",
                rusqlite::params![pl_id, i as i64, t.library_id, t.catalog_id],
            )?;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES('synced_at',?)",
        // A cache saved before the full metadata was kept counts as never synced, so the next start reads them.
        [dc.synced_at
            .filter(|_| dc.metadata.is_some() || dc.songs.iter().flatten().next().is_none())
            .map_or_else(|| ZERO_TIME.to_owned(), format_rfc3339)],
    )?;
    if !dc.revision.is_empty() {
        tx.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES('revision',?)",
            [&dc.revision],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
