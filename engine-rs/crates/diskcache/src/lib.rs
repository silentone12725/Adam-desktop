//! Disk cache for decrypted audio tracks (port of `engine/core/diskcache`), so that replaying a track
//! skips the HLS download and decryption pipeline entirely.
//!
//! Layout:
//!
//! ```text
//! {dir}/{assetID}-{qualifier}.m4a          committed entry
//! {dir}/{assetID}-{qualifier}.m4a.tmp      in-progress write (deleted on abort)
//! ```
//!
//! The qualifier is the codec name (aac, alac, atmos, ...), optionally suffixed with `_raw`. Names use
//! only alphanumerics, `-` and `_`. Eviction is size-based (LRU by mtime) and TTL-based, enforced lazily
//! after each successful write. Zero limits mean unlimited / no expiry.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

const DAY: Duration = Duration::from_secs(24 * 3600);
/// How old a `.tmp` file must be before it counts as orphaned. A live writer touches its file on every
/// write and a download is cut off after minutes, so nothing legitimate is anywhere near this old.
pub const STALE_TMP_AGE: Duration = Duration::from_secs(24 * 3600);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Opens a cache file the way POSIX does: any handle to it, ours included, may still be renamed or
/// deleted. Rust's std opens with `FILE_SHARE_DELETE` on Windows (Go's does not, hence its custom
/// `openShared`), so this is plain `OpenOptions` on every platform.
fn open_shared(path: &Path, opts: &OpenOptions) -> io::Result<File> {
    opts.open(path)
}

fn read_at(f: &File, buf: &mut [u8], off: u64) -> io::Result<usize> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_at(f, buf, off)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::FileExt::seek_read(f, buf, off)
    }
}

fn write_at(f: &File, buf: &[u8], off: u64) -> io::Result<usize> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::write_at(f, buf, off)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::FileExt::seek_write(f, buf, off)
    }
}

fn is_tmp(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().ends_with(".tmp")
}

/// The note beside an unfinished download that says how far it got and how to take it up again (see [`Partial`]).
const RESUME_SUFFIX: &str = ".resume";

fn is_resume(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().ends_with(RESUME_SUFFIX)
}

/// A resume note that was being written when the process ended (see [`StreamingPutWriter::checkpoint`]).
fn is_half_note(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().ends_with(".tmp.new")
}

/// An unfinished download that can be taken up again: its `.tmp` file holds `len` good bytes, and `state` is what the downloader
/// needs to carry on from there (opaque to the cache, one line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partial {
    pub len: u64,
    pub state: String,
}

/// Whether a flush error only says that this filesystem cannot flush at all (some FUSE, virtiofs, 9p and network mounts
/// answer EINVAL, ENOTSUP or ENOSYS). Anything else (EIO, ENOSPC, ...) is a real failure.
fn cannot_flush(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput)
}

/// Makes a finished temp file durable before the rename publishes its name. Where the filesystem cannot flush, refusing to
/// publish would mean no track is ever cached, so the file is published unflushed.
fn flush_for_publish(f: &File) -> io::Result<()> {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    match f.sync_all() {
        Err(e) if cannot_flush(&e) => {
            if !LOGGED.swap(true, Ordering::Relaxed) {
                eprintln!("[cache] this filesystem cannot flush files ({e}); caching without a flush");
            }
            Ok(())
        }
        r => r,
    }
}

/// Moves a finished temp file to its final name. Windows will not replace a file that something has
/// open (a replay being served from the same entry, say); there the entry already in place is kept and
/// the temp file dropped, since both were built for the same asset and quality and hold the same bytes.
fn commit_rename(tmp: &Path, fin: &Path) -> io::Result<()> {
    let r = fs::rename(tmp, fin);
    if r.is_err() && cfg!(windows) && fs::metadata(fin).is_ok_and(|m| m.is_file()) {
        let _ = fs::remove_file(tmp);
        return Ok(());
    }
    r
}

fn mtime_of(m: &fs::Metadata) -> SystemTime {
    m.modified().unwrap_or(SystemTime::UNIX_EPOCH)
}

fn age(m: &fs::Metadata) -> Duration {
    SystemTime::now().duration_since(mtime_of(m)).unwrap_or_default()
}

/// Refreshes `path`'s mtime, at most once an hour, so byte-range replays do not issue a utimes call
/// on every request.
fn touch_if_stale(path: &Path, m: &fs::Metadata) {
    if age(m) > Duration::from_secs(3600)
        && let Ok(f) = OpenOptions::new().write(true).open(path)
    {
        let _ = f.set_modified(SystemTime::now());
    }
}

/// The cache. Cloning shares it; it is safe for concurrent use.
#[derive(Clone)]
pub struct Cache(Arc<Inner>);

