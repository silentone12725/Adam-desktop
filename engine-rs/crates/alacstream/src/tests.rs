use super::*;
use bad_apple_mp4::{AudioSampleEntry, Fragment, decode_box};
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
            if set["beyond"].as_bool().unwrap_or(false) {
                // The fork read past the mdat's data into spare capacity here; this port refuses that.
                continue;
            }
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
                    let mdat = &f.mdat().unwrap().data;
                    let mine: Vec<Value> = samples
                        .iter()
                        .map(|s| serde_json::json!({"Flags": s.sample.flags, "Dur": s.sample.dur, "Size": s.sample.size, "Cto": s.sample.composition_time_offset, "Time": s.decode_time, "Data": fnv64(&mdat[s.data.clone()])}))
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
