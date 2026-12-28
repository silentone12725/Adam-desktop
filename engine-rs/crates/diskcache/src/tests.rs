//! Ports of the Go diskcache tests (coverage, finish, inflight, safe, diskcache, streaming and
//! streaming_close). The two decision tests (`aac_ttfb`, `improvements`) are still open in PARITY.md.

use super::*;
use std::time::Instant;

fn new_cache() -> (tempfile::TempDir, Cache) {
    let d = tempfile::tempdir().unwrap();
    let c = Cache::new(d.path()).unwrap();
    (d, c)
}

fn put(c: &Cache, id: &str, q: &str, data: &[u8]) {
    let mut pw = c.begin_put(id, q).unwrap().expect("key free");
    pw.write_all(data).unwrap();
    pw.commit().unwrap();
}

fn exists(c: &Cache, id: &str, q: &str) -> bool {
    c.dir().join(Cache::filename(id, q)).exists()
}

/// Commit starts an eviction pass in the background, and a pass already running absorbs a second
/// `evict` call, so the effect of an explicit `evict` can land a moment later.
fn eventually(msg: &str, mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("{msg}");
}

fn set_age(c: &Cache, id: &str, q: &str, by: Duration) {
    let f = OpenOptions::new()
        .write(true)
        .open(c.dir().join(Cache::filename(id, q)))
        .unwrap();
    f.set_modified(SystemTime::now() - by).unwrap();
}

fn read_all(mut r: impl Read) -> (Vec<u8>, io::Result<()>) {
    let mut v = Vec::new();
    let res = r.read_to_end(&mut v).map(|_| ());
    (v, res)
}

fn tmp_exists(c: &Cache, id: &str, q: &str) -> bool {
    c.dir().join(format!("{}.tmp", Cache::filename(id, q))).exists()
}

// ── coverage_test.go ──────────────────────────────────────────────────────────────────────────

#[test]
fn set_config_and_limits() {
    let (_d, c) = new_cache();
    assert_eq!(c.limits(), (0, 0));
    c.set_config(2, 7);
    assert_eq!(c.limits(), (2 * 1024 * 1024, 7));
}

#[test]
fn stats_remove_and_clear() {
    let (_d, c) = new_cache();
    put(&c, "a", "q", &[0; 100]);
    put(&c, "b", "q", &[0; 50]);
    let pw = c.begin_put("c", "q").unwrap().unwrap(); // an unfinished write is a .tmp and must not be counted
    assert_eq!(c.stats(), (150, 2));
    c.remove("a", "q");
    c.remove("missing", "q"); // no-op
    assert_eq!(c.stats(), (50, 1));
    c.clear().unwrap();
    assert_eq!(c.stats(), (0, 0));
    assert!(pw.tmp_path().exists(), "clear must leave in-flight temp files alone");
    pw.discard();
}

#[test]
fn clear_on_a_missing_dir_errors() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("gone");
    let c = Cache::new(&dir).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert!(
        c.clear().is_err(),
        "clear of a vanished directory must report the error"
    );
}

#[test]
fn discard_removes_the_temp_and_frees_the_key() {
    let (_d, c) = new_cache();
    let pw = c.begin_put("a", "q").unwrap().unwrap();
    assert!(
        c.begin_put("a", "q").unwrap().is_none(),
        "a second put for the same key must be refused"
    );
    let name = pw.tmp_path().to_path_buf();
    pw.discard();
    assert!(!name.exists(), "temp file survived discard");
    let next = c
        .begin_put("a", "q")
        .unwrap()
        .expect("the key must be free after discard");
    next.discard();
}

#[test]
fn dropping_a_put_writer_frees_the_key() {
    let (_d, c) = new_cache();
    drop(c.begin_put("a", "q").unwrap().unwrap());
    assert!(!tmp_exists(&c, "a", "q"));
    assert!(c.begin_put("a", "q").unwrap().is_some());
}

#[test]
fn a_committed_entry_survives_later_cleanup() {
    // Go: Discard after Commit must not delete the committed entry. The consuming API makes the call
    // impossible; what remains to check is that commit leaves the entry in place and the key free.
    let (_d, c) = new_cache();
    put(&c, "a", "q", b"data");
    assert!(c.path("a", "q").is_some());
    assert!(c.begin_put("a", "q").unwrap().is_some());
}

#[test]
fn evict_expired_honours_the_ttl() {
    let (_d, c) = new_cache();
    put(&c, "old", "q", b"x");
    put(&c, "new", "q", b"x");
    set_age(&c, "old", "q", DAY * 10);
    c.evict_expired(); // ttl 0 = never expire
    assert!(exists(&c, "old", "q"), "no TTL configured: nothing may be expired");
    c.set_config(0, 3);
    c.evict_expired();
    assert!(!exists(&c, "old", "q"), "an entry past the TTL must be removed");
    assert!(exists(&c, "new", "q"), "a fresh entry must survive");
}

#[test]
fn expired_entry_is_a_miss_for_get_and_path() {
    let (_d, c) = new_cache();
    c.set_config(0, 1);
    put(&c, "a", "q", b"x");
    set_age(&c, "a", "q", DAY * 2);
    assert!(c.get("a", "q").is_none(), "get must treat an expired entry as a miss");
    put(&c, "b", "q", b"x");
    set_age(&c, "b", "q", DAY * 2);
    assert!(c.path("b", "q").is_none(), "path must treat an expired entry as a miss");
}

