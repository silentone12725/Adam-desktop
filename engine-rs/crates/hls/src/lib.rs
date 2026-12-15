//! Parses HLS playlists into typed structs, a port of Go `engine/core/hls`. It performs no segment
//! downloading, no key acquisition and no decryption.
//!
//! Playlist decoding goes through [`m3u8`], a port of the `grafov/m3u8` decoder the Go engine uses, and URLs are
//! resolved with [`bad_apple_core::gourl`], a port of Go's `net/url`: the engine's behaviour on odd playlists is
//! whatever those two do, so the port reproduces them rather than the specifications.
//!
//! A playlist that is not valid UTF-8 is parsed like Go parses it, with each stray byte carried as U+10F700+byte
//! (see [`bad_apple_core::gourl::bytes_to_string`]) so it can sit in a Rust string and come out as the same bytes.

pub mod m3u8;

use std::collections::BTreeSet;
use std::io::Read;

use anyhow::{Result, anyhow, bail};
use bad_apple_core::context::Context;
use bad_apple_core::goparse::Scanner;
use bad_apple_core::gourl::{self, Url};
use bad_apple_core::safehttp::redact_url;
use bad_apple_core::vlog;

// ─── HTTP ───────────────────────────────────────────────────────────────────────────────────

pub use bad_apple_http::{Client, HttpGet, HttpResponse};

/// A playlist may be at most 1 MiB. Reading one byte past it tells a playlist that is too large from one that
/// ends there: cutting it off silently would parse as a shorter track instead of failing.
const MAX_PLAYLIST: usize = 1 << 20;

fn fetch_with_headers(http: &dyn HttpGet, ctx: &Context, raw_url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>> {
    let resp = http.get(ctx, raw_url, headers)?;
    if resp.status != 200 {
        bail!("HTTP {} from {}", resp.status, redact_url(raw_url));
    }
    let mut body = Vec::new();
    resp.body.take(MAX_PLAYLIST as u64 + 1).read_to_end(&mut body)?;
    if body.len() > MAX_PLAYLIST {
        bail!(
            "playlist at {} is larger than {} bytes",
            redact_url(raw_url),
            MAX_PLAYLIST
        );
    }
    Ok(body)
}

fn auth_headers<'a>(token: &'a str, mut_: &'a str) -> [(&'static str, String); 3] {
    [
        ("Authorization", format!("Bearer {token}")),
        ("x-apple-music-user-token", mut_.to_string()),
        ("Origin", "https://music.apple.com".to_string()),
    ]
}

fn text(body: &[u8]) -> String {
    gourl::bytes_to_string(body)
}

// ─── Master playlist ─────────────────────────────────────────────────────────

/// One quality level in an HLS master playlist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Variant {
    pub url: String,
    pub bandwidth: u32,
    pub average_bandwidth: u32,
    pub codecs: String,
    pub resolution: String,
    pub video_range: String,
    /// The HDCP-LEVEL attribute (`TYPE-0`, `TYPE-1`, `NONE`): the output protection the variant requires before
    /// it may be played. Empty when the playlist does not say.
    pub hdcp_level: String,
    /// The ALLOWED-CPC attribute: the key systems, and the security level of each, that may be used to play
    /// this variant. Empty when the playlist does not say. A key system missing from it is one the server will
    /// not grant this variant's key to.
    pub allowed_cpc: String,
    /// SAMPLE-RATE and BIT-DEPTH of the audio rendition named by the variant's AUDIO group (Apple states them
    /// for ALAC). 0 when the playlist does not say.
    pub sample_rate: i64,
    pub bit_depth: i64,
}

/// One audio or subtitle rendition in an HLS master playlist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Alternative {
    pub group_id: String,
    pub name: String,
    pub uri: String,
}

/// A parsed HLS master playlist.
#[derive(Debug, Clone, Default)]
pub struct Master {
    pub variants: Vec<Variant>,
    pub alternatives: Vec<Alternative>,
}

fn go_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

/// Go's `\d+` is ASCII digits only.
fn digit_run(b: &[u8], from: usize) -> usize {
    b[from..].iter().take_while(|c| c.is_ascii_digit()).count()
}

/// `_gr(\d+)_`: the first group that has digits and a closing underscore.
fn gr_rank(uri: &str) -> Option<&str> {
    let b = uri.as_bytes();
    let mut i = 0;
    while let Some(p) = uri[i..].find("_gr") {
        let start = i + p + 3;
        let n = digit_run(b, start);
        if n > 0 && b.get(start + n) == Some(&b'_') {
            return Some(&uri[start..start + n]);
        }
        i += p + 1;
    }
    None
}

