//! A port of the part of `github.com/grafov/m3u8` v0.11.1 that the engine uses: `DecodeFrom(r, strict=true)`.
//!
//! The library is quirky and the engine's behaviour on odd playlists is whatever the library does, so this
//! follows its decoder case by case instead of implementing the HLS specification: both the master and the
//! media decoder see every line, attributes are found with its key=value expression, `Sscanf` decides which
//! numbers are valid, and a segment tag (key, map, byte range) attaches to whatever segment came last when the
//! next URI line arrives. Only the fields the engine reads are kept. Strict mode is the only mode: every place
//! the library would return an error, or panic (which `internal/m3u8safe` turns into an error), is an `Err`.

use bad_apple_core::goparse::{Scanner, atoi, parse_float, parse_int};

pub type Result<T> = std::result::Result<T, String>;

fn err<T>(m: impl Into<String>) -> Result<T> {
    Err(m.into())
}

#[derive(Debug, Clone, Default)]
pub struct Variant {
    pub uri: String,
    pub bandwidth: u32,
    pub average_bandwidth: u32,
    pub codecs: String,
    pub resolution: String,
    pub audio: String,
    pub video_range: String,
    pub hdcp_level: String,
    pub alternatives: Vec<Alternative>,
}

#[derive(Debug, Clone, Default)]
pub struct Alternative {
    pub group_id: String,
    pub name: String,
    pub uri: String,
}

#[derive(Debug, Clone, Default)]
pub struct Key {
    pub method: String,
    pub uri: String,
    pub keyformat: String,
}

