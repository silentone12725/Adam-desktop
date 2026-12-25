//! What the installers put beside the program, and what it still has to fetch: FFmpeg, curl, fonts, and Apple's
//! FairPlay libraries, which cannot be shipped. Nothing here is the user's to set up. (Shared libraries are the
//! launcher script's work: they are needed before the program starts.)

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The folder the program runs from.
fn beside() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// What launch-at-login and link registration start: the AppImage, the launcher script of an installed copy, or the
/// program itself.
pub fn launcher() -> Option<PathBuf> {
    ["APPIMAGE", "ADAM_LAUNCHER"]
        .iter()
        .find_map(std::env::var_os)
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
}

/// The path with the shipped FFmpeg first (the build the app was made for) and the shipped `curl` last (the system's,
/// where there is one, knows its proxies and certificates better).
fn search_path(here: &Path, path: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
    let first = Some(here.join("ffmpeg")).filter(|d| d.is_dir());
    let last = Some(here.join("tools")).filter(|d| d.is_dir());
    if first.is_none() && last.is_none() {
        return None;
    }
    std::env::join_paths(first.into_iter().chain(std::env::split_paths(path)).chain(last)).ok()
}

/// Makes the engine and the window find the shipped tools. Called before any thread starts.
pub fn use_shipped_tools() {
    let Some(here) = beside() else { return };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(joined) = search_path(&here, &path) else { return };
    let tool = here.join("ffmpeg").join(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" });
    // SAFETY: called from `main` before anything else runs.
    unsafe {
        std::env::set_var("PATH", joined);
        if tool.is_file() && std::env::var_os("ADAM_FFMPEG").is_none() {
            std::env::set_var("ADAM_FFMPEG", tool);
        }
    }
}

/// The shipped fonts for the scripts Bad Apple is translated into, for a system that has none (they are large, so they are
/// loaded only then). A system with the common CJK fonts is taken to have the rest.
pub fn fallback_fonts() -> Option<PathBuf> {
    fn has_cjk(dir: &Path, depth: u8) -> bool {
        std::fs::read_dir(dir).is_ok_and(|rd| {
            rd.flatten().any(|e| {
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                name.contains("cjk") || (depth > 0 && e.path().is_dir() && has_cjk(&e.path(), depth - 1))
            })
        })
    }
    let dir = beside()?.join("fonts-fallback");
    (dir.is_dir() && !has_cjk(Path::new("/usr/share/fonts"), 3)).then_some(dir)
}

const STUBS: [&str; 3] = ["libandroid.so", "libOpenSLES.so", "libdl.so"];

struct Lock {
    sources: Vec<String>,
    /// (SHA-256, file name)
    files: Vec<(String, String)>,
}

fn parse_lock(text: &str) -> Lock {
    let mut lock = Lock { sources: Vec::new(), files: Vec::new() };
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match (words.next(), words.next(), words.next()) {
            (Some("source"), Some(url), None) if url.starts_with("https://") => {
                lock.sources.push(url.trim_end_matches('/').to_owned());
            }
            (Some(sum), Some(name), None)
                if sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()) && name.ends_with(".so")
                    && !name.contains(['/', '\\']) =>
            {
                lock.files.push((sum.to_ascii_lowercase(), name.to_owned()));
            }
            _ => {}
        }
    }
    lock
}

fn sum_of(file: &Path) -> Option<String> {
    let bytes = std::fs::read(file).ok()?;
    Some(Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect())
}

/// Where the lossless library looks for Apple's libraries: beside the session's folder (`<drm>/files`), not in it.
fn lib64(files_dir: &Path) -> Option<PathBuf> {
    Some(files_dir.parent()?.join("rootfs/system/lib64"))
}

/// Downloads whatever of Apple's libraries is missing into `<drm>/rootfs/system/lib64`, each checked against the sum
/// pinned in `fairplay-libs.lock`, and puts our stubs beside them. Nothing to do when the set is already there (every
/// upgrade from the Electron app) or when this is not an installed copy.
pub fn fetch_fairplay(files_dir: &Path) {
    // One download at a time: the start-up fetch and the engine's start can both ask.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(here) = beside() else { return };
    let Ok(text) = std::fs::read_to_string(here.join("fairplay-libs.lock")) else { return };
    let Some(dest) = lib64(files_dir) else { return };
    fetch_into(&parse_lock(&text), &dest, &here.join("android-stubs"), &download);
}

