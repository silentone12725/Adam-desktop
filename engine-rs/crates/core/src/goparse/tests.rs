use super::*;
use serde_json::Value;

fn bits(f: f64) -> String {
    format!("{:x}", f.to_bits())
}

/// Go's NaN has more than one bit pattern; any NaN is the same result here.
fn same_float(go_bits: &str, rust: f64) -> bool {
    let g = f64::from_bits(u64::from_str_radix(go_bits, 16).unwrap());
    (g.is_nan() && rust.is_nan()) || go_bits == bits(rust)
}

#[test]
fn agrees_with_go_strconv_and_sscanf_on_the_recorded_corpus() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/compat/goparse/cases.json.gz"
    );
    let f = std::fs::File::open(path).expect("fixture written by internal/m3u8safe TestScanCompatWrite");
    let cases: Vec<Value> = serde_json::from_reader(flate2::read::GzDecoder::new(f)).unwrap();
    let mut bad = Vec::new();
    for c in &cases {
        let (func, input) = (c["fn"].as_str().unwrap(), c["in"].as_str().unwrap());
        let want_err = c["err"].as_bool().unwrap();
        let out = c["out"].as_str().unwrap();
        let out2 = c["out2"].as_str().unwrap_or("");
        // Ok(true) means "matches Go".
        let verdict: Result<bool, String> = match func {
            "parse_float" => match parse_float(input) {
                Ok(f) => Ok(!want_err && same_float(out, f)),
                Err(NumError::Range) => Ok(want_err),
                Err(_) => Ok(want_err),
            },
            "parse_int" => match parse_int(input) {
                Ok(v) => Ok(!want_err && v.to_string() == out),
                Err(_) => Ok(want_err),
            },
            "scan_int" => match Scanner::new(input).int() {
                Ok(v) => Ok(!want_err && v.to_string() == out),
                Err(_) => Ok(want_err),
            },
            "scan_u8" => match Scanner::new(input).uint(8) {
                Ok(v) => Ok(!want_err && v.to_string() == out),
                Err(_) => Ok(want_err),
            },
            "scan_u64" => match Scanner::new(input).uint(64) {
                Ok(v) => Ok(!want_err && v.to_string() == out),
                Err(_) => Ok(want_err),
            },
            "scan_float" => match Scanner::new(input).float() {
                Ok(f) => Ok(!want_err && same_float(out, f)),
                Err(_) => Ok(want_err),
            },
            "scan_string" => match Scanner::new(input).string() {
                Ok(s) => Ok(!want_err && s == out),
                Err(_) => Ok(want_err),
            },
            "scan_range" => {
                let mut s = Scanner::new(input);
                let r = s.int().and_then(|a| {
                    s.literal("@")?;
                    Ok((a, s.int()?))
                });
                match r {
                    Ok((a, b)) => Ok(!want_err && a.to_string() == out && b.to_string() == out2),
                    Err(_) => Ok(want_err),
                }
            }
            "scan_wv" | "scan_wv_tight" => {
                let line = if func == "scan_wv" {
                    format!("#WV-AUDIO-CHANNELS {input}")
                } else {
                    format!("#WV-AUDIO-CHANNELS{input}")
                };
                let mut s = Scanner::new(&line);
                let r = s.literal("#WV-AUDIO-CHANNELS").and_then(|()| {
                    s.space()?;
                    s.uint(64)
                });
                match r {
                    Ok(v) => Ok(!want_err && v.to_string() == out),
                    Err(_) => Ok(want_err),
                }
            }
            "scan_res" => {
                // "%dx%d": counts how many verbs succeeded; the values are what was stored.
                let mut s = Scanner::new(input);
                let (mut a, mut b, mut n) = (0i64, 0i64, 0);
                if let Ok(v) = s.int() {
                    a = v;
                    n = 1;
                    if s.literal("x").is_ok()
                        && let Ok(v) = s.int()
                    {
                        b = v;
                        n = 2;
                    }
                }
                Ok(a.to_string() == out && format!("{b}/{n}") == out2)
            }
            f => panic!("unknown fn {f}"),
        };
        if verdict != Ok(true) {
            bad.push(format!("{func} {input:?}: go err={want_err} out={out:?}/{out2:?}"));
        }
    }
    assert!(cases.len() > 10000, "fixture truncated: {}", cases.len());
    assert!(
        bad.is_empty(),
        "{} of {} cases differ; first ones:\n{}",
        bad.len(),
        cases.len(),
        bad.iter().take(30).cloned().collect::<Vec<_>>().join("\n")
    );
}
