//! The XML reading `utils/lyrics` gets from `github.com/beevik/etree` v1.3.0: Go's `encoding/xml` decoder in
//! `RawToken` mode (Strict, no entities, any declared encoding accepted as is) feeding etree's tree, plus the few
//! etree queries the lyrics code makes. Names keep the prefix they were written with (`itunes:key` is space
//! `itunes`, local `key`); nothing is resolved against `xmlns`.

use std::fmt;

use crate::tables::{XML_FIRST, XML_SECOND};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlError {
    /// `io.EOF` at the start of a token.
    Eof,
    /// `*xml.SyntaxError`.
    Syntax { line: usize, msg: String },
    /// Any other error (`xml: unsupported version`, `etree: invalid XML format`).
    Msg(String),
}

impl fmt::Display for XmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            XmlError::Eof => write!(f, "EOF"),
            XmlError::Syntax { line, msg } => write!(f, "XML syntax error on line {line}: {msg}"),
            XmlError::Msg(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for XmlError {}

type Res<T> = Result<T, XmlError>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Name {
    pub space: String,
    pub local: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    pub space: String,
    pub key: String,
    pub value: String,
}

#[derive(Debug)]
enum Tok {
    Start(Name, Vec<(Name, String)>),
    End(Name),
    CharData(String),
    Comment,
    Directive,
    ProcInst,
    /// `RawToken` returned `nil, nil`: an empty CDATA section when nothing had been written to the decoder's buffer.
    Nil,
}

fn in_table(table: &[(u32, u32, u32)], c: u32) -> bool {
    let i = table.partition_point(|&(lo, _, _)| lo <= c);
    if i == 0 {
        return false;
    }
    let (lo, hi, stride) = table[i - 1];
    c <= hi && (stride == 1 || (c - lo).is_multiple_of(stride))
}

fn is_name(s: &[u8]) -> bool {
    let Ok(s) = std::str::from_utf8(s) else {
        return false;
    };
    let mut it = s.chars();
    match it.next() {
        Some(c) if in_table(XML_FIRST, c as u32) => {}
        _ => return false,
    }
    it.all(|c| in_table(XML_FIRST, c as u32) || in_table(XML_SECOND, c as u32))
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b':' | b'.' | b'-')
}

fn is_in_character_range(r: char) -> bool {
    let r = r as u32;
    r == 0x09
        || r == 0x0A
        || r == 0x0D
        || (0x20..=0xD7FF).contains(&r)
        || (0xE000..=0xFFFD).contains(&r)
        || r >= 0x10000
}

/// `procInst`: the `param="..."` or `param='...'` value out of a processing instruction, "" when absent.
fn proc_inst(param: &str, s: &str) -> String {
    let param = format!("{param}=");
    let lenp = param.len();
    let mut i = 0;
    let mut sep = 0u8;
    while i < s.len() {
        let sub = &s[i..];
        let Some(k) = sub.find(&param) else {
            return String::new();
        };
        if lenp + k >= sub.len() {
            return String::new();
        }
        i += lenp + k + 1;
        let c = sub.as_bytes()[lenp + k];
        if c == b'\'' || c == b'"' {
            sep = c;
            break;
        }
    }
    if sep == 0 {
        return String::new();
    }
    match s.as_bytes()[i..].iter().position(|&b| b == sep) {
        Some(j) => String::from_utf8_lossy(&s.as_bytes()[i..i + j]).into_owned(),
        None => String::new(),
    }
}

/// Go's `%q` for a version string: printable ASCII as is, anything else escaped.
fn go_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            ' '..='~' => out.push(c),
            c if (c as u32) < 0x80 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if !c.is_control() && !c.is_whitespace() => out.push(c),
            c if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push('"');
    out
}

struct Decoder<'a> {
    s: &'a [u8],
    pos: usize,
    next: Option<u8>,
    line: usize,
    buf: Vec<u8>,
    /// A `bytes.Buffer` that was never written has a nil slice; see [`Tok::Nil`].
    buf_written: bool,
    need_close: bool,
    to_close: Name,
}

impl<'a> Decoder<'a> {
    fn new(s: &'a str) -> Self {
        Decoder {
            s: s.as_bytes(),
            pos: 0,
            next: None,
            line: 1,
            buf: Vec::new(),
            buf_written: false,
            need_close: false,
            to_close: Name::default(),
        }
    }

    fn syntax<T>(&self, msg: impl Into<String>) -> Res<T> {
        Err(XmlError::Syntax {
            line: self.line,
            msg: msg.into(),
        })
    }

