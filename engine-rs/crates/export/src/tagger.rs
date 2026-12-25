//! `tagger.go`: the metadata the exporter embeds in an `.m4a` and the artwork download behind it.

use std::io::Read;
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use bad_apple_core::context::Context;
use bad_apple_http::{Client, HttpGet};

use crate::mp4tag::{ADVISORY_CLEAN, ADVISORY_EXPLICIT, ImageType, Mp4, Picture, Tags};

/// The metadata needed for tagging, filled from the catalog before the download begins.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackMeta {
    pub title: String,
    pub artist_name: String,
    pub album_artist: String,
    pub album_name: String,
    pub track_number: i64,
    pub track_total: i64,
    pub disc_number: i64,
    pub disc_total: i64,
    /// "YYYY-MM-DD".
    pub release_date: String,
    pub genre: String,
    pub composer: String,
    pub copyright: String,
    pub record_label: String,
    pub isrc: String,
    pub upc: String,
    /// "explicit", "clean" or "".
    pub content_rating: String,
    pub duration_ms: i64,
    /// A template URL from Apple's CDN.
    pub artwork_url: String,
    pub has_lyrics: bool,
}

/// The tag-related fields of the export options.
#[derive(Clone, Default)]
pub struct TagOptions {
    pub embed_artwork: bool,
    pub artwork_size: i64,
    /// Pre-fetched LRC text; empty means do not embed.
    pub lyrics: String,
    /// Bounds the artwork download (cancelling an export stops it); `None` is a context that never ends.
    pub ctx: Option<Context>,
}

/// `TagFile`: embeds the metadata into the fMP4 at `path`, which must already be on disk in its final place.
pub fn tag_file(path: &str, meta: &TrackMeta, opts: &TagOptions) -> Result<()> {
    tag_file_with(&artwork_client(), path, meta, opts)
}

pub(crate) fn tag_file_with(http: &dyn HttpGet, path: &str, meta: &TrackMeta, opts: &TagOptions) -> Result<()> {
    let bytes = |s: &str| s.as_bytes().to_vec();
    let mut t = Tags {
        title: bytes(&meta.title),
        artist: bytes(&meta.artist_name),
        album: bytes(&meta.album_name),
        album_artist: bytes(&meta.album_artist),
        track_number: meta.track_number as i16,
        track_total: meta.track_total as i16,
        disc_number: meta.disc_number as i16,
        disc_total: meta.disc_total as i16,
        composer: bytes(&meta.composer),
        date: bytes(&meta.release_date),
        copyright: bytes(&meta.copyright),
        publisher: bytes(&meta.record_label),
        lyrics: bytes(&opts.lyrics),
        ..Default::default()
    };
    for (k, v) in [
        ("ISRC", &meta.isrc),
        ("UPC", &meta.upc),
        ("LABEL", &meta.record_label),
        ("RELEASETIME", &meta.release_date),
        ("PERFORMER", &meta.artist_name),
    ] {
        t.custom.insert(k.to_owned(), bytes(v));
    }
    if !meta.genre.is_empty() {
        t.custom_genre = bytes(&meta.genre);
    }
    t.itunes_advisory = match meta.content_rating.as_str() {
        "explicit" => ADVISORY_EXPLICIT,
        "clean" => ADVISORY_CLEAN,
        _ => 0,
    };

    // Fetch and embed artwork. Not fatal: the file is tagged without it when the download fails.
    if opts.embed_artwork && !meta.artwork_url.is_empty() {
        let ctx = opts.ctx.clone().unwrap_or_else(Context::background);
        if let Ok(pic) = fetch_artwork_picture(http, &ctx, &meta.artwork_url, opts.artwork_size) {
            t.pictures = vec![pic];
        }
    }

    let mut f = Mp4::open(std::path::Path::new(path)).map_err(|e| anyhow!("mp4tag open {path}: {e}"))?;
    f.write(&t).map_err(|e| anyhow!("mp4tag write: {e}"))
}

/// `fetchArtworkPicture`: the artwork at `url_template` (with the size applied) as a picture ready to embed.
pub fn fetch_artwork_picture(http: &dyn HttpGet, ctx: &Context, url_template: &str, size: i64) -> Result<Picture> {
    let (data, ct) = download_artwork_bytes(http, ctx, url_template, size)?;
    let format = if ct.to_lowercase().starts_with("image/png") {
        ImageType::Png
    } else {
        ImageType::Jpeg
    };
    Ok(Picture { format, data })
}