#[test]
fn evict_removes_oldest_first_until_under_the_limit() {
    let (_d, c) = new_cache();
    let mb = vec![0u8; 1024 * 1024];
    put(&c, "oldest", "q", &mb);
    put(&c, "middle", "q", &mb);
    put(&c, "newest", "q", &mb);
    set_age(&c, "oldest", "q", Duration::from_secs(3 * 3600));
    set_age(&c, "middle", "q", Duration::from_secs(2 * 3600));
    set_age(&c, "newest", "q", Duration::from_secs(3600));
    c.set_config(2, 0);
    c.evict();
    eventually("the oldest entry must go first", || !exists(&c, "oldest", "q"));
    assert!(
        exists(&c, "middle", "q"),
        "the middle entry must stay once under the limit"
    );
    assert!(exists(&c, "newest", "q"), "the newest entry must stay");
}

#[test]
fn evict_without_a_limit_is_a_no_op() {
    let (_d, c) = new_cache();
    put(&c, "a", "q", &[0; 1024]);
    c.evict();
    std::thread::sleep(Duration::from_millis(20)); // let the pass commit started finish
    assert_eq!(c.stats().1, 1, "no limit set: nothing may be evicted");
}

#[test]
fn get_during_concurrent_eviction_never_returns_half_a_file() {
    let (_d, c) = new_cache();
    c.set_config(1, 0);
    let payload: Vec<u8> = (0..600 * 1024).map(|i| i as u8).collect();
    let stop = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let (c, stop, len) = (c.clone(), stop.clone(), payload.len());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    for id in ["a", "b", "c"] {
                        let Some(f) = c.get(id, "q") else { continue };
                        let (b, res) = read_all(f);
                        assert!(
                            res.is_err() || b.is_empty() || b.len() == len,
                            "read {} bytes of a {len} byte entry",
                            b.len()
                        );
                    }
                }
            })
        })
        .collect();
    for i in 0..30 {
        let id = ["a", "b", "c"][i % 3];
        let Ok(Some(mut pw)) = c.begin_put(id, "q") else {
            continue;
        };
        let _ = pw.write_all(&payload);
        let _ = pw.commit();
        c.evict();
    }
    stop.store(true, Ordering::SeqCst);
    readers.into_iter().for_each(|h| h.join().unwrap());
}

#[test]
fn streaming_written_and_reader_size_and_seek() {
    let (_d, c) = new_cache();
    let sw = c.begin_streaming_put("a", "q").unwrap().unwrap();
    let mut r = sw.new_reader();
    assert_eq!((sw.written(), r.size()), (0, -1));
    sw.write(b"hello world").unwrap();
    assert_eq!(sw.written(), 11);
    assert_eq!(r.seek(SeekFrom::Start(6)).unwrap(), 6);
    assert_eq!(r.seek(SeekFrom::Current(2)).unwrap(), 8);
    assert!(
        r.seek(SeekFrom::End(0)).is_err(),
        "SeekEnd must be refused while the length is unknown"
    );
    assert!(
        r.seek(SeekFrom::Current(-100)).is_err(),
        "a negative offset must be refused"
    );
    sw.commit().unwrap();
    assert_eq!(r.size(), 11);
}

#[test]
fn commit_rename_failure_cleans_up() {
    let d = tempfile::tempdir().unwrap();
    assert!(commit_rename(&d.path().join("missing.tmp"), &d.path().join("final")).is_err());
    let tmp = d.path().join("x.tmp");
    fs::write(&tmp, b"a").unwrap();
    let fin = d.path().join("final");
    commit_rename(&tmp, &fin).unwrap();
    assert!(fin.exists());
}

#[cfg(windows)]
#[test]
fn commit_rename_keeps_entry_that_is_open_without_sharing() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = tempfile::tempdir().unwrap();
    let fin = d.path().join("final");
    fs::write(&fin, b"old").unwrap();
    // Held with no sharing at all, so replacing it must fail and the fallback must run.
    let _held = OpenOptions::new().read(true).share_mode(0).open(&fin).unwrap();
    let tmp = d.path().join("x.tmp");
    fs::write(&tmp, b"new").unwrap();
    commit_rename(&tmp, &fin).unwrap();
    assert!(!tmp.exists(), "the temp file must be dropped");
    drop(_held);
    assert_eq!(fs::read(&fin).unwrap(), b"old", "the entry already in place is kept");
}

#[cfg(unix)]
#[test]
fn commit_rename_does_not_swallow_other_failures() {
    let d = tempfile::tempdir().unwrap();
    let tmp = d.path().join("x.tmp");
    fs::write(&tmp, b"a").unwrap();
    // A directory in the way is a real failure on every platform: nothing is dropped.
    let fin = d.path().join("final");
    fs::create_dir(&fin).unwrap();
    fs::write(fin.join("f"), b"x").unwrap();
    assert!(commit_rename(&tmp, &fin).is_err());
    assert!(tmp.exists());
}

// ── finish_test.go ────────────────────────────────────────────────────────────────────────────

