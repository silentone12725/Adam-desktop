//! Port of `engine/utils/lyrics`: Apple's TTML lyrics, fetched and converted to LRC, SRT or WebVTT.
//!
//! The XML side reproduces `github.com/beevik/etree` over Go's `encoding/xml` ([`xml`]); the JSON reply is read the
//! way `json.Unmarshal` would ([`bad_apple_core::jsontree`]). Differences from Go, in places Apple's data does not reach: a reply
//! that is the JSON text `null` is an error (Go dereferences a nil pointer and panics), duplicate keys in one
//! JSON object keep the last value (Go merges arrays element by element), and `%q` in "invalid TTML time" treats
//! a few unassigned or format characters as printable that Go escapes.

mod tables;
mod xml;

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use bad_apple_core::context::Context;
use bad_apple_core::jsontree::{self, Json};
use bad_apple_core::{goparse, gourl};
use bad_apple_http::{Client, HttpGet};
use xml::{Document, Node, NodeId};

pub use xml::XmlError;

/// Go's `http.Client` identifies itself like this when a request sets no `User-Agent`; the engine sends the same.
pub const USER_AGENT: &str = "Go-http-client/1.1";

/// The lyrics client (Go: `lyricsClient`, a 15 s client).
pub struct Lyrics {
    http: Arc<dyn HttpGet>,
}

impl Default for Lyrics {
    fn default() -> Lyrics {
        Lyrics::new(Arc::new(Client::new(Duration::from_secs(15))))
    }
}

/// `sanitizeCookieValue`: bytes a cookie value cannot hold are dropped, and a value with a space or comma is quoted.
fn cookie_value(v: &str) -> String {
    let kept: Vec<u8> = v
        .bytes()
        .filter(|&b| (0x20..0x7f).contains(&b) && b != b'"' && b != b';' && b != b'\\')
        .collect();
    let kept = String::from_utf8_lossy(&kept).into_owned();
    if kept.contains([' ', ',']) {
        format!("\"{kept}\"")
    } else {
        kept
    }
}

impl Lyrics {
    pub fn new(http: Arc<dyn HttpGet>) -> Lyrics {
        Lyrics { http }
    }