#[derive(Debug, Clone, Default)]
pub struct Map {
    pub uri: String,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Segment {
    pub uri: String,
    pub duration: f64,
    pub limit: i64,
    pub offset: i64,
    pub key: Option<Key>,
    pub map: Option<Map>,
}

#[derive(Debug, Clone, Default)]
pub struct MasterPlaylist {
    pub variants: Vec<Variant>,
}

#[derive(Debug, Clone, Default)]
pub struct MediaPlaylist {
    pub key: Option<Key>,
    pub map: Option<Map>,
    pub segments: Vec<Segment>,
}

#[derive(Debug)]
pub enum Playlist {
    Master(MasterPlaylist),
    Media(MediaPlaylist),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListType {
    None,
    Master,
    Media,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scte {
    None,
    Scte35,
    Oatcls,
}

struct State {
    m3u: bool,
    list_type: ListType,
    // master
    tag_stream_inf: bool,
    alternatives: Vec<Alternative>,
    // media
    tag_inf: bool,
    duration: f64,
    tag_range: bool,
    limit: i64,
    offset: i64,
    tag_scte35: bool,
    scte_syntax: Scte,
    tag_discontinuity: bool,
    tag_pdt: bool,
    tag_key: bool,
    xkey: Key,
    tag_map: bool,
    xmap: Map,
}

fn is_key_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

/// `decodeParamsLine`: the library's `([a-zA-Z0-9_-]+)=("[^"]+"|[^",]+)` over the line, values trimmed of
/// spaces and quotes. The map keeps the last value of a repeated key.
fn params(line: &str) -> Vec<(String, String)> {
    let b = line.as_bytes();
    let mut out: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !is_key_char(b[i]) {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < b.len() && is_key_char(b[j]) {
            j += 1;
        }
        if j < b.len() && b[j] == b'=' {
            let vs = j + 1;
            let mut end = None;
            if vs < b.len()
                && b[vs] == b'"'
                && let Some(close) = b[vs + 1..].iter().position(|&c| c == b'"')
                && close >= 1
            {
                end = Some(vs + 1 + close + 1);
            }
            if end.is_none() {
                let mut k = vs;
                while k < b.len() && b[k] != b'"' && b[k] != b',' {
                    k += 1;
                }
                if k > vs {
                    end = Some(k);
                }
            }
            if let Some(e) = end {
                let key = line[i..j].to_string();
                let val = line[vs..e].trim_matches([' ', '"']).to_string();
                if let Some(slot) = out.iter_mut().find(|(k, _)| *k == key) {
                    slot.1 = val;
                } else {
                    out.push((key, val));
                }
                i = e;
                continue;
            }
        }
        i = j;
    }
    out
}

fn go_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

fn scan_uint8(line: &str, prefix: &str) -> Result<()> {
    let mut s = Scanner::new(line);
    s.literal(prefix)
        .and_then(|()| s.uint(8))
        .map_err(|_| format!("bad {prefix}"))?;
    Ok(())
}

fn atoi_u32(v: &str) -> Result<u32> {
    // strconv.Atoi, then uint32(): out-of-range values wrap.
    atoi(v).map(|n| n as u32).map_err(|_| "bad number".to_string())
}

fn decode_master_line(p: &mut MasterPlaylist, st: &mut State, raw: &str) -> Result<()> {
    let line = go_trim(raw);
    if line == "#EXTM3U" {
        st.m3u = true;
    } else if line.starts_with("#EXT-X-VERSION:") {
        st.list_type = ListType::Master;
        scan_uint8(line, "#EXT-X-VERSION:")?;
    } else if line == "#EXT-X-INDEPENDENT-SEGMENTS" {
    } else if let Some(attrs) = line.strip_prefix("#EXT-X-MEDIA:") {
        st.list_type = ListType::Master;
        let mut alt = Alternative::default();
        for (k, v) in params(attrs) {
            match k.as_str() {
                "GROUP-ID" => alt.group_id = v,
                "NAME" => alt.name = v,
                "URI" => alt.uri = v,
                "DEFAULT" => {
                    let u = v.to_uppercase();
                    if u != "YES" && u != "NO" {
                        return err("value must be YES or NO");
                    }
                }
                _ => {}
            }
        }
        st.alternatives.push(alt);
    } else if !st.tag_stream_inf && line.starts_with("#EXT-X-STREAM-INF:") {
        st.tag_stream_inf = true;
        st.list_type = ListType::Master;
        let mut v = Variant::default();
        if !st.alternatives.is_empty() {
            v.alternatives = std::mem::take(&mut st.alternatives);
        }
        for (k, val) in params(&line[18..]) {
            match k.as_str() {
                "PROGRAM-ID" => {
                    atoi(&val).map_err(|_| "bad PROGRAM-ID".to_string())?;
                }
                "BANDWIDTH" => v.bandwidth = atoi_u32(&val)?,
                "AVERAGE-BANDWIDTH" => v.average_bandwidth = atoi_u32(&val)?,
                "CODECS" => v.codecs = val,
                "RESOLUTION" => v.resolution = val,
                "AUDIO" => v.audio = val,
                "FRAME-RATE" => {
                    parse_float(&val).map_err(|_| "bad FRAME-RATE".to_string())?;
                }
                "VIDEO-RANGE" => v.video_range = val,
                "HDCP-LEVEL" => v.hdcp_level = val,
                _ => {}
            }
        }
        p.variants.push(v);
    } else if st.tag_stream_inf && !line.starts_with('#') {
        st.tag_stream_inf = false;
        if let Some(v) = p.variants.last_mut() {
            v.uri = line.to_string();
        }
    } else if let Some(attrs) = line.strip_prefix("#EXT-X-I-FRAME-STREAM-INF:") {
        st.list_type = ListType::Master;
        let mut v = Variant::default();
        if !st.alternatives.is_empty() {
            v.alternatives = std::mem::take(&mut st.alternatives);
        }
        for (k, val) in params(attrs) {
            match k.as_str() {
                "URI" => v.uri = val,
                "PROGRAM-ID" => {
                    atoi(&val).map_err(|_| "bad PROGRAM-ID".to_string())?;
                }
                "BANDWIDTH" => v.bandwidth = atoi_u32(&val)?,
                "AVERAGE-BANDWIDTH" => v.average_bandwidth = atoi_u32(&val)?,
                "CODECS" => v.codecs = val,
                "RESOLUTION" => v.resolution = val,
                "AUDIO" => v.audio = val,
                "VIDEO-RANGE" => v.video_range = val,
                "HDCP-LEVEL" => v.hdcp_level = val,
                _ => {}
            }
        }
        p.variants.push(v);
    }
    Ok(())
}

/// Go's `time.Parse` with the library's three layouts (`2006-01-02T15:04:05.999999999` followed by `Z0700`,
/// `Z07:00` or `Z07`): does any of them accept `s`?
fn full_time_parse_ok(s: &str) -> bool {
    (0..3).any(|tz| time_ok(s.as_bytes(), tz))
}

fn two(b: &[u8]) -> Option<u32> {
    match b {
        [a, c, ..] if a.is_ascii_digit() && c.is_ascii_digit() => Some(u32::from(a - b'0') * 10 + u32::from(c - b'0')),
        _ => None,
    }
}

fn time_ok(b: &[u8], tz_mode: u8) -> bool {
    if b.len() < 4 || !b[..4].iter().all(u8::is_ascii_digit) {
        return false;
    }
    let year: u32 = std::str::from_utf8(&b[..4]).unwrap_or("0").parse().unwrap_or(0);
    let mut r = &b[4..];
    let take_lit = |c: u8, r: &mut &[u8]| -> bool {
        if r.first() == Some(&c) {
            *r = &r[1..];
            true
        } else {
            false
        }
    };
    if !take_lit(b'-', &mut r) {
        return false;
    }
    let Some(month) = two(r) else { return false };
    r = &r[2..];
    if !(1..=12).contains(&month) {
        return false;
    }
    if !take_lit(b'-', &mut r) {
        return false;
    }
    let Some(day) = two(r) else { return false };
    r = &r[2..];
    if !take_lit(b'T', &mut r) {
        return false;
    }
    // hour: one or two digits
    let hour = match r {
        [a, c, ..] if a.is_ascii_digit() && c.is_ascii_digit() => {
            let h = u32::from(a - b'0') * 10 + u32::from(c - b'0');
            r = &r[2..];
            h
        }
        [a, ..] if a.is_ascii_digit() => {
            let h = u32::from(a - b'0');
            r = &r[1..];
            h
        }
        _ => return false,
    };
    if hour >= 24 {
        return false;
    }
    if !take_lit(b':', &mut r) {
        return false;
    }
    let Some(min) = two(r) else { return false };
    r = &r[2..];
    if min >= 60 {
        return false;
    }
    if !take_lit(b':', &mut r) {
        return false;
    }
    let Some(sec) = two(r) else { return false };
    r = &r[2..];
    if sec >= 60 {
        return false;
    }
    // optional fraction: ',' or '.', then 1..9 digits
    if r.len() >= 2 && (r[0] == b'.' || r[0] == b',') && r[1].is_ascii_digit() {
        let mut n = 1;
        while n <= 9 && n < r.len() && r[n].is_ascii_digit() {
            n += 1;
        }
        r = &r[n..];
    }
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let dim = match month {
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if day < 1 || day > dim {
        return false;
    }
    // zone
    if r.first() == Some(&b'Z') {
        return r.len() == 1;
    }
    let (sign, hh, mm, rest): (u8, &[u8], &[u8], &[u8]) = match tz_mode {
        1 => {
            if r.len() < 6 || r[3] != b':' {
                return false;
            }
            (r[0], &r[1..3], &r[4..6], &r[6..])
        }
        2 => {
            if r.len() < 3 {
                return false;
            }
            (r[0], &r[1..3], b"00", &r[3..])
        }
        _ => {
            if r.len() < 5 {
                return false;
            }
            (r[0], &r[1..3], &r[3..5], &r[5..])
        }
    };
    let (Some(hr), Some(m)) = (two(hh), two(mm)) else {
        return false;
    };
    if hr > 24 || m > 60 {
        return false;
    }
    if sign != b'+' && sign != b'-' {
        return false;
    }
    rest.is_empty()
}

fn last_segment(p: &mut MediaPlaylist) -> Result<&mut Segment> {
    // With no segment yet the library indexes a nil entry and panics, which becomes an error.
    p.segments
        .last_mut()
        .ok_or_else(|| "m3u8: malformed playlist: nil segment".to_string())
}

fn decode_media_line(p: &mut MediaPlaylist, st: &mut State, raw: &str) -> Result<()> {
    let line = go_trim(raw);
    if !st.tag_inf && line.starts_with("#EXTINF:") {
        st.tag_inf = true;
        st.list_type = ListType::Media;
        let Some(sep) = line.find(',') else {
            return err(format!("could not parse: {line:?}"));
        };
        let duration = &line[8..sep];
        if !duration.is_empty() {
            st.duration = parse_float(duration).map_err(|_| "Duration parsing error".to_string())?;
        }
    } else if !line.starts_with('#') {
        if st.tag_inf {
            p.segments.push(Segment {
                uri: line.to_string(),
                duration: st.duration,
                ..Segment::default()
            });
            st.tag_inf = false;
        }
        if st.tag_range {
            if p.segments.is_empty() {
                return err("playlist is empty");
            }
            let (limit, offset) = (st.limit, st.offset);
            let seg = last_segment(p)?;
            seg.limit = limit;
            seg.offset = offset;
            st.tag_range = false;
        }
        if st.tag_scte35 {
            st.tag_scte35 = false;
            if p.segments.is_empty() {
                return err("playlist is empty");
            }
        }
        if st.tag_discontinuity {
            st.tag_discontinuity = false;
            if p.segments.is_empty() {
                return err("playlist is empty");
            }
        }
        if st.tag_pdt && !p.segments.is_empty() {
            st.tag_pdt = false;
        }
        if st.tag_key {
            let key = st.xkey.clone();
            last_segment(p)?.key = Some(key.clone());
            if p.key.is_none() {
                p.key = Some(key);
            }
            st.tag_key = false;
        }
        if st.tag_map {
            let map = st.xmap.clone();
            last_segment(p)?.map = Some(map.clone());
            if p.map.is_none() {
                p.map = Some(map);
            }
            st.tag_map = false;
        }
    } else if line == "#EXTM3U" {
        st.m3u = true;
    } else if line == "#EXT-X-ENDLIST" {
        st.list_type = ListType::Media;
    } else if line.starts_with("#EXT-X-VERSION:") {
        st.list_type = ListType::Media;
        scan_uint8(line, "#EXT-X-VERSION:")?;
    } else if line.starts_with("#EXT-X-TARGETDURATION:") {
        st.list_type = ListType::Media;
        let mut s = Scanner::new(line);
        s.literal("#EXT-X-TARGETDURATION:")
            .and_then(|()| s.float())
            .map_err(|_| "bad TARGETDURATION".to_string())?;
    } else if line.starts_with("#EXT-X-MEDIA-SEQUENCE:") || line.starts_with("#EXT-X-DISCONTINUITY-SEQUENCE:") {
        st.list_type = ListType::Media;
        let prefix = if line.starts_with("#EXT-X-MEDIA-SEQUENCE:") {
            "#EXT-X-MEDIA-SEQUENCE:"
        } else {
            "#EXT-X-DISCONTINUITY-SEQUENCE:"
        };
        let mut s = Scanner::new(line);
        s.literal(prefix)
            .and_then(|()| s.uint(64))
            .map_err(|_| "bad sequence".to_string())?;
    } else if line.starts_with("#EXT-X-PLAYLIST-TYPE:") {
        st.list_type = ListType::Media;
        let mut s = Scanner::new(line);
        s.literal("#EXT-X-PLAYLIST-TYPE:")
            .and_then(|()| s.string().map(|_| ()))
            .map_err(|_| "bad PLAYLIST-TYPE".to_string())?;
    } else if let Some(attrs) = line.strip_prefix("#EXT-X-START:") {
        st.list_type = ListType::Media;
        for (k, v) in params(attrs) {
            if k == "TIME-OFFSET" {
                parse_float(&v).map_err(|_| format!("Invalid TIME-OFFSET: {v}"))?;
            }
        }
    } else if let Some(attrs) = line.strip_prefix("#EXT-X-KEY:") {
        st.list_type = ListType::Media;
        st.xkey = Key::default();
        for (k, v) in params(attrs) {
            match k.as_str() {
                "METHOD" => st.xkey.method = v,
                "URI" => st.xkey.uri = v,
                "KEYFORMAT" => st.xkey.keyformat = v,
                _ => {}
            }
        }
        st.tag_key = true;
    } else if let Some(attrs) = line.strip_prefix("#EXT-X-MAP:") {
        st.list_type = ListType::Media;
        st.xmap = Map::default();
        for (k, v) in params(attrs) {
            match k.as_str() {
                "URI" => st.xmap.uri = v,
                "BYTERANGE" => {
                    let mut s = Scanner::new(&v);
                    let r = s.int().and_then(|a| {
                        s.literal("@")?;
                        Ok((a, s.int()?))
                    });
                    match r {
                        Ok((limit, offset)) => {
                            st.xmap.limit = limit;
                            st.xmap.offset = offset;
                        }
                        Err(_) => return err("Byterange sub-range length value parsing error"),
                    }
                }
                _ => {}
            }
        }
        st.tag_map = true;
    } else if !st.tag_pdt && line.starts_with("#EXT-X-PROGRAM-DATE-TIME:") {
        st.tag_pdt = true;
        st.list_type = ListType::Media;
        if !full_time_parse_ok(&line[25..]) {
            return err("bad PROGRAM-DATE-TIME");
        }
    } else if !st.tag_range && line.starts_with("#EXT-X-BYTERANGE:") {
        st.tag_range = true;
        st.list_type = ListType::Media;
        st.offset = 0;
        let rest = &line[17..];
        let (a, b) = match rest.split_once('@') {
            Some((a, b)) => (a, Some(b)),
            None => (rest, None),
        };
        st.limit = parse_int(a).map_err(|_| "Byterange sub-range length value parsing error".to_string())?;
        if let Some(b) = b {
            st.offset = parse_int(b).map_err(|_| "Byterange sub-range offset value parsing error".to_string())?;
        }
    } else if !st.tag_scte35 && line.starts_with("#EXT-SCTE35:") {
        st.tag_scte35 = true;
        st.list_type = ListType::Media;
        st.scte_syntax = Scte::Scte35;
    } else if !st.tag_scte35 && line.starts_with("#EXT-OATCLS-SCTE35:") {
        st.tag_scte35 = true;
        st.scte_syntax = Scte::Oatcls;
    } else if st.tag_scte35 && st.scte_syntax == Scte::Oatcls && line.starts_with("#EXT-X-CUE-OUT:") {
    } else if !st.tag_scte35 && (line.starts_with("#EXT-X-CUE-OUT-CONT:") || line == "#EXT-X-CUE-IN") {
        st.tag_scte35 = true;
        st.scte_syntax = Scte::Oatcls;
    } else if !st.tag_discontinuity && line.starts_with("#EXT-X-DISCONTINUITY") {
        st.tag_discontinuity = true;
        st.list_type = ListType::Media;
    } else if line.starts_with("#EXT-X-I-FRAMES-ONLY") {
        st.list_type = ListType::Media;
    } else if let Some(r) = wv_tag(line) {
        st.list_type = ListType::Media;
        r?;
    }
    Ok(())
}

/// The Widevine `#WV-` tags: they only matter here for the playlist type they imply and for the errors their
/// `Sscanf` calls (or an out-of-range slice) produce.
fn wv_tag(line: &str) -> Option<Result<()>> {
    const NUM: &[&str] = &[
        "#WV-AUDIO-CHANNELS",
        "#WV-AUDIO-FORMAT",
        "#WV-AUDIO-PROFILE-IDC",
        "#WV-AUDIO-SAMPLE-SIZE",
        "#WV-AUDIO-SAMPLING-FREQUENCY",
        "#WV-VIDEO-FORMAT",
        "#WV-VIDEO-FRAME-RATE",
        "#WV-VIDEO-LEVEL-IDC",
        "#WV-VIDEO-PROFILE-IDC",
    ];
    for tag in NUM {
        if line.starts_with(tag) {
            let mut s = Scanner::new(line);
            let r = s.literal(tag).and_then(|()| s.space()).and_then(|()| s.uint(64));
            return Some(r.map(|_| ()).map_err(|_| format!("bad {tag}")));
        }
    }
    // line[19:] / line[21:] on a line that is too short panics in the library.
    for (tag, from) in [("#WV-CYPHER-VERSION", 19), ("#WV-VIDEO-RESOLUTION", 21)] {
        if line.starts_with(tag) {
            return Some(if line.len() >= from {
                Ok(())
            } else {
                err("slice bounds out of range")
            });
        }
    }
    for tag in ["#WV-ECM", "#WV-VIDEO-SAR"] {
        if line.starts_with(tag) {
            let mut s = Scanner::new(line);
            let r = s
                .literal(tag)
                .and_then(|()| s.space())
                .and_then(|()| s.string().map(|_| ()));
            return Some(r.map_err(|_| format!("bad {tag}")));
        }
    }
    None
}

/// `m3u8.DecodeFrom(r, true)`: detect the playlist type and decode it, strictly.
pub fn decode(body: &str) -> Result<Playlist> {
    let mut master = MasterPlaylist::default();
    let mut media = MediaPlaylist::default();
    let mut st = State {
        m3u: false,
        list_type: ListType::None,
        tag_stream_inf: false,
        alternatives: Vec::new(),
        tag_inf: false,
        duration: 0.0,
        tag_range: false,
        limit: 0,
        offset: 0,
        tag_scte35: false,
        scte_syntax: Scte::None,
        tag_discontinuity: false,
        tag_pdt: false,
        tag_key: false,
        xkey: Key::default(),
        tag_map: false,
        xmap: Map::default(),
    };
    let mut rest = body;
    loop {
        // ReadString('\n'): the line keeps its newline; the final piece may be empty.
        let (line, last) = match rest.find('\n') {
            Some(i) => {
                let l = &rest[..=i];
                rest = &rest[i + 1..];
                (l, false)
            }
            None => (rest, true),
        };
        if !(line.is_empty() || line == "\r") {
            decode_media_master(&mut master, &mut media, &mut st, line)?;
        }
        if last {
            break;
        }
    }
    if !st.m3u {
        return err("#EXTM3U absent");
    }
    match st.list_type {
        ListType::Master => Ok(Playlist::Master(master)),
        ListType::Media => Ok(Playlist::Media(media)),
        ListType::None => err("Can't detect playlist type"),
    }
}

fn decode_media_master(
    master: &mut MasterPlaylist,
    media: &mut MediaPlaylist,
    st: &mut State,
    line: &str,
) -> Result<()> {
    decode_master_line(master, st, line)?;
    decode_media_line(media, st, line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribute_lists_follow_the_librarys_expression() {
        let p = params(r#"URI="a,b",X=1,Y="",Z="unterminated,W=2"#);
        let get = |k: &str| p.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str());
        assert_eq!(get("URI"), Some("a,b"));
        assert_eq!(get("X"), Some("1"));
        assert_eq!(get("Y"), None, "an empty quoted value does not match");
        assert_eq!(get("W"), Some("2"), "scanning resumes after a value that failed");
    }

    /// Go `TestDecodeFromMalformedMapDoesNotPanic`: the upstream decoder nil-derefs on this input.
    #[test]
    fn a_malformed_map_is_an_error_not_a_panic() {
        assert!(decode("#EXT-X-MAP:0\n0").is_err());
    }

    /// Go `TestDecodeFromValid`.
    #[test]
    fn decodes_a_valid_playlist() {
        let pl = decode("#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\na.mp4\n#EXT-X-ENDLIST\n").unwrap();
        assert!(matches!(pl, Playlist::Media(m) if m.segments.len() == 1));
    }

    #[test]
    fn time_layouts() {
        for ok in [
            "2024-01-02T03:04:05Z",
            "2024-01-02T03:04:05.123+01:00",
            "2024-01-02T03:04:05+0100",
            "2024-01-02T03:04:05+01",
        ] {
            assert!(full_time_parse_ok(ok), "{ok}");
        }
        for bad in [
            "2024-13-02T03:04:05Z",
            "2024-02-30T03:04:05Z",
            "2024-01-02T03:04:60Z",
            "",
            "x",
        ] {
            assert!(!full_time_parse_ok(bad), "{bad}");
        }
    }
}
