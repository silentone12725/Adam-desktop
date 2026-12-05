use super::*;
use flate2::read::GzDecoder;
use serde_json::Value;
use std::io::BufRead;

/// Go's NaN carries a payload (7ff8000000000001); every NaN is the same value here.
fn bits(f: f64) -> String {
    if f.is_nan() {
        "7ff8000000000001".to_string()
    } else {
        format!("{:x}", f.to_bits())
    }
}

fn bits_list(v: &[f64]) -> Vec<String> {
    v.iter().map(|f| bits(*f)).collect()
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect())
        .unwrap_or_default()
}

fn input_bytes(c: &Value) -> Vec<u8> {
    match c["input_b64"].as_str() {
        Some(b) => base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b).unwrap(),
        None => c["input"].as_str().unwrap_or("").as_bytes().to_vec(),
    }
}

fn load() -> Vec<Value> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/compat/hls/cases.jsonl.gz");
    let f = std::fs::File::open(path).expect("fixture written by core/hls TestCompatWrite");
    std::io::BufReader::new(GzDecoder::new(f))
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
        .collect()
}

fn check_media(c: &Value, out: &mut Vec<String>) {
    let url = c["url"].as_str().unwrap();
    let raw = input_bytes(c);
    let input = &String::from_utf8_lossy(&raw).into_owned();
    let want_err = c["media"].is_null();
    let got = parse_media(url, &raw);
    let fail = |why: String, out: &mut Vec<String>| out.push(format!("media {input:?} @ {url}: {why}"));
    let m = match (got, want_err) {
        (Ok(m), false) => m,
        (Err(_), true) => return,
        (Ok(_), true) => return fail("go failed, rust parsed".into(), out),
        (Err(e), false) => return fail(format!("go parsed, rust failed: {e}"), out),
    };
    let w = &c["media"];
    if m.init_url != w["init"].as_str().unwrap() {
        return fail(format!("init {:?} want {:?}", m.init_url, w["init"]), out);
    }
    if m.segment_urls != strs(&w["segs"]) {
        return fail(format!("segs {:?} want {:?}", m.segment_urls, w["segs"]), out);
    }
    if bits_list(&m.segment_durations) != strs(&w["dur_bits"]) {
        return fail("durations differ".into(), out);
    }
    if bits_list(&m.cumulative_segment_times()) != strs(&w["cum_bits"]) {
        return fail("cumulative times differ".into(), out);
    }
    match (&m.encryption, &w["enc"]) {
        (None, Value::Null) => {}
        (Some(e), enc) if !enc.is_null() => {
            let ok = e.uri_prefix == enc["Prefix"].as_str().unwrap()
                && e.kid_base64 == enc["KID"].as_str().unwrap()
                && e.method == enc["Method"].as_str().unwrap()
                && e.key_format == enc["KeyFormat"].as_str().unwrap()
                && e.key_count as i64 == enc["KeyCount"].as_i64().unwrap();
            if !ok {
                return fail(format!("encryption {e:?} want {enc}"), out);
            }
        }
        (g, w) => return fail(format!("encryption {g:?} want {w}"), out),
    }
    for u in w["urls_from"].as_array().unwrap() {
        let t = f64::from_bits(u64::from_str_radix(u["t"].as_str().unwrap(), 16).unwrap());
        let (urls, actual) = m.urls_from(t);
        let (exact, eb) = m.urls_from_exact(t);
        let seg = m.segment_for(t);
        let ok = urls == strs(&u["urls"])
            && bits(actual) == u["actual_bits"].as_str().unwrap()
            && exact == strs(&u["exact_urls"])
            && bits(eb) == u["exact_bits"].as_str().unwrap()
            && seg.is_some() == u["seg_ok"].as_bool().unwrap()
            && seg.is_none_or(|(i, s)| {
                i as i64 == u["idx"].as_i64().unwrap() && bits(s) == u["seg_bits"].as_str().unwrap()
            });
        if !ok {
            return fail(
                format!(
                    "seek at {t}: rust {urls:?}/{} exact {exact:?}/{} seg {seg:?}; go {u}",
                    bits(actual),
                    bits(eb)
                ),
                out,
            );
        }
    }
}