    fn put(&mut self, b: u8) {
        self.buf.push(b);
        self.buf_written = true;
    }

    fn getc(&mut self) -> Res<u8> {
        let b = if let Some(b) = self.next.take() {
            b
        } else if self.pos < self.s.len() {
            self.pos += 1;
            self.s[self.pos - 1]
        } else {
            return Err(XmlError::Eof);
        };
        if b == b'\n' {
            self.line += 1;
        }
        Ok(b)
    }

    fn mustgetc(&mut self) -> Res<u8> {
        match self.getc() {
            Err(XmlError::Eof) => self.syntax("unexpected EOF"),
            r => r,
        }
    }

    fn ungetc(&mut self, b: u8) {
        if b == b'\n' {
            self.line -= 1;
        }
        self.next = Some(b);
    }

    fn space(&mut self) {
        loop {
            match self.getc() {
                Err(_) => return,
                Ok(b' ' | b'\r' | b'\n' | b'\t') => {}
                Ok(b) => {
                    self.ungetc(b);
                    return;
                }
            }
        }
    }

    /// `readName`: Ok(false) when the first byte cannot start a name.
    fn read_name(&mut self) -> Res<bool> {
        let b = self.mustgetc()?;
        if b < 0x80 && !is_name_byte(b) {
            self.ungetc(b);
            return Ok(false);
        }
        self.put(b);
        loop {
            let b = self.mustgetc()?;
            if b < 0x80 && !is_name_byte(b) {
                self.ungetc(b);
                return Ok(true);
            }
            self.put(b);
        }
    }

    fn name(&mut self) -> Res<Option<String>> {
        self.buf.clear();
        if !self.read_name()? {
            return Ok(None);
        }
        if !is_name(&self.buf) {
            let shown = String::from_utf8_lossy(&self.buf).into_owned();
            return self.syntax(format!("invalid XML name: {shown}"));
        }
        Ok(Some(String::from_utf8_lossy(&self.buf).into_owned()))
    }

    fn nsname(&mut self) -> Res<Option<Name>> {
        let Some(s) = self.name()? else {
            return Ok(None);
        };
        if s.matches(':').count() > 1 {
            return Ok(None);
        }
        Ok(Some(match s.split_once(':') {
            Some((space, local)) if !space.is_empty() && !local.is_empty() => Name {
                space: space.to_string(),
                local: local.to_string(),
            },
            _ => Name {
                space: String::new(),
                local: s,
            },
        }))
    }

    /// `text`: plain text, a CDATA section (`cdata`), or a quoted attribute value (`quote`).
    fn text(&mut self, quote: Option<u8>, cdata: bool) -> Res<Option<Vec<u8>>> {
        let (mut b0, mut b1) = (0u8, 0u8);
        let mut trunc = 0;
        self.buf.clear();
        loop {
            let b = match self.getc() {
                Ok(b) => b,
                Err(e) => {
                    if cdata {
                        return if e == XmlError::Eof {
                            self.syntax("unexpected EOF in CDATA section")
                        } else {
                            Err(e)
                        };
                    }
                    break;
                }
            };
            if quote.is_none() && b0 == b']' && b1 == b']' && b == b'>' {
                if cdata {
                    trunc = 2;
                    break;
                }
                return self.syntax("unescaped ]]> not in CDATA section");
            }
            if b == b'<' && !cdata {
                if quote.is_some() {
                    return self.syntax("unescaped < inside quoted string");
                }
                self.ungetc(b'<');
                break;
            }
            if quote == Some(b) {
                break;
            }
            if b == b'&' && !cdata {
                let before = self.buf.len();
                self.put(b'&');
                let mut text = String::new();
                let mut have_text = false;
                let mut b = self.mustgetc()?;
                if b == b'#' {
                    self.put(b);
                    b = self.mustgetc()?;
                    let mut base = 10;
                    if b == b'x' {
                        base = 16;
                        self.put(b);
                        b = self.mustgetc()?;
                    }
                    let start = self.buf.len();
                    while b.is_ascii_digit() || (base == 16 && matches!(b, b'a'..=b'f' | b'A'..=b'F')) {
                        self.put(b);
                        b = self.mustgetc()?;
                    }
                    if b != b';' {
                        self.ungetc(b);
                    } else {
                        let digits = String::from_utf8_lossy(&self.buf[start..]).into_owned();
                        self.put(b';');
                        if let Ok(n) = u64::from_str_radix(&digits, base)
                            && n <= 0x10FFFF
                        {
                            text = char::from_u32(n as u32).unwrap_or('\u{FFFD}').to_string();
                            have_text = true;
                        }
                    }
                } else {
                    self.ungetc(b);
                    // with no name here the ';' check below fails and the entity is reported, as in Go
                    self.read_name()?;
                    b = self.mustgetc()?;
                    if b != b';' {
                        self.ungetc(b);
                    } else {
                        let name = self.buf[before + 1..].to_vec();
                        self.put(b';');
                        if is_name(&name) {
                            have_text = true;
                            match name.as_slice() {
                                b"lt" => text = "<".into(),
                                b"gt" => text = ">".into(),
                                b"amp" => text = "&".into(),
                                b"apos" => text = "'".into(),
                                b"quot" => text = "\"".into(),
                                _ => have_text = false,
                            }
                        }
                    }
                }
                if have_text {
                    self.buf.truncate(before);
                    for &c in text.as_bytes() {
                        self.put(c);
                    }
                    b0 = 0;
                    b1 = 0;
                    continue;
                }
                let mut ent = String::from_utf8_lossy(&self.buf[before..]).into_owned();
                if !ent.ends_with(';') {
                    ent.push_str(" (no semicolon)");
                }
                return self.syntax(format!("invalid character entity {ent}"));
            }
            if b == b'\r' {
                self.put(b'\n');
            } else if b1 == b'\r' && b == b'\n' {
                // the \r already wrote the \n
            } else {
                self.put(b);
            }
            b0 = b1;
            b1 = b;
        }
        let len = self.buf.len() - trunc;
        let data = self.buf[..len].to_vec();
        if data.is_empty() && !self.buf_written {
            return Ok(None);
        }
        // the input is a Rust string, so it is valid UTF-8; only the XML character range can fail
        for c in String::from_utf8_lossy(&data).chars() {
            if !is_in_character_range(c) {
                return self.syntax(format!("illegal character code U+{:04X}", c as u32));
            }
        }
        Ok(Some(data))
    }

