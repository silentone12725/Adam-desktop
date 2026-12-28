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

fn fnv64(b: &[u8]) -> String {
    let mut h = 14695981039346656037u64;
    for &c in b {
        h = (h ^ u64::from(c)).wrapping_mul(1099511628211);
    }
    format!("{}:{:x}", b.len(), h)
}

fn type_hex(b: &Box) -> String {
    hex(&b.typ().0)
}

/// Go's `DecodeFile` (normal, lazy `mdat` and start-on-moof) on 1,980 generated files: fragmented ones with
/// `styp` boxes and stray boxes, progressive ones, with flipped bytes and cuts. The same segments, fragments,
/// positions, kept `mdat`, lazy sizes and re-encoded bytes.
#[test]
fn decode_file_agrees_with_go() {
    let cases = load("files");
    assert!(cases.len() >= 1980);
    let (mut bad, mut ok) = (Vec::new(), 0);
    for (n, c) in cases.iter().enumerate() {
        let input = unb64(&c["in"]);
        let mode = c["mode"].as_str().unwrap();
        let flags = DecodeFlags {
            start_on_moof: mode == "moof",
        };
        let mut cur = Cursor::new(&input);
        let got = if mode == "lazy" {
            decode_file_lazy(&mut cur, flags)
        } else {
            decode_file(&mut cur, flags)
        };
        let want_err = c["err"].as_bool().unwrap();
        let mut f = match (got, want_err) {
            (Ok(f), false) => f,
            (Err(_), true) => continue,
            (Ok(_), true) => {
                bad.push(format!("case {n} ({mode}): go failed, rust decoded"));
                continue;
            }
            (Err(e), false) => {
                bad.push(format!("case {n} ({mode}): go decoded, rust failed: {e}"));
                continue;
            }
        };
        let why = (|| -> Option<String> {
            let want_children: Vec<String> = c["children"]
                .as_array()
                .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
                .unwrap_or_default();
            let kids: Vec<String> = f.child_types().iter().map(|t| hex(&t.0)).collect();
            if kids != want_children {
                return Some(format!("children {kids:?} want {want_children:?}"));
            }
            if f.is_fragmented() != c["fragmented"].as_bool().unwrap_or(false)
                || f.init.is_some() != c["has_init"].as_bool().unwrap_or(false)
            {
                return Some("fragmented or init differs".into());
            }
            let mdat = f.mdat.as_ref().map_or(-1, |m| (m.size() - m.header_size()) as i64);
            if mdat
                != c["mdat"]
                    .as_i64()
                    .unwrap_or(0)
                    .max(if c["mdat"].is_null() { 0 } else { -1 })
                && !(c["mdat"].is_null() && mdat == 0)
            {
                return Some(format!("progressive mdat {mdat} want {}", c["mdat"]));
            }
            let want_segs = c["segs"].as_array().cloned().unwrap_or_default();
            if f.segments.len() != want_segs.len() {
                return Some(format!("{} segments want {}", f.segments.len(), want_segs.len()));
            }
            for (s, w) in f.segments.iter().zip(&want_segs) {
                if s.styp.is_some() != w["styp"].as_bool().unwrap() || s.start_pos != w["start"].as_u64().unwrap() {
                    return Some("segment styp or start differs".into());
                }
                let wf = w["frags"].as_array().cloned().unwrap_or_default();
                if s.fragments.len() != wf.len() {
                    return Some(format!("{} fragments want {}", s.fragments.len(), wf.len()));
                }
                for (fr, w) in s.fragments.iter().zip(&wf) {
                    let kids: Vec<String> = fr.children.iter().map(type_hex).collect();
                    let want: Vec<String> = w["children"]
                        .as_array()
                        .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
                        .unwrap_or_default();
                    if fr.start_pos != w["start"].as_u64().unwrap() || kids != want {
                        return Some(format!("fragment start/children differ: {kids:?} vs {want:?}"));
                    }
                    if let Some(m) = fr.mdat()
                        && m.is_lazy()
                    {
                        if m.lazy_data_size != w["lazy"].as_u64().unwrap_or(0) {
                            return Some("lazy size differs".into());
                        }
                        let k = m.lazy_data_size.min(8) as i64;
                        let peek = m
                            .read_data(
                                m.start_pos as i64 + m.header_size() as i64,
                                k,
                                Some(&mut Cursor::new(&input)),
                            )
                            .map(|b| fnv64(&b))
                            .ok();
                        if peek.as_deref() != w["peek"].as_str() {
                            return Some(format!("lazy read {peek:?} want {}", w["peek"]));
                        }
                    }
                }
            }
            None
        })();
        if let Some(why) = why {
            bad.push(format!("case {n} ({mode}): {why}"));
            continue;
        }
        if mode != "lazy" {
            let mut out = Vec::new();
            let enc_err = f.encode(&mut out).is_err();
            if enc_err != c["enc_err"].as_bool().unwrap_or(false)
                || (!enc_err && fnv64(&out) != c["enc"].as_str().unwrap_or(""))
            {
                bad.push(format!("case {n} ({mode}): encoded file differs (rust err {enc_err})"));
                continue;
            }
            let mut tree = Vec::new();
            if f.encode_box_tree(&mut tree).is_ok()
                && !c["tree"].is_null()
                && fnv64(&tree) != c["tree"].as_str().unwrap()
            {
                bad.push(format!("case {n} ({mode}): box-tree encoding differs"));
                continue;
            }
        }
        ok += 1;
    }
    assert!(ok > 400, "too few files compared: {ok}");
    assert!(
        bad.is_empty(),
        "{} of {} differ; first ones:\n{}",
        bad.len(),
        cases.len(),
        bad.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// A box nested inside itself, 8 bytes a level, used to overflow the stack and abort the whole engine.
#[test]
fn deeply_nested_containers_are_refused_not_a_stack_overflow() {
    for name in [b"traf", b"trak", b"moov"] {
        let depth = 20_000u32;
        let mut data = Vec::new();
        for i in 0..depth {
            data.extend_from_slice(&(8 * (depth - i)).to_be_bytes());
            data.extend_from_slice(name);
        }
        let r = std::thread::Builder::new()
            .stack_size(512 << 10)
            .spawn(move || crate::decode::decode_box(0, &mut std::io::Cursor::new(data)).is_err())
            .unwrap()
            .join();
        assert_eq!(r.ok(), Some(true), "{}", String::from_utf8_lossy(name));
    }
}

#[test]
fn a_senc_that_only_claims_samples_is_written_without_counting_them() {
    // 16 bytes: no IVs, no subsamples, four billion samples.
    let mut b = vec![0, 0, 0, 16];
    b.extend_from_slice(b"senc");
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&u32::MAX.to_be_bytes());
    let senc = decode_box(0, &mut Cursor::new(b.clone())).unwrap();
    let t = std::time::Instant::now();
    assert_eq!(senc.encode_to_vec().unwrap(), b);
    assert!(t.elapsed() < std::time::Duration::from_secs(1), "{:?}", t.elapsed());
}

#[test]
fn a_senc_too_short_for_its_large_header_is_an_error() {
    let mut b = vec![0, 0, 0, 1];
    b.extend(*b"senc");
    b.extend(20u64.to_be_bytes());
    b.extend([0u8; 4]);
    assert!(crate::decode_box(0, &mut b.as_slice()).is_err());
}