    /// `GetContext`: fetches the lyrics of a song and converts them to `lrc_format` (`ttml`, `vtt`, `srt`, or LRC
    /// for anything else).
    #[allow(clippy::too_many_arguments)]
    pub fn get_context(
        &self,
        ctx: &Context,
        storefront: &str,
        song_id: &str,
        lrc_type: &str,
        language: &str,
        lrc_format: &str,
        token: &str,
        media_user_token: &str,
    ) -> Result<String> {
        if media_user_token.len() < 50 {
            bail!("MediaUserToken not set");
        }
        let ttml = self.song_lyrics(ctx, song_id, storefront, token, media_user_token, lrc_type, language)?;
        match lrc_format {
            "ttml" => Ok(ttml),
            "vtt" => ttml_to_vtt(&ttml),
            "srt" => ttml_to_srt(&ttml),
            _ => ttml_to_lrc(&ttml),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn song_lyrics(
        &self,
        ctx: &Context,
        song_id: &str,
        storefront: &str,
        token: &str,
        user_token: &str,
        lrc_type: &str,
        language: &str,
    ) -> Result<String> {
        let url = format!(
            "https://amp-api.music.apple.com/v1/catalog/{}/songs/{}/{}?l={}&extend=ttmlLocalizations",
            gourl::path_escape(storefront),
            gourl::path_escape(song_id),
            gourl::path_escape(lrc_type),
            gourl::query_escape(language)
        );
        let auth = format!("Bearer {token}");
        let cookie = format!("media-user-token={}", cookie_value(user_token));
        let resp = self.http.get(
            ctx,
            &url,
            &[
                ("Origin", "https://music.apple.com"),
                ("Referer", "https://music.apple.com/"),
                ("Authorization", &auth),
                ("Cookie", &cookie),
                ("User-Agent", USER_AGENT),
            ],
        )?;
        let status = resp.status;
        let mut body = Vec::new();
        resp.body
            .take(8 << 20)
            .read_to_end(&mut body)
            .map_err(|e| anyhow!("failed to read response body: {e}"))?;

        // The body is decoded whatever the status; only a missing first data entry is a failure. Syntax errors
        // leave everything empty, and a field of the wrong type is skipped.
        match read_reply(&body) {
            Reply::Null => bail!("lyrics: null response"),
            Reply::Entries {
                first: Some((ttml, loc)),
                ..
            } => Ok(if ttml.is_empty() { loc } else { ttml }),
            // The error reaches the HTTP client: report the status, not Apple's body.
            _ => bail!("failed to get lyrics: HTTP {status}"),
        }
    }
}

/// What `json.Unmarshal(body, &obj)` leaves in a `*SongLyrics`.
#[derive(Debug, PartialEq)]
enum Reply {
    /// The body is the JSON text `null`: Go sets the pointer to nil.
    Null,
    /// Invalid JSON (nothing is decoded: the struct stays empty) or any other body: `n` entries, and the `ttml`
    /// and `ttmlLocalizations` of the first.
    Entries { n: usize, first: Option<(String, String)> },
}

fn read_reply(body: &[u8]) -> Reply {
    let Ok(doc) = jsontree::parse(body) else {
        return Reply::Entries { n: 0, first: None };
    };
    if doc == Json::Null {
        return Reply::Null;
    }
    // `data`: each matching member replaces the slice if it is an array, and clears it if it is null; any other
    // type is skipped
    let mut data: &[Json] = &[];
    if let Json::Obj(members) = &doc {
        for (k, v) in members {
            if jsontree::key_is(k, "data") {
                match v {
                    Json::Arr(items) => data = items,
                    Json::Null => data = &[],
                    _ => {}
                }
            }
        }
    }
    let first = data.first().map(|entry| {
        let get = |name: &str| {
            let Json::Obj(members) = entry else {
                return String::new();
            };
            // several `attributes` objects merge, the later value of a field winning
            members
                .iter()
                .filter(|(k, _)| jsontree::key_is(k, "attributes"))
                .filter_map(|(_, v)| v.string_field(name))
                .next_back()
                .unwrap_or_default()
                .to_string()
        };
        (get("ttml"), get("ttmlLocalizations"))
    });
    Reply::Entries { n: data.len(), first }
}

// ---------------------------------------------------------------------------------------------------------------
// TTML conversion

/// `unicode.Is(cjkRanges, r)`: CJK, Hangul, Hiragana, Katakana and related blocks.
const CJK_RANGES: &[(u32, u32)] = &[
    (0x1100, 0x11FF),
    (0x2E80, 0x2EFF),
    (0x2F00, 0x2FDF),
    (0x2FF0, 0x2FFF),
    (0x3000, 0x303F),
    (0x3040, 0x309F),
    (0x30A0, 0x30FF),
    (0x3130, 0x318F),
    (0x31C0, 0x31EF),
    (0x31F0, 0x31FF),
    (0x3200, 0x32FF),
    (0x3300, 0x33FF),
    (0x3400, 0x4DBF),
    (0x4E00, 0x9FFF),
    (0xA960, 0xA97F),
    (0xAC00, 0xD7AF),
    (0xD7B0, 0xD7FF),
    (0xF900, 0xFAFF),
    (0xFE30, 0xFE4F),
    (0xFF65, 0xFF9F),
    (0xFFA0, 0xFFDC),
    (0x1AFF0, 0x1AFFF),
    (0x1B000, 0x1B0FF),
    (0x1B100, 0x1B12F),
    (0x1B130, 0x1B16F),
    (0x1F200, 0x1F2FF),
    (0x20000, 0x2A6DF),
    (0x2A700, 0x2B73F),
    (0x2B740, 0x2B81F),
    (0x2B820, 0x2CEAF),
    (0x2CEB0, 0x2EBEF),
    (0x2EBF0, 0x2EE5F),
    (0x2F800, 0x2FA1F),
    (0x30000, 0x3134F),
    (0x31350, 0x323AF),
];

fn contains_cjk(s: &str) -> bool {
    s.chars()
        .any(|c| CJK_RANGES.iter().any(|&(lo, hi)| (lo..=hi).contains(&(c as u32))))
}

/// `unicode.IsDigit`: category Nd.
fn is_digit(c: char) -> bool {
    let c = c as u32;
    tables::GO_DIGIT
        .iter()
        .any(|&(lo, hi, stride)| c >= lo && c <= hi && (c - lo).is_multiple_of(stride))
}

/// `ttmlRoot`: the `<tt>` and `<body>` elements, or an error for TTML that lacks them.
fn ttml_root(doc: &Document) -> Result<(NodeId, NodeId)> {
    let tt = doc
        .find_child(doc.root(), "tt")
        .ok_or_else(|| anyhow!("no <tt> element"))?;
    let body = doc.find_child(tt, "body").ok_or_else(|| anyhow!("no <body> in TTML"))?;
    Ok((tt, body))
}

/// `elementChildText`: the character data and the text of the child elements, in order.
fn element_child_text(doc: &Document, el: NodeId) -> String {
    let mut out = String::new();
    for &c in doc.children(el) {
        match doc.node(c) {
            Node::CharData(d) => out.push_str(d),
            Node::Element(_) => out.push_str(&doc.text(c)),
            _ => {}
        }
    }
    out
}

/// `strconv.Atoi` read as `n, _ := strconv.Atoi(s)`: 0 for bad syntax, the limit for a number out of range.
fn atoi_lossy(s: &str) -> i64 {
    match goparse::atoi(s) {
        Ok(n) => n,
        Err(goparse::NumError::Range) if s.starts_with('-') => i64::MIN,
        Err(goparse::NumError::Range) => i64::MAX,
        Err(_) => 0,
    }
}

/// `parseTtmlMs`: "HH:MM:SS.mmm", "MM:SS.mmm", "SS.mmm", with or without a trailing "s" or fraction. The fraction
/// is read by digit position ("1.5" is 1500 ms) and a bad component counts as 0.
fn parse_ttml_ms(t: &str) -> i64 {
    let t = t.trim();
    let t = t.strip_suffix('s').unwrap_or(t);
    let (int_part, frac) = t.split_once('.').unwrap_or((t, ""));
    let mut total = 0i64;
    for p in int_part.split(':') {
        total = total.wrapping_mul(60).wrapping_add(atoi_lossy(p));
    }
    let mut ms = total.wrapping_mul(1000);
    if !frac.is_empty() {
        let mut f = frac.as_bytes().to_vec();
        while f.len() < 3 {
            f.push(b'0');
        }
        // a cut through a multi-byte character is not a number, as in Go's byte slice
        ms = ms.wrapping_add(std::str::from_utf8(&f[..3]).map_or(0, atoi_lossy));
    }
    ms
}

/// `ttmlTimeMs`: validates a TTML time value and parses it to milliseconds.
fn ttml_time_ms(v: &str) -> Result<i64> {
    let v = v.trim();
    let v = v.strip_suffix('s').unwrap_or(v);
    if v.is_empty() || !v.chars().any(is_digit) {
        bail!("invalid TTML time {}", bad_apple_core::goquote::quote(v));
    }
    Ok(parse_ttml_ms(v))
}

/// `parseLRCBeginTime`: minutes, seconds and centiseconds.
fn parse_lrc_begin_time(v: &str) -> Result<(i64, i64, i64)> {
    let total = ttml_time_ms(v)?;
    Ok((total / 60000, (total / 1000) % 60, (total % 1000) / 10))
}

/// `parseSyllableTime`: `new_line` 0 gives `[mm:ss.cs]<mm:ss.cs>`, -1 gives `[mm:ss.cs]`, anything else `<mm:ss.cs>`.
fn parse_syllable_time(value: &str, new_line: i64) -> Result<String> {
    let (m, s, cs) = parse_lrc_begin_time(value)?;
    Ok(match new_line {
        0 => format!("[{m:02}:{s:02}.{cs:02}]<{m:02}:{s:02}.{cs:02}>"),
        -1 => format!("[{m:02}:{s:02}.{cs:02}]"),
        _ => format!("<{m:02}:{s:02}.{cs:02}>"),
    })
}

fn ms_to_sub_time(mut ms: i64, sep: char) -> String {
    let h = ms / 3_600_000;
    ms -= h * 3_600_000;
    let m = ms / 60_000;
    ms -= m * 60_000;
    let s = ms / 1000;
    ms -= s * 1000;
    format!("{h:02}:{m:02}:{s:02}{sep}{ms:03}")
}

fn itunes_metadata_elem(doc: &Document) -> Option<NodeId> {
    let tt = doc.find_child(doc.root(), "tt")?;
    let head = doc.find_child(tt, "head")?;
    let meta = doc.find_child(head, "metadata")?;
    doc.find_child(meta, "iTunesMetadata")
}

/// `textFor`: the `<text for="key">` of `parent`. A key with path syntax is not looked up (Go would panic).
fn text_for(doc: &Document, parent: NodeId, deep: bool, key: &str) -> Option<NodeId> {
    if key.contains(['\'', '"', '[', ']', '\\']) {
        return None;
    }
    doc.find_text_for(parent, deep, key)
}

/// The `text` attribute of a node, else its child text (`findTranslitText` and `findTransText` share this tail).
fn node_text(doc: &Document, node: NodeId) -> String {
    match doc.select_attr(node, "text") {
        Some(a) => a.value.clone(),
        None => element_child_text(doc, node),
    }
}

fn find_translit_text(doc: &Document, meta: Option<NodeId>, key: &str) -> String {
    let Some(meta) = meta.filter(|_| !key.is_empty()) else {
        return String::new();
    };
    let Some(tl) = doc
        .find_child(meta, "transliterations")
        .and_then(|t| doc.find_child(t, "transliteration"))
    else {
        return String::new();
    };
    text_for(doc, tl, false, key)
        .map(|n| node_text(doc, n))
        .unwrap_or_default()
}

fn find_trans_text(doc: &Document, meta: Option<NodeId>, key: &str) -> String {
    let Some(meta) = meta.filter(|_| !key.is_empty()) else {
        return String::new();
    };
    let Some(tr) = doc
        .find_child(meta, "translations")
        .and_then(|t| doc.find_child(t, "translation"))
    else {
        return String::new();
    };
    text_for(doc, tr, true, key)
        .map(|n| node_text(doc, n))
        .unwrap_or_default()
}

/// `TtmlToLrc`.
pub fn ttml_to_lrc(ttml: &str) -> Result<String> {
    let doc = Document::parse(ttml)?;
    let (tt, body) = ttml_root(&doc)?;
    let mut lines: Vec<String> = Vec::new();
    if let Some(timing) = doc.select_attr(tt, "itunes:timing") {
        if timing.value == "Word" {
            return convent_syllable_ttml_to_lrc(ttml);
        }
        if timing.value == "None" {
            for p in doc.find_all_descendant_p() {
                let line = doc.text(p);
                let line = line.trim();
                if !line.is_empty() {
                    lines.push(line.to_string());
                }
            }
            return Ok(lines.join("\n"));
        }
    }

    let meta = itunes_metadata_elem(&doc);
    for item in doc.child_elements(body) {
        for lyric in doc.child_elements(item) {
            let begin = doc
                .select_attr(lyric, "begin")
                .ok_or_else(|| anyhow!("no synchronised lyrics"))?;
            let (lm, ls, lms) = parse_lrc_begin_time(&begin.value)?;
            let key = doc
                .select_attr(lyric, "itunes:key")
                .map(|a| a.value.clone())
                .unwrap_or_default();
            let translit = find_translit_text(&doc, meta, &key);
            let trans = find_trans_text(&doc, meta, &key);
            let text = node_text(&doc, lyric);
            if !trans.is_empty() {
                lines.push(format!("[{lm:02}:{ls:02}.{lms:02}]{trans}"));
            }
            if !translit.is_empty() && contains_cjk(&text) {
                lines.push(format!("[{lm:02}:{ls:02}.{lms:02}]{translit}"));
            } else {
                lines.push(format!("[{lm:02}:{ls:02}.{lms:02}]{text}"));
            }
        }
    }
    Ok(lines.join("\n"))
}

/// `TtmlToSrt`.
pub fn ttml_to_srt(ttml: &str) -> Result<String> {
    ttml_to_subtitle(ttml, "srt")
}

/// `TtmlToVtt`.
pub fn ttml_to_vtt(ttml: &str) -> Result<String> {
    ttml_to_subtitle(ttml, "vtt")
}

fn ttml_to_subtitle(ttml: &str, format: &str) -> Result<String> {
    let doc = Document::parse(ttml)?;
    let (tt, body) = ttml_root(&doc)?;
    if doc.select_attr(tt, "itunes:timing").is_some_and(|a| a.value == "None") {
        return Ok(String::new()); // untimed lyrics: no subtitle possible
    }
    let mut entries: Vec<String> = Vec::new();
    let mut idx = 1;
    for div in doc.find_children(body, "div") {
        for p in doc.child_elements(div) {
            let begin = doc.select_attr_value(p, "begin", "");
            let end = doc.select_attr_value(p, "end", "");
            if begin.is_empty() || end.is_empty() {
                continue;
            }
            let (begin_ms, end_ms) = (parse_ttml_ms(begin), parse_ttml_ms(end));
            let mut text = doc.select_attr_value(p, "text", "").to_string();
            if text.is_empty() {
                text = element_child_text(&doc, p).trim().to_string();
            }
            if text.is_empty() {
                continue;
            }
            if format == "srt" {
                entries.push(format!(
                    "{idx}\n{} --> {}\n{text}",
                    ms_to_sub_time(begin_ms, ','),
                    ms_to_sub_time(end_ms, ',')
                ));
            } else {
                entries.push(format!(
                    "{} --> {}\n{text}",
                    ms_to_sub_time(begin_ms, '.'),
                    ms_to_sub_time(end_ms, '.')
                ));
            }
            idx += 1;
        }
    }
    if entries.is_empty() {
        return Ok(String::new());
    }
    let joined = entries.join("\n\n") + "\n";
    Ok(if format == "vtt" {
        format!("WEBVTT\n\n{joined}")
    } else {
        joined
    })
}

fn convent_syllable_ttml_to_lrc(ttml: &str) -> Result<String> {
    let doc = Document::parse(ttml)?;
    let meta = itunes_metadata_elem(&doc);
    let (_, body) = ttml_root(&doc)?;
    let mut lines: Vec<String> = Vec::new();
    for div in doc.find_children(body, "div") {
        for item in doc.child_elements(div) {
            let mut syllables: Vec<String> = Vec::new();
            let mut i = 0i64;
            let mut end_time = String::new();
            let (mut translit_line, mut trans_line) = (String::new(), String::new());
            let key = doc.select_attr_value(item, "itunes:key", "").to_string();
            for &child in doc.children(item) {
                match doc.node(child) {
                    Node::CharData(_) => {
                        if i > 0 {
                            syllables.push(" ".into());
                        }
                        continue;
                    }
                    Node::Element(_) => {}
                    _ => continue,
                }
                let Some(begin) = doc.select_attr(child, "begin") else {
                    continue; // untimed spans
                };
                let begin_time = parse_syllable_time(&begin.value, i)?;
                end_time = parse_syllable_time(doc.select_attr_value(child, "end", ""), 1)?;
                let text = node_text(&doc, child);
                syllables.push(format!("{begin_time}{text}"));
                if i == 0 {
                    let trans_begin = parse_syllable_time(&begin.value, -1).unwrap_or_default();
                    (translit_line, trans_line) = build_syllabic_annotations(&doc, meta, &key, &trans_begin);
                }
                i += 1;
            }
            if !trans_line.is_empty() {
                lines.push(trans_line);
            }
            if !translit_line.is_empty() && contains_cjk(&syllables.concat()) {
                lines.push(translit_line);
            } else {
                lines.push(syllables.concat() + &end_time);
            }
        }
    }
    Ok(lines.join("\n"))
}

/// `buildSyllabicAnnotations`: the transliteration and translation lines of a syllabic lyric.
fn build_syllabic_annotations(
    doc: &Document,
    meta: Option<NodeId>,
    key: &str,
    trans_begin_time: &str,
) -> (String, String) {
    let Some(meta) = meta.filter(|_| !key.is_empty()) else {
        return (String::new(), String::new());
    };
    let (mut translit_line, mut trans_line) = (String::new(), String::new());
    let mut shared = String::new();
    if let Some(node) = doc
        .find_child(meta, "transliterations")
        .and_then(|t| doc.find_child(t, "transliteration"))
        .and_then(|tl| text_for(doc, tl, false, key))
    {
        let mut parts: Vec<String> = Vec::new();
        let mut start = String::new();
        for (i, span) in doc.child_elements(node).into_iter().enumerate() {
            if doc.tag(span) != "span" {
                continue;
            }
            let begin = doc.select_attr_value(span, "begin", "");
            if begin.is_empty() {
                continue;
            }
            let Ok(ts) = parse_syllable_time(begin, 2) else {
                continue;
            };
            if i == 0 {
                start = parse_syllable_time(begin, -1).unwrap_or_default();
                shared = start.clone();
            }
            parts.push(format!("{ts}{}", doc.text(span)));
        }
        translit_line = format!("{start}{}", parts.join(" "));
    }
    if let Some(node) = doc
        .find_child(meta, "translations")
        .and_then(|t| doc.find_child(t, "translation"))
        .and_then(|tr| text_for(doc, tr, true, key))
    {
        let text = match doc.select_attr(node, "text") {
            Some(a) => a.value.clone(),
            None => doc
                .children(node)
                .iter()
                .filter_map(|&c| {
                    if let Node::CharData(d) = doc.node(c) {
                        Some(d.as_str())
                    } else {
                        None
                    }
                })
                .collect(),
        };
        let prefix = if shared.is_empty() {
            trans_begin_time
        } else {
            shared.as_str()
        };
        trans_line = format!("{prefix}{text}");
    }
    (translit_line, trans_line)
}

#[cfg(test)]
mod tests;
