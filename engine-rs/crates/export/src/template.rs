//! `template.go`: the filename template.

use std::sync::LazyLock;

use regex::Regex;

use crate::fs::go_clean;
use crate::job::FilenameTemplate;

/// `templateVar`: the values a template can substitute.
#[derive(Debug, Clone, Default)]
pub struct TemplateVar {
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub track_number: i64,
    pub disc_number: i64,
    pub year: i64,
    pub genre: String,
    /// "alac", "aac", "atmos" or "mv".
    pub codec: String,
    /// "m4a", "flac" or "mp4", without the dot.
    pub ext: String,
    /// "Lossless", "Hi-Res Lossless", "AAC", "Atmos" or "MV".
    pub quality: String,
    /// "[E]", "[M]", "[E][M]" and so on, from the content rating and the digital-master flag.
    pub tag: String,
    /// The full `YYYY-MM-DD` from the catalog.
    pub release_date: String,
    pub isrc: String,
    /// The catalog ID.
    pub song_id: String,
    /// The artist name, URL-safe.
    pub url_artist: String,
    pub record_label: String,
    pub copyright: String,
    pub upc: String,
}

/// `yearFromDate`: the year of a catalog release date (`YYYY-MM-DD` or `YYYY`); 0 when it cannot be read.
pub fn year_from_date(s: &str) -> i64 {
    s.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0)
}

static RE_WRAPPED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r" ?(?:\((\{[^}]+\})\)|\[(\{[^}]+\})\])").expect("a valid pattern"));

static RE_VAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{([^}:]+)(?::([^}]+))?\}").expect("a valid pattern"));

/// The value of one `{name}` or `{name:format}`; `None` for a name that is not a variable.
fn render_field(field: &str, v: &TemplateVar) -> Option<String> {
    let c = RE_VAR.captures(field)?;
    let name = c.get(1).map_or("", |m| m.as_str());
    let format = c.get(2).map_or("", |m| m.as_str());
    let num = |n: i64| {
        if format.is_empty() {
            n.to_string()
        } else {
            format_number(format, n)
        }
    };
    Some(match name.to_lowercase().as_str() {
        "title" | "song" => v.title.clone(),
        "artist" => v.artist.clone(),
        "album_artist" => {
            if v.album_artist.is_empty() {
                v.artist.clone()
            } else {
                v.album_artist.clone()
            }
        }
        "album" => v.album.clone(),
        "track_number" | "track" => num(v.track_number),
        "disc_number" | "disc" => num(v.disc_number),
        "year" => {
            if v.year > 0 {
                v.year.to_string()
            } else {
                String::new()
            }
        }
        "genre" => v.genre.clone(),
        "codec" => v.codec.clone(),
        "ext" => v.ext.clone(),
        "quality" => v.quality.clone(),
        "tag" => v.tag.clone(),
        "release_date" | "releasedate" => v.release_date.clone(),
        "isrc" => v.isrc.clone(),
        "id" | "song_id" => v.song_id.clone(),
        "url_artist" | "urlartist" => v.url_artist.clone(),
        "record_label" => v.record_label.clone(),
        "copyright" => v.copyright.clone(),
        "upc" => v.upc.clone(),
        _ => return None,
    })
}

/// `renderTemplate`: substitutes the variables of `t` and returns a path relative to the output folder. The extension is
/// appended from `v.ext`; the result is cleaned and has forbidden characters replaced.
pub fn render_template(t: &FilenameTemplate, v: &TemplateVar) -> String {
    let t = if t.0.is_empty() {
        "{album_artist}/{album}/{track_number:02d} - {title}"
    } else {
        t.0.as_str()
    };
    // A field with nothing to say takes its brackets with it: a track with no tag is "Title", not "Title ()".
    let t = RE_WRAPPED.replace_all(t, |c: &regex::Captures<'_>| {
        let field = c.get(1).or_else(|| c.get(2)).map_or("", |m| m.as_str());
        if render_field(field, v).is_some_and(|value| value.is_empty()) {
            String::new()
        } else {
            c[0].to_owned()
        }
    });
    let s = RE_VAR.replace_all(&t, |c: &regex::Captures<'_>| match render_field(&c[0], v) {
        Some(value) => sanitize_path_component(&value),
        None => c[0].to_owned(), // an unknown variable stays as it is
    });
    let mut path = go_clean(&s);
    // The extension of the cleaned path cannot decide this: "Mr. Brightside" has an "extension" of ". Brightside". Only
    // an actual trailing ".<ext>" means one was supplied.
    if !v.ext.is_empty() && !path.to_lowercase().ends_with(&format!(".{}", v.ext.to_lowercase())) {
        path = format!("{path}.{}", v.ext);
    }
    limit_components(&path)
}

/// The longest a file or folder name may be: 255 bytes on every filesystem the exporter writes to.
const MAX_COMPONENT_BYTES: usize = 255;

