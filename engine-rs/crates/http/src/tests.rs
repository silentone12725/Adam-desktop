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
                let mut headers = Vec::new();
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) <= 2 {
                        break;
                    }
                    if let Some((k, v)) = h.trim_end().split_once(": ") {
                        headers.push((k.to_string(), v.to_string()));
                    }
                }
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
