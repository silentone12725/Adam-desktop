//! `fs.go` and `noreplace*.go`: the file system helpers of the exporter.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// `filepath.volumeNameLen` for Windows paths: the length of the drive or share prefix of `path`, 0 when it has none. Pure
/// text, so it is tested on every platform.
pub(crate) fn volume_len(path: &str) -> usize {
    let b = path.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    // The end of a `host<sep>share` pair starting at `at`, or 0 when either part is missing.
    let unc = |at: usize| -> usize {
        let Some(h) = b[at..].iter().position(|c| sep(*c)) else {
            return 0;
        };
        let host_end = at + h;
        if h == 0 {
            return 0;
        }
        let share = host_end + 1;
        let s = b[share..].iter().position(|c| sep(*c)).unwrap_or(b.len() - share);
        if s == 0 { 0 } else { share + s }
    };
    if b.len() >= 8 && b[..4] == *b"\\\\?\\" && b[4..7].eq_ignore_ascii_case(b"UNC") && sep(b[7]) {
        return unc(8);
    }
    if b.len() >= 6 && b[..4] == *b"\\\\?\\" && b[5] == b':' {
        return 6;
    }
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        return 2;
    }
    if b.len() >= 3 && sep(b[0]) && sep(b[1]) && !sep(b[2]) && b[2] != b'.' && b[2] != b'?' {
        return unc(2);
    }
    0
}

/// `filepath.Clean`: the shortest equivalent path by lexical rules (on Windows both separators are read and `\` is
/// written).
pub fn go_clean(path: &str) -> String {
    let win = cfg!(windows);
    let is_sep = |c: char| c == '/' || (win && c == '\\');
    if path.is_empty() {
        return ".".into();
    }
    // A Windows volume prefix is kept as it is: a drive ("C:"), a verbatim drive (`\\?\C:`, what canonicalising gives) or a
    // network share (`\\host\share`, `\\?\UNC\host\share`).
    let n = if win { volume_len(path) } else { 0 };
    let (vol, rest) = (&path[..n], &path[n..]);
    let rooted = rest.chars().next().is_some_and(is_sep);
    let mut out: Vec<&str> = Vec::new();
    for part in rest.split(is_sep) {
        match part {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|l| *l != "..") {
                    out.pop();
                } else if !rooted {
                    out.push("..");
                }
            }
            p => out.push(p),
        }
    }
    let sep = if win { "\\" } else { "/" };
    let mut s = String::from(vol);
    if rooted {
        s.push_str(sep);
    }
    s.push_str(&out.join(sep));
    if s.len() == vol.len() {
        s.push('.');
    }
    s
}

/// `filepath.Abs`: the path made absolute against the working directory, and cleaned.
pub fn go_abs(p: &str) -> io::Result<String> {
    if Path::new(p).is_absolute() {
        return Ok(go_clean(p));
    }
    let cwd = std::env::current_dir()?;
    Ok(go_clean(&format!("{}{}{p}", cwd.display(), std::path::MAIN_SEPARATOR)))
}

/// `fileExists`: whether `path` exists and is not a folder.
pub fn file_exists(path: &str) -> bool {
    fs::metadata(path).is_ok_and(|m| !m.is_dir())
}

/// `userHomeDir`: the current user's home folder.
pub fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// `ensureDir`: creates `dir` and its parents.
pub fn ensure_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

/// `resolveExisting`: makes `p` absolute and resolves the symlinks of its longest existing prefix, leaving the part not
/// yet created as it is, so a path is judged by where it will really land, not by what it is spelled like.
pub fn resolve_existing(p: &str) -> io::Result<PathBuf> {
    let abs = go_abs(p)?;
    let mut cur = PathBuf::from(&abs);
    let mut rest = PathBuf::new();
    loop {
        if let Ok(real) = fs::canonicalize(&cur) {
            return Ok(real.join(&rest));
        }
        let Some(parent) = cur.parent().map(Path::to_path_buf) else {
            return Ok(PathBuf::from(abs));
        };
        if parent == cur {
            return Ok(PathBuf::from(abs));
        }
        let base = cur.file_name().map(PathBuf::from).unwrap_or_default();
        rest = base.join(&rest);
        cur = parent;
    }
}

