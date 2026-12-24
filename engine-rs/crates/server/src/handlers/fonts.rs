//! The `/fonts/` static route: `http.StripPrefix("/fonts/", http.FileServer(http.Dir(fontsDir)))`, serving `fonts/` next to the
//! engine binary so the web view can load SF Pro through `@font-face` without depending on system fonts.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use crate::app::{Body, Handler, Request, Response};
use crate::router::Mux;
use crate::servecontent::serve_content_at;

/// Registers `/fonts/` over `dir`.
pub fn register(dir: PathBuf, mux: &mut Mux<Handler>) {
    mux.handle("/fonts/", Arc::new(move |r| serve(&dir, &r)));
}

/// `path.Clean` for a slash-rooted path: dot segments resolved, no trailing slash except for the root.
fn clean(p: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    format!("/{}", out.join("/"))
}

/// `mime.TypeByExtension` for what Go ships built in (the system tables are not consulted).
fn type_by_extension(name: &str) -> Option<&'static str> {
    let ext = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "avif" => "image/avif",
        "css" => "text/css; charset=utf-8",
        "gif" => "image/gif",
        "htm" | "html" => "text/html; charset=utf-8",
        "jpeg" | "jpg" => "image/jpeg",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "wasm" => "application/wasm",
        "webp" => "image/webp",
        "xml" => "text/xml; charset=utf-8",
        _ => return None,
    })
}

/// `http.DetectContentType`, for the types a fonts folder holds, falling back to text or binary.
fn sniff(head: &[u8]) -> &'static str {
    let h = &head[..head.len().min(512)];
    if h.starts_with(b"wOF2") {
        return "font/woff2";
    }
    if h.starts_with(b"wOFF") {
        return "font/woff";
    }
    if h.starts_with(&[0, 1, 0, 0]) {
        return "font/ttf";
    }
    if h.starts_with(b"OTTO") {
        return "font/otf";
    }
    if h.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png";
    }
    if h.starts_with(&[0xff, 0xd8, 0xff]) {
        return "image/jpeg";
    }
    if h.starts_with(b"GIF87a") || h.starts_with(b"GIF89a") {
        return "image/gif";
    }
    let binary = h
        .iter()
        .any(|b| matches!(b, 0x00..=0x08 | 0x0b | 0x0e..=0x1a | 0x1c..=0x1f));
    if binary {
        "application/octet-stream"
    } else {
        "text/plain; charset=utf-8"
    }
}

fn to_http_error(e: &std::io::Error) -> Response {
    match e.kind() {
        std::io::ErrorKind::NotFound => Response::error(404, "404 page not found"),
        std::io::ErrorKind::PermissionDenied => Response::error(403, "403 Forbidden"),
        _ => Response::error(500, "500 Internal Server Error"),
    }
}

/// `localRedirect`: a 301 whose target keeps the query.
fn local_redirect(r: &Request, new_path: &str) -> Response {
    let mut loc = new_path.to_owned();
    if !r.raw_query.is_empty() {
        loc.push('?');
        loc.push_str(&r.raw_query);
    }
    Response::new(301).header("Location", &loc)
}

fn base(p: &str) -> &str {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return if p.is_empty() { "." } else { "/" };
    }
    t.rsplit('/').next().unwrap_or(t)
}

fn mtime(m: &std::fs::Metadata) -> Option<i64> {
    let t = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(t.as_secs() as i64)
}

/// The file a request name points at inside `dir`. A name with a backslash, a drive colon or a NUL byte is refused on
/// Windows (`Path::join` would drop `dir` for `C:/...`, and `\` climbs like `/`), as `http.Dir` refuses a name holding the
/// platform separator.
fn joined(dir: &Path, name: &str) -> std::io::Result<std::path::PathBuf> {
    let rel = clean(&format!("/{name}"));
    let rel = rel.trim_start_matches('/');
    if rel.contains('\0') || (cfg!(windows) && rel.contains(['\\', ':'])) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "invalid character in file path",
        ));
    }
    Ok(dir.join(rel))
}

/// `http.Dir.Open`: the name is cleaned as a rooted path, so ".." cannot climb out of the folder. A directory has no file to
/// hold open (Windows refuses to open one), so it comes back with its metadata alone.
fn open(dir: &Path, name: &str) -> std::io::Result<(Option<File>, std::fs::Metadata)> {
    let full = joined(dir, name)?;
    let md = std::fs::metadata(&full)?;
    if md.is_dir() {
        return Ok((None, md));
    }
    Ok((Some(File::open(&full)?), md))
}

