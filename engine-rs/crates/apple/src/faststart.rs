//! The fast-start cache: what resolving a song takes the network for, remembered, so a replay starts without it.
//!
//! Opening a song is a catalog request, then (for lossless and Atmos) the master playlist, then a choice of variant; AAC takes
//! the catalog request and a webplayback request instead. The answers change rarely, so the Android app keeps them per track and
//! quality (its `playback_fast` store) and a replay goes straight to fetching media. This is the same idea.
//!
//! What is kept is the outcome of that resolution: the track's metadata, which codec was chosen, the media playlist URL and the
//! format the playlist declares. The media playlist itself is not kept: it is fetched when the stream opens, which is also
//! where a stale entry shows itself, so a stale entry heals by being dropped and the song resolved again (see
//! `AppleMusicProvider::open_song`). An entry lives for [`DEFAULT_TTL`] and is also written to a private file so a restart
//! keeps it.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// How long an entry is trusted. The playlist URLs are not documented to expire; this bounds what a wrong guess costs.
pub const DEFAULT_TTL: Duration = Duration::from_secs(30 * 60);

/// The layout of an entry on disk. A different number is a different layout: such files are ignored and removed.
const VERSION: u32 = 1;

/// At most this many entries are kept on disk; the oldest go first.
const MAX_FILES: usize = 2000;

/// What a song resolved to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub v: u32,
    /// Unix seconds when it was stored.
    pub stored_at: i64,
    /// `aac`, `alac` or `atmos`.
    pub codec: String,
    /// The media playlist the stream opens (the chosen variant, or the webplayback asset for AAC).
    pub playlist_url: String,
    pub sample_rate: i64,
    pub bit_depth: i64,
    pub title: String,
    pub artist_name: String,
    pub album_name: String,
    pub duration_ms: i64,
    pub artwork_url: String,
    pub has_lyrics: bool,
}

impl Entry {
    pub fn new(codec: &str, playlist_url: &str) -> Entry {
        Entry {
            v: VERSION,
            stored_at: 0,
            codec: codec.to_owned(),
            playlist_url: playlist_url.to_owned(),
            sample_rate: 0,
            bit_depth: 0,
            title: String::new(),
            artist_name: String::new(),
            album_name: String::new(),
            duration_ms: 0,
            artwork_url: String::new(),
            has_lyrics: false,
        }
    }
}

/// How many times the cache answered, missed, was told an entry was stale, and what it holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub hits: u64,
    pub misses: u64,
    pub forgotten: u64,
}

