//! A JSON reader that behaves like Go's `json.Unmarshal` where the engine depends on it: the whole input is checked
//! first with the scanner's own rules and messages (any error means nothing is decoded), strings are unquoted as Go
//! does (an invalid UTF-8 byte or a lone surrogate becomes U+FFFD), numbers are only checked, and object keys are
//! matched to struct fields exactly or, failing that, case-insensitively.

use std::fmt;

use crate::goquote::{is_print, quote_bytes, quote_rune};

/// Go's `maxNestingDepth`.
const MAX_DEPTH: usize = 10_000;

/// `*json.SyntaxError`: the message is Go's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError(pub String);

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SyntaxError {}

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    /// The number as written.
    Number(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

/// Dropping a deeply nested document must not recurse once per level (the scanner allows 10,000 levels, which
/// overflows a Windows thread stack), so the children are taken apart with a loop.
impl Drop for Json {
    fn drop(&mut self) {
        let mut stack: Vec<Json> = Vec::new();
        let take = |j: &mut Json, stack: &mut Vec<Json>| match j {
            Json::Arr(v) => stack.extend(std::mem::take(v)),
            Json::Obj(m) => stack.extend(std::mem::take(m).into_iter().map(|(_, v)| v)),
            _ => {}
        };
        take(self, &mut stack);
        while let Some(mut j) = stack.pop() {
            take(&mut j, &mut stack);
        }
    }
}

/// The JSON kinds a struct field can be filled from.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Arr,
    Obj,
    Str,
}

// ---------------------------------------------------------------------------------------------------------------
// The scanner: a port of encoding/json's state machine, for its error messages.

#[derive(Clone, Copy, PartialEq)]
enum St {
    BeginValue,
    BeginValueOrEmpty,
    BeginStringOrEmpty,
    BeginString,
    EndValue,
    EndTop,
    InString,
    InStringEsc,
    /// The bytes read after `\u`.
    InStringEscU([u8; 4], u8),
    Neg,
    S0,
    S1,
    Dot,
    Dot0,
    E,
    ESign,
    E0,
    Lit(&'static [u8], usize, &'static str),
    Error,
}

#[derive(Clone, Copy, PartialEq)]
enum Ps {
    ObjectKey,
    ObjectValue,
    ArrayValue,
}

/// The character that starts at `b[0]`, as `jsonwire.QuoteRune` shows it: a quoted rune, or `'\xNN'` for an
/// invalid byte.
fn quote_char_at(b: &[u8]) -> String {
    let (c, n) = decode_rune(b);
    if c == '\u{FFFD}' && n == 1 {
        format!("'\\x{:x}'", b[0])
    } else {
        quote_rune(c)
    }
}

