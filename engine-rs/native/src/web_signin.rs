//! Signing in on Apple's own web page, for those who only want AAC: a Chrome, Chromium or Edge already on the computer
//! is opened on the web player with a profile of its own, and the player's token is read once the user has signed in.
//! Nothing is typed into or read from the page. The browser is driven over a private pipe (no network port), and its
//! profile is deleted afterwards.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use serde_json::{Value, json};

use crate::migrate::{is_token, percent_decoded};

const PAGE: &str = "https://music.apple.com/";
const PATIENCE: Duration = Duration::from_secs(10 * 60);

/// Whether there is a browser to sign in with; looked for once.
pub fn available() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| browser().is_some())
}

/// A Flatpak sandbox holds no browser: the computer's own is found and started through `flatpak-spawn`.
fn sandboxed() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// The browser to use, if there is one.
pub fn browser() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ADAM_BROWSER") {
        return Some(PathBuf::from(p));
    }
    if sandboxed() {
        return host_browser();
    }
    candidates().into_iter().find(|p| p.is_file())
}

#[cfg(not(windows))]
const NAMES: [&str; 9] = ["google-chrome-stable", "google-chrome", "chromium", "chromium-browser",
    "microsoft-edge-stable", "microsoft-edge", "brave-browser", "brave", "vivaldi-stable"];

#[cfg(not(windows))]
fn host_browser() -> Option<PathBuf> {
    let find = format!("for b in {}; do command -v \"$b\" && exit 0; done; exit 1", NAMES.join(" "));
    let out = bad_apple_appdir::command("flatpak-spawn").args(["--host", "sh", "-c", &find]).output().ok()?;
    let path = String::from_utf8(out.stdout).ok()?;
    let path = path.lines().next()?.trim();
    (out.status.success() && path.starts_with('/')).then(|| PathBuf::from(path))
}

#[cfg(windows)]
fn host_browser() -> Option<PathBuf> {
    None
}

/// The command that starts `exe`: from a sandbox, on the computer, with the two pipe ends passed through and the
/// browser ended if this side goes away.
fn launcher(exe: &Path, sandboxed: bool) -> std::process::Command {
    if !sandboxed {
        return bad_apple_appdir::command(exe);
    }
    let mut c = bad_apple_appdir::command("flatpak-spawn");
    c.args(["--host", "--watch-bus", "--forward-fd=3", "--forward-fd=4"]).arg(exe);
    c
}

#[cfg(not(windows))]
fn candidates() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    NAMES.iter().flat_map(|n| std::env::split_paths(&path).map(move |d| d.join(n))).collect()
}

#[cfg(windows)]
fn candidates() -> Vec<PathBuf> {
    const EXES: [&str; 3] = [r"Microsoft\Edge\Application\msedge.exe", r"Google\Chrome\Application\chrome.exe",
        r"BraveSoftware\Brave-Browser\Application\brave.exe"];
    let roots: Vec<PathBuf> = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
        .iter().filter_map(|v| std::env::var_os(v)).map(PathBuf::from).collect();
    EXES.iter().flat_map(|e| roots.iter().map(move |r| r.join(e))).collect()
}

/// The token and storefront among the browser's cookies, once Apple has set them.
fn signed_in_cookies(reply: &Value) -> Option<(String, String)> {
    let cookies = reply["result"]["cookies"].as_array()?;
    let value = |name: &str| {
        cookies.iter().find_map(|c| {
            let host = c["domain"].as_str()?;
            let apple = host == "apple.com" || host.ends_with(".apple.com");
            (apple && c["name"] == name).then(|| c["value"].as_str()).flatten()
        })
    };
    let token = value("media-user-token").map(percent_decoded).filter(|t| is_token(t))?;
    let storefront = value("itua")
        .filter(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic()))
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    Some((token, storefront))
}

/// The profile the browser is given. It holds Apple's cookies while the window is open, and is removed after.
fn profile_dir() -> PathBuf {
    bad_apple_appdir::cache().join("web-signin")
}

/// What a sign-in left behind if the app was stopped while the window was open.
pub fn clean_up() {
    let _ = std::fs::remove_dir_all(profile_dir());
}

struct Browser {
    child: Child,
    to: std::io::PipeWriter,
    from: mpsc::Receiver<Value>,
}

impl Browser {
    fn open(exe: &Path, profile: &Path, page: &str, extra: &[&str]) -> Result<Browser> {
        let (their_read, to) = std::io::pipe()?;
        let (from, their_write) = std::io::pipe()?;
        let mut c = launcher(exe, sandboxed());
        // The packaged app adds its own libraries to the search path; the computer's browser must not load them.
        c.env_remove("LD_LIBRARY_PATH")
            .arg("--remote-debugging-pipe")
            .arg(format!("--user-data-dir={}", profile.display()))
            .args(["--no-first-run", "--no-default-browser-check", "--password-store=basic", "--window-size=1000,780"])
            .args(extra)
            .arg(format!("--app={page}"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        hand_over(&mut c, &their_read, &their_write)?;
        let child = c.spawn().context("the browser did not start")?;
        // Ours are closed, so that the browser closing is seen as the end of the pipe.
        drop((their_read, their_write));
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(from);
            let mut buf = Vec::new();
            while r.read_until(0, &mut buf).is_ok_and(|n| n > 0) {
                buf.pop();
                if let Ok(v) = serde_json::from_slice(&buf)
                    && send.send(v).is_err()
                {
                    break;
                }
                buf.clear();
            }
        });
        Ok(Browser { child, to, from: receive })
    }

