use super::*;
use flate2::read::GzDecoder;
use serde_json::Value;
use std::io::{BufRead, Cursor};

pub(crate) fn load(name: &str) -> Vec<Value> {
    let path = format!(
        "{}/../../testdata/compat/mp4/{name}.jsonl.gz",
        env!("CARGO_MANIFEST_DIR")
    );
    let f =
        std::fs::File::open(&path).unwrap_or_else(|e| panic!("{path}: {e} (written by alacstream TestMP4CompatWrite)"));
    std::io::BufReader::new(GzDecoder::new(f))
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
        .collect()
}

pub(crate) fn unb64(v: &Value) -> Vec<u8> {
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

/// Reads a stream box by box as `utils/alacstream` does and compares every box and the way it ends.
pub(crate) fn check_stream(c: &Value, bad: &mut Vec<String>) {
    let input = unb64(&c["in"]);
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
    let want: Vec<Value> = c["boxes"].as_array().unwrap().clone();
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
    let (got_n, want_n): (Vec<_>, Vec<_>) = (got.iter().map(norm).collect(), want.iter().map(norm).collect());
    if got_n != want_n || end != c["end"].as_str().unwrap() {
        bad.push(format!(
            "{}: rust {} boxes ending {end}, go {} ending {}",
            hex(&input[..input.len().min(40)]),
            got.len(),
            want.len(),
            c["end"]
        ));
    }
}

/// Go's DecodeBox and Encode on 4,800 generated and damaged streams of ftyp, free, skip, mdat and
/// unregistered boxes, including large-size headers, size 0, short bodies and cut headers.
#[test]
fn framing_agrees_with_go() {
    let cases = load("framing");
    assert!(cases.len() > 4000, "fixture truncated: {}", cases.len());
    let mut bad = Vec::new();
    for c in &cases {
        check_stream(c, &mut bad);
    }
    assert!(
        bad.is_empty(),
        "{} of {} streams differ; first ones:\n{}",
        bad.len(),
        cases.len(),
        bad.iter().take(10).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn a_large_mdat_header_is_kept_and_a_large_unknown_box_re_encodes_with_its_old_size() {
    let mut b = vec![0, 0, 0, 1];
    b.extend(b"mdat");
    b.extend(20u64.to_be_bytes());
    b.extend([1, 2, 3, 4]);
    let m = decode_box(0, &mut Cursor::new(&b)).unwrap();
    assert_eq!(m.encode_to_vec().unwrap(), b);
    let mut u = vec![0, 0, 0, 1];
    u.extend(b"zzzz");
    u.extend(18u64.to_be_bytes());
    u.extend([9, 9]);
    let ub = decode_box(0, &mut Cursor::new(&u)).unwrap();
    // 32-bit header holding 18, then the two payload bytes: not the 18 bytes it claims.
    assert_eq!(ub.encode_to_vec().unwrap(), [0, 0, 0, 18, b'z', b'z', b'z', b'z', 9, 9]);
}

#[test]
fn eof_is_only_clean_before_a_header() {
    assert_eq!(
        decode_box(0, &mut Cursor::new(Vec::<u8>::new())).unwrap_err(),
        Error::Eof
    );
    assert_eq!(
        decode_box(0, &mut Cursor::new(vec![0, 0, 0])).unwrap_err(),
        Error::UnexpectedEof
    );
    // A large-size header cut after its first eight bytes reads as a bare EOF in the fork.
    assert_eq!(
        decode_box(0, &mut Cursor::new(vec![0, 0, 0, 1, b'm', b'd', b'a', b't'])).unwrap_err(),
        Error::Eof
    );
}

/// Go's DecodeBox and Encode on 8,800 generated and damaged frma, schm, tenc, schi, sinf, pssh, sbgp, sgpd, saiz,
/// saio and senc boxes: valid ones, flipped bytes, wrong sizes and cut short.
#[test]
fn encryption_boxes_agree_with_go() {
    let cases = load("encboxes");
    assert!(cases.len() > 10000, "fixture truncated: {}", cases.len());
    let mut bad = Vec::new();
    let (mut senc_parsed, mut decoded) = (0, 0);
    for c in &cases {
        check_stream(c, &mut bad);
        decoded += usize::from(!c["boxes"].as_array().unwrap().is_empty());
        let Some(parse) = c.get("parse").and_then(Value::as_array) else {
            continue;
        };
        let input = unb64(&c["in"]);
        for p in parse {
            let iv = p["iv_size"].as_u64().unwrap() as u8;
            let Ok(Box::Senc(mut senc)) = decode_box(0, &mut Cursor::new(&input)) else {
                bad.push("senc: rust cannot decode what go parsed".into());
                continue;
            };
            let was = senc.read_but_not_parsed();
            let ok = senc.parse_read_box(iv).is_ok();
            let out = Box::Senc(senc.clone())
                .encode_to_vec()
                .map(|b| b.iter().map(|x| format!("{x:02x}")).collect::<String>());
            let good = was == p["was_unparsed"].as_bool().unwrap()
                && ok == p["ok"].as_bool().unwrap()
                && (!ok
                    || (out.as_deref().ok() == p["out"].as_str()
                        && senc.per_sample_iv_size() as u64 == p["got_iv_size"].as_u64().unwrap()));
            if !good {
                bad.push(format!("senc parse with iv size {iv}: rust ok={ok}, go ok={}", p["ok"]));
            }
            senc_parsed += usize::from(ok);
        }
    }
    assert!(
        decoded > 3000 && senc_parsed > 100,
        "too few cases decoded ({decoded}) or parsed ({senc_parsed})"
    );
    assert!(
        bad.is_empty(),
        "{} of {} streams differ; first ones:\n{}",
        bad.len(),
        cases.len(),
        bad.iter().take(10).cloned().collect::<Vec<_>>().join("\n")
    );
}
