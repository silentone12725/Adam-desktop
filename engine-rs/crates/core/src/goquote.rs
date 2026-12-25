//! Go's `strconv.Quote` family, for the messages that show a string with Go's quoting.
//!
//! `unicode.IsPrint` needs Go's tables for category and script data; here a rune counts as printable unless it is
//! a control character, a space other than U+0020, a format character from a few known ranges, a private-use or
//! surrogate-range code point, a noncharacter, or beyond plane 14. A string that holds a rune Go's tables call
//! unassigned (or otherwise unprintable) and this table calls printable is shown unescaped here.

use crate::jsontree::decode_rune;

/// An approximation of `unicode.IsPrint` (see the module note).
pub fn is_print(c: char) -> bool {
    let u = c as u32;
    if c == ' ' {
        return true;
    }
    !(c.is_control()
        || c.is_whitespace()
        || u == 0xAD
        || (0x200B..=0x200F).contains(&u)
        || (0x202A..=0x202E).contains(&u)
        || (0x2060..=0x206F).contains(&u)
        || (0xE000..=0xF8FF).contains(&u)
        || (0xFFF0..=0xFFFB).contains(&u)
        || u == 0xFEFF
        || (u & 0xFFFE) == 0xFFFE
        || u >= 0xF0000)
}

fn escape_rune(c: char, quote: char, out: &mut String) {
    match c {
        c if c == quote => {
            out.push('\\');
            out.push(c);
        }
        '\\' => out.push_str("\\\\"),
        '\x07' => out.push_str("\\a"),
        '\x08' => out.push_str("\\b"),
        '\x0c' => out.push_str("\\f"),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        '\x0b' => out.push_str("\\v"),
        c if is_print(c) => out.push(c),
        c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
        c if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
        c => out.push_str(&format!("\\U{:08x}", c as u32)),
    }
}

/// `strconv.Quote` of a byte string: an invalid UTF-8 byte is written `\xNN`.
pub fn quote_bytes(b: &[u8]) -> String {
    let mut out = String::from("\"");
    let mut i = 0;
    while i < b.len() {
        let (c, n) = decode_rune(&b[i..]);
        if c == '\u{FFFD}' && n == 1 {
            out.push_str(&format!("\\x{:02x}", b[i]));
        } else {
            escape_rune(c, '"', &mut out);
        }
        i += n;
    }
    out.push('"');
    out
}

/// `strconv.Quote`.
pub fn quote(s: &str) -> String {
    quote_bytes(s.as_bytes())
}

/// `strconv.QuoteRune`.
pub fn quote_rune(c: char) -> String {
    let mut out = String::from("'");
    escape_rune(c, '\'', &mut out);
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_matches_go_on_ordinary_text() {
        assert_eq!(quote("a\"b\\c\n\t\u{1}\u{7f}é日"), "\"a\\\"b\\\\c\\n\\t\\x01\\x7fé日\"");
        assert_eq!(quote_bytes(b"x\xffy"), "\"x\\xffy\"");
        assert_eq!(quote_rune('\''), "'\\''");
        assert_eq!(quote_rune('"'), "'\"'");
        assert_eq!(quote_rune('\0'), "'\\x00'");
        assert_eq!(quote_rune('\u{a0}'), "'\\u00a0'");
    }
}
