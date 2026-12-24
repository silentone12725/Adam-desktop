//! `keycache_test.go`, `key_cache_test.go`, `priority_test.go`, `cache_disk_test.go`, `cache_setmax_test.go`,
//! `lazyinit_test.go`, `stablekey_test.go`, `segment_fetch_test.go`, `ckc_test.go`, `license_request_test.go`,
//! `aacstream_test.go` and `aacstream_license_test.go`.

use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::LicenceRefused;
use bad_apple_core::context::Context;
use bad_apple_http::{HttpClient, HttpGet, HttpResponse};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use prost::Message;

use super::cache::*;
use super::keycache::{KeyAndIv, KeyLru};
use super::license::*;
use super::priority::*;
use crate::wv::cdm_tests::{ContainerIn, server_response};
use crate::wv::identity::{LOCATIONS_OVERRIDE, Locations, TEST_SERIAL, default_identity, set_default_identity};
use crate::wv::pb;
use crate::wv::rsa_ops::pem_block;
use crate::wvkey::LicenseResponse;

/// The key cache, the hold counter and the identity are process-wide: tests that use them take turns.
static SERIAL: Mutex<()> = Mutex::new(());

pub(super) fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

// ── keycache_test.go ──

#[test]
fn the_key_lru_evicts_the_least_recently_used() {
    let c = KeyLru::new(3);
    for i in 0..3u8 {
        c.store(
            &i.to_string(),
            KeyAndIv {
                key: vec![i],
                iv: vec![],
            },
        );
    }
    assert!(c.load("0").is_some(), "0 becomes the most recently used");
    c.store(
        "3",
        KeyAndIv {
            key: vec![3],
            iv: vec![],
        },
    ); // evicts 1
    assert!(c.load("1").is_none(), "1 should have been evicted");
    for k in ["0", "2", "3"] {
        assert!(c.load(k).is_some(), "{k} should still be cached");
    }
    assert_eq!(c.len(), 3);
}

#[test]
fn the_key_lru_replaces_and_deletes() {
    let c = KeyLru::new(2);
    c.store(
        "a",
        KeyAndIv {
            key: vec![1],
            iv: vec![],
        },
    );
    c.store(
        "a",
        KeyAndIv {
            key: vec![2],
            iv: vec![],
        },
    );
    assert_eq!((c.load("a").unwrap().key[0], c.len()), (2, 1));
    c.delete("a");
    c.delete("missing");
    assert!(c.load("a").is_none() && c.is_empty());
}