#[test]
fn streaming_finish_is_single_shot() {
    let (_d, c) = new_cache();
    let first = c.begin_streaming_put("a", "alac").unwrap().unwrap();
    first.discard();

    // A newer writer now owns the key and its temp file.
    let second = c.begin_streaming_put("a", "alac").unwrap().unwrap();
    second.write(b"live").unwrap();

    first.discard(); // a stray repeat must not touch the newer writer
    assert!(
        matches!(first.commit(), Err(CommitError::Finished(_))),
        "commit after discard must fail"
    );
    assert!(
        c.begin_streaming_put("a", "alac").unwrap().is_none(),
        "the key was released under a live writer"
    );
    assert!(
        second.name.exists(),
        "a stale discard removed the live writer's temp file"
    );

    second.commit().unwrap();
    second.discard(); // after commit it must do nothing, not remove or unpublish
    assert!(second.commit().is_err(), "a second commit must fail");
    assert_eq!(fs::read(c.dir().join(Cache::filename("a", "alac"))).unwrap(), b"live");
}

#[test]
fn commit_publishes_the_whole_file() {
    let (_d, c) = new_cache();
    let mut pw = c.begin_put("b", "alac").unwrap().unwrap();
    pw.write_all(b"whole").unwrap();
    pw.commit().unwrap();
    let sw = c.begin_streaming_put("c", "alac").unwrap().unwrap();
    let _r = sw.new_reader();
    sw.write(b"streamed").unwrap();
    sw.commit().unwrap();
    for (key, want) in [("b", "whole"), ("c", "streamed")] {
        assert_eq!(
            fs::read_to_string(c.dir().join(Cache::filename(key, "alac"))).unwrap(),
            want,
            "{key}"
        );
    }
}

