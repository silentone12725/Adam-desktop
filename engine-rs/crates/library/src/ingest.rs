//! `ingest.go`: replacing the cache with the library data the renderer fetched.

use std::collections::BTreeMap;

use bad_apple_core::gojson::null_default;
use rusqlite::{Transaction, params};
use serde::Deserialize;

use crate::{Store, format_rfc3339};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AmPlayParams {
    #[serde(deserialize_with = "null_default")]
    pub id: String,
    #[serde(deserialize_with = "null_default")]
    pub kind: String,
    #[serde(rename = "isLibrary", deserialize_with = "null_default")]
    pub is_library: bool,
    #[serde(rename = "catalogId", deserialize_with = "null_default")]
    pub catalog_id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AmAttributes {
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(rename = "artistName", deserialize_with = "null_default")]
    pub artist_name: String,
    #[serde(rename = "albumName", deserialize_with = "null_default")]
    pub album_name: String,
    #[serde(rename = "durationInMillis", deserialize_with = "null_default")]
    pub duration_in_millis: i64,
    #[serde(rename = "trackCount", deserialize_with = "null_default")]
    pub track_count: i64,
    #[serde(rename = "trackNumber", deserialize_with = "null_default")]
    pub track_number: i64,
    #[serde(rename = "discNumber", deserialize_with = "null_default")]
    pub disc_number: i64,
    #[serde(rename = "playParams", deserialize_with = "null_default")]
    pub play_params: AmPlayParams,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct IdRef {
    #[serde(deserialize_with = "null_default")]
    pub id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct IdList {
    #[serde(deserialize_with = "null_default")]
    pub data: Vec<IdRef>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AmRelationships {
    #[serde(deserialize_with = "null_default")]
    pub albums: IdList,
    #[serde(deserialize_with = "null_default")]
    pub catalog: IdList,
}

/// An item of an Apple Music API response (`amItem`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, remote = "Self")]
pub struct AmItem {
    #[serde(deserialize_with = "null_default")]
    pub id: String,
    #[serde(rename = "type", deserialize_with = "null_default")]
    pub kind: String,
    #[serde(deserialize_with = "null_default")]
    pub attributes: AmAttributes,
    #[serde(deserialize_with = "null_default")]
    pub relationships: AmRelationships,
    /// The item exactly as Apple sent it, every attribute and relationship.
    #[serde(skip)]
    pub raw: serde_json::Value,
}

impl<'de> Deserialize<'de> for AmItem {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = serde_json::Value::deserialize(d)?;
        // The inherent `deserialize` that `remote = "Self"` derives.
        let mut item = AmItem::deserialize(&raw).map_err(serde::de::Error::custom)?;
        item.raw = raw;
        Ok(item)
    }
}

/// `IngestPayload`: what the renderer's library sync sends. The items match the Apple Music API response schema.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct IngestPayload {
    #[serde(deserialize_with = "null_default")]
    pub songs: Vec<AmItem>,
    #[serde(deserialize_with = "null_default")]
    pub albums: Vec<AmItem>,
    #[serde(deserialize_with = "null_default")]
    pub playlists: Vec<AmItem>,
    /// Playlist ID -> its items.
    #[serde(rename = "playlistTracks", deserialize_with = "null_default")]
    pub playlist_tracks: BTreeMap<String, Vec<AmItem>>,
    /// An opaque revision token for a delta sync.
    #[serde(deserialize_with = "null_default")]
    pub revision: String,
}

/// The catalog ID of an item: `catalogId`, else the play parameters' `id`, else (when `with_relationship`) the first
/// catalog relationship.
fn catalog_id(item: &AmItem, with_relationship: bool) -> String {
    let pp = &item.attributes.play_params;
    let mut cid = pp.catalog_id.clone();
    if cid.is_empty() {
        cid = pp.id.clone();
    }
    if with_relationship
        && cid.is_empty()
        && let Some(c) = item.relationships.catalog.data.first()
    {
        cid = c.id.clone();
    }
    cid
}

impl Store {
    /// `Ingest`: replaces the cache with the library data fetched by the renderer. MusicKit JS owns authentication; the
    /// engine stores and encrypts the result.
    pub fn ingest(&self, p: &IngestPayload) {
        if !self.has_db() {
            return;
        }
        // An empty payload over a library that has data is a failed sync (a request that errored part-way, a signed-out
        // page), not a library that was emptied: replacing the cache with it would wipe the songs and mark the cache
        // fresh for a day. A store that is itself empty still takes it, so a genuinely empty library does not retry for
        // ever.
        if p.songs.is_empty() && p.albums.is_empty() && p.playlists.is_empty() && p.playlist_tracks.is_empty() {
            let (songs, albums, playlists, _) = self.stats();
            if songs + albums + playlists > 0 {
                eprintln!(
                    "[library] ingest ignored: empty payload would replace {songs} songs, {albums} albums, {playlists} playlists"
                );
                return;
            }
        }
        let done = {
            let Some(mut conn) = self.conn() else { return };
            let tx = match conn.transaction() {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("[library] ingest begin tx: {e}");
                    return;
                }
            };
            match ingest_tx(&tx, p).and_then(|()| tx.commit()) {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("[library] ingest: {e}");
                    false
                }
            }
        };
        if done {
            eprintln!(
                "[library] ingested: {} songs, {} albums, {} playlists",
                p.songs.len(),
                p.albums.len(),
                p.playlists.len()
            );
            self.save_async();
        }
    }
}

