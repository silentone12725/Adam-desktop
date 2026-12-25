use super::*;
use bad_apple_mp4::{AudioSampleEntry, Fragment, SubSamplePattern, decode_box};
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

/// Go's `TransformInit` (DecryptInit plus dropping the encryption sample groups) on 1,800 init segments with
/// `enca` entries, `sinf` boxes, sample groups and `pssh` boxes, damaged and not.
#[test]
fn transform_init_agrees_with_go() {
    let cases = load("transform");
    assert!(cases.len() > 1500, "fixture truncated: {}", cases.len());
    let (mut bad, mut transformed) = (Vec::new(), 0);
    for c in &cases {
        let input = unb64(&c["in"]);
        let Ok((mut init, _)) = read_init_segment(&mut Cursor::new(&input)) else {
            assert!(
                c.get("init").is_none() || c["init"].is_null(),
                "go read an init segment that rust refused"
            );
            continue;
        };
        let _ = sanitize_init(Some(&mut init));
        let Some(w) = c.get("init").filter(|w| !w.is_null()) else {
            // Go stopped before TransformInit (no mvex to read); nothing to compare.
            continue;
        };
        let (tracks, err) = transform_init(&mut init);
        let want_err = w["err"].as_bool().unwrap();
        if err.is_some() != want_err {
            bad.push(format!(
                "{}: err rust {err:?} go {want_err}",
                hex(&input[..input.len().min(24)])
            ));
            continue;
        }
        if w["panic"].as_bool().unwrap_or(false) {
            continue;
        }
        let want_tracks = w["tracks"].as_object().unwrap();
        let mut got = serde_json::Map::new();
        for (id, t) in &tracks {
            let mut rec = serde_json::Map::new();
            if let Some(s) = &t.sinf {
                rec.insert(
                    "sinf".into(),
                    hex(&Box::Sinf(s.clone()).encode_to_vec().unwrap()).into(),
                );
            }
            if let Some(x) = &t.trex {
                rec.insert(
                    "trex".into(),
                    hex(&Box::Trex(x.clone()).encode_to_vec().unwrap()).into(),
                );
            }
            got.insert(id.to_string(), rec.into());
        }
        let out = init.encode_to_vec().map(|o| hex(&o)).unwrap_or_default();
        if serde_json::Value::Object(got.clone()) != serde_json::Value::Object(want_tracks.clone())
            || out != w["out"].as_str().unwrap()
        {
            bad.push(format!(
                "{}: tracks or encoded init differ (rust {} tracks, go {})",
                hex(&input[..input.len().min(24)]),
                got.len(),
                want_tracks.len()
            ));
            continue;
        }
        transformed += usize::from(err.is_none());
    }
    assert!(transformed > 300, "too few transformed: {transformed}");
    assert!(
        bad.is_empty(),
        "{} of {} cases differ; first ones:\n{}",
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

fn enc(f: &mut Fragment) -> (String, bool) {
    match f.encode_to_vec() {
        Ok(b) => (fnv64(&b), false),
        Err(_) => (String::new(), true),
    }
}

/// Go's ReadNextFragment, GetFullSamples, Encode and RemoveEncryptionBoxes on 1,800 generated fragments of one
/// to eleven runs (the ALAC shape), with encryption boxes, stray boxes, a second fragment, flipped bytes and cuts.
#[test]
fn fragments_agree_with_go() {
    let cases = load("fragments");
    assert!(cases.len() > 1500, "fixture truncated: {}", cases.len());
    let (mut bad, mut ok_frags, mut ok_samples) = (Vec::new(), 0, 0);
    for c in &cases {
        let input = unb64(&c["in"]);
        let offset = c["offset"].as_u64().unwrap();
        let tag = format!("{}@{offset}", hex(&input[..input.len().min(20)]));
        let read = |input: &[u8]| read_next_fragment(&mut Cursor::new(input), offset);
        let (kind, new_off) = match read(&input) {
            Ok((Some(_), o)) => ("ok", o),
            Ok((None, o)) => ("none", o),
            Err((Error::Eof, o)) => ("error-eof", o),
            Err((Error::UnexpectedEof, o)) => ("error-unexpected-eof", o),
            Err((Error::Msg(_), o)) => ("error", o),
        };
        if kind != c["read"].as_str().unwrap() || new_off != c["new_off"].as_u64().unwrap() {
            bad.push(format!(
                "{tag}: read rust {kind}@{new_off}, go {}@{}",
                c["read"], c["new_off"]
            ));
            continue;
        }
        if kind != "ok" {
            continue;
        }
        ok_frags += 1;
        let fresh = || read(&input).unwrap().0.unwrap();
        let mut f = fresh();
        if f.children.len() as u64 != c["n_children"].as_u64().unwrap_or(0) {
            bad.push(format!("{tag}: {} children, go {}", f.children.len(), c["n_children"]));
            continue;
        }
        let (e, err) = enc(&mut f);
        if err != c["pre_err"].as_bool().unwrap_or(false) || (!err && e != c["pre_enc"].as_str().unwrap_or("")) {
            bad.push(format!("{tag}: encode rust err={err}, go err={}", c["pre_err"]));
            continue;
        }
        let track_id = fresh()
            .moof()
            .and_then(|m| m.traf())
            .and_then(|t| t.tfhd())
            .map_or(1, |t| t.track_id);
        for set in c["samples"].as_array().unwrap() {
            let trex_id = set["trex"].as_i64().unwrap();
            let _ = track_id;
            let mut f = fresh();
            let trex = (trex_id >= 0).then(|| bad_apple_mp4::Trex {
                default_sample_duration: 1024,
                default_sample_size: 16,
                ..bad_apple_mp4::Trex::create(trex_id as u32)
            });
            let got = f.get_full_samples(trex.as_ref());
            let want_err = set["err"].as_bool().unwrap();
            match (&got, want_err) {
                (Err(_), true) => {}
                (Ok(samples), false) => {
                    let want = set["samples"].as_array().cloned().unwrap_or_default();
                    let mdat_box = f.mdat().unwrap();
                    let mine: Vec<Value> = samples
                        .iter()
                        .map(|s| serde_json::json!({"Flags": s.sample.flags, "Dur": s.sample.dur, "Size": s.sample.size, "Cto": s.sample.composition_time_offset, "Time": s.decode_time, "Data": fnv64(&mdat_box.read_range(s.data.clone()))}))
                        .collect();
                    if mine != want {
                        bad.push(format!(
                            "{tag}: samples differ (trex {trex_id}): rust {} go {}",
                            mine.len(),
                            want.len()
                        ));
                        continue;
                    }
                    ok_samples += 1;
                }
                _ => {
                    bad.push(format!(
                        "{tag}: get_full_samples(trex {trex_id}) rust err={:?} go err={want_err}",
                        got.as_ref().err()
                    ));
                    continue;
                }
            }
            let (e, err) = enc(&mut f);
            if err != set["post_err"].as_bool().unwrap_or(false)
                || (!err && e != set["post_enc"].as_str().unwrap_or(""))
            {
                bad.push(format!(
                    "{tag}: encode after samples rust err={err}, go err={}",
                    set["post_err"]
                ));
            }
        }
        // Removing the encryption boxes, as DecryptFragment does.
        let w = &c["removed"];
        let mut f = fresh();
        let (mut removed, mut pssh_size) = (0u64, 0u64);
        if let Some(moof) = f.moof_mut() {
            for traf in moof.trafs_mut() {
                removed += traf.remove_encryption_boxes();
            }
            pssh_size = moof.remove_psshs().1;
            removed += pssh_size;
            for traf in moof.trafs_mut() {
                for trun in traf.truns_mut() {
                    trun.data_offset = trun.data_offset.wrapping_sub(removed as i32);
                }
            }
        }
        let (e, err) = enc(&mut f);
        let want_err = w["err"].as_bool().unwrap();
        if w["bytes"].as_u64().unwrap_or(0) != removed && !want_err
            || w["pssh_size"].as_u64().unwrap_or(0) != pssh_size && !want_err
            || err != want_err
            || (!err && e != w["enc"].as_str().unwrap_or(""))
        {
            bad.push(format!(
                "{tag}: removing encryption boxes: rust removed {removed} err={err}, go removed {} err={want_err}",
                w["bytes"]
            ));
        }
    }
    assert!(
        ok_frags > 500 && ok_samples > 1000,
        "too few fragments ({ok_frags}) or sample sets ({ok_samples}) compared"
    );
    assert!(
        bad.is_empty(),
        "{} of {} cases differ; first ones:\n{}",
        bad.len(),
        cases.len(),
        bad.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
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

fn empty_sbgp(group: &[u8; 4]) -> bad_apple_mp4::Sbgp {
    bad_apple_mp4::Sbgp {
        version: 0,
        flags: 0,
        grouping_type: bad_apple_mp4::Fourcc(*group),
        grouping_type_parameter: 0,
        sample_counts: Vec::new(),
        group_description_indices: Vec::new(),
    }
}

fn empty_sgpd(group: &[u8; 4]) -> bad_apple_mp4::Sgpd {
    bad_apple_mp4::Sgpd {
        version: 0,
        flags: 0,
        grouping_type: bad_apple_mp4::Fourcc(*group),
        default_length: 0,
        default_group_description_index: 0,
        description_lengths: Vec::new(),
        entries: Vec::new(),
    }
}

#[test]
fn filter_sbgp_sgpd_removes_only_encryption_groups() {
    let (seam, seig, roll) = (empty_sbgp(b"seam"), empty_sbgp(b"seig"), empty_sbgp(b"roll"));
    let (seig_sgpd, roll_sgpd) = (empty_sgpd(b"seig"), empty_sgpd(b"roll"));
    let other = bad_apple_mp4::raw_box("stsz", &[0; 12]);
    let want_removed = seam.size() + seig.size() + seig_sgpd.size();
    let (out, removed) = filter_sbgp_sgpd(vec![
        Box::Sbgp(seam),
        Box::Sbgp(roll.clone()),
        Box::Sbgp(seig),
        Box::Sgpd(seig_sgpd),
        Box::Sgpd(roll_sgpd.clone()),
        other.clone(),
    ]);
    assert_eq!(out, vec![Box::Sbgp(roll), Box::Sgpd(roll_sgpd), other]);
    assert_eq!(removed, want_removed);
}

#[test]
fn transform_init_on_a_clear_init() {
    let mut init = audio_init(&["alac"]);
    let (tracks, err) = transform_init(&mut init);
    assert!(err.is_none(), "{err:?}");
    let id = init.moov().unwrap().trak().unwrap().tkhd().unwrap().track_id;
    let ti = tracks.get(&id).expect("a clear track must be listed");
    assert!(
        ti.sinf.is_none(),
        "a clear track must be listed without sinf: {tracks:?}"
    );
}

/// `FilterSbgpSgpd(nil)` returns nothing and removes nothing.
#[test]
fn filter_sbgp_sgpd_empty() {
    let (children, removed) = filter_sbgp_sgpd(Vec::new());
    assert!(children.is_empty());
    assert_eq!(removed, 0);
}

// ── alacstream_test.go ──────────────────────────────────────────────────────────────────────

fn make_box(fourcc: &str, payload: &[u8]) -> Vec<u8> {
    let mut b = ((8 + payload.len()) as u32).to_be_bytes().to_vec();
    b.extend(fourcc.as_bytes());
    b.extend(payload);
    b
}

fn make_ftyp() -> Vec<u8> {
    let mut p = b"isom".to_vec();
    p.extend([0; 4]);
    p.extend(b"isom");
    make_box("ftyp", &p)
}

fn make_moov() -> Vec<u8> {
    make_box("moov", &[])
}

fn make_free() -> Vec<u8> {
    make_box("free", &[])
}

fn types(init: &InitSegment) -> Vec<String> {
    init.children.iter().map(|c| c.typ().to_string()).collect()
}

#[test]
fn read_init_segment_standard_order() {
    let buf = [make_ftyp(), make_moov()].concat();
    let (init, offset) = read_init_segment(&mut Cursor::new(&buf)).unwrap();
    assert_eq!(types(&init), ["ftyp", "moov"]);
    assert!(offset > 0, "offset should advance past both boxes");
}

#[test]
fn read_init_segment_skips_an_unknown_box_before_the_sequence() {
    let buf = [make_free(), make_ftyp(), make_moov()].concat();
    let (init, _) = read_init_segment(&mut Cursor::new(&buf)).unwrap();
    assert_eq!(
        types(&init),
        ["ftyp", "moov"],
        "a free box must not leak into the init segment"
    );
}

#[test]
fn read_init_segment_skips_several_unknown_boxes() {
    let buf = [make_free().repeat(5), make_ftyp(), make_moov()].concat();
    assert!(read_init_segment(&mut Cursor::new(&buf)).is_ok());
}

#[test]
fn read_init_segment_moov_only() {
    let (init, _) = read_init_segment(&mut Cursor::new(make_moov())).unwrap();
    assert_eq!(types(&init), ["moov"]);
}

#[test]
fn read_init_segment_without_a_moov_is_an_error() {
    let buf = [make_ftyp(), make_free()].concat();
    assert!(read_init_segment(&mut Cursor::new(&buf)).is_err());
}

#[test]
fn read_init_segment_offset_advances() {
    let (ftyp, moov) = (make_ftyp(), make_moov());
    let buf = [ftyp.clone(), moov.clone()].concat();
    let (_, offset) = read_init_segment(&mut Cursor::new(&buf)).unwrap();
    assert_eq!(offset, (ftyp.len() + moov.len()) as u64);
}

#[test]
fn read_init_segment_offset_counts_the_skipped_boxes() {
    let (free, ftyp, moov) = (make_free(), make_ftyp(), make_moov());
    let buf = [free.clone(), ftyp.clone(), moov.clone()].concat();
    let (_, offset) = read_init_segment(&mut Cursor::new(&buf)).unwrap();
    assert_eq!(offset, (free.len() + ftyp.len() + moov.len()) as u64);
}

struct NopCloser(Vec<u8>, bool);

impl Write for NopCloser {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.extend(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl CloseWrite for NopCloser {
    fn close(&mut self) -> std::io::Result<()> {
        self.1 = true;
        Ok(())
    }
}

#[test]
fn switch_keys_writes_four_zero_bytes() {
    let mut buf = Vec::new();
    switch_keys(&mut buf).unwrap();
    assert_eq!(buf, [0, 0, 0, 0]);
}

#[test]
fn close_writes_five_zero_bytes_and_closes() {
    let mut c = NopCloser(Vec::new(), false);
    close(&mut c).unwrap();
    assert_eq!(c.0, [0, 0, 0, 0, 0]);
    assert!(c.1, "the connection must be closed");
}

#[test]
fn send_string_length_prefix_encoding() {
    for (s, want) in [("0", vec![1, b'0']), ("abc", vec![3, b'a', b'b', b'c']), ("", vec![0])] {
        let mut buf = Vec::new();
        send_string(&mut buf, s).unwrap();
        assert_eq!(buf, want, "{s:?}");
    }
    assert!(
        send_string(&mut Vec::new(), &"x".repeat(256)).is_err(),
        "a string that does not fit the length byte is refused"
    );
    let mut ok = Vec::new();
    send_string(&mut ok, &"x".repeat(255)).unwrap();
    assert_eq!(ok.len(), 256);
}

#[test]
fn switch_keys_then_send_string() {
    let mut buf = Vec::new();
    switch_keys(&mut buf).unwrap();
    send_string(&mut buf, "1488408568").unwrap();
    send_string(&mut buf, "skd://itunes.apple.com/p1238037727/c6").unwrap();
    assert_eq!(&buf[..4], [0, 0, 0, 0], "first 4 bytes are the SwitchKeys zeros");
    assert_eq!(buf[4], 10, "adam ID length byte");
    assert_eq!(&buf[5..15], b"1488408568");
}

#[test]
fn read_next_fragment_on_an_empty_stream_is_a_clean_end() {
    let (frag, _) = read_next_fragment(&mut Cursor::new(Vec::<u8>::new()), 0).unwrap();
    assert!(frag.is_none(), "expected no fragment on an empty stream");
}

#[test]
fn read_next_fragment_reads_moof_and_mdat() {
    let mut frag = Fragment::create(1, 1);
    frag.add_full_sample(
        bad_apple_mp4::Sample {
            dur: 1024,
            size: 3,
            ..Default::default()
        },
        0,
        &[1, 2, 3],
    );
    let mut buf = frag.encode_to_vec().unwrap();
    let end = buf.len();
    buf.extend(make_free()); // a trailing box after the fragment's mdat
    let (got, off) = read_next_fragment(&mut Cursor::new(&buf), 0).unwrap();
    let got = got.expect("a fragment with moof and mdat");
    assert!(got.moof().is_some() && got.mdat().is_some());
    assert_eq!(off, end as u64, "offset after the fragment is the end of its mdat");
    assert_eq!(got.mdat().unwrap().data, [1, 2, 3]);
}

// ── decrypt_sample_test.go, decrypt_bounds_test.go ──────────────────────────────────────────

use aes::Aes128;
use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, generic_array::GenericArray};
use bad_apple_mp4::{DecryptTrackInfo, Tenc};
use std::collections::VecDeque;

const SAMPLE_KEY: [u8; 16] = [0x5a; 16];
const SAMPLE_IV: [u8; 16] = [0xd1; 16];

/// Answers `[u32 size][bytes]` packets the way the FairPlay decryptor does: AES-CBC over the packet from the
/// constant IV. Writes are held until `flush`, which is when the answers become readable.
struct PipeDecryptor {
    pending: Vec<u8>,
    out: VecDeque<u8>,
    packets: usize,
}

impl PipeDecryptor {
    fn new() -> Self {
        PipeDecryptor {
            pending: Vec::new(),
            out: VecDeque::new(),
            packets: 0,
        }
    }
}

impl Write for PipeDecryptor {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.pending.extend(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        while self.pending.len() >= 4 {
            let n = u32::from_le_bytes(self.pending[..4].try_into().unwrap()) as usize;
            if self.pending.len() < 4 + n {
                break;
            }
            let mut buf: Vec<u8> = self.pending[4..4 + n].to_vec();
            self.pending.drain(..4 + n);
            let mut cipher = cbc::Decryptor::<Aes128>::new(&SAMPLE_KEY.into(), &SAMPLE_IV.into());
            for block in buf.as_chunks_mut::<16>().0 {
                cipher.decrypt_block_mut(GenericArray::from_mut_slice(block));
            }
            self.packets += 1;
            self.out.extend(buf);
        }
        Ok(())
    }
}

impl Read for PipeDecryptor {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(self.out.len());
        for b in buf.iter_mut().take(n) {
            *b = self.out.pop_front().unwrap();
        }
        Ok(n)
    }
}

/// The same bytes as `rand.New(rand.NewSource(seed)).Read` would not be; any fixed bytes do for these tests.
fn random_bytes(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 33) as u8
        })
        .collect()
}

/// `EncryptSampleCbcs`: each protected range is encrypted with a fresh CBC chain over its crypt blocks.
fn encrypt(sample: &[u8], subs: &[SubSamplePattern], tenc: &Tenc) -> Vec<u8> {
    let mut enc = sample.to_vec();
    let (crypt, skip) = (
        usize::from(tenc.default_crypt_byte_block) * 16,
        usize::from(tenc.default_skip_byte_block) * 16,
    );
    let crypt_range = |data: &mut [u8]| {
        let mut cipher = cbc::Encryptor::<Aes128>::new(&SAMPLE_KEY.into(), &SAMPLE_IV.into());
        if skip == 0 {
            let n = data.len() & !0xf;
            for block in data[..n].as_chunks_mut::<16>().0 {
                cipher.encrypt_block_mut(GenericArray::from_mut_slice(block));
            }
            return;
        }
        let (size, mut pos) = (data.len(), 0);
        while size - pos >= crypt {
            for block in data[pos..pos + crypt].as_chunks_mut::<16>().0 {
                cipher.encrypt_block_mut(GenericArray::from_mut_slice(block));
            }
            pos += crypt;
            if size - pos < skip {
                break;
            }
            pos += skip;
        }
    };
    if subs.is_empty() {
        crypt_range(&mut enc);
    } else {
        let mut pos = 0usize;
        for ss in subs {
            pos += usize::from(ss.bytes_of_clear_data);
            let n = ss.bytes_of_protected_data as usize;
            if n > 0 {
                crypt_range(&mut enc[pos..pos + n]);
            }
            pos += n;
        }
    }
    enc
}

fn tenc(crypt: u8, skip: u8) -> Tenc {
    Tenc {
        version: 0,
        flags: 0,
        default_crypt_byte_block: crypt,
        default_skip_byte_block: skip,
        default_is_protected: 0,
        default_per_sample_iv_size: 0,
        default_kid: [0; 16],
        default_constant_iv: SAMPLE_IV.to_vec(),
    }
}

/// ALAC: whole-sample encryption (pattern 0:0), no subsamples; the tail that is not a whole AES block stays
/// clear. One packet per sample.
#[test]
fn cbcs_decrypt_sample_full_sample_alac() {
    let t = tenc(0, 0);
    for size in [15usize, 16, 333, 4096] {
        let plain = random_bytes(size, size as u64);
        let mut enc = encrypt(&plain, &[], &t);
        let mut conn = PipeDecryptor::new();
        cbcs_decrypt_sample(&mut enc, &mut conn, &[], &t).unwrap();
        assert_eq!(enc, plain, "size {size}: sample did not decrypt to the original");
        assert_eq!(conn.packets, (size / 16).min(1), "size {size}: packets sent");
    }
}

/// Video: a 1:9 stripe pattern inside protected subsamples, clear headers between.
#[test]
fn cbcs_decrypt_sample_stripe_pattern_with_subsamples() {
    let t = tenc(1, 9);
    let subs = [
        SubSamplePattern {
            bytes_of_clear_data: 5,
            bytes_of_protected_data: 700,
        },
        SubSamplePattern {
            bytes_of_clear_data: 0,
            bytes_of_protected_data: 0,
        },
        SubSamplePattern {
            bytes_of_clear_data: 33,
            bytes_of_protected_data: 170,
        },
    ];
    let plain = random_bytes(5 + 700 + 33 + 170, 7);
    let mut enc = encrypt(&plain, &subs, &t);
    assert_ne!(enc, plain, "setup: encryption changed nothing");
    cbcs_decrypt_sample(&mut enc, &mut PipeDecryptor::new(), &subs, &t).unwrap();
    assert_eq!(enc, plain, "striped subsamples did not decrypt to the original");
}

#[test]
fn cbcs_decrypt_samples_decrypts_every_sample() {
    let t = tenc(0, 0);
    let plains: Vec<Vec<u8>> = (0..5).map(|i| random_bytes(100 + 37 * i, i as u64)).collect();
    let mut encs: Vec<Vec<u8>> = plains.iter().map(|p| encrypt(p, &[], &t)).collect();
    let mut refs: Vec<&mut [u8]> = encs.iter_mut().map(Vec::as_mut_slice).collect();
    cbcs_decrypt_samples(&mut refs, &mut PipeDecryptor::new(), &t, &[]).unwrap();
    assert_eq!(encs, plains);
}

#[test]
fn switch_keys_and_send_string_wire_format() {
    let mut buf = Vec::new();
    send_string(&mut buf, "0").unwrap();
    switch_keys(&mut buf).unwrap();
    assert_eq!(buf, [1, b'0', 0, 0, 0, 0]);
}

/// A senc subsample that claims more protected bytes than the sample holds is an error, not a panic.
#[test]
fn cbcs_decrypt_sample_rejects_an_oversized_subsample() {
    let patterns = [SubSamplePattern {
        bytes_of_clear_data: 8,
        bytes_of_protected_data: 1000,
    }];
    let mut sample = vec![0u8; 64];
    assert!(cbcs_decrypt_sample(&mut sample, &mut PipeDecryptor::new(), &patterns, &tenc(1, 0)).is_err());
}

#[test]
fn cbcs_decrypt_samples_rejects_a_short_senc() {
    let mut data = vec![vec![0u8; 4]; 3];
    let mut refs: Vec<&mut [u8]> = data.iter_mut().map(Vec::as_mut_slice).collect();
    assert!(cbcs_decrypt_samples(&mut refs, &mut PipeDecryptor::new(), &tenc(0, 0), &[Vec::new()]).is_err());
}

// ── DecryptFragment (init_fragment_test.go) ─────────────────────────────────────────────────

fn fragment_with_track(track_id: u32) -> Fragment {
    let mut f = Fragment::create(1, track_id);
    f.add_full_sample(
        bad_apple_mp4::Sample {
            flags: bad_apple_mp4::SYNC_SAMPLE_FLAGS,
            dur: 4096,
            size: 8,
            composition_time_offset: 0,
        },
        0,
        &[7; 8],
    );
    let bytes = f.encode_to_vec().unwrap();
    read_next_fragment(&mut Cursor::new(bytes), 0).unwrap().0.unwrap()
}

fn sinf(scheme: &str, with_tenc: bool) -> bad_apple_mp4::Sinf {
    let mut children = vec![Box::Schm(bad_apple_mp4::Schm {
        version: 0,
        flags: 0,
        scheme_type: bad_apple_mp4::Fourcc(scheme.as_bytes().try_into().unwrap()),
        scheme_version: 0,
        scheme_uri: Vec::new(),
    })];
    let mut schi = bad_apple_mp4::Schi::default();
    if with_tenc {
        schi.children.push(Box::Tenc(tenc(1, 0)));
    }
    children.push(Box::Schi(schi));
    bad_apple_mp4::Sinf { children }
}

fn info(track_id: u32, sinf: Option<bad_apple_mp4::Sinf>) -> HashMap<u32, DecryptTrackInfo> {
    HashMap::from([(
        track_id,
        DecryptTrackInfo {
            track_id,
            sinf,
            trex: None,
            psshs: Vec::new(),
        },
    )])
}

#[test]
fn decrypt_fragment_rejects_malformed_input() {
    let mut conn = PipeDecryptor::new();
    let e = decrypt_fragment(&mut Fragment::new(), &HashMap::new(), &mut conn)
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("no moof"),
        "a fragment with no moof must be refused, got {e}"
    );
    let e = decrypt_fragment(&mut fragment_with_track(1), &HashMap::new(), &mut conn)
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("could not find decryption info"),
        "an unknown track must be refused, got {e}"
    );
    for (name, ti) in [
        ("incomplete sinf", info(1, Some(sinf("cbcs", false)))),
        ("unsupported scheme", info(1, Some(sinf("cenc", true)))),
        ("no senc", info(1, Some(sinf("cbcs", true)))),
    ] {
        assert!(
            decrypt_fragment(&mut fragment_with_track(1), &ti, &mut conn).is_err(),
            "{name}: want an error"
        );
    }
    let mut no_tfhd = fragment_with_track(1);
    no_tfhd
        .moof_mut()
        .unwrap()
        .traf_mut()
        .unwrap()
        .children
        .retain(|c| !matches!(c, Box::Tfhd(_)));
    let e = decrypt_fragment(&mut no_tfhd, &info(1, None), &mut conn)
        .unwrap_err()
        .to_string();
    assert!(e.contains("tfhd"), "a traf with no tfhd must be refused, got {e}");
}