#[test]
fn evict_reclaims_only_stale_tmp_files() {
    let (d, c) = new_cache();
    let stale = d.path().join("crashed-alac.m4a.tmp");
    let fresh = d.path().join("downloading-alac.m4a.tmp");
    let kept = d.path().join("done-alac.m4a");
    for p in [&stale, &fresh, &kept] {
        fs::write(p, b"x").unwrap();
    }
    let old = SystemTime::now() - STALE_TMP_AGE - Duration::from_secs(3600);
    for p in [&stale, &kept] {
        // old committed entries are not tmp files
        OpenOptions::new()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    c.evict(); // no size limit set: only the orphan sweep runs
    assert!(!stale.exists(), "stale tmp file survived");
    for p in [&fresh, &kept] {
        assert!(p.exists(), "{} was removed", p.display());
    }
}

// ── inflight_test.go ──────────────────────────────────────────────────────────────────────────

#[test]
fn remove_in_flight_drops_unfinished_downloads_only() {
    let (d, c) = new_cache();
    let mut w = c.begin_put("111", "alac").unwrap().unwrap();
    w.write_all(b"partial").unwrap();
    let mut done = c.begin_put("222", "aac").unwrap().unwrap();
    done.write_all(b"whole").unwrap();
    done.commit().unwrap();

    c.remove_in_flight();

    let left: Vec<_> = fs::read_dir(d.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| is_tmp(&e.file_name()))
        .collect();
    assert!(left.is_empty(), "unfinished downloads left behind: {left:?}");
    assert!(exists(&c, "222", "aac"), "a committed entry must stay");
    c.remove_in_flight(); // idempotent
    drop(w);
}

// ── safe_test.go ──────────────────────────────────────────────────────────────────────────────

#[test]
fn filename_stays_inside_the_dir() {
    let (_d, c) = new_cache();
    for id in [
        "../../etc/passwd",
        "..",
        ".",
        "a/b",
        "a\\b",
        "a\0b",
        "../x",
        "/abs",
        "",
        "ünï",
    ] {
        for q in ["alac", "../q", ""] {
            let name = Cache::filename(id, q);
            assert!(
                !name.contains(['/', '\\', '\0']),
                "filename({id:?},{q:?}) = {name:?} contains a separator or NUL"
            );
            let p = c.dir().join(&name);
            assert_eq!(
                p.parent().unwrap(),
                c.dir(),
                "filename({id:?},{q:?}) escapes the cache dir"
            );
        }
    }
    assert_eq!(Cache::filename("ünï", "alac"), "_n_-alac.m4a");
}

// ── diskcache_test.go ─────────────────────────────────────────────────────────────────────────

#[test]
fn reader_after_commit_and_last_reader_gone_still_reads() {
    let (_d, c) = new_cache();
    let sw = c.begin_streaming_put("1", "alac").unwrap().unwrap();
    sw.write(b"hello world").unwrap();
    sw.commit().unwrap(); // the writer's reference was the only one: the file is now closed
    let mut r = sw.new_reader_at(6); // a caller that looked the writer up before the commit
    let mut buf = [0u8; 16];
    let n = r.read(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"world");
    assert!(
        sw.new_reader_if_active().is_none(),
        "reader handed out for a finished writer"
    );
}

#[test]
fn reader_of_a_discarded_writer_is_aborted_not_broken() {
    let (_d, c) = new_cache();
    let sw = c.begin_streaming_put("2", "alac").unwrap().unwrap();
    sw.discard();
    let mut r = sw.new_reader();
    let e = r.read(&mut [0u8; 4]).unwrap_err();
    assert!(e.get_ref().is_some_and(|i| i.is::<ReaderAborted>()), "{e}");
}

// ── streaming_test.go ─────────────────────────────────────────────────────────────────────────

#[test]
fn streaming_basic_read_write() {
    let (d, c) = new_cache();
    let spw = c.begin_streaming_put("asset1", "alac").unwrap().unwrap();
    let want = b"hello from the writer side of the streaming cache".to_vec();
    let reader = spw.new_reader();
    let h = std::thread::spawn(move || read_all(reader));
    // Write in two halves with a small gap so the reader blocks between them.
    let half = want.len() / 2;
    spw.write(&want[..half]).unwrap();
    std::thread::sleep(Duration::from_millis(10));
    spw.write(&want[half..]).unwrap();
    spw.commit().unwrap();
    let (got, res) = h.join().unwrap();
    res.unwrap();
    assert_eq!(got, want);
    assert!(
        d.path().join(Cache::filename("asset1", "alac")).exists(),
        "committed file missing"
    );
}

#[test]
fn streaming_discard_propagates_the_error() {
    let (_d, c) = new_cache();
    let spw = c.begin_streaming_put("asset2", "alac").unwrap().unwrap();
    let reader = spw.new_reader();
    let h = std::thread::spawn(move || read_all(reader));
    spw.write(b"partial data").unwrap();
    spw.discard();
    let (_, res) = h.join().unwrap();
    assert!(res.is_err(), "expected an error from discard");
    assert!(
        !tmp_exists(&c, "asset2", "alac"),
        "temp file still exists after discard"
    );
}

#[test]
fn streaming_multiple_readers() {
    let (_d, c) = new_cache();
    let spw = c.begin_streaming_put("asset3", "alac").unwrap().unwrap();
    let want = vec![b'x'; 4096];
    let hs: Vec<_> = (0..4)
        .map(|_| {
            let r = spw.new_reader();
            std::thread::spawn(move || read_all(r).0)
        })
        .collect();
    spw.write(&want).unwrap();
    spw.commit().unwrap();
    for (i, h) in hs.into_iter().enumerate() {
        assert_eq!(h.join().unwrap().len(), want.len(), "reader {i}");
    }
}

#[test]
fn streaming_new_reader_at() {
    let (_d, c) = new_cache();
    let spw = c.begin_streaming_put("asset5", "alac").unwrap().unwrap();
    let data = b"0123456789abcdef";
    let reader = spw.new_reader_at(8);
    let h = std::thread::spawn(move || read_all(reader).0);
    spw.write(&data[..8]).unwrap();
    std::thread::sleep(Duration::from_millis(10));
    spw.write(&data[8..]).unwrap();
    spw.commit().unwrap();
    assert_eq!(h.join().unwrap(), &data[8..]);
}

#[test]
fn streaming_get_streaming() {
    let (_d, c) = new_cache();
    assert!(
        c.get_streaming("asset6", "alac").is_none(),
        "expected none before any streaming put"
    );
    let spw = c.begin_streaming_put("asset6", "alac").unwrap().unwrap();
    assert!(
        Arc::ptr_eq(&c.get_streaming("asset6", "alac").unwrap(), &spw),
        "did not return the in-progress writer"
    );
    spw.discard();
    assert!(
        c.get_streaming("asset6", "alac").is_none(),
        "expected none after discard"
    );
}

#[test]
fn streaming_in_flight_blocks_a_second_put() {
    let (_d, c) = new_cache();
    let spw1 = c.begin_streaming_put("asset4", "alac").unwrap().unwrap();
    assert!(
        c.begin_streaming_put("asset4", "alac").unwrap().is_none(),
        "second put must be refused while the first is in flight"
    );
    spw1.discard();
    let spw3 = c
        .begin_streaming_put("asset4", "alac")
        .unwrap()
        .expect("the slot is free after discard");
    spw3.discard();
}

#[test]
fn streaming_reader_seek_past_written_blocks_until_data() {
    let (_d, c) = new_cache();
    let spw = c.begin_streaming_put("seek", "alac").unwrap().unwrap();
    spw.write(b"0123").unwrap();
    let mut r = spw.new_reader();
    r.seek(SeekFrom::Start(6)).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4];
        let n = r.read(&mut buf).unwrap_or(0);
        let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(50)).is_err(),
        "read returned before the offset was written"
    );
    spw.write(b"456789").unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2))
            .expect("read did not wake after data arrived"),
        "6789"
    );
    spw.commit().unwrap();
}

#[test]
fn streaming_reader_abort_unblocks_read() {
    let (_d, c) = new_cache();
    let spw = c.begin_streaming_put("abort", "alac").unwrap().unwrap();
    let mut r = spw.new_reader();
    let h = r.abort_handle();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(r.read(&mut [0u8; 8]));
    });
    std::thread::sleep(Duration::from_millis(20));
    h.abort();
    let e = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("abort did not unblock read")
        .unwrap_err();
    assert!(e.get_ref().is_some_and(|i| i.is::<ReaderAborted>()), "{e}");
    spw.discard();
}

#[test]
fn streaming_new_reader_if_active_after_commit() {
    let (_d, c) = new_cache();
    let spw = c.begin_streaming_put("active", "alac").unwrap().unwrap();
    assert!(spw.new_reader_if_active().is_some(), "none while the writer is active");
    spw.commit().unwrap();
    assert!(spw.new_reader_if_active().is_none(), "some after commit");
}