/// `downloadArtworkBytes`: raw artwork bytes and their content type, retrying up to three times with growing waits for
/// transient CDN failures.
pub fn download_artwork_bytes(
    http: &dyn HttpGet,
    ctx: &Context,
    url_template: &str,
    size: i64,
) -> Result<(Vec<u8>, String)> {
    let size = if size <= 0 { 3000 } else { size };
    let u = artwork_url(url_template, size);
    let mut last: Option<anyhow::Error> = None;
    for attempt in 0..3u64 {
        if attempt > 0 {
            ctx.sleep(Duration::from_secs(attempt * 2))
                .map_err(|e| anyhow!("{e}"))?;
        }
        match fetch_artwork_url(http, ctx, &u) {
            Ok(r) => return Ok(r),
            Err(e) => last = Some(e),
        }
        if let Some(e) = ctx.err() {
            return Err(anyhow!("{e}"));
        }
    }
    Err(last.expect("three attempts were made"))
}

/// One artwork download is bounded; Apple's 3000 px JPEGs are far under it.
pub const MAX_ARTWORK_BYTES: usize = 16 << 20;

/// The client Go's `artworkHTTP` is: 45 s in all.
pub fn artwork_client() -> Client {
    static C: OnceLock<Client> = OnceLock::new();
    C.get_or_init(|| Client::new(Duration::from_secs(45))).clone()
}

/// One kept cover: its address, its bytes and the headers it came with.
type Cover = (String, std::sync::Arc<Vec<u8>>, Vec<(String, String)>);

/// The last few covers fetched: the songs of an album ask for the same one, and a FLAC export asks twice.
pub(crate) struct KeptArtwork<C> {
    inner: C,
    kept: std::sync::Mutex<Vec<Cover>>,
}

impl<C: HttpGet> KeptArtwork<C> {
    pub(crate) fn new(inner: C) -> Self {
        KeptArtwork {
            inner,
            kept: Default::default(),
        }
    }
}

impl<C: HttpGet> HttpGet for KeptArtwork<C> {
    fn get(&self, ctx: &Context, url: &str, headers: &[(&str, &str)]) -> Result<bad_apple_http::HttpResponse> {
        Ok(self.get_with_headers(ctx, url, headers)?.0)
    }

    fn get_with_headers(
        &self,
        ctx: &Context,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<(bad_apple_http::HttpResponse, Vec<(String, String)>)> {
        let answer = |data: &std::sync::Arc<Vec<u8>>| {
            let body = Box::new(std::io::Cursor::new(data.as_ref().clone()));
            bad_apple_http::HttpResponse { status: 200, body }
        };
        let kept = || self.kept.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, data, head)) = kept().iter().find(|k| k.0 == url) {
            return Ok((answer(data), head.clone()));
        }
        let (resp, head) = self.inner.get_with_headers(ctx, url, headers)?;
        if resp.status != 200 {
            return Ok((resp, head));
        }
        let mut data = Vec::new();
        resp.body.take(MAX_ARTWORK_BYTES as u64 + 1).read_to_end(&mut data)?;
        let data = std::sync::Arc::new(data);
        if data.len() <= MAX_ARTWORK_BYTES {
            let mut kept = kept();
            if kept.len() >= 4 {
                kept.remove(0);
            }
            kept.push((url.to_owned(), data.clone(), head.clone()));
        }
        Ok((answer(&data), head))
    }
}

/// `fetchArtworkURL`.
pub fn fetch_artwork_url(http: &dyn HttpGet, ctx: &Context, u: &str) -> Result<(Vec<u8>, String)> {
    let (ctx, _stop) = ctx.with_timeout(Duration::from_secs(30));
    let (resp, headers) = http.get_with_headers(&ctx, u, &[])?;
    if resp.status != 200 {
        bail!("artwork HTTP {}", resp.status);
    }
    let mut data = Vec::new();
    resp.body.take(MAX_ARTWORK_BYTES as u64 + 1).read_to_end(&mut data)?;
    if data.len() > MAX_ARTWORK_BYTES {
        bail!("artwork larger than {MAX_ARTWORK_BYTES} bytes");
    }
    let ct = headers
        .iter()
        .find(|(k, _)| k == "content-type")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    Ok((data, ct))
}

/// `artworkURL`: an Apple CDN artwork template with `{w}` and `{h}` replaced by the pixel size.
pub fn artwork_url(tmpl: &str, size: i64) -> String {
    let size = if size <= 0 { 3000 } else { size }.to_string();
    tmpl.replace("{w}", &size).replace("{h}", &size)
}