    fn bytes_to_string(b: Vec<u8>) -> String {
        String::from_utf8_lossy(&b).into_owned()
    }

    fn raw_token(&mut self) -> Res<Tok> {
        if self.need_close {
            self.need_close = false;
            return Ok(Tok::End(self.to_close.clone()));
        }
        let b = self.getc()?;
        if b != b'<' {
            self.ungetc(b);
            return Ok(match self.text(None, false)? {
                None => Tok::Nil,
                Some(d) => Tok::CharData(Self::bytes_to_string(d)),
            });
        }
        let b = self.mustgetc()?;
        match b {
            b'/' => {
                let Some(name) = self.nsname()? else {
                    return self.syntax("expected element name after </");
                };
                self.space();
                if self.mustgetc()? != b'>' {
                    return self.syntax(format!("invalid characters between </{} and >", name.local));
                }
                Ok(Tok::End(name))
            }
            b'?' => {
                let Some(target) = self.name()? else {
                    return self.syntax("expected target name after <?");
                };
                self.space();
                self.buf.clear();
                let mut b0 = 0u8;
                loop {
                    let b = self.mustgetc()?;
                    self.put(b);
                    if b0 == b'?' && b == b'>' {
                        break;
                    }
                    b0 = b;
                }
                let data = self.buf[..self.buf.len() - 2].to_vec();
                if target == "xml" {
                    let content = String::from_utf8_lossy(&data).into_owned();
                    let ver = proc_inst("version", &content);
                    if !ver.is_empty() && ver != "1.0" {
                        return Err(XmlError::Msg(format!(
                            "xml: unsupported version {}; only version 1.0 is supported",
                            go_quote(&ver)
                        )));
                    }
                    // an encoding other than UTF-8 goes to etree's CharsetReader, which returns the input as it is
                }
                Ok(Tok::ProcInst)
            }
            b'!' => {
                let b = self.mustgetc()?;
                match b {
                    b'-' => {
                        if self.mustgetc()? != b'-' {
                            return self.syntax("invalid sequence <!- not part of <!--");
                        }
                        self.buf.clear();
                        let (mut b0, mut b1) = (0u8, 0u8);
                        loop {
                            let b = self.mustgetc()?;
                            self.put(b);
                            if b0 == b'-' && b1 == b'-' {
                                if b != b'>' {
                                    return self.syntax("invalid sequence \"--\" not allowed in comments");
                                }
                                break;
                            }
                            b0 = b1;
                            b1 = b;
                        }
                        Ok(Tok::Comment)
                    }
                    b'[' => {
                        for c in b"CDATA[" {
                            if self.mustgetc()? != *c {
                                return self.syntax("invalid <![ sequence");
                            }
                        }
                        Ok(match self.text(None, true)? {
                            None => Tok::Nil,
                            Some(d) => Tok::CharData(Self::bytes_to_string(d)),
                        })
                    }
                    _ => self.directive(b),
                }
            }
            _ => {
                self.ungetc(b);
                self.start_element()
            }
        }
    }

