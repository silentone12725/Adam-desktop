//! The in-app keyboard shortcuts, as in the Electron app: each action has a key the user can change in Settings. They work
//! while the window has the keyboard and nothing is being typed.

use gpui::{Context, KeyDownEvent, Keystroke};

use super::App;

/// (id, label, default key). A key is GPUI's name for it, with its modifiers in front.
pub(super) const ACTIONS: [(&str, &str, &str); 16] = [
    ("playPause", "Play / Pause", "space"),
    ("next", "Next track", "ctrl-right"),
    ("previous", "Previous track", "ctrl-left"),
    ("seekForward", "Seek forward 10s", "right"),
    ("seekBack", "Seek back 10s", "left"),
    ("volUp", "Volume up", "up"),
    ("volDown", "Volume down", "down"),
    ("mute", "Mute", "m"),
    ("love", "Love / Favourite", "f"),
    ("shuffle", "Shuffle", "s"),
    ("repeat", "Repeat", "r"),
    ("lyrics", "Lyrics", "l"),
    ("queue", "Playing Next", "q"),
    ("fullscreen", "Full screen (video)", "f11"),
    ("pip", "Picture in Picture", "p"),
    ("openFiles", "Open Files", "ctrl-o"),
];

/// What is saved for an action whose key another one took.
const UNBOUND: &str = "none";

pub(super) fn enabled() -> bool {
    crate::prefs::get_bool("hotkeys", true)
}

/// The key bound to `id`; empty when another action took it.
pub(super) fn binding(id: &str) -> String {
    let default = ACTIONS.iter().find(|a| a.0 == id).map_or("", |a| a.2);
    match crate::prefs::get_str(&format!("hotkey_{id}")) {
        Some(k) if k == UNBOUND => String::new(),
        Some(k) => k,
        None => default.to_owned(),
    }
}

/// Binds `key` to `id`; whatever else had it is left without one.
pub(super) fn bind(id: &str, key: &str) {
    for (other, ..) in ACTIONS {
        if other != id && binding(other) == key {
            crate::prefs::set(&format!("hotkey_{other}"), UNBOUND.into());
        }
    }
    crate::prefs::set(&format!("hotkey_{id}"), key.into());
}

pub(super) fn reset() {
    for (id, ..) in ACTIONS {
        crate::prefs::remove(&format!("hotkey_{id}"));
    }
}

/// The name a pressed key is saved under; `None` for a modifier on its own.
pub(super) fn key_name(k: &Keystroke) -> Option<String> {
    if matches!(k.key.as_str(), "" | "control" | "shift" | "alt" | "platform" | "function" | "super") {
        return None;
    }
    let mods = [(k.modifiers.control, "ctrl-"), (k.modifiers.alt, "alt-"), (k.modifiers.platform, "super-"), (k.modifiers.shift, "shift-")];
    Some(mods.iter().filter(|m| m.0).map(|m| m.1).collect::<String>() + &k.key)
}

/// A saved key as Settings shows it.
pub(super) fn shown(key: &str) -> String {
    if key.is_empty() {
        return crate::i18n::tr("None");
    }
    key.split('-')
        .map(|p| match p {
            "ctrl" => "Ctrl".into(),
            "alt" => "Alt".into(),
            "shift" => "Shift".into(),
            "super" => "Super".into(),
            "space" => "Space".into(),
            "right" => "→".into(),
            "left" => "←".into(),
            "up" => "↑".into(),
            "down" => "↓".into(),
            "escape" => "Esc".into(),
            p if p.chars().count() == 1 => p.to_uppercase(),
            p => p[..1].to_uppercase() + &p[1..],
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

impl App {
    /// Runs the shortcut a key is bound to. True when there was one.
    pub(super) fn hotkey(&mut self, ev: &KeyDownEvent, window: &mut gpui::Window, cx: &mut Context<Self>) -> bool {
        if !enabled() || self.signin.is_some() || self.settings.is_some() {
            return false;
        }
        let Some(key) = key_name(&ev.keystroke) else { return false };
        let Some(action) = ACTIONS.iter().map(|a| a.0).find(|id| binding(id) == key) else { return false };
        let pos = self.now.as_ref().map(|n| n.live_pos());
        match action {
            "openFiles" => self.choose_files(cx),
            "playPause" => self.toggle_play(cx),
            "next" => self.skip(1, cx),
            "previous" => self.previous(cx),
            "seekForward" => {
                if let Some(p) = pos {
                    self.seek_to(p + 10_000, cx);
                }
            }
            "seekBack" => {
                if let Some(p) = pos {
                    self.seek_to((p - 10_000).max(0), cx);
                }
            }
            "volUp" | "volDown" => {
                let step = if action == "volUp" { 5 } else { -5 };
                self.volume = (self.volume + step).clamp(0, 100);
                self.muted = self.volume == 0;
                let v = self.volume;
                cx.background_executor().spawn(async move { crate::engine::set_volume(v) }).detach();
                self.show_toast(crate::i18n::tr("Volume {}%").replacen("{}", &v.to_string(), 1), cx);
            }
            "mute" => self.toggle_mute(cx),
            "love" => {
                if let Some(id) = self.now.as_ref().map(|n| n.id.clone()) {
                    let loved = self.loved.get(&id).copied().unwrap_or(false);
                    self.toggle_love(id, !loved, cx);
                }
            }
            "shuffle" => self.shuffle = !self.shuffle,
            "repeat" => self.repeat = (self.repeat + 1) % 3,
            "fullscreen" => {
                if !self.video_in_window() {
                    return false;
                }
                window.toggle_fullscreen();
            }
            "pip" => {
                if self.video_in_window() {
                    self.pop_out_mv(window, cx);
                } else if self.mv.is_some() {
                    self.pop_in_mv(cx);
                } else {
                    return false;
                }
            }
            "lyrics" => self.panel = if self.panel == 2 { 0 } else { 2 },
            _ => self.panel = if self.panel == 1 { 0 } else { 1 },
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_taken_by_one_action_is_freed_from_the_other() {
        let _g = crate::prefs::test_lock();
        reset();
        assert_eq!((binding("love"), binding("lyrics")), ("f".into(), "l".into()));
        bind("mute", "f");
        assert_eq!((binding("mute"), binding("love")), ("f".into(), String::new()));
        reset();
        assert_eq!((binding("mute"), binding("love")), ("m".into(), "f".into()));
    }

    #[test]
    fn keys_are_named_with_their_modifiers() {
        let k = Keystroke::parse("ctrl-shift-right").unwrap();
        assert_eq!(key_name(&k).as_deref(), Some("ctrl-shift-right"));
        assert_eq!(shown("ctrl-shift-right"), "Ctrl + Shift + →");
        assert_eq!(shown("space"), "Space");
        assert_eq!(shown("l"), "L");
    }

    #[test]
    fn saved_keys_are_shown_with_names_people_read() {
        assert_eq!(shown("ctrl-alt-shift-super-space"), "Ctrl + Alt + Shift + Super + Space");
        assert_eq!(shown("left-right-up-down-escape"), "← + → + ↑ + ↓ + Esc");
        assert_eq!(shown("x-enter"), "X + Enter");
    }
}