struct Inner {
    dir: PathBuf,
    /// 0 = unlimited.
    limit_bytes: AtomicI64,
    /// 0 = never expire.
    ttl_days: AtomicI64,
    // Eviction is requested after every commit; passes are coalesced so a burst of commits costs one
    // directory scan, not one per commit running concurrently.
    evicting: AtomicBool,
    evict_again: AtomicBool,
    /// Keys with a put in progress, so concurrent requests for one track do not both write temp files.
    in_flight: Mutex<HashSet<String>>,
    /// Puts started with `begin_streaming_put`, so concurrent range requests can be served from the
    /// in-progress writer (blocking at the byte level) instead of re-downloading from byte 0.
    streaming: Mutex<HashMap<String, Arc<StreamingPutWriter>>>,
}

impl Cache {
    /// A cache rooted at `dir`, creating it if necessary.
    pub fn new(dir: impl Into<PathBuf>) -> io::Result<Cache> {
        let dir = dir.into();
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&dir)?;
        Ok(Cache(Arc::new(Inner {
            dir,
            limit_bytes: AtomicI64::new(0),
            ttl_days: AtomicI64::new(0),
            evicting: AtomicBool::new(false),
            evict_again: AtomicBool::new(false),
            in_flight: Mutex::new(HashSet::new()),
            streaming: Mutex::new(HashMap::new()),
        })))
    }

    pub fn dir(&self) -> &Path {
        &self.0.dir
    }

    /// Updates the limits. Zero means unlimited / no expiry.
    pub fn set_config(&self, limit_mb: i64, ttl_days: i64) {
        self.0.limit_bytes.store(limit_mb * 1024 * 1024, Ordering::SeqCst);
        self.0.ttl_days.store(ttl_days, Ordering::SeqCst);
    }

    /// The size limit in bytes and the expiry in days (0 = unlimited / never).
    pub fn limits(&self) -> (i64, i64) {
        (
            self.0.limit_bytes.load(Ordering::SeqCst),
            self.0.ttl_days.load(Ordering::SeqCst),
        )
    }

    /// The file name for an entry; every character outside `[a-zA-Z0-9_-]` becomes `_`.
    pub fn filename(asset_id: &str, qualifier: &str) -> String {
        let safe = |s: &str| -> String {
            s.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect()
        };
        format!("{}-{}.m4a", safe(asset_id), safe(qualifier))
    }

    fn path_of(&self, asset_id: &str, qualifier: &str) -> PathBuf {
        self.0.dir.join(Cache::filename(asset_id, qualifier))
    }

    fn expired(&self, m: &fs::Metadata) -> bool {
        let ttl = self.0.ttl_days.load(Ordering::SeqCst);
        ttl > 0 && age(m) > DAY * ttl as u32
    }

    /// The on-disk path of a committed entry without opening it, or `None` on a miss or TTL expiry.
    pub fn path(&self, asset_id: &str, qualifier: &str) -> Option<PathBuf> {
        let path = self.path_of(asset_id, qualifier);
        let m = fs::metadata(&path).ok()?;
        if self.expired(&m) {
            let _ = fs::remove_file(&path);
            return None;
        }
        // A hit is a use: callers that open the file themselves (VLC, ServeContent) never go through
        // `get`, and without this their hottest tracks looked oldest to eviction.
        touch_if_stale(&path, &m);
        Some(path)
    }

    /// An open file for the cached track, or `None` on a miss (an expired entry is deleted and is a miss).
    pub fn get(&self, asset_id: &str, qualifier: &str) -> Option<File> {
        let path = self.path_of(asset_id, qualifier);
        let m = fs::metadata(&path).ok()?;
        if self.expired(&m) {
            let _ = fs::remove_file(&path);
            return None;
        }
        let f = open_shared(&path, OpenOptions::new().read(true)).ok()?;
        touch_if_stale(&path, &m);
        Some(f)
    }

    fn claim(&self, key: &str) -> bool {
        lock(&self.0.in_flight).insert(key.to_owned())
    }

    fn release(&self, key: &str) {
        lock(&self.0.in_flight).remove(key);
    }

    /// Opens a temp file for a cache write. `Ok(None)` when another writer already holds the key (the
    /// caller should skip caching).
    pub fn begin_put(&self, asset_id: &str, qualifier: &str) -> io::Result<Option<PutWriter>> {
        let key = Cache::filename(asset_id, qualifier);
        if !self.claim(&key) {
            return Ok(None);
        }
        let tmp = self.0.dir.join(format!("{key}.tmp"));
        let mut o = OpenOptions::new();
        o.create(true).write(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        // An earlier download's note describes the bytes this truncates: left behind, a later start would take up the wrong file.
        let _ = fs::remove_file(self.resume_path(&key));
        match open_shared(&tmp, &o) {
            Ok(file) => Ok(Some(PutWriter {
                file: Some(file),
                tmp,
                final_path: self.0.dir.join(&key),
                key,
                cache: self.clone(),
            })),
            Err(e) => {
                self.release(&key);
                Err(e)
            }
        }
    }

    /// Deletes one committed entry (no-op if absent). For ephemeral entries that must not persist.
    pub fn remove(&self, asset_id: &str, qualifier: &str) {
        let _ = fs::remove_file(self.path_of(asset_id, qualifier));
    }

    fn committed_entries(&self) -> Vec<(PathBuf, fs::Metadata)> {
        let Ok(rd) = fs::read_dir(&self.0.dir) else {
            return Vec::new();
        };
        rd.filter_map(Result::ok)
            .filter(|e| {
                let n = e.file_name();
                !is_tmp(&n) && !is_resume(&n) && !is_half_note(&n)
            })
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                (!m.is_dir()).then(|| (e.path(), m))
            })
            .collect()
    }

    /// Total size in bytes and file count of committed entries.
    pub fn stats(&self) -> (i64, usize) {
        let v = self.committed_entries();
        (v.iter().map(|(_, m)| m.len() as i64).sum(), v.len())
    }

    /// Deletes all committed entries (not temp files).
    pub fn clear(&self) -> io::Result<()> {
        fs::read_dir(&self.0.dir)?; // a missing directory is an error, as in Go
        for (p, _) in self.committed_entries() {
            let _ = fs::remove_file(p);
        }
        Ok(())
    }

    /// Removes `.tmp` files left by a crash or kill, with their resume notes; eviction skips them, so they would otherwise stay
    /// forever. A note whose file is gone goes too.
    fn sweep_stale_tmp(&self) {
        let Ok(rd) = fs::read_dir(&self.0.dir) else { return };
        for e in rd.filter_map(Result::ok) {
            let name = e.file_name();
            if is_tmp(&name) {
                let text = name.to_string_lossy();
                let Some(stem) = text.strip_suffix(".m4a.tmp") else {
                    continue;
                };
                let ours =
                    stem.contains('-') && stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
                // `metadata` of a directory entry does not follow links.
                if !ours || !e.metadata().is_ok_and(|m| m.is_file() && age(&m) > STALE_TMP_AGE) {
                    continue;
                }
                let key = format!("{stem}.m4a");
                // A writer that holds the key may be taking this very file up again.
                if !self.claim(&key) {
                    continue;
                }
                if fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_file() && age(&m) > STALE_TMP_AGE) {
                    let _ = fs::remove_file(e.path());
                    let _ = fs::remove_file(self.resume_path(&key));
                }
                self.release(&key);
            } else if is_resume(&name) {
                let tmp = self.0.dir.join(name.to_string_lossy().trim_end_matches(RESUME_SUFFIX));
                if !tmp.is_file() {
                    let _ = fs::remove_file(e.path());
                }
            } else if is_half_note(&name) && e.metadata().is_ok_and(|m| m.is_file() && age(&m) > STALE_TMP_AGE) {
                let _ = fs::remove_file(e.path());
            }
        }
    }

    /// Deletes the unfinished downloads that cannot be taken up again. For shutdown, once nothing can write any more, so an exit
    /// leaves nothing for the next start to sweep. Committed entries stay, and so does a download with a good resume note (its
    /// `.tmp` file holds at least the bytes the note says): that is what lets it carry on at the next start.
    pub fn remove_in_flight(&self) {
        let Ok(rd) = fs::read_dir(&self.0.dir) else { return };
        for e in rd.filter_map(Result::ok) {
            if e.metadata().is_ok_and(|m| m.is_dir()) {
                continue;
            }
            let name = e.file_name();
            if is_tmp(&name) {
                let key = name.to_string_lossy().trim_end_matches(".tmp").to_owned();
                if self.read_partial(&key).is_none() {
                    let _ = fs::remove_file(e.path());
                }
            } else if is_resume(&name) {
                let tmp = self.0.dir.join(name.to_string_lossy().trim_end_matches(RESUME_SUFFIX));
                if !tmp.is_file() {
                    let _ = fs::remove_file(e.path());
                }
            } else if is_half_note(&name) {
                let _ = fs::remove_file(e.path());
            }
        }
    }

    fn resume_path(&self, key: &str) -> PathBuf {
        self.0.dir.join(format!("{key}.tmp{RESUME_SUFFIX}"))
    }

    /// The unfinished download of `asset_id`/`qualifier`, when it can be taken up again. A note that does not match its file (the
    /// file is shorter than the note says, or the note is unreadable) is removed with the file.
    pub fn partial(&self, asset_id: &str, qualifier: &str) -> Option<Partial> {
        self.read_partial(&Cache::filename(asset_id, qualifier))
    }

    fn read_partial(&self, key: &str) -> Option<Partial> {
        let tmp = self.0.dir.join(format!("{key}.tmp"));
        let note = self.resume_path(key);
        let raw = fs::read_to_string(&note).ok()?;
        let good = (|| {
            let (len, state) = raw.split_once('\n')?;
            let len: u64 = len.trim().parse().ok()?;
            let m = fs::metadata(&tmp).ok()?;
            (m.is_file() && m.len() >= len && len > 0 && age(&m) <= STALE_TMP_AGE).then(|| Partial {
                len,
                state: state.trim_end().to_owned(),
            })
        })();
        if good.is_none() {
            let _ = fs::remove_file(&note);
            let _ = fs::remove_file(&tmp);
        }
        good
    }

    /// Removes the oldest entries (by mtime) until the total size is within the limit. No-op when no
    /// limit is set. Concurrent requests coalesce into at most one extra pass.
    pub fn evict(&self) {
        let i = &self.0;
        if i.evicting
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            i.evict_again.store(true, Ordering::SeqCst); // a pass is running; ask it to go round once more
            return;
        }
        self.sweep_stale_tmp();
        loop {
            self.evict_once();
            if i.evict_again.swap(false, Ordering::SeqCst) {
                continue;
            }
            i.evicting.store(false, Ordering::SeqCst);
            // A request that arrived between the check above and the release saw a pass running and
            // returned; take the slot back and go round for it, or that commit's eviction is lost.
            if !i.evict_again.load(Ordering::SeqCst)
                || i.evicting
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
            {
                return;
            }
        }
    }

    fn evict_once(&self) {
        let limit = self.0.limit_bytes.load(Ordering::SeqCst);
        if limit == 0 {
            return;
        }
        let mut files: Vec<(PathBuf, i64, SystemTime)> = self
            .committed_entries()
            .into_iter()
            .map(|(p, m)| (p, m.len() as i64, mtime_of(&m)))
            .collect();
        let mut total: i64 = files.iter().map(|f| f.1).sum();
        if total <= limit {
            return;
        }
        files.sort_by_key(|f| f.2); // oldest first
        for (p, size, _) in files {
            if total <= limit {
                break;
            }
            let _ = fs::remove_file(p);
            total -= size;
        }
    }

    /// Removes all entries older than the configured TTL. No-op when the TTL is zero.
    pub fn evict_expired(&self) {
        if self.0.ttl_days.load(Ordering::SeqCst) == 0 {
            return;
        }
        for (p, m) in self.committed_entries() {
            if self.expired(&m) {
                let _ = fs::remove_file(p);
            }
        }
    }

    fn evict_in_background(&self) {
        let c = self.clone();
        std::thread::spawn(move || c.evict()); // async so it does not block the streaming response
    }

    // ── Streaming put ─────────────────────────────────────────────────────────────────────────────

    /// Opens a temp file with read/write access so concurrent readers can read while the writer
    /// appends. `Ok(None)` if another writer already holds the key.
    pub fn begin_streaming_put(&self, asset_id: &str, qualifier: &str) -> io::Result<Option<Arc<StreamingPutWriter>>> {
        let key = Cache::filename(asset_id, qualifier);
        if !self.claim(&key) {
            return Ok(None);
        }
        let tmp = self.0.dir.join(format!("{key}.tmp"));
        // A download that was cut off and left a good note is taken up where it stopped: the file keeps the bytes the note vouches
        // for, readers can have them at once, and the writer carries on after them. Anything else starts from nothing.
        let partial = self.read_partial(&key);
        let mut o = OpenOptions::new();
        o.create(true).read(true).write(true);
        if partial.is_none() {
            o.truncate(true);
            let _ = fs::remove_file(self.resume_path(&key));
        }
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let opened = open_shared(&tmp, &o).and_then(|mut f| {
            if let Some(p) = &partial {
                // The file may hold more than the note vouches for (a fragment cut in half): the rest goes.
                f.set_len(p.len)?;
                io::Seek::seek(&mut f, io::SeekFrom::Start(p.len))?;
            }
            Ok(f)
        });
        let file = match opened {
            Ok(f) => f,
            Err(e) => {
                self.release(&key);
                return Err(e);
            }
        };
        let sw = Arc::new(StreamingPutWriter::new(
            file,
            tmp,
            self.0.dir.join(&key),
            key.clone(),
            self.clone(),
            false,
        ));
        if let Some(p) = partial {
            lock(&sw.st).written = p.len as i64;
            *lock(&sw.resumed) = Some(p.state);
        }
        lock(&self.0.streaming).insert(key, sw.clone());
        Ok(Some(sw))
    }

    /// The in-progress writer for the asset, if any, from which `new_reader_at` can serve range
    /// requests while the download runs.
    pub fn get_streaming(&self, asset_id: &str, qualifier: &str) -> Option<Arc<StreamingPutWriter>> {
        lock(&self.0.streaming)
            .get(&Cache::filename(asset_id, qualifier))
            .cloned()
    }

    /// Wraps an already-committed entry as a finished writer so it can be served through the same
    /// byte-level read path as an in-progress write. Call `release` when done; never `commit` or `discard`.
    pub fn new_from_committed(&self, asset_id: &str, qualifier: &str) -> io::Result<Arc<StreamingPutWriter>> {
        let path = self.path_of(asset_id, qualifier);
        let f = open_shared(&path, OpenOptions::new().read(true))?;
        let size = f.metadata()?.len() as i64;
        let sw = StreamingPutWriter::new(
            f,
            path.clone(),
            path,
            Cache::filename(asset_id, qualifier),
            self.clone(),
            true,
        );
        lock(&sw.st).written = size;
        Ok(Arc::new(sw))
    }
}

