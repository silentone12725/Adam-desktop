//! The `engine-rs` binary as its parent runs it: it starts, serves on loopback and stops when asked.
//!
//! The child gets an empty environment with its own HOME and XDG folders, a proxy that leads nowhere (so nothing leaves
//! the machine) and a fake DRM library built from `drm-sys/tests/fake_drm.c`.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_engine-rs");

fn command(dir: &Path, port: &str) -> Command {
    let mut c = Command::new(BIN);
    c.args(["--api", port]).current_dir(dir).env_clear();
    for name in ["PATH", "LLVM_PROFILE_FILE", "LD_LIBRARY_PATH"] {
        if let Some(v) = std::env::var_os(name) {
            c.env(name, v);
        }
    }
    for name in [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "XDG_DATA_HOME",
        "XDG_RUNTIME_DIR",
        "TMPDIR",
    ] {
        let p = dir.join(name.to_lowercase());
        std::fs::create_dir_all(&p).unwrap();
        c.env(name, p);
    }
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        c.env(name, "http://127.0.0.1:9");
    }
    c.env("ADAM_AUTOEQ_WARM", "0")
        .env("ADAM_ALSA_DEVICE", "null")
        .env("ADAM_ALSA_SHARED_DEVICE", "null")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    c
}

/// A port nothing holds at this moment.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Running {
    child: Child,
    log: Arc<Mutex<String>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn(mut c: Command) -> Running {
    let mut child = c.spawn().unwrap();
    let err = child.stderr.take().unwrap();
    let log = Arc::new(Mutex::new(String::new()));
    let sink = log.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            let mut s = sink.lock().unwrap();
            s.push_str(&line);
            s.push('\n');
        }
    });
    Running { child, log }
}

impl Running {
    fn log(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    fn wait_for_port(&mut self, port: u16) {
        let until = Instant::now() + Duration::from_secs(30);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(
                self.child.try_wait().unwrap().is_none(),
                "the engine left: {}",
                self.log()
            );
            assert!(Instant::now() < until, "never listened: {}", self.log());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn exit_code(&mut self) -> Option<i32> {
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                std::thread::sleep(Duration::from_millis(50)); // the last log lines
                return s.code();
            }
            assert!(Instant::now() < until, "still running: {}", self.log());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// `drm/libdrm_client.so` in the working folder, which is where an unconfigured engine looks.
fn fake_drm(dir: &Path) -> bool {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../drm-sys/tests/fake_drm.c");
    std::fs::create_dir_all(dir.join("drm")).unwrap();
    Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(dir.join("drm/libdrm_client.so"))
        .arg(src)
        .arg("-lpthread")
        .status()
        .is_ok_and(|s| s.success())
}

/// What a signed-in profile leaves in the engine's session folder, and the linker folder next to the library: the engine
/// then starts the (fake) backend by itself and reports its state.
fn signed_in(dir: &Path) {
    for (file, text) in [
        ("drm/files/session-ready", "1"),
        ("drm/files/mpl_db/accounts.sqlitedb", "x"),
        ("drm/files/MUSIC_TOKEN", "token"),
        ("drm/files/STOREFRONT_ID", "143441"),
        ("drm/hybris-linker/q.so", ""),
        ("drm/rootfs/system/lib64/libc.so", ""),
    ] {
        let p = dir.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

/// The body of a request to the running engine, when `curl` is there to make it.
fn get(port: u16, path: &str) -> Option<String> {
    let out = Command::new("curl")
        .args(["-ks", "--noproxy", "*", "--max-time", "10"])
        .arg(format!("https://127.0.0.1:{port}{path}"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn it_serves_until_its_parent_closes_stdin_and_holds_the_session_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let drm = fake_drm(dir.path());
    signed_in(dir.path());
    let port = free_port();
    let mut c = command(dir.path(), &port.to_string());
    c.env("ADAM_EXIT_ON_STDIN_EOF", "1").env("ADAM_API_TOKEN", "");
    let mut engine = spawn(c);
    engine.wait_for_port(port);
    if let Some(body) = get(port, "/api/v1/status") {
        assert!(body.starts_with('{'), "{body}");
        for path in ["/api/v1/capabilities", "/api/v1/drm/status", "/api/v1/cache/playback"] {
            assert!(get(port, path).is_some_and(|b| !b.is_empty()), "{path}");
        }
    }
    if drm {
        assert!(engine.log().contains("DRM backend name=adamplay"), "{}", engine.log());
        // The auto-start runs in the background; give it the moment it takes with a library that answers at once.
        std::thread::sleep(Duration::from_millis(500));
        // A second engine on the same session folder is refused.
        let mut other = spawn(command(dir.path(), &free_port().to_string()));
        assert_eq!(other.exit_code(), Some(1));
        assert!(other.log().contains("session lock"), "{}", other.log());
    }
    drop(engine.child.stdin.take());
    assert_eq!(engine.exit_code(), Some(0), "{}", engine.log());
    assert!(engine.log().contains("parent closed stdin"), "{}", engine.log());
}

#[test]
fn a_signal_stops_it_cleanly_and_a_broken_config_means_defaults() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.yaml"), "alac-max: [unclosed").unwrap();
    let port = free_port();
    let mut engine = spawn(command(dir.path(), &port.to_string()));
    engine.wait_for_port(port);
    assert!(engine.log().contains("using defaults"), "{}", engine.log());
    assert!(engine.log().contains("DRM features disabled"), "{}", engine.log());
    // The signal handlers are installed by a thread that may still be starting.
    std::thread::sleep(Duration::from_millis(500));
    let pid = engine.child.id().to_string();
    assert!(Command::new("kill").args(["-TERM", &pid]).status().unwrap().success());
    assert_eq!(engine.exit_code(), Some(0), "{}", engine.log());
    assert!(engine.log().contains("signal"), "{}", engine.log());
}

#[test]
fn a_port_that_cannot_be_listened_on_is_a_failed_start() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = spawn(command(dir.path(), "70000"));
    assert_eq!(engine.exit_code(), Some(1));
    assert!(engine.log().contains("invalid port"), "{}", engine.log());

    let held = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port().to_string();
    let mut engine = spawn(command(dir.path(), &port));
    assert_eq!(engine.exit_code(), Some(1), "{}", engine.log());
    assert!(engine.log().contains("failed to start"), "{}", engine.log());

    let mut help = command(dir.path(), "1");
    help.arg("--nonsense");
    let out = help.output().unwrap();
    let mut text = String::new();
    out.stderr.as_slice().read_to_string(&mut text).unwrap();
    assert!(!out.status.success() && text.contains("not defined"), "{text}");
}
