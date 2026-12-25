use std::fs;
use std::io::Read;

use flate2::read::GzDecoder;
use serde_json::Value;
use time::OffsetDateTime;

use crate::deviceid::*;
use crate::signin::*;

fn gz_lines(name: &str) -> Vec<Value> {
    let path = format!("{}/../../testdata/compat/drm/{name}", env!("CARGO_MANIFEST_DIR"));
    let mut text = String::new();
    GzDecoder::new(fs::File::open(path).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

const RAND: &str = "<random>";

/// Replaces a freshly generated Android ID with a marker; an ID that came from a file or is the legacy one stays.
fn mask(text: &str, known: &[&str]) -> String {
    let t = text.trim_end_matches('\n');
    let id = t.rsplit('/').next().unwrap_or(t);
    let fresh = id.len() == 16 && id.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) && !known.contains(&id);
    if fresh {
        text.replace(id, RAND)
    } else {
        text.to_string()
    }
}

#[test]
fn device_info_agrees_with_go_for_every_directory_and_profile() {
    let cases = gz_lines("deviceinfo.jsonl.gz");
    assert!(cases.len() >= 3000);
    for c in &cases {
        let dir = tempfile::tempdir().unwrap();
        if c["session_ready"].as_bool().unwrap() {
            fs::write(dir.path().join("session-ready"), "1").unwrap();
        }
        if let Some(id) = c["device_id"].as_str() {
            fs::write(dir.path().join(DEVICE_ID_FILE), id).unwrap();
        }
        if let Some(p) = c["profile"].as_str() {
            fs::write(dir.path().join(DEVICE_PROFILE_FILE), p).unwrap();
        }
        let env = s(&c["env"]);
        let out = device_info(dir.path(), env).unwrap();
        assert_eq!(s(&c["err"]), "", "{c}");
        let known: Vec<String> = c["device_id"]
            .as_str()
            .map(|i| vec![i.trim().to_string()])
            .unwrap_or_default();
        let known: Vec<&str> = known.iter().map(String::as_str).chain([LEGACY_ANDROID_ID]).collect();
        assert_eq!(mask(&out, &known), mask(s(&c["out"]), &known), "{c}");
        let after = fs::read_to_string(dir.path().join(DEVICE_ID_FILE)).unwrap_or_else(|_| "<absent>".into());
        assert_eq!(mask(&after, &known), mask(s(&c["id_after"]), &known), "{c}");
        let (v, from_env) = device_profile_value(dir.path(), env);
        assert_eq!(
            (v.as_str(), from_env),
            (s(&c["value"]), c["from_env"].as_bool().unwrap()),
            "{c}"
        );
    }
}

#[test]
fn a_new_install_gets_its_own_stable_device_id() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let id_of = |d: &std::path::Path| {
        device_info(d, "")
            .unwrap()
            .strip_prefix(DEVICE_INFO_PREFIX)
            .unwrap()
            .to_string()
    };
    let (ia, ib) = (id_of(a.path()), id_of(b.path()));
    assert!(ia.len() == 16 && ia != LEGACY_ANDROID_ID && ia != ib);
    assert_eq!(id_of(a.path()), ia);
    #[cfg(unix)]
    {
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &fs::metadata(a.path().join(DEVICE_ID_FILE)).unwrap().permissions(),
        );
        assert_eq!(mode & 0o777, 0o600);
    }
    // the temporary file is gone
    assert!(
        fs::read_dir(a.path())
            .unwrap()
            .all(|e| !e.unwrap().file_name().to_string_lossy().contains(".tmp-"))
    );
    assert!(
        device_info(a.path(), "").unwrap().contains("/en-US/en-US/"),
        "the English locale is part of the string"
    );
}

#[test]
fn the_environment_profile_wins_over_the_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(DEVICE_PROFILE_FILE), "oneplus-11\n").unwrap();
    assert!(device_info(dir.path(), "pixel-8").unwrap().contains("/Google Pixel 8/"));
    assert!(device_info(dir.path(), "").unwrap().contains("/OnePlus CPH2449/"));
}

#[test]
fn classification_agrees_with_go() {
    let cases = gz_lines("classify.jsonl.gz");
    assert!(cases.len() >= 6000);
    for c in &cases {
        let f = classify_sign_in_error(s(&c["msg"]));
        let kind = serde_json::to_value(f.kind).unwrap();
        assert_eq!(
            (kind.as_str().unwrap(), f.message.as_str(), f.url.as_str()),
            (s(&c["kind"]), s(&c["message"]), s(&c["url"])),
            "{c}"
        );
    }
}

