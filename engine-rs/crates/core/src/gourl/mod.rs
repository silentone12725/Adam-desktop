//! A port of Go's `net/url` (parse, resolve, `String`) and the `net/netip` IPv6 parser it calls.
//!
//! The engine hands URLs from Apple's playlists to Go's resolver, and the result is compared byte for byte
//! with later requests and cache keys, so the WHATWG `url` crate (which normalises differently) is not used.
//! Fields are byte strings because Go strings are: `%ff` in a path unescapes to a lone byte, and only
//! `String()` (which escapes it again) is ever shown.
//!
//! A Go string can hold bytes that are not UTF-8 and a Rust `String` cannot, so such a byte `b` travels as the
//! character U+10F700+`b` (see [`bytes_to_string`] and [`string_to_bytes`]). Input made of valid UTF-8 never
//! sees the mapping, except that a real character in U+10F780..U+10F7FF would be read as a byte.

mod table;

use std::borrow::Cow;

use table::TABLE;

type B = Vec<u8>;

const MARK_BASE: u32 = 0x10F700;

/// A byte string as a Rust string: valid UTF-8 as it is, each byte that is not part of a valid sequence as
/// U+10F700+byte.
pub fn bytes_to_string(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len());
    let mut rest = b;
    loop {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                out.push_str(s);
                return out;
            }
            Err(e) => {
                let (good, bad) = rest.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(good).unwrap_or(""));
                let n = e.error_len().unwrap_or(bad.len());
                for &c in &bad[..n] {
                    out.push(char::from_u32(MARK_BASE + u32::from(c)).unwrap_or('\u{fffd}'));
                }
                rest = &bad[n..];
            }
        }
    }
}

/// The inverse of [`bytes_to_string`].
pub fn string_to_bytes(s: &str) -> Cow<'_, [u8]> {
    if !s
        .chars()
        .any(|c| (MARK_BASE + 0x80..=MARK_BASE + 0xFF).contains(&(c as u32)))
    {
        return Cow::Borrowed(s.as_bytes());
    }
    let mut out = Vec::with_capacity(s.len());
    let mut buf = [0u8; 4];
    for c in s.chars() {
        let v = c as u32;
        if (MARK_BASE + 0x80..=MARK_BASE + 0xFF).contains(&v) {
            out.push((v - MARK_BASE) as u8);
        } else {
            out.extend(c.encode_utf8(&mut buf).as_bytes());
        }
    }
    Cow::Owned(out)
}

const PATH: u8 = 1;
const HOST: u8 = 4;
const ZONE: u8 = 8;
const USER_PASSWORD: u8 = 16;
const QUERY_COMPONENT: u8 = 32;
const FRAGMENT: u8 = 64;
const HEX: u8 = 128;

/// A `net/url` parse error. The text is Go's wording, without the `parse "<url>":` prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlError(pub String);

impl std::fmt::Display for UrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UrlError {}

fn err<T>(s: impl Into<String>) -> Result<T, UrlError> {
    Err(UrlError(s.into()))
}

fn should_escape(c: u8, mode: u8) -> bool {
    TABLE[c as usize] & mode == 0
}

fn ishex(c: u8) -> bool {
    TABLE[c as usize] & HEX != 0
}

fn unhex(c: u8) -> u8 {
    9 * (c >> 6) + (c & 15)
}

