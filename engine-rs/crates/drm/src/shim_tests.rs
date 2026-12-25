use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::backend::AccountInfo;
use crate::shim::{DrmShim, PathTooLong};

fn counting() -> (crate::shim::StateCallback, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    (Arc::new(move |n: &str| s2.lock().unwrap().push(n.to_owned())), seen)
}

fn account(dir: &std::path::Path) -> Option<AccountInfo> {
    let s = DrmShim::new();
    s.init(dir.to_str().unwrap(), None).unwrap();
    s.get_account()
}

#[test]
fn init_reports_running_once_before_it_returns_and_shutdown_silences_it() {
    let (cb, seen) = counting();
    let s = DrmShim::new();
    s.init("/x", Some(cb.clone())).unwrap();
    assert_eq!(*seen.lock().unwrap(), ["RUNNING"]);
    assert!(s.initialized());
    s.shutdown();
    s.shutdown();
    assert!(!s.initialized());
    assert_eq!(seen.lock().unwrap().len(), 1, "shutdown reports nothing");
    assert!(s.get_account().is_none());
}

#[test]
fn a_second_init_replaces_the_callback_and_reports_again() {
    let (a, seen_a) = counting();
    let (b, seen_b) = counting();
    let s = DrmShim::new();
    s.init("/x", Some(a)).unwrap();
    s.init("/y", Some(b)).unwrap();
    assert_eq!(seen_a.lock().unwrap().len(), 1);
    assert_eq!(seen_b.lock().unwrap().len(), 1);
    s.init("/z", None).unwrap();
    assert_eq!(seen_b.lock().unwrap().len(), 1, "no callback, nothing reported");
}

#[test]
fn a_base_directory_that_would_not_fit_is_refused() {
    let s = DrmShim::new();
    assert_eq!(s.init(&"a".repeat(4096), None), Err(PathTooLong));
    assert!(s.init(&"a".repeat(4095), None).is_ok());
    assert!(s.get_account().is_none(), "the file paths no longer fit");
}

#[test]
fn the_account_is_read_trimmed_with_an_empty_developer_token() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("MUSIC_TOKEN"), "ab\"c\\d \r\n \n").unwrap();
    std::fs::write(d.path().join("STOREFRONT_ID"), "us\n").unwrap();
    assert_eq!(
        account(d.path()),
        Some(AccountInfo {
            storefront_id: "us".into(),
            dev_token: String::new(),
            music_token: "ab\"c\\d".into()
        })
    );
}

#[test]
fn a_missing_or_empty_music_token_is_no_account_and_a_missing_storefront_is_empty() {
    let d = tempfile::tempdir().unwrap();
    assert!(account(d.path()).is_none());
    std::fs::write(d.path().join("MUSIC_TOKEN"), " \n").unwrap();
    assert!(account(d.path()).is_none(), "whitespace only trims to nothing");
    std::fs::write(d.path().join("MUSIC_TOKEN"), "t").unwrap();
    let a = account(d.path()).unwrap();
    assert_eq!((a.storefront_id.as_str(), a.music_token.as_str()), ("", "t"));
}

#[test]
fn sizes_outside_one_to_65536_bytes_are_refused() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("MUSIC_TOKEN"), vec![b'a'; 65536]).unwrap();
    assert_eq!(account(d.path()).unwrap().music_token.len(), 65536);
    std::fs::write(d.path().join("MUSIC_TOKEN"), vec![b'a'; 65537]).unwrap();
    assert!(account(d.path()).is_none());
    std::fs::write(d.path().join("MUSIC_TOKEN"), b"").unwrap();
    assert!(account(d.path()).is_none());
}

#[test]
fn a_nul_ends_the_value_and_invalid_utf8_reads_as_the_replacement_character() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("MUSIC_TOKEN"), b"abc\0def\n").unwrap();
    assert_eq!(account(d.path()).unwrap().music_token, "abc");
    std::fs::write(d.path().join("MUSIC_TOKEN"), b"\0abc").unwrap();
    assert!(account(d.path()).is_none(), "a leading NUL is an empty C string");
    std::fs::write(d.path().join("MUSIC_TOKEN"), b"a\xffb").unwrap();
    assert_eq!(account(d.path()).unwrap().music_token, "a\u{fffd}b");
}

#[test]
fn a_directory_in_place_of_the_token_file_is_no_account() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("MUSIC_TOKEN")).unwrap();
    assert!(account(d.path()).is_none());
}