/// `jsonwire.InvalidTextError`'s text for `what`: one rune is shown as a quoted rune, text with a backquote, space, or
/// unprintable rune as a quoted string, anything else in backquotes.
fn invalid_text(what: &[u8]) -> String {
    let mut runes = 0;
    let mut need_escape = false;
    let mut i = 0;
    while i < what.len() {
        let (c, n) = decode_rune(&what[i..]);
        runes += 1;
        need_escape |= c == '`' || c == '\u{FFFD}' || c.is_whitespace() || !is_print(c);
        i += n;
    }
    if runes == 1 {
        let (c, n) = decode_rune(what);
        return if c == '\u{FFFD}' && n == 1 {
            format!("'\\x{:x}'", what[0])
        } else {
            quote_rune(c)
        };
    }
    if need_escape {
        quote_bytes(what)
    } else {
        format!("`{}`", String::from_utf8_lossy(what))
    }
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

/// The scanner state.
struct Scanner {
    st: St,
    stack: Vec<Ps>,
    end_top: bool,
    /// A complete message (escape errors).
    err: Option<String>,
    /// The context of an "invalid character" error.
    fail_context: Option<String>,
}

impl Scanner {
    /// An error at the byte just read: the message names the whole character that starts there, which only the
    /// caller, holding the input, can show.
    fn fail(&mut self, _c: u8, context: &str) {
        self.st = St::Error;
        self.fail_context = Some(context.to_string());
    }

    fn push(&mut self, c: u8, ps: Ps) {
        self.stack.push(ps);
        if self.stack.len() > MAX_DEPTH {
            self.fail(c, "exceeded max depth");
        }
    }

    fn pop(&mut self) {
        self.stack.pop();
        if self.stack.is_empty() {
            self.st = St::EndTop;
            self.end_top = true;
        } else {
            self.st = St::EndValue;
        }
    }

    fn end_value(&mut self, c: u8) {
        let Some(&ps) = self.stack.last() else {
            self.st = St::EndTop;
            self.end_top = true;
            return self.end_top_step(c);
        };
        if is_space(c) {
            self.st = St::EndValue;
            return;
        }
        let n = self.stack.len();
        match ps {
            Ps::ObjectKey => {
                if c == b':' {
                    self.stack[n - 1] = Ps::ObjectValue;
                    self.st = St::BeginValue;
                } else {
                    self.fail(c, "after object key");
                }
            }
            Ps::ObjectValue => match c {
                b',' => {
                    self.stack[n - 1] = Ps::ObjectKey;
                    self.st = St::BeginString;
                }
                b'}' => self.pop(),
                _ => self.fail(c, "after object key:value pair"),
            },
            Ps::ArrayValue => match c {
                b',' => self.st = St::BeginValue,
                b']' => self.pop(),
                _ => self.fail(c, "after array element"),
            },
        }
    }

    fn end_top_step(&mut self, c: u8) {
        if !is_space(c) {
            // Go complains about the non-space byte on the next call; the message is the same
            self.fail(c, "after top-level value");
        }
    }

    fn begin_value(&mut self, c: u8) {
        if is_space(c) {
            return;
        }
        match c {
            b'{' => {
                self.st = St::BeginStringOrEmpty;
                self.push(c, Ps::ObjectKey);
            }
            b'[' => {
                self.st = St::BeginValueOrEmpty;
                self.push(c, Ps::ArrayValue);
            }
            b'"' => self.st = St::InString,
            b'-' => self.st = St::Neg,
            b'0' => self.st = St::S0,
            b't' => self.st = St::Lit(b"true", 1, "in literal true (expecting '"),
            b'f' => self.st = St::Lit(b"false", 1, "in literal false (expecting '"),
            b'n' => self.st = St::Lit(b"null", 1, "in literal null (expecting '"),
            b'1'..=b'9' => self.st = St::S1,
            _ => self.fail(c, "looking for beginning of value"),
        }
    }

    fn step(&mut self, c: u8) {
        match self.st {
            St::BeginValue => self.begin_value(c),
            St::BeginValueOrEmpty => {
                if is_space(c) {
                } else if c == b']' {
                    self.end_value(c);
                } else {
                    self.begin_value(c);
                }
            }
            St::BeginStringOrEmpty => {
                if is_space(c) {
                } else if c == b'}' {
                    let n = self.stack.len();
                    self.stack[n - 1] = Ps::ObjectValue;
                    self.end_value(c);
                } else {
                    self.begin_string(c);
                }
            }
            St::BeginString => self.begin_string(c),
            St::EndValue => self.end_value(c),
            St::EndTop => self.end_top_step(c),
            St::InString => match c {
                b'"' => self.st = St::EndValue,
                b'\\' => self.st = St::InStringEsc,
                c if c < 0x20 => self.fail(c, "in string"),
                _ => {}
            },
            St::InStringEsc => match c {
                b'b' | b'f' | b'n' | b'r' | b't' | b'\\' | b'/' | b'"' => self.st = St::InString,
                b'u' => self.st = St::InStringEscU([0; 4], 0),
                _ => {
                    self.st = St::Error;
                    self.err = Some(format!(
                        "invalid escape sequence {} in string",
                        invalid_text(&[b'\\', c])
                    ));
                }
            },
            St::InStringEscU(mut buf, n) => {
                // all four bytes are read before the escape is judged
                buf[n as usize] = c;
                if n < 3 {
                    self.st = St::InStringEscU(buf, n + 1);
                } else if buf.iter().all(u8::is_ascii_hexdigit) {
                    self.st = St::InString;
                } else {
                    self.st = St::Error;
                    let mut text = b"\\u".to_vec();
                    text.extend_from_slice(&buf);
                    self.err = Some(format!("invalid escape sequence {} in string", invalid_text(&text)));
                }
            }
            St::Neg => match c {
                b'0' => self.st = St::S0,
                b'1'..=b'9' => self.st = St::S1,
                _ => self.fail(c, "in numeric literal"),
            },
            St::S1 if c.is_ascii_digit() => {}
            St::S1 | St::S0 => match c {
                b'.' => self.st = St::Dot,
                b'e' | b'E' => self.st = St::E,
                _ => self.end_value(c),
            },
            St::Dot => {
                if c.is_ascii_digit() {
                    self.st = St::Dot0;
                } else {
                    self.fail(c, "in numeric literal");
                }
            }
            St::Dot0 => match c {
                b'0'..=b'9' => {}
                b'e' | b'E' => self.st = St::E,
                _ => self.end_value(c),
            },
            St::E => {
                if c == b'+' || c == b'-' {
                    self.st = St::ESign;
                } else {
                    self.step_esign(c);
                }
            }
            St::ESign => self.step_esign(c),
            St::E0 => {
                if !c.is_ascii_digit() {
                    self.end_value(c);
                }
            }
            St::Lit(word, at, ctx) => {
                if c == word[at] {
                    self.st = if at + 1 == word.len() {
                        St::EndValue
                    } else {
                        St::Lit(word, at + 1, ctx)
                    };
                } else {
                    self.fail(c, &format!("{ctx}{}')", word[at] as char));
                }
            }
            St::Error => {}
        }
    }

    fn step_esign(&mut self, c: u8) {
        if c.is_ascii_digit() {
            self.st = St::E0;
        } else {
            self.fail(c, "in numeric literal");
        }
    }

    fn begin_string(&mut self, c: u8) {
        if is_space(c) {
        } else if c == b'"' {
            self.st = St::InString;
        } else {
            self.fail(c, "looking for beginning of object key string");
        }
    }
}

/// `checkValid`: Go's verdict on the syntax of `data`.
fn check_valid(data: &[u8]) -> Result<(), SyntaxError> {
    let mut s = Scanner {
        st: St::BeginValue,
        stack: Vec::new(),
        end_top: false,
        err: None,
        fail_context: None,
    };
    for (i, &c) in data.iter().enumerate() {
        s.step(c);
        if s.st == St::Error {
            if let Some(ctx) = s.fail_context.take() {
                return Err(SyntaxError(format!(
                    "invalid character {} {ctx}",
                    quote_char_at(&data[i..])
                )));
            }
            return Err(SyntaxError(s.err.take().unwrap_or_default()));
        }
    }
    // an escape cut short by the end of the input: a prefix of a valid escape is an unexpected end, anything else is
    // an invalid escape made of everything that is left
    if let St::InStringEscU(buf, n) = s.st {
        let rest = &buf[..n as usize];
        if !rest.iter().all(u8::is_ascii_hexdigit) {
            let mut text = b"\\u".to_vec();
            text.extend_from_slice(rest);
            return Err(SyntaxError(format!(
                "invalid escape sequence {} in string",
                invalid_text(&text)
            )));
        }
    }
    // eof: a pending number can end here; anything else unfinished is an unexpected end, whatever error the
    // trailing space would have raised (Go reports "unexpected end of JSON input" for a cut literal or string too)
    if !s.end_top {
        s.step(b' ');
        if !s.end_top {
            return Err(SyntaxError("unexpected end of JSON input".into()));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// The tree

/// `utf8.DecodeRune`: the rune at the start of `b` and its size; an invalid byte is U+FFFD of size 1.
pub fn decode_rune(b: &[u8]) -> (char, usize) {
    let n = match b[0] {
        0..=0x7f => return (b[0] as char, 1),
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return ('\u{FFFD}', 1),
    };
    match b
        .get(..n)
        .and_then(|s| std::str::from_utf8(s).ok())
        .and_then(|s| s.chars().next())
    {
        Some(c) => (c, n),
        None => ('\u{FFFD}', 1),
    }
}

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
}

enum Frame {
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>, Option<String>),
}

impl Reader<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && is_space(self.s[self.i]) {
            self.i += 1;
        }
    }

    fn hex4(&self, at: usize) -> Option<u32> {
        let h = self.s.get(at..at + 4)?;
        let mut v = 0;
        for &c in h {
            v = v * 16 + (c as char).to_digit(16)?;
        }
        Some(v)
    }

    /// A string at `"`, already known to be valid: unquoted as Go does.
    fn string(&mut self) -> String {
        self.i += 1;
        let mut out = String::new();
        loop {
            let c = self.s[self.i];
            match c {
                b'"' => {
                    self.i += 1;
                    return out;
                }
                b'\\' => {
                    let e = self.s[self.i + 1];
                    self.i += 2;
                    match e {
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let u = self.hex4(self.i).unwrap_or(0xFFFD);
                            self.i += 4;
                            let c = if (0xD800..0xE000).contains(&u) {
                                // a high surrogate followed by \uDC00-DFFF makes a pair; anything else is U+FFFD
                                let pair = (u < 0xDC00 && self.s.get(self.i..self.i + 2) == Some(b"\\u"))
                                    .then(|| self.hex4(self.i + 2))
                                    .flatten()
                                    .filter(|lo| (0xDC00..0xE000).contains(lo));
                                match pair {
                                    Some(lo) => {
                                        self.i += 6;
                                        char::from_u32(0x10000 + ((u - 0xD800) << 10) + (lo - 0xDC00))
                                            .unwrap_or('\u{FFFD}')
                                    }
                                    None => '\u{FFFD}',
                                }
                            } else {
                                char::from_u32(u).unwrap_or('\u{FFFD}')
                            };
                            out.push(c);
                        }
                        other => out.push(other as char), // " \ /
                    }
                }
                0..=0x7f => {
                    out.push(c as char);
                    self.i += 1;
                }
                _ => {
                    let (r, n) = decode_rune(&self.s[self.i..]);
                    out.push(r);
                    self.i += n;
                }
            }
        }
    }

    /// Skips a number, a literal or the like that is not a string or container; returns its value.
    fn scalar(&mut self) -> Json {
        match self.s[self.i] {
            b't' => {
                self.i += 4;
                Json::Bool(true)
            }
            b'f' => {
                self.i += 5;
                Json::Bool(false)
            }
            b'n' => {
                self.i += 4;
                Json::Null
            }
            _ => {
                let start = self.i;
                while self.i < self.s.len() && matches!(self.s[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    self.i += 1;
                }
                Json::Number(String::from_utf8_lossy(&self.s[start..self.i]).into_owned())
            }
        }
    }
}

