//! Port of engine/internal/appdir: Bad Apple's per-user config and cache directories, with the
//! directories earlier versions used (`apple-music-linux`, `aml`) folded into them on first use.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// The directory name under the OS config and cache roots.
pub const NAME: &str = "adam";

/// A command for a console tool (curl, ffmpeg, reg): on Windows it opens no console window of its own.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(program);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut c, CREATE_NO_WINDOW);
    }
    c
}

const LEGACY_NAMES: [&str; 2] = ["apple-music-linux", "aml"];

/// The per-user config directory (for example `~/.config/adam`), legacy directories merged in.
pub fn config() -> PathBuf {
    resolve(false)
}

/// The per-user cache directory (for example `~/.cache/adam`), legacy directories merged in.
pub fn cache() -> PathBuf {
    resolve(true)
}

type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

fn real_env(k: &str) -> Option<OsString> {
    std::env::var_os(k)
}

fn non_empty(v: Option<OsString>) -> Option<PathBuf> {
    v.filter(|s| !s.is_empty()).map(PathBuf::from)
}

fn home_dir(env: Env) -> Option<PathBuf> {
    non_empty(env(if cfg!(windows) { "USERPROFILE" } else { "HOME" }))
}

/// Go's `os.UserConfigDir` / `os.UserCacheDir`: `None` where Go returns an error.
fn user_dir(cache: bool, env: Env) -> Option<PathBuf> {
    if cfg!(windows) {
        return non_empty(env(if cache { "LocalAppData" } else { "AppData" })).or(None);
    }
    if cfg!(target_os = "macos") {
        let home = home_dir(env)?;
        return Some(home.join(if cache {
            "Library/Caches"
        } else {
            "Library/Application Support"
        }));
    }
    let (var, fallback) = if cache {
        ("XDG_CACHE_HOME", ".cache")
    } else {
        ("XDG_CONFIG_HOME", ".config")
    };
    match non_empty(env(var)) {
        Some(p) if p.is_absolute() => Some(p),
        Some(_) => None, // Go: "path in $XDG_*_HOME is relative"
        None => Some(home_dir(env)?.join(fallback)),
    }
}

fn root(cache: bool, env: Env) -> PathBuf {
    if let Some(b) = user_dir(cache, env).filter(|p| !p.as_os_str().is_empty()) {
        return b;
    }
    match home_dir(env) {
        None => private_temp().unwrap_or_else(|_| std::env::temp_dir().join("adam-unavailable")),
        Some(home) => home.join(if cache { ".cache" } else { ".config" }),
    }
}

static RESOLVED: [OnceLock<PathBuf>; 2] = [OnceLock::new(), OnceLock::new()];
static RESOLVE_LOCK: Mutex<()> = Mutex::new(());

fn resolve(cache: bool) -> PathBuf {
    let slot = &RESOLVED[usize::from(cache)];
    let _g = RESOLVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    slot.get_or_init(|| resolve_in(&root(cache, &real_env))).clone()
}

/// `<root>/adam`, after merging the legacy directories found under `root` into it.
fn resolve_in(root: &Path) -> PathBuf {
    let dir = root.join(NAME);
    for old in LEGACY_NAMES {
        merge(&root.join(old), &dir);
    }
    dir
}

fn mkdir_all(p: &Path) -> io::Result<()> {
    dir_builder(true).create(p)
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

/// Moves one file or folder: a rename, or when that cannot be done (another filesystem, a file held open on Windows) a copy
/// followed by removing the original. A failure is said aloud: a silently skipped move can leave the keys and the session
/// in the old folder while the new, empty one is used.
fn move_entry(src: &Path, dst: &Path) -> bool {
    let Err(rename_err) = fs::rename(src, dst) else {
        return true;
    };
    let copied = copy_all(src, dst);
    match copied.and_then(|()| remove_all(src)) {
        Ok(()) => true,
        Err(e) => {
            eprintln!(
                "WARN could not move {} to {}: rename: {rename_err}; copy: {e}",
                src.display(),
                dst.display()
            );
            false
        }
    }
}

fn copy_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    let m = fs::symlink_metadata(src)?;
    if m.is_dir() {
        fs::create_dir_all(dst)?;
        for e in fs::read_dir(src)? {
            let e = e?;
            copy_all(&e.path(), &dst.join(e.file_name()))?;
        }
        Ok(())
    } else if m.is_file() {
        fs::copy(src, dst).map(|_| ())
    } else {
        Ok(()) // links and special files are not carried over
    }
}