fn unescape(s: &[u8], mode: u8) -> Result<B, UrlError> {
    let mut n = 0;
    let mut has_plus = false;
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'%' => {
                n += 1;
                if i + 2 >= s.len() || !ishex(s[i + 1]) || !ishex(s[i + 2]) {
                    let rest = &s[i..];
                    let rest = &rest[..rest.len().min(3)];
                    return err(format!("invalid URL escape {}", quote(rest)));
                }
                if mode == HOST && unhex(s[i + 1]) < 8 && &s[i..i + 3] != b"%25" {
                    return err(format!("invalid URL escape {}", quote(&s[i..i + 3])));
                }
                if mode == ZONE {
                    let v = unhex(s[i + 1]) << 4 | unhex(s[i + 2]);
                    if &s[i..i + 3] != b"%25" && v != b' ' && should_escape(v, HOST) {
                        return err(format!("invalid URL escape {}", quote(&s[i..i + 3])));
                    }
                }
                i += 3;
            }
            b'+' => {
                has_plus = mode == QUERY_COMPONENT;
                i += 1;
            }
            c => {
                if (mode == HOST || mode == ZONE) && c < 0x80 && should_escape(c, mode) {
                    return err(format!("invalid character {} in host name", quote(&[c])));
                }
                i += 1;
            }
        }
    }
    if n == 0 && !has_plus {
        return Ok(s.to_vec());
    }
    let plus = if mode == QUERY_COMPONENT { b' ' } else { b'+' };
    let mut t = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'%' => {
                t.push(unhex(s[i + 1]) << 4 | unhex(s[i + 2]));
                i += 3;
            }
            b'+' => {
                t.push(plus);
                i += 1;
            }
            c => {
                t.push(c);
                i += 1;
            }
        }
    }
    Ok(t)
}

/// Go's `strconv.Quote` for the few bytes an escape error shows (printable ASCII, else `\x..`).
fn quote(b: &[u8]) -> String {
    let mut out = String::from("\"");
    for &c in b {
        match c {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(c as char),
            _ => out.push_str(&format!("\\x{c:02x}")),
        }
    }
    out.push('"');
    out
}

const UPPERHEX: &[u8; 16] = b"0123456789ABCDEF";

fn escape(s: &[u8], mode: u8) -> B {
    let mut t = Vec::with_capacity(s.len());
    for &c in s {
        if c == b' ' && mode == QUERY_COMPONENT {
            t.push(b'+');
        } else if should_escape(c, mode) {
            t.push(b'%');
            t.push(UPPERHEX[(c >> 4) as usize]);
            t.push(UPPERHEX[(c & 15) as usize]);
        } else {
            t.push(c);
        }
    }
    t
}

/// Go's `url.PathEscape`: escapes `s` to sit in one path segment (`/`, `;`, `,` and `?` are escaped too).
pub fn path_escape(s: &str) -> String {
    let src = string_to_bytes(s);
    let mut t = Vec::with_capacity(src.len());
    for &c in src.iter() {
        let keep = c.is_ascii_alphanumeric()
            || matches!(c, b'-' | b'_' | b'.' | b'~' | b'$' | b'&' | b'+' | b':' | b'=' | b'@');
        if keep {
            t.push(c);
        } else {
            t.push(b'%');
            t.push(UPPERHEX[(c >> 4) as usize]);
            t.push(UPPERHEX[(c & 15) as usize]);
        }
    }
    bytes_to_string(&t)
}

/// Go's `url.QueryEscape`.
pub fn query_escape(s: &str) -> String {
    bytes_to_string(&escape(&string_to_bytes(s), QUERY_COMPONENT))
}

/// Go's `url.QueryUnescape`.
pub fn query_unescape(s: &str) -> Result<String, UrlError> {
    Ok(bytes_to_string(&unescape(&string_to_bytes(s), QUERY_COMPONENT)?))
}

/// Go's `url.PathUnescape`: `%XX` escapes decoded, a `+` left as it is.
pub fn path_unescape(s: &str) -> Result<String, UrlError> {
    Ok(bytes_to_string(&unescape(&string_to_bytes(s), PATH)?))
}

/// Go's `url.Values`: a key's values in the order they were added; `encode` sorts by key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Values(std::collections::BTreeMap<String, Vec<String>>);

impl Values {
    pub fn new() -> Values {
        Values::default()
    }

    /// `Values.Set`: replaces the key's values.
    pub fn set(&mut self, key: &str, value: &str) {
        self.0.insert(key.to_string(), vec![value.to_string()]);
    }

    /// `Values.Add`.
    pub fn add(&mut self, key: &str, value: &str) {
        self.0.entry(key.to_string()).or_default().push(value.to_string());
    }

    /// `Values.Get`: the first value, or "".
    pub fn get(&self, key: &str) -> String {
        self.0.get(key).and_then(|v| v.first()).cloned().unwrap_or_default()
    }

