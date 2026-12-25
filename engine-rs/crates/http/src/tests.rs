use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

type Seen = Arc<Mutex<Vec<(String, Vec<(String, String)>)>>>;

/// A tiny HTTP/1.1 server: `routes` maps a path to (status, location-or-body); every request is recorded.
fn serve(routes: Vec<(&'static str, u16, String)>) -> (String, Seen) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let seen: Seen = Arc::default();
    let s2 = seen.clone();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(conn) = conn else { continue };
            let (routes, seen) = (routes.clone(), s2.clone());
            std::thread::spawn(move || {
                let mut r = BufReader::new(conn.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap_or(0);
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                let mut headers = vec![(
                    "::method".to_string(),
                    line.split_whitespace().next().unwrap_or("").to_string(),
                )];
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) <= 2 {
                        break;
                    }
                    if let Some((k, v)) = h.trim_end().split_once(": ") {
                        headers.push((k.to_string(), v.to_string()));
                    }
                }
                // read the body too: closing a socket with unread data makes Windows reset the connection
                let len: usize = headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(0);
                let mut sink = vec![0u8; len];
                let _ = std::io::Read::read_exact(&mut r, &mut sink);
                seen.lock().unwrap().push((path.clone(), headers));
                let (status, extra) = routes
                    .iter()
                    .find(|(p, ..)| *p == path)
                    .map_or((404, String::new()), |(_, s, e)| (*s, e.clone()));
                let mut w = conn;
                let msg = if (300..400).contains(&status) {
                    format!(
                        "HTTP/1.1 {status} Redirect\r\nLocation: {extra}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                } else {
                    format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{extra}",
                        extra.len()
                    )
                };
                let _ = w.write_all(msg.as_bytes());
            });
        }
    });
    (format!("http://{addr}"), seen)
}

fn read_all(r: HttpResponse) -> String {
    let mut s = String::new();
    let mut b = r.body;
    b.read_to_string(&mut s).unwrap();
    s
}

/// Go `TestClientEndToEndStripsToken`: a redirect to another host does not carry the user token.
#[test]
fn a_cross_host_redirect_does_not_carry_the_token() {
    let (dst, dst_seen) = serve(vec![("/", 200, "landed".into())]);
    let (src, src_seen) = serve(vec![("/", 302, dst.clone())]);
    let c = Client::new(Duration::from_secs(5));
    let r = c
        .get(
            &Context::background(),
            &format!("{src}/"),
            &[("Media-User-Token", "secret"), ("X-Other", "kept")],
        )
        .unwrap();
    assert_eq!((r.status, read_all(r).as_str()), (200, "landed"));
    let header = |seen: &Seen, k: &str| {
        seen.lock().unwrap()[0]
            .1
            .iter()
            .find(|(h, _)| h.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.clone())
    };
    assert_eq!(
        header(&src_seen, "Media-User-Token").as_deref(),
        Some("secret"),
        "the first host gets the token"
    );
    assert_eq!(
        header(&dst_seen, "Media-User-Token"),
        None,
        "token reached another host"
    );
    assert_eq!(
        header(&dst_seen, "X-Other").as_deref(),
        Some("kept"),
        "other headers follow"
    );
}

/// A redirect to the same host keeps the token, and a relative Location resolves against the request URL.
#[test]
fn a_same_host_relative_redirect_keeps_the_token() {
    let (base, seen) = serve(vec![("/a", 301, "b".into()), ("/b", 200, "ok".into())]);
    let r = Client::new(Duration::from_secs(5))
        .get(
            &Context::background(),
            &format!("{base}/a"),
            &[("Media-User-Token", "secret")],
        )
        .unwrap();
    assert_eq!(read_all(r), "ok");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(
        seen[1]
            .1
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("media-user-token") && v == "secret")
    );
}

#[test]
fn a_redirect_loop_stops_after_ten_hops() {
    let (base, seen) = serve(vec![("/", 302, "/".into())]);
    let e = Client::new(Duration::from_secs(5))
        .get(&Context::background(), &format!("{base}/"), &[])
        .err()
        .expect("loop")
        .to_string();
    assert!(e.contains("10 redirects"), "{e}");
    assert_eq!(seen.lock().unwrap().len(), 10);
}

