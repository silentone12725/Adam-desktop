//! Just enough of Go's `gopkg.in/yaml.v2` decoding to read `config.yaml` the way the Go engine does.
//!
//! yaml.v2 follows YAML 1.1 and is lenient where YAML 1.2 libraries are strict, and the engine's
//! settings file has to load identically: `yes`/`on`/`y` are booleans, `010` is octal 8, `1.5` into an
//! integer field truncates to 1, a number into a string field becomes its text, and a repeated key
//! keeps the last value. Quoted scalars are always strings.

use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::{Marker, TScalarStyle};

/// A parsed YAML node (anchors and aliases are expanded).
#[derive(Debug, Clone)]
pub enum Node {
    Scalar { value: String, plain: bool },
    Seq(Vec<Node>),
    Map(Vec<(Node, Node)>),
}

#[derive(Default)]
struct Builder {
    root: Option<Node>,
    stack: Vec<Frame>,
    anchors: std::collections::HashMap<usize, Node>,
}

enum Frame {
    Seq(Vec<Node>, usize),
    Map(Vec<(Node, Node)>, Option<Node>, usize),
}

impl Builder {
    fn put(&mut self, n: Node, anchor: usize) {
        if anchor > 0 {
            self.anchors.insert(anchor, n.clone());
        }
        match self.stack.last_mut() {
            None => {
                if self.root.is_none() {
                    self.root = Some(n);
                }
            }
            Some(Frame::Seq(v, _)) => v.push(n),
            Some(Frame::Map(v, key, _)) => match key.take() {
                None => *key = Some(n),
                Some(k) => v.push((k, n)),
            },
        }
    }
}

impl MarkedEventReceiver for Builder {
    fn on_event(&mut self, ev: Event, _: Marker) {
        match ev {
            Event::Scalar(value, style, anchor, tag) => {
                let plain = style == TScalarStyle::Plain && tag.is_none();
                self.put(Node::Scalar { value, plain }, anchor);
            }
            Event::SequenceStart(a, _) => self.stack.push(Frame::Seq(Vec::new(), a)),
            Event::MappingStart(a, _) => self.stack.push(Frame::Map(Vec::new(), None, a)),
            Event::SequenceEnd => {
                if let Some(Frame::Seq(v, a)) = self.stack.pop() {
                    self.put(Node::Seq(v), a);
                }
            }
            Event::MappingEnd => {
                if let Some(Frame::Map(v, _, a)) = self.stack.pop() {
                    self.put(Node::Map(v), a);
                }
            }
            Event::Alias(id) => {
                if let Some(n) = self.anchors.get(&id).cloned() {
                    self.put(n, 0);
                }
            }
            _ => {}
        }
    }
}

/// Whether `line` opens a block scalar (`key: |`, `- >-`, `key: |2+`): its content ends, outside quotes
/// and comments, in `|` or `>` plus optional indicators, after whitespace.
fn opens_block_scalar(line: &str) -> bool {
    let mut quote: Option<char> = None;
    let mut end = line.len();
    let mut prev_ws = true;
    for (i, c) in line.char_indices() {
        match (c, quote) {
            ('#', None) if prev_ws => {
                end = i;
                break;
            }
            ('\'' | '"', None) => quote = Some(c),
            (q, Some(open)) if q == open => quote = None,
            _ => {}
        }
        prev_ws = c.is_whitespace();
    }
    let t = line[..end].trim_end();
    let t = t.trim_end_matches(|c: char| c == '+' || c == '-' || c.is_ascii_digit());
    (t.ends_with('|') || t.ends_with('>')) && t[..t.len() - 1].ends_with(|c: char| c.is_whitespace())
}