    fn directive(&mut self, first: u8) -> Res<Tok> {
        self.buf.clear();
        self.put(first);
        let mut inquote = 0u8;
        let mut depth = 0i32;
        loop {
            let mut b = self.mustgetc()?;
            if inquote == 0 && b == b'>' && depth == 0 {
                break;
            }
            'handle: loop {
                self.put(b);
                if b == inquote {
                    inquote = 0;
                } else if inquote != 0 {
                    // in quotes, no special action
                } else if b == b'\'' || b == b'"' {
                    inquote = b;
                } else if b == b'>' {
                    depth -= 1;
                } else if b == b'<' {
                    let s = b"!--";
                    for i in 0..s.len() {
                        b = self.mustgetc()?;
                        if b != s[i] {
                            for &c in &s[..i] {
                                self.put(c);
                            }
                            depth += 1;
                            continue 'handle;
                        }
                    }
                    self.buf.pop(); // the < written above
                    let (mut b0, mut b1) = (0u8, 0u8);
                    loop {
                        b = self.mustgetc()?;
                        if b0 == b'-' && b1 == b'-' && b == b'>' {
                            break;
                        }
                        b0 = b1;
                        b1 = b;
                    }
                    self.put(b' ');
                }
                break;
            }
        }
        Ok(Tok::Directive)
    }

    fn start_element(&mut self) -> Res<Tok> {
        let Some(name) = self.nsname()? else {
            return self.syntax("expected element name after <");
        };
        let mut attrs: Vec<(Name, String)> = Vec::new();
        let mut empty = false;
        loop {
            self.space();
            let b = self.mustgetc()?;
            if b == b'/' {
                empty = true;
                if self.mustgetc()? != b'>' {
                    return self.syntax("expected /> in element");
                }
                break;
            }
            if b == b'>' {
                break;
            }
            self.ungetc(b);
            let Some(an) = self.nsname()? else {
                return self.syntax("expected attribute name in element");
            };
            self.space();
            if self.mustgetc()? != b'=' {
                return self.syntax("attribute name without = in element");
            }
            self.space();
            let q = self.mustgetc()?;
            if q != b'"' && q != b'\'' {
                return self.syntax("unquoted or missing attribute value in element");
            }
            match self.text(Some(q), false)? {
                None => return Ok(Tok::Nil),
                Some(d) => attrs.push((an, Self::bytes_to_string(d))),
            }
        }
        if empty {
            self.need_close = true;
            self.to_close = name.clone();
        }
        Ok(Tok::Start(name, attrs))
    }
}

pub type NodeId = usize;

#[derive(Debug)]
pub enum Node {
    Element(ElementData),
    CharData(String),
    Comment,
    Directive,
    ProcInst,
}

#[derive(Debug, Default)]
pub struct ElementData {
    pub space: String,
    pub tag: String,
    pub attrs: Vec<Attr>,
    pub children: Vec<NodeId>,
}

/// An etree document: node 0 is the document's own (nameless) element, which holds the top-level tokens.
#[derive(Debug)]
pub struct Document {
    nodes: Vec<Node>,
}

const ERR_XML: &str = "etree: invalid XML format";

