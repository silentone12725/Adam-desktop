//! `GoHeadGuard`: the HTTP/1.1 request-head rules of Go's `net/http`, applied in front of hyper.
//!
//! hyper rejects a malformed request head before any of this crate's code runs, and its refusals (its status line, headers
//! and body text, and whether the connection survives) are not Go's. So an HTTP/1.1 connection reads through [`HeadGuard`],
//! which finds every request head on the stream (tracking `Content-Length` and chunked framing just far enough to know where
//! the next one starts), checks it against what Go accepts and refuses, and either forwards it, normalised, or answers with
//! Go's exact reply and closes. A rejected request, and everything after it, never reaches hyper; requests before it are
//! answered first, then the reply follows.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Go's `MaxHeaderBytes` (64 KiB) plus the 4096 bytes of read-ahead it allows.
pub const MAX_HEAD: usize = (64 << 10) + 4096;
/// `ReadHeaderTimeout`.
pub const HEAD_TIMEOUT: Duration = Duration::from_secs(10);

const ERROR_HEADERS: &str = "\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\n";

/// Go's reply to a request it refuses: `status` and its text, then the same line as the body.
fn status_reply(code: u16, text: &str, why: Option<&str>) -> Vec<u8> {
    let line = match why {
        Some(w) => format!("{code} {text}: {w}"),
        None => format!("{code} {text}"),
    };
    format!("HTTP/1.1 {line}{ERROR_HEADERS}{line}").into_bytes()
}

fn bad_request() -> Vec<u8> {
    status_reply(400, "Bad Request", None)
}

fn bad_request_because(why: &str) -> Vec<u8> {
    status_reply(400, "Bad Request", Some(why))
}

/// How the body that follows a head is framed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    None,
    Fixed(u64),
    Chunked,
}

/// `httpguts.IsTokenRune`.
fn is_token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// `httpguts.ValidHeaderFieldValue`'s bytes.
fn valid_value_byte(b: u8) -> bool {
    b == b'\t' || (b >= 0x20 && b != 0x7f)
}

/// `httpguts.ValidHostHeader`.
fn valid_host(h: &[u8]) -> bool {
    h.iter()
        .all(|b| b.is_ascii_alphanumeric() || b"!$%&'()*+,-.:;=[]_~".contains(b))
}

fn trim(s: &[u8]) -> &[u8] {
    let a = s.iter().position(|b| !matches!(b, b' ' | b'\t')).unwrap_or(s.len());
    let z = s.iter().rposition(|b| !matches!(b, b' ' | b'\t')).map_or(a, |i| i + 1);
    &s[a..z]
}

/// `http.ParseHTTPVersion`: (major, minor), or `None` when malformed.
fn parse_version(v: &[u8]) -> Option<(u64, u64)> {
    if v == b"HTTP/1.1" {
        return Some((1, 1));
    }
    if v == b"HTTP/1.0" {
        return Some((1, 0));
    }
    // Go takes exactly "HTTP/X.Y" with one digit each; "HTTP/1.11" or "HTTP/01.1" is malformed, not version 1.11.
    let rest = v.strip_prefix(b"HTTP/")?;
    match rest {
        [maj, b'.', min] if maj.is_ascii_digit() && min.is_ascii_digit() => {
            Some((u64::from(maj - b'0'), u64::from(min - b'0')))
        }
        _ => None,
    }
}

/// `url.ParseRequestURI` as far as it can fail: `*`, an absolute path, or an absolute URI, with valid escapes and no control
/// characters.
fn valid_target(t: &[u8]) -> bool {
    if t.is_empty() {
        return false;
    }
    if t == b"*" {
        return true;
    }
    if t.iter().any(|b| *b < 0x20 || *b == 0x7f) {
        return false;
    }
    let escapes_ok = |s: &[u8]| {
        let mut i = 0;
        while i < s.len() {
            if s[i] == b'%' {
                if i + 2 >= s.len() || !(s[i + 1].is_ascii_hexdigit() && s[i + 2].is_ascii_hexdigit()) {
                    return false;
                }
                i += 3;
            } else {
                i += 1;
            }
        }
        true
    };
    if t[0] == b'/' {
        return escapes_ok(t);
    }
    // An absolute URI: scheme ":" rest.
    let Some(colon) = t.iter().position(|b| *b == b':') else {
        return false;
    };
    let scheme = &t[..colon];
    !scheme.is_empty()
        && scheme[0].is_ascii_alphabetic()
        && scheme.iter().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(b))
        && escapes_ok(&t[colon + 1..])
}