/// The handle from [`Cache::begin_put`]. Write to it, then `commit` or `discard`. Dropping it without
/// either discards.
pub struct PutWriter {
    file: Option<File>,
    tmp: PathBuf,
    final_path: PathBuf,
    key: String,
    cache: Cache,
}

impl PutWriter {
    /// Flushes and closes the temp file and renames it to its final path, then triggers eviction.
    pub fn commit(mut self) -> io::Result<()> {
        // Flush before the rename publishes the name: after a crash or power loss a committed entry
        // must not be a truncated file that `get` would trust.
        let f = self.file.take().expect("put writer already finished");
        let mut res = flush_for_publish(&f);
        drop(f);
        // Rename BEFORE releasing the in-flight marker: once it is gone, a new put may truncate the
        // same .tmp path, which would truncate this file just before it becomes the committed entry.
        if res.is_ok() {
            res = commit_rename(&self.tmp, &self.final_path);
        }
        if res.is_err() {
            let _ = fs::remove_file(&self.tmp);
        }
        self.cache.release(&self.key);
        if res.is_ok() {
            self.cache.evict_in_background();
        }
        res
    }

    /// Closes and deletes the temp file without committing, freeing the key.
    pub fn discard(mut self) {
        self.abandon();
    }

    fn abandon(&mut self) {
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.tmp);
            self.cache.release(&self.key);
        }
    }

    pub fn tmp_path(&self) -> &Path {
        &self.tmp
    }
}

