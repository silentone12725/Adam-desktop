//! A desktop notification on Linux. (On Windows the tray icon shows it: `tray.rs`.)

use std::sync::mpsc::Sender;

use super::Pressed;

/// Shows `title` and `body`. With `not_now`, and where the notification service has buttons, one with that label is
/// added. Presses are sent to `to`.
#[cfg(target_os = "linux")]
pub fn show(title: String, body: String, open: String, not_now: Option<String>, to: Sender<Pressed>) {
    std::thread::spawn(move || {
        if let Err(e) = send(&title, &body, &open, not_now.as_deref(), &to) {
            log::warn!("notification: {e}");
        }
    });
}

#[cfg(target_os = "linux")]
fn send(title: &str, body: &str, open: &str, not_now: Option<&str>, to: &Sender<Pressed>) -> zbus::Result<()> {
    use std::collections::HashMap;
    use zbus::zvariant::Value;

    let bus = zbus::blocking::Connection::session()?;
    let proxy = zbus::blocking::Proxy::new(
        &bus,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )?;
    let capabilities: Vec<String> = proxy.call("GetCapabilities", &())?;
    let mut actions = Vec::new();
    if capabilities.iter().any(|c| c == "actions") {
        actions.extend(["default", open]);
        if let Some(label) = not_now {
            actions.extend(["notnow", label]);
        }
    }
    // Listening starts before the notification exists, so a quick press is not missed.
    let signals = proxy.receive_all_signals()?;
    let hints: HashMap<&str, Value> = HashMap::new();
    let id: u32 = proxy.call("Notify", &("Adam", 0u32, "adam", title, body, &actions, hints, -1i32))?;
    for signal in signals {
        let member = signal.header().member().map(|m| m.to_string()).unwrap_or_default();
        match member.as_str() {
            "ActionInvoked" => {
                let (of, key): (u32, String) = signal.body().deserialize()?;
                if of == id {
                    let _ = to.send(if key == "notnow" {
                        Pressed::NotNow
                    } else {
                        Pressed::Open
                    });
                    break;
                }
            }
            "NotificationClosed" => {
                let (of, _): (u32, u32) = signal.body().deserialize()?;
                if of == id {
                    break;
                }
            }
            _ => {}
        }
    }
    Ok(())
}