/// The request target as hyper accepts it: bytes Go keeps in the path but hyper's URI parser refuses are percent-encoded,
/// which decodes to the same path.
fn fix_target(t: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(t.len());
    for &b in t {
        if b >= 0x80 || b"#\"<>\\^`{|} ".contains(&b) {
            out.extend_from_slice(format!("%{b:02X}").as_bytes());
        } else {
            out.push(b);
        }
    }
    out
}

/// What checking one head came to.
enum Verdict {
    /// The head, rewritten for hyper, and how its body is framed.
    Forward(Vec<u8>, Framing),
    /// Go's reply to send instead.
    Reject(Vec<u8>),
}

/// The request line, once it passed Go's checks.
#[derive(Debug)]
struct RequestLine {
    method: Vec<u8>,
    target: Vec<u8>,
    version: Vec<u8>,
    major: u64,
    minor: u64,
}

/// A head being read, a line at a time. Go refuses a malformed request line or header line as soon as it reads it, before the
/// rest of the head arrives; the checks on the head as a whole come at the blank line.
#[derive(Default, Debug)]
struct HeadParse {
    /// Every byte of the head so far (for the size limit).
    size: usize,
    /// The line being read.
    line: Vec<u8>,
    request: Option<RequestLine>,
    headers: Vec<(Vec<u8>, Vec<u8>)>,
    /// A header value held a byte that is not allowed. Go reads on to the blank line before it says so.
    bad_value: bool,
}

/// `parseRequestLine`, `validMethod`, `ParseHTTPVersion` and `ParseRequestURI`, in that order. All of them answer a plain 400.
fn parse_request_line(line: &[u8]) -> Result<RequestLine, Vec<u8>> {
    let Some(sp1) = line.iter().position(|b| *b == b' ') else {
        return Err(bad_request());
    };
    let (method, rest) = (&line[..sp1], &line[sp1 + 1..]);
    let Some(sp2) = rest.iter().position(|b| *b == b' ') else {
        return Err(bad_request());
    };
    let (target, version) = (&rest[..sp2], &rest[sp2 + 1..]);
    if method.is_empty() || !method.iter().all(|b| is_token(*b)) {
        return Err(bad_request());
    }
    let Some((major, minor)) = parse_version(version) else {
        return Err(bad_request());
    };
    if !valid_target(target) {
        return Err(bad_request());
    }
    Ok(RequestLine {
        method: method.to_vec(),
        target: target.to_vec(),
        version: version.to_vec(),
        major,
        minor,
    })
}

impl HeadParse {
    /// Adds one complete header line (without its line end). `Err` is Go's reply for a line `textproto` refuses.
    fn add_header_line(&mut self, raw: &[u8]) -> Result<(), Vec<u8>> {
        if raw.first().is_some_and(|b| matches!(b, b' ' | b'\t')) {
            // Obsolete line folding joins the previous value; there is nothing to join at the start.
            let Some(last) = self.headers.last_mut() else {
                return Err(bad_request());
            };
            last.1.push(b' ');
            last.1.extend_from_slice(trim(raw));
            if !trim(raw).iter().all(|b| valid_value_byte(*b) || *b >= 0x80) {
                self.bad_value = true;
            }
            return Ok(());
        }
        let Some(colon) = raw.iter().position(|b| *b == b':') else {
            return Err(bad_request());
        };
        let key = &raw[..colon];
        // A space is tolerated in a name (net/http refuses it later); any other byte that is not a token byte is not.
        if key.is_empty() || !key.iter().all(|b| is_token(*b) || *b == b' ') {
            return Err(bad_request());
        }
        let value = trim(&raw[colon + 1..]);
        if !value.iter().all(|b| valid_value_byte(*b) || *b >= 0x80) {
            self.bad_value = true;
        }
        self.headers.push((key.to_vec(), value.to_vec()));
        Ok(())
    }

