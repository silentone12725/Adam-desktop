use super::*;
use crate::safehttp::redact_url;
use serde_json::Value;

fn cases() -> Vec<Value> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/compat/url/cases.json.gz");
    let f = std::fs::File::open(path).expect("fixture written by internal/safehttp TestURLCompatWrite");
    serde_json::from_reader(flate2::read::GzDecoder::new(f)).unwrap()
}

/// Every case Go recorded: parse then String, resolve against a base, and RedactURL.
#[test]
fn agrees_with_go_net_url_on_the_recorded_corpus() {
    let mut bad = Vec::new();
    let mut n = 0;
    for c in cases() {
        n += 1;
        let kind = c["kind"].as_str().unwrap();
        let input = c["in"].as_str().unwrap();
        let want_err = c["err"].as_bool().unwrap_or(false);
        let want = c["out"].as_str().unwrap_or("");
        let got: Result<String, String> = match kind {
            "parse" => parse(input).map(|u| u.string()).map_err(|e| e.0),
            "resolve" => {
                let base = parse(c["base"].as_str().unwrap()).unwrap();
                base.parse(input).map(|u| u.string()).map_err(|e| e.0)
            }
            "redact" => Ok(redact_url(input)),
            k => panic!("unknown kind {k}"),
        };
        let ok = match &got {
            Ok(s) => !want_err && s == want,
            Err(_) => want_err,
        };
        if !ok {
            bad.push(format!(
                "{kind} base={:?} in={input:?}: go {} {want:?}, rust {got:?}",
                c.get("base"),
                if want_err { "error" } else { "ok" }
            ));
        }
    }
    assert!(n > 5000, "fixture looks truncated ({n} cases)");
    assert!(
        bad.is_empty(),
        "{} of {n} cases differ, first ones:\n{}",
        bad.len(),
        bad.iter().take(25).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn resolves_the_playlist_shapes_the_engine_sees() {
    let base = parse("https://aod.itunes.apple.com/a/b/master.m3u8?t=1").unwrap();
    assert_eq!(
        base.parse("sub/seg1.m4s").unwrap().string(),
        "https://aod.itunes.apple.com/a/b/sub/seg1.m4s"
    );
    assert_eq!(
        base.parse("../x.m3u8").unwrap().string(),
        "https://aod.itunes.apple.com/a/x.m3u8"
    );
    assert_eq!(
        base.parse("/root.m3u8").unwrap().string(),
        "https://aod.itunes.apple.com/root.m3u8"
    );
    assert_eq!(base.parse("//cdn/x").unwrap().string(), "https://cdn/x");
}

#[test]
fn redact_drops_query_fragment_and_credentials() {
    assert_eq!(redact_url("https://u:p@h.test/a?token=1#f"), "https://h.test/a");
    assert_eq!(redact_url("http://[::1"), "<unparsable url>");
}