#[test]
fn the_key_lru_stays_bounded_under_concurrent_use() {
    let c = Arc::new(KeyLru::new(64));
    let handles: Vec<_> = (0..8)
        .map(|g| {
            let c = c.clone();
            std::thread::spawn(move || {
                for i in 0..2000 {
                    let k = ((g * 31 + i) % 200).to_string();
                    c.store(
                        &k,
                        KeyAndIv {
                            key: vec![i as u8],
                            iv: vec![],
                        },
                    );
                    c.load(&k);
                    if i % 7 == 0 {
                        c.delete(&k);
                    }
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    assert!(c.len() <= 64, "len = {}", c.len());
}

// ── key_cache_test.go ──

#[test]
fn cache_keys_are_deterministic_and_distinct() {
    assert_eq!(cache_key_for("kid1", "uri1"), cache_key_for("kid1", "uri1"));
    let (k1, k2, k3) = (
        cache_key_for("kid1", "uri1"),
        cache_key_for("kid2", "uri1"),
        cache_key_for("kid1", "uri2"),
    );
    assert!(k1 != k2 && k1 != k3 && k2 != k3);
}

#[test]
fn invalidating_a_key_removes_it_and_is_idempotent() {
    let _g = serial();
    key_cache().clear();
    let ck = cache_key_for("kid-del", "uri-del");
    key_cache().store(
        &ck,
        KeyAndIv {
            key: vec![0xde, 0xad],
            iv: vec![],
        },
    );
    assert!(key_cache().load(&ck).is_some());
    invalidate_key("kid-del", "uri-del");
    assert!(
        key_cache().load(&ck).is_none(),
        "the key is still present after InvalidateKey"
    );
    invalidate_key("kid-del", "uri-del");
    invalidate_key("never-stored", "uri-x");
}

#[test]
fn a_stored_key_comes_back_and_a_decrypt_failure_evicts_it() {
    let _g = serial();
    key_cache().clear();
    let ck = cache_key_for("kid-pop", "uri-pop");
    key_cache().store(
        &ck,
        KeyAndIv {
            key: vec![0xaa, 0xbb, 0xcc],
            iv: vec![],
        },
    );
    assert_eq!(key_cache().load(&ck).unwrap().key, [0xaa, 0xbb, 0xcc]);
    // What the decryptor does on an error.
    invalidate_key("kid-pop", "uri-pop");
    assert!(
        key_cache().load(&ck).is_none(),
        "a stale key is still present after a simulated decrypt failure"
    );
}

#[test]
fn the_key_cache_is_safe_under_concurrency() {
    let _g = serial();
    key_cache().clear();
    let handles: Vec<_> = (0..300)
        .map(|i| {
            std::thread::spawn(move || {
                let ck = cache_key_for("kid-concurrent", "uri-concurrent");
                match i % 3 {
                    0 => key_cache().store(
                        &ck,
                        KeyAndIv {
                            key: vec![i as u8],
                            iv: vec![],
                        },
                    ),
                    1 => {
                        key_cache().load(&ck);
                    }
                    _ => invalidate_key("kid-concurrent", "uri-concurrent"),
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
}

// ── priority_test.go ──

fn read_async(ctx: Context, s: &'static str) -> std::sync::mpsc::Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = String::new();
        let _ = gate(&ctx, Cursor::new(s)).read_to_string(&mut out);
        let _ = tx.send(out);
    });
    rx
}

#[test]
fn a_hold_parks_background_downloads_but_not_priority_ones() {
    let _g = serial();
    let release = hold_background(Duration::from_secs(60));
    let bg = read_async(Context::background(), "background");
    let prio = read_async(with_seek_priority(&Context::background()), "priority");
    assert_eq!(
        prio.recv_timeout(Duration::from_secs(1))
            .expect("the priority download was parked"),
        "priority"
    );
    assert!(
        bg.recv_timeout(Duration::from_millis(100)).is_err(),
        "a background download ran during a hold"
    );
    release.release();
    assert_eq!(
        bg.recv_timeout(Duration::from_secs(1))
            .expect("not resumed after release"),
        "background"
    );
}

#[test]
fn holds_are_bounded_and_nest() {
    let _g = serial();
    let a = hold_background(Duration::from_secs(60));
    let b = hold_background(Duration::from_millis(80)); // expires on its own
    let bg = read_async(Context::background(), "x");
    std::thread::sleep(Duration::from_millis(150)); // b has expired, a still holds
    assert!(bg.try_recv().is_err(), "resumed while an outer hold was still active");
    a.release();
    a.release(); // idempotent: must not release b's slot or underflow
    b.release();
    assert!(
        bg.recv_timeout(Duration::from_secs(1)).is_ok(),
        "not resumed after all holds released"
    );
    assert_eq!(background_holds(), 0);
}

#[test]
fn waiting_honours_cancellation() {
    let _g = serial();
    let release = hold_background(Duration::from_secs(60));
    let (ctx, cancel) = Context::background().with_cancel();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(wait_background(&ctx));
    });
    cancel.cancel();
    assert!(
        rx.recv_timeout(Duration::from_secs(1))
            .expect("wait_background ignored cancellation")
            .is_err()
    );
    release.release();
}

// ── cache_disk_test.go ──

fn disk_cache(max: i64) -> (SegmentCache, tempfile::TempDir) {
    let c = SegmentCache::new(max);
    let d = tempfile::tempdir().unwrap();
    c.set_dir(d.path().to_path_buf());
    (c, d)
}

#[test]
fn the_segment_cache_round_trips_and_counts() {
    let (c, _d) = disk_cache(1 << 20);
    assert!(c.get("https://cdn/a").is_none(), "an empty cache has nothing");
    c.put("https://cdn/a", b"segment-a");
    assert_eq!(c.get("https://cdn/a").unwrap(), b"segment-a");
    assert_eq!((c.hits(), c.misses()), (1, 1));
    c.put("https://cdn/empty", b"");
    assert!(c.get("https://cdn/empty").is_none(), "an empty segment is never stored");
    c.put("https://cdn/a", b"replaced!!");
    assert_eq!(c.get("https://cdn/a").unwrap(), b"replaced!!");
    assert_eq!(
        c.total_bytes(),
        "replaced!!".len() as i64,
        "an update replaces the bytes and the accounting"
    );
}

#[test]
fn a_zero_size_cache_stores_and_indexes_nothing() {
    let (c, _d) = disk_cache(0);
    c.put("u", b"x");
    assert!(c.get("u").is_none());
    c.warm_from_disk();
    assert_eq!(c.entry_count(), 0);
}

#[test]
fn corruption_is_a_miss_and_the_file_is_deleted() {
    let (c, _d) = disk_cache(1 << 20);
    c.put("u", b"original bytes");
    let path = c.cache_path(&cache_key("u"));
    let mut raw = std::fs::read(&path).unwrap();
    *raw.last_mut().unwrap() ^= 0xFF;
    std::fs::write(&path, raw).unwrap();
    assert!(c.get("u").is_none(), "a flipped byte must be a miss");
    assert!(!path.exists(), "the corrupt file must be deleted");
    assert_eq!((c.total_bytes(), c.entry_count()), (0, 0), "the index forgets it");

    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"short").unwrap();
    assert!(c.get("u").is_none(), "a file shorter than the hash prefix is a miss");
    assert!(!path.exists(), "the truncated file must be deleted");
}

#[test]
fn the_least_recently_used_entry_is_evicted() {
    let (c, _d) = disk_cache(250);
    let blob = vec![b'x'; 100];
    c.put("old", &blob);
    c.put("mid", &blob);
    assert!(c.get("old").is_some(), "touch it: mid is now the least recently used");
    c.put("new", &blob); // 300 bytes > 250: one entry must go
    assert!(c.get("mid").is_none(), "the least recently used entry must be evicted");
    assert!(c.get("old").is_some() && c.get("new").is_some());
    assert_eq!(c.total_bytes(), 200);
    assert!(
        !c.cache_path(&cache_key("mid")).exists(),
        "the evicted entry's file must be deleted"
    );
}

#[test]
fn a_restart_reindexes_the_files_and_removes_old_temp_files() {
    let d = tempfile::tempdir().unwrap();
    let first = SegmentCache::new(1 << 20);
    first.set_dir(d.path().to_path_buf());
    first.put("a", b"aaaa");
    first.put("b", b"bbbbbb");
    let stale = d.path().join("ab").join("leftover.tmp");
    std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
    std::fs::write(&stale, b"junk").unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(2 * 3600);
    std::fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let fresh = d.path().join("ab").join("inprogress.tmp");
    std::fs::write(&fresh, b"junk").unwrap();

    let second = SegmentCache::new(1 << 20);
    second.set_dir(d.path().to_path_buf());
    second.warm_from_disk();
    assert_eq!(
        (second.total_bytes(), second.entry_count()),
        (10, 2),
        "a restart re-indexes what is on disk"
    );
    assert!(!stale.exists(), "a temp file older than an hour is a crash leftover");
    assert!(fresh.exists(), "a recent temp file may belong to a write in progress");
    assert_eq!(second.get("b").unwrap(), b"bbbbbb");
    second.warm_from_disk(); // running again must not double count
    assert_eq!((second.total_bytes(), second.entry_count()), (10, 2));
}

#[test]
fn the_global_caches_work_and_clearing_one_leaves_the_other() {
    let _g = serial();
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    segment_cache().set_dir(a.path().to_path_buf());
    mv_segment_cache().set_dir(b.path().to_path_buf());
    let dec = tempfile::tempdir().unwrap();
    super::mvdec::set_mv_dec_dir(dec.path().join("mv-dec")); // never the real cache folder
    let old = mv_cache_max_bytes();
    set_mv_cache_max_bytes(1 << 20);
    put_cached_segment("https://cdn/global-a", b"audio");
    put_cached_mv_segment("https://cdn/global-v", b"video-bytes");
    assert_eq!(get_cached_segment("https://cdn/global-a").unwrap(), b"audio");
    assert_eq!(get_cached_mv_segment("https://cdn/global-v").unwrap(), b"video-bytes");
    assert!(mv_cache_total_bytes() >= "video-bytes".len() as i64);
    warm_cache();
    std::thread::sleep(Duration::from_millis(50)); // indexed in the background

    clear_segment_cache().unwrap();
    assert!(
        get_cached_segment("https://cdn/global-a").is_none(),
        "ClearSegmentCache drops audio segments"
    );
    assert!(
        get_cached_mv_segment("https://cdn/global-v").is_some(),
        "and leaves the MV cache alone"
    );
    clear_mv_cache().unwrap();
    assert!(get_cached_mv_segment("https://cdn/global-v").is_none());
    assert_eq!(mv_cache_total_bytes(), 0);
    set_mv_cache_max_bytes(old);
}

#[test]
fn a_negative_mv_cache_size_disables_it() {
    let _g = serial();
    let old = mv_cache_max_bytes();
    set_mv_cache_max_bytes(-5);
    assert!(
        mv_cache_max_bytes() == 0 && !mv_cache_enabled(),
        "a negative max must disable the MV cache"
    );
    set_mv_cache_max_bytes(1 << 20);
    assert!(mv_cache_enabled());
    set_mv_cache_max_bytes(old);
}

/// Importing the package must not create directories or read the user's files: a cache has no directory until it is used.
#[test]
fn nothing_touches_the_filesystem_until_a_cache_is_used() {
    let c = SegmentCache::new(CACHE_MAX_BYTES);
    assert!(!c.has_dir());
    assert_eq!(c.entry_count(), 0);
}

// ── stablekey_test.go, segment_fetch_test.go ──

#[test]
fn the_stable_cache_key_drops_rotating_queries_and_keeps_ranges() {
    for (name, input, want) in [
        ("plain", "https://cdn/f.m4a", "https://cdn/f.m4a"),
        (
            "drops rotating query",
            "https://cdn/f.m4a?accessKey=NEW123",
            "https://cdn/f.m4a",
        ),
        (
            "keeps byte-range fragment",
            "https://cdn/f.m4a#bytes=0-1000",
            "https://cdn/f.m4a#bytes=0-1000",
        ),
        (
            "drops query, keeps range",
            "https://cdn/f.m4a?accessKey=X#bytes=100-200",
            "https://cdn/f.m4a#bytes=100-200",
        ),
        (
            "different range",
            "https://cdn/f.m4a?k=Y#bytes=200-300",
            "https://cdn/f.m4a#bytes=200-300",
        ),
        ("no query no range", "https://cdn/g.m4a", "https://cdn/g.m4a"),
    ] {
        assert_eq!(stable_cache_key(input), want, "{name}");
    }
    assert_eq!(
        stable_cache_key("https://cdn/track.m4a?accessKey=session1#bytes=0-500"),
        stable_cache_key("https://cdn/track.m4a?accessKey=session2#bytes=0-500")
    );
    assert_ne!(
        stable_cache_key("https://cdn/t.m4a#bytes=0-1"),
        stable_cache_key("https://cdn/t.m4a#bytes=2-3")
    );
    let (a, b, c) = (
        stable_cache_key("https://cdn/v.mp4?accessKey=1#bytes=0-99"),
        stable_cache_key("https://cdn/v.mp4?accessKey=2#bytes=100-199"),
        stable_cache_key("https://cdn/v.mp4?accessKey=3#bytes=0-99"),
    );
    assert!(a != b && a == c);
}

/// A CDN that ignores Range returns the whole file with 200; that must not be accepted (and cached) as the segment.
#[test]
fn a_200_for_a_range_request_is_refused() {
    let e = segment_status_err(200, "bytes=0-99").unwrap_err();
    assert!(e.to_string().contains("ignored Range"), "{e}");
    assert!(segment_status_err(206, "bytes=0-99").is_ok() && segment_status_err(200, "").is_ok());
    assert_eq!(segment_status_err(404, "").unwrap_err().to_string(), "HTTP 404");
    assert_eq!(segment_status_err(206, "").unwrap_err().to_string(), "HTTP 206");
}

#[test]
fn a_segment_over_the_cap_is_an_error_not_a_truncation() {
    let mut big = std::io::repeat(0).take(MAX_SEGMENT_BYTES as u64 + 1);
    assert!(read_segment_body(&mut big).unwrap_err().to_string().contains("50 MB"));
    let mut ok = Cursor::new(vec![7u8; 1000]);
    assert_eq!(read_segment_body(&mut ok).unwrap().len(), 1000);
}

#[test]
fn the_retry_helpers_stop_when_they_should() {
    let (ctx, cancel) = Context::background().with_cancel();
    cancel.cancel();
    assert!(
        !retry_backoff(&ctx, 0),
        "retryBackoff must stop at once when the context is done"
    );
    assert!(
        !mv_retry(&Context::background(), 2, 3),
        "the last attempt is never retried"
    );
    assert!(!mv_retry(&ctx, 0, 3), "a cancelled context is never retried");
}

// ── aacstream_test.go ──

#[test]
fn the_pssh_keeps_padded_and_unpadded_key_ids() {
    let kid = b"0123456789abcdef";
    for (name, text) in [
        ("padded", STANDARD.encode(kid)),
        ("unpadded", STANDARD_NO_PAD.encode(kid)),
    ] {
        let pssh = get_pssh("", &text).unwrap();
        let raw = STANDARD.decode(pssh).unwrap();
        assert!(raw.len() >= 32, "{name}");
        let header = pb::WidevineCencHeader::decode(&raw[32..]).unwrap();
        assert_eq!(header.key_id, vec![kid.to_vec()], "{name}");
        assert_eq!(
            header.algorithm,
            Some(pb::widevine_cenc_header::Algorithm::Aesctr as i32)
        );
    }
}

#[test]
fn a_key_id_of_the_wrong_length_is_refused_and_the_placeholder_becomes_zeros() {
    assert!(get_pssh("", &STANDARD.encode(b"short")).is_err());
    assert!(get_pssh("", "%%%").is_err());
    for placeholder in ["", "AAAAAAAAAAAAAAAAAAAAAA"] {
        let raw = STANDARD.decode(get_pssh("", placeholder).unwrap()).unwrap();
        assert_eq!(
            pb::WidevineCencHeader::decode(&raw[32..]).unwrap().key_id,
            vec![vec![0u8; 16]]
        );
    }
    // A longer value is cut to its first 16 bytes.
    let raw = STANDARD
        .decode(get_pssh("", &STANDARD.encode([9u8; 56])).unwrap())
        .unwrap();
    assert_eq!(
        pb::WidevineCencHeader::decode(&raw[32..]).unwrap().key_id,
        vec![vec![9u8; 16]]
    );
}

#[test]
fn a_refused_licence_is_marked_and_keeps_its_message() {
    let resp = LicenseResponse {
        status: 200,
        body: br#"{"errorCode":-42604,"status":-1021}"#.to_vec(),
    };
    let e = after_request(&resp).unwrap_err();
    assert!(bad_apple_core::is::<LicenceRefused>(&e), "{e}");
    assert_eq!(e.to_string(), "error in license response, code: -42604, status: -1021");
}

// ── ckc_test.go ──

#[test]
fn an_error_code_is_refused_and_a_valid_answer_is_accepted() {
    let body = |code: i64| {
        format!(
            r#"{{"errorCode":{code},"license":"{}","renew-after":0,"status":0}}"#,
            STANDARD.encode([0u8; 64])
        )
    };
    assert!(
        after_request(&LicenseResponse {
            status: 200,
            body: body(42).into_bytes()
        })
        .is_err()
    );
    let (license, iv) = after_request(&LicenseResponse {
        status: 200,
        body: body(0).into_bytes(),
    })
    .unwrap();
    assert_eq!((license.len(), iv.len()), (64, 16));
    assert!(
        after_request(&LicenseResponse {
            status: 200,
            body: b"not json".to_vec()
        })
        .is_err()
    );
    assert!(
        after_request(&LicenseResponse {
            status: 200,
            body: br#"{"license":"%%%"}"#.to_vec()
        })
        .is_err()
    );
    // Keys match case-insensitively, as encoding/json does.
    let (l, _) = after_request(&LicenseResponse {
        status: 200,
        body: br#"{"LICENSE":"AAAA"}"#.to_vec(),
    })
    .unwrap();
    assert_eq!(l, [0, 0, 0]);
}

// ── license_request_test.go ──

struct Capture {
    body: Mutex<Vec<u8>>,
    headers: Mutex<Vec<(String, String)>>,
}

impl HttpGet for Capture {
    fn get(&self, _: &Context, _: &str, _: &[(&str, &str)]) -> Result<HttpResponse> {
        Err(anyhow!("unused"))
    }
}

impl HttpClient for Capture {
    fn post(&self, _: &Context, _: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<HttpResponse> {
        *self.body.lock().unwrap() = body.to_vec();
        *self.headers.lock().unwrap() = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Ok(HttpResponse {
            status: 200,
            body: Box::new(Cursor::new(Vec::new())),
        })
    }
}

#[test]
fn the_licence_request_carries_the_track_parameters() {
    let cap = Capture {
        body: Mutex::new(Vec::new()),
        headers: Mutex::new(Vec::new()),
    };
    let ctx = with_license_params(
        &Context::background(),
        LicenseParams {
            pssh: "KID".into(),
            adam_id: "1440833098".into(),
            uri_prefix: "skd://itunes".into(),
        },
    );
    before_request(&cap, &[("authorization", "Bearer t")], &ctx, "https://x", b"challenge").unwrap();
    let got: serde_json::Value = serde_json::from_slice(&cap.body.lock().unwrap()).unwrap();
    assert_eq!(got["uri"], "skd://itunes,KID");
    assert_eq!(
        (got["adamId"].as_str(), got["key-system"].as_str()),
        (Some("1440833098"), Some("com.widevine.alpha"))
    );
    assert_eq!(got["challenge"], STANDARD.encode(b"challenge"));
    assert_eq!(
        (got["isLibrary"].as_bool(), got["user-initiated"].as_bool()),
        (Some(false), Some(true))
    );
    assert!(
        cap.headers
            .lock()
            .unwrap()
            .iter()
            .any(|(k, v)| k == "authorization" && v == "Bearer t")
    );
}

#[test]
fn the_request_body_is_go_json() {
    let p = LicenseParams {
        pssh: "a<b>&c".into(),
        adam_id: "1".into(),
        uri_prefix: "u".into(),
    };
    let body = String::from_utf8(license_request_body(b"x", &p)).unwrap();
    assert_eq!(
        body,
        r#"{"adamId":"1","challenge":"eA==","isLibrary":false,"key-system":"com.widevine.alpha","uri":"u,a\u003cb\u003e\u0026c","user-initiated":true}"#
    );
}

#[test]
fn a_request_without_parameters_is_an_error() {
    let cap = Capture {
        body: Mutex::new(Vec::new()),
        headers: Mutex::new(Vec::new()),
    };
    assert!(before_request(&cap, &[], &Context::background(), "http://127.0.0.1:1", b"").is_err());
}

// ── aacstream_license_test.go ──

const CONTENT_KEY: &[u8] = b"0123456789ABCDEF";

/// Stands in for play.itunes.apple.com: answers the licence endpoint with a real Widevine licence for `CONTENT_KEY` (or an
/// error body), counts the requests, and is wired in through `set_license_client`.
struct LicenseServer {
    hits: AtomicI32,
    mode: Mutex<&'static str>,
    delay: Mutex<Duration>,
    id_dir: tempfile::TempDir,
}

impl HttpGet for LicenseServer {
    fn get(&self, _: &Context, _: &str, _: &[(&str, &str)]) -> Result<HttpResponse> {
        Ok(HttpResponse {
            status: 200,
            body: Box::new(Cursor::new(b"warmed".to_vec())),
        })
    }
}

impl HttpClient for LicenseServer {
    fn post(&self, _: &Context, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<HttpResponse> {
        assert_eq!(url, LICENSE_URL);
        self.hits.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(*self.delay.lock().unwrap());
        let h = |k: &str| headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| *v);
        assert_eq!(h("authorization"), Some("Bearer dev-token"));
        assert_eq!(h("x-apple-music-user-token"), Some("user-token"));
        let req: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(
            (req["key-system"].as_str(), req["adamId"].as_str()),
            (Some("com.widevine.alpha"), Some("adam-1"))
        );
        assert!(!req["uri"].as_str().unwrap().is_empty());
        let out = match *self.mode.lock().unwrap() {
            "refuse" => br#"{"errorCode":-1021,"status":7}"#.to_vec(),
            "junk" => b"not json".to_vec(),
            _ => {
                let challenge = STANDARD.decode(req["challenge"].as_str().unwrap()).unwrap();
                let pem = std::fs::read_to_string(self.id_dir.path().join("device_private_key"))
                    .expect("the generated identity was persisted");
                let key = {
                    use rsa::pkcs1::DecodeRsaPrivateKey;
                    rsa::PrivateKey::from_pkcs1_der(&pem_block(&pem).unwrap()).unwrap()
                };
                let licence = server_response(
                    &key,
                    &challenge,
                    &[ContainerIn {
                        id: "kid",
                        key_type: crate::wv::KEY_TYPE_CONTENT,
                        key: CONTENT_KEY.to_vec(),
                    }],
                    true,
                    |_| {},
                );
                format!(r#"{{"license":"{}"}}"#, STANDARD.encode(licence)).into_bytes()
            }
        };
        Ok(HttpResponse {
            status: 200,
            body: Box::new(Cursor::new(out)),
        })
    }
}

/// One fake server, with a generated device identity persisted in its own directory, for the length of a test.
struct Env {
    server: Arc<LicenseServer>,
    prev_identity: crate::wv::identity::Identity,
    _guard: MutexGuard<'static, ()>,
    _guard2: MutexGuard<'static, ()>,
}

impl Env {
    fn new() -> Env {
        let g1 = serial();
        let g2 = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let server = Arc::new(LicenseServer {
            hits: AtomicI32::new(0),
            mode: Mutex::new("ok"),
            delay: Mutex::new(Duration::ZERO),
            id_dir: tempfile::tempdir().unwrap(),
        });
        *LOCATIONS_OVERRIDE.lock().unwrap() = Some(Locations {
            adamplay_dir: Some(server.id_dir.path().to_path_buf()),
            config_dir: server.id_dir.path().join("cfg"),
            generate: true,
        });
        set_license_client(server.clone());
        Env {
            server,
            prev_identity: default_identity(),
            _guard: g1,
            _guard2: g2,
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        *LOCATIONS_OVERRIDE.lock().unwrap() = None;
        set_default_identity(self.prev_identity.clone());
        key_cache().clear();
    }
}

fn kid(seed: u8) -> String {
    STANDARD.encode([seed; 16])
}

fn req<'a>(kid: &'a str, uri: &'a str) -> KeyRequest<'a> {
    KeyRequest {
        adam_id: "adam-1",
        kid_base64: kid,
        uri_prefix: uri,
        token: "dev-token",
        media_user_token: "user-token",
    }
}

#[test]
fn a_key_is_fetched_cached_refreshed_and_refetched_after_invalidation() {
    let env = Env::new();
    let (k, ctx) = (kid(0x11), Context::background());
    let got = acquire_key(&ctx, &req(&k, "skd://a"), false).unwrap();
    assert_eq!((got.key.as_slice(), got.iv.len()), (CONTENT_KEY, 16));
    let again = acquire_key(&ctx, &req(&k, "skd://a"), false).unwrap();
    assert_eq!(
        (again.key, env.server.hits.load(Ordering::SeqCst)),
        (got.key.clone(), 1),
        "a second open comes from the cache"
    );
    acquire_key(&ctx, &req(&k, "skd://a"), true).unwrap();
    assert_eq!(
        env.server.hits.load(Ordering::SeqCst),
        2,
        "forceRefresh bypasses the cache"
    );
    invalidate_key(&k, "skd://a");
    acquire_key(&ctx, &req(&k, "skd://a"), false).unwrap();
    assert_eq!(
        env.server.hits.load(Ordering::SeqCst),
        3,
        "an invalidated key is fetched again"
    );
}

#[test]
fn failures_are_not_cached() {
    let env = Env::new();
    let (k, ctx) = (kid(0x22), Context::background());
    *env.server.mode.lock().unwrap() = "refuse";
    let e = acquire_key(&ctx, &req(&k, "skd://b"), false).unwrap_err();
    assert!(
        bad_apple_core::is::<LicenceRefused>(&e),
        "a refused licence must be LicenceRefused, got {e}"
    );
    *env.server.mode.lock().unwrap() = "junk";
    assert!(
        acquire_key(&ctx, &req(&k, "skd://b"), false).is_err(),
        "an unparsable answer is an error"
    );
    *env.server.mode.lock().unwrap() = "ok";
    assert!(
        !acquire_key(&ctx, &req(&k, "skd://b"), false).unwrap().key.is_empty(),
        "a failure is not remembered"
    );
    assert!(
        acquire_key(&ctx, &req("%%%", "skd://b"), true).is_err(),
        "an undecodable key id is an error"
    );
}

#[test]
fn simultaneous_opens_of_one_track_ask_apple_once() {
    let env = Env::new();
    *env.server.delay.lock().unwrap() = Duration::from_millis(150);
    let k = kid(0x33);
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let k = k.clone();
            std::thread::spawn(move || acquire_key(&Context::background(), &req(&k, "skd://c"), false).unwrap())
        })
        .collect();
    for h in handles {
        assert_eq!(h.join().unwrap().key, CONTENT_KEY);
    }
    assert_eq!(
        env.server.hits.load(Ordering::SeqCst),
        1,
        "four simultaneous opens must ask Apple once"
    );
}

#[test]
fn a_waiter_stops_when_its_own_context_ends() {
    let env = Env::new();
    *env.server.delay.lock().unwrap() = Duration::from_millis(150);
    let k = kid(0x44);
    let k2 = k.clone();
    let leader = std::thread::spawn(move || acquire_key(&Context::background(), &req(&k2, "skd://d"), false));
    std::thread::sleep(Duration::from_millis(40)); // let the leader register its flight
    let (ctx, _c) = Context::background().with_timeout(Duration::from_millis(20));
    let t0 = Instant::now();
    let e = acquire_key(&ctx, &req(&k, "skd://d"), false).unwrap_err();
    assert!(
        bad_apple_core::is::<bad_apple_core::context::CtxError>(&e),
        "a waiter gives up with its own context error, got {e}"
    );
    assert!(t0.elapsed() < Duration::from_millis(120));
    assert!(leader.join().unwrap().is_ok(), "the leader is unaffected");
}

#[test]
fn warming_the_pool_never_fails() {
    let _env = Env::new();
    warm_license_pool(&Context::background());
    struct Offline;
    impl HttpGet for Offline {
        fn get(&self, _: &Context, _: &str, _: &[(&str, &str)]) -> Result<HttpResponse> {
            Err(anyhow!("offline"))
        }
    }
    impl HttpClient for Offline {
        fn post(&self, _: &Context, _: &str, _: &[(&str, &str)], _: &[u8]) -> Result<HttpResponse> {
            Err(anyhow!("offline"))
        }
    }
    set_license_client(Arc::new(Offline));
    warm_license_pool(&Context::background()); // an unreachable server is ignored
}

#[test]
fn a_panic_during_a_request_is_an_error_not_an_empty_key() {
    let _env = Env::new();
    struct Panics;
    impl HttpGet for Panics {
        fn get(&self, _: &Context, _: &str, _: &[(&str, &str)]) -> Result<HttpResponse> {
            unreachable!()
        }
    }
    impl HttpClient for Panics {
        fn post(&self, _: &Context, _: &str, _: &[(&str, &str)], _: &[u8]) -> Result<HttpResponse> {
            panic!("boom")
        }
    }
    set_license_client(Arc::new(Panics));
    let e = acquire_key(&Context::background(), &req(&kid(0x55), "skd://p"), false).unwrap_err();
    assert!(e.to_string().contains("acquireKey: panic: boom"), "{e}");
}

#[test]
fn a_licence_answer_of_the_wrong_shape_is_refused_and_says_so() {
    use super::license::{after_request, license_request_body, parse_playback_license};
    use crate::wvkey::LicenseResponse;
    assert!(parse_playback_license(b"null").unwrap().license.is_empty());
    for (body, says) in [
        (&b"[1]"[..], "array into Go value"),
        (b"true", "bool into Go value"),
        (
            br#"{"license":7}"#,
            "number into Go struct field PlaybackLicense.license",
        ),
        (br#"{"license":{}}"#, "object into"),
        (
            br#"{"errorCode":"x"}"#,
            "string into Go struct field PlaybackLicense.errorCode",
        ),
        (br#"{"status":1.5}"#, "of type int"),
        (b"{", "EOF"),
    ] {
        let e = parse_playback_license(body).unwrap_err().to_string();
        assert!(e.contains(says), "{e}");
    }
    let answer = |body: String| {
        after_request(&LicenseResponse {
            status: 200,
            body: body.into_bytes(),
        })
    };
    let long = format!(r#"{{"status":-1,"note":"{}"}}"#, "é".repeat(400));
    assert!(answer(long).unwrap_err().to_string().contains("status: -1"));
    assert!(
        answer(r#"{"license":"!!"}"#.into())
            .unwrap_err()
            .to_string()
            .contains("decode license")
    );
    assert!(
        answer("nope".into())
            .unwrap_err()
            .to_string()
            .contains("parse response JSON")
    );
    // Go's escaping of the characters that could end a script block.
    let p = super::license::LicenseParams {
        pssh: "<a&b>\u{2028}\u{2029}".into(),
        adam_id: "1".into(),
        uri_prefix: "data:".into(),
    };
    let text = String::from_utf8(license_request_body(b"c", &p)).unwrap();
    assert!(text.contains("\\u003ca\\u0026b\\u003e\\u2028\\u2029"), "{text}");
}

#[test]
fn old_video_cache_files_expire_and_recent_ones_stay() {
    let _g = serial();
    let dir = tempfile::tempdir().unwrap();
    mv_segment_cache().set_dir(dir.path().to_path_buf());
    let (old, new) = (dir.path().join("aa/old"), dir.path().join("aa/new"));
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::write(&old, b"1").unwrap();
    std::fs::write(&new, b"2").unwrap();
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86_400);
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(past)
        .unwrap();
    expire_mv_cache(0);
    assert!(old.exists());
    expire_mv_cache(1);
    assert!(!old.exists() && new.exists());
}