    /// `Values.Encode`: `key=value` pairs in key order, joined by `&`.
    pub fn encode(&self) -> String {
        let mut out = String::new();
        for (k, vs) in &self.0 {
            let ke = query_escape(k);
            for v in vs {
                if !out.is_empty() {
                    out.push('&');
                }
                out.push_str(&ke);
                out.push('=');
                out.push_str(&query_escape(v));
            }
        }
        out
    }
}

/// Go's `url.ParseQuery` with the error dropped, as `URL.Query()` does: a pair with a `;`, or with a bad escape,
/// is skipped and the rest is kept.
pub fn parse_query(query: &str) -> Values {
    let mut v = Values::new();
    for pair in query.split('&') {
        if pair.is_empty() || pair.contains(';') {
            continue;
        }
        let (k, val) = pair.split_once('=').unwrap_or((pair, ""));
        let (Ok(k), Ok(val)) = (query_unescape(k), query_unescape(val)) else {
            continue;
        };
        v.add(&k, &val);
    }
    v
}

/// A URL's user information.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Userinfo {
    username: B,
    password: B,
    password_set: bool,
}

impl Userinfo {
    fn encoded(&self) -> B {
        let mut s = escape(&self.username, USER_PASSWORD);
        if self.password_set {
            s.push(b':');
            s.extend(escape(&self.password, USER_PASSWORD));
        }
        s
    }
}

/// A parsed URL reference, field for field as Go's `url.URL`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Url {
    scheme: B,
    opaque: B,
    user: Option<Userinfo>,
    host: B,
    path: B,
    fragment: B,
    raw_query: B,
    raw_path: B,
    raw_fragment: B,
    force_query: bool,
    omit_host: bool,
}

fn find(s: &[u8], b: u8) -> Option<usize> {
    s.iter().position(|&c| c == b)
}

fn contains_ctl(s: &[u8]) -> bool {
    s.iter().any(|&b| b < b' ' || b == 0x7f)
}

fn get_scheme(raw: &[u8]) -> Result<(&[u8], &[u8]), UrlError> {
    for (i, &c) in raw.iter().enumerate() {
        match c {
            b'a'..=b'z' | b'A'..=b'Z' => {}
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                if i == 0 {
                    return Ok((b"", raw));
                }
            }
            b':' => {
                if i == 0 {
                    return err("missing protocol scheme");
                }
                return Ok((&raw[..i], &raw[i + 1..]));
            }
            _ => return Ok((b"", raw)),
        }
    }
    Ok((b"", raw))
}

/// Go's `url.Parse`.
pub fn parse(raw: &str) -> Result<Url, UrlError> {
    let raw = &*string_to_bytes(raw);
    let (u, frag) = match find(raw, b'#') {
        Some(i) => (&raw[..i], &raw[i + 1..]),
        None => (raw, &raw[raw.len()..]),
    };
    let mut url = parse_inner(u)?;
    if frag.is_empty() {
        return Ok(url);
    }
    url.set_fragment(frag)?;
    Ok(url)
}

fn parse_inner(raw: &[u8]) -> Result<Url, UrlError> {
    if contains_ctl(raw) {
        return err("net/url: invalid control character in URL");
    }
    let mut url = Url::default();
    if raw == b"*" {
        url.path = b"*".to_vec();
        return Ok(url);
    }
    let (scheme, mut rest) = get_scheme(raw)?;
    url.scheme = scheme.to_ascii_lowercase();

    if rest.ends_with(b"?") && rest.iter().filter(|&&c| c == b'?').count() == 1 {
        url.force_query = true;
        rest = &rest[..rest.len() - 1];
    } else if let Some(i) = find(rest, b'?') {
        url.raw_query = rest[i + 1..].to_vec();
        rest = &rest[..i];
    }

    if !rest.starts_with(b"/") {
        if !url.scheme.is_empty() {
            url.opaque = rest.to_vec();
            return Ok(url);
        }
        let seg = match find(rest, b'/') {
            Some(i) => &rest[..i],
            None => rest,
        };
        if seg.contains(&b':') {
            return err("first path segment in URL cannot contain colon");
        }
    }

    if (!url.scheme.is_empty() || !rest.starts_with(b"///")) && rest.starts_with(b"//") {
        let mut authority = &rest[2..];
        rest = b"";
        if let Some(i) = find(authority, b'/') {
            rest = &authority[i..];
            authority = &authority[..i];
        }
        let (user, host) = parse_authority(&url.scheme, authority)?;
        url.user = user;
        url.host = host;
    } else if !url.scheme.is_empty() && rest.starts_with(b"/") {
        url.omit_host = true;
    }
    url.set_path(rest)?;
    Ok(url)
}