impl Document {
    /// `etree.NewDocument().ReadFromString(s)`.
    pub fn parse(s: &str) -> Res<Document> {
        let mut dec = Decoder::new(s);
        let mut nodes = vec![Node::Element(ElementData::default())];
        let mut stack: Vec<NodeId> = vec![0];
        loop {
            let t = match dec.raw_token() {
                Err(XmlError::Eof) => {
                    return if stack.len() != 1 {
                        Err(XmlError::Msg(ERR_XML.into()))
                    } else {
                        Ok(Document { nodes })
                    };
                }
                Err(e) => return Err(e),
                Ok(t) => t,
            };
            let top = *stack.last().expect("the document element stays on the stack");
            let add = |nodes: &mut Vec<Node>, n: Node| -> NodeId {
                nodes.push(n);
                let id = nodes.len() - 1;
                if let Node::Element(e) = &mut nodes[top] {
                    e.children.push(id);
                }
                id
            };
            match t {
                Tok::Start(name, attrs) => {
                    let mut e = ElementData {
                        space: name.space,
                        tag: name.local,
                        ..Default::default()
                    };
                    for (n, value) in attrs {
                        // without PreserveDuplicateAttrs a repeated name replaces the value
                        if let Some(a) = e.attrs.iter_mut().find(|a| a.space == n.space && a.key == n.local) {
                            a.value = value;
                        } else {
                            e.attrs.push(Attr {
                                space: n.space,
                                key: n.local,
                                value,
                            });
                        }
                    }
                    let id = add(&mut nodes, Node::Element(e));
                    stack.push(id);
                }
                Tok::End(name) => {
                    let Node::Element(t) = &nodes[top] else { unreachable!() };
                    if t.tag != name.local || t.space != name.space {
                        return Err(XmlError::Msg(ERR_XML.into()));
                    }
                    stack.pop();
                }
                Tok::CharData(d) => {
                    add(&mut nodes, Node::CharData(d));
                }
                Tok::Comment => {
                    add(&mut nodes, Node::Comment);
                }
                Tok::Directive => {
                    add(&mut nodes, Node::Directive);
                }
                Tok::ProcInst => {
                    add(&mut nodes, Node::ProcInst);
                }
                Tok::Nil => {}
            }
        }
    }

    /// The document element, the parent of the top-level tokens.
    pub fn root(&self) -> NodeId {
        0
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id]
    }

    fn el(&self, id: NodeId) -> &ElementData {
        match &self.nodes[id] {
            Node::Element(e) => e,
            _ => panic!("node {id} is not an element"),
        }
    }

    pub fn tag(&self, id: NodeId) -> &str {
        &self.el(id).tag
    }

    /// `Element.Child`.
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        &self.el(id).children
    }

    /// `ChildElements`.
    pub fn child_elements(&self, id: NodeId) -> Vec<NodeId> {
        self.children(id)
            .iter()
            .copied()
            .filter(|&c| matches!(self.nodes[c], Node::Element(_)))
            .collect()
    }

    /// `FindElement(tag)` and `FindElements(tag)` for a plain tag: the child elements with that tag.
    pub fn find_children(&self, id: NodeId, tag: &str) -> Vec<NodeId> {
        self.child_elements(id)
            .into_iter()
            .filter(|&c| self.el(c).tag == tag)
            .collect()
    }

    pub fn find_child(&self, id: NodeId, tag: &str) -> Option<NodeId> {
        self.find_children(id, tag).first().copied()
    }

    /// `e` and every element below it, breadth first (the `//` selector).
    fn descendants(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = vec![id];
        let mut i = 0;
        while i < out.len() {
            let cur = out[i];
            out.extend(self.child_elements(cur));
            i += 1;
        }
        out
    }

    /// `doc.FindElements("//p")`: for every element in breadth-first order, its `p` children.
    pub fn find_all_descendant_p(&self) -> Vec<NodeId> {
        self.descendants(self.root())
            .into_iter()
            .flat_map(|n| self.find_children(n, "p"))
            .collect()
    }

    /// `FindElement("text[@for='key']")` (`deep` false) or `FindElement(".//text[@for='key']")` (`deep` true).
    pub fn find_text_for(&self, parent: NodeId, deep: bool, key: &str) -> Option<NodeId> {
        let scopes = if deep { self.descendants(parent) } else { vec![parent] };
        scopes
            .into_iter()
            .flat_map(|n| self.find_children(n, "text"))
            .find(|&t| self.el(t).attrs.iter().any(|a| a.key == "for" && a.value == key))
    }

    /// `SelectAttr(key)`: `key` may carry a prefix (`itunes:timing`); without one any prefix matches.
    pub fn select_attr(&self, id: NodeId, key: &str) -> Option<&Attr> {
        let (space, k) = key.split_once(':').unwrap_or(("", key));
        self.el(id)
            .attrs
            .iter()
            .find(|a| (space.is_empty() || a.space == space) && a.key == k)
    }

    pub fn select_attr_value<'a>(&'a self, id: NodeId, key: &str, dflt: &'a str) -> &'a str {
        self.select_attr(id, key).map_or(dflt, |a| a.value.as_str())
    }

    /// `Element.Text`: the character data right after the opening tag (comments skipped), up to the first other
    /// child.
    pub fn text(&self, id: NodeId) -> String {
        let mut text = String::new();
        for &c in self.children(id) {
            match &self.nodes[c] {
                Node::CharData(d) => text.push_str(d),
                Node::Comment => {}
                _ => break,
            }
        }
        text
    }
}