/// `_?(\d+)x(\d+)`: the first digit run followed by `x` and more digits; returns the two numbers' text.
fn dimensions(s: &str) -> Option<(&str, &str)> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let n = digit_run(b, i);
            if b.get(i + n) == Some(&b'x') {
                let m = digit_run(b, i + n + 1);
                if m > 0 {
                    return Some((&s[i..i + n], &s[i + n + 1..i + n + 1 + m]));
                }
            }
            i += n;
        } else {
            i += 1;
        }
    }
    None
}

/// `strconv.Atoi` where an error is ignored: syntax errors give 0, an overflow gives the maximum.
fn atoi_or_max(s: &str) -> i64 {
    match bad_apple_core::goparse::atoi(s) {
        Ok(v) => v,
        Err(bad_apple_core::goparse::NumError::Range) => i64::MAX,
        Err(_) => 0,
    }
}

fn scan_height(s: &str) -> i64 {
    Scanner::new(s).int().unwrap_or(0)
}

impl Variant {
    /// The variant's pixel height from RESOLUTION, or from the dimensions in its URL; 0 when neither says.
    pub fn height(&self) -> i64 {
        if !self.resolution.is_empty() {
            let mut s = Scanner::new(&self.resolution);
            if let Ok(w) = s.int()
                && s.literal("x").is_ok()
                && let Ok(h) = s.int()
            {
                let _ = w;
                if h > 0 {
                    return h;
                }
            }
        }
        let Ok(u) = gourl::parse(&self.url) else {
            return 0;
        };
        match dimensions(&u.path()) {
            Some((_, h)) => scan_height(h),
            None => 0,
        }
    }

    fn is_h264(&self) -> bool {
        self.codecs.to_lowercase().contains("avc1")
    }
}