#[test]
fn a_cancelled_context_returns_at_once() {
    // A server that accepts and never answers.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", l.local_addr().unwrap());
    let _hold = std::thread::spawn(move || {
        let _c = l.accept();
        std::thread::sleep(Duration::from_secs(3));
    });
    let (ctx, cancel) = Context::background().with_cancel();
    let t = std::time::Instant::now();
    let h = std::thread::spawn(move || {
        Client::new(Duration::from_secs(15))
            .get(&ctx, &url, &[])
            .err()
            .map(|e| e.to_string())
    });
    std::thread::sleep(Duration::from_millis(100));
    cancel.cancel();
    let e = h.join().unwrap().expect("cancelled");
    assert!(e.contains("context canceled"), "{e}");
    assert!(t.elapsed() < Duration::from_secs(2), "took {:?}", t.elapsed());
}

#[test]
fn the_overall_timeout_ends_a_stalled_request() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", l.local_addr().unwrap());
    let _hold = std::thread::spawn(move || {
        let _c = l.accept();
        std::thread::sleep(Duration::from_secs(5));
    });
    let t = std::time::Instant::now();
    assert!(
        Client::new(Duration::from_millis(400))
            .get(&Context::background(), &url, &[])
            .is_err()
    );
    assert!(t.elapsed() < Duration::from_secs(3), "took {:?}", t.elapsed());
}

/// Opt-in (needs the network): TLS to a public host verifies against the system roots, as Go does.
#[test]
#[ignore = "needs the network"]
fn https_verifies_against_the_system_roots() {
    let r = Client::playlist()
        .get(&Context::background(), "https://example.com/", &[])
        .unwrap();
    assert_eq!(r.status, 200);
}

fn method_of(seen: &Seen, i: usize) -> String {
    seen.lock().unwrap()[i].1[0].1.clone()
}

#[test]
fn a_post_sends_its_body_and_headers() {
    let (base, seen) = serve(vec![("/p", 200, "posted".into())]);
    let r = Client::new(Duration::from_secs(5))
        .post(
            &Context::background(),
            &format!("{base}/p"),
            &[("Content-Type", "application/json")],
            br#"{"a":1}"#,
        )
        .unwrap();
    assert_eq!((r.status, read_all(r).as_str()), (200, "posted"));
    assert_eq!(method_of(&seen, 0), "POST");
    let hdrs = seen.lock().unwrap()[0].1.clone();
    assert!(
        hdrs.iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v == "application/json")
    );
    assert!(
        hdrs.iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("content-length") && v == "7")
    );
}

