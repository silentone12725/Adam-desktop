use std::io::{Cursor, Read};
use std::sync::{Arc, Mutex};

use bad_apple_core::context::Context;
use bad_apple_http::{HttpGet, HttpResponse};
use flate2::read::GzDecoder;
use serde_json::Value;

use super::*;

fn gz_lines(name: &str) -> Vec<Value> {
    let path = format!("{}/../../testdata/compat/lyrics/{name}", env!("CARGO_MANIFEST_DIR"));
    let mut text = String::new();
    GzDecoder::new(std::fs::File::open(path).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn outcome(r: Result<String>) -> (String, String) {
    match r {
        Ok(o) => (o, String::new()),
        Err(e) => (String::new(), e.to_string()),
    }
}

#[test]
fn conversions_agree_with_go_on_every_document() {
    let cases = gz_lines("convert.jsonl.gz");
    assert!(cases.len() >= 5000);
    let mut failures = Vec::new();
    for c in &cases {
        let input = s(&c["in"]);
        for (name, got) in [
            ("lrc", ttml_to_lrc(input)),
            ("srt", ttml_to_srt(input)),
            ("vtt", ttml_to_vtt(input)),
        ] {
            let want_err = s(&c[format!("{name}_err")]);
            let want_out = s(&c[name]);
            let (out, err) = outcome(got);
            // Go returns the partial output next to an error only as "", so compare the error, then the text
            if err != want_err || (want_err.is_empty() && out != want_out) {
                failures.push(format!(
                    "{name}: {input:?}\n  go:   {want_out:?} / {want_err:?}\n  rust: {out:?} / {err:?}"
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} disagree; first:\n{}",
        failures.len(),
        cases.len() * 3,
        failures.iter().take(5).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn malformed_xml_is_reported_the_way_go_reports_it() {
    let cases = gz_lines("soup.jsonl.gz");
    assert!(cases.len() >= 30000);
    let mut failures = Vec::new();
    let (mut ok, mut errs) = (0, 0);
    for c in &cases {
        let input = s(&c["in"]);
        for (name, got) in [("lrc", ttml_to_lrc(input)), ("srt", ttml_to_srt(input))] {
            let want_err = s(&c[format!("{name}_err")]);
            let (out, err) = outcome(got);
            if want_err.is_empty() {
                ok += 1
            } else {
                errs += 1
            }
            if err != want_err || (want_err.is_empty() && out != s(&c[name])) {
                failures.push(format!(
                    "{name}: {input:?}\n  go:   {:?} / {want_err:?}\n  rust: {out:?} / {err:?}",
                    s(&c[name])
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} disagree; first:\n{}",
        failures.len(),
        failures.iter().take(8).cloned().collect::<Vec<_>>().join("\n")
    );
    assert!(ok > 500 && errs > 5000, "{ok} ok, {errs} errors");
}

#[test]
fn time_values_agree_with_go() {
    for c in gz_lines("times.jsonl.gz") {
        let v = s(&c["in"]);
        assert_eq!(parse_ttml_ms(v), c["ms"].as_i64().unwrap(), "{v:?}");
        assert_eq!(ms_to_sub_time(parse_ttml_ms(v), '.'), s(&c["sub"]), "{v:?}");
        match ttml_time_ms(v) {
            Ok(ms) => {
                assert_eq!(s(&c["ok_err"]), "", "{v:?}");
                assert_eq!(ms.to_string(), s(&c["ok_ms"]), "{v:?}");
            }
            Err(e) => assert_eq!(e.to_string(), s(&c["ok_err"]), "{v:?}"),
        }
        assert_eq!(parse_syllable_time(v, 0).unwrap_or_default(), s(&c["lrc"]), "{v:?}");
    }
}

type Request = (String, Vec<(String, String)>);

struct Fake {
    status: u16,
    body: Vec<u8>,
    reqs: Mutex<Vec<Request>>,
}

impl HttpGet for Fake {
    fn get(&self, _ctx: &Context, url: &str, headers: &[(&str, &str)]) -> anyhow::Result<HttpResponse> {
        self.reqs.lock().unwrap().push((
            url.to_string(),
            headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        ));
        Ok(HttpResponse {
            status: self.status,
            body: Box::new(Cursor::new(self.body.clone())),
        })
    }
}

#[test]
fn get_context_sends_and_returns_what_go_does() {
    let cases = gz_lines("fetch.jsonl.gz");
    assert!(cases.len() >= 600);
    let mut sent = 0;
    for c in &cases {
        let a: Vec<&str> = c["args"].as_array().unwrap().iter().map(s).collect();
        // `raw` holds the body as sent, in base64 (`body` is lossy where it has invalid UTF-8)
        let fake = Arc::new(Fake {
            status: c["status"].as_u64().unwrap() as u16,
            body: base64::Engine::decode(&base64::engine::general_purpose::STANDARD, s(&c["raw"])).unwrap(),
            reqs: Mutex::default(),
        });
        let lyrics = Lyrics::new(fake.clone());
        let got = lyrics.get_context(&Context::background(), a[0], a[1], a[2], a[3], a[4], a[5], a[6]);
        let want_err = s(&c["err"]);
        let (out, err) = outcome(got);
        // Go dereferences a nil pointer on a `null` body and panics; the oracle records that as "null"
        let err = if err == "lyrics: null response" {
            "null".to_string()
        } else {
            err
        };
        assert_eq!(err, want_err, "{c}");
        if want_err.is_empty() {
            assert_eq!(out, s(&c["out"]), "{c}");
        }
        let reqs = fake.reqs.lock().unwrap();
        if a[6].len() < 50 {
            assert!(reqs.is_empty(), "a short user token is refused before any request");
            continue;
        }
        sent += 1;
        let (url, headers) = &reqs[0];
        assert_eq!(url, s(&c["url"]), "{c}");
        let mut got: Vec<_> = headers.iter().filter(|(k, _)| k != "User-Agent").cloned().collect();
        got.sort();
        let mut want: Vec<(String, String)> = c["header"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), s(v).to_string()))
            .collect();
        want.sort();
        assert_eq!(got, want, "{c}");
        assert!(headers.contains(&("User-Agent".into(), USER_AGENT.into())));
    }
    assert!(sent > 300);
}

#[test]
fn replies_decode_like_unmarshal_into_song_lyrics() {
    let cases = gz_lines("reply.jsonl.gz");
    assert!(cases.len() >= 30000);
    let mut failures = Vec::new();
    for c in &cases {
        let raw = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, s(&c["raw"])).unwrap();
        let want_syntax = s(&c["syntax"]);
        match bad_apple_core::jsontree::parse(&raw) {
            Err(e) => {
                if e.0 != want_syntax {
                    failures.push(format!(
                        "{:?}: go {want_syntax:?}, rust {:?}",
                        String::from_utf8_lossy(&raw),
                        e.0
                    ));
                }
            }
            Ok(_) if !want_syntax.is_empty() => {
                failures.push(format!(
                    "{:?}: go rejects with {want_syntax:?}, rust reads it",
                    String::from_utf8_lossy(&raw)
                ));
            }
            Ok(_) => {
                let got = read_reply(&raw);
                let want = if c["nil"].as_bool().unwrap() {
                    Reply::Null
                } else {
                    let n = c["n"].as_u64().unwrap() as usize;
                    Reply::Entries {
                        n,
                        first: (n > 0).then(|| (s(&c["ttml"]).to_string(), s(&c["loc"]).to_string())),
                    }
                };
                if got != want {
                    failures.push(format!(
                        "{:?}: go {want:?}, rust {got:?}",
                        String::from_utf8_lossy(&raw)
                    ));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} disagree; first:\n{}",
        failures.len(),
        cases.len(),
        failures.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn converters_reject_malformed_ttml() {
    for input in ["<x/>", "<tt/>", r#"<tt itunes:timing="Word"/>"#] {
        assert!(ttml_to_lrc(input).is_err(), "{input}");
        assert!(ttml_to_vtt(input).is_err(), "{input}");
    }
}

#[test]
fn begin_time_fractions_are_read_by_digit_position() {
    for (input, want) in [
        ("12.5", (0, 12, 50)),
        ("1.05", (0, 1, 5)),
        ("9.527", (0, 9, 52)),
        ("1:02.3", (1, 2, 30)),
        ("01:02:03.450", (62, 3, 45)),
        ("7s", (0, 7, 0)),
    ] {
        assert_eq!(parse_lrc_begin_time(input).unwrap(), want, "{input}");
    }
    assert!(parse_lrc_begin_time("abc").is_err());
    for (input, want) in [
        ("12.5", 12500),
        ("01:05.5", 65500),
        ("1:02:03.450", 3_723_450),
        ("9.527", 9527),
        ("42", 42000),
        ("3.25s", 3250),
    ] {
        assert_eq!(parse_ttml_ms(input), want, "{input}");
    }
}

#[test]
fn the_syllable_converter_skips_comments() {
    let ttml = r#"<tt itunes:timing="Word"><body><div><p><!-- note --><span begin="1.5" end="2">Hi</span></p></div></body></tt>"#;
    assert_eq!(ttml_to_lrc(ttml).unwrap(), "[00:01.50]<00:01.50>Hi<00:02.00>");
}

fn meta_of(xml: &str) -> (Document, NodeId) {
    let doc = Document::parse(xml).unwrap();
    let root = doc.child_elements(doc.root())[0];
    (doc, root)
}

#[test]
fn translation_comes_from_its_own_section_and_never_from_the_transliteration() {
    let (doc, meta) = meta_of(
        r#"<iTunesMetadata>
  <transliterations><transliteration><text for="L1" text="konnichiwa"/></transliteration></transliterations>
  <translations><translation><text for="L1" text="hello"/></translation></translations>
</iTunesMetadata>"#,
    );
    assert_eq!(find_trans_text(&doc, Some(meta), "L1"), "hello");
    assert_eq!(find_translit_text(&doc, Some(meta), "L1"), "konnichiwa");
    let (doc, meta) = meta_of(
        r#"<iTunesMetadata>
  <transliterations><transliteration><text for="L1" text="konnichiwa"/></transliteration></transliterations>
  <translations><translation><text for="L2" text="other"/></translation></translations>
</iTunesMetadata>"#,
    );
    assert_eq!(find_trans_text(&doc, Some(meta), "L1"), "");
}

#[test]
fn syllabic_annotations_keep_both_lines() {
    let (doc, meta) = meta_of(
        r#"<iTunesMetadata>
  <transliterations><transliteration><text for="L1"><span begin="1.5">ko</span><span begin="1.9">n</span></text></transliteration></transliterations>
  <translations><translation><text for="L1" text="hello"/></translation></translations>
</iTunesMetadata>"#,
    );
    let (translit, trans) = build_syllabic_annotations(&doc, Some(meta), "L1", "");
    assert!(!translit.is_empty());
    assert!(trans.ends_with("hello"), "{trans}");
    assert_ne!(translit, trans);
}

#[test]
fn a_key_with_path_syntax_is_not_looked_up() {
    let (doc, meta) = meta_of(r#"<m><t><text for="a'b"/></t></m>"#);
    let t = doc.find_child(meta, "t").unwrap();
    for key in ["a'b", "a\"b", "a[b]", "a\\b"] {
        assert!(text_for(&doc, t, false, key).is_none(), "{key}");
    }
}

#[test]
fn a_transport_error_is_returned() {
    struct Down;
    impl HttpGet for Down {
        fn get(&self, _: &Context, _: &str, _: &[(&str, &str)]) -> anyhow::Result<HttpResponse> {
            Err(anyhow!("offline"))
        }
    }
    let long = "m".repeat(60);
    let err = Lyrics::new(Arc::new(Down))
        .get_context(&Context::background(), "us", "1", "lyrics", "en", "lrc", "tok", &long)
        .unwrap_err();
    assert!(err.to_string().contains("offline"));
}