    /// The checks Go makes on the whole head, in its order: more than one Host, the transfer framing, the protocol version, the
    /// Host header, and the header names.
    fn finish(self) -> Verdict {
        use Verdict::Reject;
        if self.bad_value {
            return Reject(bad_request());
        }
        let req = self.request.expect("a head has a request line");
        let headers = self.headers;
        let named = |n: &str| -> Vec<&Vec<u8>> {
            headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case(n.as_bytes()))
                .map(|(_, v)| v)
                .collect()
        };
        let hosts = named("host");
        if hosts.len() > 1 {
            return Reject(bad_request());
        }
        // Transfer-Encoding: only a single "chunked" is supported (and HTTP/1.0 ignores it).
        let tes = named("transfer-encoding");
        let mut chunked = false;
        if (req.major, req.minor) >= (1, 1) && !tes.is_empty() {
            if tes.len() != 1 || !tes[0].eq_ignore_ascii_case(b"chunked") {
                return Reject(
                    format!("HTTP/1.1 501 Not Implemented{ERROR_HEADERS}Unsupported transfer encoding").into_bytes(),
                );
            }
            chunked = true;
        }
        // Content-Length: duplicates must agree, and it must be a plain unsigned number.
        let cls = named("content-length");
        let mut fixed = None;
        if !cls.is_empty() {
            let first = trim(cls[0]);
            if cls.iter().any(|c| trim(c) != first) {
                return Reject(bad_request());
            }
            if !first.is_empty() {
                let n = std::str::from_utf8(first)
                    .ok()
                    .filter(|_| first.iter().all(u8::is_ascii_digit))
                    .and_then(|s| s.parse::<u64>().ok())
                    .filter(|n| *n < (1 << 63));
                let Some(n) = n else {
                    return Reject(bad_request());
                };
                fixed = Some(n);
            }
        }
        if req.major != 1 {
            return Reject(status_reply(
                505,
                "HTTP Version Not Supported",
                Some("unsupported protocol version"),
            ));
        }
        if (req.major, req.minor) >= (1, 1) && hosts.is_empty() {
            return Reject(bad_request_because("missing required Host header"));
        }
        if hosts.len() == 1 && !valid_host(hosts[0]) {
            return Reject(bad_request_because("malformed Host header"));
        }
        if headers.iter().any(|(k, _)| !k.iter().all(|b| is_token(*b))) {
            return Reject(bad_request_because("invalid header name"));
        }
        // Go answers any Expect other than "100-continue" itself, without running a handler, and closes.
        if let Some((_, v)) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(b"expect"))
            && !trim(v).eq_ignore_ascii_case(b"100-continue")
        {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            return Reject(
                format!(
                    "HTTP/{}.{} 417 Expectation Failed\r\nConnection: close\r\nDate: {}\r\nContent-Length: 0\r\n\r\n",
                    req.major,
                    req.minor,
                    crate::httpdate::format(now)
                )
                .into_bytes(),
            );
        }
        // The head hyper sees: CRLF line ends, a fixed target, no Content-Length when the body is chunked, folds joined.
        let mut out = Vec::new();
        out.extend_from_slice(&req.method);
        out.push(b' ');
        out.extend_from_slice(&fix_target(&req.target));
        out.push(b' ');
        out.extend_from_slice(&req.version);
        out.extend_from_slice(b"\r\n");
        for (k, v) in &headers {
            if chunked && k.eq_ignore_ascii_case(b"content-length") {
                continue;
            }
            out.extend_from_slice(k);
            out.extend_from_slice(b": ");
            out.extend_from_slice(v);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"\r\n");
        let framing = if chunked {
            Framing::Chunked
        } else {
            fixed.map_or(Framing::None, Framing::Fixed)
        };
        Verdict::Forward(out, framing)
    }
}