fn download(url: &str, to: &Path) -> bool {
    bad_apple_appdir::command("curl")
        .args(["--proto", "=https", "--tlsv1.2", "-fsSL", "--retry", "3", "--connect-timeout", "20", "--max-time", "600",
            "--max-filesize", "67108864", "-o"])
        .arg(to)
        .arg(url)
        .status()
        .is_ok_and(|s| s.success())
}

fn fetch_into(lock: &Lock, dest: &Path, stubs: &Path, download: &dyn Fn(&str, &Path) -> bool) {
    let complete = !lock.files.is_empty()
        && lock.files.iter().map(|(_, n)| n.as_str()).chain(STUBS).all(|n| dest.join(n).is_file());
    if complete || lock.files.is_empty() || std::fs::create_dir_all(dest).is_err() {
        return;
    }
    for (sum, name) in &lock.files {
        let target = dest.join(name);
        if sum_of(&target).as_ref() == Some(sum) {
            continue;
        }
        let part = dest.join(format!(".{name}.part"));
        let got = lock.sources.iter().any(|src| {
            download(&format!("{src}/{name}"), &part) && sum_of(&part).as_ref() == Some(sum)
                && std::fs::rename(&part, &target).is_ok()
        });
        let _ = std::fs::remove_file(&part);
        if !got {
            log::warn!("{name} could not be downloaded: lossless stays off until the next start");
        }
    }
    for stub in STUBS {
        let _ = std::fs::copy(stubs.join(stub), dest.join(stub));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_ffmpeg_goes_first_and_the_shipped_curl_last() {
        let tmp = std::env::temp_dir().join(format!("adam-path-{}", std::process::id()));
        assert_eq!(search_path(&tmp, "sys".as_ref()), None, "nothing shipped, nothing changed");
        std::fs::create_dir_all(tmp.join("ffmpeg")).unwrap();
        std::fs::create_dir_all(tmp.join("tools")).unwrap();
        let joined = search_path(&tmp, "sys".as_ref()).unwrap();
        let all: Vec<_> = std::env::split_paths(&joined).collect();
        assert_eq!(all, [tmp.join("ffmpeg"), "sys".into(), tmp.join("tools")]);
        std::fs::remove_dir_all(tmp).ok();
    }

    #[test]
    fn the_libraries_go_beside_the_session_folder() {
        let at = lib64(Path::new("/c/adam/drm/files"));
        assert_eq!(at, Some(PathBuf::from("/c/adam/drm/rootfs/system/lib64")));
    }

    #[test]
    fn only_files_matching_their_sum_are_kept() {
        let tmp = std::env::temp_dir().join(format!("adam-fetch-{}", std::process::id()));
        let (dest, stubs) = (tmp.join("lib64"), tmp.join("stubs"));
        std::fs::create_dir_all(&stubs).unwrap();
        for s in STUBS {
            std::fs::write(stubs.join(s), "stub").unwrap();
        }
        let good: String = Sha256::digest(b"good").iter().map(|b| format!("{b:02x}")).collect();
        let lock = parse_lock(&format!(
            "# c\nsource https://one.test/a/\nsource https://two.test\n{good}  libx.so\n{good}  ../up.so\nsource http://no\n"
        ));
        assert_eq!((lock.sources.len(), lock.files.len()), (2, 1), "no plain http, no paths");
        // The first source sends something else; the second the right file.
        fetch_into(&lock, &dest, &stubs, &|url, to| {
            std::fs::write(to, if url.contains("one.test") { "bad" } else { "good" }).is_ok()
        });
        assert_eq!(std::fs::read(dest.join("libx.so")).unwrap(), b"good");
        assert!(dest.join("libdl.so").is_file() && !dest.join(".libx.so.part").exists());
        fetch_into(&lock, &dest, &stubs, &|_, _| panic!("a complete set is left alone"));
        std::fs::remove_dir_all(tmp).ok();
    }
}