impl Master {
    /// The URL of the best audio alternative. It first tries the given group ID priorities (first match wins),
    /// using the highest `_grN_` rank within each group. If no priority matches it falls back to the first
    /// alternative, so playlists with non-standard GROUP-ID names still work.
    pub fn select_audio_variant(&self, priorities: &[&str]) -> Result<String> {
        struct Candidate<'a> {
            uri: &'a str,
            rank: i64,
            prio: usize,
        }
        let mut best: Option<Candidate> = None;
        let mut fallback = "";
        for alt in &self.alternatives {
            if fallback.is_empty() {
                fallback = &alt.uri;
            }
            // The last position wins for a repeated priority, as Go's map assignment does.
            let Some(i) = priorities.iter().rposition(|p| *p == alt.group_id) else {
                continue;
            };
            let rank = gr_rank(&alt.uri).map_or(0, |d| d.parse::<i64>().unwrap_or(0));
            if best
                .as_ref()
                .is_none_or(|b| i < b.prio || (i == b.prio && rank > b.rank))
            {
                best = Some(Candidate {
                    uri: &alt.uri,
                    rank,
                    prio: i,
                });
            }
        }
        if let Some(b) = best {
            return Ok(b.uri.to_string());
        }
        if !fallback.is_empty() {
            return Ok(fallback.to_string());
        }
        bail!("no audio alternative matching priorities {priorities:?}")
    }

    /// Like a plain video selection but also returns the CODECS and RESOLUTION of the chosen variant:
    /// `(url, codecs, resolution)`.
    pub fn select_video_variant_with_codec(&self, max_height: i64) -> Result<(String, String, String)> {
        let mut sorted = self.variants.clone();
        // AVERAGE-BANDWIDTH is optional; without it every variant would tie at 0, so fall back to BANDWIDTH.
        let rate = |v: &Variant| {
            if v.average_bandwidth > 0 {
                v.average_bandwidth
            } else {
                v.bandwidth
            }
        };
        sorted.sort_by_key(|v| std::cmp::Reverse(rate(v)));
        let is_hevc = |v: &Variant| {
            let lc = v.codecs.to_lowercase();
            lc.contains("hvc1") || lc.contains("hev1")
        };
        // The highest H.264 height. When the caller asks for more, Apple's HEVC-only variants (4K at 3840x1920)
        // are the only option.
        let max_h264 = sorted
            .iter()
            .filter(|v| v.is_h264())
            .map(Variant::height)
            .max()
            .unwrap_or(0)
            .max(0);
        if max_height > max_h264 && max_h264 > 0 {
            for v in &sorted {
                if !is_hevc(v) {
                    continue;
                }
                let h = v.height();
                if h > max_h264 && h <= max_height {
                    return Ok((v.url.clone(), v.codecs.clone(), v.resolution.clone()));
                }
            }
        }
        // Prefer H.264: HEVC hardware decode is not universal on Linux. Two passes, H.264 first.
        for prefer_h264 in [true, false] {
            let mut any_parseable = false;
            for v in &sorted {
                if prefer_h264 && !v.is_h264() {
                    continue;
                }
                let h = v.height();
                if h > 0 {
                    any_parseable = true;
                    if h <= max_height {
                        return Ok((v.url.clone(), v.codecs.clone(), v.resolution.clone()));
                    }
                }
            }
            if !prefer_h264 && !any_parseable && !sorted.is_empty() {
                let v = &sorted[0];
                return Ok((v.url.clone(), v.codecs.clone(), v.resolution.clone()));
            }
        }
        bail!("no video variant at or below {max_height}p")
    }

    /// The URL of the highest-bandwidth variant whose codecs contain `codec`; the highest bandwidth overall when
    /// none does.
    pub fn select_by_codec(&self, codec: &str) -> String {
        let codec = codec.to_lowercase();
        let (mut best, mut fallback) = (&Variant::default(), &Variant::default());
        for v in &self.variants {
            if v.bandwidth > fallback.bandwidth {
                fallback = v;
            }
            if !codec.is_empty() && v.codecs.to_lowercase().contains(&codec) && v.bandwidth > best.bandwidth {
                best = v;
            }
        }
        if best.url.is_empty() {
            fallback.url.clone()
        } else {
            best.url.clone()
        }
    }

    /// The variant to try after the licence for `failed` was refused: the tallest variant below it, H.264
    /// preferred because every Linux and Windows build can decode it.
    pub fn video_fallback(&self, failed: &Variant) -> Option<Variant> {
        let limit = failed.height();
        if limit <= 0 {
            return None;
        }
        let better = |c: &Variant, b: &Variant| {
            if c.is_h264() != b.is_h264() {
                return c.is_h264();
            }
            if c.height() != b.height() {
                return c.height() > b.height();
            }
            c.bandwidth > b.bandwidth
        };
        let mut best: Option<&Variant> = None;
        for v in &self.variants {
            let h = v.height();
            if h <= 0 || h >= limit {
                continue;
            }
            if best.is_none_or(|b| better(v, b)) {
                best = Some(v);
            }
        }
        best.cloned()
    }

    /// The ALAC variant to play: the highest-bandwidth one, kept to renditions of at most 48 kHz unless `hi_res`
    /// is set (Apple's Hi-Res Lossless tier is the one above 48 kHz). When no ALAC rendition states a rate of
    /// 48 kHz or less, the highest-bandwidth ALAC variant. `None` when there is no ALAC variant.
    pub fn select_alac(&self, hi_res: bool) -> Option<Variant> {
        self.select_alac_max(hi_res, 0)
    }

    /// [`Master::select_alac`] with an upper bound on the sample rate (the `alac-max` setting): renditions that state a
    /// rate above `max_rate` are left out. A rendition that states no rate is never left out, because its rate is unknown.
    /// When every ALAC rendition is above the bound, the one with the lowest rate is returned, so a bound never means
    /// silence. `max_rate <= 0` means no bound.
    pub fn select_alac_max(&self, hi_res: bool, max_rate: i64) -> Option<Variant> {
        let (mut best, mut capped, mut lowest) = (Variant::default(), Variant::default(), Variant::default());
        for c in &self.variants {
            if !c.codecs.to_lowercase().contains("alac") {
                continue;
            }
            if c.sample_rate > 0
                && (lowest.url.is_empty()
                    || c.sample_rate < lowest.sample_rate
                    || (c.sample_rate == lowest.sample_rate && c.bandwidth > lowest.bandwidth))
            {
                lowest = c.clone();
            }
            if max_rate > 0 && c.sample_rate > max_rate {
                continue;
            }
            if best.url.is_empty() || c.bandwidth > best.bandwidth {
                best = c.clone();
            }
            if c.sample_rate > 0 && c.sample_rate <= 48000 && (capped.url.is_empty() || c.bandwidth > capped.bandwidth)
            {
                capped = c.clone();
            }
        }
        if best.url.is_empty() {
            return if lowest.url.is_empty() { None } else { Some(lowest) };
        }
        if !hi_res && !capped.url.is_empty() {
            return Some(capped);
        }
        Some(best)
    }

    /// Whether the playlist lists an ALAC rendition above 48 kHz (Apple's Hi-Res Lossless tier).
    pub fn has_hires_alac(&self) -> bool {
        self.variants
            .iter()
            .any(|c| c.codecs.to_lowercase().contains("alac") && c.sample_rate > 48000)
    }

    /// The variant with the given URL (as returned by [`Master::select_video_variant_with_codec`]).
    pub fn variant_for(&self, variant_url: &str) -> Option<&Variant> {
        self.variants.iter().find(|v| v.url == variant_url)
    }

    /// The unique, sorted video heights the quality menu may offer: those the video selection will deliver.
    ///
    /// H.264 heights are always included. HEVC-only heights above the highest H.264 height are also included,
    /// because the selection switches to HEVC when `max_height` exceeds that ceiling. HEVC heights at or below
    /// the ceiling are excluded: the selection would return a lower-resolution H.264 stream there and the menu
    /// would lie. Variants with no CODECS attribute are counted: they cannot be ruled out.
    pub fn video_heights(&self) -> Vec<i64> {
        let height_of = |v: &Variant| -> i64 {
            let mut h = 0;
            if !v.resolution.is_empty()
                && let Some((_, rest)) = v.resolution.split_once('x')
            {
                h = Scanner::new(rest).int().unwrap_or(0);
            }
            if h == 0
                && let Some((_, hs)) = dimensions(&v.url)
            {
                h = scan_height(hs);
            }
            h
        };
        let mut seen = BTreeSet::new();
        let mut max_h264 = 0;
        for v in &self.variants {
            let lc = v.codecs.to_lowercase();
            if !v.codecs.is_empty() && !lc.contains("avc1") {
                continue;
            }
            let h = height_of(v);
            if h > 0 {
                seen.insert(h);
                max_h264 = max_h264.max(h);
            }
        }
        for v in &self.variants {
            let lc = v.codecs.to_lowercase();
            if !lc.contains("hvc1") && !lc.contains("hev1") {
                continue;
            }
            let h = height_of(v);
            if h > max_h264 {
                seen.insert(h);
            }
        }
        seen.into_iter().collect()
    }
}