#[test]
fn a_failure_is_written_the_way_the_snapshot_publishes_it() {
    let f = classify_sign_in_error("authenticate: too many attempts");
    assert_eq!(
        serde_json::to_string(&f).unwrap(),
        r#"{"kind":"locked","message":"Apple has blocked sign-ins for now after several wrong attempts. Wait a while, or reset your password, then try again.","url":"https://iforgot.apple.com"}"#
    );
    let f = classify_sign_in_error("timed out");
    assert_eq!(
        serde_json::to_string(&f).unwrap(),
        r#"{"kind":"timeout","message":"Apple did not answer in time. Check your connection and try again."}"#
    );
}

fn at(mins: i64) -> OffsetDateTime {
    time::macros::datetime!(2026-12-05 12:00 UTC) + time::Duration::minutes(mins)
}

fn rejected() -> SignInFailure {
    classify_sign_in_error("Apple said the password is incorrect")
}

#[test]
fn two_wrong_passwords_pause_sign_ins_and_a_success_clears_the_pause() {
    let dir = tempfile::tempdir().unwrap();
    let p = PauseFile::new(dir.path());
    p.note_outcome(false, &rejected(), at(0));
    assert_eq!(p.paused_until(at(0)), None);
    p.note_outcome(false, &rejected(), at(1));
    assert_eq!(p.paused_until(at(2)), Some(at(16)));
    assert_eq!(p.paused_until(at(16)), None, "the pause ends at its time");
    p.note_outcome(true, &rejected(), at(3));
    assert_eq!(p.paused_until(at(4)), None);
    assert!(!dir.path().join(PAUSE_FILE_NAME).exists());
}

#[test]
fn a_lock_pauses_at_once_and_other_failures_do_not_count() {
    let dir = tempfile::tempdir().unwrap();
    let p = PauseFile::new(dir.path());
    for e in [
        "timed out",
        "FairPlay setup: libs",
        "verification code is incorrect",
        "something",
    ] {
        p.note_outcome(false, &classify_sign_in_error(e), at(0));
    }
    assert_eq!(p.paused_until(at(0)), None);
    p.note_outcome(false, &classify_sign_in_error("account locked"), at(0));
    assert_eq!(p.paused_until(at(1)), Some(at(30)));
}

#[test]
fn old_failures_expire_and_the_file_reads_as_go_writes_it() {
    let dir = tempfile::tempdir().unwrap();
    let p = PauseFile::new(dir.path());
    fs::write(
        dir.path().join(PAUSE_FILE_NAME),
        r#"{"failures":1,"last":"2026-12-04T10:00:00.123456789+02:00","until":"0001-01-01T00:00:00Z"}"#,
    )
    .unwrap();
    p.note_outcome(false, &rejected(), at(0)); // the earlier failure is over a day old: this is the first again
    assert_eq!(p.paused_until(at(1)), None);
    let v: Value = serde_json::from_slice(&fs::read(dir.path().join(PAUSE_FILE_NAME)).unwrap()).unwrap();
    assert_eq!(v["failures"], 1);
    assert_eq!(v["until"], "0001-01-01T00:00:00Z");
    fs::write(dir.path().join(PAUSE_FILE_NAME), "not json").unwrap();
    assert_eq!(p.paused_until(at(0)), None, "a damaged file means no pause");
}

#[test]
fn the_pause_message_rounds_to_whole_minutes_and_never_says_less_than_one() {
    let e = SignInPausedError { until: at(15) };
    assert!(
        e.message_at(at(0))
            .starts_with("Sign-in is paused for 15 more minutes to protect")
    );
    assert!(
        e.message_at(at(14) + time::Duration::seconds(40))
            .contains("for 1 more minutes")
    );
    assert!(e.message_at(at(30)).contains("for 1 more minutes"));
    let half = SignInPausedError {
        until: at(0) + time::Duration::seconds(90),
    };
    assert!(
        half.message_at(at(0)).contains("for 2 more minutes"),
        "a half minute rounds up"
    );
}

#[test]
fn every_preset_is_usable_and_only_the_default_is_samsung() {
    for name in [
        "samsung-s9",
        "pixel-8",
        "oneplus-11",
        "moto-edge-40",
        "xiaomi-13",
        "nothing-2",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let info = device_info(dir.path(), name).unwrap();
        let f: Vec<&str> = info.split('/').collect();
        assert_eq!(f.len(), 9, "{name}: {info}");
        assert!(!f[3].is_empty());
        assert!(
            name == "samsung-s9" || !f[4].to_lowercase().contains("samsung"),
            "{name}"
        );
    }
}

// ── session files, sign-out and the lock ──

use std::collections::BTreeMap;
use std::path::Path;

use crate::session::{LogoutScope, SessionManager};
use crate::sessionlock::acquire_session_lock;