// While a writer is committing, the key must stay claimed until the rename is done; otherwise a new
// writer can truncate the same .tmp and corrupt the entry.
#[test]
fn commit_keeps_the_key_claimed_until_renamed() {
    for _ in 0..200 {
        let (_d, c) = new_cache();
        let want = b"ALAC".repeat(4096);
        let spw = c.begin_streaming_put("a", "alac").unwrap().unwrap();
        spw.write(&want).unwrap();
        let c2 = c.clone();
        let h = std::thread::spawn(move || {
            loop {
                if c2.get("a", "alac").is_some() {
                    return;
                }
                if let Ok(Some(w2)) = c2.begin_streaming_put("a", "alac") {
                    w2.discard(); // claimed the key while the first writer still owned it
                    return;
                }
            }
        });
        spw.commit().unwrap();
        h.join().unwrap();
        let f = c.get("a", "alac").expect("committed entry missing");
        assert_eq!(read_all(f).0, want, "committed entry corrupted");
    }
}

// `path` is how players that open the file themselves use the cache; a hit must count as a use, or
// their favourite tracks look the oldest and are evicted first.
#[test]
fn path_hit_refreshes_recency() {
    let (_d, c) = new_cache();
    put(&c, "a", "q", b"data");
    let path = c.path("a", "q").unwrap();
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3 * 3600))
        .unwrap();
    assert!(c.path("a", "q").is_some(), "miss");
    let m = fs::metadata(&path).unwrap();
    assert!(
        age(&m) < Duration::from_secs(60),
        "a path hit left the entry {:?} old",
        age(&m)
    );
}

// A burst of commits requests many evictions at once: they must not run concurrently (each would scan
// and remove the same files), and the last request must not be lost.
#[test]
fn evict_coalesces_concurrent_requests() {
    let (d, c) = new_cache();
    c.0.limit_bytes.store(100, Ordering::SeqCst);
    for i in 0..6 {
        let p = d.path().join(format!("{i:064}"));
        fs::write(&p, [0u8; 60]).unwrap();
        OpenOptions::new()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs((10 - i) * 60))
            .unwrap();
    }
    let hs: Vec<_> = (0..30)
        .map(|_| {
            let c = c.clone();
            std::thread::spawn(move || c.evict())
        })
        .collect();
    hs.into_iter().for_each(|h| h.join().unwrap());
    let total: u64 = fs::read_dir(d.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.metadata().unwrap().len())
        .sum();
    assert!(total <= 100, "cache is {total} bytes after eviction, limit 100");
    assert!(!c.0.evicting.load(Ordering::SeqCst), "eviction flag left set");
}

// ── streaming_close_test.go ───────────────────────────────────────────────────────────────────

fn close_writer() -> (tempfile::TempDir, Arc<StreamingPutWriter>) {
    let (d, c) = new_cache();
    let sw = c
        .begin_streaming_put("close-contract", "alac")
        .unwrap()
        .expect("writer");
    (d, sw)
}

fn refs(sw: &StreamingPutWriter, want: i32) {
    assert_eq!(sw.refs.load(Ordering::SeqCst), want, "references");
    let open = lock(&sw.file).is_some();
    assert_eq!(open, want != 0, "descriptor open state with {want} owners");
}

#[test]
fn reader_close_is_idempotent() {
    type New = fn(&Arc<StreamingPutWriter>) -> Option<StreamingReader>;
    let constructors: [(&str, New, usize); 3] = [
        ("NewReader", |sw| Some(sw.new_reader()), 0),
        ("NewReaderAt", |sw| Some(sw.new_reader_at(3)), 3),
        ("NewReaderIfActive", |sw| sw.new_reader_if_active(), 0),
    ];
    for (name, new, offset) in constructors {
        for mode in ["single", "repeated", "concurrent", "abort-repeated"] {
            let (_d, sw) = close_writer();
            let want = b"shared audio bytes";
            sw.write(want).unwrap();
            let (a, mut b) = (new(&sw).expect("a"), new(&sw).expect("b"));
            refs(&sw, 3); // writer + A + B
            sw.commit().unwrap();
            refs(&sw, 2); // A + B
            let mut a = a;
            if mode == "abort-repeated" {
                a.abort();
                a.abort();
                let e = a.read(&mut [0u8; 1]).unwrap_err();
                assert!(
                    e.get_ref().is_some_and(|i| i.is::<ReaderAborted>()),
                    "{name}/{mode}: {e}"
                );
                refs(&sw, 2); // abort does not release ownership
            }
            match mode {
                "single" => a.close(),
                "concurrent" => {
                    let a = Arc::new(a);
                    let hs: Vec<_> = (0..32)
                        .map(|_| {
                            let a = a.clone();
                            std::thread::spawn(move || a.close())
                        })
                        .collect();
                    hs.into_iter().for_each(|h| h.join().unwrap());
                }
                _ => {
                    a.close();
                    a.close();
                }
            }
            refs(&sw, 1); // only B
            let (got, res) = read_all(&mut b);
            res.unwrap();
            assert_eq!(got, &want[offset..], "{name}/{mode}: B lost its live reference");
            b.close();
            refs(&sw, 0);
            assert_eq!(
                fs::read(&sw.final_path).unwrap(),
                want,
                "{name}/{mode}: close changed the committed cache"
            );
        }
    }
}

#[test]
fn reader_close_keeps_the_writer_reference() {
    for terminal in ["Commit", "Discard"] {
        let (_d, sw) = close_writer();
        let (a, b) = (sw.new_reader(), sw.new_reader());
        a.close();
        a.close();
        refs(&sw, 2); // writer + B
        b.close();
        refs(&sw, 1); // the writer still owns the descriptor
        let want = b"writer remains usable after readers close";
        sw.write(want).expect("reader closed the writer's descriptor");
        if terminal == "Commit" {
            sw.commit().unwrap();
            assert_eq!(fs::read(&sw.final_path).unwrap(), want);
        } else {
            sw.discard();
            assert!(!sw.name.exists(), "discarded temp file remains");
        }
        refs(&sw, 0);
    }
}