fn parse_authority(scheme: &[u8], authority: &[u8]) -> Result<(Option<Userinfo>, B), UrlError> {
    let i = authority.iter().rposition(|&c| c == b'@');
    let host = parse_host(scheme, &authority[i.map_or(0, |i| i + 1)..])?;
    let Some(i) = i else {
        return Ok((None, host));
    };
    let userinfo = &authority[..i];
    if !valid_userinfo(userinfo) {
        return err("net/url: invalid userinfo");
    }
    let user = if !userinfo.contains(&b':') {
        Userinfo {
            username: unescape(userinfo, USER_PASSWORD)?,
            password: B::new(),
            password_set: false,
        }
    } else {
        let c = find(userinfo, b':').unwrap_or(0);
        Userinfo {
            username: unescape(&userinfo[..c], USER_PASSWORD)?,
            password: unescape(&userinfo[c + 1..], USER_PASSWORD)?,
            password_set: true,
        }
    };
    Ok((Some(user), host))
}

fn parse_host(scheme: &[u8], host: &[u8]) -> Result<B, UrlError> {
    if let Some(open) = host.iter().rposition(|&c| c == b'[') {
        if open > 0 {
            return err("invalid IP-literal");
        }
        let Some(close) = host.iter().rposition(|&c| c == b']') else {
            return err("missing ']' in host");
        };
        let colon_port = &host[close + 1..];
        if !valid_optional_port(colon_port) {
            return err(format!("invalid port {} after host", quote(colon_port)));
        }
        let unescaped_colon_port = unescape(colon_port, HOST)?;
        let hostname = &host[open + 1..close];
        let unescaped = match hostname.windows(3).position(|w| w == b"%25") {
            Some(z) => {
                let mut h = unescape(&hostname[..z], HOST)?;
                h.extend(unescape(&hostname[z..], ZONE)?);
                h
            }
            None => unescape(hostname, HOST)?,
        };
        match parse_addr(&unescaped) {
            AddrKind::V6 => {}
            AddrKind::V4 => return err("invalid IP-literal"),
            AddrKind::Invalid(m) => return err(format!("invalid host: {m}")),
        }
        let mut out = vec![b'['];
        out.extend(unescaped);
        out.push(b']');
        out.extend(unescaped_colon_port);
        return Ok(out);
    } else if let Some(first) = find(host, b':') {
        let last = host.iter().rposition(|&c| c == b':').unwrap_or(first);
        // With GODEBUG urlstrictcolons at its default, http and https take the first colon (so a second one is
        // an invalid port); every other scheme, and a URL with no scheme, takes the last.
        let i = if last != first && scheme != b"http" && scheme != b"https" {
            last
        } else {
            first
        };
        let colon_port = &host[i..];
        if !valid_optional_port(colon_port) {
            return err(format!("invalid port {} after host", quote(colon_port)));
        }
    }
    unescape(host, HOST)
}

fn valid_optional_port(port: &[u8]) -> bool {
    match port.split_first() {
        None => true,
        Some((b':', rest)) => rest.iter().all(u8::is_ascii_digit),
        Some(_) => false,
    }
}