impl Write for PutWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.as_mut().expect("put writer already finished").write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), Write::flush)
    }
}

impl Drop for PutWriter {
    fn drop(&mut self) {
        self.abandon();
    }
}

/// Returned by `commit` when the writer already finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamingFinished;

impl std::fmt::Display for StreamingFinished {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("diskcache: streaming put already finished")
    }
}

impl std::error::Error for StreamingFinished {}

/// Returned by a read after `abort`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReaderAborted;

impl std::fmt::Display for ReaderAborted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("streaming reader aborted")
    }
}

impl std::error::Error for ReaderAborted {}

#[derive(Clone)]
struct WriteErr {
    kind: io::ErrorKind,
    msg: String,
}

impl WriteErr {
    fn to_io(&self) -> io::Error {
        io::Error::new(self.kind, self.msg.clone())
    }
}

#[derive(Default)]
struct StState {
    written: i64,
    /// Set by commit or discard.
    done: bool,
    /// Set when the download was discarded (or the final rename failed).
    write_err: Option<WriteErr>,
    /// Commit or discard has run; a second call must not touch the key again.
    finished: bool,
    /// The first write that failed: what was written after it cannot be trusted, so nothing more is accepted and the
    /// file is never published.
    producer_err: Option<WriteErr>,
}

