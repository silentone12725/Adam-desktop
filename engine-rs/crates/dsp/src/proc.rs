//! Small process helpers shared by the stages: `exec.LookPath`, Go's exit-status text, and a kill-on-cancel watcher.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bad_apple_core::context::Context;

/// `exec.LookPath`: the executable `name` names, searching `path` for a bare name.
pub(crate) fn look_path_in(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let is_exe = |p: &std::path::Path| {
        p.metadata().is_ok_and(|m| {
            m.is_file() && {
                #[cfg(unix)]
                {
                    std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0
                }
                #[cfg(not(unix))]
                {
                    true
                }
            }
        })
    };
    if name.contains('/') || name.contains(std::path::MAIN_SEPARATOR) {
        let p = PathBuf::from(name);
        return is_exe(&p).then_some(p);
    }
    // A bare name is `name.exe` on Windows.
    let file = if std::path::Path::new(name).extension().is_none() {
        format!("{name}{}", std::env::consts::EXE_SUFFIX)
    } else {
        name.to_owned()
    };
    std::env::split_paths(path?).map(|d| d.join(&file)).find(|p| is_exe(p))
}

/// `exec.ExitError`'s text: "exit status 1", or "signal: killed" for a tool a signal ended.
pub(crate) fn exit_text(status: ExitStatus) -> String {
    if let Some(code) = status.code() {
        return format!("exit status {code}");
    }
    #[cfg(unix)]
    if let Some(sig) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return match sig {
            1 => "signal: hangup".into(),
            2 => "signal: interrupt".into(),
            6 => "signal: aborted".into(),
            9 => "signal: killed".into(),
            11 => "signal: segmentation fault".into(),
            13 => "signal: broken pipe".into(),
            15 => "signal: terminated".into(),
            n => format!("signal: {n}"),
        };
    }
    status.to_string()
}

/// `exec.CommandContext`'s cancellation: kills the child when `ctx` ends, until [`Watch::finish`].
pub(crate) struct Watch {
    done: Arc<AtomicBool>,
    killed: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Watch {
    pub fn new(ctx: &Context, child: Arc<Mutex<Child>>) -> Watch {
        let done = Arc::new(AtomicBool::new(false));
        let killed = Arc::new(AtomicBool::new(false));
        let (d, k, ctx) = (done.clone(), killed.clone(), ctx.clone());
        let handle = std::thread::spawn(move || {
            while !d.load(Ordering::SeqCst) {
                if ctx.err().is_some() {
                    k.store(true, Ordering::SeqCst);
                    let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        Watch {
            done,
            killed,
            handle: Some(handle),
        }
    }

    /// Stops watching; whether the child was killed because the context ended.
    pub fn finish(mut self) -> bool {
        self.done.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        self.killed.load(Ordering::SeqCst)
    }
}

/// Waits for `child` (shared with a [`Watch`]) to exit.
pub(crate) fn wait_shared(child: &Arc<Mutex<Child>>) -> std::io::Result<ExitStatus> {
    loop {
        if let Some(s) = child.lock().unwrap_or_else(|e| e.into_inner()).try_wait()? {
            return Ok(s);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