#[test]
fn a_303_turns_a_post_into_a_get_without_the_body_headers() {
    let (base, seen) = serve(vec![("/a", 303, "/b".into()), ("/b", 200, "ok".into())]);
    let r = Client::new(Duration::from_secs(5))
        .post(
            &Context::background(),
            &format!("{base}/a"),
            &[("Content-Type", "application/json")],
            b"{}",
        )
        .unwrap();
    assert_eq!(read_all(r), "ok");
    assert_eq!(
        (method_of(&seen, 0), method_of(&seen, 1)),
        ("POST".to_string(), "GET".to_string())
    );
    let second = seen.lock().unwrap()[1].1.clone();
    assert!(!second.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")));
}

#[test]
fn a_307_keeps_the_post() {
    let (base, seen) = serve(vec![("/a", 307, "/b".into()), ("/b", 200, "ok".into())]);
    Client::new(Duration::from_secs(5))
        .post(&Context::background(), &format!("{base}/a"), &[], b"{}")
        .unwrap();
    assert_eq!(
        (method_of(&seen, 0), method_of(&seen, 1)),
        ("POST".to_string(), "POST".to_string())
    );
}

// ── ranged downloads ──

/// A server that answers `GET /file` with `body`: only the asked range (206) when it honours `Range`, the whole file (200) when
/// it does not. The `Range` headers it received are recorded.
fn range_server(body: Vec<u8>, honour: bool) -> (String, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let ranges: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = ranges.clone();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut conn) = conn else { continue };
            let (body, seen) = (body.clone(), seen.clone());
            std::thread::spawn(move || {
                let mut r = BufReader::new(conn.try_clone().unwrap());
                let mut range = String::new();
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) <= 2 {
                        break;
                    }
                    if let Some(v) = h
                        .trim_end()
                        .strip_prefix("Range: ")
                        .or_else(|| h.trim_end().strip_prefix("range: "))
                    {
                        range = v.to_owned();
                    }
                }
                seen.lock().unwrap().push(range.clone());
                let (status, slice) = match range.strip_prefix("bytes=").filter(|_| honour) {
                    Some(spec) => {
                        let (a, b) = spec.split_once('-').unwrap();
                        let start: usize = a.parse().unwrap();
                        let end: usize = b.parse().map_or(body.len() - 1, |e: usize| e.min(body.len() - 1));
                        ("206 Partial Content", body[start..=end].to_vec())
                    }
                    None => ("200 OK", body.clone()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    slice.len()
                );
                let _ = conn.write_all(head.as_bytes());
                let _ = conn.write_all(&slice);
            });
        }
    });
    (format!("http://{addr}/file"), ranges)
}

fn read_stream(r: StreamResponse) -> Vec<u8> {
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut { r.body }, &mut out).unwrap();
    out
}

fn file() -> Vec<u8> {
    (0..=255u8).cycle().take(1000).collect()
}

#[test]
fn a_range_is_asked_for_and_a_server_that_honours_it_sends_only_that() {
    let (url, ranges) = range_server(file(), true);
    let c = Client::new(Duration::from_secs(10));
    let ctx = Context::background();
    let r = c.get_stream_range(&ctx, &url, 100, None).unwrap();
    assert_eq!((r.status, r.content_length), (206, Some(900)));
    assert_eq!(read_stream(r), file()[100..]);
    let r = c.get_stream_range(&ctx, &url, 100, Some(199)).unwrap();
    assert_eq!(read_stream(r), file()[100..200]);
    assert_eq!(*ranges.lock().unwrap(), ["bytes=100-", "bytes=100-199"]);
}

#[test]
fn a_server_that_ignores_the_range_gets_the_same_result_by_dropping_the_start() {
    let (url, _) = range_server(file(), false);
    let c = Client::new(Duration::from_secs(10));
    let ctx = Context::background();
    let r = c.get_stream_range(&ctx, &url, 300, None).unwrap();
    assert_eq!((r.status, r.content_length), (206, Some(700)));
    assert_eq!(read_stream(r), file()[300..]);
    let r = c.get_stream_range(&ctx, &url, 300, Some(399)).unwrap();
    assert_eq!((r.status, r.content_length), (206, Some(100)));
    assert_eq!(read_stream(r), file()[300..400]);
}

#[test]
fn the_default_range_method_works_over_any_stream() {
    struct Whole(Vec<u8>);
    impl HttpStream for Whole {
        fn get_stream(&self, _: &Context, _: &str) -> anyhow::Result<StreamResponse> {
            Ok(StreamResponse {
                status: 200,
                content_length: Some(self.0.len() as u64),
                headers: Vec::new(),
                body: Box::new(std::io::Cursor::new(self.0.clone())),
            })
        }
    }
    let w = Whole(file());
    let ctx = Context::background();
    let r = w.get_stream_range(&ctx, "x", 990, None).unwrap();
    assert_eq!((r.status, r.content_length), (206, Some(10)));
    assert_eq!(read_stream(r), file()[990..]);
    assert_eq!(read_stream(w.get_stream_range(&ctx, "x", 0, Some(0)).unwrap()), vec![0]);
    // Past the end: nothing, not an error.
    assert!(read_stream(w.get_stream_range(&ctx, "x", 5000, None).unwrap()).is_empty());
}