fn snapshot(dir: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if p.is_dir() {
                out.insert(format!("{rel}/"), String::new());
                walk(root, &p, out);
            } else {
                out.insert(
                    rel,
                    String::from_utf8_lossy(&fs::read(&p).unwrap_or_default()).into_owned(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

#[test]
fn session_state_and_sign_out_agree_with_go_on_every_directory() {
    let cases = gz_lines("session.jsonl.gz");
    assert!(cases.len() >= 2500);
    let mut cleared = 0;
    for c in &cases {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("drm");
        fs::create_dir_all(&base).unwrap();
        let files = c["files"].as_object().unwrap();
        // Windows names are not case sensitive: a recorded directory holding two names that differ only in case cannot exist there
        if cfg!(windows) {
            let mut lower: Vec<String> = files.keys().map(|k| k.to_lowercase()).collect();
            lower.sort();
            if lower.windows(2).any(|w| w[0] == w[1]) {
                continue;
            }
        }
        for (n, _) in files.iter().filter(|(n, _)| n.ends_with('/')) {
            fs::create_dir_all(base.join(n)).unwrap();
        }
        for (n, v) in files.iter().filter(|(n, _)| !n.ends_with('/')) {
            fs::create_dir_all(base.join(n).parent().unwrap()).unwrap();
            fs::write(base.join(n), s(v)).unwrap();
        }
        for n in c["old"].as_array().cloned().unwrap_or_default() {
            let f = fs::File::options().write(true).open(base.join(s(&n))).unwrap();
            f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
                .unwrap();
        }
        let sm = SessionManager::new(&base);
        let web: Vec<String> = c["web"].as_array().unwrap().iter().map(|v| s(v).to_string()).collect();
        if web.iter().any(|w| !w.is_empty()) {
            sm.set_web_session(move || (web[0].clone(), web[1].clone()));
        }
        let ops = c["ops"].as_array().cloned().unwrap_or_default();
        let outs = c["out"].as_array().cloned().unwrap_or_default();
        for (op, want) in ops.iter().zip(&outs) {
            let got = match s(op) {
                "has" => sm.has_session().to_string(),
                "storefront" => sm.read_storefront_id(),
                "token" => sm.read_music_token(),
                "mark-account" => sm
                    .mark_logout_pending(LogoutScope::Account)
                    .err()
                    .map(|e| e.to_string())
                    .unwrap_or_default(),
                "mark-device" => sm
                    .mark_logout_pending(LogoutScope::Device)
                    .err()
                    .map(|e| e.to_string())
                    .unwrap_or_default(),
                "complete" => sm
                    .complete_pending_logout()
                    .err()
                    .map(|e| e.to_string())
                    .unwrap_or_default(),
                "clear" => {
                    cleared += 1;
                    sm.clear_session().err().map(|e| e.to_string()).unwrap_or_default()
                }
                "info" => sm
                    .session_info()
                    .map_or("<nil>".into(), |i| format!("{}|{}", i.storefront_id, i.music_token)),
                "pending" => {
                    // the scope and whether anything is pending, as Go's internal listing reports them
                    let (scope, any) = sm.pending_for_test();
                    format!("{}||{any}", scope.as_str())
                }
                other => panic!("{other}"),
            };
            assert_eq!(got, s(want), "{op} in {c}");
        }
        let want: BTreeMap<String, String> = c["after"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), s(v).to_string()))
            .collect();
        assert_eq!(snapshot(&base), want, "{c}");
    }
    assert!(cleared > if cfg!(windows) { 100 } else { 300 });
}

#[test]
fn only_one_engine_holds_the_session_lock() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        acquire_session_lock(Path::new("")).unwrap().is_none(),
        "no directory means nothing to guard"
    );
    let mut first = acquire_session_lock(dir.path()).unwrap().unwrap();
    let pid = fs::read_to_string(&first.path).unwrap();
    assert_eq!(pid.trim(), std::process::id().to_string());
    let e = acquire_session_lock(dir.path()).err().unwrap().to_string();
    assert!(
        e.contains("session already owned by another engine instance")
            && e.contains(&format!("held by pid {}", pid.trim())),
        "{e}"
    );
    first.release().unwrap();
    let again = acquire_session_lock(dir.path()).unwrap();
    assert!(again.is_some(), "a released lock can be taken again");
}

#[test]
fn a_hook_failure_keeps_the_request_and_a_failed_sync_counts_as_pending() {
    use crate::session::FileHooks;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    fs::write(base.join("session-ready"), "1").unwrap();
    fs::write(base.join("STOREFRONT_ID"), "us").unwrap();
    fs::write(base.join("MUSIC_TOKEN"), "tok").unwrap();
    let sm = SessionManager::new(base);
    assert!(sm.has_session());
    sm.set_hooks(FileHooks {
        sync_dir: Arc::new(|_| Err(std::io::Error::other("disk gone"))),
        ..Default::default()
    });
    let e = sm.clear_session().err().unwrap().to_string();
    assert!(e.contains("sync") && e.contains("disk gone"), "{e}");
    assert!(!base.join("session-ready").exists(), "the files are already gone");
    assert!(
        !sm.has_session() && sm.complete_pending_logout().is_err(),
        "an unsynced sign-out is still pending"
    );
    sm.set_hooks(FileHooks::default());
    sm.complete_pending_logout().unwrap();
    assert!(!base.join("logout-pending").exists());
}