#[test]
fn reader_close_preserves_the_discard_error() {
    let (_d, sw) = close_writer();
    let want = b"partial audio";
    sw.write(want).unwrap();
    let (a, mut b) = (sw.new_reader(), sw.new_reader());
    sw.discard();
    refs(&sw, 2);
    a.close();
    a.close();
    refs(&sw, 1);
    // B must receive the partial bytes and the original discard error.
    let (got, res) = read_all(&mut b);
    assert_eq!(got, want);
    assert_eq!(
        res.unwrap_err().to_string(),
        "streaming cache download failed or was abandoned"
    );
    b.close();
    refs(&sw, 0);
}

#[test]
fn reader_close_committed_writer_release() {
    for order in ["writer-first", "writer-last"] {
        let (_d, c) = new_cache();
        let want = b"already cached audio";
        let path = c.dir().join(Cache::filename("cached", "alac"));
        fs::write(&path, want).unwrap();
        let sw = c.new_from_committed("cached", "alac").unwrap();
        let (a, mut b) = (sw.new_reader(), sw.new_reader_at(0));
        refs(&sw, 3);
        if order == "writer-first" {
            sw.release(); // exactly one release of the writer's separate reference
            refs(&sw, 2);
        }
        a.close();
        a.close();
        let remaining = if order == "writer-first" { 1 } else { 2 };
        refs(&sw, remaining);
        let (got, res) = read_all(&mut b);
        res.unwrap();
        assert_eq!(got, want, "{order}: B lost the committed source");
        b.close();
        refs(&sw, remaining - 1);
        if order == "writer-last" {
            sw.release();
            refs(&sw, 0);
        }
        assert_eq!(fs::read(&path).unwrap(), want, "release must retain the cached file");
    }
}

// ── improvements_decision_test.go ─────────────────────────────────────────────────────────────

// A reader attached to an in-progress streaming writer must receive bytes BEFORE the writer commits.
#[test]
fn streaming_cache_serves_before_commit() {
    let (_d, c) = new_cache();
    let spw = c.begin_streaming_put("asset-123", "aac").unwrap().unwrap();
    let mut reader = spw.new_reader();
    let (first_tx, first_rx) = std::sync::mpsc::channel();
    let h = std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 4];
        let n = reader.read(&mut buf).unwrap_or(0); // blocks until the writer produces bytes
        if n > 0 {
            out.extend_from_slice(&buf[..n]);
            first_tx.send(()).unwrap();
        }
        let _ = reader.read_to_end(&mut out);
        out
    });
    spw.write(b"HEAD").unwrap(); // do NOT commit yet
    first_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("reader blocked until commit; no real streaming cache");
    spw.write(b"TAIL").unwrap();
    spw.commit().unwrap();
    assert_eq!(h.join().unwrap(), b"HEADTAIL");
}

// ── aac_ttfb_decision_test.go ─────────────────────────────────────────────────────────────────

// A streaming reader sees the first segment while the download is still in flight. A regular cache lookup needs commit.
#[test]
fn aac_ttfb_streaming_vs_full_download() {
    const SEG_BYTES: usize = 192 * 1024; // Apple AAC HLS: 6 s segments at 256 kbps
    let chunk = vec![0x5a; SEG_BYTES];
    for segments in [40, 100] {
        let (_da, cache_a) = new_cache();
        let mut pw = cache_a.begin_put("asset", "aac").unwrap().unwrap();
        pw.write_all(&chunk).unwrap();
        assert!(cache_a.get("asset", "aac").is_none());
        for _ in 1..segments {
            pw.write_all(&chunk).unwrap();
        }
        pw.commit().unwrap();
        let mut f = cache_a.get("asset", "aac").expect("cache get miss after commit");
        let mut first = [0];
        f.read_exact(&mut first).unwrap();
        assert_eq!(first, [0x5a]);

        let (_db, cache_b) = new_cache();
        let spw = cache_b.begin_streaming_put("asset", "aac").unwrap().unwrap();
        let mut reader = spw.new_reader();
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut first = [0];
            let result = reader.read_exact(&mut first).map(|()| first);
            reader.close();
            let _ = tx.send(result);
        });
        spw.write(&chunk).unwrap();
        let before_commit = rx.recv_timeout(Duration::from_secs(5));
        for _ in 1..segments {
            spw.write(&chunk).unwrap();
        }
        spw.commit().unwrap();
        reader.join().unwrap();
        assert_eq!(
            before_commit
                .expect("first AAC byte must arrive before commit")
                .unwrap(),
            [0x5a]
        );
    }
}

// ── cross-engine compatibility with the Go fixture ────────────────────────────────────────────

const COMPAT_CASES: [(&str, &str, &str); 5] = [
    ("1440857781", "alac", "lossless bytes"),
    ("1440857781", "aac", "aac bytes"),
    ("1440857781", "alac_raw", "raw bytes"),
    ("i.weird/id..\\x", "../q", "sanitised name"),
    ("ünï", "atmos", "unicode id"),
];

fn sha256_hex(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/compat/diskcache")
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().filter_map(Result::ok) {
        fs::copy(e.path(), to.join(e.file_name())).unwrap();
    }
}

