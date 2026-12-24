//! `cache.go`: the persistent on-disk segment cache with LRU eviction.
//!
//! Cached segment files live under the cache directory, named by the hex SHA-256 of the segment URL and stored as
//! `[32 bytes SHA-256 of the content][content]`, so a read can detect corruption and a stale reuse of a URL (Apple
//! rotates the access tokens in segment URLs). Eviction runs at insertion: when the total exceeds the limit the least
//! recently used files are deleted.
//!
//! The directories are made on first use, not when the process starts: starting the engine must not touch the user's home.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

/// The default size of the audio segment cache (512 MiB).
pub const CACHE_MAX_BYTES: i64 = 512 * 1024 * 1024;
/// The default size of the music-video segment cache (2 GiB).
pub const DEFAULT_MV_CACHE_MAX_BYTES: i64 = 2 * 1024 * 1024 * 1024;

const CACHE_DIR_NAME: &str = "engine/segments";
const MV_CACHE_DIR_NAME: &str = "engine/mv-segments";
const MV_DEC_DIR_NAME: &str = "engine/mv-dec";

struct Entry {
    size: i64,
    stamp: u64,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<String, Entry>,
    /// stamp -> key: the last entry is the most recently used.
    order: BTreeMap<u64, String>,
    next: u64,
    total_sz: i64,
    hits: i64,
    misses: i64,
}

impl Inner {
    fn push_front(&mut self, key: &str, size: i64) {
        self.next += 1;
        self.entries.insert(key.to_owned(), Entry { size, stamp: self.next });
        self.order.insert(self.next, key.to_owned());
    }

    fn move_to_front(&mut self, key: &str) {
        if let Some(e) = self.entries.get_mut(key) {
            self.order.remove(&e.stamp);
            self.next += 1;
            e.stamp = self.next;
            self.order.insert(self.next, key.to_owned());
        }
    }

    fn remove(&mut self, key: &str) -> Option<i64> {
        let e = self.entries.remove(key)?;
        self.order.remove(&e.stamp);
        self.total_sz -= e.size;
        Some(e.size)
    }

    fn reset(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.total_sz = 0;
    }
}

/// `SegmentCache`: a bounded on-disk cache for HLS segment bytes.
pub struct SegmentCache {
    dir: Mutex<Option<PathBuf>>,
    max_bytes: AtomicI64,
    inner: Mutex<Inner>,
}