fn variant_row(v: &Variant) -> Value {
    serde_json::json!([
        v.url,
        v.codecs,
        v.resolution,
        v.video_range,
        v.hdcp_level,
        v.allowed_cpc,
        v.bandwidth,
        v.average_bandwidth,
        v.sample_rate,
        v.bit_depth
    ])
}

fn check_master(c: &Value, out: &mut Vec<String>) {
    let url = c["url"].as_str().unwrap();
    let raw = input_bytes(c);
    let input = &String::from_utf8_lossy(&raw).into_owned();
    let want_err = c["master"].is_null();
    let fail = |why: String, out: &mut Vec<String>| out.push(format!("master {input:?} @ {url}: {why}"));
    let m = match (parse_master(url, &raw), want_err) {
        (Ok(m), false) => m,
        (Err(_), true) => return,
        (Ok(_), true) => return fail("go failed, rust parsed".into(), out),
        (Err(e), false) => return fail(format!("go parsed, rust failed: {e}"), out),
    };
    let w = &c["master"];
    let want_variants = w["variants"].as_array().cloned().unwrap_or_default();
    if m.variants.len() != want_variants.len() {
        return fail(
            format!("{} variants want {}", m.variants.len(), want_variants.len()),
            out,
        );
    }
    for (v, wv) in m.variants.iter().zip(&want_variants) {
        let g = [
            wv["URL"].clone(),
            wv["Codecs"].clone(),
            wv["Resolution"].clone(),
            wv["VideoRange"].clone(),
            wv["HDCP"].clone(),
            wv["CPC"].clone(),
            wv["Bandwidth"].clone(),
            wv["AvgBandwidth"].clone(),
            wv["SampleRate"].clone(),
            wv["BitDepth"].clone(),
        ];
        if variant_row(v) != Value::Array(g.to_vec()) {
            return fail(format!("variant {} want {wv}", variant_row(v)), out);
        }
    }
    let want_alts = w["alts"].as_array().cloned().unwrap_or_default();
    let got_alts: Vec<_> = m
        .alternatives
        .iter()
        .map(|a| serde_json::json!([a.group_id, a.name, a.uri]))
        .collect();
    let want_alts: Vec<_> = want_alts
        .iter()
        .map(|a| serde_json::json!([a["Group"], a["Name"], a["URI"]]))
        .collect();
    if got_alts != want_alts {
        return fail(format!("alternatives {got_alts:?} want {want_alts:?}"), out);
    }
    let sel = &w["select"];
    let prios: [&[&str]; 5] = [
        &[],
        &["audio-alac-stereo-48000-24"],
        &["audio-stereo-256", "audio-stereo-128"],
        &["a", "b", "c"],
        &["stereo", "alac"],
    ];
    for (i, p) in prios.iter().enumerate() {
        let want = &sel[format!("audio{i}")];
        let got = m.select_audio_variant(p);
        let ok = match &got {
            Ok(u) => want[0] == u.as_str() && want[1] == false,
            Err(_) => want[1] == true,
        };
        if !ok {
            return fail(format!("select_audio_variant {p:?}: {got:?} want {want}"), out);
        }
    }
    for h in [0, 240, 480, 720, 1080, 1440, 2160, 99999] {
        let want = &sel[format!("video{h}")];
        let got = m.select_video_variant_with_codec(h);
        let ok = match &got {
            Ok((u, c, r)) => {
                want[0] == u.as_str() && want[1] == c.as_str() && want[2] == r.as_str() && want[3] == false
            }
            Err(_) => want[3] == true,
        };
        if !ok {
            return fail(format!("select_video_variant {h}: {got:?} want {want}"), out);
        }
    }
    for codec in ["", "alac", "mp4a", "avc1", "hvc1", "ec-3", "zzz"] {
        if sel[format!("codec_{codec}")] != m.select_by_codec(codec).as_str() {
            return fail(format!("select_by_codec {codec:?}"), out);
        }
    }
    for hi in [false, true] {
        let want = &sel[format!("alac{hi}")];
        let got = m.select_alac(hi);
        let ok = match &got {
            Some(v) => {
                want[3] == true && want[0] == v.url.as_str() && want[1] == v.sample_rate && want[2] == v.bit_depth
            }
            None => want[3] == false,
        };
        if !ok {
            return fail(format!("select_alac {hi}: {got:?} want {want}"), out);
        }
    }
    if sel["heights"].as_array().cloned().unwrap_or_default()
        != m.video_heights()
            .iter()
            .map(|h| serde_json::json!(h))
            .collect::<Vec<_>>()
    {
        return fail(
            format!("video_heights {:?} want {}", m.video_heights(), sel["heights"]),
            out,
        );
    }
    let want_fb = sel["fallback"].as_array().cloned().unwrap_or_default();
    let mut got_fb = Vec::new();
    for v in &m.variants {
        let f = m.video_fallback(v);
        got_fb.push(serde_json::json!([
            v.height(),
            f.as_ref().map_or("", |f| f.url.as_str()),
            f.is_some()
        ]));
        assert!(m.variant_for(&v.url).is_some_and(|g| g.url == v.url));
    }
    if got_fb != want_fb {
        fail(format!("video_fallback {got_fb:?} want {want_fb:?}"), out);
    }
}