fn valid_userinfo(s: &[u8]) -> bool {
    let Ok(s) = std::str::from_utf8(s) else {
        return false;
    };
    s.chars().all(|r| {
        r.is_ascii_alphanumeric()
            || matches!(
                r,
                '-' | '.'
                    | '_'
                    | ':'
                    | '~'
                    | '!'
                    | '$'
                    | '&'
                    | '\''
                    | '('
                    | ')'
                    | '*'
                    | '+'
                    | ','
                    | ';'
                    | '='
                    | '%'
                    | '@'
            )
    })
}

fn valid_encoded(s: &[u8], mode: u8) -> bool {
    s.iter().all(|&c| match c {
        b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=' | b':' | b'@' | b'[' | b']'
        | b'%' => true,
        c => !should_escape(c, mode),
    })
}

impl Url {
    fn set_path(&mut self, p: &[u8]) -> Result<(), UrlError> {
        let path = unescape(p, PATH)?;
        self.raw_path = if escape(&path, PATH) == p { B::new() } else { p.to_vec() };
        self.path = path;
        Ok(())
    }

    fn set_fragment(&mut self, f: &[u8]) -> Result<(), UrlError> {
        let frag = unescape(f, FRAGMENT)?;
        self.raw_fragment = if escape(&frag, FRAGMENT) == f {
            B::new()
        } else {
            f.to_vec()
        };
        self.fragment = frag;
        Ok(())
    }

    fn escaped_path(&self) -> B {
        if !self.raw_path.is_empty()
            && valid_encoded(&self.raw_path, PATH)
            && unescape(&self.raw_path, PATH).is_ok_and(|p| p == self.path)
        {
            return self.raw_path.clone();
        }
        if self.path == b"*" {
            return self.path.clone();
        }
        escape(&self.path, PATH)
    }

    fn escaped_fragment(&self) -> B {
        if !self.raw_fragment.is_empty()
            && valid_encoded(&self.raw_fragment, FRAGMENT)
            && unescape(&self.raw_fragment, FRAGMENT).is_ok_and(|f| f == self.fragment)
        {
            return self.raw_fragment.clone();
        }
        escape(&self.fragment, FRAGMENT)
    }

    /// Go's `URL.String`.
    pub fn string(&self) -> String {
        let mut buf: B = Vec::new();
        if !self.scheme.is_empty() {
            buf.extend(&self.scheme);
            buf.push(b':');
        }
        if !self.opaque.is_empty() {
            buf.extend(&self.opaque);
        } else {
            if (!self.scheme.is_empty() || !self.host.is_empty() || self.user.is_some())
                && !(self.omit_host && self.host.is_empty() && self.user.is_none())
            {
                if !self.host.is_empty() || !self.path.is_empty() || self.user.is_some() {
                    buf.extend(b"//");
                }
                if let Some(ui) = &self.user {
                    buf.extend(ui.encoded());
                    buf.push(b'@');
                }
                if !self.host.is_empty() {
                    buf.extend(escape(&self.host, HOST));
                }
            }
            let mut path = self.escaped_path();
            if self.omit_host && self.host.is_empty() && self.user.is_none() && path.starts_with(b"//") {
                buf.extend(b"%2F");
                path.remove(0);
            }
            if !path.is_empty() && path[0] != b'/' && !self.host.is_empty() {
                buf.push(b'/');
            }
            if buf.is_empty() {
                let seg = match find(&path, b'/') {
                    Some(i) => &path[..i],
                    None => &path[..],
                };
                if seg.contains(&b':') {
                    buf.extend(b"./");
                }
            }
            buf.extend(path);
        }
        if self.force_query || !self.raw_query.is_empty() {
            buf.push(b'?');
            buf.extend(&self.raw_query);
        }
        if !self.fragment.is_empty() {
            buf.push(b'#');
            buf.extend(self.escaped_fragment());
        }
        bytes_to_string(&buf)
    }

    /// The scheme, lower case.
    pub fn scheme(&self) -> String {
        bytes_to_string(&self.scheme)
    }

    /// The host with its port, as Go's `URL.Host` holds it.
    pub fn host(&self) -> String {
        bytes_to_string(&self.host)
    }

    /// `URL.RawQuery`.
    pub fn raw_query(&self) -> String {
        bytes_to_string(&self.raw_query)
    }