/// Writes to a temp file while [`StreamingReader`]s read from it concurrently. Readers block when they
/// catch up to the writer and wake as soon as more bytes arrive.
pub struct StreamingPutWriter {
    /// `None` once every reference is gone (the writer finished and its readers left).
    file: Mutex<Option<Arc<File>>>,
    /// The state of the download this writer took up (`Some` when it did), for the downloader to carry on from.
    resumed: Mutex<Option<String>>,
    name: PathBuf,
    final_path: PathBuf,
    key: String,
    cache: Cache,
    st: Mutex<StState>,
    cond: Condvar,
    /// 1 (writer) + N readers; the file closes when it hits 0.
    refs: AtomicI32,
}

impl StreamingPutWriter {
    fn new(
        file: File,
        name: PathBuf,
        final_path: PathBuf,
        key: String,
        cache: Cache,
        done: bool,
    ) -> StreamingPutWriter {
        StreamingPutWriter {
            file: Mutex::new(Some(Arc::new(file))),
            resumed: Mutex::new(None),
            name,
            final_path,
            key,
            cache,
            st: Mutex::new(StState {
                done,
                // A committed entry wrapped for reading has nothing to commit or discard: its file is the real one.
                finished: done,
                ..StState::default()
            }),
            cond: Condvar::new(),
            refs: AtomicI32::new(1),
        }
    }