fn check_cbcs(c: &Value, out: &mut Vec<String>) {
    let url = c["url"].as_str().unwrap();
    let raw = input_bytes(c);
    let input = &String::from_utf8_lossy(&raw).into_owned();
    let want_err = c["cbcs"].is_null();
    let fail = |why: String, out: &mut Vec<String>| out.push(format!("cbcs {input:?} @ {url}: {why}"));
    let m = match (parse_media_cbcs(url, &raw), want_err) {
        (Ok(m), false) => m,
        (Err(_), true) => return,
        (Ok(_), true) => return fail("go failed, rust parsed".into(), out),
        (Err(e), false) => return fail(format!("go parsed, rust failed: {e}"), out),
    };
    let w = &c["cbcs"];
    let ok = m.file_url == w["file_url"].as_str().unwrap()
        && m.key_uris == strs(&w["keys"])
        && m.kid_base64 == w["kid"].as_str().unwrap()
        && bits_list(&m.segment_durations) == strs(&w["dur_bits"]);
    if !ok {
        fail(format!("{m:?} want {w}"), out);
    }
}

/// Every playlist Go parsed: the same result (or the same failure), and the same answers from every selection
/// function, on 5,500 playlists made of real fixtures, the fuzz corpus and generated ones with deliberate
/// damage, a tenth of them containing bytes that are not valid UTF-8.
#[test]
fn agrees_with_go_on_the_recorded_playlists() {
    let cases = load();
    assert!(cases.len() > 5000, "fixture truncated: {}", cases.len());
    assert!(
        cases.iter().filter(|c| c["input_b64"].is_string()).count() > 300,
        "the fixture must carry inputs that are not UTF-8"
    );
    let mut bad = Vec::new();
    let mut ok_counts = [0usize; 3];
    for c in &cases {
        let before = bad.len();
        check_media(c, &mut bad);
        check_master(c, &mut bad);
        check_cbcs(c, &mut bad);
        if bad.len() == before {
            for (n, k) in ["media", "master", "cbcs"].iter().enumerate() {
                if !c[*k].is_null() {
                    ok_counts[n] += 1;
                }
            }
        }
    }
    assert!(
        ok_counts.iter().all(|&n| n > 200),
        "too few successful parses to mean anything: {ok_counts:?}"
    );
    assert!(
        bad.is_empty(),
        "{} differences ({} cases); first ones:\n{}",
        bad.len(),
        cases.len(),
        bad.iter().take(15).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// Go's fuzz targets feed arbitrary bytes; here every prefix of a few hundred real and damaged playlists must be
/// parsed or refused without a panic (a panic in a background goroutine would take the engine down).
#[test]
fn no_prefix_of_any_recorded_playlist_panics() {
    let cases = load();
    let mut seen = std::collections::HashSet::new();
    for c in cases.iter().filter(|c| !c["media"].is_null()).take(600) {
        let input = input_bytes(c);
        if !seen.insert(input.clone()) {
            continue;
        }
        for end in 0..=input.len() {
            let part = &input[..end];
            let _ = parse_media("https://example.test/a/p.m3u8", part);
            let _ = parse_master("https://example.test/a/p.m3u8", part);
            let _ = parse_media_cbcs("https://example.test/a/p.m3u8", part);
        }
    }
}