/// `ALLOWED-CPC="..."` of each `EXT-X-STREAM-INF` line, by the variant URI that follows it. The m3u8 library
/// does not expose that attribute, so the lines are read directly.
fn allowed_cpc_by_uri(master: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    let mut pending = String::new();
    for raw in master.split('\n') {
        let line = go_trim(raw);
        if line.starts_with("#EXT-X-STREAM-INF:") {
            pending.clear();
            if let Some(i) = line.find("ALLOWED-CPC=\"") {
                let rest = &line[i + 13..];
                if let Some(q) = rest.find('"') {
                    pending = rest[..q].to_string();
                }
            }
        } else if line.is_empty() || line.starts_with('#') {
        } else {
            if !pending.is_empty() {
                out.insert(line.to_string(), pending.clone());
            }
            pending.clear();
        }
    }
    out
}

/// `[,:]<key>=(\d+)` anywhere in the line.
fn attr_number(line: &str, key: &str) -> Option<i64> {
    let pat = format!("{key}=");
    let b = line.as_bytes();
    let mut from = 0;
    while let Some(p) = line[from..].find(&pat) {
        let at = from + p;
        if at > 0 && (b[at - 1] == b',' || b[at - 1] == b':') {
            let n = digit_run(b, at + pat.len());
            if n > 0 {
                return Some(atoi_or_max(&line[at + pat.len()..at + pat.len() + n]));
            }
        }
        from = at + 1;
    }
    None
}