fn remove_all(p: &Path) -> std::io::Result<()> {
    if fs::symlink_metadata(p)?.is_dir() {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

/// Moves everything in `src` into `dst` without overwriting: a whole-directory rename when `dst`
/// does not exist, otherwise entry by entry (recursing into directories present in both). Files
/// that exist on both sides keep the `dst` copy and the `src` copy stays where it is.
fn merge(src: &Path, dst: &Path) {
    match fs::symlink_metadata(src) {
        Ok(m) if m.is_dir() => {}
        _ => return,
    }
    if !exists(dst) && dst.parent().is_some_and(|p| mkdir_all(p).is_ok()) && move_entry(src, dst) {
        return;
    }
    if mkdir_all(dst).is_err() {
        return;
    }
    let Ok(rd) = fs::read_dir(src) else { return };
    let mut ents: Vec<_> = rd.filter_map(Result::ok).collect();
    ents.sort_by_key(|e| e.file_name());
    for e in ents {
        let (s, d) = (src.join(e.file_name()), dst.join(e.file_name()));
        if !exists(&d) {
            move_entry(&s, &d);
        } else if e.file_type().is_ok_and(|t| t.is_dir()) {
            merge(&s, &d);
        }
    }
    let _ = fs::remove_dir(src); // succeeds only when nothing was left behind
}

/// Renames `old` to `new` when only the old one exists, for one-off relocations of paths that do not
/// live under the legacy directory names.
pub fn move_into(old: &Path, new: &Path) {
    if exists(new) || !exists(old) {
        return;
    }
    if new.parent().is_some_and(|p| mkdir_all(p).is_ok()) {
        let _ = fs::rename(old, new);
    }
}

/// A directory under the system temp directory that only this user can use, for the rare files that
/// have no per-user home to live in. The shared temp directory is writable by everyone, so a
/// predictable name there could be pre-created, or pointed elsewhere with a symlink, by another
/// user; it is used only if it is a real directory owned by this user with no group or other access,
/// and a fresh random one is made otherwise.
pub fn private_temp() -> io::Result<PathBuf> {
    private_temp_in(&std::env::temp_dir())
}

fn uid() -> i64 {
    #[cfg(unix)]
    {
        i64::from(rustix::process::getuid().as_raw())
    }
    #[cfg(not(unix))]
    {
        -1 // Go's os.Getuid on Windows
    }
}

fn private_temp_in(tmp: &Path) -> io::Result<PathBuf> {
    let dir = tmp.join(format!("adam-{}", uid()));
    match mkdir_one(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    if private_dir(&dir) {
        return Ok(dir);
    }
    mk_dir_temp(tmp, "adam-")
}

fn dir_builder(recursive: bool) -> fs::DirBuilder {
    #[allow(unused_mut)] // only the unix build sets a mode
    let mut b = fs::DirBuilder::new();
    b.recursive(recursive);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b
}

fn mkdir_one(p: &Path) -> io::Result<()> {
    dir_builder(false).create(p)
}

fn mk_dir_temp(parent: &Path, prefix: &str) -> io::Result<PathBuf> {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
        ^ (u64::from(std::process::id()) << 32);
    for i in 0..1000u64 {
        let n = seed.wrapping_add(i.wrapping_mul(0x9E37_79B9_7F4A_7C15)) % 1_000_000_000;
        let p = parent.join(format!("{prefix}{n}"));
        match mkdir_one(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free temporary directory name",
    ))
}

fn private_dir(dir: &Path) -> bool {
    // symlink_metadata: a symlink is not a directory we made.
    let Ok(m) = fs::symlink_metadata(dir) else { return false };
    if !m.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        m.permissions().mode() & 0o077 == 0 && i64::from(m.uid()) == uid()
    }
    #[cfg(not(unix))]
    {
        true // the per-user temp directory on Windows is already private to the user
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new() -> Tmp {
            Tmp(mk_dir_temp(&std::env::temp_dir(), "adam-appdir-test-").unwrap())
        }
        fn p(&self, rel: &str) -> PathBuf {
            self.0.join(rel)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write(p: &Path, s: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }
    fn read(p: &Path) -> String {
        fs::read_to_string(p).unwrap()
    }

    #[test]
    fn fresh_install_just_returns_the_new_directory() {
        let t = Tmp::new();
        assert_eq!(resolve_in(&t.0), t.p("adam"));
        assert!(!t.p("adam").exists(), "a fresh install creates nothing");
    }

    #[test]
    fn legacy_directories_are_merged_into_the_new_one() {
        let t = Tmp::new();
        write(&t.p("apple-music-linux/electron-prefs.json"), "prefs");
        write(&t.p("apple-music-linux/adamplay/device_private_key"), "key");
        write(&t.p("aml/mv-dec.key"), "mvkey");
        write(&t.p("aml/eq.json"), "eq");
        let dir = resolve_in(&t.0);
        for (rel, want) in [
            ("electron-prefs.json", "prefs"),
            ("adamplay/device_private_key", "key"),
            ("mv-dec.key", "mvkey"),
            ("eq.json", "eq"),
        ] {
            assert_eq!(read(&dir.join(rel)), want, "{rel}");
        }
        for old in LEGACY_NAMES {
            assert!(
                !t.p(old).exists(),
                "legacy directory {old} should be gone after a full merge"
            );
        }
    }

    #[test]
    fn merge_never_overwrites_and_keeps_what_it_cannot_move() {
        let t = Tmp::new();
        write(&t.p("adam/eq.json"), "new");
        write(&t.p("aml/eq.json"), "old");
        write(&t.p("aml/hrtf.wav"), "wav");
        let dir = resolve_in(&t.0);
        assert_eq!(read(&dir.join("eq.json")), "new");
        assert_eq!(read(&dir.join("hrtf.wav")), "wav");
        assert_eq!(read(&t.p("aml/eq.json")), "old");
    }

    #[test]
    fn merge_recurses_into_directories_present_on_both_sides() {
        let t = Tmp::new();
        write(&t.p("aml/engine/mv-dec/1.enc"), "a");
        write(&t.p("apple-music-linux/engine/mv-prefs.json"), "p");
        write(&t.p("apple-music-linux/playback/x.m4a"), "m");
        let dir = resolve_in(&t.0);
        for rel in ["engine/mv-dec/1.enc", "engine/mv-prefs.json", "playback/x.m4a"] {
            assert!(dir.join(rel).exists(), "{rel} missing after merge");
        }
    }

    #[test]
    fn merge_order_is_apple_music_linux_then_aml() {
        let t = Tmp::new();
        write(&t.p("apple-music-linux/f"), "first");
        write(&t.p("aml/f"), "second");
        let dir = resolve_in(&t.0);
        assert_eq!(read(&dir.join("f")), "first");
        assert_eq!(read(&t.p("aml/f")), "second");
    }

    #[test]
    fn move_into_moves_but_never_overwrites() {
        let t = Tmp::new();
        write(&t.p("old/f"), "1");
        move_into(&t.p("old"), &t.p("new"));
        assert_eq!(read(&t.p("new/f")), "1");
        write(&t.p("old2/f"), "2");
        write(&t.p("new2/f"), "3");
        move_into(&t.p("old2"), &t.p("new2"));
        assert_eq!(read(&t.p("new2/f")), "3");
    }

    #[test]
    fn result_is_cached_and_stable() {
        assert_eq!(config(), config());
        assert_eq!(cache(), cache());
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| OsString::from(*v))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn roots_follow_xdg_then_home() {
        let e = env_of(&[("XDG_CONFIG_HOME", "/x/cfg"), ("HOME", "/h")]);
        assert_eq!(root(false, &e), PathBuf::from("/x/cfg"));
        assert_eq!(root(true, &e), PathBuf::from("/h/.cache"));
        // A relative XDG path is an error in Go, so the home fallback applies.
        let rel = env_of(&[("XDG_CONFIG_HOME", "rel"), ("HOME", "/h")]);
        assert_eq!(root(false, &rel), PathBuf::from("/h/.config"));
        let empty = env_of(&[("XDG_CACHE_HOME", ""), ("HOME", "/h")]);
        assert_eq!(root(true, &empty), PathBuf::from("/h/.cache"));
    }

    #[cfg(windows)]
    #[test]
    fn roots_follow_appdata_then_userprofile() {
        let e = env_of(&[
            ("AppData", r"C:\Users\u\AppData\Roaming"),
            ("LocalAppData", r"C:\Users\u\AppData\Local"),
            ("USERPROFILE", r"C:\Users\u"),
        ]);
        assert_eq!(root(false, &e), PathBuf::from(r"C:\Users\u\AppData\Roaming"));
        assert_eq!(root(true, &e), PathBuf::from(r"C:\Users\u\AppData\Local"));
        // Go falls back to <home>\.config and <home>\.cache when the Windows variables are unset.
        let bare = env_of(&[("USERPROFILE", r"C:\Users\u")]);
        assert_eq!(root(false, &bare), PathBuf::from(r"C:\Users\u").join(".config"));
        assert_eq!(root(true, &bare), PathBuf::from(r"C:\Users\u").join(".cache"));
    }

    #[cfg(windows)]
    #[test]
    fn private_temp_on_windows_is_adam_minus_one() {
        let t = Tmp::new();
        let dir = private_temp_in(&t.0).unwrap();
        assert_eq!(dir, t.p("adam--1"), "Go's os.Getuid is -1 on Windows");
    }

    #[cfg(unix)]
    #[test]
    fn private_temp_is_owner_only() {
        let t = Tmp::new();
        let dir = private_temp_in(&t.0).unwrap();
        assert!(private_dir(&dir));
    }

    #[cfg(unix)]
    #[test]
    fn private_temp_refuses_another_users_directory() {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
        let t = Tmp::new();
        let squatted = t.p(&format!("adam-{}", uid()));
        fs::DirBuilder::new().mode(0o755).create(&squatted).unwrap();
        fs::set_permissions(&squatted, fs::Permissions::from_mode(0o755)).unwrap();
        let dir = private_temp_in(&t.0).unwrap();
        assert_ne!(dir, squatted, "reused a directory other users can write to");
        assert!(private_dir(&dir));
        let target = Tmp::new();
        let link = t.p("elsewhere");
        symlink(&target.0, &link).unwrap();
        assert!(!private_dir(&link), "a symlink must not count as ours");
    }

    #[cfg(unix)]
    #[test]
    fn the_copy_used_across_file_systems_keeps_files_and_drops_links() {
        let d = Tmp::new();
        let (src, dst) = (d.p("src"), d.p("dst"));
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("sub/a"), b"a").unwrap();
        std::os::unix::fs::symlink("/nowhere", src.join("link")).unwrap();
        copy_all(&src, &dst).unwrap();
        assert_eq!(fs::read(dst.join("sub/a")).unwrap(), b"a");
        assert!(fs::symlink_metadata(dst.join("link")).is_err());
        assert!(copy_all(&d.p("absent"), &dst).is_err());
        remove_all(&src.join("sub/a")).unwrap();
        remove_all(&src).unwrap();
        assert!(!src.exists() && remove_all(&src).is_err());
    }
}