#[test]
fn decrypt_fragment_leaves_an_unencrypted_track_alone() {
    let mut frag = fragment_with_track(1);
    let before = frag.moof().unwrap().traf().unwrap().truns().next().unwrap().data_offset;
    decrypt_fragment(&mut frag, &info(1, None), &mut PipeDecryptor::new()).unwrap();
    let after = frag.moof().unwrap().traf().unwrap().truns().next().unwrap().data_offset;
    assert_eq!(before, after, "with nothing removed the data offset must not move");
}

/// Go's DecryptFragment, through the same fake decryptor, on 4,050 generated fragments with a track's `sinf`
/// (scheme cbcs or cenc, patterns 0:0, 1:0 and 1:9, IV sizes 0, 8 and 16, with and without a `trex`).
#[test]
fn decrypt_fragment_agrees_with_go() {
    let cases = load("decrypt");
    assert!(cases.len() > 3500, "fixture truncated: {}", cases.len());
    let (mut bad, mut ok, mut with_packets) = (Vec::new(), 0, 0);
    for c in &cases {
        let input = unb64(&c["in"]);
        let tag = hex(&input[..input.len().min(20)]);
        let want_err = c["err"].as_bool().unwrap();
        let Ok((Some(mut frag), _)) = read_next_fragment(&mut Cursor::new(&input), 0) else {
            if !want_err {
                bad.push(format!("{tag}: rust could not read a fragment go decrypted"));
            }
            continue;
        };
        let track_id = frag
            .moof()
            .and_then(|m| m.traf())
            .and_then(|t| t.tfhd())
            .map_or(1, |t| t.track_id);
        let sinf = (!c["no_sinf"].as_bool().unwrap_or(false)).then(|| {
            let mut t = tenc(c["crypt"].as_u64().unwrap() as u8, c["skip"].as_u64().unwrap() as u8);
            t.default_per_sample_iv_size = c["iv_size"].as_u64().unwrap() as u8;
            let scheme = c["scheme"].as_str().unwrap().as_bytes().try_into().unwrap();
            bad_apple_mp4::Sinf {
                children: vec![
                    Box::Schm(bad_apple_mp4::Schm {
                        version: 0,
                        flags: 0,
                        scheme_type: bad_apple_mp4::Fourcc(scheme),
                        scheme_version: 0,
                        scheme_uri: Vec::new(),
                    }),
                    Box::Schi(bad_apple_mp4::Schi {
                        children: vec![Box::Tenc(t)],
                    }),
                ],
            }
        });
        let trex = c["with_trex"].as_bool().unwrap_or(false).then(|| bad_apple_mp4::Trex {
            default_sample_size: 16,
            ..bad_apple_mp4::Trex::create(track_id)
        });
        let tracks = HashMap::from([(
            track_id,
            DecryptTrackInfo {
                track_id,
                sinf,
                trex,
                psshs: Vec::new(),
            },
        )]);
        let mut conn = PipeDecryptor::new();
        let got = decrypt_fragment(&mut frag, &tracks, &mut conn);
        if got.is_err() != want_err {
            bad.push(format!(
                "{tag}: err rust {:?} go {want_err}",
                got.err().map(|e| e.to_string())
            ));
            continue;
        }
        if want_err {
            continue;
        }
        let (e, enc_err) = enc(&mut frag);
        if conn.packets as u64 != c["packets"].as_u64().unwrap()
            || enc_err != c["enc_err"].as_bool().unwrap_or(false)
            || e != c["enc"].as_str().unwrap_or("")
        {
            bad.push(format!(
                "{tag}: packets rust {} go {}, encoding {}",
                conn.packets,
                c["packets"],
                if e == c["enc"].as_str().unwrap_or("") {
                    "same"
                } else {
                    "differs"
                }
            ));
            continue;
        }
        ok += 1;
        with_packets += usize::from(conn.packets > 0);
    }
    assert!(
        ok > 300 && with_packets > 150,
        "too few decrypted fragments compared: {ok} ({with_packets} with packets)"
    );
    assert!(
        bad.is_empty(),
        "{} of {} cases differ; first ones:\n{}",
        bad.len(),
        cases.len(),
        bad.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// Local-only: a real fMP4 file against what the Go engine made of it
/// (`ADAM_REAL_MP4=<file> ADAM_REAL_MP4_EXPECT=<json from TestRealMP4Summary> cargo test -- --ignored real_mp4`).
#[test]
#[ignore = "needs a real file; see the doc comment"]
fn real_mp4_matches_go() {
    let (Ok(path), Ok(expect)) = (std::env::var("ADAM_REAL_MP4"), std::env::var("ADAM_REAL_MP4_EXPECT")) else {
        panic!("set ADAM_REAL_MP4 and ADAM_REAL_MP4_EXPECT");
    };
    let data = std::fs::read(path).unwrap();
    let want: Value = serde_json::from_slice(&std::fs::read(expect).unwrap()).unwrap();
    let mut r = Cursor::new(&data);
    let (init, mut off) = read_init_segment(&mut r).map_err(|e| e.0).unwrap();
    let ib = init.encode_to_vec().unwrap();
    assert_eq!(fnv64(&ib), want["init_hash"].as_str().unwrap(), "init segment");
    assert_eq!(off, want["offset"].as_u64().unwrap());
    let mut n = 0;
    while let (Some(mut frag), o) = read_next_fragment(&mut r, off).map_err(|e| e.0).unwrap() {
        off = o;
        let samples = frag.get_full_samples(None).unwrap();
        let (h, err) = enc(&mut frag);
        let w = &want["fragments"][n];
        assert!(!err, "fragment {n} did not encode");
        assert_eq!(h, w["hash"].as_str().unwrap(), "fragment {n}");
        assert_eq!(
            samples.len() as u64,
            w["samples"].as_u64().unwrap(),
            "fragment {n} samples"
        );
        n += 1;
    }
    assert_eq!(n, want["fragments"].as_array().unwrap().len());
    assert_eq!(off, want["consumed"].as_u64().unwrap());
    // A clean read is also a round trip: the file is what comes back out.
    eprintln!("real file: {n} fragments, {} bytes read", off);
}

/// Streams the fork encrypted itself (`InitProtect` and `EncryptFragment`, cbcs with a constant IV and whole
/// samples as ALAC has them): the engine's steps (read the init, sanitise, transform, read the fragment, decrypt
/// through the fake key service) must give back the clear samples and the same bytes the Go engine ends with.
/// This is the closest check to a real stream without an Apple account.
#[test]
fn streams_encrypted_by_the_fork_decrypt_to_the_clear_samples() {
    let cases = load("e2e");
    assert!(cases.len() >= 150);
    for (n, c) in cases.iter().enumerate() {
        let stream = unb64(&c["stream"]);
        let mut r = Cursor::new(&stream);
        let (mut init, off) = read_init_segment(&mut r).map_err(|e| e.0).unwrap();
        sanitize_init(Some(&mut init)).unwrap();
        let (tracks, err) = transform_init(&mut init);
        assert!(err.is_none(), "case {n}: {err:?}");
        let ib = init.encode_to_vec().unwrap();
        assert_eq!(
            fnv64(&ib),
            c["init_hash"].as_str().unwrap(),
            "case {n}: init after transform"
        );
        let (Some(mut frag), _) = read_next_fragment(&mut r, off).map_err(|e| e.0).unwrap() else {
            panic!("case {n}: no fragment");
        };
        let mut conn = PipeDecryptor::new();
        decrypt_fragment(&mut frag, &tracks, &mut conn).unwrap_or_else(|e| panic!("case {n}: {e}"));
        assert_eq!(
            fnv64(&frag.mdat().unwrap().data),
            c["plain_mdat"].as_str().unwrap(),
            "case {n}: the clear samples did not come back"
        );
        assert_eq!(
            conn.packets as u64,
            c["packets"].as_u64().unwrap(),
            "case {n}: key service packets"
        );
        let (h, err) = enc(&mut frag);
        assert!(!err);
        assert_eq!(h, c["decrypted"].as_str().unwrap(), "case {n}: the decrypted fragment");
    }
}

/// Go's `mp4.DecryptInit` and `mp4.DecryptFragment` (a key held locally, as the AAC and music-video path uses) on
/// 900 generated init segments with an `enca` or `encv` entry, cenc, cbcs or an unsupported scheme, and
/// fragments whose `senc` has per-sample IVs or none, with and without subsample ranges, and a short key now
/// and then.
#[test]
fn local_key_decryption_agrees_with_go() {
    let cases = load("local");
    assert!(cases.len() >= 900);
    let (mut bad, mut ok) = (Vec::new(), 0);
    for (n, c) in cases.iter().enumerate() {
        let (init_b, frag_b) = (unb64(&c["init"]), unb64(&c["frag"]));
        let stream = [init_b.clone(), frag_b].concat();
        let key = vec![0x42u8; c["key_len"].as_u64().unwrap() as usize];
        let mut r = Cursor::new(&stream);
        let Ok((mut init, off)) = read_init_segment(&mut r) else {
            assert!(
                c["init_err"].as_bool().unwrap(),
                "case {n}: rust could not read an init segment go read"
            );
            continue;
        };
        let Ok((Some(mut frag), _)) = read_next_fragment(&mut r, off) else {
            assert!(
                c["err"].as_bool().unwrap() || c["init_err"].as_bool().unwrap(),
                "case {n}: rust could not read the fragment"
            );
            continue;
        };
        let (di, err) = bad_apple_mp4::decrypt_init(&mut init);
        if err.is_some() != c["init_err"].as_bool().unwrap() {
            bad.push(format!("case {n}: decrypt_init rust {err:?} go err {}", c["init_err"]));
            continue;
        }
        if err.is_some() {
            continue;
        }
        if di.track_infos.len() as u64 != c["tracks"].as_u64().unwrap() {
            bad.push(format!("case {n}: {} tracks, go {}", di.track_infos.len(), c["tracks"]));
            continue;
        }
        let got = bad_apple_mp4::decrypt_fragment(&mut frag, &di, &key);
        if got.is_err() != c["err"].as_bool().unwrap() {
            bad.push(format!(
                "case {n}: decrypt_fragment rust {:?} go err {}",
                got.err(),
                c["err"]
            ));
            continue;
        }
        if got.is_err() {
            continue;
        }
        let (e, enc_err) = enc(&mut frag);
        if enc_err
            || fnv64(&frag.mdat().unwrap().data) != c["mdat"].as_str().unwrap()
            || e != c["out"].as_str().unwrap()
        {
            bad.push(format!("case {n}: decrypted samples or encoding differ"));
            continue;
        }
        ok += 1;
    }
    assert!(ok > 300, "too few decrypted: {ok}");
    assert!(
        bad.is_empty(),
        "{} of {} differ; first ones:\n{}",
        bad.len(),
        cases.len(),
        bad.iter().take(10).cloned().collect::<Vec<_>>().join("\n")
    );
}

// ── the frame check: FairPlay "succeeds" with the wrong key ─────────────────────────────────

/// Encrypts whole samples (ALAC's 0:0 pattern) under `key`, the way `encrypt` does under the key the service uses.
fn encrypt_under(key: [u8; 16], sample: &[u8]) -> Vec<u8> {
    let mut enc = sample.to_vec();
    let mut cipher = cbc::Encryptor::<Aes128>::new(&key.into(), &SAMPLE_IV.into());
    let whole = enc.len() & !15;
    for block in enc[..whole].as_chunks_mut::<16>().0 {
        cipher.encrypt_block_mut(GenericArray::from_mut_slice(block));
    }
    enc
}

/// Twelve ALAC-looking samples (each starts with the channel pair tag), encrypted under `key`, as one `mdat`.
fn alac_mdat_under(key: [u8; 16]) -> (bad_apple_mp4::Mdat, Vec<std::ops::Range<usize>>, Vec<Vec<u8>>) {
    let plain: Vec<Vec<u8>> = (0..12)
        .map(|i| {
            let mut s = random_bytes(200 + i * 7, i as u64 + 1);
            s[0] = 0x20 | (s[0] & 0x1f);
            s
        })
        .collect();
    let (mut data, mut ranges) = (Vec::new(), Vec::new());
    for s in &plain {
        let start = data.len();
        data.extend(encrypt_under(key, s));
        ranges.push(start..data.len());
    }
    let mdat = bad_apple_mp4::Mdat {
        start_pos: 0,
        go_cap: data.len(),
        data,
        large_size: false,
        lazy_data_size: 0,
    };
    (mdat, ranges, plain)
}

#[test]
fn the_right_key_gives_back_audio_the_check_accepts() {
    let (mut mdat, ranges, plain) = alac_mdat_under(SAMPLE_KEY);
    decrypt_ranges(&mut mdat, &ranges, &mut PipeDecryptor::new(), &tenc(0, 0), &[]).unwrap();
    for (r, p) in ranges.iter().zip(&plain) {
        assert_eq!(&mdat.data[r.clone()], p.as_slice());
    }
    check_alac_frames(&mdat.data, &ranges, &[]).unwrap();
}

#[test]
fn a_wrong_key_decrypts_without_error_to_noise_the_check_refuses() {
    let (mut mdat, ranges, plain) = alac_mdat_under([0x77; 16]);
    // The key service answers every packet, so nothing reports a failure: this is the silent case.
    decrypt_ranges(&mut mdat, &ranges, &mut PipeDecryptor::new(), &tenc(0, 0), &[]).unwrap();
    assert_ne!(
        &mdat.data[ranges[0].clone()],
        plain[0].as_slice(),
        "the wrong key must not give the audio back"
    );
    match check_alac_frames(&mdat.data, &ranges, &[]) {
        Err(DecryptError::Implausible(_)) => {}
        other => panic!("expected the noise to be refused, got {other:?}"),
    }
}