/// libyaml (and so yaml.v2) accepts a tab as the separator after `:`; yaml-rust2 does not. Turns each
/// `:` followed by tabs into `: `, outside quotes, comments and block scalars (whose text is left exactly
/// as written).
fn normalize_tabs(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(":\t") {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    // The indent of the line that opened the block scalar we are inside, if any.
    let mut block: Option<usize> = None;
    for line in text.split_inclusive('\n') {
        let indent = line.len() - line.trim_start_matches(' ').len();
        if let Some(n) = block {
            if line.trim().is_empty() || indent > n {
                out.push_str(line);
                continue;
            }
            block = None;
        }
        if opens_block_scalar(line) {
            block = Some(indent);
        }
        let mut quote: Option<char> = None;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match (c, quote) {
                ('#', None) => {
                    out.push(c);
                    out.extend(chars.by_ref());
                    break;
                }
                ('\'' | '"', None) => quote = Some(c),
                (q, Some(open)) if q == open => quote = None,
                (':', None) if chars.peek() == Some(&'\t') => {
                    out.push(':');
                    out.push(' ');
                    while chars.peek() == Some(&'\t') {
                        chars.next();
                    }
                    continue;
                }
                _ => {}
            }
            out.push(c);
        }
    }
    out.into()
}

/// Parses the first document. `Ok(None)` for an empty stream.
pub fn parse(text: &str) -> Result<Option<Node>, String> {
    let mut b = Builder::default();
    Parser::new_from_str(&normalize_tabs(text))
        .load(&mut b, false)
        .map_err(|e| e.to_string())?;
    Ok(b.root)
}

/// What yaml.v2 resolves a scalar to.
#[derive(Debug, PartialEq)]
pub enum Resolved {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str,
}

/// Go's `strconv.ParseInt(s, 0, 64)`.
fn parse_int_base0(s: &str) -> Option<i64> {
    let (neg, rest) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    let (radix, digits) = if let Some(d) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
        (16, d)
    } else if let Some(d) = rest.strip_prefix("0b").or_else(|| rest.strip_prefix("0B")) {
        (2, d)
    } else if let Some(d) = rest.strip_prefix("0o").or_else(|| rest.strip_prefix("0O")) {
        (8, d)
    } else if rest.len() > 1 && rest.starts_with('0') {
        (8, &rest[1..])
    } else {
        (10, rest)
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    let mag = i128::from_str_radix(digits, radix).ok()?;
    let v = if neg { -mag } else { mag };
    i64::try_from(v).ok()
}

/// yaml.v2's `yamlStyleFloat`: `^[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?$`.
fn yaml_style_float(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'-' | b'+')));
    let digits = |i: &mut usize| {
        let st = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - st
    };
    if b.get(i) == Some(&b'.') {
        i += 1;
        if digits(&mut i) == 0 {
            return false;
        }
    } else {
        if digits(&mut i) == 0 {
            return false;
        }
        if b.get(i) == Some(&b'.') {
            i += 1;
            digits(&mut i);
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'-' | b'+')) {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return false;
        }
    }
    i == b.len()
}

/// Resolves a plain scalar the way yaml.v2's `resolve` does.
pub fn resolve_plain(s: &str) -> Resolved {
    match s {
        "" | "~" | "null" | "Null" | "NULL" => return Resolved::Null,
        "y" | "Y" | "yes" | "Yes" | "YES" | "on" | "On" | "ON" | "true" | "True" | "TRUE" => {
            return Resolved::Bool(true);
        }
        "n" | "N" | "no" | "No" | "NO" | "off" | "Off" | "OFF" | "false" | "False" | "FALSE" => {
            return Resolved::Bool(false);
        }
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => return Resolved::Float(f64::INFINITY),
        "-.inf" | "-.Inf" | "-.INF" => return Resolved::Float(f64::NEG_INFINITY),
        ".nan" | ".NaN" | ".NAN" => return Resolved::Float(f64::NAN),
        _ => {}
    }
    if !matches!(s.as_bytes()[0], b'0'..=b'9' | b'+' | b'-' | b'.') {
        return Resolved::Str;
    }
    let plain: String = s.chars().filter(|c| *c != '_').collect();
    if let Some(i) = parse_int_base0(&plain) {
        return Resolved::Int(i);
    }
    if yaml_style_float(&plain)
        && let Ok(f) = plain.parse::<f64>()
    {
        return Resolved::Float(f);
    }
    Resolved::Str
}

fn resolve(n: &Node) -> Option<(Resolved, &str)> {
    match n {
        Node::Scalar { value, plain: true } => Some((resolve_plain(value), value)),
        Node::Scalar { value, plain: false } => Some((Resolved::Str, value)),
        _ => None,
    }
}

