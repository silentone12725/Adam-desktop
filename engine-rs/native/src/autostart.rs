//! Launch at login: an XDG autostart entry on Linux, the current user's `Run` key on Windows. Both start this binary and
//! are removed again when the setting is turned off.

#[cfg(any(not(windows), test))]
use std::path::PathBuf;

/// The Linux autostart file.
#[cfg(any(not(windows), test))]
pub fn desktop_entry() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("autostart").join("adam-native.desktop")
}

/// The text of the Linux autostart file for `exe`.
#[cfg(any(not(windows), test))]
pub fn desktop_text(exe: &std::path::Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Adam\nExec=\"{}\"\nX-GNOME-Autostart-enabled=true\n",
        exe.display()
    )
}

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

/// The arguments of `reg add` that make Windows start `exe` at sign-in.
#[cfg(any(windows, test))]
pub fn reg_add_args(exe: &std::path::Path) -> Vec<String> {
    vec![
        "add".into(),
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run".into(),
        "/v".into(),
        "Adam".into(),
        "/t".into(),
        "REG_SZ".into(),
        "/d".into(),
        format!("\"{}\"", exe.display()),
        "/f".into(),
    ]
}

#[cfg(windows)]
fn reg(args: &[String]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("reg")
        .args(args)
        .creation_flags(0x0800_0000) // no console window
        .output()
        .is_ok_and(|o| o.status.success())
}

/// What the registry said, so that drawing Settings does not run `reg` at every frame: 0 unasked, 1 off, 2 on.
#[cfg(windows)]
static KNOWN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn enabled() -> bool {
    #[cfg(windows)]
    {
        use std::sync::atomic::Ordering::Relaxed;
        match KNOWN.load(Relaxed) {
            0 => {
                let on = reg(&["query".into(), RUN_KEY.into(), "/v".into(), "Adam".into()]);
                KNOWN.store(1 + u8::from(on), Relaxed);
                on
            }
            v => v == 2,
        }
    }
    #[cfg(not(windows))]
    {
        desktop_entry().is_file()
    }
}

pub fn set(on: bool) {
    #[cfg(windows)]
    {
        // Asked again after the change: it may not have taken.
        KNOWN.store(0, std::sync::atomic::Ordering::Relaxed);
        if on {
            if let Ok(exe) = std::env::current_exe() {
                reg(&reg_add_args(&exe));
            }
        } else {
            reg(&["delete".into(), RUN_KEY.into(), "/v".into(), "Adam".into(), "/f".into()]);
        }
    }
    #[cfg(not(windows))]
    {
        let f = desktop_entry();
        if !on {
            let _ = std::fs::remove_file(f);
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(f, desktop_text(&exe));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_linux_entry_runs_the_binary() {
        let t = desktop_text(std::path::Path::new("/opt/adam/adam-native"));
        assert!(t.contains("Exec=\"/opt/adam/adam-native\""));
        assert!(t.starts_with("[Desktop Entry]"));
    }

    #[test]
    fn the_windows_key_holds_the_quoted_path() {
        let a = reg_add_args(std::path::Path::new(r"C:\Program Files\Adam\adam-native.exe"));
        assert_eq!(a[0], "add");
        assert!(a[1].starts_with(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run"));
        let d = a.iter().position(|x| x == "/d").unwrap();
        assert_eq!(a[d + 1], "\"C:\\Program Files\\Adam\\adam-native.exe\"");
        assert!(a.contains(&"/f".to_string()));
    }
}