/// `cacheKey`: the hex SHA-256 of the URL.
pub fn cache_key(url: &str) -> String {
    Sha256::digest(url.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl SegmentCache {
    pub fn new(max_bytes: i64) -> SegmentCache {
        SegmentCache {
            dir: Mutex::new(None),
            max_bytes: AtomicI64::new(max_bytes),
            inner: Mutex::new(Inner::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Pins the directory (tests, and an embedder that wants its own).
    pub fn set_dir(&self, dir: PathBuf) {
        *self.dir.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir);
    }

    /// Whether a directory has been chosen yet (none is made before first use).
    pub fn has_dir(&self) -> bool {
        self.dir.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    pub fn max_bytes(&self) -> i64 {
        self.max_bytes.load(Ordering::SeqCst)
    }

    pub fn set_max_bytes(&self, n: i64) {
        self.max_bytes.store(n, Ordering::SeqCst);
    }

    pub fn total_bytes(&self) -> i64 {
        self.lock().total_sz
    }

    pub fn entry_count(&self) -> usize {
        self.lock().entries.len()
    }

    pub fn hits(&self) -> i64 {
        self.lock().hits
    }

    pub fn misses(&self) -> i64 {
        self.lock().misses
    }

    /// `directory`: the cache's directory, creating the cache directories on first use.
    pub fn directory(&self) -> PathBuf {
        if let Some(d) = self.dir.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return d;
        }
        ensure_cache_dirs();
        self.dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .expect("ensure_cache_dirs sets every unset directory")
    }

    pub fn cache_path(&self, key: &str) -> PathBuf {
        self.directory().join(key.get(..2).unwrap_or("__")).join(key)
    }

    /// `Get`: the cached bytes for `url`. The stored hash is verified on every read; a mismatch deletes the corrupt entry
    /// and is a miss.
    pub fn get(&self, url: &str) -> Option<Vec<u8>> {
        if self.max_bytes() == 0 {
            return None;
        }
        let key = cache_key(url);
        let path = self.cache_path(&key);
        // A file that is gone or unreadable has to leave the index too, or its size is counted against the limit for ever.
        let Ok(raw) = fs::read(&path) else {
            let mut g = self.lock();
            g.misses += 1;
            g.remove(&key);
            return None;
        };
        if raw.len() < 32 {
            let _ = fs::remove_file(&path);
            let mut g = self.lock();
            g.misses += 1;
            g.remove(&key);
            return None;
        }
        let (stored, content) = raw.split_at(32);
        if Sha256::digest(content).as_slice() != stored {
            // Corrupt or stale: evict and miss.
            let _ = fs::remove_file(&path);
            let mut g = self.lock();
            g.misses += 1;
            g.remove(&key);
            return None;
        }
        if let Ok(f) = fs::File::options().write(true).open(&path) {
            let _ = f.set_modified(SystemTime::now());
        }
        let mut g = self.lock();
        g.hits += 1;
        g.move_to_front(&key);
        Some(content.to_vec())
    }

    /// `Put`: stores `data` for `url` with its integrity prefix. An empty segment is never stored.
    pub fn put(&self, url: &str, data: &[u8]) {
        if self.max_bytes() == 0 || data.is_empty() {
            return;
        }
        let key = cache_key(url);
        let path = self.cache_path(&key);
        let dir = path.parent().expect("a cache path has a directory").to_owned();
        if create_private_dir(&dir).is_err() {
            return;
        }
        let mut buf = Vec::with_capacity(32 + data.len());
        buf.extend_from_slice(&Sha256::digest(data));
        buf.extend_from_slice(data);
        // A temp file of its own: the same segment can be stored by two streams at once (playback and a prefetch).
        let Ok(mut tmp) = tempfile::Builder::new()
            .prefix(&format!("{}.", &key[..8]))
            .suffix(".tmp")
            .tempfile_in(&dir)
        else {
            return;
        };
        use std::io::Write;
        if tmp.write_all(&buf).is_err() || tmp.flush().is_err() {
            return;
        }
        if tmp.persist(&path).is_err() {
            return;
        }
        let size = data.len() as i64;
        {
            let mut g = self.lock();
            if let Some(old) = g.entries.get(&key).map(|e| e.size) {
                g.total_sz -= old;
                if let Some(e) = g.entries.get_mut(&key) {
                    e.size = size;
                }
                g.move_to_front(&key);
            } else {
                g.push_front(&key, size);
            }
            g.total_sz += size;
        }
        self.evict_if_needed();
    }

    /// `evictIfNeeded`: removes least-recently-used entries until the total is within the limit.
    fn evict_if_needed(&self) {
        let limit = self.max_bytes();
        if limit <= 0 {
            return;
        }
        let mut doomed = Vec::new();
        {
            let mut g = self.lock();
            while g.total_sz > limit {
                let Some((_, key)) = g.order.pop_first().map(|(s, k)| (s, k.clone())) else {
                    break;
                };
                if let Some(e) = g.entries.remove(&key) {
                    g.total_sz -= e.size;
                }
                doomed.push(key);
            }
        }
        for k in doomed {
            let _ = fs::remove_file(self.cache_path(&k));
        }
    }

    /// `WarmFromDisk`: loads cache metadata from the files already on disk, so the LRU reflects them after a restart.
    pub fn warm_from_disk(&self) {
        if self.max_bytes() == 0 {
            return;
        }
        struct Found {
            key: String,
            size: i64,
            mtime: SystemTime,
        }
        let mut files = Vec::new();
        walk(&self.directory(), &mut |path, meta| {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if name.ends_with(".tmp") && mtime.elapsed().is_ok_and(|e| e > Duration::from_secs(3600)) {
                let _ = fs::remove_file(path); // left by a crash between the write and the rename
                return;
            }
            if name.len() != 64 {
                return;
            }
            // Subtract the 32-byte hash prefix so the total tracks content bytes.
            files.push(Found {
                key: name,
                size: (meta.len() as i64 - 32).max(0),
                mtime,
            });
        });
        // Oldest first, so the most recently used ends up in front.
        files.sort_by_key(|f| f.mtime);
        let mut g = self.lock();
        for f in files {
            // Warming runs alongside `put` at startup: a key already indexed must not get a second node.
            if g.entries.contains_key(&f.key) {
                continue;
            }
            g.push_front(&f.key, f.size);
            g.total_sz += f.size;
        }
    }

    /// Forgets every entry and deletes the directory's files.
    pub fn clear(&self) -> std::io::Result<()> {
        let dir = {
            let mut g = self.lock();
            g.reset();
            self.directory()
        };
        match fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        create_private_dir(&dir)
    }
}

fn walk(dir: &Path, f: &mut dyn FnMut(&Path, &fs::Metadata)) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        match e.metadata() {
            Ok(m) if m.is_dir() => walk(&p, f),
            Ok(m) => f(&p, &m),
            Err(_) => {}
        }
    }
}

pub(super) fn create_private_dir(p: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().recursive(true).mode(0o700).create(p)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(p)
    }
}

/// The OS cache root earlier versions kept these caches under (`os.UserCacheDir`).
pub(super) fn os_user_cache_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("LocalAppData").map(PathBuf::from)
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Caches"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CACHE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
    }
}

static DIRS: OnceLock<()> = OnceLock::new();