pub struct FastStart {
    dir: Option<PathBuf>,
    ttl: Duration,
    mem: Mutex<HashMap<String, Entry>>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    hits: AtomicU64,
    misses: AtomicU64,
    forgotten: AtomicU64,
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl FastStart {
    /// A cache kept in memory, and in `dir` when given (created private; older files swept at once).
    pub fn new(dir: Option<PathBuf>, ttl: Duration) -> FastStart {
        FastStart::with_clock(dir, ttl, Arc::new(unix_now))
    }

    /// [`FastStart::new`] with its own clock (a test moves time).
    pub fn with_clock(dir: Option<PathBuf>, ttl: Duration, clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> FastStart {
        let fs = FastStart {
            dir,
            ttl,
            mem: Mutex::new(HashMap::new()),
            clock,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            forgotten: AtomicU64::new(0),
        };
        fs.sweep();
        fs
    }

    /// The key of a request: everything that changes what it resolves to. The Media User Token is hashed in because the AAC asset
    /// URL comes from the account's own webplayback answer.
    pub fn key(
        asset_id: &str,
        storefront: &str,
        language: &str,
        lossless: bool,
        hi_res: bool,
        atmos: bool,
        mut_: &str,
    ) -> String {
        let account = hex(&Sha256::digest(mut_.as_bytes()))[..16].to_owned();
        format!(
            "{asset_id}|{storefront}|{language}|{}{}{}|{account}",
            u8::from(lossless),
            u8::from(hi_res),
            u8::from(atmos)
        )
    }

    fn path(&self, key: &str) -> Option<PathBuf> {
        self.dir
            .as_ref()
            .map(|d| d.join(format!("{}.json", hex(&Sha256::digest(key.as_bytes())))))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.mem.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn fresh(&self, e: &Entry) -> bool {
        e.v == VERSION && (self.clock)() - e.stored_at < self.ttl.as_secs() as i64 && e.stored_at <= (self.clock)() + 60
    }

    /// The entry for `key`, if one is held and still trusted.
    pub fn get(&self, key: &str) -> Option<Entry> {
        let mem = self.lock().get(key).cloned();
        let found = mem.or_else(|| self.read_file(key));
        match found {
            Some(e) if self.fresh(&e) => {
                self.lock().insert(key.to_owned(), e.clone());
                self.hits.fetch_add(1, Ordering::Relaxed);
                Some(e)
            }
            Some(_) => {
                self.remove(key);
                self.misses.fetch_add(1, Ordering::Relaxed);
                None
            }
            None => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    /// Stores what `key` resolved to, stamped with the time.
    pub fn put(&self, key: &str, mut e: Entry) {
        e.v = VERSION;
        e.stored_at = (self.clock)();
        self.write_file(key, &e);
        self.lock().insert(key.to_owned(), e);
    }

    /// `key` turned out to be stale (the playlist it names would not open): it is dropped everywhere.
    pub fn forget(&self, key: &str) {
        self.forgotten.fetch_add(1, Ordering::Relaxed);
        self.remove(key);
    }

    fn remove(&self, key: &str) {
        self.lock().remove(key);
        if let Some(p) = self.path(key) {
            let _ = fs::remove_file(p);
        }
    }

    /// Forgets everything (Settings > clear cache).
    pub fn clear(&self) {
        self.lock().clear();
        if let Some(d) = &self.dir
            && let Ok(rd) = fs::read_dir(d)
        {
            for e in rd.flatten() {
                if e.path().extension().is_some_and(|x| x == "json") {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }

    pub fn stats(&self) -> Stats {
        Stats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            forgotten: self.forgotten.load(Ordering::Relaxed),
        }
    }

    fn read_file(&self, key: &str) -> Option<Entry> {
        let raw = fs::read(self.path(key)?).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    fn write_file(&self, key: &str, e: &Entry) {
        let (Some(dir), Some(path)) = (&self.dir, self.path(key)) else {
            return;
        };
        let _ = fs::create_dir_all(dir);
        #[cfg(unix)]
        let _ = fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let Ok(bytes) = serde_json::to_vec(e) else { return };
        // Whole or not at all: a half-written file would be read as an entry.
        let tmp = path.with_extension("tmp");
        let mut o = fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let ok = o
            .open(&tmp)
            .and_then(|mut f| f.write_all(&bytes).and_then(|()| f.sync_all()));
        if ok.is_err() || fs::rename(&tmp, &path).is_err() {
            let _ = fs::remove_file(&tmp);
        }
    }

    /// Removes what is no longer good: old entries, other layouts, unreadable files, stray temp files, and the oldest past
    /// [`MAX_FILES`].
    fn sweep(&self) {
        let Some(dir) = &self.dir else { return };
        let Ok(rd) = fs::read_dir(dir) else { return };
        let mut kept: Vec<(i64, PathBuf)> = Vec::new();
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "tmp") {
                let _ = fs::remove_file(&p);
                continue;
            }
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            match fs::read(&p).ok().and_then(|b| serde_json::from_slice::<Entry>(&b).ok()) {
                Some(entry) if self.fresh(&entry) => kept.push((entry.stored_at, p)),
                _ => {
                    let _ = fs::remove_file(&p);
                }
            }
        }
        if kept.len() > MAX_FILES {
            kept.sort();
            for (_, p) in &kept[..kept.len() - MAX_FILES] {
                let _ = fs::remove_file(p);
            }
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicI64;

    fn clock() -> (Arc<AtomicI64>, Arc<dyn Fn() -> i64 + Send + Sync>) {
        let t = Arc::new(AtomicI64::new(1_000_000));
        let c = t.clone();
        (t, Arc::new(move || c.load(Ordering::SeqCst)))
    }

    fn entry(url: &str) -> Entry {
        let mut e = Entry::new("alac", url);
        e.title = "Song".into();
        e.sample_rate = 44_100;
        e.bit_depth = 16;
        e
    }

    fn key() -> String {
        FastStart::key("1", "us", "en-US", true, false, false, "mut")
    }

    #[test]
    fn an_entry_is_given_back_until_it_is_older_than_the_ttl() {
        let (now, c) = clock();
        let fs = FastStart::with_clock(None, Duration::from_secs(600), c);
        assert!(fs.get(&key()).is_none());
        fs.put(&key(), entry("https://cdn/a.m3u8"));
        assert_eq!(fs.get(&key()).unwrap().playlist_url, "https://cdn/a.m3u8");
        now.fetch_add(599, Ordering::SeqCst);
        assert!(fs.get(&key()).is_some());
        now.fetch_add(2, Ordering::SeqCst);
        assert!(fs.get(&key()).is_none(), "past the ttl");
        assert_eq!(
            fs.stats(),
            Stats {
                hits: 2,
                misses: 2,
                forgotten: 0
            }
        );
    }

    #[test]
    fn everything_that_changes_the_answer_changes_the_key() {
        let base = FastStart::key("1", "us", "en-US", true, false, false, "mut");
        for other in [
            FastStart::key("2", "us", "en-US", true, false, false, "mut"),
            FastStart::key("1", "gb", "en-US", true, false, false, "mut"),
            FastStart::key("1", "us", "fr-FR", true, false, false, "mut"),
            FastStart::key("1", "us", "en-US", false, false, false, "mut"),
            FastStart::key("1", "us", "en-US", true, true, false, "mut"),
            FastStart::key("1", "us", "en-US", true, false, true, "mut"),
            FastStart::key("1", "us", "en-US", true, false, false, "another account"),
        ] {
            assert_ne!(base, other);
        }
        assert!(!base.contains("mut"), "the user token itself is not in the key");
    }

    #[test]
    fn a_restart_keeps_what_was_stored_and_the_file_is_private() {
        let d = tempfile::tempdir().unwrap();
        let (_, c) = clock();
        FastStart::with_clock(Some(d.path().to_owned()), DEFAULT_TTL, c.clone())
            .put(&key(), entry("https://cdn/a.m3u8"));
        let again = FastStart::with_clock(Some(d.path().to_owned()), DEFAULT_TTL, c);
        assert_eq!(again.get(&key()).unwrap().title, "Song");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let f = fs::read_dir(d.path()).unwrap().flatten().next().unwrap();
            assert_eq!(f.metadata().unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::metadata(d.path()).unwrap().permissions().mode() & 0o777, 0o700);
        }
    }

    #[test]
    fn forgetting_and_clearing_remove_the_files_too() {
        let d = tempfile::tempdir().unwrap();
        let fs_ = FastStart::new(Some(d.path().to_owned()), DEFAULT_TTL);
        let (a, b) = (key(), FastStart::key("2", "us", "en-US", true, false, false, "mut"));
        fs_.put(&a, entry("x"));
        fs_.put(&b, entry("y"));
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
        fs_.forget(&a);
        assert!(fs_.get(&a).is_none() && fs_.get(&b).is_some());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
        fs_.clear();
        assert!(fs_.get(&b).is_none());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 0);
        assert_eq!(fs_.stats().forgotten, 1);
    }

    #[test]
    fn old_entries_other_layouts_damaged_files_and_temp_files_are_swept_at_start() {
        let d = tempfile::tempdir().unwrap();
        let (now, c) = clock();
        let writer = FastStart::with_clock(Some(d.path().to_owned()), Duration::from_secs(600), c.clone());
        writer.put(&key(), entry("old"));
        now.fetch_add(700, Ordering::SeqCst);
        writer.put(
            &FastStart::key("2", "us", "en-US", true, false, false, "mut"),
            entry("new"),
        );
        let mut other = entry("layout");
        other.stored_at = now.load(Ordering::SeqCst);
        other.v = 99;
        fs::write(d.path().join("other.json"), serde_json::to_vec(&other).unwrap()).unwrap();
        fs::write(d.path().join("damaged.json"), b"{ not json").unwrap();
        fs::write(d.path().join("half.tmp"), b"{").unwrap();
        fs::write(d.path().join("notes.txt"), b"keep").unwrap();
        let _ = FastStart::with_clock(Some(d.path().to_owned()), Duration::from_secs(600), c);
        let mut left: Vec<String> = fs::read_dir(d.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(
            left.contains(&"notes.txt".to_owned()),
            "files that are not ours are left alone"
        );
    }

    #[test]
    fn a_file_stamped_in_the_future_is_not_trusted() {
        let (_, c) = clock();
        let fs_ = FastStart::with_clock(None, DEFAULT_TTL, c);
        fs_.put(&key(), entry("x"));
        let mut e = fs_.get(&key()).unwrap();
        e.stored_at += 100_000;
        assert!(!fs_.fresh(&e));
    }
}