    /// Sets `URL.RawQuery` (and clears `ForceQuery`'s effect only through a non-empty query, as Go does).
    pub fn set_raw_query(&mut self, q: &str) {
        self.raw_query = string_to_bytes(q).into_owned();
    }

    /// The decoded path (Go's `URL.Path`).
    pub fn path(&self) -> String {
        bytes_to_string(&self.path)
    }

    /// The URL with its query, fragment and credentials removed, as `safehttp.RedactURL` shows it.
    pub fn without_query_fragment_user(&self) -> Url {
        let mut u = self.clone();
        u.raw_query.clear();
        u.fragment.clear();
        u.raw_fragment.clear();
        u.user = None;
        u
    }

    /// Go's `URL.Parse`: resolves `reference` against this URL.
    pub fn parse(&self, reference: &str) -> Result<Url, UrlError> {
        Ok(self.resolve_reference(&parse(reference)?))
    }

    /// Go's `URL.ResolveReference`.
    pub fn resolve_reference(&self, r: &Url) -> Url {
        let mut url = r.clone();
        if r.scheme.is_empty() {
            url.scheme = self.scheme.clone();
        }
        if !r.scheme.is_empty() || !r.host.is_empty() || r.user.is_some() {
            let _ = url.set_path(&resolve_path(&r.escaped_path(), b""));
            return url;
        }
        if !r.opaque.is_empty() {
            url.user = None;
            url.host.clear();
            url.path.clear();
            return url;
        }
        if r.path.is_empty() && !r.force_query && r.raw_query.is_empty() {
            url.raw_query = self.raw_query.clone();
            if r.fragment.is_empty() {
                url.fragment = self.fragment.clone();
                url.raw_fragment = self.raw_fragment.clone();
            }
        }
        if r.path.is_empty() && !self.opaque.is_empty() {
            url.opaque = self.opaque.clone();
            url.user = None;
            url.host.clear();
            url.path.clear();
            return url;
        }
        url.host = self.host.clone();
        url.user = self.user.clone();
        let _ = url.set_path(&resolve_path(&self.escaped_path(), &r.escaped_path()));
        url
    }
}

fn resolve_path(base: &[u8], reference: &[u8]) -> B {
    let full: B = if reference.is_empty() {
        base.to_vec()
    } else if reference[0] != b'/' {
        let i = base.iter().rposition(|&c| c == b'/').map_or(0, |i| i + 1);
        let mut f = base[..i].to_vec();
        f.extend(reference);
        f
    } else {
        reference.to_vec()
    };
    if full.is_empty() {
        return B::new();
    }
    let mut dst: B = vec![b'/'];
    let mut remaining: &[u8] = &full;
    let mut elem: &[u8];
    let mut first = true;
    loop {
        let found;
        match find(remaining, b'/') {
            Some(i) => {
                elem = &remaining[..i];
                remaining = &remaining[i + 1..];
                found = true;
            }
            None => {
                elem = remaining;
                remaining = b"";
                found = false;
            }
        }
        match elem {
            b"." => first = false,
            b".." => {
                match dst[1..].iter().rposition(|&c| c == b'/') {
                    Some(i) => dst.truncate(i + 1),
                    None => dst.truncate(1),
                }
                first = dst.len() == 1;
            }
            _ => {
                if !first {
                    dst.push(b'/');
                }
                dst.extend(elem);
                first = false;
            }
        }
        if !found {
            break;
        }
    }
    if elem == b"." || elem == b".." {
        dst.push(b'/');
    }
    if dst.len() > 1 && dst[1] == b'/' {
        return dst[1..].to_vec();
    }
    dst
}

// ── net/netip.ParseAddr, as far as net/url needs it ─────────────────────────────────────────────

enum AddrKind {
    V4,
    V6,
    Invalid(String),
}

fn parse_addr(s: &[u8]) -> AddrKind {
    for &c in s {
        match c {
            b'.' => {
                return match parse_ipv4_fields(s) {
                    Ok(_) => AddrKind::V4,
                    Err(m) => AddrKind::Invalid(m),
                };
            }
            b':' => return parse_ipv6(s),
            b'%' => return AddrKind::Invalid("missing IPv6 address".into()),
            _ => {}
        }
    }
    AddrKind::Invalid("unable to parse IP".into())
}