/// The `{sample rate, bit depth}` each audio GROUP-ID's `EXT-X-MEDIA` line states.
fn audio_format_by_group(master: &str) -> std::collections::HashMap<String, (i64, i64)> {
    let mut out = std::collections::HashMap::new();
    for raw in master.split('\n') {
        let line = go_trim(raw);
        if !line.starts_with("#EXT-X-MEDIA:") || !line.contains("TYPE=AUDIO") {
            continue;
        }
        let Some(i) = line.find("GROUP-ID=\"") else {
            continue;
        };
        let rest = &line[i + 10..];
        let Some(q) = rest.find('"') else {
            continue;
        };
        let f = (
            attr_number(line, "SAMPLE-RATE").unwrap_or(0),
            attr_number(line, "BIT-DEPTH").unwrap_or(0),
        );
        if f != (0, 0) {
            out.insert(rest[..q].to_string(), f);
        }
    }
    out
}

/// Shortens an ALLOWED-CPC value for a log line: the key systems by name with their levels, for example
/// `fairplay:Main/AppleMain playready:SL3000`.
pub fn cpc_summary(cpc: &str) -> String {
    if cpc.is_empty() {
        return "unspecified".to_string();
    }
    cpc.replace("com.apple.streamingkeydelivery", "fairplay")
        .replace("com.microsoft.playready", "playready")
        .replace("urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed", "widevine")
        .replace(',', " ")
}

fn resolve(base: &Url, reference: &str) -> Option<String> {
    base.parse(reference).ok().map(|u| u.string())
}

/// Parses a master playlist. A media playlist comes back as a one-variant master.
pub fn parse_master(raw_url: &str, body: &[u8]) -> Result<Master> {
    let base = gourl::parse(raw_url).map_err(|e| anyhow!("parse {raw_url:?}: {e}"))?;
    let body = text(body);
    let body = body.as_str();
    let pl = m3u8::decode(body).map_err(|e| anyhow!("m3u8 decode: {e}"))?;
    let pl = match pl {
        m3u8::Playlist::Media(_) => {
            return Ok(Master {
                variants: vec![Variant {
                    url: raw_url.to_string(),
                    ..Variant::default()
                }],
                alternatives: Vec::new(),
            });
        }
        m3u8::Playlist::Master(p) => p,
    };
    let cpc = allowed_cpc_by_uri(body);
    let formats = audio_format_by_group(body);
    let mut m = Master::default();
    for v in &pl.variants {
        let Some(url) = resolve(&base, &v.uri) else {
            continue;
        };
        let (rate, depth) = formats.get(&v.audio).copied().unwrap_or((0, 0));
        m.variants.push(Variant {
            url,
            bandwidth: v.bandwidth,
            average_bandwidth: v.average_bandwidth,
            codecs: v.codecs.clone(),
            resolution: v.resolution.clone(),
            video_range: v.video_range.clone(),
            hdcp_level: v.hdcp_level.clone(),
            allowed_cpc: cpc.get(&v.uri).cloned().unwrap_or_default(),
            sample_rate: rate,
            bit_depth: depth,
        });
        for alt in &v.alternatives {
            if alt.uri.is_empty() {
                continue;
            }
            let Some(uri) = resolve(&base, &alt.uri) else {
                continue;
            };
            m.alternatives.push(Alternative {
                group_id: alt.group_id.clone(),
                name: alt.name.clone(),
                uri,
            });
        }
    }
    Ok(m)
}

/// Fetches and parses a master playlist.
pub fn open_master(http: &dyn HttpGet, ctx: &Context, raw_url: &str) -> Result<Master> {
    let body = fetch_with_headers(http, ctx, raw_url, &[])?;
    parse_master(raw_url, &body)
}

/// Like [`open_master`] with Apple Music auth headers, for playlists at `play.itunes.apple.com`.
pub fn open_master_auth(http: &dyn HttpGet, ctx: &Context, raw_url: &str, token: &str, mut_: &str) -> Result<Master> {
    let h = auth_headers(token, mut_);
    let headers: Vec<(&str, &str)> = h.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let body = fetch_with_headers(http, ctx, raw_url, &headers)?;
    parse_master(raw_url, &body)
}

// ─── Media playlist ──────────────────────────────────────────────────────────

/// The EXT-X-KEY attributes needed to acquire a decryption key. The key material itself lives only in the
/// FairPlay layer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EncryptionInfo {
    /// The Apple licence endpoint prefix (before the comma in the EXT-X-KEY URI).
    pub uri_prefix: String,
    /// The base64 key ID (after the comma).
    pub kid_base64: String,
    /// METHOD and KEYFORMAT, kept for diagnostics: they show which key system the playlist declares.
    pub method: String,
    pub key_format: String,
    /// The number of distinct key URIs the playlist uses; more than one means the key changes between segments,
    /// which a single licence request does not cover.
    pub key_count: usize,
}