impl HeadParse {
    /// Takes one line with its line end. `Ok(Some(_))` is the verdict once the blank line has come.
    fn push_line(&mut self, raw: &[u8]) -> Result<Option<Verdict>, Vec<u8>> {
        let line = raw.strip_suffix(b"\n").unwrap_or(raw);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if self.request.is_none() {
            self.request = Some(parse_request_line(line)?);
            return Ok(None);
        }
        if line.is_empty() {
            return Ok(Some(std::mem::take(self).finish()));
        }
        self.add_header_line(line)?;
        Ok(None)
    }
}

/// Where the chunked-body scanner is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Chunk {
    /// Reading a chunk-size line.
    Size(Vec<u8>),
    /// This many data bytes remain.
    Data(u64),
    /// The CRLF after the data.
    DataEnd(usize),
    /// Reading trailer lines up to the blank one.
    Trailer(Vec<u8>),
}

#[derive(Debug)]
enum State {
    /// Collecting a request head.
    Head(Box<HeadParse>),
    /// Passing a body through.
    Body(Framing, u64, Chunk),
    /// The stream is no longer understood (a framing error): everything passes through and hyper reports it.
    Passthrough,
    /// A request was refused: nothing more is forwarded.
    Dead,
}

/// The reading half's machinery, apart from the I/O so it can be driven by tests.
pub struct Scanner {
    state: State,
    /// Validated bytes waiting for hyper to read them.
    ready: Vec<u8>,
    /// Go's reply, once a request is refused.
    pub reply: Option<Vec<u8>>,
}

impl Default for Scanner {
    fn default() -> Self {
        Scanner::new()
    }
}

impl Scanner {
    pub fn new() -> Scanner {
        Scanner {
            state: State::Head(Box::default()),
            ready: Vec::new(),
            reply: None,
        }
    }

    /// Whether the scanner is partway through a head (the head timeout runs).
    pub fn in_head(&self) -> bool {
        matches!(&self.state, State::Head(h) if h.size > 0)
    }

    pub fn is_dead(&self) -> bool {
        matches!(self.state, State::Dead)
    }

    /// Takes the bytes ready for hyper.
    pub fn take_ready(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.ready)
    }

    /// Feeds bytes read from the socket.
    pub fn feed(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            match &mut self.state {
                State::Dead => return,
                State::Passthrough => {
                    self.ready.extend_from_slice(data);
                    return;
                }
                State::Head(parse) => {
                    // Take bytes a line at a time; a line may arrive in pieces.
                    let mut used = 0;
                    let mut verdict = None;
                    for (i, b) in data.iter().enumerate() {
                        used = i + 1;
                        parse.size += 1;
                        parse.line.push(*b);
                        // Go looks one byte past a header line (to see whether it folds into the next) and checks the
                        // value then: a bad byte is answered as soon as the next line begins, not at the blank line.
                        if parse.line.len() == 1 && parse.bad_value && *b != b' ' && *b != b'\t' {
                            verdict = Some(Err(bad_request()));
                            break;
                        }
                        if parse.size > MAX_HEAD {
                            verdict = Some(Err(status_reply(431, "Request Header Fields Too Large", None)));
                            break;
                        }
                        if *b == b'\n' {
                            let line = std::mem::take(&mut parse.line);
                            match parse.push_line(&line) {
                                Ok(None) => {}
                                Ok(Some(v)) => {
                                    verdict = Some(Ok(v));
                                    break;
                                }
                                Err(r) => {
                                    verdict = Some(Err(r));
                                    break;
                                }
                            }
                        }
                    }
                    data = &data[used..];
                    match verdict {
                        None => return,
                        Some(Err(r)) | Some(Ok(Verdict::Reject(r))) => {
                            self.reject(r);
                            return;
                        }
                        Some(Ok(Verdict::Forward(h, framing))) => {
                            self.ready.extend_from_slice(&h);
                            self.state = match framing {
                                Framing::None | Framing::Fixed(0) => State::Head(Box::default()),
                                Framing::Fixed(n) => State::Body(framing, n, Chunk::Data(0)),
                                Framing::Chunked => State::Body(framing, 0, Chunk::Size(Vec::new())),
                            };
                        }
                    }
                }
                State::Body(Framing::Fixed(_), left, _) => {
                    let n = (*left).min(data.len() as u64) as usize;
                    self.ready.extend_from_slice(&data[..n]);
                    data = &data[n..];
                    *left -= n as u64;
                    if *left == 0 {
                        self.state = State::Head(Box::default());
                    }
                }
                State::Body(_, _, chunk) => {
                    let (used, done, bad) = scan_chunked(chunk, data);
                    self.ready.extend_from_slice(&data[..used]);
                    data = &data[used..];
                    if bad {
                        self.state = State::Passthrough;
                    } else if done {
                        self.state = State::Head(Box::default());
                    }
                }
            }
        }
    }

    fn reject(&mut self, reply: Vec<u8>) {
        self.reply = Some(reply);
        self.state = State::Dead;
    }
}