/// `json.Unmarshal`'s syntax check, then the tree. The error is Go's `*SyntaxError`.
pub fn parse(s: &[u8]) -> Result<Json, SyntaxError> {
    check_valid(s)?;
    let mut r = Reader { s, i: 0 };
    let mut stack: Vec<Frame> = Vec::new();
    let mut cur: Option<Json> = None;
    loop {
        let Some(v) = cur.take() else {
            r.ws();
            match r.s[r.i] {
                b'{' => {
                    r.i += 1;
                    r.ws();
                    if r.s[r.i] == b'}' {
                        r.i += 1;
                        cur = Some(Json::Obj(Vec::new()));
                    } else {
                        let k = r.string();
                        r.ws();
                        r.i += 1; // the colon
                        stack.push(Frame::Obj(Vec::new(), Some(k)));
                    }
                }
                b'[' => {
                    r.i += 1;
                    r.ws();
                    if r.s[r.i] == b']' {
                        r.i += 1;
                        cur = Some(Json::Arr(Vec::new()));
                    } else {
                        stack.push(Frame::Arr(Vec::new()));
                    }
                }
                b'"' => cur = Some(Json::Str(r.string())),
                _ => cur = Some(r.scalar()),
            }
            continue;
        };
        match stack.last_mut() {
            None => return Ok(v),
            Some(Frame::Arr(items)) => {
                items.push(v);
                r.ws();
                let c = r.s[r.i];
                r.i += 1;
                if c == b']' {
                    let Some(Frame::Arr(items)) = stack.pop() else {
                        unreachable!()
                    };
                    cur = Some(Json::Arr(items));
                }
            }
            Some(Frame::Obj(members, key)) => {
                members.push((key.take().unwrap_or_default(), v));
                r.ws();
                let c = r.s[r.i];
                r.i += 1;
                if c == b'}' {
                    let Some(Frame::Obj(members, _)) = stack.pop() else {
                        unreachable!()
                    };
                    cur = Some(Json::Obj(members));
                } else {
                    r.ws();
                    let k = r.string();
                    r.ws();
                    r.i += 1; // the colon
                    if let Some(Frame::Obj(_, key)) = stack.last_mut() {
                        *key = Some(k);
                    }
                }
            }
        }
    }
}