fn dir_list(dir: &Path, name: &str, r: &Request, md: &std::fs::Metadata) -> Response {
    let Ok(full) = joined(dir, name) else {
        return Response::error(404, "404 page not found");
    };
    let Ok(rd) = std::fs::read_dir(&full) else {
        return Response::error(500, "Error reading directory");
    };
    let mut entries: Vec<(String, bool)> = rd
        .filter_map(Result::ok)
        .map(|e| {
            let is_dir = e.metadata().map(|m| m.is_dir()).unwrap_or(false)
                || e.path().metadata().map(|m| m.is_dir()).unwrap_or(false);
            (e.file_name().to_string_lossy().into_owned(), is_dir)
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = String::from("<!doctype html>\n<meta name=\"viewport\" content=\"width=device-width\">\n<pre>\n");
    for (n, is_dir) in entries {
        let shown = if is_dir { format!("{n}/") } else { n };
        // url.URL{Path: name}.String(): the path escape, which keeps ',', ';' and '/', and "./" before a first segment with a
        // colon.
        let mut href = bad_apple_core::gourl::path_escape(&shown)
            .replace("%2C", ",")
            .replace("%3B", ";")
            .replace("%2F", "/");
        if href.split('/').next().is_some_and(|s| s.contains(':')) {
            href.insert_str(0, "./");
        }
        let text = shown
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&#34;")
            .replace('\'', "&#39;");
        out.push_str(&format!("<a href=\"{href}\">{text}</a>\n"));
    }
    out.push_str("</pre>\n");
    // The directory's own modification time takes part in If-Modified-Since.
    let mut resp = Response::new(200)
        .header("Content-Type", "text/html; charset=utf-8")
        .body(Body::Bytes(out.into_bytes()));
    if let Some(m) = mtime(md) {
        if let Some(ims) = r.header("if-modified-since").and_then(crate::httpdate::parse)
            && m <= ims
            && (r.method == "GET" || r.method == "HEAD")
        {
            return Response::new(304).header("Last-Modified", &crate::httpdate::format(m));
        }
        resp.set("Last-Modified", &crate::httpdate::format(m));
    }
    resp
}

fn serve(dir: &Path, r: &Request) -> Response {
    // StripPrefix works on the decoded path.
    let Ok(decoded) = bad_apple_core::gourl::path_unescape(&r.path) else {
        return Response::error(404, "404 page not found");
    };
    let stripped = decoded.strip_prefix("/fonts/").unwrap_or(&decoded).to_owned();
    let upath = if stripped.starts_with('/') {
        stripped.clone()
    } else {
        format!("/{stripped}")
    };
    let name = clean(&upath);
    let url = upath.as_str(); // r.URL.Path as the file server sees it: rooted
    // Redirect .../index.html to .../
    if url.ends_with("/index.html") {
        return local_redirect(r, "./");
    }
    let (mut f, mut md) = match open(dir, &name) {
        Ok(v) => v,
        Err(e) => return to_http_error(&e),
    };
    // Redirect to the canonical path: a slash at the end of a directory URL, none at the end of a file's.
    if md.is_dir() {
        if !url.ends_with('/') {
            return local_redirect(r, &format!("{}/", base(url)));
        }
    } else if url.ends_with('/') {
        return local_redirect(r, &format!("../{}", base(url)));
    }
    let dir_md = md.clone();
    // Go names the content type after the file it opened: `index.html` for a directory that has one.
    let mut served = name.clone();
    if md.is_dir() {
        // Use the contents of index.html for a directory, if present.
        let index = format!("{}/index.html", name.trim_end_matches('/'));
        if let Ok((ff, mm)) = open(dir, &index)
            && mm.is_file()
        {
            f = ff;
            md = mm;
            served = index;
        }
    }
    if md.is_dir() {
        return dir_list(dir, &name, r, &dir_md);
    }
    let Some(mut f) = f else {
        return Response::error(500, "500 Internal Server Error");
    };
    let file_name = Path::new(&served)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ctype = match type_by_extension(&file_name) {
        Some(t) => t,
        None => {
            let mut head = vec![0u8; 512];
            let n = f.read(&mut head).unwrap_or(0);
            head.truncate(n);
            let _ = std::io::Seek::rewind(&mut f);
            sniff(&head)
        }
    };
    serve_content_at(r, ctype, f, mtime(&md).filter(|m| *m > 0))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_name_that_leaves_the_folder_is_refused() {
        let d = Path::new("/srv/fonts");
        assert!(joined(d, "a\0b").is_err());
        assert_eq!(joined(d, "../../etc/passwd").unwrap(), d.join("etc/passwd"));
        if cfg!(windows) {
            for n in ["C:/Windows/win.ini", "..\\..\\x", "a\\b", "C:x"] {
                assert!(joined(d, n).is_err(), "{n}");
            }
        }
    }

    use super::*;
    use crate::app::test_request;

    fn rig() -> (tempfile::TempDir, Mux<Handler>) {
        let d = tempfile::tempdir().expect("tempdir");
        std::fs::write(d.path().join("a.woff2"), b"wOF2....").expect("write");
        std::fs::write(d.path().join("style.css"), "body{}").expect("write");
        std::fs::create_dir(d.path().join("sub")).expect("mkdir");
        std::fs::write(d.path().join("sub/x&y.txt"), "hello").expect("write");
        let mut m = Mux::new();
        register(d.path().to_path_buf(), &mut m);
        (d, m)
    }

    fn get(m: &Mux<Handler>, path: &str, hdrs: &[(&str, &str)]) -> Response {
        let (p, q) = path.split_once('?').unwrap_or((path, ""));
        let mut r = test_request("GET", p, "127.0.0.1");
        r.raw_query = q.to_owned();
        for (k, v) in hdrs {
            r.headers.push(((*k).into(), (*v).into()));
        }
        match m.lookup("GET", p) {
            crate::router::Match::Found { handler, .. } => handler(r),
            _ => panic!("no route for {p}"),
        }
    }

    fn body(r: Response) -> Vec<u8> {
        let mut out = Vec::new();
        match r.body {
            Body::Bytes(b) => out = b,
            Body::Stream(mut s) => {
                s.read_to_end(&mut out).expect("read");
            }
            Body::Empty => {}
        }
        out
    }

    #[test]
    fn files_are_served_with_their_type_and_a_last_modified() {
        let (_d, m) = rig();
        let r = get(&m, "/fonts/a.woff2", &[]);
        assert_eq!(
            (r.status, r.get("Content-Type"), r.get("Accept-Ranges")),
            (200, Some("font/woff2"), Some("bytes"))
        );
        assert!(r.get("Last-Modified").is_some_and(|v| v.ends_with(" GMT")));
        assert_eq!(body(r), b"wOF2....");
        let r = get(&m, "/fonts/style.css", &[]);
        assert_eq!(r.get("Content-Type"), Some("text/css; charset=utf-8"));
    }

    #[test]
    fn ranges_and_conditional_requests_follow_go() {
        let (_d, m) = rig();
        let r = get(&m, "/fonts/a.woff2", &[("range", "bytes=1-2")]);
        assert_eq!((r.status, r.get("Content-Range")), (206, Some("bytes 1-2/8")));
        let lm = get(&m, "/fonts/a.woff2", &[])
            .get("Last-Modified")
            .expect("lm")
            .to_owned();
        let r = get(&m, "/fonts/a.woff2", &[("if-modified-since", &lm)]);
        assert_eq!(
            (r.status, r.get("Last-Modified"), r.get("Content-Type")),
            (304, Some(lm.as_str()), None)
        );
        // A stale If-Range ignores the Range.
        let r = get(
            &m,
            "/fonts/a.woff2",
            &[("range", "bytes=1-2"), ("if-range", "Mon, 02 Jan 2006 15:04:05 GMT")],
        );
        assert_eq!(r.status, 200);
    }

    #[test]
    fn missing_files_and_traversal_are_404() {
        let (_d, m) = rig();
        assert_eq!(get(&m, "/fonts/nope.ttf", &[]).status, 404);
        for p in [
            "/fonts/../Cargo.toml",
            "/fonts/%2e%2e/Cargo.toml",
            "/fonts/sub/../../x",
            "/fonts//..//x",
        ] {
            // The mux cleans these paths and redirects before the file server sees them; nothing outside the folder is served.
            if let crate::router::Match::Found { handler, .. } = m.lookup("GET", p) {
                assert_eq!(handler(test_request("GET", p, "127.0.0.1")).status, 404, "{p}");
            }
        }
    }

    #[test]
    fn directories_redirect_list_and_hide_index_html() {
        let (_d, m) = rig();
        let r = get(&m, "/fonts/sub", &[]);
        assert_eq!((r.status, r.get("Location")), (301, Some("sub/")));
        let r = get(&m, "/fonts/sub/", &[]);
        assert_eq!(r.get("Content-Type"), Some("text/html; charset=utf-8"));
        assert_eq!(
            String::from_utf8_lossy(&body(r)),
            "<!doctype html>\n<meta name=\"viewport\" content=\"width=device-width\">\n<pre>\n<a href=\"x&y.txt\">x&amp;y.txt</a>\n</pre>\n"
        );
        let r = get(&m, "/fonts/sub/index.html", &[]);
        assert_eq!((r.status, r.get("Location")), (301, Some("./")));
        let r = get(&m, "/fonts/a.woff2/", &[]);
        assert_eq!((r.status, r.get("Location")), (301, Some("../a.woff2")));
        let r = get(&m, "/fonts/sub?x=1", &[]);
        assert_eq!(r.get("Location"), Some("sub/?x=1"));
    }

    #[test]
    fn the_root_lists_the_folder() {
        let (_d, m) = rig();
        let r = get(&m, "/fonts/", &[]);
        let text = String::from_utf8_lossy(&body(r)).into_owned();
        assert!(text.contains(
            "<a href=\"a.woff2\">a.woff2</a>\n<a href=\"style.css\">style.css</a>\n<a href=\"sub/\">sub/</a>\n"
        ));
    }

    #[test]
    fn types_come_from_the_name_and_else_from_the_first_bytes() {
        for ext in [
            "avif", "css", "gif", "htm", "html", "jpeg", "jpg", "js", "mjs", "json", "pdf", "png", "svg", "wasm",
            "webp", "XML",
        ] {
            assert!(type_by_extension(&format!("a.{ext}")).is_some(), "{ext}");
        }
        assert_eq!(type_by_extension("a.bin"), None);
        for (head, want) in [
            (&b"wOF2"[..], "font/woff2"),
            (b"wOFF", "font/woff"),
            (&[0, 1, 0, 0], "font/ttf"),
            (b"OTTO", "font/otf"),
            (b"\x89PNG\r\n\x1a\n", "image/png"),
            (&[0xff, 0xd8, 0xff], "image/jpeg"),
            (b"GIF89a", "image/gif"),
            (&[2, 3], "application/octet-stream"),
            (b"plain", "text/plain; charset=utf-8"),
        ] {
            assert_eq!(sniff(head), want);
        }
    }

    #[test]
    fn folders_are_listed_and_requests_are_brought_to_their_canonical_address() {
        let (d, m) = rig();
        std::fs::write(d.path().join("sub/a:b"), "x").expect("write");
        std::fs::write(d.path().join("sub/noext"), b"OTTO....").expect("write");
        let listed = String::from_utf8(body(get(&m, "/fonts/sub/", &[]))).expect("utf8");
        assert!(
            listed.contains("href=\"./a:b\"") && listed.contains("x&amp;y.txt"),
            "{listed}"
        );
        let r = get(
            &m,
            "/fonts/sub/",
            &[("if-modified-since", "Fri, 01 Jan 2100 00:00:00 GMT")],
        );
        assert_eq!(r.status, 304);
        for (path, to) in [
            ("/fonts/sub", "sub/"),
            ("/fonts/a.woff2/", "../a.woff2"),
            ("/fonts/index.html?v=1", "./?v=1"),
        ] {
            let r = get(&m, path, &[]);
            let location = r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("location"));
            assert_eq!((r.status, location.map(|h| h.1.as_str())), (301, Some(to)), "{path}");
        }
        assert_eq!(get(&m, "/fonts/missing", &[]).status, 404);
        assert_eq!(get(&m, "/fonts/%zz", &[]).status, 404);
        std::fs::write(d.path().join("sub/index.html"), "<p>").expect("write");
        assert_eq!(body(get(&m, "/fonts/sub/", &[])), b"<p>");
        for (e, status) in [
            (std::io::ErrorKind::PermissionDenied, 403),
            (std::io::ErrorKind::Other, 500),
        ] {
            assert_eq!(to_http_error(&e.into()).status, status);
        }
        assert_eq!((base(""), base("//"), base("/a/b/")), (".", "/", "b"));
    }
}
