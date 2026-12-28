//! One running copy: a second launch (a link clicked in the browser, `adam-native adam://play/s/1`, the launcher again)
//! hands what it was asked to the copy already running and exits.
//!
//! The running copy listens on a local socket: a Unix socket under `$XDG_RUNTIME_DIR` (mode 0600) on Linux, and on Windows a
//! loopback port whose number and a secret are written to a file in the user's own profile, which only that user can read.
//! The socket name carries a hash of the config folder, so a copy started with a different profile (a test with its own
//! `HOME`) is a different instance. `ADAM_MULTI_INSTANCE=1` turns the whole thing off.
//!
//! A lock file in the config folder is what allows one copy only: two launches at once cannot both open a window. Only the
//! copy that listens removes the socket, and it puts the socket back if something else deletes it.
//!
//! The protocol is one line per request: `LINK <url>`, `OPEN <path>` or `SHOW`; the answer is `OK`.

use std::io::{BufRead, BufReader, Read};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// Which `listen` of this process owns the socket; 0 for none.
static OWNER: AtomicU64 = AtomicU64::new(0);
static LISTENS: AtomicU64 = AtomicU64::new(0);
static LOCK: OnceLock<std::fs::File> = OnceLock::new();
/// How often the owner checks that its socket is still there.
const CHECK: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 3000 });

/// The lock on `path`, or `None` when another copy holds it. A file that cannot be made or locked at all does not keep
/// the app from starting.
fn lock(path: &std::path::Path) -> Option<Option<std::fs::File>> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(file) = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(path) else {
        return Some(None);
    };
    match file.try_lock() {
        Ok(()) => Some(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(std::fs::TryLockError::Error(_)) => Some(None),
    }
}

/// Makes this process the one copy of its profile, until it ends. False when another is.
pub fn claim() -> bool {
    if disabled() || LOCK.get().is_some() {
        return true;
    }
    let Some(file) = lock(&crate::prefs::config_dir().join("instance.lock")) else { return false };
    if let Some(file) = file {
        let _ = LOCK.set(file);
    }
    true
}

#[cfg(unix)]
fn bind(path: &std::path::Path, tx: Sender<Msg>) -> Option<()> {
    use std::os::unix::fs::PermissionsExt;
    let listener = std::os::unix::net::UnixListener::bind(path).ok()?;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    std::thread::Builder::new()
        .name("instance".into())
        .spawn(move || {
            for conn in listener.incoming().flatten() {
                let tx = tx.clone();
                // A client that connects and says nothing must not hold the others up.
                let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
                std::thread::spawn(move || serve(conn, "", &tx));
            }
        })
        .ok()?;
    Some(())
}

/// Runs `restore` whenever `file` is gone, for as long as this `listen` owns it.
#[cfg(any(unix, windows))]
fn watch(file: std::path::PathBuf, restore: impl Fn() + Send + 'static) {
    let me = LISTENS.fetch_add(1, Ordering::Relaxed) + 1;
    OWNER.store(me, Ordering::SeqCst);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(CHECK);
            if OWNER.load(Ordering::SeqCst) != me {
                return;
            }
            if !file.exists() {
                restore();
            }
        }
    });
}

/// What a second launch asked the running copy to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Link(String),
    /// A file to play, by its absolute path.
    Open(String),
    Show,
}

pub fn disabled() -> bool {
    std::env::var_os("ADAM_MULTI_INSTANCE").is_some_and(|v| v == "1")
}

/// The request line for a message, and back.
pub fn encode(m: &Msg) -> String {
    match m {
        Msg::Link(u) => format!("LINK {}", u.replace(['\n', '\r'], "")),
        Msg::Open(p) => format!("OPEN {}", p.replace(['\n', '\r'], "")),
        Msg::Show => "SHOW".into(),
    }
}

pub fn decode(line: &str) -> Option<Msg> {
    let line = line.trim_end_matches(['\n', '\r']);
    // A path may end in a space: nothing else is trimmed from it.
    if let Some(path) = line.strip_prefix("OPEN ") {
        return (!path.is_empty() && path.len() <= 4096).then(|| Msg::Open(path.to_owned()));
    }
    let line = line.trim();
    if line == "SHOW" {
        return Some(Msg::Show);
    }
    let url = line.strip_prefix("LINK ")?;
    (!url.is_empty() && url.len() <= 2048).then(|| Msg::Link(url.to_owned()))
}

