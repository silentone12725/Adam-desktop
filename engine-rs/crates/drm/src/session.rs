//! `session.go` and `logout_files.go`: the persisted session state in the DRM base directory, and the sign-out that
//! removes it durably.
//!
//! The manager owns the `mpl_db/` directory, `STOREFRONT_ID`, `MUSIC_TOKEN`, `drm-state` and the sign-out marker files.
//! Live authenticated state belongs to the backend and the credentials to the auth coordinator.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use bad_apple_core::context::Context;

use crate::deviceid::DEVICE_ID_FILE;

/// A session counts as valid for this long after the last successful DRM operation.
pub const SESSION_VALIDITY_TTL: Duration = Duration::from_secs(4 * 3600);

/// How much a sign-out removes. A sign-out (account) removes the Apple account and keeps the device identity, as
/// Apple's own apps do; "Forget This Device" (device) removes the device identity too, so Apple treats the next
/// sign-in as a new device and asks for a verification code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogoutScope {
    None,
    Account,
    Device,
}

impl LogoutScope {
    pub fn as_str(self) -> &'static str {
        match self {
            LogoutScope::Account => "account",
            LogoutScope::Device => "device",
            LogoutScope::None => "none",
        }
    }
}

/// A marker exists, so it asks for at least an account sign-out: anything other than "device" (the old code's "1",
/// empty, unreadable) is an account sign-out, so recovery never removes device files nobody asked to remove.
fn parse_scope(b: &[u8]) -> LogoutScope {
    if String::from_utf8_lossy(b).trim_matches(char::is_whitespace) == "device" {
        LogoutScope::Device
    } else {
        LogoutScope::Account
    }
}

const LOGOUT_MARKER_NAME: &str = "logout-pending";

/// `^logout-pending\.backstop-[0-9a-f]{32}$`: the files the Electron main process writes when it could not reach the
/// engine during a sign-out, one uniquely named file per request.
fn is_backstop(name: &str) -> bool {
    name.strip_prefix("logout-pending.backstop-")
        .is_some_and(is_lower_hex32)
}

/// The uncommitted `.tmp` of a backstop: not a request.
fn is_backstop_tmp(name: &str) -> bool {
    name.strip_suffix(".tmp").is_some_and(is_backstop)
}

fn is_lower_hex32(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// How old an uncommitted backstop `.tmp` must be before a completed cleanup removes it: a younger one may belong to a
/// write still in progress.
const STALE_TMP_AGE: Duration = Duration::from_secs(5 * 60);

/// Every sign-out request found on disk: the engine's own marker and the main process's backstops, merged.
struct PendingLogout {
    scope: LogoutScope,
    files: Vec<PathBuf>,
}

impl PendingLogout {
    fn any(&self) -> bool {
        !self.files.is_empty()
    }
}

/// FairPlay's key store files in `dir`, which it names by a 40-digit upper-case hex hash.
fn fair_play_key_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<(String, bool)> = rd
        .flatten()
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                e.file_type().map(|t| t.is_dir()).unwrap_or(false),
            )
        })
        .collect();
    names.sort();
    names
        .into_iter()
        .filter(|(n, dir_)| !dir_ && n.len() == 40 && n.bytes().all(|c| matches!(c, b'0'..=b'9' | b'A'..=b'F')))
        .map(|(n, _)| dir.join(n))
        .collect()
}

type PathFn = Arc<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;
type WriteFn = Arc<dyn Fn(&Path, &[u8]) -> io::Result<()> + Send + Sync>;

/// The filesystem operations sign-out depends on, replaceable in tests to force failures.
#[derive(Clone)]
pub struct FileHooks {
    pub write_marker: WriteFn,
    pub remove_all: PathFn,
    pub sync_dir: PathFn,
}

impl Default for FileHooks {
    fn default() -> FileHooks {
        FileHooks {
            write_marker: Arc::new(write_durable),
            remove_all: Arc::new(remove_all),
            sync_dir: Arc::new(sync_directory),
        }
    }
}

/// `os.RemoveAll`: a missing path is not an error.
fn remove_all(p: &Path) -> io::Result<()> {
    match fs::symlink_metadata(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.is_dir() => fs::remove_dir_all(p),
        Ok(_) => fs::remove_file(p),
    }
}