    /// Appends to the temp file and wakes blocked readers.
    pub fn write(&self, p: &[u8]) -> io::Result<usize> {
        let f = lock(&self.file)
            .clone()
            .ok_or_else(|| io::Error::other("file already closed"))?;
        // Positional, never through the handle's cursor: on Windows a positional read (`seek_read`, which the streaming
        // readers use on this same handle) moves that cursor, and an append through it would land at the reader's
        // offset and overwrite or skip bytes of the file.
        let at = {
            let st = lock(&self.st);
            if let Some(e) = &st.producer_err {
                return Err(e.to_io());
            }
            st.written as u64
        };
        let n = match write_at(&f, p, at) {
            Ok(n) => n,
            Err(e) => {
                if e.kind() != io::ErrorKind::Interrupted {
                    lock(&self.st).producer_err = Some(WriteErr {
                        kind: e.kind(),
                        msg: e.to_string(),
                    });
                }
                return Err(e);
            }
        };
        if n > 0 {
            lock(&self.st).written += n as i64;
            self.cond.notify_all();
        }
        Ok(n)
    }

    /// Whether production ended, successfully or not.
    pub fn ended(&self) -> bool {
        lock(&self.st).done
    }

    /// Bytes written so far.
    pub fn written(&self) -> i64 {
        lock(&self.st).written
    }

    /// The state of the cut-off download this writer took up, `None` for a download that started from nothing.
    pub fn resume_state(&self) -> Option<String> {
        lock(&self.resumed).clone()
    }