/// Cuts each component of a relative path to [`MAX_COMPONENT_BYTES`], on a character boundary and keeping the extension of
/// the last one. A long title would otherwise fail only at the end, when the finished file is moved into place.
pub(crate) fn limit_components(path: &str) -> String {
    let n = path.split('/').count();
    path.split('/')
        .enumerate()
        .map(|(i, part)| {
            if part.len() <= MAX_COMPONENT_BYTES {
                return part.to_owned();
            }
            let ext_at = if i + 1 == n { part.rfind('.') } else { None };
            let ext = ext_at.map_or("", |at| &part[at..]);
            let ext = if ext.len() <= 16 { ext } else { "" };
            let mut keep = MAX_COMPONENT_BYTES - ext.len();
            while !part.is_char_boundary(keep) {
                keep -= 1;
            }
            format!("{}{ext}", part[..keep].trim_end())
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// `formatNumber`: applies a template's number format. The format arrives from the client, so anything beyond zero
/// padding falls back to plain decimal instead of reaching a formatter that would do unexpected things with it.
pub fn format_number(format: &str, n: i64) -> String {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^0?[0-9]{0,2}d$").expect("a valid pattern"));
    if !RE.is_match(format) {
        return n.to_string();
    }
    let digits = &format[..format.len() - 1];
    let zero = digits.starts_with('0');
    let width: usize = digits.trim_start_matches('0').parse().unwrap_or(0);
    // Go's %d: a leading 0 flag pads with zeros (after the sign), otherwise with spaces.
    let body = n.unsigned_abs().to_string();
    let sign = if n < 0 { "-" } else { "" };
    let used = sign.len() + body.len();
    if used >= width {
        format!("{sign}{body}")
    } else if zero {
        format!("{sign}{}{body}", "0".repeat(width - used))
    } else {
        format!("{}{sign}{body}", " ".repeat(width - used))
    }
}

/// `slugify`: a URL-safe lowercase slug (spaces, underscores and dots to hyphens, everything else that is not a letter
/// or digit dropped). Used for `{url_artist}`.
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    for r in s.to_lowercase().chars() {
        match r {
            'a'..='z' | '0'..='9' => out.push(r),
            ' ' | '_' | '.' => out.push('-'),
            _ => {}
        }
    }
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    out.trim_matches('-').to_owned()
}

/// `sanitizePathComponent`: replaces the characters that are forbidden in file and folder names on common systems. It
/// keeps path separators out of a value (a value is one component) by swapping them for look-alikes.
pub fn sanitize_path_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            ':' => out.push('\u{a789}'),
            '/' => out.push('\u{2044}'),
            '\\' => out.push('\u{29f5}'),
            '?' => out.push('\u{ff1f}'),
            '*' => out.push('\u{ff0a}'),
            '"' => out.push('\u{ff02}'),
            '<' => out.push('\u{ff1c}'),
            '>' => out.push('\u{ff1e}'),
            '|' => out.push('\u{ff5c}'),
            // A control character (a NUL, a newline in a title) is no part of a name any filesystem takes.
            c if c.is_control() => out.push('_'),
            c => out.push(c),
        }
    }
    let mut s = out.trim_matches(char::is_whitespace).to_owned();
    // A value of only dots (".", "..") is a path element, not a name: after cleaning it would walk out of the export
    // folder.
    if !s.is_empty() && s.trim_matches('.').is_empty() {
        s = s.replace('.', "\u{ff0e}");
    }
    if cfg!(windows) {
        s = windows_safe_name(&s);
    }
    limit_component_bytes(&s, MAX_SANITIZED_BYTES)
}

/// Go's `maxComponentBytes`: keeps one path component well under the 255-byte limit of common file systems, leaving room for
/// the " (N)" the no-clobber move can add.
pub const MAX_SANITIZED_BYTES: usize = 200;

/// `limitComponentBytes`: shortens `s` to at most `max` bytes on a character boundary, keeping a short trailing extension.
pub fn limit_component_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let (mut stem, mut ext) = (s, "");
    if let Some(i) = s.rfind('.')
        && i > 0
        && s.len() - i <= 8
    {
        (stem, ext) = (&s[..i], &s[i..]);
    }
    let mut cut = max.saturating_sub(ext.len());
    while cut > 0 && cut < stem.len() && !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    let cut = cut.min(stem.len());
    format!("{}{ext}", stem[..cut].trim_matches(char::is_whitespace))
}

/// `windowsSafeName`: makes one path component valid on Windows: no trailing dots or spaces (Windows strips them, so the
/// file would not land under the name the template made) and no reserved device names (CON, NUL, COM1, LPT1, ...). It
/// only changes names that would otherwise fail or move.
pub fn windows_safe_name(s: &str) -> String {
    let mut s = s.to_owned();
    let t = s.trim_end_matches(['.', ' ']);
    if t != s && !t.is_empty() {
        s = t.to_owned();
    }
    let base = s.split('.').next().unwrap_or("");
    let up = base.trim_end_matches(' ').to_uppercase();
    let mut reserved = matches!(up.as_str(), "CON" | "PRN" | "AUX" | "NUL");
    let b = up.as_bytes();
    if b.len() == 4 && (up.starts_with("COM") || up.starts_with("LPT")) && (b'1'..=b'9').contains(&b[3]) {
        reserved = true;
    }
    if reserved { format!("_{s}") } else { s }
}
