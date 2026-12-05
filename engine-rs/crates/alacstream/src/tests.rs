use super::*;
use bad_apple_mp4::{AudioSampleEntry, decode_box};
use flate2::read::GzDecoder;
use serde_json::Value;
use std::io::{BufRead, Cursor};

fn load(name: &str) -> Vec<Value> {
    let path = format!(
        "{}/../../testdata/compat/mp4/{name}.jsonl.gz",
        env!("CARGO_MANIFEST_DIR")
    );
    let f = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    std::io::BufReader::new(GzDecoder::new(f))
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
        .collect()
}

fn unb64(v: &Value) -> Vec<u8> {
    base64::Engine::decode(&base64::engine::general_purpose::STANDARD, v.as_str().unwrap()).unwrap()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn end_name(e: &Error) -> &'static str {
    match e {
        Error::Eof => "eof",
        Error::UnexpectedEof => "unexpected-eof",
        Error::Msg(_) => "error",
    }
}

/// Go's init-segment path (read, sanitize, encode) on 2,100 generated and damaged init segments.
#[test]
fn init_segments_agree_with_go() {
    let cases = load("init");
    assert!(cases.len() > 1500, "fixture truncated: {}", cases.len());
    let mut bad = Vec::new();
    let mut sanitized_ok = 0;
    for c in &cases {
        let input = unb64(&c["in"]);
        // The box-by-box view.
        let mut r = Cursor::new(&input);
        let mut offset = 0u64;
        let mut got: Vec<Value> = Vec::new();
        let end = loop {
            if got.len() >= 64 {
                break "limit";
            }
            match decode_box(offset, &mut r) {
                Ok(b) => {
                    let mut rec = serde_json::json!({"type": hex(&b.typ().0), "size": b.size()});
                    match b.encode_to_vec() {
                        Ok(e) => rec["enc"] = hex(&e).into(),
                        Err(_) => rec["enc_err"] = true.into(),
                    }
                    offset += b.size();
                    got.push(rec);
                }
                Err(e) => break end_name(&e),
            }
        };
        let norm = |v: &Value| {
            let mut v = v.clone();
            if v["enc"].is_null() {
                v["enc"] = "".into();
            }
            if v["enc_err"].is_null() {
                v["enc_err"] = false.into();
            }
            v
        };
        let want: Vec<Value> = c["boxes"].as_array().unwrap().iter().map(norm).collect();
        let got: Vec<Value> = got.iter().map(norm).collect();
        if got != want || end != c["end"].as_str().unwrap() {
            bad.push(format!(
                "boxes of {}: rust {} boxes ending {end}, go {} ending {}",
                hex(&input[..input.len().min(24)]),
                got.len(),
                want.len(),
                c["end"]
            ));
            continue;
        }
        // The init-segment view.
        match (read_init_segment(&mut Cursor::new(&input)), c.get("init")) {
            (Err(_), None) => {}
            (Ok(_), None) => bad.push("rust read an init segment that go refused".to_string()),
            (Err((e, _)), Some(_)) => bad.push(format!("rust refused an init segment that go read: {e}")),
            (Ok((mut init, off)), Some(w)) => {
                let sanitize_err = sanitize_init(Some(&mut init)).is_err();
                let out = init.encode_to_vec();
                let ok = off == w["offset"].as_u64().unwrap()
                    && sanitize_err == w["sanitize_err"].as_bool().unwrap()
                    && match &out {
                        Ok(o) => !w["enc_err"].as_bool().unwrap_or(false) && hex(o) == w["out"].as_str().unwrap(),
                        Err(_) => w["enc_err"].as_bool().unwrap_or(false),
                    };
                if !ok {
                    bad.push(format!(
                        "init of {}: sanitize_err rust {sanitize_err} go {}",
                        hex(&input[..input.len().min(24)]),
                        w["sanitize_err"]
                    ));
                }
                sanitized_ok += usize::from(!sanitize_err);
            }
        }
    }
    assert!(sanitized_ok > 100, "too few segments sanitised: {sanitized_ok}");
    assert!(
        bad.is_empty(),
        "{} of {} cases differ; first ones:\n{}",
        bad.len(),
        cases.len(),
        bad.iter().take(10).cloned().collect::<Vec<_>>().join("\n")
    );
}

// ── init_fragment_test.go ───────────────────────────────────────────────────────────────────

fn audio_init(entries: &[&str]) -> InitSegment {
    let mut init = InitSegment::create_empty();
    init.add_empty_track(44100, "audio", "und");
    let stsd = init
        .moov_mut()
        .unwrap()
        .traks_mut()
        .next()
        .unwrap()
        .mdia_mut()
        .unwrap()
        .minf_mut()
        .unwrap()
        .stbl_mut()
        .unwrap()
        .stsd_mut()
        .unwrap();
    for name in entries {
        stsd.add_child(Box::Audio(AudioSampleEntry::create(name, 2, 16, 44100, None)));
    }
    init
}

#[test]
fn sanitize_init_rejects_unusable_tracks() {
    let mut two = InitSegment::create_empty();
    two.add_empty_track(44100, "audio", "und");
    two.add_empty_track(44100, "audio", "und");
    assert!(sanitize_init(None).is_err(), "nil");
    for (name, mut init) in [
        ("no moov", InitSegment::new()),
        ("no tracks", InitSegment::create_empty()),
        ("two tracks", two),
        ("differing entries", audio_init(&["alac", "enca"])),
        ("three entries", audio_init(&["alac", "alac", "alac"])),
    ] {
        assert!(sanitize_init(Some(&mut init)).is_err(), "{name}: want an error");
    }
    let mut no_stsd = audio_init(&[]);
    no_stsd
        .moov_mut()
        .unwrap()
        .traks_mut()
        .next()
        .unwrap()
        .mdia_mut()
        .unwrap()
        .minf_mut()
        .unwrap()
        .stbl_mut()
        .unwrap()
        .remove_stsd();
    let e = sanitize_init(Some(&mut no_stsd)).unwrap_err();
    assert!(
        e.contains("sample description"),
        "a track with no stsd must be refused, got {e}"
    );
}

#[test]
fn sanitize_init_collapses_duplicate_entries_and_adds_mvex() {
    let mut init = audio_init(&["alac", "alac"]);
    init.moov_mut().unwrap().children.retain(|c| !matches!(c, Box::Mvex(_)));
    sanitize_init(Some(&mut init)).unwrap();
    let moov = init.moov().unwrap();
    let stsd = moov
        .trak()
        .unwrap()
        .mdia()
        .unwrap()
        .minf()
        .unwrap()
        .stbl()
        .unwrap()
        .stsd()
        .unwrap();
    assert_eq!(
        (stsd.sample_count, stsd.children.len()),
        (1, 1),
        "duplicate sample entries must collapse to one"
    );
    let trex = moov
        .mvex()
        .and_then(|m| m.trex())
        .expect("a missing mvex must be injected so players know the file is fragmented");
    assert_eq!(trex.track_id, moov.trak().unwrap().tkhd().unwrap().track_id);
    assert_eq!(trex.default_sample_duration, 4096);

    let mut single = audio_init(&["alac"]);
    assert!(
        sanitize_init(Some(&mut single)).is_ok() && single.moov().unwrap().mvex().is_some(),
        "a single entry is fine and keeps its mvex"
    );
}