#[test]
fn storefront_ids_lose_their_platform_suffix() {
    use crate::session::normalize_storefront_id as n;
    assert_eq!((n("143467-2,31"), n("us"), n(""), n("-x")), ("143467", "us", "", ""));
}

#[test]
fn a_failed_delete_keeps_the_request_and_a_failed_marker_write_changes_nothing() {
    use crate::session::FileHooks;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    fs::write(base.join("MUSIC_TOKEN"), "tok").unwrap();
    let sm = SessionManager::new(base);
    sm.set_hooks(FileHooks {
        remove_all: Arc::new(|p| {
            if p.ends_with("MUSIC_TOKEN") {
                Err(std::io::Error::other("busy"))
            } else {
                Ok(())
            }
        }),
        ..Default::default()
    });
    assert!(sm.clear_session().is_err());
    assert_eq!(
        fs::read_to_string(base.join("logout-pending")).unwrap(),
        "account",
        "the request stays for the next pass"
    );
    sm.set_hooks(FileHooks::default());
    sm.complete_pending_logout().unwrap();
    assert!(!base.join("MUSIC_TOKEN").exists() && !base.join("logout-pending").exists());

    sm.set_hooks(FileHooks {
        write_marker: Arc::new(|_, _| Err(std::io::Error::other("read-only"))),
        ..Default::default()
    });
    fs::write(base.join("MUSIC_TOKEN"), "tok").unwrap();
    assert!(sm.mark_logout_pending(LogoutScope::Device).is_err());
    assert!(base.join("MUSIC_TOKEN").exists() && !base.join("logout-pending").exists());
}

// ── the identity store ──

use crate::identity::*;

fn mask_text(text: &str, known: &[String]) -> String {
    use std::sync::LazyLock;
    static HEX: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[0-9a-f]{16}").unwrap());
    static TIME: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ").unwrap());
    let a = HEX.replace_all(text, |c: &regex::Captures| {
        if known.iter().any(|k| k.contains(&c[0])) {
            c[0].to_string()
        } else {
            "<rand>".into()
        }
    });
    TIME.replace_all(&a, |c: &regex::Captures| {
        if known.iter().any(|k| k.contains(&c[0])) {
            c[0].to_string()
        } else {
            "<time>".into()
        }
    })
    .into_owned()
}

#[test]
fn labels_agree_with_go() {
    for c in gz_lines("labels.jsonl.gz") {
        let got = validate_identity_label(s(&c["in"]));
        match got {
            Ok(v) => assert_eq!((v.as_str(), ""), (s(&c["out"]), s(&c["err"])), "{c}"),
            Err(e) => assert_eq!(e.to_string(), s(&c["err"]), "{c}"),
        }
    }
}

fn info_json(i: &IdentityInfo) -> Value {
    serde_json::to_value(i).unwrap()
}

