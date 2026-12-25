//! A station started against a fake server: what is asked for, and how each failure ends the stream.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_http::{HttpClient, HttpGet, HttpResponse};

use super::radio::{RadioStream, fetch_radio_assets, radio_key};

#[derive(Default)]
struct Server {
    /// (part of the address, status, body), the first that matches.
    answers: Vec<(&'static str, u16, String)>,
    seen: Mutex<Vec<(String, HashMap<String, String>)>>,
}

impl Server {
    fn answer(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
        let h = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        self.seen.lock().unwrap().push((url.to_owned(), h));
        let (_, status, body) = self
            .answers
            .iter()
            .find(|(part, _, _)| url.contains(part))
            .ok_or_else(|| anyhow!("unreachable {url}"))?;
        Ok(HttpResponse {
            status: *status,
            body: Box::new(Cursor::new(body.clone().into_bytes())),
        })
    }
}

impl HttpGet for Server {
    fn get(&self, _: &Context, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
        self.answer(url, headers)
    }
}

impl HttpClient for Server {
    fn post(&self, _: &Context, url: &str, headers: &[(&str, &str)], _: &[u8]) -> Result<HttpResponse> {
        self.answer(url, headers)
    }
}

const ASSETS: &str =
    r#"{"results":{"assets":[{"url":"https://cdn.test/a/master.m3u8","keyServerUrl":"https://keys.test/k"}]}}"#;
const MASTER: &str = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=256000\nhigh.m3u8\nlow.m3u8\n";

fn server(answers: &[(&'static str, u16, &str)]) -> Arc<Server> {
    Arc::new(Server {
        answers: answers.iter().map(|(p, s, b)| (*p, *s, (*b).to_owned())).collect(),
        seen: Default::default(),
    })
}

/// Reads the whole stream and gives its error.
fn failure(s: Arc<Server>) -> String {
    let st = RadioStream::start(&Context::background(), s, "ra.1", "", "dev", "user").expect("starts");
    let mut out = Vec::new();
    let e = st.reader().read_to_end(&mut out).expect_err("the stream fails");
    assert!(out.is_empty());
    assert_eq!(st.error().as_deref(), Some(e.to_string().as_str()));
    e.to_string()
}

#[test]
fn the_station_is_asked_for_with_both_tokens_and_its_hash() {
    let s = server(&[("play/assets", 200, ASSETS)]);
    let a = fetch_radio_assets(&*s, &Context::background(), "ra.1 2", "h&1", "dev", "user", false).unwrap();
    assert_eq!(a.playlist_url, "https://cdn.test/a/master.m3u8");
    assert_eq!(a.key_server_url, "https://keys.test/k");
    let seen = s.seen.lock().unwrap();
    assert!(seen[0].0.contains("hasDrm=false&id=ra.1%202&"), "{}", seen[0].0);
    assert!(seen[0].0.ends_with("&stationHash=h%261"), "{}", seen[0].0);
    assert_eq!(seen[0].1["Authorization"], "Bearer dev");
    assert_eq!(seen[0].1["Media-User-Token"], "user");
}

#[test]
fn a_station_without_a_stream_does_not_start() {
    for (status, body, want) in [
        (403, "{}", "HTTP 403"),
        (200, "nonsense", "no stream for ra.1"),
        (200, r#"{"results":{"assets":[]}}"#, "no stream for ra.1"),
        (
            200,
            r#"{"results":{"assets":[{"url":"https://x"}]}}"#,
            "no stream for ra.1",
        ),
    ] {
        let s = server(&[("play/assets", status, body)]);
        let e = RadioStream::start(&Context::background(), s, "ra.1", "", "d", "u")
            .err()
            .expect("refused");
        assert!(e.to_string().contains(want), "{e}");
        // The query (which names the station) stays out of the message.
        assert!(!e.to_string().contains("hasDrm"), "{e}");
    }
}

#[test]
fn a_broken_playlist_ends_the_stream_with_its_reason() {
    let base = ("play/assets", 200, ASSETS);
    assert!(failure(server(&[base, ("master", 404, "")])).contains("HTTP 404"));
    assert!(failure(server(&[base, ("master", 200, "#EXTM3U\n")])).contains("no variant"));
    assert!(failure(server(&[base, ("master", 200, MASTER), ("high", 200, "#EXTM3U\n")])).contains("empty playlist"));
    let clear = "#EXT-X-MEDIA-SEQUENCE:1\n#EXTINF:4,\ns.m4s\n#EXT-X-ENDLIST\n";
    assert!(failure(server(&[base, ("master", 200, MASTER), ("high", 200, clear)])).contains("without a Widevine key"));
}

#[test]
fn a_refused_or_unusable_licence_is_reported() {
    let ctx = Context::background();
    // A pssh box holding a small Widevine header.
    let pssh = "AAAAPnBzc2gAAAAA7e+LqXnWSs6jyCfc1R0h7QAAAB4iFnNoYWthX2NlYzIwZmQ4ZWQ1ZTNjNWJI49yVmwY=";
    let s = server(&[("keys", 403, r#"{"errorCode":-42604}"#)]);
    let e = radio_key(&*s, &ctx, "https://keys.test/k", pssh, "data:x", "dev", "user").expect_err("refused");
    assert_eq!(e.to_string(), "radio licence refused (HTTP 403, code -42604)");
    assert_eq!(s.seen.lock().unwrap()[0].1["X-Apple-Music-User-Token"], "user");
    let s = server(&[("keys", 200, r#"{"license":"aGVsbG8="}"#)]);
    let e = radio_key(&*s, &ctx, "https://keys.test/k", pssh, "data:x", "dev", "user").expect_err("garbage");
    assert!(e.to_string().starts_with("radio licence:"), "{e}");
    assert!(radio_key(&*s, &ctx, "https://keys.test/k", "!!", "d", "a", "b").is_err());
}

#[test]
fn a_live_reader_refuses_positions_a_live_stream_does_not_have() {
    use std::io::{Seek, SeekFrom};
    let s = server(&[("play/assets", 200, ASSETS)]);
    let st = RadioStream::start(&Context::background(), s, "ra.1", "", "dev", "user").expect("starts");
    let mut r = st.reader();
    assert_eq!(r.read(&mut []).unwrap(), 0);
    assert_eq!(r.seek(SeekFrom::Start(5)).unwrap(), 5);
    assert_eq!(r.seek(SeekFrom::Current(-5)).unwrap(), 0);
    assert_eq!(
        r.seek(SeekFrom::Current(-1)).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert_eq!(
        r.seek(SeekFrom::End(0)).unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
    st.abort();
    // Woken with the end of the data (or the failure that had already ended it), not left waiting.
    let mut out = Vec::new();
    let _ = r.read_to_end(&mut out);
    assert!(out.is_empty());
}
