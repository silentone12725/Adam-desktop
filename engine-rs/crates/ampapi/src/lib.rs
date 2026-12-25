//! Port of `engine/utils/ampapi`: the Apple Music catalog client. The response types are generated from the Go
//! structs (`scripts/gostructs.go`), so they read and write JSON as `encoding/json` does with them.
//!
//! Differences from Go, none of which Apple's responses reach: field names match case-sensitively (Go also
//! accepts other letter cases), a lone UTF-16 surrogate or invalid UTF-8 in a JSON string is an error (Go
//! writes U+FFFD), and a duplicate key keeps the last value only through serde's rules.

pub mod pages;
mod status;
mod types;

use std::io::Read;
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use bad_apple_core::context::Context;
use bad_apple_core::gourl::{self, Values};
use bad_apple_http::{Client, HttpGet};
use serde::Deserialize;

pub use types::*;

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/91.0.4472.124 Safari/537.36";
const AMP: &str = "https://amp-api.music.apple.com";
const WEB: &str = "https://music.apple.com";
/// Bounds the web player page and script scanned for the developer token.
const MAX_TOKEN_PAGE_BYTES: u64 = 32 << 20;
/// Bounds "next"-link pagination so a looping or runaway API response cannot keep a request going forever.
pub const MAX_TRACK_PAGES: usize = 200;

/// Whether a "next" link is a path on the API itself: one leading slash, and nothing that turns the text appended to the
/// host into another host (`@evil.test/x`, `.evil.test`, `//evil.test`, a backslash).
fn is_api_path(next: &str) -> bool {
    next.starts_with('/') && !next.starts_with("//") && !next.contains(['@', '\\'])
}

/// Apple's HTTP status for a personalised feed, so callers can map it (401 token expired, 403 no subscription).
#[derive(Debug)]
pub struct StatusError {
    pub status: u16,
    pub body: Vec<u8>,
}

impl std::fmt::Display for StatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "apple music api: HTTP {}", self.status)
    }
}

impl std::error::Error for StatusError {}

/// One of the personalised "me" feeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecommendationKind {
    Recommendations,
    HeavyRotation,
    RecentlyPlayed,
}

impl RecommendationKind {
    /// The kind a request names (`recommendations`, `heavy-rotation`, `recently-played`).
    pub fn parse(s: &str) -> Option<RecommendationKind> {
        match s {
            "recommendations" => Some(Self::Recommendations),
            "heavy-rotation" => Some(Self::HeavyRotation),
            "recently-played" => Some(Self::RecentlyPlayed),
            _ => None,
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Recommendations => "/v1/me/recommendations",
            Self::HeavyRotation => "/v1/me/history/heavy-rotation",
            Self::RecentlyPlayed => "/v1/me/recent/played",
        }
    }
}

/// Tunes a personalised feed request; zero values are left out so Apple's defaults apply.
#[derive(Debug, Clone, Default)]
pub struct RecommendationsOptions {
    pub language: String,
    pub limit: i64,
    pub offset: i64,
    pub types: String,
}

/// The catalog client. `api_base` is where "next" links resolve, `amp_base_url` the personalised feeds' root;
/// both are fields so tests can point them elsewhere (Go: `apiBase`, `AMPBaseURL`).
pub struct Api {
    http: Arc<dyn HttpGet>,
    pub api_base: String,
    pub amp_base_url: String,
}

impl Default for Api {
    fn default() -> Api {
        Api::new(Arc::new(Client::new(std::time::Duration::from_secs(30))))
    }
}

/// A `null` body where Go decodes into a pointer it then holds: `GetAlbumResp` and `GetPlaylistResp` dereference
/// the nil result and panic, `GetSongRespContext` and `GetMusicVideoRespContext` return `nil, nil`. Here it is an
/// error for all four.
#[derive(Debug)]
pub struct NullResponse;

impl std::fmt::Display for NullResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "apple music api: null response")
    }
}

impl std::error::Error for NullResponse {}

fn decode<T: for<'de> Deserialize<'de> + Default>(body: Box<dyn Read + Send>) -> Result<T> {
    // json.Decoder reads one value and ignores what follows; `null` leaves the zero value.
    let mut de = serde_json::Deserializer::from_reader(body);
    Ok(Option::<T>::deserialize(&mut de)?.unwrap_or_default())
}