fn ensure_cache_dirs() {
    DIRS.get_or_init(|| {
        let base = bad_apple_appdir::cache();
        // Earlier versions kept these caches directly under the OS cache root.
        if let Some(old) = os_user_cache_dir() {
            bad_apple_appdir::move_into(&old.join(CACHE_DIR_NAME), &base.join(CACHE_DIR_NAME));
            bad_apple_appdir::move_into(&old.join(MV_CACHE_DIR_NAME), &base.join(MV_CACHE_DIR_NAME));
            bad_apple_appdir::move_into(&old.join(MV_DEC_DIR_NAME), &base.join(MV_DEC_DIR_NAME));
        }
        // Earlier versions kept decrypted music videos here; nothing reads them any more.
        let _ = fs::remove_dir_all(base.join(MV_DEC_DIR_NAME));
        for (cache, name) in [
            (segment_cache(), CACHE_DIR_NAME),
            (mv_segment_cache(), MV_CACHE_DIR_NAME),
        ] {
            let mut d = cache.dir.lock().unwrap_or_else(|e| e.into_inner());
            if d.is_none() {
                *d = Some(base.join(name));
            }
            let _ = create_private_dir(d.as_ref().expect("just set"));
        }
    });
}

static SEGMENT_CACHE: LazyLock<SegmentCache> = LazyLock::new(|| SegmentCache::new(CACHE_MAX_BYTES));
static MV_SEGMENT_CACHE: LazyLock<SegmentCache> = LazyLock::new(|| SegmentCache::new(DEFAULT_MV_CACHE_MAX_BYTES));

/// The process-wide cache for audio HLS segments.
pub fn segment_cache() -> &'static SegmentCache {
    &SEGMENT_CACHE
}

/// The process-wide cache for MV video HLS segments, kept apart so its size and enabled state tune independently.
pub fn mv_segment_cache() -> &'static SegmentCache {
    &MV_SEGMENT_CACHE
}

/// `GetCachedSegment`.
pub fn get_cached_segment(url: &str) -> Option<Vec<u8>> {
    segment_cache().get(url)
}

/// `PutCachedSegment`.
pub fn put_cached_segment(url: &str, data: &[u8]) {
    segment_cache().put(url, data);
}

/// `GetCachedMVSegment`.
pub fn get_cached_mv_segment(url: &str) -> Option<Vec<u8>> {
    mv_segment_cache().get(url)
}

/// `PutCachedMVSegment`.
pub fn put_cached_mv_segment(url: &str, data: &[u8]) {
    mv_segment_cache().put(url, data);
}

/// `WarmCache`: indexes the existing files in the background. Call once at startup.
pub fn warm_cache() {
    std::thread::spawn(|| segment_cache().warm_from_disk());
    std::thread::spawn(|| mv_segment_cache().warm_from_disk());
}

/// `SetMVCacheMaxBytes`: 0 disables; a negative would half-enable it, so it is clamped.
pub fn set_mv_cache_max_bytes(n: i64) {
    mv_segment_cache().set_max_bytes(n.max(0));
}

pub fn mv_cache_enabled() -> bool {
    mv_segment_cache().max_bytes() > 0
}

pub fn mv_cache_max_bytes() -> i64 {
    mv_segment_cache().max_bytes()
}

/// `MVCacheTotalBytes`: the on-disk usage of the MV segment cache.
pub fn mv_cache_total_bytes() -> i64 {
    mv_segment_cache().total_bytes()
}

/// Caps the audio segment cache (the "prewarmLimitMB" setting); 0 or less restores the default.
pub fn set_segment_cache_max_mb(mb: i64) {
    let n = if mb > 0 { mb << 20 } else { CACHE_MAX_BYTES };
    segment_cache().set_max_bytes(n);
    segment_cache().evict_if_needed();
}

/// `ClearSegmentCache`: deletes the audio segment cache files and resets the index; the MV and ALAC caches are left alone.
pub fn clear_segment_cache() -> std::io::Result<()> {
    segment_cache().clear()
}

/// Deletes the music-video cache files not written or replayed for `days` days (0 keeps everything) and reindexes.
pub fn expire_mv_cache(days: i64) {
    if days <= 0 {
        return;
    }
    let cache = mv_segment_cache();
    let old = Duration::from_secs(days as u64 * 86_400);
    let dir = {
        let mut g = cache.lock();
        g.reset();
        cache.directory()
    };
    walk(&dir, &mut |path, meta| {
        if meta.modified().is_ok_and(|m| m.elapsed().is_ok_and(|e| e > old)) {
            let _ = fs::remove_file(path);
        }
    });
    cache.warm_from_disk();
}

/// `ClearMVCache`: deletes the MV segment cache files and resets the index.
pub fn clear_mv_cache() -> std::io::Result<()> {
    mv_segment_cache().clear()
}