/// The manifest the Go fixture writer produces, for a cache directory written by this port.
fn manifest_for(c: &Cache) -> serde_json::Value {
    let entries: Vec<_> = COMPAT_CASES
        .iter()
        .map(|(a, q, body)| {
            serde_json::json!({
                "asset": a, "qualifier": q, "name": Cache::filename(a, q),
                "size": body.len(), "sha256": sha256_hex(body.as_bytes()),
            })
        })
        .collect();
    let bytes: usize = COMPAT_CASES.iter().map(|c| c.2.len()).sum();
    let _ = c;
    serde_json::json!({
        "entries": entries, "tmp": ["unfinished-alac.m4a.tmp"], "bytes": bytes, "count": COMPAT_CASES.len(),
    })
}

fn write_compat_cache(c: &Cache) {
    for (a, q, body) in COMPAT_CASES {
        put(c, a, q, body.as_bytes());
    }
    fs::write(c.dir().join("unfinished-alac.m4a.tmp"), b"partial").unwrap();
}

#[test]
fn reads_the_cache_directory_the_go_engine_wrote() {
    let tmp = tempfile::tempdir().unwrap();
    // Copy first: a hit may refresh the mtime of what it reads.
    copy_dir(&fixture_root().join("cache"), &tmp.path().join("cache"));
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture_root().join("manifest.json")).unwrap()).unwrap();
    let c = Cache::new(tmp.path().join("cache")).unwrap();
    for e in manifest["entries"].as_array().unwrap() {
        let (asset, qual, name) = (
            e["asset"].as_str().unwrap(),
            e["qualifier"].as_str().unwrap(),
            e["name"].as_str().unwrap(),
        );
        assert_eq!(Cache::filename(asset, qual), name, "filename({asset:?},{qual:?})");
        let (body, res) = read_all(
            c.get(asset, qual)
                .unwrap_or_else(|| panic!("{name}: get missed a committed entry")),
        );
        res.unwrap();
        assert_eq!(body.len() as u64, e["size"].as_u64().unwrap(), "{name}");
        assert_eq!(sha256_hex(&body), e["sha256"].as_str().unwrap(), "{name}");
        assert!(c.path(asset, qual).is_some(), "{name}: path missed a committed entry");
    }
    let (bytes, count) = c.stats();
    assert_eq!(
        (bytes, count as u64),
        (manifest["bytes"].as_i64().unwrap(), manifest["count"].as_u64().unwrap()),
        "tmp files must not count"
    );
    c.remove_in_flight();
    assert!(!c.dir().join("unfinished-alac.m4a.tmp").exists());
}

#[test]
fn writes_the_same_files_the_go_engine_does() {
    let (_d, c) = new_cache();
    write_compat_cache(&c);
    let go_cache = fixture_root().join("cache");
    let names = |p: &Path| -> Vec<String> {
        let mut v: Vec<_> = fs::read_dir(p)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(names(c.dir()), names(&go_cache), "same file names");
    for n in names(&go_cache) {
        assert_eq!(
            fs::read(c.dir().join(&n)).unwrap(),
            fs::read(go_cache.join(&n)).unwrap(),
            "{n}"
        );
    }
    let go_manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture_root().join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest_for(&c), go_manifest);
}

/// `ADAM_COMPAT_WRITE=<dir> cargo test -p bad-apple-diskcache compat_export` writes a fixture for the Go side
/// to verify with `ADAM_COMPAT_READ=<dir> go test ./core/diskcache -run TestCompatRead`.
#[test]
fn compat_export() {
    let Some(dir) = std::env::var_os("ADAM_COMPAT_WRITE") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let c = Cache::new(dir.join("cache")).unwrap();
    write_compat_cache(&c);
    let mut m = serde_json::to_vec_pretty(&manifest_for(&c)).unwrap();
    m.push(b'\n');
    fs::write(dir.join("manifest.json"), m).unwrap();
}

mod partial {
    use super::*;

    fn start(c: &Cache) -> Arc<StreamingPutWriter> {
        c.begin_streaming_put("a", "alac").unwrap().unwrap()
    }

    #[test]
    fn a_cut_off_download_is_taken_up_where_its_last_checkpoint_left_it() {
        let (_d, c) = new_cache();
        let w = start(&c);
        w.write(b"0123456789").unwrap();
        w.checkpoint("frag=3").unwrap();
        w.write(b"half-a-fragm").unwrap(); // after the checkpoint: not vouched for
        w.keep_partial();
        assert_eq!(
            c.partial("a", "alac"),
            Some(Partial {
                len: 10,
                state: "frag=3".into()
            })
        );
        assert!(c.get("a", "alac").is_none(), "a partial is not an entry");
        let w2 = start(&c);
        assert_eq!(w2.resume_state().as_deref(), Some("frag=3"));
        assert_eq!(w2.written(), 10);
        w2.write(b"ABCDE").unwrap();
        w2.commit().unwrap();
        let got = std::fs::read(c.dir().join(Cache::filename("a", "alac"))).unwrap();
        assert_eq!(got, b"0123456789ABCDE");
        assert!(c.partial("a", "alac").is_none());
        assert!(!c.dir().join("a-alac.m4a.tmp.resume").exists());
    }