/// Whether `key` selects the struct field named `field`: Go prefers the exact name but reaches the same field by
/// a case-insensitive match, so only the fold matters here.
pub fn key_is(key: &str, field: &str) -> bool {
    key == field || fold(key) == fold(field)
}

/// Go's `foldName` for the ASCII field names used here: letters compare in upper case, and the two non-ASCII runes
/// that fold to ASCII letters (U+212A Kelvin sign to K, U+017F long s to S) are mapped too.
fn fold(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{212A}' => 'K',
            '\u{17F}' => 'S',
            c => c.to_ascii_uppercase(),
        })
        .collect()
}

impl Json {
    fn is(&self, k: Kind) -> bool {
        matches!(
            (self, k),
            (Json::Arr(_), Kind::Arr) | (Json::Obj(_), Kind::Obj) | (Json::Str(_), Kind::Str)
        )
    }

    /// The last member selecting `field` whose value is of kind `k`: a member of the wrong type is a type error
    /// that Go skips, leaving the field as an earlier member set it.
    pub fn member_of_type(&self, field: &str, k: Kind) -> Option<&Json> {
        match self {
            Json::Obj(m) => m
                .iter()
                .rev()
                .filter(|(key, _)| key_is(key, field))
                .map(|(_, v)| v)
                .find(|v| v.is(k)),
            _ => None,
        }
    }

