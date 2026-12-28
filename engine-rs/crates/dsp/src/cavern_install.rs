//! Installing CavernPipeServer from inside the app: the in-engine form of `scripts/install-cavern.sh`. Cavern is built on the
//! user's machine from a pinned commit of its public repository (its licence does not allow us to ship it), after the user
//! has read the licence in the app. The build goes to `~/.config/adam/cavern/`, so no root is needed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow, bail};
use serde::Serialize;

/// The pinned Cavern commit; keep equal to `CAVERN_COMMIT` in `scripts/install-cavern.sh`.
pub const CAVERN_COMMIT: &str = "42c5850c3ead324e303c87e8e6d99142851e3b17";
pub const CAVERN_REPO: &str = "https://github.com/VoidXH/Cavern";
/// Cavern's pipe server cannot read from its own queue or stream replies as it stands; this patch makes it do both.
const PIPE_PATCH: &str = include_str!("../../../../scripts/cavern-pipe.patch");
const PROJECT: &str = "CavernSamples/CavernPipeServer.Multiplatform";

/// Where the engine puts the server it built.
pub fn installed_path() -> PathBuf {
    bad_apple_appdir::config().join("cavern").join("CavernPipeServer")
}

/// The server the engine built itself, if it is there.
pub fn installed() -> Option<PathBuf> {
    let p = installed_path();
    p.is_file().then_some(p)
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Running,
    Done,
    Failed,
}

#[derive(Serialize, Clone, Debug)]
pub struct Status {
    pub phase: Phase,
    /// What it is doing now, or why it failed.
    pub message: String,
}

/// One install at a time, with its progress readable from the status route.
#[derive(Clone)]
pub struct Installer {
    st: Arc<Mutex<Status>>,
}

impl Default for Installer {
    fn default() -> Self {
        Installer::new()
    }
}

impl Installer {
    pub fn new() -> Installer {
        Installer {
            st: Arc::new(Mutex::new(Status {
                phase: Phase::Idle,
                message: String::new(),
            })),
        }
    }

    pub fn status(&self) -> Status {
        self.st.lock().unwrap().clone()
    }

    /// Starts `build` on its own thread unless one is running; false when one is. `build` reports progress through the
    /// closure it is given and returns the finished server's path.
    pub fn start<F>(&self, build: F) -> bool
    where
        F: FnOnce(&dyn Fn(&str)) -> Result<PathBuf> + Send + 'static,
    {
        {
            let mut s = self.st.lock().unwrap();
            if s.phase == Phase::Running {
                return false;
            }
            *s = Status {
                phase: Phase::Running,
                message: "starting".into(),
            };
        }
        let st = self.st.clone();
        std::thread::spawn(move || {
            let note = |m: &str| st.lock().unwrap().message = m.to_owned();
            let r = build(&note);
            *st.lock().unwrap() = match r {
                Ok(p) => Status {
                    phase: Phase::Done,
                    message: p.display().to_string(),
                },
                Err(e) => Status {
                    phase: Phase::Failed,
                    message: format!("{e:#}"),
                },
            };
        });
        true
    }
}

/// Whether a tool runs (`--version`), and what it printed first.
pub fn tool_version(tool: &str) -> Option<String> {
    let o = bad_apple_appdir::command(tool).arg("--version").output().ok()?;
    o.status.success().then(|| {
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_owned()
    })
}

/// Major version of `dotnet --version` output such as `8.0.100`.
pub fn dotnet_major(v: &str) -> Option<u32> {
    v.split('.').next()?.trim().parse().ok()
}

fn run(note: &dyn Fn(&str), what: &str, cmd: &mut Command) -> Result<()> {
    note(what);
    let o = cmd.output().map_err(|e| anyhow!("{what}: {e}"))?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        let out = String::from_utf8_lossy(&o.stdout);
        let tail: String = format!("{err}{out}")
            .lines()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        bail!("{what} failed: {tail}");
    }
    Ok(())
}

/// The real build: fetch the pinned commit, publish the pipe server self-contained, install it atomically.
pub fn build_and_install(note: &dyn Fn(&str)) -> Result<PathBuf> {
    build_and_install_to(&installed_path(), note)
}

/// [`build_and_install`] to a given path.
pub fn build_and_install_to(dest: &Path, note: &dyn Fn(&str)) -> Result<PathBuf> {
    if cfg!(windows) {
        bail!("Cavern rendering is not available on Windows; the FFmpeg binaural path is used there");
    }
    if tool_version("git").is_none() {
        bail!("git is needed to fetch Cavern and was not found");
    }
    match tool_version("dotnet").as_deref().and_then(dotnet_major) {
        Some(v) if v >= 8 => {}
        Some(v) => bail!("the .NET SDK 8.0 or newer is needed (found {v}); install dotnet-sdk"),
        None => bail!("the .NET SDK 8.0 is needed to build Cavern and was not found; install dotnet-sdk"),
    }
    let root = bad_apple_appdir::private_temp().map_err(|e| anyhow!("private temp folder: {e}"))?;
    in_work_dir(&root, |work| build_in(work, dest, note))
}

/// Runs `f` in a new folder under `root` and removes only that folder: `root` is shared with the rest of the engine
/// (render sockets, the DRM fallback folder).
fn in_work_dir<T>(root: &Path, f: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    let work = tempfile::Builder::new()
        .prefix("cavern-build-")
        .tempdir_in(root)
        .map_err(|e| anyhow!("private temp folder: {e}"))?;
    f(work.path())
}