    #[test]
    fn without_a_checkpoint_keep_partial_discards() {
        let (_d, c) = new_cache();
        let w = start(&c);
        w.write(b"xx").unwrap();
        w.keep_partial();
        assert!(c.partial("a", "alac").is_none());
        assert!(start(&c).resume_state().is_none());
    }

    #[test]
    fn a_note_the_file_cannot_back_is_dropped_with_the_file() {
        let (_d, c) = new_cache();
        let w = start(&c);
        w.write(b"0123456789").unwrap();
        w.checkpoint("s").unwrap();
        w.keep_partial();
        let tmp = c.dir().join(format!("{}.tmp", Cache::filename("a", "alac")));
        std::fs::OpenOptions::new()
            .write(true)
            .open(&tmp)
            .unwrap()
            .set_len(4)
            .unwrap();
        assert!(c.partial("a", "alac").is_none());
        assert!(!tmp.exists());
    }

    #[test]
    fn shutdown_keeps_good_partials_and_removes_the_rest() {
        let (_d, c) = new_cache();
        let w = start(&c);
        w.write(b"0123").unwrap();
        w.checkpoint("s").unwrap();
        w.keep_partial();
        let other = c.begin_streaming_put("b", "alac").unwrap().unwrap();
        other.write(b"zz").unwrap();
        other.keep_partial(); // no note: already gone
        std::fs::write(c.dir().join("c-alac.m4a.tmp"), b"junk").unwrap();
        c.remove_in_flight();
        assert!(c.partial("a", "alac").is_some());
        assert!(!c.dir().join("c-alac.m4a.tmp").exists());
    }

    #[test]
    fn a_discarded_download_leaves_no_note() {
        let (_d, c) = new_cache();
        let w = start(&c);
        w.write(b"01").unwrap();
        w.checkpoint("s").unwrap();
        w.discard();
        assert!(c.partial("a", "alac").is_none());
        assert!(!c.dir().join("a-alac.m4a.tmp.resume").exists());
    }
}

/// A reader in the middle of the file must not move where the writer appends (on Windows a positional read moves the
/// shared handle's cursor, which once made cached songs hold fragments in the wrong places).
#[test]
fn a_read_in_the_middle_does_not_move_the_writer() {
    let (_d, c) = new_cache();
    let sw = c.begin_streaming_put("a", "q").unwrap().unwrap();
    let mut r = sw.new_reader();
    sw.write(b"0123456789").unwrap();
    r.seek(SeekFrom::Start(3)).unwrap();
    let mut b = [0u8; 2];
    std::io::Read::read_exact(&mut r, &mut b).unwrap();
    assert_eq!(&b, b"34");
    sw.write(b"abcdef").unwrap();
    sw.commit().unwrap();
    let mut got = Vec::new();
    std::io::Read::read_to_end(&mut c.get("a", "q").expect("committed"), &mut got).unwrap();
    assert_eq!(got, b"0123456789abcdef");
}

#[test]
fn the_sweep_leaves_files_the_cache_does_not_own() {
    let d = tempfile::tempdir().unwrap();
    let c = Cache::new(d.path()).unwrap();
    let old = SystemTime::now() - STALE_TMP_AGE - Duration::from_secs(60);
    let (ours, other) = (d.path().join("1-alac.m4a.tmp"), d.path().join("notes.tmp"));
    for p in [&ours, &other] {
        fs::write(p, b"x").unwrap();
        OpenOptions::new()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    c.evict();
    assert!(!ours.exists() && other.exists());
}

#[test]
fn discarding_a_committed_entry_being_read_leaves_the_file() {
    let d = tempfile::tempdir().unwrap();
    let c = Cache::new(d.path()).unwrap();
    let w = c.begin_put("1", "alac").unwrap().unwrap();
    w.commit().unwrap();
    let read = c.new_from_committed("1", "alac").unwrap();
    assert!(read.ended() && read.commit().is_err());
    read.discard();
    assert!(c.path("1", "alac").is_some());
}

#[test]
fn only_a_filesystem_that_cannot_flush_is_let_through() {
    for kind in [io::ErrorKind::Unsupported, io::ErrorKind::InvalidInput] {
        assert!(cannot_flush(&io::Error::from(kind)));
    }
    for kind in [
        io::ErrorKind::StorageFull,
        io::ErrorKind::PermissionDenied,
        io::ErrorKind::Other,
    ] {
        assert!(!cannot_flush(&io::Error::from(kind)));
    }
}

#[test]
fn a_fresh_put_drops_the_note_of_the_download_it_overwrites() {
    let (_d, c) = new_cache();
    let w = c.begin_streaming_put("a", "alac").unwrap().unwrap();
    w.write(b"old-bytes").unwrap();
    w.checkpoint("frag=1").unwrap();
    w.keep_partial();
    // A plain put truncates the same temp file; a crash (no drop) must not leave the old note over the new bytes.
    let mut p = c.begin_put("a", "alac").unwrap().unwrap();
    p.write_all(b"something else, longer than the note").unwrap();
    std::mem::forget(p);
    assert_eq!(c.partial("a", "alac"), None);
}

#[test]
fn a_half_written_note_is_not_an_entry_and_does_not_outlive_a_stop() {
    let (_d, c) = new_cache();
    let left = c.dir().join("a-alac.m4a.tmp.new");
    fs::write(&left, b"123\nfrag=1").unwrap();
    assert_eq!(c.stats(), (0, 0));
    c.remove_in_flight();
    assert!(!left.exists());
}