/// `pathWithin`: whether `p` is `root` or lies beneath it, judged by whole path elements.
pub fn path_within(p: &Path, root: &Path) -> bool {
    p.starts_with(root)
}

/// `normalizeOutputDir`: makes an export folder absolute. A relative value would resolve against the engine's working
/// folder, and one starting with `-` would reach ffmpeg as an option, not a path.
pub fn normalize_output_dir(dir: &str) -> Result<String, String> {
    if dir.contains('\0') {
        return Err("outputDir: invalid path".into());
    }
    go_abs(dir).map_err(|e| format!("outputDir: {e}"))
}

/// `defaultOutputDir`: `$XDG_MUSIC_DIR/Bad Apple-Downloads`, else `~/Music/Bad Apple-Downloads`.
pub fn default_output_dir() -> String {
    default_output_dir_from(std::env::var("XDG_MUSIC_DIR").ok(), user_home_dir())
}

/// [`default_output_dir`] with the environment given.
pub fn default_output_dir_from(xdg_music: Option<String>, home: Option<PathBuf>) -> String {
    let base = match xdg_music {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home.unwrap_or_else(std::env::temp_dir).join("Music"),
    };
    base.join("Adam-Downloads").to_string_lossy().into_owned()
}

/// `overwritePath`: the final path under an overwrite policy. `skip` (or empty) with an existing file is `(path, true)`;
/// `overwrite` is `(path, false)`; `rename` is `(name (N).ext, false)`.
pub fn overwrite_path(path: &str, policy: &str) -> (String, bool) {
    if !file_exists(path) {
        return (path.to_owned(), false);
    }
    match policy {
        "overwrite" => (path.to_owned(), false),
        "rename" => {
            let (base, ext) = split_ext(path);
            for i in 1.. {
                let candidate = format!("{base} ({i}){ext}");
                if !file_exists(&candidate) {
                    return (candidate, false);
                }
            }
            unreachable!("an unbounded search")
        }
        _ => (path.to_owned(), true),
    }
}

/// `filepath.Ext` and the rest: the part before the final dot of the last element, and the dot with what follows.
fn split_ext(path: &str) -> (&str, &str) {
    let sep = path
        .rfind(['/', if cfg!(windows) { '\\' } else { '/' }])
        .map_or(0, |i| i + 1);
    match path[sep..].rfind('.') {
        Some(i) => (&path[..sep + i], &path[sep + i..]),
        None => (path, ""),
    }
}

/// `copyFile`: copies `src` to `dst` through a temp file in `dst`'s folder and renames it into place, so a failure never
/// leaves a partial `dst` or damages an existing one.
pub fn copy_file(src: &Path, dst: &Path) -> io::Result<()> {
    let mut input = fs::File::open(src)?;
    let dir = dst
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut out = tempfile::Builder::new().prefix(".am-copy-").tempfile_in(dir)?;
    io::copy(&mut input, out.as_file_mut())?;
    out.as_file().sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(out.path(), fs::Permissions::from_mode(0o644))?;
    }
    out.persist(dst).map_err(|e| e.error)?;
    Ok(())
}

/// `moveFile`: renames `src` over `dst`, falling back to an atomic copy across devices.
pub fn move_file(src: &Path, dst: &Path) -> io::Result<()> {
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    copy_file(src, dst)?;
    let _ = fs::remove_file(src);
    Ok(())
}

/// The bound of the `name (N).ext` search; a variable so a test can lower it.
pub static MAX_RENAME_ATTEMPTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(10000);

