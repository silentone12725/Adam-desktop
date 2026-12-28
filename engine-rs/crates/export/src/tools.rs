//! `toolcmd.go`, `tooltrust_*.go` and the tool-path rules of `ffmpeg.go`: running VLC and FFmpeg as children that a
//! cancelled job stops, and deciding which executables a request may name.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use bad_apple_core::context::Context;

/// How long a cancelled VLC or FFmpeg child gets to exit after the stop signal before it is killed.
pub const TOOL_STOP_GRACE: Duration = Duration::from_secs(2);

/// `toolCommand`: an external tool tied to the job's context. Cancelling the job (Cancel, Stop, engine shutdown) signals
/// the child to stop, then kills it after [`TOOL_STOP_GRACE`], and waiting returns promptly even if the child left pipes
/// open.
pub struct Tool {
    cmd: Command,
    ctx: Context,
}

/// A started tool.
pub struct Running {
    child: Child,
    ctx: Context,
}

impl Tool {
    pub fn new(ctx: &Context, path: &str, args: &[String]) -> Tool {
        let mut cmd = bad_apple_appdir::command(path);
        cmd.args(args);
        Tool { cmd, ctx: ctx.clone() }
    }

    /// Lets the child write to this process's own output, as the Go exporter's tools do.
    pub fn inherit_output(mut self) -> Tool {
        self.cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit());
        self
    }

    pub fn spawn(mut self) -> io::Result<Running> {
        let child = self.cmd.spawn()?;
        Ok(Running { child, ctx: self.ctx })
    }

    /// `Run`: starts the tool and waits; a failure to run or a non-zero exit is an error.
    pub fn run(self) -> io::Result<()> {
        let status = self.spawn()?.wait()?;
        if status.success() {
            Ok(())
        } else {
            Err(exit_error(status))
        }
    }

    /// `Output`: the tool's standard output, with an error for a non-zero exit.
    pub fn output(mut self) -> io::Result<Vec<u8>> {
        self.cmd.stdout(Stdio::piped()).stderr(Stdio::null());
        let mut run = self.spawn()?;
        let mut out = run.child.stdout.take().expect("piped stdout");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = out.read_to_end(&mut b);
            let _ = tx.send(b);
        });
        let status = run.wait()?;
        // A child of the tool that keeps the pipe open (a wrapper script) must not hold the caller: Go's `WaitDelay`.
        let bytes = rx
            .recv_timeout(TOOL_STOP_GRACE)
            .map_err(|_| io::Error::other("the tool's output was not closed after it exited"))?;
        if status.success() {
            Ok(bytes)
        } else {
            Err(exit_error(status))
        }
    }
}

/// `exec.ExitError`'s text: "exit status 1", or "signal: killed" for a tool a signal ended.
fn exit_error(status: ExitStatus) -> io::Error {
    if let Some(code) = status.code() {
        return io::Error::other(format!("exit status {code}"));
    }
    #[cfg(unix)]
    if let Some(sig) = std::os::unix::process::ExitStatusExt::signal(&status) {
        let name = match sig {
            1 => "hangup",
            2 => "interrupt",
            3 => "quit",
            4 => "illegal instruction",
            6 => "aborted",
            9 => "killed",
            11 => "segmentation fault",
            13 => "broken pipe",
            15 => "terminated",
            n => return io::Error::other(format!("signal: {n}")),
        };
        return io::Error::other(format!("signal: {name}"));
    }
    io::Error::other(status.to_string())
}