fn decode_nonnull<T: for<'de> Deserialize<'de>>(body: Box<dyn Read + Send>) -> Result<T> {
    let mut de = serde_json::Deserializer::from_reader(body);
    Option::<T>::deserialize(&mut de)?.ok_or_else(|| NullResponse.into())
}

fn read_limited(body: Box<dyn Read + Send>, limit: u64) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    body.take(limit).read_to_end(&mut v)?;
    Ok(v)
}

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

impl Api {
    pub fn new(http: Arc<dyn HttpGet>) -> Api {
        Api {
            http,
            api_base: AMP.to_string(),
            amp_base_url: AMP.to_string(),
        }
    }

    fn headers<'a>(auth: &'a str, mut extra: Vec<(&'a str, &'a str)>) -> Vec<(&'a str, &'a str)> {
        let mut h = vec![("Authorization", auth)];
        h.append(&mut extra);
        h.push(("User-Agent", USER_AGENT));
        h.push(("Origin", WEB));
        h
    }

    /// `GetToken`: the developer token Apple's web player embeds in its script.
    pub fn get_token(&self, ctx: &Context) -> Result<String> {
        let page = self.http.get(ctx, WEB, &[])?;
        let body = read_limited(page.body, MAX_TOKEN_PAGE_BYTES)?;
        let script = regex::bytes::Regex::new(r"(?-u)/assets/index~[^/]+\.js")?
            .find(&body)
            .map(|m| m.as_bytes().to_vec())
            .filter(|m| !m.is_empty())
            .ok_or_else(|| anyhow!("token: web player script not found on music.apple.com"))?;
        let url = format!("{WEB}{}", gourl::bytes_to_string(&script));
        let js = self.http.get(ctx, &url, &[])?;
        let body = read_limited(js.body, MAX_TOKEN_PAGE_BYTES)?;
        let token = regex::bytes::Regex::new(r"(?-u)eyJ[A-Za-z0-9\-_=]+\.[A-Za-z0-9\-_=]+\.[A-Za-z0-9\-_=]+")?
            .find(&body)
            .map(|m| String::from_utf8_lossy(m.as_bytes()).into_owned())
            .ok_or_else(|| anyhow!("token: no developer token found in the web player script"))?;
        Ok(token)
    }

    fn token_or_fetch(&self, ctx: &Context, token: &str) -> Result<String> {
        if token.is_empty() {
            self.get_token(ctx)
        } else {
            Ok(token.to_string())
        }
    }

    /// A GET whose 200 body is decoded as `T`; any other status is an error named by its status line.
    fn get_json<T: for<'de> Deserialize<'de> + Default>(
        &self,
        ctx: &Context,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<T> {
        let resp = self.http.get(ctx, url, headers)?;
        if resp.status != 200 {
            bail!("{}", status::line(resp.status));
        }
        decode(resp.body)
    }

    /// [`get_json`](Self::get_json) for the callers that hold the decoded pointer (see [`NullResponse`]).
    fn get_json_nonnull<T: for<'de> Deserialize<'de>>(
        &self,
        ctx: &Context,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<T> {
        let resp = self.http.get(ctx, url, headers)?;
        if resp.status != 200 {
            bail!("{}", status::line(resp.status));
        }
        decode_nonnull(resp.body)
    }

    fn catalog_url(storefront: &str, kind: &str, id: &str, q: &Values) -> String {
        format!(
            "{AMP}/v1/catalog/{}/{kind}/{}?{}",
            gourl::path_escape(storefront),
            gourl::path_escape(id),
            q.encode()
        )
    }

    /// `GetAlbumResp`: fetches the token when none is given, and follows the track pages (a failed page fails the
    /// album, since a half album would be exported as if complete).
    pub fn get_album(&self, storefront: &str, id: &str, language: &str, token: &str) -> Result<AlbumResp> {
        let ctx = Context::background();
        let token = self.token_or_fetch(&ctx, token)?;
        let mut q = Values::new();
        q.set("omit[resource]", "autos");
        q.set("include", "tracks,artists,record-labels");
        q.set("include[songs]", "artists");
        q.set("extend", "editorialVideo,extendedAssetUrls");
        q.set("l", language);
        let auth = bearer(&token);
        let mut obj: AlbumResp = self.get_json_nonnull(
            &ctx,
            &Self::catalog_url(storefront, "albums", id, &q),
            &Self::headers(&auth, vec![]),
        )?;
        let data = obj
            .data
            .as_mut()
            .filter(|d| !d.is_empty())
            .ok_or_else(|| anyhow!("album: empty response"))?;
        let next = data[0].relationships.tracks.next.clone();
        if !next.is_empty() {
            let more = self.fetch_track_pages(&ctx, &next, &token, "")?;
            append_tracks(&mut data[0].relationships.tracks.data, more);
        }
        Ok(obj)
    }

    /// `GetAlbumRespContext`: one page, no token lookup and no empty check.
    pub fn get_album_ctx(
        &self,
        ctx: &Context,
        storefront: &str,
        id: &str,
        language: &str,
        token: &str,
    ) -> Result<AlbumResp> {
        let mut q = Values::new();
        q.set("omit[resource]", "autos");
        q.set("include", "tracks,artists");
        q.set("include[songs]", "artists");
        q.set("l", language);
        let auth = bearer(token);
        self.get_json(
            ctx,
            &Self::catalog_url(storefront, "albums", id, &q),
            &Self::headers(&auth, vec![]),
        )
    }

    /// `GetSongRespContext`.
    pub fn get_song_ctx(
        &self,
        ctx: &Context,
        storefront: &str,
        id: &str,
        language: &str,
        token: &str,
    ) -> Result<SongResp> {
        let token = self.token_or_fetch(ctx, token)?;
        let mut q = Values::new();
        q.set("include", "albums,artists");
        q.set("extend", "extendedAssetUrls");
        q.set("l", language);
        let auth = bearer(&token);
        self.get_json_nonnull(
            ctx,
            &Self::catalog_url(storefront, "songs", id, &q),
            &Self::headers(&auth, vec![]),
        )
    }

    /// `GetMusicVideoRespContext`.
    pub fn get_music_video_ctx(
        &self,
        ctx: &Context,
        storefront: &str,
        id: &str,
        language: &str,
        token: &str,
    ) -> Result<MusicVideoResp> {
        let token = self.token_or_fetch(ctx, token)?;
        let mut q = Values::new();
        q.set("include", "albums,artists");
        q.set("l", language);
        let auth = bearer(&token);
        self.get_json_nonnull(
            ctx,
            &Self::catalog_url(storefront, "music-videos", id, &q),
            &Self::headers(&auth, vec![]),
        )
    }

    /// `GetPlaylistResp`: like the album, a failed track page fails the playlist.
    pub fn get_playlist(&self, storefront: &str, id: &str, language: &str, token: &str) -> Result<PlaylistResp> {
        let ctx = Context::background();
        let token = self.token_or_fetch(&ctx, token)?;
        let mut q = Values::new();
        q.set("omit[resource]", "autos");
        q.set("include", "tracks,artists,record-labels");
        q.set("include[songs]", "artists");
        q.set("extend", "editorialVideo,extendedAssetUrls");
        q.set("l", language);
        let auth = bearer(&token);
        let mut obj: PlaylistResp = self.get_json_nonnull(
            &ctx,
            &Self::catalog_url(storefront, "playlists", id, &q),
            &Self::headers(&auth, vec![]),
        )?;
        let data = obj
            .data
            .as_mut()
            .filter(|d| !d.is_empty())
            .ok_or_else(|| anyhow!("playlist: empty response"))?;
        let next = data[0].relationships.tracks.next.clone();
        if !next.is_empty() {
            let more = self.fetch_track_pages(&ctx, &next, &token, "")?;
            append_tracks(&mut data[0].relationships.tracks.data, more);
        }
        Ok(obj)
    }

    /// `GetPlaylistRespContext`: a failed later page keeps the tracks fetched so far (a partial playlist rather
    /// than none). `mut_token` is the listener's Media-User-Token, sent with every page when not empty.
    pub fn get_playlist_ctx(
        &self,
        ctx: &Context,
        storefront: &str,
        id: &str,
        language: &str,
        token: &str,
        mut_token: &str,
    ) -> Result<PlaylistResp> {
        let token = self.token_or_fetch(ctx, token)?;
        let mut q = Values::new();
        q.set("include", "tracks,artists");
        q.set("include[songs]", "artists");
        q.set("l", language);
        let auth = bearer(&token);
        let extra = if mut_token.is_empty() {
            vec![]
        } else {
            vec![("Media-User-Token", mut_token)]
        };
        let mut obj: PlaylistResp = self.get_json(
            ctx,
            &Self::catalog_url(storefront, "playlists", id, &q),
            &Self::headers(&auth, extra),
        )?;
        let data = obj
            .data
            .as_mut()
            .filter(|d| !d.is_empty())
            .ok_or_else(|| anyhow!("empty playlist response"))?;
        let next = data[0].relationships.tracks.next.clone();
        if !next.is_empty() {
            let (more, err) = self.fetch_track_pages_partial(ctx, &next, &token, mut_token);
            if let Some(err) = err {
                eprintln!("[ampapi] playlist {id}: pagination stopped: {err}");
            }
            append_tracks(&mut data[0].relationships.tracks.data, more);
        }
        Ok(obj)
    }

    /// `fetchTrackPages`, failing as a whole when a page fails.
    pub fn fetch_track_pages(
        &self,
        ctx: &Context,
        next: &str,
        token: &str,
        mut_token: &str,
    ) -> Result<Vec<TrackRespData>> {
        match self.fetch_track_pages_partial(ctx, next, token, mut_token) {
            (_, Some(e)) => Err(e),
            (out, None) => Ok(out),
        }
    }

    /// `fetchTrackPages` as Go returns it: the tracks of the pages that worked, and the error that stopped it.
    pub fn fetch_track_pages_partial(
        &self,
        ctx: &Context,
        next: &str,
        token: &str,
        mut_token: &str,
    ) -> (Vec<TrackRespData>, Option<anyhow::Error>) {
        let mut out: Vec<TrackRespData> = Vec::new();
        let mut next = next.to_string();
        let mut pages = 0usize;
        while !next.is_empty() {
            if pages >= MAX_TRACK_PAGES {
                return (out, Some(anyhow!("track pagination exceeded {MAX_TRACK_PAGES} pages")));
            }
            pages += 1;
            if !is_api_path(&next) {
                return (
                    out,
                    Some(anyhow!("refusing a next link that is not an API path: {next:?}")),
                );
            }
            let raw = format!("{}{}", self.api_base, next);
            let mut url = match gourl::parse(&raw) {
                Ok(u) => u,
                Err(e) => return (out, Some(anyhow!("parse {:?}: {}", raw, e))),
            };
            let mut q = gourl::parse_query(&url.raw_query());
            q.set("omit[resource]", "autos");
            q.set("include", "artists");
            q.set("extend", "editorialVideo,extendedAssetUrls");
            url.set_raw_query(&q.encode());
            let auth = bearer(token);
            let extra = if mut_token.is_empty() {
                vec![]
            } else {
                vec![("Media-User-Token", mut_token)]
            };
            let page: Result<TrackResp> = self.get_json(ctx, &url.string(), &Self::headers(&auth, extra));
            match page {
                Err(e) => return (out, Some(e)),
                Ok(page) => {
                    out.extend(page.data.unwrap_or_default());
                    next = page.next;
                }
            }
        }
        (out, None)
    }

    /// `GetLibraryPlaylistTracksContext`: a signed-in listener's library playlist (ids starting `p.`), 100 a page,
    /// every page followed, up to a limit, and a repeated link ends it.
    pub fn get_library_playlist_tracks(
        &self,
        ctx: &Context,
        id: &str,
        language: &str,
        token: &str,
        mut_token: &str,
    ) -> Result<LibraryPlaylistTrackResp> {
        if mut_token.is_empty() {
            bail!("library playlist requires MUT (user must be signed in)");
        }
        let token = self.token_or_fetch(ctx, token)?;
        let mut q = Values::new();
        q.set("include[library-songs]", "catalog");
        q.set("include[library-music-videos]", "catalog");
        q.set("l", language);
        q.set("limit", "100");
        let mut next = format!(
            "{AMP}/v1/me/library/playlists/{}/tracks?{}",
            gourl::path_escape(id),
            q.encode()
        );
        let auth = bearer(&token);
        let mut out = LibraryPlaylistTrackResp::default();
        let mut all: Vec<LibraryPlaylistTrackItem> = Vec::new();
        let mut pages = 0usize;
        let mut seen = std::collections::HashSet::new();
        while !next.is_empty() {
            // A looping or endless "next" must end. A server that never stops answering with a next link kept it requesting for ever.
            pages += 1;
            if pages > MAX_TRACK_PAGES || !seen.insert(next.clone()) {
                bail!("library playlist {id}: pagination does not end");
            }
            let resp = self
                .http
                .get(ctx, &next, &Self::headers(&auth, vec![("Media-User-Token", mut_token)]))?;
            let status = resp.status;
            let page: LibraryPlaylistTrackResp = decode(resp.body)?;
            if status != 200 {
                bail!("library playlist HTTP {status}");
            }
            all.extend(page.data.unwrap_or_default());
            // Both requests carry the user's tokens, so a link may only lead back to the API.
            next = if page.next.is_empty() {
                page.next
            } else if is_api_path(&page.next) {
                format!("{AMP}{}", page.next)
            } else if page.next.starts_with(&format!("{AMP}/")) && !page.next[AMP.len()..].contains(['@', '\\']) {
                page.next
            } else {
                bail!(
                    "library playlist {id}: refusing a next link that leaves the API: {:?}",
                    page.next
                );
            };
        }
        if all.is_empty() {
            bail!("library playlist {id}: no tracks");
        }
        out.data = Some(all);
        Ok(out)
    }

    /// A GET of an amp-api path with the given query, returned as Apple sent it. `user_token` is sent when it is not
    /// empty (the `/v1/me/...` paths need it; the public catalog paths do not).
    pub fn get_raw(
        &self,
        ctx: &Context,
        path: &str,
        query: &[(&str, &str)],
        token: &str,
        user_token: &str,
    ) -> Result<Vec<u8>> {
        let token = self.token_or_fetch(ctx, token)?;
        let mut q = Values::new();
        for (k, v) in query {
            q.add(k, v);
        }
        let mut url = format!("{}{}", self.amp_base_url, path);
        if !q.encode().is_empty() {
            url.push('?');
            url.push_str(&q.encode());
        }
        let auth = bearer(&token);
        let mut headers = vec![
            ("Authorization", auth.as_str()),
            ("User-Agent", USER_AGENT),
            ("Origin", WEB),
        ];
        if !user_token.is_empty() {
            headers.push(("Music-User-Token", user_token));
        }
        let resp = self.http.get(ctx, &url, &headers)?;
        let status = resp.status;
        let body = read_limited(resp.body, 8 << 20)?;
        if status != 200 {
            return Err(StatusError { status, body }.into());
        }
        Ok(body)
    }

    /// `GetRecommendations`: a personalised feed, returned as Apple sent it. Needs the listener's token.
    pub fn get_recommendations(
        &self,
        ctx: &Context,
        kind: RecommendationKind,
        token: &str,
        user_token: &str,
        opt: &RecommendationsOptions,
    ) -> Result<Vec<u8>> {
        let token = self.token_or_fetch(ctx, token)?;
        if user_token.is_empty() {
            bail!("a Music-User-Token is required for personalised feeds");
        }
        let mut q = Values::new();
        if !opt.language.is_empty() {
            q.set("l", &opt.language);
        }
        if opt.limit > 0 {
            q.set("limit", &opt.limit.to_string());
        }
        if opt.offset > 0 {
            q.set("offset", &opt.offset.to_string());
        }
        if !opt.types.is_empty() {
            q.set("types", &opt.types);
        }
        let mut url = format!("{}{}", self.amp_base_url, kind.path());
        if !q.encode().is_empty() {
            url.push('?');
            url.push_str(&q.encode());
        }
        let auth = bearer(&token);
        let resp = self.http.get(
            ctx,
            &url,
            &[
                ("Authorization", &auth),
                ("Music-User-Token", user_token),
                ("User-Agent", USER_AGENT),
                ("Origin", WEB),
            ],
        )?;
        let status = resp.status;
        let body = read_limited(resp.body, 8 << 20)?;
        if status != 200 {
            return Err(StatusError { status, body }.into());
        }
        Ok(body)
    }
}

fn append_tracks<T>(dst: &mut Option<Vec<T>>, more: Vec<T>) {
    // Go's append on a nil slice with nothing to add stays nil.
    if more.is_empty() {
        return;
    }
    dst.get_or_insert_with(Vec::new).extend(more);
}

#[cfg(test)]
mod tests;
