//! `fetch.go`: one playlist's tracks straight from the Apple Music API.
//!
//! The redirect policy is `bad-apple-http`'s: no downgrade, at most ten hops, and the user's tokens (including this fetch's own
//! `Music-User-Token`) stay with the host they were meant for.

use std::collections::HashSet;
use std::io::Read;
use std::sync::RwLock;

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_core::gojson::null_default;
use bad_apple_http::{Client, HttpGet};
use serde::Deserialize;

use crate::PlaylistTrack;
use crate::ingest::AmItem;

const PAGE_LIMIT: usize = 100;

/// Bounds the pagination: 100 tracks a page covers far more than any real playlist.
pub(crate) const MAX_PLAYLIST_PAGES: usize = 1000;

static API_BASE: RwLock<String> = RwLock::new(String::new());

fn api_base() -> String {
    let b = API_BASE.read().unwrap_or_else(|e| e.into_inner()).clone();
    if b.is_empty() {
        "https://amp-api.music.apple.com".to_owned()
    } else {
        b
    }
}

/// Points the fetch at another server (tests). An empty string restores Apple's.
pub fn set_api_base(base: &str) {
    *API_BASE.write().unwrap_or_else(|e| e.into_inner()) = base.to_owned();
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AmResponse {
    #[serde(deserialize_with = "null_default")]
    data: Vec<AmItem>,
    #[serde(deserialize_with = "null_default")]
    next: String,
}

/// `FetchPlaylistTracksOnce`: one playlist's track list, fetched without a full sync. The live fallback for a
/// cross-playlist click that arrives before the cache is filled.
pub fn fetch_playlist_tracks_once(
    ctx: &Context,
    token: &str,
    mut_: &str,
    playlist_id: &str,
) -> Result<Vec<PlaylistTrack>> {
    fetch_playlist_tracks(ctx, &Client::streaming(), &api_base(), token, mut_, playlist_id)
}

fn status_text(code: u16) -> &'static str {
    match code {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

/// Whether a `Content-Type` is one the client decodes as JSON (`application/json`, `text/json`, `+json`).
fn is_json_type(ct: &str) -> bool {
    let t = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    t == "application/json" || t == "text/json" || t.ends_with("+json") || t.starts_with("application/json-")
}

/// `fetchPlaylistTracks`: follows the `next` links until there are none, with a guard against a server that repeats a
/// cursor or never ends.
pub fn fetch_playlist_tracks(
    ctx: &Context,
    client: &dyn HttpGet,
    base: &str,
    token: &str,
    mut_: &str,
    playlist_id: &str,
) -> Result<Vec<PlaylistTrack>> {
    let mut all = Vec::new();
    let mut path = format!("/v1/me/library/playlists/{playlist_id}/tracks");
    let mut with_limit = true; // the first request carries `limit`; the `next` links bring their own query
    let mut seen = HashSet::new();
    let bearer = format!("Bearer {token}");
    let mut pages = 0;
    while !path.is_empty() {
        // A server that repeats a cursor, or never ends, must not spin for ever.
        if !seen.insert(path.clone()) || pages >= MAX_PLAYLIST_PAGES {
            return Err(anyhow!("playlist pagination did not terminate (page {pages})"));
        }
        let url = if with_limit {
            let sep = if path.contains('?') { '&' } else { '?' };
            format!("{base}{path}{sep}limit={PAGE_LIMIT}")
        } else {
            format!("{base}{path}")
        };
        let (mut resp, headers) =
            client.get_with_headers(ctx, &url, &[("Authorization", &bearer), ("Music-User-Token", mut_)])?;
        if resp.status >= 400 {
            return Err(anyhow!("API {path}: {} {}", resp.status, status_text(resp.status)));
        }
        let ct = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map_or("", |(_, v)| v.as_str());
        let mut body = Vec::new();
        resp.body.read_to_end(&mut body)?;
        let parsed: AmResponse = if is_json_type(ct) {
            serde_json::from_slice(&body).map_err(|e| anyhow!("{e}"))?
        } else {
            AmResponse::default()
        };
        for item in &parsed.data {
            let mut cid = item.attributes.play_params.catalog_id.clone();
            if cid.is_empty() {
                cid = item.attributes.play_params.id.clone();
            }
            all.push(PlaylistTrack {
                library_id: item.id.clone(),
                catalog_id: cid,
            });
        }
        // Apple's next URL omits the limit parameter on page 2 and later; put it back.
        if !parsed.next.is_empty() && !parsed.next.contains("limit=") {
            path = format!("{}&limit={PAGE_LIMIT}", parsed.next);
        } else {
            path = parsed.next;
        }
        // It is joined to the API's address: anything but a path ("@host/…") could send the tokens somewhere else.
        if !path.is_empty() && !path.starts_with('/') {
            return Err(anyhow!("API: the next page is not a path"));
        }
        with_limit = false;
        pages += 1;
    }
    Ok(all)
}