    /// Makes what has been written so far something a later start can take up: the file is synced, then a note says how many
    /// bytes are good and what `state` (one line) the downloader needs to carry on from there. Call it only at a point where the
    /// written bytes end at a boundary the state describes.
    pub fn checkpoint(&self, state: &str) -> io::Result<()> {
        let f = lock(&self.file)
            .clone()
            .ok_or_else(|| io::Error::other("file already closed"))?;
        f.sync_all()?;
        let len = self.written();
        let note = self.cache.resume_path(&self.key);
        let tmp = note.with_extension("new");
        let mut o = OpenOptions::new();
        o.create(true).write(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut n = open_shared(&tmp, &o)?;
        n.write_all(format!("{len}\n{}", state.replace('\n', " ")).as_bytes())?;
        n.sync_all()?;
        drop(n);
        fs::rename(&tmp, &note).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }

    /// The download failed or was stopped, but it can be taken up again: readers are told it failed and the key is freed as for
    /// `discard`, yet the file and its note stay for the next [`Cache::begin_streaming_put`]. With no note (no checkpoint was
    /// reached) this is `discard`. Exactly once, like `commit` and `discard`.
    pub fn keep_partial(&self) {
        if !self.cache.resume_path(&self.key).is_file() {
            self.discard();
            return;
        }
        if !self.claim_finish() {
            return;
        }
        if let Some(f) = lock(&self.file).clone() {
            let _ = f.sync_all();
        }
        lock(&self.cache.0.streaming).remove(&self.key);
        self.cache.release(&self.key);
        {
            let mut st = lock(&self.st);
            st.done = true;
            st.write_err = Some(WriteErr {
                kind: io::ErrorKind::Other,
                msg: "streaming cache download was cut off; it can be taken up again".into(),
            });
        }
        self.cond.notify_all();
        self.dec_ref();
    }

    fn dec_ref(&self) {
        if self.refs.fetch_sub(1, Ordering::SeqCst) == 1 {
            lock(&self.file).take();
        }
    }

    /// Takes a reference unless the file has already been closed. A caller that looked the writer up
    /// before the commit can reach it after that, and handing out a reader on a closed file would make
    /// every read fail.
    fn acquire_ref(&self) -> bool {
        let mut n = self.refs.load(Ordering::SeqCst);
        loop {
            if n <= 0 {
                return false;
            }
            match self.refs.compare_exchange(n, n + 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return true,
                Err(cur) => n = cur,
            }
        }
    }

    /// Whether this call owns the writer's single terminal transition.
    fn claim_finish(&self) -> bool {
        let mut st = lock(&self.st);
        if st.finished {
            return false;
        }
        st.finished = true;
        true
    }

    /// Renames the temp file to its final path and tells all readers writing is done. Exactly once,
    /// after all writes succeeded; a second call returns [`StreamingFinished`].
    pub fn commit(&self) -> Result<(), CommitError> {
        if !self.claim_finish() {
            return Err(CommitError::Finished(StreamingFinished));
        }
        // Flush before the rename publishes the name. A failed flush or rename only means the file is not cached; readers
        // already hold every byte. A failed write is different: the bytes are not all there, and readers are told.
        let read_err = lock(&self.st).producer_err.clone();
        let mut err = match &read_err {
            Some(e) => Err(e.to_io()),
            None => {
                let f = lock(&self.file).clone();
                f.as_ref().map_or(Ok(()), |f| flush_for_publish(f))
            }
        };
        if err.is_ok() {
            err = commit_rename(&self.name, &self.final_path);
        }
        // Rename BEFORE releasing the in-flight and streaming markers (see `PutWriter::commit`). Readers
        // keep working across the rename: they hold the open descriptor.
        if err.is_err() {
            let _ = fs::remove_file(&self.name);
        }
        let _ = fs::remove_file(self.cache.resume_path(&self.key)); // finished: nothing left to take up
        // Out of the streaming map first: once the key is released a new writer may register under it, and removing by key
        // afterwards would drop that one instead.
        lock(&self.cache.0.streaming).remove(&self.key);
        self.cache.release(&self.key);
        {
            let mut st = lock(&self.st);
            st.done = true;
            st.write_err = read_err;
        }
        self.cond.notify_all();
        self.dec_ref();
        match err {
            Err(e) => Err(CommitError::Io(e)),
            Ok(()) => {
                self.cache.evict_in_background();
                Ok(())
            }
        }
    }

    /// Deletes the temp file and tells readers it failed. Exactly once when writing fails or is
    /// abandoned; later calls do nothing.
    pub fn discard(&self) {
        if !self.claim_finish() {
            return;
        }
        let _ = fs::remove_file(&self.name);
        let _ = fs::remove_file(self.cache.resume_path(&self.key));
        // Out of the streaming map first: once the key is released a new writer may register under it, and removing by key
        // afterwards would drop that one instead.
        lock(&self.cache.0.streaming).remove(&self.key);
        self.cache.release(&self.key);
        {
            let mut st = lock(&self.st);
            st.done = true;
            st.write_err = Some(st.producer_err.clone().unwrap_or_else(|| WriteErr {
                kind: io::ErrorKind::Other,
                msg: "streaming cache download failed or was abandoned".into(),
            }));
        }
        self.cond.notify_all();
        self.dec_ref();
    }

    /// Releases the writer's own reference without touching the file on disk: the counterpart of
    /// `commit`/`discard` for a writer from [`Cache::new_from_committed`].
    pub fn release(&self) {
        self.dec_ref();
    }

    pub fn new_reader(self: &Arc<Self>) -> StreamingReader {
        self.new_reader_at(0)
    }

    /// A reader beginning at `offset` bytes into the file. Reads block when it catches up to the writer.
    /// When the file is already closed it serves the committed entry from a fresh descriptor or, if the
    /// download was discarded, a reader that reports [`ReaderAborted`] instead of failing on a closed file.
    pub fn new_reader_at(self: &Arc<Self>, offset: i64) -> StreamingReader {
        if self.acquire_ref() {
            return StreamingReader::new(self.clone(), offset, false);
        }
        if let Ok(f) = open_shared(&self.final_path, OpenOptions::new().read(true))
            && let Ok(m) = f.metadata()
        {
            let alt = StreamingPutWriter::new(
                f,
                self.name.clone(),
                self.final_path.clone(),
                self.key.clone(),
                self.cache.clone(),
                true,
            );
            lock(&alt.st).written = m.len() as i64;
            return StreamingReader::new(Arc::new(alt), offset, false); // the reader owns the only reference
        }
        let r = StreamingReader::new(self.clone(), offset, true);
        r.aborted.store(true, Ordering::SeqCst);
        r
    }

    /// Like `new_reader`, but `None` once the writer has committed or discarded: the temp file may
    /// already be closed or renamed.
    pub fn new_reader_if_active(self: &Arc<Self>) -> Option<StreamingReader> {
        let st = lock(&self.st);
        if st.done || !self.acquire_ref() {
            return None;
        }
        drop(st);
        Some(StreamingReader::new(self.clone(), 0, false))
    }
}

/// The error from [`StreamingPutWriter::commit`].
#[derive(Debug)]
pub enum CommitError {
    Finished(StreamingFinished),
    Io(io::Error),
}

impl std::fmt::Display for CommitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommitError::Finished(e) => e.fmt(f),
            CommitError::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for CommitError {}

/// A `Read + Seek` over a [`StreamingPutWriter`]'s file that blocks when it has consumed everything
/// written so far and resumes when the writer adds more. It reaches EOF after the writer commits and all
/// bytes are read, and fails if the writer was discarded.
pub struct StreamingReader {
    sw: Arc<StreamingPutWriter>,
    pos: i64,
    aborted: Arc<AtomicBool>,
    /// Holds no reference (the file was gone): closing releases nothing.
    no_ref: bool,
    closed: AtomicBool,
    /// Asked while waiting for the writer: true ends the read, as an abort does.
    gone: Option<Box<dyn Fn() -> bool + Send + Sync>>,
}

/// Cloneable handle that aborts one [`StreamingReader`] from another thread.
#[derive(Clone)]
pub struct AbortHandle {
    sw: Arc<StreamingPutWriter>,
    aborted: Arc<AtomicBool>,
}

impl AbortHandle {
    /// Unblocks any pending read; later reads return [`ReaderAborted`].
    pub fn abort(&self) {
        let _g = lock(&self.sw.st);
        self.aborted.store(true, Ordering::SeqCst);
        drop(_g);
        self.sw.cond.notify_all();
    }
}

impl StreamingReader {
    fn new(sw: Arc<StreamingPutWriter>, pos: i64, no_ref: bool) -> StreamingReader {
        StreamingReader {
            sw,
            pos,
            aborted: Arc::new(AtomicBool::new(false)),
            no_ref,
            closed: AtomicBool::new(false),
            gone: None,
        }
    }