fn ingest_tx(tx: &Transaction<'_>, p: &IngestPayload) -> rusqlite::Result<()> {
    // The lists are replaced whatever the payload holds, as Go does: a table kept for an empty list would leave the
    // previous account's playlists in the cache after a sign-in as someone else, or a deleted playlist for ever.
    for q in [
        "DELETE FROM songs",
        "DELETE FROM albums",
        "DELETE FROM playlists",
        "DELETE FROM metadata",
    ] {
        tx.execute(q, [])?;
    }
    for item in p
        .songs
        .iter()
        .chain(&p.albums)
        .chain(&p.playlists)
        .filter(|i| i.raw.is_object())
    {
        tx.execute(
            "INSERT OR REPLACE INTO metadata(lid,json) VALUES(?,?)",
            params![item.id, item.raw.to_string()],
        )?;
    }
    for item in &p.songs {
        let album_id = item.relationships.albums.data.first().map_or("", |a| a.id.as_str());
        tx.execute(
            "INSERT OR REPLACE INTO songs(lid,cid,name,artist,album,album_id,ms,track_number,disc_number) VALUES(?,?,?,?,?,?,?,?,?)",
            params![
                item.id,
                catalog_id(item, true),
                item.attributes.name,
                item.attributes.artist_name,
                item.attributes.album_name,
                album_id,
                item.attributes.duration_in_millis,
                item.attributes.track_number,
                item.attributes.disc_number
            ],
        )?;
    }
    for item in &p.albums {
        tx.execute(
            "INSERT OR REPLACE INTO albums(lid,cid,name,artist,track_count) VALUES(?,?,?,?,?)",
            params![
                item.id,
                catalog_id(item, true),
                item.attributes.name,
                item.attributes.artist_name,
                item.attributes.track_count
            ],
        )?;
    }
    for item in &p.playlists {
        tx.execute(
            "INSERT OR REPLACE INTO playlists(lid,name,track_count) VALUES(?,?,?)",
            params![item.id, item.attributes.name, item.attributes.track_count],
        )?;
    }
    // A playlist that is still listed but whose tracks the sync could not read keeps the ones it had; one that is no
    // longer listed loses them.
    tx.execute(
        "DELETE FROM playlist_tracks WHERE playlist_id NOT IN (SELECT lid FROM playlists)",
        [],
    )?;
    for (pl_id, items) in &p.playlist_tracks {
        tx.execute("DELETE FROM playlist_tracks WHERE playlist_id=?", [pl_id])?;
        for (i, item) in items.iter().enumerate() {
            tx.execute(
                "INSERT INTO playlist_tracks(playlist_id,position,lid,cid) VALUES(?,?,?,?)",
                params![pl_id, i as i64, item.id, catalog_id(item, false)],
            )?;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES('synced_at',?)",
        [format_rfc3339(bad_apple_localtime::now_local())],
    )?;
    if !p.revision.is_empty() {
        tx.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES('revision',?)",
            [&p.revision],
        )?;
    }
    Ok(())
}