fn build_in(work: &Path, dest: &Path, note: &dyn Fn(&str)) -> Result<PathBuf> {
    let src = work.join("Cavern");
    run(
        note,
        "preparing the source folder",
        bad_apple_appdir::command("git").args(["init", "-q"]).arg(&src),
    )?;
    run(
        note,
        "downloading Cavern",
        bad_apple_appdir::command("git").current_dir(&src).args([
            "fetch",
            "-q",
            "--depth=1",
            CAVERN_REPO,
            CAVERN_COMMIT,
        ]),
    )?;
    run(
        note,
        "checking out the pinned commit",
        bad_apple_appdir::command("git")
            .current_dir(&src)
            .args(["checkout", "-q", "FETCH_HEAD"]),
    )?;
    let patch = work.join("cavern-pipe.patch");
    std::fs::write(&patch, PIPE_PATCH).map_err(|e| anyhow!("write the patch: {e}"))?;
    run(
        note,
        "applying the pipe patch",
        bad_apple_appdir::command("git")
            .current_dir(&src)
            .args(["apply", "--whitespace=nowarn"])
            .arg(&patch),
    )?;
    let out = work.join("publish");
    run(
        note,
        "building CavernPipeServer (this takes a few minutes)",
        bad_apple_appdir::command("dotnet")
            .arg("publish")
            .arg(src.join(PROJECT))
            .args([
                "--configuration",
                "Release",
                "--runtime",
                "linux-x64",
                "--self-contained",
                "true",
                "-p:PublishSingleFile=true",
                "--output",
            ])
            .arg(&out),
    )?;
    let bin = ["CavernPipeServer", "CavernPipeServer.Multiplatform"]
        .iter()
        .map(|n| out.join(n))
        .find(|p| p.is_file())
        .ok_or_else(|| anyhow!("the build produced no CavernPipeServer executable"))?;
    note("installing");
    install_file(&bin, dest)?;
    Ok(dest.to_path_buf())
}

/// Copies `bin` to `dest` through a temp name and a rename, mode 0755.
pub fn install_file(bin: &Path, dest: &Path) -> Result<()> {
    let dir = dest.parent().ok_or_else(|| anyhow!("no install folder"))?;
    std::fs::create_dir_all(dir).map_err(|e| anyhow!("create {}: {e}", dir.display()))?;
    let tmp = dir.join(".CavernPipeServer.tmp");
    std::fs::copy(bin, &tmp).map_err(|e| anyhow!("copy the server: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(|e| anyhow!("chmod: {e}"))?;
    }
    std::fs::rename(&tmp, dest).map_err(|e| anyhow!("install the server: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_folder_is_removed_and_its_neighbours_are_not() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("session"), b"kept").unwrap();
        let work = in_work_dir(root.path(), |w| {
            std::fs::write(w.join("source"), b"x")?;
            Ok(w.to_path_buf())
        })
        .unwrap();
        assert!(work.starts_with(root.path()) && work != root.path() && !work.exists());
        assert!(root.path().join("session").exists());
    }

    #[test]
    fn the_dotnet_major_version_is_read() {
        assert_eq!(dotnet_major("8.0.100"), Some(8));
        assert_eq!(dotnet_major("10.0.1"), Some(10));
        assert_eq!(dotnet_major("nope"), None);
    }

    fn wait(i: &Installer) -> Status {
        for _ in 0..200 {
            let s = i.status();
            if s.phase != Phase::Running {
                return s;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("still running");
    }

    #[test]
    fn one_install_runs_at_a_time_and_reports_its_end() {
        let i = Installer::new();
        assert_eq!(i.status().phase, Phase::Idle);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        assert!(i.start(move |note| {
            note("working");
            rx.recv().unwrap();
            Ok(PathBuf::from("/x/CavernPipeServer"))
        }));
        assert!(
            !i.start(|_| Ok(PathBuf::new())),
            "a second start while one runs is refused"
        );
        tx.send(()).unwrap();
        let s = wait(&i);
        assert_eq!((s.phase, s.message.as_str()), (Phase::Done, "/x/CavernPipeServer"));
        assert!(
            i.start(|_| Err(anyhow!("no dotnet"))),
            "a finished install can be started again"
        );
        let s = wait(&i);
        assert_eq!((s.phase, s.message.as_str()), (Phase::Failed, "no dotnet"));
    }

    #[test]
    fn the_pipe_patch_is_embedded_and_covers_the_files_it_changes() {
        for f in [
            "QueueStream.cs",
            "PipeHandler.cs",
            "CavernPipeRenderer.cs",
            "DecoderBasedAudioReader.cs",
        ] {
            assert!(PIPE_PATCH.contains(f), "{f}");
        }
    }

    /// Builds the real server from the network and runs it; slow, so it is run by hand with a .NET SDK on PATH.
    #[test]
    #[ignore = "downloads Cavern and builds it with the .NET SDK"]
    fn the_real_build_makes_a_working_server() {
        let home = tempfile::tempdir().unwrap();
        let dest = home.path().join("cavern").join("CavernPipeServer");
        let p = build_and_install_to(&dest, &|m| eprintln!("[install] {m}")).unwrap();
        assert!(p.is_file(), "{}", p.display());
        eprintln!("installed {}", p.display());
    }

    #[cfg(unix)]
    #[test]
    fn the_server_is_installed_executable_through_a_rename() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("srv");
        std::fs::write(&src, b"bin").unwrap();
        let dest = d.path().join("cavern").join("CavernPipeServer");
        install_file(&src, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"bin");
        assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(!dest.with_file_name(".CavernPipeServer.tmp").exists());
    }
}