    /// A read waiting for the writer also ends once `gone` says nobody wants the bytes: a client that left would
    /// otherwise keep its thread until the download moved.
    pub fn stop_when(mut self, gone: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.gone = Some(Box::new(gone));
        self
    }

    pub fn abort_handle(&self) -> AbortHandle {
        AbortHandle {
            sw: self.sw.clone(),
            aborted: self.aborted.clone(),
        }
    }

    /// Unblocks any pending read; later reads return [`ReaderAborted`].
    pub fn abort(&self) {
        self.abort_handle().abort();
    }

    /// The final length once the writer has committed, else -1.
    pub fn size(&self) -> i64 {
        let st = lock(&self.sw.st);
        if st.done && st.write_err.is_none() {
            st.written
        } else {
            -1
        }
    }

    /// Releases the reader's reference to the underlying file exactly once. Repeated calls are safe;
    /// dropping the reader closes it too.
    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) && !self.no_ref {
            self.sw.dec_ref();
        }
    }
}

impl Drop for StreamingReader {
    fn drop(&mut self) {
        self.close();
    }
}

impl Read for StreamingReader {
    fn read(&mut self, p: &mut [u8]) -> io::Result<usize> {
        let sw = &self.sw;
        let mut st = lock(&sw.st);
        while self.pos >= st.written && !st.done && !self.aborted.load(Ordering::SeqCst) {
            st = match &self.gone {
                None => sw.cond.wait(st).unwrap_or_else(|e| e.into_inner()),
                Some(gone) if gone() => return Err(io::Error::other(ReaderAborted)),
                Some(_) => {
                    sw.cond
                        .wait_timeout(st, std::time::Duration::from_millis(200))
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                }
            };
        }
        if self.aborted.load(Ordering::SeqCst) {
            return Err(io::Error::other(ReaderAborted));
        }
        let avail = st.written - self.pos;
        let done = st.done;
        let werr = st.write_err.clone();
        drop(st);

        if avail <= 0 && done {
            return match werr {
                Some(e) => Err(e.to_io()),
                None => Ok(0),
            };
        }
        // avail > 0: the bytes are in the file at offset `pos`.
        let want = (avail as u64).min(p.len() as u64) as usize;
        let f = lock(&sw.file)
            .clone()
            .ok_or_else(|| io::Error::other("file already closed"))?;
        // A positional read is safe concurrently with the writer's appends.
        let n = read_at(&f, &mut p[..want], self.pos as u64)?;
        self.pos += n as i64;
        Ok(n)
    }
}

impl Seek for StreamingReader {
    /// Repositions the reader. Seeking past the written length is allowed; the next read blocks until
    /// the writer reaches that offset. Only `Start` and `Current` are supported.
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let off = match to {
            SeekFrom::Start(o) => o as i64,
            SeekFrom::Current(d) => self.pos + d,
            SeekFrom::End(_) => {
                return Err(io::Error::other(
                    "diskcache: StreamingReader supports SeekStart/SeekCurrent only",
                ));
            }
        };
        if off < 0 {
            return Err(io::Error::other("diskcache: negative seek offset"));
        }
        self.pos = off;
        Ok(off as u64)
    }
}

#[cfg(test)]
mod tests;