fn parse_ipv4_fields(s: &[u8]) -> Result<[u8; 4], String> {
    let mut fields = [0u8; 4];
    let (mut val, mut pos, mut dig_len) = (0u32, 0usize, 0usize);
    for (i, &c) in s.iter().enumerate() {
        if c.is_ascii_digit() {
            if dig_len == 1 && val == 0 {
                return Err("IPv4 field has octet with leading zero".into());
            }
            val = val * 10 + u32::from(c - b'0');
            dig_len += 1;
            if val > 255 {
                return Err("IPv4 field has value >255".into());
            }
        } else if c == b'.' {
            if i == 0 || i == s.len() - 1 || s[i - 1] == b'.' {
                return Err("IPv4 field must have at least one digit".into());
            }
            if pos == 3 {
                return Err("IPv4 address too long".into());
            }
            fields[pos] = val as u8;
            pos += 1;
            val = 0;
            dig_len = 0;
        } else {
            return Err("unexpected character".into());
        }
    }
    if pos < 3 {
        return Err("IPv4 address too short".into());
    }
    fields[3] = val as u8;
    Ok(fields)
}

fn parse_ipv6(input: &[u8]) -> AddrKind {
    use AddrKind::Invalid;
    let mut s = input;
    let mut zone: &[u8] = b"";
    if let Some(i) = find(s, b'%') {
        zone = &s[i + 1..];
        s = &s[..i];
        if zone.is_empty() {
            return Invalid("zone must be a non-empty string".into());
        }
    }
    let mut ip = [0u8; 16];
    let mut ellipsis: isize = -1;
    if s.len() >= 2 && s[0] == b':' && s[1] == b':' {
        ellipsis = 0;
        s = &s[2..];
        if s.is_empty() {
            return AddrKind::V6;
        }
    }
    let mut i = 0usize;
    while i < 16 {
        let mut off = 0;
        let mut acc = 0u32;
        while off < s.len() {
            let c = s[off];
            let d = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => break,
            };
            acc = (acc << 4) + u32::from(d);
            if off > 3 {
                return Invalid("each group must have 4 or less digits".into());
            }
            if acc > 0xffff {
                return Invalid("IPv6 field has value >=2^16".into());
            }
            off += 1;
        }
        if off == 0 {
            return Invalid("each colon-separated field must have at least one digit".into());
        }
        if off < s.len() && s[off] == b'.' {
            if ellipsis < 0 && i != 12 {
                return Invalid("embedded IPv4 address must replace the final 2 fields of the address".into());
            }
            if i + 4 > 16 {
                return Invalid("too many hex fields to fit an embedded IPv4 at the end of the address".into());
            }
            if let Err(m) = parse_ipv4_fields(s) {
                return Invalid(m);
            }
            s = b"";
            i += 4;
            break;
        }
        ip[i] = (acc >> 8) as u8;
        ip[i + 1] = acc as u8;
        i += 2;
        s = &s[off..];
        if s.is_empty() {
            break;
        }
        if s[0] != b':' {
            return Invalid("unexpected character, want colon".into());
        } else if s.len() == 1 {
            return Invalid("colon must be followed by more characters".into());
        }
        s = &s[1..];
        if s[0] == b':' {
            if ellipsis >= 0 {
                return Invalid("multiple :: in address".into());
            }
            ellipsis = i as isize;
            s = &s[1..];
            if s.is_empty() {
                break;
            }
        }
    }
    if !s.is_empty() {
        return Invalid("trailing garbage after address".into());
    }
    if i < 16 {
        if ellipsis < 0 {
            return Invalid("address string too short".into());
        }
    } else if ellipsis >= 0 {
        return Invalid("the :: must expand to at least one field of zeros".into());
    }
    let _ = (ip, zone);
    AddrKind::V6
}

#[cfg(test)]
mod tests;
