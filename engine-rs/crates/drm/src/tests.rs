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