#[test]
fn a_callback_runs_with_the_lock_held_so_shutdown_waits_for_it() {
    static ENTERED: AtomicUsize = AtomicUsize::new(0);
    let s = Arc::new(DrmShim::new());
    let s2 = s.clone();
    let cb: crate::shim::StateCallback = Arc::new(move |_| {
        ENTERED.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(150));
    });
    let t = std::thread::spawn(move || s2.init("/x", Some(cb)).unwrap());
    while ENTERED.load(Ordering::SeqCst) == 0 {
        std::thread::yield_now();
    }
    let t0 = std::time::Instant::now();
    s.shutdown();
    assert!(
        t0.elapsed() >= std::time::Duration::from_millis(50),
        "shutdown must not finish while the callback is still running"
    );
    t.join().unwrap();
}

/// The strongest check: the real `drm_linux.c`, compiled here, must give the same answer as the port on the same
/// directories. Skipped where there is no C compiler or no `drm/` source (the sources are not in a bare checkout).
#[cfg(unix)]
#[test]
fn shim_agrees_with_the_c_library() {
    use std::process::Command;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let (drm, oracle) = (
        root.join("drm"),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/shim_oracle.c"),
    );
    if !drm.join("drm_linux.c").exists() || Command::new("cc").arg("--version").output().is_err() {
        eprintln!("skipped: no C compiler or no drm/ sources");
        return;
    }
    let out = tempfile::tempdir().unwrap();
    let exe = out.path().join("oracle");
    let st = Command::new("cc")
        .args(["-std=gnu11", "-I"])
        .arg(&drm)
        .arg("-o")
        .arg(&exe)
        .arg(&oracle)
        .arg(drm.join("drm_linux.c"))
        .arg("-lpthread")
        .status()
        .unwrap();
    assert!(st.success(), "the oracle must build");

    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    const ALPHA: &[u8] = b"ab\"\\ \r\n\t\x01\x1f\0\x7f\x80\xff\xe2\x82\xac/:{}";
    type Case = (Option<Vec<u8>>, Option<Vec<u8>>);
    let mut cases: Vec<Case> = vec![
        (None, None),
        (Some(b"".to_vec()), None),
        (Some(b"t".to_vec()), Some(b"us".to_vec())),
        (Some(vec![b'x'; 65536]), None),
        (Some(vec![b'x'; 65537]), None),
        (Some(b"\0abc".to_vec()), Some(b"\n".to_vec())),
    ];
    for _ in 0..300 {
        let mk = |n: &mut dyn FnMut() -> u64| -> Option<Vec<u8>> {
            let k = n();
            if k.is_multiple_of(7) {
                return None;
            }
            let len = (n() % 40) as usize;
            Some((0..len).map(|_| ALPHA[(n() % ALPHA.len() as u64) as usize]).collect())
        };
        cases.push((mk(&mut next), mk(&mut next)));
    }
    for (i, (mt, sf)) in cases.iter().enumerate() {
        let d = tempfile::tempdir().unwrap();
        if let Some(b) = mt {
            std::fs::write(d.path().join("MUSIC_TOKEN"), b).unwrap();
        }
        if let Some(b) = sf {
            std::fs::write(d.path().join("STOREFRONT_ID"), b).unwrap();
        }
        let o = Command::new(&exe).arg(d.path()).output().unwrap().stdout;
        let nl = o.iter().position(|&b| b == b'\n').unwrap();
        assert_eq!(&o[..nl], b"CB 1", "case {i}");
        let rest = &o[nl + 1..];
        let want: Option<AccountInfo> = if rest.starts_with(b"NULL") {
            None
        } else {
            assert_eq!(rest[0], b'J', "case {i}");
            // The engine decoded this with encoding/json, which replaces invalid UTF-8.
            let text = String::from_utf8_lossy(&rest[1..rest.len() - 1]).into_owned();
            let v: serde_json::Value =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("case {i}: {e}: {text:?}"));
            Some(AccountInfo {
                storefront_id: v["storefront_id"].as_str().unwrap().to_owned(),
                dev_token: v["dev_token"].as_str().unwrap().to_owned(),
                music_token: v["music_token"].as_str().unwrap().to_owned(),
            })
        };
        assert_eq!(account(d.path()), want, "case {i}: mt={mt:?} sf={sf:?}");
    }
}