/// Decodes `n` into a string field. Returns `Err` for a type error (the field is left alone).
pub fn set_string(out: &mut String, n: &Node) -> Result<(), String> {
    match resolve(n) {
        Some((Resolved::Null, _)) => out.clear(),
        Some((_, text)) => *out = text.to_owned(),
        None => return Err("cannot unmarshal a collection into a string".into()),
    }
    Ok(())
}

pub fn set_bool(out: &mut bool, n: &Node) -> Result<(), String> {
    match resolve(n) {
        Some((Resolved::Null, _)) => *out = false,
        Some((Resolved::Bool(b), _)) => *out = b,
        Some((_, text)) => return Err(format!("cannot unmarshal {text:?} into a bool")),
        None => return Err("cannot unmarshal a collection into a bool".into()),
    }
    Ok(())
}

pub fn set_int(out: &mut i64, n: &Node) -> Result<(), String> {
    match resolve(n) {
        Some((Resolved::Null, _)) => *out = 0,
        Some((Resolved::Int(i), _)) => *out = i,
        Some((Resolved::Float(f), _)) if f <= i64::MAX as f64 && !f.is_nan() => *out = f as i64,
        Some((_, text)) => return Err(format!("cannot unmarshal {text:?} into an int")),
        None => return Err("cannot unmarshal a collection into an int".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_scalars_resolve_like_yaml_v2() {
        use Resolved::*;
        for (s, want) in [
            ("", Null),
            ("~", Null),
            ("null", Null),
            ("yes", Bool(true)),
            ("On", Bool(true)),
            ("y", Bool(true)),
            ("NO", Bool(false)),
            ("off", Bool(false)),
            ("12", Int(12)),
            ("-5", Int(-5)),
            ("0x10", Int(16)),
            ("010", Int(8)),
            ("0b11", Int(3)),
            ("0o17", Int(15)),
            ("1_000", Int(1000)),
            ("08", Float(8.0)),
            ("1.5", Float(1.5)),
            (".5", Float(0.5)),
            ("1e3", Float(1000.0)),
            ("abc", Str),
            ("1.2.3", Str),
            ("-", Str),
            ("de", Str),
        ] {
            assert_eq!(resolve_plain(s), want, "{s:?}");
        }
        assert!(matches!(resolve_plain(".inf"), Resolved::Float(f) if f.is_infinite()));
        assert!(matches!(resolve_plain(".nan"), Resolved::Float(f) if f.is_nan()));
    }

    #[test]
    fn tree_expands_anchors_and_flow_collections() {
        let n = parse("a: &x 5\nb: *x\nc: {d: 1}\n").unwrap().unwrap();
        let Node::Map(m) = n else { panic!("not a map") };
        assert_eq!(m.len(), 3);
        assert!(matches!(&m[1].1, Node::Scalar { value, .. } if value == "5"));
        assert!(matches!(&m[2].1, Node::Map(_)));
    }

    #[test]
    fn a_tab_after_the_colon_is_whitespace() {
        let n = parse("a:\t1\nb: \"x:\ty\"  # c:\td\n").unwrap().unwrap();
        let Node::Map(m) = n else { panic!("not a map") };
        assert!(matches!(&m[0].1, Node::Scalar { value, .. } if value == "1"));
        assert!(
            matches!(&m[1].1, Node::Scalar { value, .. } if value == "x:\ty"),
            "quoted text is left alone"
        );
    }

    #[test]
    fn block_scalars_keep_their_tabs() {
        let n = parse("a: |\n  x:\ty\nb:\t2\n").unwrap().unwrap();
        let Node::Map(m) = n else { panic!("not a map") };
        assert!(matches!(&m[0].1, Node::Scalar { value, .. } if value == "x:\ty\n"));
        assert!(matches!(&m[1].1, Node::Scalar { value, .. } if value == "2"));
        for (line, want) in [
            ("k: |", true),
            ("k: >-", true),
            ("- |2+", true),
            ("k: a|", false),
            ("k: \"|\"", false),
            ("k: | # c", true),
            ("k: x # |", false),
        ] {
            assert_eq!(opens_block_scalar(line), want, "{line:?}");
        }
    }

    #[test]
    fn empty_and_syntax_error() {
        assert!(parse("").unwrap().is_none());
        assert!(parse("# only a comment\n").unwrap().is_none());
        assert!(parse("storefront: [a, b\n").is_err());
    }
}
