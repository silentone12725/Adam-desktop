//! What can replace itself here, the download, and the small helper that installs once Adam has quit.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use super::feed::Package;

/// How this copy was installed, as far as replacing it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The `.run` installer, in the user's folder.
    Run(PathBuf),
    AppImage(PathBuf),
    /// The Windows setup program; the folder it installed into.
    WindowsSetup(PathBuf),
    /// A store package, a system install or a development build: told about, not replaced.
    Manual,
}

impl Kind {
    /// The manifest's name for the package that replaces this copy.
    pub fn package(&self) -> Option<&'static str> {
        match self {
            Kind::Run(_) => Some("run"),
            Kind::AppImage(_) => Some("appimage"),
            Kind::WindowsSetup(_) => Some("windows-setup"),
            Kind::Manual => None,
        }
    }
}

/// What detection looks at.
pub struct Place {
    pub windows: bool,
    pub exe_dir: PathBuf,
    pub appimage: Option<PathBuf>,
    pub flatpak: bool,
    /// Where the `.run` installer puts a user's install.
    pub run_dir: Option<PathBuf>,
}

impl Place {
    pub fn here() -> Place {
        let env = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
        let home = env("HOME");
        Place {
            windows: cfg!(windows),
            exe_dir: std::env::current_exe()
                .ok()
                .and_then(|e| e.parent().map(Path::to_path_buf))
                .unwrap_or_default(),
            appimage: env("APPIMAGE"),
            flatpak: env("FLATPAK_ID").is_some(),
            run_dir: env("XDG_DATA_HOME")
                .or_else(|| home.map(|h| h.join(".local/lib")))
                .map(|d| d.join("adam")),
        }
    }
}

/// A file can be created beside what is to be replaced.
fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".adam-write-{}", std::process::id()));
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    let _ = std::fs::remove_file(probe);
    made
}

pub fn detect(p: &Place) -> Kind {
    if p.windows {
        let setup = p.exe_dir.join("Uninstall Adam.exe").is_file() && writable(&p.exe_dir);
        return if setup {
            Kind::WindowsSetup(p.exe_dir.clone())
        } else {
            Kind::Manual
        };
    }
    if p.flatpak {
        return Kind::Manual;
    }
    // An AppImage started from inside another one inherits APPIMAGE: ours runs from its own mount, never the run folder.
    let installed = p
        .run_dir
        .as_ref()
        .is_some_and(|d| *d == p.exe_dir && d.join(".version").is_file() && writable(d));
    if installed {
        return Kind::Run(p.exe_dir.clone());
    }
    match &p.appimage {
        Some(image)
            if p.exe_dir.ends_with("usr/lib/adam") && image.is_file() && image.parent().is_some_and(writable) =>
        {
            Kind::AppImage(image.clone())
        }
        _ => Kind::Manual,
    }
}

/// The file is the manifest's: its size and SHA-256.
pub fn matches(path: &Path, package: &Package) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    if f.metadata().map_or(true, |m| m.len() != package.size) {
        return false;
    }
    let mut hash = Sha256::new();
    std::io::copy(&mut f, &mut hash).is_ok() && hex(&hash.finalize()).eq_ignore_ascii_case(&package.sha256)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Writes `body` to `dir/<name>`, by way of a `.part` file that only takes the name once the size and sum are right.
/// `progress` hears the bytes so far.
pub fn save(
    body: &mut dyn Read,
    package: &Package,
    dir: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
) -> Result<PathBuf, String> {
    let io = |e: std::io::Error| format!("the update could not be saved: {e}");
    std::fs::create_dir_all(dir).map_err(io)?;
    let path = dir.join(&package.name);
    let part = dir.join(format!("{}.part", package.name));
    let result = (|| {
        let mut out = std::fs::File::create(&part).map_err(io)?;
        let mut hash = Sha256::new();
        let mut got = 0u64;
        let mut buf = vec![0u8; 128 << 10];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".to_owned());
            }
            let n = body.read(&mut buf).map_err(|e| format!("the download stopped: {e}"))?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > package.size {
                return Err("the download is larger than the release says".to_owned());
            }
            hash.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(io)?;
            progress(got);
        }
        if got != package.size {
            return Err("the download is incomplete".to_owned());
        }
        if !hex(&hash.finalize()).eq_ignore_ascii_case(&package.sha256) {
            return Err("the download does not match the release".to_owned());
        }
        out.sync_all().map_err(io)?;
        std::fs::rename(&part, &path).map_err(io)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result.map(|()| path)
}

/// Waits for Adam to quit, installs, and starts it again. Every path is an argument, never part of the script.
const UNIX: &str = r#"
pid=$1 kind=$2 file=$3 target=$4 log=$5
shift 5
while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
case "$kind" in
run)
    sh "$file" --force --no-tray-check >"$log" 2>&1
    exec "$target/adam" "$@" >/dev/null 2>&1 ;;
appimage)
    { cp -- "$file" "$target.new" && chmod 755 "$target.new" && mv -f -- "$target.new" "$target"; } >"$log" 2>&1 ||
        rm -f -- "$target.new"
    exec "$target" "$@" >/dev/null 2>&1 ;;
esac
"#;

const POWERSHELL: &str = "Wait-Process -Id $env:ADAM_UPD_PID -ErrorAction SilentlyContinue; \
    Start-Process -FilePath $env:ADAM_UPD_FILE -ArgumentList ('/S /UPDATE /D=' + $env:ADAM_UPD_DIR) -Wait; \
    $exe = Join-Path $env:ADAM_UPD_DIR 'Adam.exe'; \
    if ($env:ADAM_UPD_HIDDEN) { Start-Process -FilePath $exe -ArgumentList '--hidden' } else { Start-Process -FilePath $exe }";