/// Advances the chunked-body scanner over `data`: (bytes consumed, body finished, framing broken).
fn scan_chunked(st: &mut Chunk, data: &[u8]) -> (usize, bool, bool) {
    let mut i = 0;
    while i < data.len() {
        match st {
            Chunk::Size(line) => {
                let b = data[i];
                i += 1;
                if b == b'\n' {
                    // CRLF is required.
                    if line.last() != Some(&b'\r') {
                        return (i, false, true);
                    }
                    line.pop();
                    let hex: Vec<u8> = line.iter().copied().take_while(|c| *c != b';').collect();
                    let hex = trim(&hex);
                    if hex.is_empty() || !hex.iter().all(u8::is_ascii_hexdigit) || hex.len() > 16 {
                        return (i, false, true);
                    }
                    let n = u64::from_str_radix(std::str::from_utf8(hex).unwrap_or("0"), 16).unwrap_or(u64::MAX);
                    *st = if n == 0 {
                        Chunk::Trailer(Vec::new())
                    } else {
                        Chunk::Data(n)
                    };
                } else {
                    line.push(b);
                    if line.len() > 4096 {
                        return (i, false, true);
                    }
                }
            }
            Chunk::Data(left) => {
                let n = (*left).min((data.len() - i) as u64) as usize;
                i += n;
                *left -= n as u64;
                if *left == 0 {
                    *st = Chunk::DataEnd(0);
                }
            }
            Chunk::DataEnd(seen) => {
                let want = b"\r\n"[*seen];
                if data[i] != want {
                    return (i, false, true);
                }
                i += 1;
                *seen += 1;
                if *seen == 2 {
                    *st = Chunk::Size(Vec::new());
                }
            }
            Chunk::Trailer(line) => {
                let b = data[i];
                i += 1;
                if b == b'\n' {
                    let blank = line.is_empty() || line.as_slice() == b"\r";
                    if blank {
                        return (i, true, false);
                    }
                    line.clear();
                } else {
                    line.push(b);
                    if line.len() > 8192 {
                        return (i, false, true);
                    }
                }
            }
        }
    }
    (i, false, false)
}