/// A parsed HLS media playlist.
#[derive(Debug, Clone, Default)]
pub struct Media {
    /// The CMAF initialisation segment (EXT-X-MAP URI).
    pub init_url: String,
    /// Media segments in presentation order.
    pub segment_urls: Vec<String>,
    /// The duration of each segment in seconds (parallel to `segment_urls`).
    pub segment_durations: Vec<f64>,
    /// `None` for unencrypted tracks.
    pub encryption: Option<EncryptionInfo>,
}

/// The shared rule behind `urls_from`, `urls_from_exact` and `segment_for`: the lowest-indexed segment whose
/// cumulative duration does not yet exceed `start_sec`. At or past the end of the playlist the index caps at the
/// last URL and the start time is recomputed as that segment's own.
fn segment_index_for(durations: &[f64], n_urls: usize, start_sec: f64) -> (usize, f64) {
    let (mut idx, mut cumulative) = (0usize, 0f64);
    for (i, d) in durations.iter().enumerate() {
        if cumulative + d > start_sec {
            idx = i;
            break;
        }
        cumulative += d;
        idx = i + 1;
    }
    if idx >= n_urls {
        idx = n_urls.saturating_sub(1);
        // Folded from +0.0: an empty f64 `sum()` is -0.0, which would print and compare differently.
        cumulative = durations[..idx.min(durations.len())].iter().fold(0.0, |a, d| a + d);
    }
    (idx, cumulative)
}

impl Media {
    /// `[init, seg0, seg1, ...]`: the ordered URLs the pipeline must download to assemble a complete fMP4 stream.
    pub fn all_urls(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(1 + self.segment_urls.len());
        if !self.init_url.is_empty() {
            out.push(self.init_url.clone());
        }
        out.extend(self.segment_urls.iter().cloned());
        out
    }

    fn tail_from(&self, idx: usize) -> Vec<String> {
        let mut out = Vec::with_capacity(1 + self.segment_urls.len() - idx.min(self.segment_urls.len()));
        if !self.init_url.is_empty() {
            out.push(self.init_url.clone());
        }
        out.extend(self.segment_urls[idx.min(self.segment_urls.len())..].iter().cloned());
        out
    }

    /// `[init, seg_N, seg_N+1, ...]` where N is the first segment whose start time is closest to `start_sec`
    /// without exceeding it, stepped back one segment so the TFDT offset (segment boundary against HLS
    /// timestamp) does not push the first decoded frame past the seek time; one segment of overlap also gives
    /// the decoder keyframe context. Also returns the start time of that segment. Falls back to
    /// [`Media::all_urls`] when there is no duration information.
    pub fn urls_from(&self, start_sec: f64) -> (Vec<String>, f64) {
        if self.segment_durations.is_empty() || start_sec <= 0.0 {
            vlog!(
                "[hls] URLsFrom startSec={start_sec:.3} -> fallback AllURLs (nDurations={})",
                self.segment_durations.len()
            );
            return (self.all_urls(), 0.0);
        }
        let (mut idx, mut cumulative) = segment_index_for(&self.segment_durations, self.segment_urls.len(), start_sec);
        if idx > 0 {
            idx -= 1;
            cumulative -= self.segment_durations[idx];
        }
        let out = self.tail_from(idx);
        vlog!(
            "[hls] URLsFrom startSec={start_sec:.3} nSegs={} nDurations={} -> idx={idx} actualStart={cumulative:.3} firstSegURL={}",
            self.segment_urls.len(),
            self.segment_durations.len(),
            if out.len() > 1 {
                redact_url(&out[1])
            } else {
                "(none)".to_string()
            }
        );
        (out, cumulative)
    }

    /// Like [`Media::urls_from`] without the step back. For sources (such as `vseg`) where FFmpeg resets
    /// timestamps from zero at the HLS segment boundary, so no TFDT-overlap context is needed.
    pub fn urls_from_exact(&self, start_sec: f64) -> (Vec<String>, f64) {
        if self.segment_durations.is_empty() || start_sec <= 0.0 {
            return (self.all_urls(), 0.0);
        }
        let (idx, cumulative) = segment_index_for(&self.segment_durations, self.segment_urls.len(), start_sec);
        let out = self.tail_from(idx);
        vlog!(
            "[hls] URLsFromExact startSec={start_sec:.3} nSegs={} -> idx={idx} actualStart={cumulative:.3}",
            self.segment_urls.len()
        );
        (out, cumulative)
    }

