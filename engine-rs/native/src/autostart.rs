//! Launch at login: an XDG autostart entry on Linux, the current user's `Run` key on Windows. Both start this program and
//! are removed again when the setting is turned off. The Linux entry has the Electron app's file name, so one it made
//! carries on. Where it used a systemd user unit or a block in the compositor's config instead (sessions that do not
//! run XDG autostart), those carry on too: they show as on here, and turning the setting off removes them.

#[cfg(any(not(windows), test))]
use std::path::PathBuf;

/// The Linux autostart file.
#[cfg(any(not(windows), test))]
pub fn desktop_entry() -> PathBuf {
    // Inside a Flatpak the config folder is the sandbox's own: the entry the desktop reads is under the home folder.
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|_| std::env::var_os("FLATPAK_ID").is_none())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("autostart").join("adam.desktop")
}

/// What starts this copy: an AppImage and a Flatpak are not the program's own path.
#[cfg(not(windows))]
fn command() -> Option<PathBuf> {
    crate::bundled::launcher()
}

#[cfg(not(windows))]
fn config_home() -> PathBuf {
    desktop_entry().parent().and_then(|p| p.parent()).map(PathBuf::from).unwrap_or_default()
}

/// The start and end lines of the Electron app's block in a compositor's config.
#[cfg(any(not(windows), test))]
const BLOCK: (&str, &str) = (">>> Adam launch at login (managed by Adam", "<<< Adam launch at login <<<");

#[cfg(any(not(windows), test))]
const CONFIGS: [&str; 7] =
    ["hypr/hyprland.conf", "sway/config", "i3/config", "niri/config.kdl", "labwc/autostart", "bspwm/bspwmrc", "river/init"];

#[cfg(any(not(windows), test))]
fn without_block(text: &str) -> String {
    let mut skip = false;
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        skip |= line.contains(BLOCK.0);
        if !skip {
            out.push_str(line);
        }
        skip &= !line.contains(BLOCK.1);
    }
    out
}

/// Whether the Electron app's unit or compositor block is there.
#[cfg(not(windows))]
fn earlier() -> bool {
    let base = config_home();
    base.join("systemd/user/adam-autostart.service").is_file()
        || CONFIGS.iter().any(|f| std::fs::read_to_string(base.join(f)).is_ok_and(|t| t.contains(BLOCK.0)))
}

#[cfg(not(windows))]
fn forget_earlier() {
    let base = config_home();
    let unit = base.join("systemd/user/adam-autostart.service");
    if unit.is_file() {
        let _ = std::process::Command::new("systemctl").args(["--user", "disable", "adam-autostart.service"]).status();
        let _ = std::fs::remove_file(unit);
        let _ = std::process::Command::new("systemctl").args(["--user", "daemon-reload"]).status();
    }
    for f in CONFIGS {
        let path = base.join(f);
        if let Ok(t) = std::fs::read_to_string(&path)
            && t.contains(BLOCK.0)
        {
            // Written through a symlink, so a dotfiles repository stays in step.
            let _ = std::fs::write(&path, without_block(&t));
        }
    }
}

/// At start: an entry left by an earlier build under another name, or one that starts an AppImage since replaced by
/// this one, is rewritten for this copy.
pub fn take_over() {
    #[cfg(all(not(windows), not(test)))]
    {
        let own = desktop_entry();
        let old = own.with_file_name("adam-native.desktop");
        if old.is_file() {
            let _ = std::fs::rename(&old, &own);
        }
        let Ok(text) = std::fs::read_to_string(&own) else { return };
        let Some(line) = text.lines().find_map(|l| l.strip_prefix("Exec=")) else { return };
        let hidden = line.ends_with(" --hidden");
        let program = line.trim_end_matches(" --hidden").trim_matches('"');
        if let Some(now) = std::env::var_os("APPIMAGE").map(PathBuf::from)
            && !std::path::Path::new(program).exists()
        {
            let new = desktop_text(&now);
            let new = if hidden { new.replace("\nX-GNOME", " --hidden\nX-GNOME") } else { new };
            let _ = std::fs::write(own, new);
        }
    }
}

/// The text of the Linux autostart file for `exe`.
#[cfg(any(not(windows), test))]
pub fn desktop_text(exe: &std::path::Path) -> String {
    let run = match std::env::var("FLATPAK_ID") {
        Ok(id) => format!("flatpak run {id}"),
        Err(_) => format!("\"{}\"", exe.display()),
    };
    format!("[Desktop Entry]\nType=Application\nName=Adam\nExec={run}\nX-GNOME-Autostart-enabled=true\n")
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
        desktop_entry().is_file() || earlier()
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
            forget_earlier();
            return;
        }
        if earlier() {
            return;
        }
        let Some(exe) = command() else { return };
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
    fn only_the_earlier_apps_block_is_cut_from_a_config() {
        let text = "bind a\n# >>> Adam launch at login (managed by Adam) >>>\nexec-once = adam\n# <<< Adam launch at login <<<\nbind b\n";
        assert_eq!(without_block(text), "bind a\nbind b\n");
        assert_eq!(without_block("bind a\n"), "bind a\n");
    }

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
