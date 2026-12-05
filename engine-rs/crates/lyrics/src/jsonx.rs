//! A JSON reader that behaves like Go's `json.Unmarshal` where `utils/lyrics` depends on it: the whole input is
//! checked for syntax first (any error means nothing is decoded), strings are unquoted with Go's rules (an invalid
//! UTF-8 byte or a lone surrogate becomes U+FFFD), numbers are only checked, and object keys are matched to struct
//! fields exactly or, failing that, case-insensitively.

/// The nesting limit of Go's scanner.
const MAX_DEPTH: usize = 10_000;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    /// Only its syntax is checked.
    Number,
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while matches!(self.s.get(self.i), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.i += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn lit(&mut self, word: &[u8]) -> Option<()> {
        if self.s[self.i..].starts_with(word) {
            self.i += word.len();
            Some(())
        } else {
            None
        }
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        self.ws();
        match self.peek()? {
            b'{' => {
                if depth >= MAX_DEPTH {
                    return None;
                }
                self.i += 1;
                let mut members = Vec::new();
                self.ws();
                if self.peek()? == b'}' {
                    self.i += 1;
                    return Some(Json::Obj(members));
                }
                loop {
                    self.ws();
                    if self.peek()? != b'"' {
                        return None;
                    }
                    let k = self.string()?;
                    self.ws();
                    if self.peek()? != b':' {
                        return None;
                    }
                    self.i += 1;
                    let v = self.value(depth + 1)?;
                    members.push((k, v));
                    self.ws();
                    match self.peek()? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            return Some(Json::Obj(members));
                        }
                        _ => return None,
                    }
                }
            }
            b'[' => {
                if depth >= MAX_DEPTH {
                    return None;
                }
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.peek()? == b']' {
                    self.i += 1;
                    return Some(Json::Arr(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    match self.peek()? {
                        b',' => self.i += 1,
                        b']' => {
                            self.i += 1;
                            return Some(Json::Arr(items));
                        }
                        _ => return None,
                    }
                }
            }
            b'"' => self.string().map(Json::Str),
            b't' => self.lit(b"true").map(|_| Json::Bool(true)),
            b'f' => self.lit(b"false").map(|_| Json::Bool(false)),
            b'n' => self.lit(b"null").map(|_| Json::Null),
            b'-' | b'0'..=b'9' => self.number().map(|_| Json::Number),
            _ => None,
        }
    }

    fn digits(&mut self) -> Option<()> {
        let start = self.i;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        (self.i > start).then_some(())
    }

    fn number(&mut self) -> Option<()> {
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        match self.peek()? {
            b'0' => self.i += 1,
            b'1'..=b'9' => self.digits()?,
            _ => return None,
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            self.digits()?;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            self.digits()?;
        }
        Some(())
    }

    fn hex4(&self, at: usize) -> Option<u32> {
        let h = self.s.get(at..at + 4)?;
        let mut v = 0;
        for &c in h {
            v = v * 16 + (c as char).to_digit(16)?;
        }
        Some(v)
    }

    /// A string at `"`: syntax checked and unquoted in one pass.
    fn string(&mut self) -> Option<String> {
        self.i += 1;
        let mut out = String::new();
        loop {
            let c = *self.s.get(self.i)?;
            match c {
                b'"' => {
                    self.i += 1;
                    return Some(out);
                }
                b'\\' => {
                    let e = *self.s.get(self.i + 1)?;
                    self.i += 2;
                    match e {
                        b'"' | b'\\' | b'/' => out.push(e as char),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let u = self.hex4(self.i)?;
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
                        _ => return None,
                    }
                }
                0..=0x1f => return None,
                0x20..=0x7f => {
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
}

/// `utf8.DecodeRune`: the rune at the start of `b` and its size; an invalid byte is U+FFFD of size 1.
pub fn decode_rune(b: &[u8]) -> (char, usize) {
    let n = match b[0] {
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

/// `json.Unmarshal`'s syntax check and tree: None when Go would reject the input as invalid JSON.
pub fn parse(s: &[u8]) -> Option<Json> {
    let mut p = P { s, i: 0 };
    let v = p.value(0)?;
    p.ws();
    (p.i == s.len()).then_some(v)
}

/// Whether `key` selects the struct field named `field` (given upper-case, already folded): the exact name is
/// preferred by Go but the result is the same field either way, so only the fold matters here.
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

/// The JSON kinds a struct field can be filled from.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Arr,
    Str,
}

impl Json {
    fn is(&self, k: Kind) -> bool {
        matches!((self, k), (Json::Arr(_), Kind::Arr) | (Json::Str(_), Kind::Str))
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

    /// `Data[i].Attributes.<name>` of a lyrics entry: "" when the entry or its attributes are not objects.
    /// Several `attributes` objects (a repeated key) merge, the later value of a field winning.
    pub fn attribute_string(&self, name: &str) -> String {
        let Json::Obj(members) = self else {
            return String::new();
        };
        let mut out = String::new();
        for (k, v) in members {
            if key_is(k, "attributes")
                && let Some(Json::Str(s)) = v.member_of_type(name, Kind::Str)
            {
                out = s.clone();
            }
        }
        out
    }
}