    /// Like [`member_of_type`](Self::member_of_type) for a string field, as the string.
    pub fn string_field(&self, field: &str) -> Option<&str> {
        match self.member_of_type(field, Kind::Str) {
            Some(Json::Str(s)) => Some(s),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(s: &str) -> String {
        parse(s.as_bytes()).unwrap_err().0
    }

    #[test]
    fn syntax_errors_read_like_gos() {
        assert_eq!(msg(""), "unexpected end of JSON input");
        assert_eq!(msg("  "), "unexpected end of JSON input");
        assert_eq!(msg("[2, 3"), "unexpected end of JSON input");
        assert_eq!(msg("x"), "invalid character 'x' looking for beginning of value");
        assert_eq!(
            msg("{x"),
            "invalid character 'x' looking for beginning of object key string"
        );
        assert_eq!(msg(r#"{"a" 1}"#), "invalid character '1' after object key");
        assert_eq!(msg(r#"{"a":1 2}"#), "invalid character '2' after object key:value pair");
        assert_eq!(msg("[1 2]"), "invalid character '2' after array element");
        assert_eq!(msg("1 x"), "invalid character 'x' after top-level value");
        assert_eq!(msg("\"a\nb\""), "invalid character '\\n' in string");
        assert_eq!(msg(r#""\x""#), "invalid escape sequence `\\x` in string");
        assert_eq!(msg(r#""\u12g4""#), "invalid escape sequence `\\u12g4` in string");
        assert_eq!(msg(r#""\u12"#), "unexpected end of JSON input");
        assert_eq!(msg("\"\\u1g\""), "invalid escape sequence `\\u1g\"` in string");
        assert_eq!(msg("-x"), "invalid character 'x' in numeric literal");
        assert_eq!(msg("1.x"), "invalid character 'x' in numeric literal");
        assert_eq!(msg("1ex"), "invalid character 'x' in numeric literal");
        assert_eq!(msg("tru"), "unexpected end of JSON input");
        assert_eq!(msg("trux"), "invalid character 'x' in literal true (expecting 'e')");
        assert_eq!(msg("nul1"), "invalid character '1' in literal null (expecting 'l')");
        assert_eq!(msg("[1,]"), "invalid character ']' looking for beginning of value");
        assert_eq!(msg("'"), "invalid character '\\'' looking for beginning of value");
        assert_eq!(msg("\u{e9}"), "invalid character 'é' looking for beginning of value");
        assert_eq!(msg(&"[".repeat(10_001)), "invalid character '[' exceeded max depth");
    }

    #[test]
    fn numbers_end_at_the_end_of_input() {
        assert_eq!(parse(b"12"), Ok(Json::Number("12".into())));
        assert_eq!(parse(b" -1.5e+3 "), Ok(Json::Number("-1.5e+3".into())));
        assert!(parse(b"1.").is_err());
        assert!(parse(b"01").is_err());
    }

    #[test]
    fn strings_unquote_as_go_does() {
        let j = parse(b"{\"a\":\"x\xff\xfey \\ud800 \\udc00 \\ud83c\\udfb5 \\/\"}").unwrap();
        assert_eq!(
            j.string_field("a"),
            Some("x\u{FFFD}\u{FFFD}y \u{FFFD} \u{FFFD} \u{1F3B5} /")
        );
        assert_eq!(j.string_field("A"), j.string_field("a"));
    }

    #[test]
    fn deep_nesting_does_not_overflow_the_stack() {
        let doc = format!("{}1{}", "[".repeat(9000), "]".repeat(9000));
        assert!(parse(doc.as_bytes()).is_ok());
    }
}