impl Running {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// `Wait`: the exit status. A cancelled context stops the child (SIGTERM, then a kill after the grace period; at
    /// once on Windows, where there is no signal).
    pub fn wait(mut self) -> io::Result<ExitStatus> {
        let mut stop_at: Option<Instant> = None;
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            match stop_at {
                None if self.ctx.err().is_some() => {
                    interrupt(&mut self.child);
                    stop_at = Some(Instant::now() + TOOL_STOP_GRACE);
                }
                Some(t) if Instant::now() >= t => {
                    let _ = self.child.kill();
                    return self.child.wait();
                }
                _ => {}
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// `interruptProcess`: asks a tool to stop (SIGTERM lets FFmpeg and VLC close their output); the wait kills it if it does
/// not exit in time.
#[cfg(unix)]
fn interrupt(child: &mut Child) {
    use rustix::process::{Pid, Signal, kill_process};
    if let Some(pid) = i32::try_from(child.id()).ok().and_then(Pid::from_raw) {
        let _ = kill_process(pid, Signal::TERM);
    }
}

#[cfg(not(unix))]
fn interrupt(child: &mut Child) {
    let _ = child.kill();
}

/// Whether a process with this ID is alive (signal 0).
#[cfg(unix)]
pub fn process_alive(pid: u32) -> bool {
    use rustix::process::{Pid, test_kill_process};
    i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .is_some_and(|p| test_kill_process(p).is_ok())
}

/// `exec.LookPath`: the executable `name` names, searching `PATH` for a bare name.
pub fn look_path(name: &str) -> Option<PathBuf> {
    look_path_in(name, std::env::var_os("PATH").as_deref())
}

/// [`look_path`] with the search path given (tests).
pub fn look_path_in(name: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let is_exe = |p: &Path| {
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
    if name.contains(std::path::MAIN_SEPARATOR) || name.contains('/') {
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

// ── which tools a request may name ──

/// `toolNameOK`: whether a file name is one of `names` or `<name>-<suffix>` (versioned installs).
pub fn tool_name_ok(base: &str, names: &[&str]) -> bool {
    let base = if cfg!(windows) {
        let l = base.to_lowercase();
        l.strip_suffix(".exe").unwrap_or(&l).to_owned()
    } else {
        base.to_owned()
    };
    names
        .iter()
        .any(|n| base == *n || base.strip_prefix(*n).is_some_and(|r| r.starts_with('-')))
}

/// `validToolPath`: the name rule for a tool path from a request: empty (resolve from PATH), a bare tool name, or an
/// absolute path whose file name is the tool or `<tool>-<suffix>`. Tool paths arrive in request bodies from the web page,
/// so they must not be able to point the exporter at an arbitrary executable. A pure name check;
/// [`check_tool_executable`] verifies the file itself.
pub fn valid_tool_path(p: &str, names: &[&str]) -> bool {
    if p.is_empty() {
        return true;
    }
    let abs = Path::new(p).is_absolute();
    if p.contains('\0') || (abs && crate::fs::go_clean(p) != native(p)) {
        return false;
    }
    // '/' separates path elements on every platform (Windows takes it as well as '\').
    if !abs && (p.contains(std::path::MAIN_SEPARATOR) || p.contains('/')) {
        return false; // "bin/ffmpeg": neither a bare name nor absolute
    }
    let base = Path::new(p)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    tool_name_ok(&base, names)
}

fn native(p: &str) -> String {
    if cfg!(windows) {
        p.replace('/', "\\")
    } else {
        p.to_owned()
    }
}

/// `checkToolExecutable`: that an absolute tool path is what it claims to be: a regular, executable file (after resolving
/// symlinks, which must still carry the tool's name) owned by root or the current user and not writable by anyone else,
/// in a folder nobody else can write to. A bare name is left to the PATH lookup.
pub fn check_tool_executable(p: &str, names: &[&str]) -> io::Result<()> {
    resolve_tool_executable(p, names).map(|_| ())
}

/// Whether a Windows path names a file on another machine (`\\host\share`, `//host/share`, `\\?\UNC\...`). Even looking such a
/// file up makes this machine open a connection to the host and hand over the user's credentials.
pub fn is_unc(p: &str) -> bool {
    let q = p.replace('/', "\\");
    let up = q.to_ascii_uppercase();
    up.starts_with("\\\\?\\UNC\\") || (q.starts_with("\\\\") && !q.starts_with("\\\\?\\") && !q.starts_with("\\\\.\\"))
}

/// [`check_tool_executable`], giving back the path the checks were made on (symlinks resolved). Running that path rather
/// than the one that was asked for closes the gap in which a link could be swapped for another file after the check.
pub fn resolve_tool_executable(p: &str, names: &[&str]) -> io::Result<String> {
    if p.is_empty() || !Path::new(p).is_absolute() {
        return Ok(p.to_owned());
    }
    if cfg!(windows) && is_unc(p) {
        return Err(io::Error::other(format!("{p} is on a network share")));
    }
    let resolved = std::fs::canonicalize(p).map_err(|e| io::Error::new(e.kind(), format!("{p}: {e}")))?;
    let base = resolved
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !tool_name_ok(&base, names) {
        return Err(io::Error::other(format!(
            "{p} resolves to {}, which is not the expected tool",
            resolved.display()
        )));
    }
    let info = std::fs::metadata(&resolved)?;
    check_tool_trust(&resolved, &info)?;
    Ok(resolved.to_string_lossy().into_owned())
}

/// `checkToolTrust`: a regular, executable file owned by root or the current user, not writable by anyone else, in a
/// folder nobody else can write to. (Group-writable counts: another member of the group could replace the checked file
/// between this check and the exec.)
#[cfg(unix)]
pub fn check_tool_trust(resolved: &Path, info: &std::fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let show = resolved.display();
    if !info.is_file() || info.permissions().mode() & 0o111 == 0 {
        return Err(io::Error::other(format!("{show} is not an executable file")));
    }
    if info.permissions().mode() & 0o022 != 0 {
        return Err(io::Error::other(format!("{show} is writable by other users")));
    }
    let me = rustix::process::geteuid().as_raw();
    if info.uid() != 0 && info.uid() != me {
        return Err(io::Error::other(format!("{show} is owned by another user")));
    }
    let dir = std::fs::metadata(resolved.parent().unwrap_or(Path::new("/")))?;
    if dir.permissions().mode() & 0o022 != 0 {
        return Err(io::Error::other(format!(
            "{show} is in a directory writable by other users"
        )));
    }
    if dir.uid() != 0 && dir.uid() != me {
        return Err(io::Error::other(format!(
            "{show} is in a directory owned by another user"
        )));
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn check_tool_trust(resolved: &Path, info: &std::fs::Metadata) -> io::Result<()> {
    if is_unc(&resolved.to_string_lossy()) {
        return Err(io::Error::other(format!(
            "{} is on a network share",
            resolved.display()
        )));
    }
    let is_exe = resolved.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    if !info.is_file() || !is_exe {
        return Err(io::Error::other(format!(
            "{} is not an executable file",
            resolved.display()
        )));
    }
    Ok(())
}