#[test]
fn the_identity_store_agrees_with_go_on_every_folder_and_operation() {
    let cases = gz_lines("identity.jsonl.gz");
    assert!(cases.len() >= 2500);
    let mut saved_ok = 0;
    for c in &cases {
        // Windows names are not case sensitive: a folder named in capitals would answer to the lower-case id
        if cfg!(windows)
            && c["saved"]
                .as_object()
                .unwrap()
                .keys()
                .any(|k| k.bytes().any(|b| b.is_ascii_uppercase()))
        {
            continue;
        }
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("drm");
        fs::create_dir_all(&base).unwrap();
        let mut known: Vec<String> = Vec::new();
        for (n, v) in c["active"].as_object().unwrap() {
            fs::write(base.join(n), s(v)).unwrap();
            known.push(s(v).to_string());
        }
        for (id, files) in c["saved"].as_object().unwrap() {
            let d = tmp.path().join("identities").join(id);
            fs::create_dir_all(&d).unwrap();
            known.push(id.clone());
            for (n, v) in files.as_object().unwrap() {
                fs::write(d.join(n), s(v)).unwrap();
                known.push(s(v).to_string());
            }
        }
        let env = s(&c["env"]).to_string();
        let st = IdentityStore::with_env(&base, move || env.clone());
        for (op, want) in c["ops"].as_array().unwrap().iter().zip(c["out"].as_array().unwrap()) {
            let op: Vec<&str> = op.as_array().unwrap().iter().map(s).collect();
            let err = |r: Result<(), IdentityError>| r.err().map(|e| e.to_string()).unwrap_or_default();
            let got = match op[0] {
                "active" => info_json(&st.active()).to_string(),
                "list" => {
                    // Go marshals an empty (nil) list as null
                    let l = st.list();
                    if l.is_empty() {
                        "null".to_string()
                    } else {
                        serde_json::to_string(&l).unwrap()
                    }
                }
                "get" => match st.get(op[1]) {
                    Some(v) => format!("true{}", info_json(&v)),
                    None => format!("false{}", info_json(&IdentityInfo::default())),
                },
                "save" => match st.save(op[1]) {
                    Ok(v) => {
                        saved_ok += 1;
                        format!("|{}", info_json(&v))
                    }
                    Err(e) => format!("{e}|{}", info_json(&IdentityInfo::default())),
                },
                "delete" => err(st.delete(op[1])),
                "preset" => err(st.set_preset(op[1])),
                "restore" => err(st.restore(op[1])),
                "presets" => format!(
                    "{}{}",
                    serde_json::to_string(&preset_names()).unwrap(),
                    preset_info("pixel-8").map_or("null".into(), |i| info_json(&i).to_string())
                ),
                other => panic!("{other}"),
            };
            // compare as JSON where the output is JSON (key order differs); the masks hide fresh ids and times
            let norm = |t: &str| -> Value {
                let m = mask_text(t, &known);
                let (head, json) = m.find(['{', '[']).map_or((m.as_str(), ""), |i| (&m[..i], &m[i..]));
                serde_json::json!([head, serde_json::from_str::<Value>(json).unwrap_or(Value::Null)])
            };
            assert_eq!(norm(&got), norm(s(want)), "{op:?} in {c}");
        }
        let want: BTreeMap<String, String> = c["after"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (mask_text(k, &known), mask_text(s(v), &known)))
            .collect();
        let got: BTreeMap<String, String> = snapshot(tmp.path())
            .into_iter()
            .map(|(k, v)| (mask_text(&k, &known), mask_text(&v, &known)))
            .collect();
        // Go's meta.json is the compact encoding of a struct; compare saved metadata as JSON
        let norm_map = |m: BTreeMap<String, String>| -> BTreeMap<String, Value> {
            m.into_iter()
                .map(|(k, v)| {
                    let j = if k.ends_with("meta.json") {
                        serde_json::from_str(&v).unwrap_or(Value::String(v))
                    } else {
                        Value::String(v)
                    };
                    (k, j)
                })
                .collect()
        };
        assert_eq!(norm_map(got), norm_map(want), "{c}");
    }
    assert!(saved_ok > 30, "{saved_ok}");
}

// ── identity bundles ──

use crate::bundle::open_bundle;

fn b64(v: &Value) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(s(v)).unwrap()
}

/// One recorded case against Rust: `Ok(true)` opened as Go did, `Ok(false)` failed as Go did, `Err` says how it disagrees.
fn check_bundle_case(c: &Value) -> Result<bool, String> {
    let data = b64(&c["bundle"]);
    let want_err = s(&c["err"]);
    match open_bundle(&data, s(&c["pass"])) {
        Ok((m, files)) => {
            use sha2::{Digest, Sha256};
            let hashes: BTreeMap<String, String> = files
                .iter()
                .map(|(n, b)| {
                    (
                        n.clone(),
                        Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect(),
                    )
                })
                .collect();
            let want: BTreeMap<String, String> = c["files"]
                .as_object()
                .map(|o| o.iter().map(|(k, v)| (k.clone(), s(v).to_string())).collect())
                .unwrap_or_default();
            if !want_err.is_empty() || hashes != want || m.label != s(&c["label"]) || m.profile != s(&c["profile"]) {
                return Err(format!("{}: rust opened it, go says {want_err:?}", s(&c["kind"])));
            }
            Ok(true)
        }
        Err(e) if e.to_string() == want_err => Ok(false),
        Err(e) => Err(format!("{}: rust says {e}, go says {want_err:?}", s(&c["kind"]))),
    }
}