    /// The index and playlist start time of the segment holding `start_sec`, by the rule of
    /// [`Media::urls_from_exact`]; `None` when the playlist carries no durations.
    pub fn segment_for(&self, start_sec: f64) -> Option<(usize, f64)> {
        if self.segment_durations.is_empty() || self.segment_urls.is_empty() {
            return None;
        }
        let start = if start_sec < 0.0 { 0.0 } else { start_sec };
        Some(segment_index_for(
            &self.segment_durations,
            self.segment_urls.len(),
            start,
        ))
    }

    /// The presentation start time of each segment: entry i is the sum of durations 0..i, so entry 0 is 0.
    pub fn cumulative_segment_times(&self) -> Vec<f64> {
        let mut cum = 0f64;
        self.segment_durations
            .iter()
            .map(|d| {
                let t = cum;
                cum += d;
                t
            })
            .collect()
    }
}

/// `url#bytes=<offset>-<end>` when the segment declares a byte range. The segment downloader detects that
/// fragment and issues a Range request, so byte-range playlists (like Apple Music AAC) start at the correct
/// position instead of always downloading from byte 0.
fn byte_range_url(raw: &str, offset: i64, length: i64) -> String {
    if length <= 0 {
        return raw.to_string();
    }
    format!("{raw}#bytes={offset}-{}", offset.wrapping_add(length).wrapping_sub(1))
}

fn distinct_key_uris(pl: &m3u8::MediaPlaylist) -> usize {
    let mut seen = BTreeSet::new();
    if let Some(k) = &pl.key
        && !k.uri.is_empty()
    {
        seen.insert(k.uri.as_str());
    }
    for seg in &pl.segments {
        if let Some(k) = &seg.key
            && !k.uri.is_empty()
        {
            seen.insert(k.uri.as_str());
        }
    }
    seen.len()
}

/// Parses a media playlist.
pub fn parse_media(raw_url: &str, body: &[u8]) -> Result<Media> {
    let base = gourl::parse(raw_url).map_err(|e| anyhow!("parse {raw_url:?}: {e}"))?;
    let pl = match m3u8::decode(&text(body)).map_err(|e| anyhow!("m3u8 decode: {e}"))? {
        m3u8::Playlist::Media(p) => p,
        m3u8::Playlist::Master(_) => bail!("expected media playlist at {}", redact_url(raw_url)),
    };
    let mut med = Media::default();
    if let Some(map) = &pl.map
        && !map.uri.is_empty()
        && let Some(u) = resolve(&base, &map.uri)
    {
        med.init_url = byte_range_url(&u, map.offset, map.limit);
    }
    if let Some(key) = &pl.key
        && !key.uri.is_empty()
        && let Some((prefix, kid)) = key.uri.split_once(',')
    {
        med.encryption = Some(EncryptionInfo {
            uri_prefix: prefix.to_string(),
            kid_base64: kid.to_string(),
            method: key.method.clone(),
            key_format: key.keyformat.clone(),
            key_count: distinct_key_uris(&pl),
        });
    }
    for seg in &pl.segments {
        let Some(u) = resolve(&base, &seg.uri) else {
            continue;
        };
        med.segment_urls.push(byte_range_url(&u, seg.offset, seg.limit));
        med.segment_durations.push(seg.duration);
        // A segment with a different EXT-X-MAP than the playlist-level one means the playlist switched init
        // segments mid-stream (the clear-leader CBCS pattern: the first segments use a clear mp4a init, the
        // later encrypted ones an enca init). The LAST distinct init URL is wanted so the init decryption can
        // find the CBCS sinf; the playlist-level map is always the first, so the per-segment maps are scanned.
        if let Some(map) = &seg.map
            && !map.uri.is_empty()
            && let Some(mu) = resolve(&base, &map.uri)
        {
            let candidate = byte_range_url(&mu, map.offset, map.limit);
            if candidate != med.init_url {
                med.init_url = candidate;
            }
        }
    }
    vlog!(
        "[hls] parseMedia url={raw_url} nSegs={} totalDur={:.2}s enc={} initURL={:?}",
        med.segment_urls.len(),
        med.segment_durations.iter().fold(0.0, |a, d| a + d),
        med.encryption
            .as_ref()
            .map_or("nil".to_string(), |e| format!("{},<kid>", e.uri_prefix)),
        med.init_url
    );
    Ok(med)
}

