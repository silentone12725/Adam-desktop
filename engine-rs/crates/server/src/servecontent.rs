//! `http.ServeContent` for a seekable file with no modification time and no ETag: the range rules of Go's `net/http/fs.go`
//! (single and multiple ranges, suffix ranges, unsatisfiable and ignored ranges) and `HEAD`.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use crate::app::{Body, Request, Response};

/// One byte range: `start` and `length`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpRange {
    pub start: i64,
    pub length: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RangeError {
    Invalid,
    NoOverlap,
}

/// `parseRange`: the ranges a `Range` header asks of a file of `size` bytes.
pub fn parse_range(s: &str, size: i64) -> Result<Vec<HttpRange>, RangeError> {
    if s.is_empty() {
        return Ok(Vec::new());
    }
    // RFC 9110 14.2: a range unit that is not understood is ignored, and the whole file is sent.
    let Some(rest) = s.strip_prefix("bytes=") else {
        return Ok(Vec::new());
    };
    let mut ranges = Vec::new();
    let mut no_overlap = false;
    for ra in rest.split(',') {
        let ra = ra.trim_matches([' ', '\t']);
        if ra.is_empty() {
            continue;
        }
        let Some((start, end)) = ra.split_once('-') else {
            return Err(RangeError::Invalid);
        };
        let (start, end) = (start.trim_matches([' ', '\t']), end.trim_matches([' ', '\t']));
        let r = if start.is_empty() {
            // If no start is specified, the end specifies the range start relative to the end of the file, and the end is the file size.
            if end.is_empty() || end.starts_with('-') {
                return Err(RangeError::Invalid);
            }
            let mut i: i64 = end.parse().map_err(|_| RangeError::Invalid)?;
            if i < 0 {
                return Err(RangeError::Invalid);
            }
            if i > size {
                i = size;
            }
            if i == 0 {
                // A suffix of no bytes cannot be satisfied (RFC 9110 14.1.2), not even by an empty section.
                no_overlap = true;
                continue;
            }
            HttpRange {
                start: size - i,
                length: i,
            }
        } else {
            let i: i64 = start.parse().map_err(|_| RangeError::Invalid)?;
            if i < 0 {
                return Err(RangeError::Invalid);
            }
            if i >= size {
                // The range is not satisfiable, but others in the header may be.
                no_overlap = true;
                continue;
            }
            let length = if end.is_empty() {
                size - i
            } else {
                let mut e: i64 = end.parse().map_err(|_| RangeError::Invalid)?;
                if i > e {
                    return Err(RangeError::Invalid);
                }
                if e >= size {
                    e = size - 1;
                }
                e - i + 1
            };
            HttpRange { start: i, length }
        };
        ranges.push(r);
    }
    if no_overlap && ranges.is_empty() {
        return Err(RangeError::NoOverlap);
    }
    Ok(ranges)
}

fn content_range(r: HttpRange, size: i64) -> String {
    format!("bytes {}-{}/{}", r.start, r.start + r.length - 1, size)
}

/// `serveError`.
fn range_error(msg: &str, status: u16) -> Response {
    Response::error(status, msg)
}

/// A reader of `length` bytes of a file from `start`.
struct Section {
    file: File,
    left: i64,
}

impl Section {
    fn new(mut file: File, start: i64, length: i64) -> io::Result<Section> {
        file.seek(SeekFrom::Start(start as u64))?;
        Ok(Section { file, left: length })
    }
}

impl Read for Section {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left <= 0 {
            return Ok(0);
        }
        let n = (buf.len() as i64).min(self.left) as usize;
        let got = self.file.read(&mut buf[..n])?;
        self.left -= got as i64;
        Ok(got)
    }
}

/// One piece of a multi-part body: literal bytes, then a section of the file (start, length).
type Part = (Vec<u8>, Option<(i64, i64)>);

struct Multi {
    parts: std::collections::VecDeque<Part>,
    file: File,
    head: io::Cursor<Vec<u8>>,
    section: Option<Section>,
}