#[test]
fn bundles_open_and_fail_exactly_as_they_do_in_go() {
    let cases = gz_lines("bundle.jsonl.gz");
    assert!(cases.len() >= 600);
    // the key derivation dominates, so the cases run on every core
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let results: Vec<Result<bool, String>> = std::thread::scope(|sc| {
        let handles: Vec<_> = (0..threads)
            .map(|t| {
                let cases = &cases;
                sc.spawn(move || {
                    cases
                        .iter()
                        .skip(t)
                        .step_by(threads)
                        .map(check_bundle_case)
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    let failures: Vec<String> = results.iter().filter_map(|r| r.as_ref().err().cloned()).collect();
    let (ok, bad) = (
        results.iter().filter(|r| **r == Ok(true)).count(),
        results.iter().filter(|r| **r == Ok(false)).count(),
    );
    assert!(
        failures.is_empty(),
        "{} of {} disagree; first:\n{}",
        failures.len(),
        cases.len(),
        failures.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
    );
    assert!(ok > 80 && bad > 300, "{ok} {bad}");
}

/// Writes bundles the Go engine must open (`TestRustBundlesOpen`), when `ADAM_WRITE_RUST_BUNDLES=1`; otherwise checks
/// that the recorded ones still open here with the same files.
#[test]
fn bundles_written_here_open_here_and_in_go() {
    use crate::bundle::BundleParams;
    use base64::Engine;
    let engine = base64::engine::general_purpose::STANDARD;
    let path = format!(
        "{}/../../testdata/compat/drm/rust-bundles.json",
        env!("CARGO_MANIFEST_DIR")
    );
    if std::env::var("ADAM_WRITE_RUST_BUNDLES").as_deref() == Ok("1") {
        let mut cases = Vec::new();
        for (i, label) in ["Laptop", "My Mac (2)", "日本語", "'&+#@:"].into_iter().enumerate() {
            let tmp = tempfile::tempdir().unwrap();
            let base = tmp.path().join("drm");
            fs::create_dir_all(&base).unwrap();
            fs::write(
                base.join("device-id"),
                format!("{:016x}\n", 0x0123_4567_89ab_cdefu64 + i as u64),
            )
            .unwrap();
            if i % 2 == 0 {
                fs::write(base.join("adi.pb"), vec![7u8; 300]).unwrap();
                fs::write(base.join("fsi.pdat"), "records").unwrap();
            }
            if i == 3 {
                fs::write(base.join("device-profile"), "pixel-8\n").unwrap();
            }
            let st = IdentityStore::with_env(&base, String::new);
            let params = BundleParams {
                salt: [i as u8 + 1; 16],
                nonce: [i as u8 + 9; 12],
                created: "2026-01-02T03:04:05Z",
                iterations: 200_000,
            };
            let bundle = st.export_active_with(label, "correct horse battery", params).unwrap();
            let files: BTreeMap<String, String> = ["device-id", "adi.pb", "IC-Info.sids", "fsi.pdat"]
                .iter()
                .filter_map(|n| fs::read(base.join(n)).ok().map(|b| (n.to_string(), engine.encode(b))))
                .collect();
            cases.push(serde_json::json!({"bundle": engine.encode(&bundle), "pass": "correct horse battery", "label": label, "files": files}));
        }
        fs::write(&path, serde_json::to_vec_pretty(&cases).unwrap()).unwrap();
    }
    let cases: Vec<Value> = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(!cases.is_empty());
    for c in &cases {
        let (m, files) = open_bundle(&engine.decode(s(&c["bundle"])).unwrap(), s(&c["pass"])).unwrap();
        assert_eq!(m.label, s(&c["label"]));
        let want: BTreeMap<String, Vec<u8>> = c["files"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), engine.decode(s(v)).unwrap()))
            .collect();
        assert_eq!(files.into_iter().collect::<BTreeMap<_, _>>(), want);
    }
}

fn store_with_identity(extra: &[(&str, &str)]) -> (tempfile::TempDir, IdentityStore) {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("drm");
    fs::create_dir_all(&base).unwrap();
    fs::write(base.join("device-id"), "0123456789abcdef\n").unwrap();
    for (n, v) in extra {
        fs::write(base.join(n), v).unwrap();
    }
    (tmp, IdentityStore::with_env(&base, String::new))
}

#[test]
fn a_bundle_round_trips_and_leaves_the_active_identity_alone() {
    let (tmp, st) = store_with_identity(&[("adi.pb", "records")]);
    let before = snapshot(&tmp.path().join("drm"));
    let b = st.export_active("Laptop", "correct horse battery").unwrap();
    assert_eq!(snapshot(&tmp.path().join("drm")), before);
    // the manifest is readable without the passphrase
    let manifest = String::from_utf8_lossy(&b).into_owned();
    assert!(manifest.contains("pbkdf2-sha256") && manifest.contains("\"label\": \"Laptop\""));
    // it imports into a store that has not got the identity, and a second import is a duplicate
    let (_t3, empty) = {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("drm");
        fs::create_dir_all(&base).unwrap();
        (tmp, IdentityStore::with_env(&base, String::new))
    };
    let info = empty.import(&b, "correct horse battery").unwrap();
    assert_eq!((info.label.as_str(), info.profile.as_str()), ("Laptop", "samsung-s9"));
    assert_eq!(
        empty.import(&b, "correct horse battery").unwrap_err().to_string(),
        "this identity is already saved"
    );
}

#[test]
fn an_imported_label_that_is_taken_gets_a_number() {
    let (_t, st) = store_with_identity(&[]);
    st.save("Laptop").unwrap();
    // import a different identity under the same label
    let (_t2, other) = store_with_identity(&[]);
    fs::write(other_base(&_t2).join("device-id"), "fedcba9876543210").unwrap();
    let b2 = other.export_active("Laptop", "correct horse battery").unwrap();
    assert_eq!(st.import(&b2, "correct horse battery").unwrap().label, "Laptop (2)");
}

fn other_base(t: &tempfile::TempDir) -> std::path::PathBuf {
    t.path().join("drm")
}

#[test]
fn passphrases_are_checked_and_failures_are_throttled() {
    let (_t, st) = store_with_identity(&[]);
    assert_eq!(
        st.export_active("L", "short").unwrap_err().to_string(),
        "the passphrase must have at least 10 characters"
    );
    assert_eq!(
        st.export_active("L", &"x".repeat(257)).unwrap_err().to_string(),
        "the passphrase must have at least 10 characters"
    );
    assert!(
        st.export_active("L", "日本語日本語日本語日").is_ok(),
        "ten characters, not ten bytes"
    );
    let b = st.export_active("L", "correct horse battery").unwrap();
    for _ in 0..5 {
        assert_eq!(
            st.import(&b, "wrong passphrase!").unwrap_err().to_string(),
            "this file is not a valid identity export, or the passphrase is wrong"
        );
    }
    assert_eq!(
        st.import(&b, "correct horse battery").unwrap_err().to_string(),
        "too many failed attempts; wait a minute and try again"
    );
}

// ── state vocabulary ──

use crate::backend::{AuthChallenge, AuthChallengeType, Credentials};
use crate::state::*;

#[test]
fn state_strings_and_snapshots_agree_with_go() {
    let epoch = time::macros::datetime!(0001-01-01 00:00 UTC);
    for c in gz_lines("state.jsonl.gz") {
        match s(&c["kind"]) {
            "state" => {
                let snap = snapshot_for_state_string(s(&c["name"]), c["ready"].as_bool().unwrap(), epoch);
                let want: Value = serde_json::from_str(s(&c["json"])).unwrap();
                assert_eq!(serde_json::to_value(&snap).unwrap(), want, "{c}");
                let p = parse_state_file(s(&c["name"]));
                let ix = |v: Value| v.as_u64().unwrap();
                let parsed = c["parsed"].as_array().unwrap();
                let (process, fairplay, auth, recovery) = (
                    ix(parsed[0].clone()),
                    ix(parsed[1].clone()),
                    ix(parsed[2].clone()),
                    ix(parsed[3].clone()),
                );
                let name_of = |axis: &str, i: u64| -> String {
                    let names: &[&str] = match axis {
                        "process" => &["unknown", "stopped", "starting", "running", "failed"],
                        "fairplay" => &["unknown", "initializing", "ready", "failed"],
                        "auth" => &[
                            "unknown",
                            "signed_out",
                            "signing_in",
                            "challenging",
                            "signed_in",
                            "failed",
                        ],
                        _ => &["unknown", "idle", "scheduled", "refreshing", "failed"],
                    };
                    names[i as usize].to_string()
                };
                assert_eq!(
                    (
                        p.process.as_str().to_string(),
                        p.fairplay.as_str().to_string(),
                        p.auth.as_str().to_string(),
                        p.recovery.as_str().to_string()
                    ),
                    (
                        name_of("process", process),
                        name_of("fairplay", fairplay),
                        name_of("auth", auth),
                        name_of("recovery", recovery)
                    ),
                    "{c}"
                );
            }
            _ => {
                let i: Value = serde_json::from_str(s(&c["in"])).unwrap();
                // rebuild the snapshot from the recorded input
                let ax = |key: &str, n: usize| i[key].as_u64().unwrap() as usize % n;
                let mut snap = DrmSnapshot::default();
                use {
                    AuthState as A, FairPlayState as F, ManagerState as M, ProcessState as P, RecoveryState as R,
                    SessionState as S,
                };
                snap.state = DrmState {
                    manager: [
                        M::Unknown,
                        M::Disabled,
                        M::Initializing,
                        M::Ready,
                        M::ShuttingDown,
                        M::Failed,
                    ][ax("manager", 6)],
                    process: [P::Unknown, P::Stopped, P::Starting, P::Running, P::Failed][ax("process", 5)],
                    authentication: [
                        A::Unknown,
                        A::SignedOut,
                        A::SigningIn,
                        A::Challenging,
                        A::SignedIn,
                        A::Failed,
                    ][ax("auth", 6)],
                    fairplay: [F::Unknown, F::Initializing, F::Ready, F::Failed][ax("fairplay", 4)],
                    session: [S::Unknown, S::Empty, S::Valid, S::Expired][ax("session", 4)],
                    recovery: [R::Unknown, R::Idle, R::Scheduled, R::Refreshing, R::Failed][ax("recovery", 5)],
                };
                let caps = i["caps"].as_array().unwrap();
                snap.capabilities = CapabilityState {
                    cbcs: caps[0].as_bool().unwrap(),
                    alac: caps[1].as_bool().unwrap(),
                    atmos: caps[2].as_bool().unwrap(),
                    hi_res: caps[3].as_bool().unwrap(),
                };
                snap.message = s(&i["message"]).to_string();
                if let Some(ch) = i["challenge"].as_object() {
                    snap.challenge = Some(AuthChallenge {
                        id: ch.get("id").and_then(|v| v.as_u64()).unwrap_or(0),
                        kind: match ch["type"].as_str().unwrap_or("credentials") {
                            "two_factor" => AuthChallengeType::TwoFactor,
                            "device_approval" => AuthChallengeType::DeviceApproval,
                            "dialog_choice" => AuthChallengeType::DialogChoice,
                            _ => AuthChallengeType::Credentials,
                        },
                        title: ch.get("title").and_then(|v| v.as_str()).unwrap_or("").into(),
                        description: ch.get("description").and_then(|v| v.as_str()).unwrap_or("").into(),
                        metadata: ch
                            .get("metadata")
                            .and_then(|v| v.as_object())
                            .map(|m| m.iter().map(|(k, v)| (k.clone(), s(v).to_string())).collect())
                            .unwrap_or_default(),
                    });
                }
                if let Some(f) = i["failure"].as_object() {
                    let kind = match f["kind"].as_str().unwrap() {
                        "locked" => crate::signin::FailureKind::Locked,
                        "timeout" => crate::signin::FailureKind::Timeout,
                        _ => crate::signin::FailureKind::Unknown,
                    };
                    snap.failure = Some(crate::signin::SignInFailure {
                        kind,
                        message: s(&f["message"]).into(),
                        url: f.get("url").and_then(|u| u.as_str()).unwrap_or("").into(),
                    });
                }
                let want: Value = serde_json::from_str(s(&c["json"])).unwrap();
                assert_eq!(serde_json::to_value(&snap).unwrap(), want, "{c}");
            }
        }
    }
}

#[test]
fn credentials_never_print_the_password() {
    let c = Credentials {
        email: "a@b.test".into(),
        password: "hunter2".into(),
        unattended: false,
    };
    assert!(!format!("{c:?}").contains("hunter2"));
}

/// `FuzzOpenBundle`: whatever bytes arrive, opening is either an `IdentityError::Bundle` or a bundle that satisfies
/// everything the importer promises (a valid label, only known identity files within their size, a real Android ID). The
/// Go fuzz seeds, then byte flips and truncations of a real export, which reach the layers behind the zip reader.
#[test]
fn hostile_bundles_never_panic_and_what_opens_keeps_the_importers_promises() {
    use crate::bundle::open_bundle;
    use crate::identity::{IdentityError, MAX_IDENTITY_FILE, is_identity_file_name, validate_identity_label};
    const PASS: &str = "correct horse battery";
    let (_t, st) = store_with_identity(&[("adi.pb", "records")]);
    let good = st.export_active("Laptop", PASS).unwrap();

    let mut inputs: Vec<Vec<u8>> = vec![
        good.clone(),
        good[..good.len() / 2].to_vec(),
        b"PK\x03\x04".to_vec(),
        b"not a zip".to_vec(),
        Vec::new(),
    ];
    let step = (good.len() / 12).max(1);
    for at in (0..good.len()).step_by(step) {
        let mut flipped = good.clone();
        flipped[at] ^= 0x55;
        inputs.push(flipped);
        inputs.push(good[..at].to_vec());
    }
    for data in &inputs {
        match open_bundle(data, PASS) {
            Err(e) => assert!(matches!(e, IdentityError::Bundle), "unexpected error type: {e}"),
            Ok((m, files)) => {
                validate_identity_label(&m.label).unwrap_or_else(|_| panic!("accepted a bad label {:?}", m.label));
                for (n, b) in &files {
                    assert!(
                        is_identity_file_name(n) && b.len() as u64 <= MAX_IDENTITY_FILE,
                        "accepted file {n:?} ({} bytes)",
                        b.len()
                    );
                }
                let id = String::from_utf8_lossy(&files[DEVICE_ID_FILE]).trim().to_owned();
                assert!(android_id_ok(&id), "accepted a bad Android ID");
            }
        }
    }
}