/// `moveNoClobber`: moves `tmp` to `final_path` honouring `policy` without a check-then-act gap: `overwrite` replaces,
/// `rename` takes the first free `name (N).ext`, anything else (`skip`) keeps the existing file. The claim on the name is
/// a hard link, which fails atomically when the name is taken; a file system without hard links falls back to
/// [`move_no_replace`], which is just as atomic. Returns the path the content ended up at (the existing file's path when
/// skipped).
pub fn move_no_clobber(tmp: &Path, final_path: &str, policy: &str) -> io::Result<String> {
    if policy == "overwrite" {
        move_file(tmp, Path::new(final_path))?;
        return Ok(final_path.to_owned());
    }
    let (base, ext) = split_ext(final_path);
    let attempts = MAX_RENAME_ATTEMPTS.load(std::sync::atomic::Ordering::SeqCst);
    for i in 0..attempts {
        let dest = if i == 0 {
            final_path.to_owned()
        } else {
            format!("{base} ({i}){ext}")
        };
        match fs::hard_link(tmp, &dest) {
            Ok(()) => {
                let _ = fs::remove_file(tmp);
                return Ok(dest);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => {
                // No hard links here (or another device): a move that atomically refuses an existing name, so a file
                // created meanwhile is never replaced.
                match move_no_replace(tmp, Path::new(&dest)) {
                    Ok(()) => return Ok(dest),
                    Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                    Err(_) => {}
                }
            }
        }
        if policy != "rename" {
            // skip: keep what is there
            let _ = fs::remove_file(tmp);
            return Ok(final_path.to_owned());
        }
    }
    let _ = fs::remove_file(tmp);
    let name = Path::new(final_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Err(io::Error::other(format!(
        "no free name for {name} after {attempts} attempts"
    )))
}

/// `renameNoReplace`: an atomic rename that fails with `AlreadyExists` instead of replacing `dst` (Linux `renameat2` with
/// `RENAME_NOREPLACE`). `None` means this system, file system or move cannot do it and the caller copies.
#[cfg(target_os = "linux")]
fn rename_no_replace(src: &Path, dst: &Path) -> Option<io::Result<()>> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;
    match renameat_with(CWD, src, CWD, dst, RenameFlags::NOREPLACE) {
        Ok(()) => Some(Ok(())),
        Err(Errno::EXIST) => Some(Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("rename {}: file exists", dst.display()),
        ))),
        Err(Errno::INVAL | Errno::NOSYS | Errno::XDEV | Errno::PERM | Errno::OPNOTSUPP) => None,
        Err(e) => Some(Err(e.into())),
    }
}

#[cfg(not(target_os = "linux"))]
fn rename_no_replace(_: &Path, _: &Path) -> Option<io::Result<()>> {
    None
}

/// `moveNoReplace`: moves `src` to `dst` only if `dst` does not exist, and never replaces a file that appears there
/// meanwhile. Fails with `AlreadyExists` when `dst` is taken. Linux tries an atomic rename first; otherwise the name is
/// claimed exclusively and `src` is copied into the claimed file, so a plain rename (which would replace a racing file) is
/// never used.
pub fn move_no_replace(src: &Path, dst: &Path) -> io::Result<()> {
    match rename_no_replace(src, dst) {
        Some(r) => r,
        None => copy_into_new(src, dst),
    }
}

/// `copyIntoNew`: claims `dst` exclusively, copies `src` into it and removes `src`. A failed copy removes the claimed
/// (partial) `dst`, which is ours: nobody else can have written it.
pub fn copy_into_new(src: &Path, dst: &Path) -> io::Result<()> {
    let mut input = fs::File::open(src)?;
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true); // AlreadyExists when taken
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o644);
    let mut out = o.open(dst)?;
    let r = io::copy(&mut input, &mut out).and_then(|_| out.sync_all());
    drop(out);
    if let Err(e) = r {
        let _ = fs::remove_file(dst);
        return Err(e);
    }
    let _ = fs::remove_file(src);
    Ok(())
}