/// The helper that installs `file` over this copy after process `pid` has ended. None where nothing can be replaced.
pub fn helper(kind: &Kind, file: &Path, pid: u32, hidden: bool) -> Option<Command> {
    match kind {
        Kind::Run(target) | Kind::AppImage(target) => {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", UNIX, "adam-update", &pid.to_string(), kind.package()?]);
            c.arg(file).arg(target).arg(file.with_extension("log"));
            if hidden {
                c.arg("--hidden");
            }
            c.current_dir("/");
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut c, 0);
            // Nothing this copy had open goes on to the helper or the new copy: an AppImage stays mounted while anything
            // holds the pipe its runtime passed down, so each update would leave the one before mounted.
            #[cfg(target_os = "linux")]
            // SAFETY: one system call, which may run between fork and exec.
            unsafe {
                std::os::unix::process::CommandExt::pre_exec(&mut c, || {
                    libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, libc::CLOSE_RANGE_CLOEXEC);
                    Ok(())
                });
            }
            Some(c)
        }
        Kind::WindowsSetup(dir) => {
            let mut c = Command::new("powershell.exe");
            c.args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                POWERSHELL,
            ]);
            c.env("ADAM_UPD_PID", pid.to_string())
                .env("ADAM_UPD_FILE", file)
                .env("ADAM_UPD_DIR", dir);
            if hidden {
                c.env("ADAM_UPD_HIDDEN", "1");
            }
            #[cfg(windows)]
            std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // no console window
            Some(c)
        }
        Kind::Manual => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(body: &[u8]) -> Package {
        Package {
            name: "adam.run".into(),
            size: body.len() as u64,
            sha256: hex(&Sha256::digest(body)),
            url: String::new(),
        }
    }

    #[test]
    fn only_a_whole_matching_download_takes_the_name() {
        let dir = tempfile::tempdir().unwrap();
        let go = AtomicBool::new(false);
        let p = package(b"new build");
        for bad in [&b"new"[..], b"new buildx", b"new bUild"] {
            assert!(save(&mut &bad[..], &p, dir.path(), &go, &mut |_| {}).is_err());
            assert_eq!(
                std::fs::read_dir(dir.path()).unwrap().count(),
                0,
                "nothing is left behind"
            );
        }
        let mut seen = 0;
        let path = save(&mut &b"new build"[..], &p, dir.path(), &go, &mut |n| seen = n).unwrap();
        assert!(matches(&path, &p) && seen == 9);
        std::fs::write(&path, b"new bUild").unwrap();
        assert!(!matches(&path, &p), "a changed file is not used");
        let stop = AtomicBool::new(true);
        assert_eq!(
            save(&mut &b"new build"[..], &p, dir.path(), &stop, &mut |_| {}),
            Err("cancelled".into())
        );
    }

    #[test]
    fn each_way_of_installing_is_told_apart() {
        let d = tempfile::tempdir().unwrap();
        let run = d.path().join("lib/adam");
        std::fs::create_dir_all(&run).unwrap();
        let place = |exe_dir: PathBuf| Place {
            windows: false,
            exe_dir,
            appimage: None,
            flatpak: false,
            run_dir: Some(run.clone()),
        };
        assert_eq!(detect(&place(run.clone())), Kind::Manual, "no installer marker yet");
        std::fs::write(run.join(".version"), "0.2.0").unwrap();
        assert_eq!(detect(&place(run.clone())), Kind::Run(run.clone()));
        assert_eq!(detect(&place(d.path().join("target/debug"))), Kind::Manual);
        assert_eq!(
            detect(&Place {
                flatpak: true,
                ..place(run.clone())
            }),
            Kind::Manual
        );
        let image = d.path().join("Adam.AppImage");
        std::fs::write(&image, "x").unwrap();
        let mounted = Place {
            appimage: Some(image.clone()),
            ..place(d.path().join("mnt/usr/lib/adam"))
        };
        assert_eq!(detect(&mounted), Kind::AppImage(image.clone()));
        // Run from a terminal inside another AppImage: its APPIMAGE is not ours.
        assert_eq!(
            detect(&Place {
                appimage: Some(image),
                ..place(d.path().join("target/debug"))
            }),
            Kind::Manual
        );
        let win = d.path().join("win");
        std::fs::create_dir_all(&win).unwrap();
        let windows = |dir: &Path| Place {
            windows: true,
            ..place(dir.to_path_buf())
        };
        assert_eq!(detect(&windows(&win)), Kind::Manual);
        std::fs::write(win.join("Uninstall Adam.exe"), "x").unwrap();
        assert_eq!(detect(&windows(&win)), Kind::WindowsSetup(win));
    }

    #[cfg(unix)]
    #[test]
    fn the_helper_swaps_an_appimage_after_the_app_is_gone() {
        let d = tempfile::tempdir().unwrap();
        let (new, image, out) = (
            d.path().join("new"),
            d.path().join("Adam.AppImage"),
            d.path().join("ran"),
        );
        std::fs::write(&image, "#!/bin/sh\n").unwrap();
        std::fs::write(&new, format!("#!/bin/sh\necho \"new $*\" > '{}'\n", out.display())).unwrap();
        let mut gone = Command::new("true").spawn().unwrap();
        let pid = gone.id();
        gone.wait().unwrap();
        let status = helper(&Kind::AppImage(image.clone()), &new, pid, true)
            .unwrap()
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read_to_string(out).unwrap(), "new --hidden\n");
        assert!(std::fs::read_to_string(image).unwrap().contains("echo"));
    }
}
