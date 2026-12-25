//! The local library cache: the user's songs, albums and playlists, read from Apple's library routes and handed to the engine's
//! encrypted store (`bad-apple-library`), which keeps them on disk for instant queue-building. Runs in the background after sign-in
//! when "Local library cache" is on, and again from Settings → Sync now.

use anyhow::Result;
use serde_json::{Value, json};

/// Pages fetched per list at most (100 items each), so a runaway `next` chain ends.
const MAX_PAGES: usize = 2000;

/// Every item of a library list, following Apple's `next` links.
fn all(first: &str, get: &dyn Fn(&str) -> Result<Value>) -> Result<Vec<Value>> {
    let mut out = vec![];
    let mut next = Some(first.to_owned());
    for _ in 0..MAX_PAGES {
        let Some(path) = next.take() else { break };
        let page = get(&path)?;
        if let Some(items) = page["data"].as_array() {
            out.extend(items.iter().cloned());
        }
        next = page["next"].as_str().filter(|n| n.starts_with("/v1/")).map(str::to_owned);
    }
    // A list cut short must not replace the cached one.
    anyhow::ensure!(next.is_none(), "the library list does not end: {first}");
    Ok(out)
}

/// The payload the engine's ingest route takes, from the three lists.
pub fn payload(songs: Vec<Value>, albums: Vec<Value>, playlists: Vec<Value>) -> Value {
    json!({ "songs": songs, "albums": albums, "playlists": playlists })
}

/// Each playlist's songs in order, as the Electron app hands them over. An empty one (Apple answers "not found") is
/// handed over empty; one that cannot be read is left out, and the engine keeps what it had.
fn playlist_tracks(playlists: &[Value], get: &dyn Fn(&str) -> Result<Value>) -> serde_json::Map<String, Value> {
    playlists
        .iter()
        .filter_map(|p| p["id"].as_str())
        .filter(|id| id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')))
        .filter_map(|id| {
            let tracks = match all(&format!("/v1/me/library/playlists/{id}/tracks?limit=100"), get) {
                Ok(t) => t,
                Err(e) if e.to_string() == crate::load::NOT_FOUND => Vec::new(),
                Err(_) => return None,
            };
            Some((id.to_owned(), Value::Array(tracks)))
        })
        .collect()
}

/// The library's revision token; empty when Apple names none.
fn revision(get: &dyn Fn(&str) -> Result<Value>) -> String {
    let Ok(v) = get("/v1/me/library") else { return String::new() };
    [&v["data"][0]["attributes"]["revision"], &v["revision"], &v["data"][0]["id"]]
        .iter()
        .find_map(|r| r.as_str())
        .unwrap_or_default()
        .to_owned()
}

/// Reads the whole library and gives it to the engine. Returns the counts.
pub fn sync_with(get: &dyn Fn(&str) -> Result<Value>) -> Result<(usize, usize, usize)> {
    let songs = all("/v1/me/library/songs?limit=100&include=albums,catalog", get)?;
    let albums = all("/v1/me/library/albums?limit=100&include=catalog", get)?;
    let playlists = all("/v1/me/library/playlists?limit=100", get)?;
    let counts = (songs.len(), albums.len(), playlists.len());
    // An empty answer must not replace a cached library (the engine refuses it too).
    anyhow::ensure!(counts.0 + counts.1 + counts.2 > 0, "Apple returned an empty library");
    let (dev, user) = crate::load::tokens().ok_or_else(|| anyhow::anyhow!("not signed in"))?;
    let tracks = playlist_tracks(&playlists, get);
    let mut body = payload(songs, albums, playlists);
    body["playlistTracks"] = Value::Object(tracks);
    body["revision"] = Value::String(revision(get));
    crate::engine::library_ingest(&dev, &user, &body)?;
    Ok(counts)
}

pub fn sync() -> Result<(usize, usize, usize)> {
    sync_with(&crate::load::amp_get)
}

/// Whether a launch should sync now: the switch is on, and the engine asks for it or the last one is old.
pub fn due(status: Option<&crate::engine::LibraryStatus>) -> bool {
    status.is_none_or(|s| s.needs_sync || s.songs + s.albums + s.playlists == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn playlists_are_handed_over_with_their_songs_and_the_revision() {
        let get = |p: &str| -> Result<Value> {
            Ok(match p {
                "/v1/me/library/playlists/p.1/tracks?limit=100" => json!({ "data": [{"id": "i.1"}] }),
                "/v1/me/library" => json!({ "data": [{ "attributes": { "revision": "r7" } }] }),
                _ => anyhow::bail!("not found"),
            })
        };
        let lists = [json!({"id": "p.1"}), json!({"id": "p.empty"}), json!({"id": "../x"})];
        let tracks = playlist_tracks(&lists, &get);
        assert_eq!(tracks.keys().collect::<Vec<_>>(), ["p.1"]);
        assert_eq!(revision(&get), "r7");
    }

    #[test]
    fn every_page_is_read_by_following_next() {
        let seen = RefCell::new(vec![]);
        let get = |p: &str| -> Result<Value> {
            seen.borrow_mut().push(p.to_owned());
            Ok(match p {
                "/v1/a?limit=100" => json!({ "data": [{"id": 1}, {"id": 2}], "next": "/v1/a?offset=100" }),
                "/v1/a?offset=100" => json!({ "data": [{"id": 3}] }),
                _ => json!({}),
            })
        };
        let items = all("/v1/a?limit=100", &get).unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(seen.borrow().len(), 2);
    }

    #[test]
    fn a_next_link_off_apples_api_is_not_followed() {
        let get = |p: &str| -> Result<Value> {
            assert_eq!(p, "/v1/a");
            Ok(json!({ "data": [{"id": 1}], "next": "https://evil.example/x" }))
        };
        assert_eq!(all("/v1/a", &get).unwrap().len(), 1);
    }

    #[test]
    fn a_failed_page_fails_the_sync() {
        let get = |_: &str| -> Result<Value> { anyhow::bail!("offline") };
        assert!(sync_with(&get).is_err());
    }

    #[test]
    fn an_empty_library_is_not_handed_over() {
        let get = |_: &str| -> Result<Value> { Ok(json!({ "data": [] })) };
        assert!(sync_with(&get).unwrap_err().to_string().contains("empty"));
    }

    #[test]
    fn a_launch_syncs_when_the_engine_asks_or_the_store_is_empty() {
        let s = |songs, needs| crate::engine::LibraryStatus { songs, albums: 0, playlists: 0, synced_at: String::new(), needs_sync: needs };
        assert!(due(None));
        assert!(due(Some(&s(10, true))));
        assert!(due(Some(&s(0, false))));
        assert!(!due(Some(&s(10, false))));
    }

    #[test]
    fn a_list_that_never_ends_is_an_error_and_not_a_short_list() {
        let got = all("/v1/me/library/songs", &|_| {
            Ok(serde_json::json!({"data": [{}], "next": "/v1/me/library/songs?offset=100"}))
        });
        assert!(got.is_err());
    }
}