/// An HTTP/1.1 connection read through the head scanner.
pub struct HeadGuard<T> {
    inner: T,
    scan: Scanner,
    /// Bytes of `scan.ready` already handed to hyper.
    given: usize,
    pending: Vec<u8>,
    eof: bool,
    /// How much of Go's reply has gone out.
    reply_off: usize,
    deadline: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl<T> HeadGuard<T> {
    pub fn new(inner: T) -> HeadGuard<T> {
        HeadGuard {
            inner,
            scan: Scanner::new(),
            given: 0,
            pending: Vec::new(),
            eof: false,
            reply_off: 0,
            deadline: None,
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for HeadGuard<T> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        loop {
            if this.given < this.pending.len() {
                let n = (this.pending.len() - this.given).min(buf.remaining());
                buf.put_slice(&this.pending[this.given..this.given + n]);
                this.given += n;
                if this.given == this.pending.len() {
                    this.pending.clear();
                    this.given = 0;
                }
                return Poll::Ready(Ok(()));
            }
            let ready = this.scan.take_ready();
            if !ready.is_empty() {
                this.pending = ready;
                this.given = 0;
                continue;
            }
            if this.scan.is_dead() || this.eof {
                return Poll::Ready(Ok(())); // end of stream, as far as hyper can tell
            }
            // The head timeout: a head that does not finish in time closes the connection.
            if this.scan.in_head() {
                let sleep = this
                    .deadline
                    .get_or_insert_with(|| Box::pin(tokio::time::sleep(HEAD_TIMEOUT)));
                if sleep.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(Err(io::Error::new(io::ErrorKind::TimedOut, "request head timed out")));
                }
            } else {
                this.deadline = None;
            }
            let mut tmp = [0u8; 16 << 10];
            let mut rb = ReadBuf::new(&mut tmp);
            match Pin::new(&mut this.inner).poll_read(cx, &mut rb) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(())) => {
                    if rb.filled().is_empty() {
                        this.eof = true; // a head cut short is dropped without an answer, as Go does
                        continue;
                    }
                    this.scan.feed(rb.filled());
                }
            }
        }
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for HeadGuard<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    /// Go's reply to a refused request goes out after the answers to the requests before it, which is when hyper, reading the
    /// end of stream, shuts the connection down.
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if let Some(reply) = this.scan.reply.clone() {
            while this.reply_off < reply.len() {
                match Pin::new(&mut this.inner).poll_write(cx, &reply[this.reply_off..]) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Ok(0)) => break,
                    Poll::Ready(Ok(n)) => this.reply_off += n,
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                }
            }
            this.scan.reply = None;
            this.reply_off = 0;
            match Pin::new(&mut this.inner).poll_flush(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(_) => {}
            }
        }
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(input: &[u8]) -> (Vec<u8>, Option<String>) {
        let mut s = Scanner::new();
        s.feed(input);
        (
            s.take_ready(),
            s.reply.map(|r| String::from_utf8_lossy(&r).into_owned()),
        )
    }

    fn rejects(input: &[u8], line: &str) {
        let (_, reply) = run(input);
        let reply = reply.unwrap_or_else(|| panic!("{:?} was forwarded", String::from_utf8_lossy(input)));
        assert!(
            reply.starts_with(&format!(
                "HTTP/1.1 {line}\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\n"
            )),
            "{reply}"
        );
    }

    #[test]
    fn a_good_head_is_forwarded_normalised() {
        let (out, reply) = run(b"GET /a#b HTTP/1.1\nHost: 127.0.0.1\nX-A: a\n b\n\n");
        assert!(reply.is_none());
        assert_eq!(out, b"GET /a%23b HTTP/1.1\r\nHost: 127.0.0.1\r\nX-A: a b\r\n\r\n");
    }

    #[test]
    fn go_refuses_these_with_its_own_words() {
        rejects(
            b"GET /x HTTP/1.1\r\n\r\n",
            "400 Bad Request: missing required Host header",
        );
        rejects(
            b"GET /x HTTP/1.1\r\nHost: user@h\r\n\r\n",
            "400 Bad Request: malformed Host header",
        );
        rejects(
            b"GET /x HTTP/1.1\r\nHost: a b\r\n\r\n",
            "400 Bad Request: malformed Host header",
        );
        rejects(b"GET /x HTTP/1.1\r\nHost: a\r\nHost: a\r\n\r\n", "400 Bad Request");
        rejects(
            b"GET /x HTTP/1.1\r\nHost: a\r\nX-A : x\r\n\r\n",
            "400 Bad Request: invalid header name",
        );
        rejects(
            b"GET /x HTTP/9.9\r\nHost: a\r\n\r\n",
            "505 HTTP Version Not Supported: unsupported protocol version",
        );
        rejects(
            b"GET /x HTTP/2.0\r\nHost: a\r\n\r\n",
            "505 HTTP Version Not Supported: unsupported protocol version",
        );
        for bad in [
            &b"\r\nGET /x HTTP/1.1\r\nHost: a\r\n\r\n"[..],
            b"GET\r\nHost: a\r\n\r\n",
            b"GET /x\r\nHost: a\r\n\r\n",
            b"G@T /x HTTP/1.1\r\nHost: a\r\n\r\n",
            b"GET api HTTP/1.1\r\nHost: a\r\n\r\n",
            b"GET /a%zz HTTP/1.1\r\nHost: a\r\n\r\n",
            b"GET /x HTTPS/1.1\r\nHost: a\r\n\r\n",
            b"GET /x http/1.1\r\nHost: a\r\n\r\n",
            b"GET /x HTTP/a.b\r\nHost: a\r\n\r\n",
            b"GET /x HTTP/1.1\r\n Host: a\r\n\r\n",
            b"GET /x HTTP/1.1\r\nHost: a\r\n: x\r\n\r\n",
            b"GET /x HTTP/1.1\r\nHost: a\r\nX-A: a\x00b\r\n\r\n",
            b"GET /x HTTP/1.1\r\nHost: a\r\nX-A: a\x7fb\r\n\r\n",
            b"GET /x HTTP/1.1\r\nHost: a\r\nnocolon\r\n\r\n",
            b"GET /x HTTP/1.1\r\nHost: a\r\nContent-Length: +2\r\n\r\n",
            b"GET /x HTTP/1.1\r\nHost: a\r\nContent-Length: 2, 2\r\n\r\n",
            b"GET /x HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\n",
            b"GET /x HTTP/1.1\r\nHost: a\r\nContent-Length: 99999999999999999999\r\n\r\n",
        ] {
            rejects(bad, "400 Bad Request");
        }
        let (_, reply) = run(b"POST /x HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: gzip, chunked\r\n\r\n");
        assert_eq!(
            reply.expect("refused"),
            "HTTP/1.1 501 Not Implemented\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\nUnsupported transfer encoding"
        );
    }

    #[test]
    fn a_bad_value_is_answered_when_the_next_line_starts() {
        // Go checks a header's value once it has seen the byte after the line, so the head need not be finished.
        let (out, reply) = run(b"GET /x HTTP/1.1\r\nHost: a\rb\nOrigin: https:");
        assert!(out.is_empty());
        assert!(reply.unwrap().starts_with("HTTP/1.1 400 Bad Request"));
        // A folded continuation is still part of the same value.
        let (_, reply) = run(b"GET /x HTTP/1.1\r\nHost: a\r\nX-A: ok\r\n \x01\r\nY: 1\r\n\r\n");
        assert!(reply.is_some());
        // And a head that simply stops short of any next line stays unanswered.
        let (_, reply) = run(b"GET /x HTTP/1.1\r\nHost: a\r\n");
        assert!(reply.is_none());
    }

    #[test]
    fn only_one_digit_each_makes_a_version() {
        for v in ["HTTP/1.11", "HTTP/01.1", "HTTP/1.", "HTTP/.1", "HTTP/1"] {
            let (out, reply) = run(format!("GET /x {v}\r\nHost: a\r\n\r\n").as_bytes());
            assert!(out.is_empty() && reply.is_some(), "{v}");
        }
    }

    #[test]
    fn an_unknown_expectation_is_refused_with_417() {
        let (out, reply) = run(b"GET /x HTTP/1.1\r\nHost: a\r\nExpect: nope\r\n\r\n");
        assert!(out.is_empty());
        assert!(
            reply
                .unwrap()
                .starts_with("HTTP/1.1 417 Expectation Failed\r\nConnection: close\r\n")
        );
        let (out, reply) = run(b"GET /x HTTP/1.1\r\nHost: a\r\nExpect: 100-Continue\r\n\r\n");
        assert!(!out.is_empty() && reply.is_none());
    }

    #[test]
    fn what_go_accepts_is_forwarded() {
        for ok in [
            &b"GET * HTTP/1.1\r\nHost: a\r\n\r\n"[..],
            b"GET http://h/x HTTP/1.1\r\nHost: a\r\n\r\n",
            b"GET /x HTTP/1.0\r\n\r\n",
            b"GET /x HTTP/1.2\r\nHost: a\r\n\r\n",
            b"GET /x HTTP/1.1\r\nHost: [::1\r\n\r\n",
            b"GET /x HTTP/1.1\r\nHost: a\r\nX-A: a\tb\r\n\r\n",
            b"POST /x HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            b"POST /x HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: Chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n",
        ] {
            let (out, reply) = run(ok);
            assert!(
                reply.is_none() && !out.is_empty(),
                "{:?}: {reply:?}",
                String::from_utf8_lossy(ok)
            );
        }
    }

    /// Go's limit on the header block is bytes (`MaxHeaderBytes`), not lines: the Go the engine is built with
    /// (`engine/go.mod`) answers 200 to 3,000 small header lines. A line cap measured on a newer Go made this 431.
    #[test]
    fn many_small_header_lines_pass_and_only_the_byte_limit_refuses() {
        let lines = |n: usize| {
            let mut h = b"GET /x HTTP/1.1\r\nHost: a\r\n".to_vec();
            for i in 0..n {
                h.extend_from_slice(format!("X-{i}: a\r\n").as_bytes());
            }
            h.extend_from_slice(b"\r\n");
            h
        };
        assert!(run(&lines(500)).1.is_none());
        assert!(
            run(&lines(3000)).1.is_none(),
            "3,000 header lines is about 27 KB, under the byte limit"
        );
        rejects(&lines(10_000), "431 Request Header Fields Too Large"); // about 108 KB
    }

    #[test]
    fn a_head_over_the_limit_is_431() {
        let mut big = b"GET /x HTTP/1.1\r\nHost: a\r\nX-A: ".to_vec();
        big.extend(std::iter::repeat_n(b'a', MAX_HEAD));
        big.extend_from_slice(b"\r\n\r\n");
        rejects(&big, "431 Request Header Fields Too Large");
        let mut ok = b"GET /x HTTP/1.1\r\nHost: a\r\nX-A: ".to_vec();
        ok.extend(std::iter::repeat_n(b'a', 65000));
        ok.extend_from_slice(b"\r\n\r\n");
        assert!(run(&ok).1.is_none());
    }

    /// The scanner finds the next head wherever the bytes are cut, and a refused request stops everything after it while the
    /// requests before it still go through.
    #[test]
    fn requests_are_found_across_bodies_and_read_boundaries() {
        let stream: &[u8] = b"POST /a HTTP/1.1\r\nHost: h\r\nContent-Length: 5\r\n\r\nGET /\
POST /b HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\n3;e=1\r\nabc\r\n2\r\nde\r\n0\r\nT: 1\r\n\r\n\
GET /c HTTP/1.1\r\nHost: h\r\n\r\n\
GET /d HTTP/1.1\r\n\r\n\
GET /e HTTP/1.1\r\nHost: h\r\n\r\n";
        let whole = run(stream);
        let reply = whole.1.expect("the fourth request is refused");
        assert!(reply.contains("missing required Host header"), "{reply}");
        let text = String::from_utf8_lossy(&whole.0).into_owned();
        assert!(
            text.contains("POST /a") && text.contains("POST /b") && text.contains("GET /c"),
            "{text}"
        );
        assert!(
            !text.contains("GET /e"),
            "nothing after the refused request is forwarded"
        );
        for step in [1usize, 2, 3, 7, 13] {
            let mut s = Scanner::new();
            let mut out = Vec::new();
            for c in stream.chunks(step) {
                s.feed(c);
                out.extend(s.take_ready());
            }
            assert_eq!(out, whole.0, "step {step}");
            assert_eq!(s.reply.map(|r| r.len()), Some(reply.len()), "step {step}");
        }
    }

    #[test]
    fn a_broken_chunk_stops_the_tracking_and_leaves_it_to_hyper() {
        let (out, reply) = run(b"POST /a HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n{}\r\n0\r\n\r\nGET /x HTTP/1.1\r\n\r\n");
        assert!(reply.is_none(), "no reply of ours: hyper reports the framing error");
        assert!(
            String::from_utf8_lossy(&out).contains("GET /x"),
            "passes through from there"
        );
    }

    #[test]
    fn content_length_is_dropped_when_the_body_is_chunked() {
        let (out, _) = run(b"POST /a HTTP/1.1\r\nHost: h\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n");
        let t = String::from_utf8_lossy(&out).into_owned();
        assert!(!t.to_lowercase().contains("content-length"), "{t}");
        assert!(t.contains("Transfer-Encoding: chunked"));
    }
}