    /// Sends one request and waits for its answer; `None` once the browser has gone.
    fn ask(&mut self, id: u64, method: &str, params: Value) -> Option<Value> {
        let mut message = json!({ "id": id, "method": method, "params": params }).to_string().into_bytes();
        message.push(0);
        self.to.write_all(&message).ok()?;
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let v = self.from.recv_timeout(until.saturating_duration_since(Instant::now())).ok()?;
            if v["id"] == id {
                return Some(v);
            }
        }
    }

    fn close(mut self) {
        let _ = self.ask(u64::MAX, "Browser.close", json!({}));
        for _ in 0..50 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Chromium reads its requests from descriptor 3 and answers on 4.
#[cfg(unix)]
fn hand_over(c: &mut std::process::Command, read: &std::io::PipeReader, write: &std::io::PipeWriter) -> Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let (r, w) = (read.as_raw_fd(), write.as_raw_fd());
    // SAFETY: only `fcntl` and `dup2` run between fork and exec, both safe to call there; the pipes outlive the spawn.
    unsafe {
        c.pre_exec(move || {
            // Out of the way first, in case either end already sits on 3 or 4.
            let (r, w) = (libc::fcntl(r, libc::F_DUPFD_CLOEXEC, 10), libc::fcntl(w, libc::F_DUPFD_CLOEXEC, 10));
            if r < 0 || w < 0 || libc::dup2(r, 3) < 0 || libc::dup2(w, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(())
}

/// On Windows the two handles are named on the command line and inherited.
#[cfg(windows)]
fn hand_over(c: &mut std::process::Command, read: &std::io::PipeReader, write: &std::io::PipeWriter) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
    let (r, w) = (read.as_raw_handle(), write.as_raw_handle());
    for h in [r, w] {
        // SAFETY: the handle belongs to a pipe that is open for the whole call.
        unsafe { SetHandleInformation(HANDLE(h), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)? };
    }
    c.arg(format!("--remote-debugging-io-pipes={},{}", r as usize, w as usize));
    Ok(())
}

/// Opens Apple's web player and waits for the user to sign in there. `Ok(None)`: they closed the window, pressed Cancel
/// (`stop`) or took too long.
pub fn sign_in(stop: &AtomicBool) -> Result<Option<(String, String)>> {
    let exe = browser().context("no Chrome, Chromium or Edge was found")?;
    clean_up();
    let profile = profile_dir();
    std::fs::create_dir_all(&profile)?;
    let found = watch(Browser::open(&exe, &profile, PAGE, &[])?, stop);
    clean_up();
    Ok(found)
}

fn watch(mut browser: Browser, stop: &AtomicBool) -> Option<(String, String)> {
    let until = Instant::now() + PATIENCE;
    let mut found = None;
    for id in 1.. {
        if stop.load(Ordering::SeqCst) || Instant::now() >= until {
            break;
        }
        let Some(reply) = browser.ask(id, "Storage.getCookies", json!({})) else { break };
        found = signed_in_cookies(&reply);
        if found.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    browser.close();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookies(list: &[(&str, &str, &str)]) -> Value {
        let list: Vec<Value> = list.iter().map(|(d, n, v)| json!({ "domain": d, "name": n, "value": v })).collect();
        json!({ "result": { "cookies": list } })
    }

    #[test]
    fn only_apples_own_token_counts() {
        assert_eq!(signed_in_cookies(&cookies(&[])), None);
        assert_eq!(signed_in_cookies(&cookies(&[(".evilapple.com", "media-user-token", "0123456789abcdefgh")])), None);
        let both = cookies(&[(".music.apple.com", "media-user-token", "0123456789abcdef%3D"), (".apple.com", "itua", "IN")]);
        assert_eq!(signed_in_cookies(&both), Some(("0123456789abcdef=".into(), "in".into())));
    }

    #[test]
    fn a_sandbox_starts_the_computers_browser_with_the_pipe() {
        let args = |c: std::process::Command| c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let inside = launcher(Path::new("/usr/bin/chromium"), true);
        assert_eq!(inside.get_program(), "flatpak-spawn");
        assert_eq!(args(inside), ["--host", "--watch-bus", "--forward-fd=3", "--forward-fd=4", "/usr/bin/chromium"]);
        assert_eq!(launcher(Path::new("/usr/bin/chromium"), false).get_program(), "/usr/bin/chromium");
    }

    /// Run by hand against a real browser: `ADAM_BROWSER=/usr/bin/google-chrome-stable cargo test -- --ignored real_browser`.
    #[test]
    #[ignore = "needs a Chromium-family browser"]
    fn a_real_browser_answers_over_the_pipe() {
        let exe = browser().expect("a browser");
        let dir = tempfile::tempdir().unwrap();
        let mut b = Browser::open(&exe, dir.path(), "about:blank", &["--headless=new"]).unwrap();
        let cookie = json!({ "name": "media-user-token", "value": "made-up-0123456789", "domain": ".music.apple.com",
            "path": "/", "secure": true });
        let set = b.ask(1, "Storage.setCookies", json!({ "cookies": [cookie] })).expect("an answer");
        assert!(set["error"].is_null(), "{set}");
        assert_eq!(watch(b, &AtomicBool::new(false)), Some(("made-up-0123456789".into(), String::new())));
    }
}