/// Fetches and parses a media playlist.
pub fn open_media(http: &dyn HttpGet, ctx: &Context, raw_url: &str) -> Result<Media> {
    let body = fetch_with_headers(http, ctx, raw_url, &[])?;
    parse_media(raw_url, &body)
}

/// Like [`open_media`] with Apple Music auth headers, for playlists at `play.itunes.apple.com`.
pub fn open_media_auth(http: &dyn HttpGet, ctx: &Context, raw_url: &str, token: &str, mut_: &str) -> Result<Media> {
    let h = auth_headers(token, mut_);
    let headers: Vec<(&str, &str)> = h.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let body = fetch_with_headers(http, ctx, raw_url, &headers)?;
    parse_media(raw_url, &body)
}

// ─── CBCS media playlist ─────────────────────────────────────────────────────

/// What is needed to decrypt a FairPlay CBCS stream. Unlike [`Media`] (CTR content) it keeps the raw `skd://`
/// key URI of each segment so the CBCS decryptor can send them to the key service verbatim.
#[derive(Debug, Clone, Default)]
pub struct CbcsMedia {
    /// The single encrypted fMP4 file; every segment is a byte range of it.
    pub file_url: String,
    /// One entry per segment in playlist order; empty means no key change at that position.
    pub key_uris: Vec<String>,
    /// The base64 key ID from the playlist's EXT-X-KEY line, the real KID for licence acquisition.
    pub kid_base64: String,
    /// The declared duration of each segment, in playlist order.
    pub segment_durations: Vec<f64>,
}

/// Strips EXT-X-KEY lines that do not use the FairPlay `streamingkeydelivery` format. Apple's enhanced-HLS
/// playlists sometimes carry PlayReady or Widevine entries beside the FairPlay one; the m3u8 parser cannot
/// represent several concurrent keys, so only the one the CBCS decryptor needs is kept.
pub fn filter_streaming_key_delivery(body: &str) -> String {
    let mut out = String::with_capacity(body.len() + 1);
    for line in body.split('\n') {
        if line.starts_with("#EXT-X-KEY:") && !line.contains("streamingkeydelivery") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Parses a FairPlay CBCS media playlist. It must be a byte-range playlist, because the CBCS decryption path
/// downloads a single fMP4 file.
pub fn parse_media_cbcs(raw_url: &str, body: &[u8]) -> Result<CbcsMedia> {
    let base = gourl::parse(raw_url).map_err(|e| anyhow!("parse {raw_url:?}: {e}"))?;
    let filtered = filter_streaming_key_delivery(&text(body));
    let pl = match m3u8::decode(&filtered).map_err(|e| anyhow!("m3u8 decode: {e}"))? {
        m3u8::Playlist::Media(p) => p,
        m3u8::Playlist::Master(_) => bail!("expected media playlist at {}", redact_url(raw_url)),
    };
    let mut med = CbcsMedia::default();
    if let Some(key) = &pl.key
        && !key.uri.is_empty()
        && let Some((_, kid)) = key.uri.split_once(',')
    {
        med.kid_base64 = kid.to_string();
        vlog!("[hls] OpenMediaCBCS: extracted KID from playlist: {}", med.kid_base64);
    }
    for seg in &pl.segments {
        if med.file_url.is_empty() {
            if seg.limit <= 0 {
                bail!("cbcs: non-byterange playlist not supported at {}", redact_url(raw_url));
            }
            let u = base
                .parse(&seg.uri)
                .map_err(|e| anyhow!("cbcs: resolve file URL: {e}"))?;
            med.file_url = u.string();
        }
        med.key_uris
            .push(seg.key.as_ref().map(|k| k.uri.clone()).unwrap_or_default());
        med.segment_durations.push(seg.duration);
    }
    if med.file_url.is_empty() {
        bail!("cbcs: no segments in playlist {}", redact_url(raw_url));
    }
    Ok(med)
}

/// Fetches and parses a FairPlay CBCS media playlist.
pub fn open_media_cbcs(http: &dyn HttpGet, ctx: &Context, raw_url: &str) -> Result<CbcsMedia> {
    let body = fetch_with_headers(http, ctx, raw_url, &[])?;
    parse_media_cbcs(raw_url, &body)
}

#[cfg(test)]
mod go_tests;
#[cfg(test)]
mod tests;