impl Read for Multi {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let n = self.head.read(buf)?;
            if n > 0 {
                return Ok(n);
            }
            if let Some(s) = &mut self.section {
                let n = s.read(buf)?;
                if n > 0 {
                    return Ok(n);
                }
                self.section = None;
            }
            let Some((lit, sec)) = self.parts.pop_front() else {
                return Ok(0);
            };
            self.head = io::Cursor::new(lit);
            if let Some((start, length)) = sec {
                self.section = Some(Section::new(self.file.try_clone()?, start, length)?);
            }
        }
    }
}

fn boundary() -> String {
    let mut b = [0u8; 30];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `ServeContent(w, r, "", time.Time{}, file)` with `Content-Type` already decided.
pub fn serve_content(r: &Request, ctype: &str, file: File) -> Response {
    serve_content_at(r, ctype, file, None)
}

fn not_modified(mut resp: Response) -> Response {
    // RFC 7232 4.1: with no ETag, Last-Modified is what guides cache updates, so it stays.
    resp.headers.retain(|(k, _)| {
        !(k.eq_ignore_ascii_case("Content-Type")
            || k.eq_ignore_ascii_case("Content-Length")
            || k.eq_ignore_ascii_case("Content-Encoding"))
    });
    resp.status = 304;
    resp.body = Body::Empty;
    resp
}

/// `ServeContent` with a modification time (Unix seconds, `None` for Go's zero time) and no ETag: `Last-Modified`, the
/// conditional request headers and `If-Range`, then the range rules.
pub fn serve_content_at(r: &Request, ctype: &str, file: File, modtime: Option<i64>) -> Response {
    let mut range_req = r.header("range").unwrap_or("").to_owned();
    let get_or_head = r.method == "GET" || r.method == "HEAD";
    let mut pre = Response::new(200);
    if let Some(m) = modtime {
        pre.set("Last-Modified", &crate::httpdate::format(m));
    }
    // checkPreconditions (RFC 7232 section 6); there is no ETag, so a specific If-Match never matches and a specific
    // If-None-Match always does.
    let mut cond_false = false;
    if let Some(im) = r.header("if-match") {
        cond_false = im.trim() != "*" && !im.split(',').any(|t| t.trim() == "*");
    } else if let (Some(ius), Some(m)) = (r.header("if-unmodified-since"), modtime)
        && let Some(t) = crate::httpdate::parse(ius)
    {
        cond_false = m > t;
    }
    if cond_false {
        pre.status = 412; // `w.WriteHeader(412)`: the Last-Modified set above stays
        return pre;
    }
    match r.header("if-none-match") {
        Some(inm) if inm.trim() == "*" || inm.split(',').any(|t| t.trim() == "*") => {
            return if get_or_head {
                not_modified(pre)
            } else {
                pre.status = 412;
                pre
            };
        }
        Some(_) => {}
        None => {
            if get_or_head
                && let (Some(ims), Some(m)) = (r.header("if-modified-since"), modtime)
                && let Some(t) = crate::httpdate::parse(ims)
                && m <= t
            {
                return not_modified(pre);
            }
        }
    }
    if !range_req.is_empty()
        && get_or_head
        && let Some(ir) = r.header("if-range")
    {
        let ok = !ir.starts_with('"')
            && !ir.starts_with("W/")
            && modtime.is_some_and(|m| crate::httpdate::parse(ir) == Some(m));
        if !ok {
            range_req.clear();
        }
    }
    let mut resp = serve_ranges(r, ctype, file, &range_req);
    // `serveError` drops Last-Modified (and Cache-Control, ETag, Content-Encoding) from an error answer
    if let Some(m) = modtime
        && resp.status < 400
    {
        resp.set("Last-Modified", &crate::httpdate::format(m));
    }
    resp
}

fn serve_ranges(r: &Request, ctype: &str, file: File, range_req: &str) -> Response {
    let size = match file.metadata() {
        Ok(m) => m.len() as i64,
        Err(e) => return Response::error(500, &format!("seeker can't seek: {e}")),
    };
    let head = r.method == "HEAD";
    let mut resp = Response::new(200).header("Content-Type", ctype);
    let mut ranges = Vec::new();
    if !range_req.is_empty() && (r.method == "GET" || head) {
        match parse_range(range_req, size) {
            Ok(v) => ranges = v,
            Err(RangeError::NoOverlap) if size == 0 => {} // an empty file ignores the Range header
            Err(RangeError::NoOverlap) => {
                return range_error("invalid range: failed to overlap", 416)
                    .header("Content-Range", &format!("bytes */{size}"));
            }
            Err(RangeError::Invalid) => return range_error("invalid range", 416),
        }
        if ranges.iter().map(|r| r.length).sum::<i64>() > size {
            // Probably an attack or a dumb client: the ranges add up to more than the file. Ignore them.
            ranges.clear();
        }
    }
    resp.set("Accept-Ranges", "bytes");
    let mut send_size = size;
    let mut body_of: Option<Body> = None;
    match ranges.len() {
        0 => {}
        1 => {
            let ra = ranges[0];
            send_size = ra.length;
            resp.status = 206;
            resp.set("Content-Range", &content_range(ra, size));
            if !head {
                match file.try_clone().and_then(|f| Section::new(f, ra.start, ra.length)) {
                    Ok(s) => body_of = Some(Body::Stream(Box::new(s))),
                    Err(e) => return range_error(&format!("seeker can't seek: {e}"), 416),
                }
            }
        }
        _ => {
            let b = boundary();
            resp.status = 206;
            resp.set("Content-Type", &format!("multipart/byteranges; boundary={b}"));
            let mut parts = std::collections::VecDeque::new();
            let mut total = 0i64;
            for (i, ra) in ranges.iter().enumerate() {
                let lead = if i == 0 { "" } else { "\r\n" };
                let lit = format!(
                    "{lead}--{b}\r\nContent-Range: {}\r\nContent-Type: {ctype}\r\n\r\n",
                    content_range(*ra, size)
                );
                total += lit.len() as i64 + ra.length;
                parts.push_back((lit.into_bytes(), Some((ra.start, ra.length))));
            }
            let close = format!("\r\n--{b}--\r\n");
            total += close.len() as i64;
            parts.push_back((close.into_bytes(), None));
            send_size = total;
            if !head {
                match file.try_clone() {
                    Ok(f) => {
                        body_of = Some(Body::Stream(Box::new(Multi {
                            parts,
                            file: f,
                            head: io::Cursor::new(Vec::new()),
                            section: None,
                        })))
                    }
                    Err(e) => return range_error(&e.to_string(), 500),
                }
            }
        }
    }
    resp.set("Content-Length", &send_size.to_string());
    if head {
        return resp;
    }
    resp.body = match body_of {
        Some(b) => b,
        None => match Section::new(file, 0, size) {
            Ok(s) => Body::Stream(Box::new(s)),
            Err(e) => return Response::error(500, &format!("seeker can't seek: {e}")),
        },
    };
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_request;
    use std::io::Write;

    fn file(data: &[u8]) -> File {
        let mut f = tempfile::tempfile().expect("tempfile");
        f.write_all(data).expect("write");
        f
    }

    fn body(r: Response) -> Vec<u8> {
        let mut out = Vec::new();
        if let Body::Stream(mut s) = r.body {
            s.read_to_end(&mut out).expect("read");
        }
        out
    }

    fn req(method: &str, range: &str) -> Request {
        let mut r = test_request(method, "/f", "127.0.0.1");
        if !range.is_empty() {
            r.headers.push(("range".into(), range.into()));
        }
        r
    }

    #[test]
    fn range_parsing_follows_go() {
        let hr = |start, length| HttpRange { start, length };
        assert_eq!(parse_range("", 10), Ok(vec![]));
        assert_eq!(parse_range("bytes=0-4", 10), Ok(vec![hr(0, 5)]));
        assert_eq!(parse_range("bytes=5-", 10), Ok(vec![hr(5, 5)]));
        assert_eq!(parse_range("bytes=-3", 10), Ok(vec![hr(7, 3)]));
        assert_eq!(parse_range("bytes=-30", 10), Ok(vec![hr(0, 10)]));
        assert_eq!(parse_range("bytes=2-99", 10), Ok(vec![hr(2, 8)]));
        assert_eq!(parse_range("bytes=0-1, 4-5", 10), Ok(vec![hr(0, 2), hr(4, 2)]));
        assert_eq!(parse_range("bytes=20-30", 10), Err(RangeError::NoOverlap));
        assert_eq!(parse_range("bytes=20-30,1-2", 10), Ok(vec![hr(1, 2)]));
        // RFC 9110 14.2 (Go answers 416 to these two): an unknown unit is ignored, and a suffix of no bytes cannot be met.
        assert_eq!(parse_range("items=0-1", 10), Ok(vec![]));
        assert_eq!(parse_range("bytes=-0", 10), Err(RangeError::NoOverlap));
        for bad in ["bytes=a-b", "bytes=5-2", "bytes=--3", "bytes=3", "bytes=-"] {
            assert_eq!(parse_range(bad, 10), Err(RangeError::Invalid), "{bad}");
        }
    }

    #[test]
    fn a_whole_file_and_a_single_range() {
        let r = serve_content(&req("GET", ""), "audio/mp4", file(b"0123456789"));
        assert_eq!(
            (r.status, r.get("Content-Length"), r.get("Accept-Ranges")),
            (200, Some("10"), Some("bytes"))
        );
        assert_eq!(body(r), b"0123456789");
        let r = serve_content(&req("GET", "bytes=2-4"), "audio/mp4", file(b"0123456789"));
        assert_eq!(
            (r.status, r.get("Content-Range"), r.get("Content-Length")),
            (206, Some("bytes 2-4/10"), Some("3"))
        );
        assert_eq!(body(r), b"234");
    }

    #[test]
    fn unsatisfiable_and_invalid_ranges_are_416() {
        let r = serve_content(&req("GET", "bytes=50-"), "audio/mp4", file(b"0123456789"));
        assert_eq!((r.status, r.get("Content-Range")), (416, Some("bytes */10")));
        let r = serve_content(&req("GET", "bytes=a-b"), "audio/mp4", file(b"0123456789"));
        assert_eq!((r.status, r.bytes()), (416, &b"invalid range\n"[..]));
        let r = serve_content(&req("GET", "junk"), "audio/mp4", file(b"0123456789"));
        assert_eq!(r.status, 200, "an unknown range unit is ignored");
        // An empty file ignores the header.
        assert_eq!(
            serve_content(&req("GET", "bytes=5-"), "audio/mp4", file(b"")).status,
            200
        );
    }

    #[test]
    fn head_has_the_length_and_no_body() {
        let r = serve_content(&req("HEAD", ""), "audio/mp4", file(b"0123456789"));
        assert_eq!((r.status, r.get("Content-Length")), (200, Some("10")));
        assert!(matches!(r.body, Body::Empty));
    }

    #[test]
    fn several_ranges_make_a_multipart_body_of_the_declared_length() {
        let r = serve_content(&req("GET", "bytes=0-1,5-6"), "audio/mp4", file(b"0123456789"));
        assert_eq!(r.status, 206);
        let declared: usize = r.get("Content-Length").and_then(|v| v.parse().ok()).expect("length");
        assert!(
            r.get("Content-Type")
                .is_some_and(|c| c.starts_with("multipart/byteranges; boundary="))
        );
        let b = body(r);
        assert_eq!(b.len(), declared);
        let text = String::from_utf8_lossy(&b);
        assert!(text.contains("Content-Range: bytes 0-1/10\r\nContent-Type: audio/mp4\r\n\r\n01"));
        assert!(text.contains("Content-Range: bytes 5-6/10\r\nContent-Type: audio/mp4\r\n\r\n56"));
        // Ranges that add up to more than the file are ignored.
        let r = serve_content(&req("GET", "bytes=0-9,0-9"), "audio/mp4", file(b"0123456789"));
        assert_eq!(r.status, 200);
    }
}