/// A short stable name for this profile (its config folder).
#[cfg(unix)]
fn profile_tag() -> String {
    use sha2::{Digest, Sha256};
    let dir = crate::prefs::config_dir();
    let h = Sha256::digest(dir.to_string_lossy().as_bytes());
    h[..6].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(unix)]
fn socket_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
        // Not /tmp: another user could take the name first and receive the links.
        .unwrap_or_else(crate::prefs::config_dir);
    // Each Flatpak launch has its own runtime folder; only `app/<id>` in it is shared between them.
    let base = match std::env::var_os("FLATPAK_ID").map(|id| base.join("app").join(id)) {
        Some(shared) if shared.is_dir() => shared,
        _ => base,
    };
    base.join(format!("adam-native-{}.sock", profile_tag()))
}

#[cfg(windows)]
fn port_file() -> std::path::PathBuf {
    crate::prefs::config_dir().join("instance")
}

/// Sends `msgs` to the running copy. True when one answered.
pub fn forward(msgs: &[Msg]) -> bool {
    if disabled() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let Ok(mut s) = UnixStream::connect(socket_path()) else { return false };
        send_all(&mut s, "", msgs)
    }
    #[cfg(windows)]
    {
        let Ok(text) = std::fs::read_to_string(port_file()) else { return false };
        let mut it = text.split_whitespace();
        let (Some(port), Some(secret)) = (it.next().and_then(|p| p.parse::<u16>().ok()), it.next()) else {
            return false;
        };
        let Ok(mut s) = std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            std::time::Duration::from_millis(800),
        ) else {
            return false;
        };
        // The port file may be stale and the port another program's: it is not waited for.
        let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(3)));
        send_all(&mut s, secret, msgs)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = msgs;
        false
    }
}

#[cfg(any(unix, windows))]
fn send_all<S: std::io::Read + std::io::Write>(s: &mut S, secret: &str, msgs: &[Msg]) -> bool {
    let mut text = String::new();
    if !secret.is_empty() {
        text.push_str(&format!("AUTH {secret}\n"));
    }
    for m in msgs {
        text.push_str(&encode(m));
        text.push('\n');
    }
    if s.write_all(text.as_bytes()).is_err() || s.flush().is_err() {
        return false;
    }
    // One OK per request: the running copy has taken them all.
    let mut r = BufReader::new(s);
    let mut line = String::new();
    for _ in msgs {
        line.clear();
        if r.read_line(&mut line).is_err() || line.trim() != "OK" {
            return false;
        }
    }
    true
}

/// Serves one connection: requests in, `OK` out. `secret` is required first on a TCP port.
#[cfg(any(unix, windows))]
fn serve<S: std::io::Read + std::io::Write>(s: S, secret: &str, tx: &Sender<Msg>) {
    let mut reader = BufReader::new(s);
    let mut authed = secret.is_empty();
    let mut line = String::new();
    // A few requests at most per connection, each a bounded line.
    for _ in 0..16 {
        line.clear();
        match (&mut reader).take(4096).read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if let Some(given) = line.trim().strip_prefix("AUTH ") {
            authed = given == secret;
            continue;
        }
        if !authed {
            return;
        }
        let Some(m) = decode(&line) else { return };
        let _ = tx.send(m);
        if reader.get_mut().write_all(b"OK\n").is_err() {
            return;
        }
    }
}

/// Starts listening. None when another copy already holds the socket, or there is nothing to listen on.
pub fn listen() -> Option<Receiver<Msg>> {
    if disabled() {
        return None;
    }
    let (tx, rx) = channel();
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let path = socket_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if path.exists() {
            // A live copy answers; a leftover file of one that died does not.
            if UnixStream::connect(&path).is_ok() {
                return None;
            }
            let _ = std::fs::remove_file(&path);
        }
        bind(&path, tx.clone())?;
        watch(path.clone(), move || {
            let _ = bind(&path, tx.clone());
        });
        Some(rx)
    }
    #[cfg(windows)]
    {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
        let port = listener.local_addr().ok()?.port();
        let secret = crate::telemetry::random_hex(16);
        let file = port_file();
        if let Some(d) = file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let text = format!("{port} {secret}");
        std::fs::write(&file, &text).ok()?;
        std::thread::Builder::new()
            .name("instance".into())
            .spawn(move || {
                for conn in listener.incoming().flatten() {
                    let tx = tx.clone();
                    let secret = secret.clone();
                    let _ = conn.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    std::thread::spawn(move || serve(conn, &secret, &tx));
                }
            })
            .ok()?;
        watch(file.clone(), move || {
            let _ = std::fs::write(&file, &text);
        });
        Some(rx)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = tx;
        None
    }
}