/// Writes `data` to `path` so it survives a crash: a temp file, fsync, rename, then a directory fsync. Nothing is
/// visible at `path` until the rename.
fn write_durable(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let r = (|| {
        let mut o = fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o.open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if let Err(e) = r {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    sync_directory(path.parent().unwrap_or(Path::new(".")))
}

/// Makes renames and removals in `dir` durable. Windows cannot fsync a directory, so there directory-entry durability
/// is not guaranteed.
fn sync_directory(dir: &Path) -> io::Result<()> {
    if cfg!(windows) {
        return Ok(());
    }
    fs::File::open(dir)?.sync_all()
}

/// The engine's source for DRM session state: files in the base directory and the behavioural validity clock.
pub struct SessionManager {
    base_dir: PathBuf,
    inner: Mutex<Inner>,
}

type WebSession = Arc<dyn Fn() -> (String, String) + Send + Sync>;

#[derive(Default)]
struct Inner {
    /// Supplies the media-user-token (and storefront, when known) the web player handed to the engine. It stands in
    /// for the credential files an old login wrote.
    web_session: Option<WebSession>,
    last_success: Option<SystemTime>,
    hooks: Option<FileHooks>,
    /// Sign-out files removed but the directory sync failed.
    unsynced: bool,
}

/// What `IsSessionValid` asks of the backend for a live check.
pub trait AccountProbe {
    fn get_account(&self, ctx: &Context) -> anyhow::Result<()>;
}

/// Cached account identifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub storefront_id: String,
    pub music_token: String,
}

impl SessionManager {
    pub fn new(base_dir: &Path) -> SessionManager {
        SessionManager {
            base_dir: base_dir.to_path_buf(),
            inner: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Registers where the web player's media-user-token comes from. The function must be cheap and must not call back
    /// into the manager.
    pub fn set_web_session(&self, f: impl Fn() -> (String, String) + Send + Sync + 'static) {
        self.lock().web_session = Some(Arc::new(f));
    }

    fn web(&self) -> (String, String) {
        let f = self.lock().web_session.clone();
        f.map_or_else(Default::default, |f| f())
    }

    /// Replaces the sign-out file operations (tests).
    pub fn set_hooks(&self, hooks: FileHooks) {
        self.lock().hooks = Some(hooks);
    }

    fn hooks(&self) -> FileHooks {
        self.lock().hooks.clone().unwrap_or_default()
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    /// `HasSession`: whether an Apple account is signed in, by the session-ready marker written after a successful
    /// FairPlay init. A web-player token alone is not a session. A pending sign-out means no session: it is about to be
    /// removed and must not be used meanwhile.
    pub fn has_session(&self) -> bool {
        if fs::metadata(self.base_dir.join("session-ready")).is_err() {
            return false;
        }
        !self.has_pending()
    }

    /// `RecordSuccess`: the timestamp of a successful DRM operation, the behavioural signal behind a valid session.
    pub fn record_success(&self) {
        self.lock().last_success = Some(SystemTime::now());
    }

    /// `IsSessionValid`: whether the session appears usable. Filesystem prerequisites first, then a successful
    /// operation within [`SESSION_VALIDITY_TTL`], else a live check through `probe` (`None` skips it).
    pub fn is_session_valid(&self, ctx: &Context, probe: Option<&dyn AccountProbe>) -> bool {
        if !self.has_session() || self.read_storefront_id().is_empty() || self.read_music_token().is_empty() {
            return false;
        }
        let last = self.lock().last_success;
        if let Some(t) = last
            && t.elapsed().is_ok_and(|e| e < SESSION_VALIDITY_TTL)
        {
            return true;
        }
        let Some(probe) = probe else { return false };
        if probe.get_account(ctx).is_ok() {
            self.record_success();
            return true;
        }
        false
    }

    /// `SignInPausedUntil`: when sign-ins resume; `None` means they are not paused.
    pub fn sign_in_paused_until(&self) -> Option<time::OffsetDateTime> {
        crate::signin::PauseFile::new(&self.base_dir).paused_until(time::OffsetDateTime::now_utc())
    }

    /// `NoteSignInOutcome`: records how a sign-in ended (only rejections count).
    pub fn note_sign_in_outcome(&self, success: bool, f: &crate::signin::SignInFailure) {
        crate::signin::PauseFile::new(&self.base_dir).note_outcome(success, f, time::OffsetDateTime::now_utc());
    }

    /// `SessionInfo`: the cached storefront ID and music token; `None` if either is missing or empty.
    pub fn session_info(&self) -> Option<SessionInfo> {
        let (sf, mt) = (self.read_storefront_id(), self.read_music_token());
        (!sf.is_empty() && !mt.is_empty()).then_some(SessionInfo {
            storefront_id: sf,
            music_token: mt,
        })
    }

    /// `ClearSession`: signs out the account on disk in one complete pass: records the request, removes the account
    /// files (and the device files if a pending request asks for that) and then the request itself. The device identity
    /// stays. An error keeps the request, and the next pass finishes it. The backend must be stopped first.
    pub fn clear_session(&self) -> io::Result<()> {
        self.mark_logout_pending(LogoutScope::Account)?;
        self.run_pending_pass()
    }

    /// `CompletePendingLogout`: finishes every sign-out request left on disk with the scope it asked for. It errors
    /// while any request remains; callers must not start or reuse a session then.
    pub fn complete_pending_logout(&self) -> io::Result<()> {
        if !self.has_pending() {
            return Ok(());
        }
        eprintln!("[drm] completing a pending sign-out");
        self.run_pending_pass()
    }

    pub fn state_file_path(&self) -> PathBuf {
        self.base_dir.join("drm-state")
    }

    pub fn two_fa_file_path(&self) -> PathBuf {
        self.base_dir.join("2fa.txt")
    }

    /// `ReadStorefrontID`: `STOREFRONT_ID`, else what the web player gave.
    pub fn read_storefront_id(&self) -> String {
        let sf = read_file(&self.base_dir.join("STOREFRONT_ID"));
        if !sf.is_empty() { sf } else { self.web().1 }
    }

    /// `ReadMusicToken`: a fresh read of `MUSIC_TOKEN` every call (the wrapper may refresh it), else the web token.
    pub fn read_music_token(&self) -> String {
        let t = read_file(&self.base_dir.join("MUSIC_TOKEN"));
        if !t.is_empty() { t } else { self.web().0 }
    }

    // ── sign-out requests ──

    /// The sign-out requests on disk, read each time so a request written by another process is seen by the next caller.
    fn pending(&self) -> io::Result<PendingLogout> {
        let mut p = PendingLogout {
            scope: LogoutScope::None,
            files: Vec::new(),
        };
        let rd = match fs::read_dir(&self.base_dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(p),
            Err(e) => return Err(e),
        };
        let mut entries: Vec<_> = rd.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir || (name != LOGOUT_MARKER_NAME && !is_backstop(&name)) {
                continue;
            }
            let path = self.base_dir.join(&name);
            let b = fs::read(&path).unwrap_or_default(); // unreadable: still a request, at least an account sign-out
            p.scope = p.scope.max(parse_scope(&b));
            p.files.push(path);
        }
        Ok(p)
    }

    /// The merged scope of the requests on disk and whether there are any (tests).
    #[cfg(test)]
    pub(crate) fn pending_for_test(&self) -> (LogoutScope, bool) {
        let p = self.pending().map(|p| (p.scope, p.any()));
        p.unwrap_or((LogoutScope::None, true))
    }

    /// Whether any sign-out request is on disk. A read error counts as pending: no session may be used while that is
    /// unknown.
    pub(crate) fn has_pending(&self) -> bool {
        if self.lock().unsynced {
            return true;
        }
        self.pending().map(|p| p.any()).unwrap_or(true)
    }

    /// `MarkLogoutPending`: durably records a sign-out request before anything is stopped or deleted, merged with an
    /// engine marker that is already there (device wins). An error means nothing was recorded.
    pub fn mark_logout_pending(&self, scope: LogoutScope) -> io::Result<()> {
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&self.base_dir)?;
        let path = self.base_dir.join(LOGOUT_MARKER_NAME);
        let scope = match fs::read(&path) {
            Ok(b) => scope.max(parse_scope(&b)),
            Err(_) => scope,
        };
        (self.hooks().write_marker)(&path, scope.as_str().as_bytes())
    }

    /// The Apple account: the login database, tokens, the session marker and FairPlay's per-account keybags.
    fn account_files(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = [
            "mpl_db",
            "STOREFRONT_ID",
            "MUSIC_TOKEN",
            "drm-state",
            "session-ready",
            "2fa.txt",
        ]
        .iter()
        .map(|n| self.base_dir.join(n))
        .collect();
        paths.extend(fair_play_key_files(&self.base_dir));
        paths
    }

    /// The device identity Apple recognises the machine by; only "Forget This Device" removes it.
    pub fn device_files(&self) -> Vec<PathBuf> {
        [DEVICE_ID_FILE, "adi.pb", "IC-Info.sids", "fsi.pdat"]
            .iter()
            .map(|n| self.base_dir.join(n))
            .collect()
    }

    /// Removes the files of a scope. Every file is tried; the first error is returned. Deleting is idempotent.
    fn delete_scope(&self, scope: LogoutScope) -> io::Result<()> {
        let mut paths = self.account_files();
        if scope == LogoutScope::Device {
            paths.extend(self.device_files());
        }
        let remove = self.hooks().remove_all;
        let mut first: Option<io::Error> = None;
        for p in paths {
            if let Err(e) = remove(&p)
                && e.kind() != io::ErrorKind::NotFound
                && first.is_none()
            {
                first = Some(e);
            }
        }
        self.lock().last_success = None;
        first.map_or(Ok(()), Err)
    }

    /// Removes exactly the request files a completed pass consumed, by name, and then syncs the directory: only after
    /// that may a new session start.
    fn finish_pending(&self, files: &[PathBuf]) -> io::Result<()> {
        let remove = self.hooks().remove_all;
        for f in files {
            if let Err(e) = remove(f)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
        }
        self.sync_removals()
    }

    /// Makes the removals durable. Until it succeeds the sign-out counts as pending, even though the files are gone.
    fn sync_removals(&self) -> io::Result<()> {
        if let Err(e) = (self.hooks().sync_dir)(&self.base_dir) {
            self.lock().unsynced = true;
            return Err(io::Error::new(
                e.kind(),
                format!("sync {}: {e}", self.base_dir.display()),
            ));
        }
        self.lock().unsynced = false;
        self.remove_stale_tmp();
        Ok(())
    }

    /// Drops uncommitted backstop writes old enough to be abandoned.
    fn remove_stale_tmp(&self) {
        let Ok(rd) = fs::read_dir(&self.base_dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !is_backstop_tmp(&name) {
                continue;
            }
            if let Ok(m) = e.metadata()
                && m.modified()
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > STALE_TMP_AGE)
            {
                let _ = fs::remove_file(self.base_dir.join(name));
            }
        }
    }

    /// Completes every sign-out request on disk: delete the merged scope, remove the consumed request files, sync. A
    /// request written while a pass runs has a new name and is picked up by the next round.
    pub(crate) fn run_pending_pass(&self) -> io::Result<()> {
        for _ in 0..8 {
            let p = self.pending()?;
            if !p.any() {
                return if self.lock().unsynced {
                    self.sync_removals()
                } else {
                    Ok(())
                };
            }
            self.delete_scope(p.scope)?;
            self.finish_pending(&p.files)?;
        }
        Err(io::Error::other("sign-out requests keep arriving"))
    }
}

/// The file's content without surrounding whitespace: these values go into HTTP headers, where a trailing newline is
/// invalid.
fn read_file(path: &Path) -> String {
    fs::read(path)
        .map(|b| {
            String::from_utf8_lossy(&b)
                .trim_matches(char::is_whitespace)
                .to_string()
        })
        .unwrap_or_default()
}

/// `NormalizeStorefrontID`: strips the platform/content-class suffix the wrapper appends ("143467-2,31" becomes
/// "143467"); a value with no `-` is returned unchanged.
pub fn normalize_storefront_id(sf: &str) -> &str {
    sf.find('-').map_or(sf, |i| &sf[..i])
}