/// Removes what `listen` left behind, at a clean exit.
pub fn cleanup() {
    // A socket this copy does not listen on is another copy's.
    if OWNER.swap(0, Ordering::SeqCst) == 0 {
        return;
    }
    #[cfg(unix)]
    let _ = std::fs::remove_file(socket_path());
    #[cfg(windows)]
    let _ = std::fs::remove_file(port_file());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_wire() {
        for m in [Msg::Show, Msg::Link("adam://play/s/1".into())] {
            assert_eq!(decode(&encode(&m)), Some(m));
        }
        // A line break in a link cannot smuggle a second request.
        assert_eq!(encode(&Msg::Link("a\nSHOW".into())), "LINK aSHOW");
        for bad in ["", "LINK", "LINK ", "PLAY x", "show"] {
            assert_eq!(decode(bad), None, "{bad}");
        }
        assert_eq!(decode(&format!("LINK {}", "x".repeat(3000))), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_connection_delivers_its_requests_and_gets_an_ok_for_each() {
        use std::os::unix::net::UnixStream;
        let (tx, rx) = channel();
        let (mut client, server) = UnixStream::pair().unwrap();
        let t = std::thread::spawn(move || serve(server, "", &tx));
        assert!(send_all(&mut client, "", &[Msg::Link("adam://x".into()), Msg::Show]));
        drop(client);
        t.join().unwrap();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![Msg::Link("adam://x".into()), Msg::Show]);
    }

    #[cfg(unix)]
    #[test]
    fn a_connection_without_the_secret_is_dropped() {
        use std::os::unix::net::UnixStream;
        let (tx, rx) = channel();
        let (mut client, server) = UnixStream::pair().unwrap();
        let t = std::thread::spawn(move || serve(server, "s3cret", &tx));
        assert!(!send_all(&mut client, "wrong", &[Msg::Show]));
        drop(client);
        t.join().unwrap();
        assert!(rx.try_recv().is_err());
    }

    /// Only with a throwaway runtime folder, so the running app's socket is never touched.
    #[cfg(unix)]
    #[test]
    fn a_second_launch_reaches_the_listener_and_a_leftover_socket_is_replaced() {
        if disabled() || std::env::var("XDG_RUNTIME_DIR").map_or(true, |d| d.starts_with("/run/")) {
            return;
        }
        let _g = crate::prefs::test_lock();
        cleanup();
        assert!(!forward(&[Msg::Show]), "nothing listens yet");
        let rx = listen().expect("first listener");
        assert!(listen().is_none(), "a live copy holds the socket");
        assert!(forward(&[Msg::Show, Msg::Link("adam://open/a/1".into())]));
        let wait = std::time::Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(wait), Ok(Msg::Show));
        assert_eq!(rx.recv_timeout(wait), Ok(Msg::Link("adam://open/a/1".into())));
        cleanup();
        // A file left by a copy that died does not stop the next one.
        drop(std::os::unix::net::UnixListener::bind(socket_path()).unwrap());
        assert!(socket_path().exists() && !forward(&[Msg::Show]));
        assert!(listen().is_some());
        // A socket deleted by something else comes back.
        std::fs::remove_file(socket_path()).unwrap();
        std::thread::sleep(CHECK * 10);
        assert!(forward(&[Msg::Show]));
        cleanup();
        assert!(!socket_path().exists());
        // A copy that does not listen leaves the socket of the one that does.
        drop(std::os::unix::net::UnixListener::bind(socket_path()).unwrap());
        cleanup();
        assert!(socket_path().exists());
        std::fs::remove_file(socket_path()).unwrap();
    }

    #[test]
    fn only_one_copy_can_hold_the_lock() {
        let path = std::env::temp_dir().join(format!("adam-lock-test-{}", std::process::id()));
        let first = lock(&path).expect("free");
        assert!(first.is_some());
        assert!(lock(&path).is_none(), "held by the first");
        drop(first);
        assert!(lock(&path).is_some(), "free again");
        let _ = std::fs::remove_file(&path);
    }
}
