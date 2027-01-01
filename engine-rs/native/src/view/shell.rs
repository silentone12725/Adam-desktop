//! The parts of the app that live outside the main window: the tray icon, the mini player, links handed over by the operating
//! system (from a second launch, or the `adam://` scheme), and the window being hidden while the app keeps playing.
//!
//! The main window is hidden by really closing it: GPUI has no hide, and a minimised window may be ignored by the compositor
//! (Hyprland does). The app itself is a view that lives on in `Keep`, and is shown again in a new window. Closing the window
//! then quits the app unless the tray is there to bring it back.

use std::time::Duration;

use gpui::{
    AnyWindowHandle, App as GpuiApp, Bounds, Context, Entity, Global, Pixels, WeakEntity, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions, point, px as px_raw, size,
};
use gpui::prelude::*;
use serde_json::Value;

use super::mini::{self, MiniPlayer, MiniState};
use super::{App, Now};
use crate::instance::{self, Msg};
use crate::links::{self, Action};
use crate::load::{self, Source};
use crate::tray::{Tray, TrayCmd, TrayState, TrayUpdate};
use bad_apple_ampapi::pages::Item;

/// Keeps the app alive while no window shows it.
struct Keep(#[allow(dead_code)] Entity<App>);
impl Global for Keep {}

/// What the app holds of the tray, the extra windows and the hidden state.
#[derive(Default)]
pub struct Desk {
    tray: Option<Tray>,
    tray_rx: Option<std::sync::mpsc::Receiver<TrayCmd>>,
    inst_rx: Option<std::sync::mpsc::Receiver<Msg>>,
    /// The main window, while it is shown.
    window: Option<AnyWindowHandle>,
    /// Where the main window was when it was hidden.
    bounds: Option<Bounds<Pixels>>,
    mini: Option<WindowHandle<MiniPlayer>>,
    /// The tray menu, while it is up (Windows).
    menu: Option<AnyWindowHandle>,
    /// The main window was hidden to make room for the mini player, so closing the mini player brings it back.
    hid_for_mini: bool,
    last_tray: TrayState,
    last_mini: MiniState,
    /// The cover whose colour `tint` is.
    tint_of: Option<std::path::PathBuf>,
    tint: Option<u32>,
}

/// Whether closing the window should hide it to the tray: the setting is on and there is a tray to bring it back from.
pub fn keeps_in_tray(has_tray: bool) -> bool {
    has_tray && crate::prefs::get_bool("tray", true)
}

/// With Window blur on, the desktop blurs behind the window. On Windows that is the compositor blur, which wants a plain see-through
/// window; without its DLL, the system acrylic.
fn window_background() -> WindowBackgroundAppearance {
    if !crate::theme::window_blur() {
        return WindowBackgroundAppearance::Opaque;
    }
    blurred_background()
}

fn blurred_background() -> WindowBackgroundAppearance {
    #[cfg(windows)]
    if crate::win_blur::available() {
        return WindowBackgroundAppearance::Transparent;
    }
    WindowBackgroundAppearance::Blurred
}

/// The Lua call that makes Hyprland draw the window of `class` solid, or gives it back its usual opacity.
fn hyprland_solid_call(class: &str, solid: bool) -> String {
    format!(
        "hl.dispatch(hl.dsp.window.set_prop({{ window = 'class:^({class})$', prop = 'opaque', value = '{}' }}))",
        u8::from(solid)
    )
}

/// Hyprland's `active_opacity` and opacity rules show the desktop through a window that asked to be opaque, so with
/// Window blur off it is told to draw ours solid. A window is not there the moment it is opened, hence the second go.
fn keep_solid_on_hyprland() {
    if cfg!(test) || std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return;
    }
    let solid = !crate::theme::window_blur();
    std::thread::spawn(move || {
        for wait in [300, 1200] {
            std::thread::sleep(std::time::Duration::from_millis(wait));
            for class in ["adam-native", "adam-native-mini"] {
                let call = hyprland_solid_call(class, solid);
                let lua = std::process::Command::new("hyprctl").args(["eval", &call]).output();
                if lua.is_ok_and(|o| o.stdout.starts_with(b"ok")) {
                    continue;
                }
                // A hyprlang config takes the plain dispatcher.
                let window = format!("class:^({class})$");
                let _ = std::process::Command::new("hyprctl")
                    .args(["dispatch", "setprop", &window, "opaque", if solid { "1" } else { "0" }])
                    .output();
            }
        }
    });
}

fn main_options(bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        app_id: Some("adam-native".into()),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_background: window_background(),
        // Narrower than this the search box runs into the buttons at the top right.
        window_min_size: Some(size(px_raw(700.), px_raw(480.))),
        // Windows' own title bar is solid: `caption` draws a see-through one.
        #[cfg(windows)]
        titlebar: Some(gpui::TitlebarOptions { appears_transparent: true, ..Default::default() }),
        // No title bar from the desktop: `caption` moves, snaps and resizes the window.
        #[cfg(target_os = "linux")]
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

/// Opens the main window on `app` (the first time, and each time it is shown again after being hidden).
pub fn open_main(app: &Entity<App>, cx: &mut GpuiApp) {
    let bounds = app
        .read(cx)
        .desk
        .bounds
        .unwrap_or_else(|| Bounds::centered(None, size(px_raw(1280.), px_raw(800.)), cx));
    let entity = app.clone();
    let weak = app.downgrade();
    keep_solid_on_hyprland();
    let opened = cx.open_window(main_options(bounds), move |window, cx| {
        #[cfg(windows)]
        crate::win_blur::attach(window);
        entity.update(cx, |a, cx| {
            a.focus_shell(window, cx);
            a.desk.window = Some(window.window_handle());
        });
        window.on_window_should_close(cx, move |window, cx| {
            let Some(app) = weak.upgrade() else { return true };
            let has_tray = app.read(cx).desk.tray.is_some();
            if keeps_in_tray(has_tray) {
                let b = window.bounds();
                app.update(cx, |a, cx| {
                    a.desk.bounds = Some(b);
                    a.desk.window = None;
                    cx.notify();
                });
            } else {
                cx.quit();
            }
            true
        });
        entity
    });
    opened.detach_and_log_err(cx);
    cx.activate(true);
}

/// Moves a hidden popup so its bottom right corner is at `x`, `y` (screen pixels), inside that monitor's work area, with
/// rounded corners, and shows it in front.
#[cfg(windows)]
fn place_popup(popup: AnyWindowHandle, x: i32, y: i32, (w, h): (f32, f32), cx: &mut GpuiApp) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
    };
    let Ok(Some(hwnd)) = popup.update(cx, |_, window, _| {
        match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => Some(h.hwnd.get()),
            _ => None,
        }
    }) else {
        return;
    };
    // Outside any update of the app: moving and showing the window calls back into it.
    cx.spawn(async move |_| {
        let hwnd = HWND(hwnd as *mut _);
        // SAFETY: calls on a window of this thread, with structures of the sizes given.
        unsafe {
            // To the pointer's monitor first, so the window has that monitor's scale.
            let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            let scale = GetDpiForWindow(hwnd) as f32 / 96.;
            let (w, h) = ((w * scale).round() as i32, (h * scale).round() as i32);
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST), &mut info);
            let area = info.rcWork;
            let left = (x - w).min(area.right - w).max(area.left);
            let top = (y - h).min(area.bottom - h).max(area.top);
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), left, top, w, h, SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(hwnd);
        }
    })
    .detach();
}

/// The whole app, started: the view, the tray, the listener for other launches, and the first window (unless the user asked
/// to start minimised and there is a tray to bring it from).
pub fn launch(start: Source, cx: &mut GpuiApp, asked_for: Vec<Msg>) {
    let app = cx.new(|cx| App::new(start, cx));
    cx.set_global(Keep(app.clone()));
    app.update(cx, |a, cx| a.start_desk(cx));
    // `--hidden` is how a login entry asks for a start in the tray (the Electron app's entries use it too).
    let asked = crate::prefs::get_bool("minimised", false) || std::env::args().any(|a| a == "--hidden");
    let hidden = asked_for.is_empty() && asked && app.read(cx).desk.tray.is_some();
    app.update(cx, |a, cx| a.take_requests(asked_for, cx));
    if hidden {
        // Hidden from the start: the tray, or a second launch, shows it.
        return;
    }
    // An update restart brings the mini player back where it was up.
    if crate::prefs::get_bool("update_mini", false) {
        crate::prefs::remove("update_mini");
        if app.read(cx).now.is_some() {
            app.update(cx, |a, cx| a.tray_mini(cx));
            return;
        }
    }
    open_main(&app, cx);
}

/// Hyprland tiles any window that does not say it is a dialog or of a fixed size, and gpui's says neither, so the mini
/// player is floated by asking the compositor: with a Lua config a rule set before it opens, otherwise (hyprlang) by
/// dispatching once it is there.
fn float_mini_on_hyprland() {
    if cfg!(test) || std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return;
    }
    let rule = format!(
        "hl.window_rule({{ name = 'adam-mini', match = {{ class = '^(adam-native-mini)$' }}, float = true, pin = true, \
         size = {{ {w}, {h} }}, move = {{ 'monitor_w-window_w-24', '64' }} }})",
        w = mini::W,
        h = mini::H,
    );
    // Swapping between the two windows is instant: no open or close animation for either.
    let rule = format!("{rule} hl.window_rule({{ name = 'adam-swap', match = {{ class = '^(adam-native(-mini)?)$' }}, no_anim = true }})");
    let ruled = std::process::Command::new("hyprctl").args(["eval", &rule]).output();
    if ruled.is_ok_and(|o| o.stdout.starts_with(b"ok")) {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(300));
        const WINDOW: &str = "class:^(adam-native-mini)$";
        let batch = format!(
            "dispatch setfloating {WINDOW}; dispatch resizewindowpixel exact {} {},{WINDOW}; dispatch pin {WINDOW}",
            mini::W,
            mini::H,
        );
        let _ = std::process::Command::new("hyprctl").args(["--batch", &batch]).output();
    });
}

impl App {
    /// Starts the tray and the listener, and the loop that serves them.
    fn start_desk(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("ADAM_NO_TRAY").is_none() {
            if let Some((t, rx)) = Tray::start() {
                self.desk.tray = Some(t);
                self.desk.tray_rx = Some(rx);
            }
        }
        self.desk.inst_rx = instance::listen();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(120)).await;
                if this.update(cx, |app, cx| app.desk_tick(cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn desk_tick(&mut self, cx: &mut Context<Self>) {
        if crate::closing::asked() {
            cx.quit();
            return;
        }
        let mut tray = Vec::new();
        if let Some(rx) = &self.desk.tray_rx {
            while let Ok(c) = rx.try_recv() {
                tray.push(c);
            }
        }
        for c in tray {
            self.on_tray(c, cx);
        }
        let mut msgs = Vec::new();
        if let Some(rx) = &self.desk.inst_rx {
            while let Ok(m) = rx.try_recv() {
                msgs.push(m);
            }
        }
        if !msgs.is_empty() {
            self.show_main(cx);
            self.take_requests(msgs, cx);
        }
        self.sync_tray();
        // A video that starts while the mini player is up takes its place.
        if self.desk.mini.is_some() && self.video_in_window() {
            if let Some(m) = self.desk.mini.take() {
                let _ = m.update(cx, |_, window, _| window.remove_window());
            }
            self.desk.hid_for_mini = false;
            self.detach_video(cx);
        }
        self.sync_mini(cx);
    }

    /// Opens our tray menu with its bottom right corner at the screen spot `x`, `y`.
    fn open_tray_menu(&mut self, x: i32, y: i32, cx: &mut Context<Self>) {
        if let Some(old) = self.desk.menu.take() {
            cx.defer(move |cx| {
                let _ = old.update(cx, |_, window, _| window.remove_window());
            });
        }
        let state = self.desk.last_tray.clone();
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            let (w, h) = super::tray_menu::size_of(&state);
            let scale = crate::theme::scale();
            let (w, h) = (w * scale, h * scale);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px_raw(0.), px_raw(0.)),
                    size: size(px_raw(w), px_raw(h)),
                })),
                titlebar: None,
                kind: WindowKind::PopUp,
                is_resizable: false,
                is_minimizable: false,
                // Always over the blur, as the app's own menus are, whatever the Window blur setting says.
                window_background: blurred_background(),
                // Shown once it is at the pointer.
                show: false,
                focus: false,
                ..Default::default()
            };
            let app = weak.clone();
            let opened = cx.open_window(options, move |window, cx| {
                #[cfg(windows)]
                crate::win_blur::attach(window);
                // The main window may never have been drawn to say which look is on.
                crate::theme::set_light(match crate::prefs::get_str("appearance").as_deref() {
                    Some("light") => true,
                    Some("system") => matches!(
                        window.appearance(),
                        gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight
                    ),
                    _ => false,
                });
                cx.new(|cx| super::tray_menu::TrayMenu::new(app, state, window, cx))
            });
            cx.spawn(async move |cx| {
                let Ok(opened) = opened.await else { return };
                cx.update(|cx| {
                    let _ = weak.update(cx, |a, _| a.desk.menu = Some(opened.into()));
                    #[cfg(windows)]
                    place_popup(opened.into(), x, y, (w, h), cx);
                    #[cfg(not(windows))]
                    let _ = (x, y);
                });
            })
            .detach();
        });
    }

    pub(super) fn on_tray(&mut self, c: TrayCmd, cx: &mut Context<Self>) {
        match c {
            TrayCmd::Toggle => {
                if self.desk.window.is_some() { self.hide_main(cx) } else { self.show_main(cx) }
            }
            TrayCmd::Maximise => {
                if let Some(w) = self.desk.window {
                    cx.defer(move |cx| {
                        let _ = w.update(cx, |_, window, _| window.zoom_window());
                    });
                }
            }
            TrayCmd::Mini => self.tray_mini(cx),
            TrayCmd::Open => self.show_main(cx),
            TrayCmd::Menu { x, y } => self.open_tray_menu(x, y, cx),
            TrayCmd::NotNow => self.update_not_now(cx),
            TrayCmd::Update => {
                if self.upd.machine.ready.is_some() {
                    self.update_restart(cx);
                    if self.upd.asking {
                        self.show_main(cx);
                    }
                } else {
                    // The result shows in Settings.
                    self.update_check(crate::update::state::By::Check, cx);
                    self.settings = Some(0);
                    self.refresh_settings(cx);
                    self.show_main(cx);
                }
            }
            TrayCmd::Restart => {
                // A restart asked for starts fresh, without "resume from" on the way back.
                self.forget_resume();
                crate::engine::request_restart();
                cx.quit();
            }
            TrayCmd::PlayPause => self.toggle_play(cx),
            TrayCmd::Next => self.skip(1, cx),
            TrayCmd::Previous => self.previous(cx),
            TrayCmd::Quit => cx.quit(),
        }
    }

    fn mini_showing(&self) -> bool {
        self.desk.mini.is_some() || self.mv.as_ref().is_some_and(|m| m.popped)
    }

    /// The tray's mini player entry: what the player bar's button does, with or without a main window.
    fn tray_mini(&mut self, cx: &mut Context<Self>) {
        if self.desk.mini.is_some() {
            self.leave_mini(cx);
        } else if self.mv.as_ref().is_some_and(|m| m.popped) {
            self.pop_in_mv(cx);
        } else if let Some(w) = self.desk.window {
            let app = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = w.update(cx, |_, window, cx| {
                    let _ = app.update(cx, |a, cx| a.toggle_mini(window, cx));
                });
            });
        } else {
            self.enter_mini(cx);
        }
    }

    /// Tells the tray what its menu and tooltip should say, when that changed.
    fn sync_tray(&mut self) {
        let Some(t) = &self.desk.tray else { return };
        let state = TrayState {
            mini: self.mini_showing(),
            update: match (self.upd.countdown_left(), &self.upd.machine.ready) {
                (Some(_), _) => TrayUpdate::CountingDown,
                (None, Some(_)) => TrayUpdate::Ready,
                (None, None) => TrayUpdate::Check,
            },
            tooltip: self
                .now
                .as_ref()
                .map(|n| if n.subtitle.is_empty() { n.name.clone() } else { format!("{} \u{2014} {}", n.name, n.subtitle) })
                .unwrap_or_default(),
        };
        if state != self.desk.last_tray {
            t.set_state(state.clone());
            self.desk.last_tray = state;
        }
    }

    /// Shows the main window, or raises it when it is already there. Leaves mini mode.
    pub fn show_main(&mut self, cx: &mut Context<Self>) {
        match self.desk.window {
            Some(w) => {
                let _ = w.update(cx, |_, window, _| window.activate_window());
            }
            None => {
                // Opened once this update is over: opening reads the app, which is being updated right now.
                let app = cx.entity();
                cx.spawn(async move |_, cx| {
                    let _ = cx.update(|cx| open_main(&app, cx));
                })
                .detach();
            }
        }
    }

    pub(super) fn mini_up(&self) -> bool {
        self.desk.mini.is_some()
    }

    pub(super) fn desk_window_hidden(&self) -> bool {
        !cfg!(test) && self.desk.window.is_none()
    }

    pub(super) fn hide_main(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.desk.window.take() {
            // Once the current work is over: the window asking may be the one going.
            let app = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = w.update(cx, |_, window, cx| {
                    let bounds = window.bounds();
                    let _ = app.update(cx, |a, _| a.desk.bounds = Some(bounds));
                    window.remove_window();
                });
            });
            cx.notify();
        }
    }

    // ---- The mini player ----------------------------------------------------------------------------------------------

    /// The mini-player button: opens the mini player (closing the main window, as Apple's does), or closes it. A video's
    /// mini player is its own picture, popped out.
    pub(super) fn toggle_mini(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if self.desk.mini.is_some() {
            return self.leave_mini(cx);
        }
        if self.mv.is_none() {
            // A video that was closed, or else the one whose page this is while nothing else plays.
            if let Some(video) = self.closed_video() {
                self.start_track(&video, cx);
            } else if !self.now.as_ref().is_some_and(|n| n.playing)
                && let crate::load::Source::MusicVideo(id, _) = &self.source
                && let Some(info) = crate::mv::info(id)
            {
                self.open_mv(info, cx);
            }
        }
        if self.mv.is_some() {
            self.pop_out_mv(window, cx);
            self.pip_replaces_main();
        } else {
            self.enter_mini(cx);
        }
    }

    fn enter_mini(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.desk.mini {
            let _ = m.update(cx, |_, window, _| window.activate_window());
            return;
        }
        let state = self.mini_state();
        let weak: WeakEntity<App> = cx.weak_entity();
        let (w, h) = (mini::W, mini::H);
        let origin = self
            .desk
            .bounds
            .map(|b| point(b.origin.x + b.size.width - px_raw(w) - px_raw(24.), b.origin.y + px_raw(24.)))
            .unwrap_or_else(|| point(px_raw(80.), px_raw(80.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin, size: size(px_raw(w), px_raw(h)) })),
            titlebar: None,
            kind: WindowKind::PopUp,
            is_resizable: false,
            is_minimizable: false,
            window_decorations: Some(WindowDecorations::Client),
            window_background: window_background(),
            app_id: Some("adam-native-mini".into()),
            ..Default::default()
        };
        let init = state.clone();
        float_mini_on_hyprland();
        keep_solid_on_hyprland();
        // A mini window that cannot open leaves the main window as it was.
        let opened = cx.open_window(options, move |window, cx| {
                #[cfg(windows)]
                crate::win_blur::attach(window);
            let handle = window.window_handle().downcast::<MiniPlayer>();
            let app = weak.clone();
            let view = cx.new(|_| MiniPlayer::new(weak, init));
            app.update(cx, |a, _| a.desk.mini = handle).ok();
            window.on_window_should_close(cx, {
                let app = app.clone();
                move |_, cx| {
                    let _ = app.update(cx, |a, cx| a.leave_mini(cx));
                    true
                }
            });
            // The main window goes once this one is there.
            cx.defer(move |cx| {
                let _ = app.update(cx, |a, cx| a.hide_main(cx));
            });
            view
        });
        opened.detach_and_log_err(cx);
        self.desk.last_mini = MiniState::default();
        self.desk.hid_for_mini = self.desk.window.is_some();
    }

    /// Closes the mini player and brings the main window back.
    pub(super) fn leave_mini(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.desk.mini.take() {
            let _ = m.update(cx, |_, window, _| window.remove_window());
        }
        if std::mem::take(&mut self.desk.hid_for_mini) {
            self.show_main(cx);
        }
    }

    fn mini_state(&mut self) -> MiniState {
        let art_theme = crate::prefs::get_bool("miniart", true);
        let Some(n) = self.now.clone() else {
            return MiniState { idle: true, volume: self.volume, muted: self.muted, ..Default::default() };
        };
        let tint = if art_theme { self.tint_for(n.art.as_deref()) } else { None };
        MiniState {
            idle: false,
            title: n.name.clone(),
            artist: n.subtitle.split(" \u{2014} ").next().unwrap_or("").to_owned(),
            art: n.art.clone(),
            playing: n.playing,
            pos_ms: n.live_pos(),
            len_ms: n.len_ms,
            loved: Some(self.is_loved_id(&n.id)),
            shuffle: self.shuffle,
            repeat: self.repeat,
            volume: self.volume,
            muted: self.muted,
            tint,
        }
    }

    /// The cover's colour, worked out once per cover.
    fn tint_for(&mut self, art: Option<&std::path::Path>) -> Option<u32> {
        let art = art?;
        if self.desk.tint_of.as_deref() != Some(art) {
            self.desk.tint = mini::tint_of(art);
            self.desk.tint_of = Some(art.to_path_buf());
        }
        self.desk.tint
    }

    /// Gives the open windows the background Window blur asks for.
    pub(super) fn apply_window_blur(&mut self, cx: &mut Context<Self>) {
        let (main, mini) = (self.desk.window, self.desk.mini);
        cx.notify();
        // A window cannot be updated from inside its own event.
        cx.defer(move |cx| {
            keep_solid_on_hyprland();
            let background = window_background();
            for window in [main, mini.map(Into::into)].into_iter().flatten() {
                let _ = window.update(cx, |_, window, _| {
                    window.set_background_appearance(background);
                    window.refresh();
                });
            }
        });
    }

    /// Pushes the player's state to the mini window when it changed (the position moves by seconds, not frames).
    fn sync_mini(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.desk.mini else { return };
        let mut s = self.mini_state();
        s.pos_ms -= s.pos_ms % 250;
        if s == self.desk.last_mini {
            return;
        }
        self.desk.last_mini = s.clone();
        // A mini window the user closed by other means is gone: forget it and bring the main window back.
        if m.update(cx, |mini, _, cx| {
            mini.s = s;
            cx.notify();
        })
        .is_err()
        {
            self.desk.mini = None;
            if std::mem::take(&mut self.desk.hid_for_mini) {
                self.show_main(cx);
            }
        }
    }

    /// Does what a command line or a second launch asked. Files asked for together are one queue.
    fn take_requests(&mut self, msgs: Vec<Msg>, cx: &mut Context<Self>) {
        let mut files = Vec::new();
        for m in msgs {
            match m {
                Msg::Show => {}
                Msg::Link(url) => self.open_link(&url, cx),
                Msg::Open(path) => files.push(std::path::PathBuf::from(path)),
            }
        }
        if !files.is_empty() {
            self.open_files(files, cx);
        }
    }

    // ---- Links --------------------------------------------------------------------------------------------------------

    /// Does what a link says: shows the page, or starts the song, album, playlist or station.
    pub fn open_link(&mut self, raw: &str, cx: &mut Context<Self>) {
        let Some(action) = links::resolve(raw) else {
            self.show_toast(crate::i18n::tr("That link is not one Adam can open"), cx);
            return;
        };
        match action {
            Action::Open(source) => self.open(source, cx),
            Action::Play(source) => self.play_source(source, cx),
            Action::Refuse(why) => self.show_toast(crate::i18n::tr(why), cx),
            Action::OpenSong(id) => self.with_song(id, false, cx),
            Action::PlaySong(id) => self.with_song(id, true, cx),
        }
    }

    /// Opens the page of `source` and starts what is on it, the way a tile's play button does.
    pub(super) fn play_source(&mut self, source: Source, cx: &mut Context<Self>) {
        let item = |kind: &str, id: &str, name: &str| Item {
            id: id.to_owned(),
            kind: kind.to_owned(),
            name: name.to_owned(),
            ..Default::default()
        };
        let played = match &source {
            Source::Album(id) | Source::LibraryAlbum(id) => Some(item("albums", id, "")),
            Source::Playlist(id, name) => Some(item("playlists", id, name)),
            Source::Station(id, name) => Some(item("stations", id, name)),
            _ => None,
        };
        self.open(source, cx);
        if let Some(i) = played {
            self.play_item(&i, cx);
        }
    }

    /// A link to a song: looks the song up, then opens its album page or plays it.
    pub(super) fn with_song(&mut self, id: String, play: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let key = id.clone();
            let meta = cx.background_executor().spawn(async move { song_meta(&key) }).await;
            let _ = this.update(cx, |app, cx| match meta {
                Some(m) if play => {
                    let item = Item {
                        id: id.clone(),
                        kind: "songs".into(),
                        name: m.name,
                        subtitle: Some(m.artist),
                        duration_ms: m.duration_ms,
                        catalog_id: Some(id),
                        ..Default::default()
                    };
                    app.play_item(&item, cx);
                }
                Some(m) => match m.album_id {
                    Some(a) => app.open(Source::Album(a), cx),
                    None => app.show_toast(crate::i18n::tr("That song has no album page"), cx),
                },
                None => app.show_toast(crate::i18n::tr("Could not find that song"), cx),
            });
        })
        .detach();
    }

    /// Switches one link scheme on or off and hands the new list to the system.
    pub(super) fn set_link(&mut self, scheme: &str, on: bool, cx: &mut Context<Self>) {
        // The first change writes down what the old single switch had claimed, so it does not change the others.
        for s in links::claimed() {
            crate::prefs::set(&format!("link_{s}"), Value::Bool(true));
        }
        crate::prefs::remove("links");
        crate::prefs::set(&format!("link_{scheme}"), Value::Bool(on));
        cx.spawn(async move |this, cx| {
            let (r, active) =
                cx.background_executor().spawn(async move { (links::register(&links::claimed()), links::active()) }).await;
            let _ = this.update(cx, |app, cx| {
                app.link_active = active;
                if let Err(e) = r {
                    app.show_toast(crate::i18n::tr("Could not change link handling: {}").replacen("{}", &e.to_string(), 1), cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The Settings choice for telemetry: `off`, `basic` or `standard`.
    pub(super) fn set_telemetry_level(&mut self, level: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .spawn(async move {
                    use crate::telemetry::Level;
                    let to = match level.as_str() {
                        "basic" => Some(Level::Minimal),
                        "standard" => Some(Level::Standard),
                        _ => None,
                    };
                    crate::telemetry::set_level(to, &crate::telemetry::Curl);
                    if to.is_some() {
                        crate::telemetry::maybe_ping(&crate::telemetry::Curl);
                    }
                })
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// The song playing, for the player bar's mini-player button to enable itself.
    #[allow(dead_code)]
    pub(super) fn current(&self) -> Option<&Now> {
        self.now.as_ref()
    }
}

/// What a song link needs from the catalog.
#[derive(Debug, PartialEq)]
pub struct SongMeta {
    pub name: String,
    pub artist: String,
    pub album_id: Option<String>,
    pub duration_ms: Option<i64>,
}

/// Reads a catalog song's answer (`/v1/catalog/{sf}/songs/{id}?include=albums`).
pub fn parse_song(v: &Value) -> Option<SongMeta> {
    let d = v["data"].get(0)?;
    let a = &d["attributes"];
    Some(SongMeta {
        name: a["name"].as_str()?.to_owned(),
        artist: a["artistName"].as_str().unwrap_or("").to_owned(),
        album_id: d["relationships"]["albums"]["data"][0]["id"].as_str().map(str::to_owned),
        duration_ms: a["durationInMillis"].as_i64(),
    })
}

fn song_meta(id: &str) -> Option<SongMeta> {
    if !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (dev, _) = load::tokens()?;
    let url = format!(
        "{}/v1/catalog/{}/songs/{id}?include=albums&l={}",
        load::amp(),
        load::storefront().to_lowercase(),
        load::lang()
    );
    let mut c = bad_apple_appdir::command("curl");
    c.args(["-sf", "--max-time", "15", "-H", "Origin: https://music.apple.com"]).arg(url);
    let out = load::curl_private(&mut c, &[("header", format!("Authorization: Bearer {dev}"))]).ok()?;
    parse_song(&serde_json::from_slice(&out.stdout).ok()?)
}

#[cfg(test)]
mod tests {
    #[test]
    fn hyprland_is_told_to_draw_the_window_solid_only_with_blur_off() {
        let call = |solid| super::hyprland_solid_call("adam-native", solid);
        assert!(call(true).contains("class:^(adam-native)$") && call(true).contains("value = '1'"));
        assert!(call(false).contains("value = '0'"));
    }

    use super::*;

    #[test]
    fn a_song_answer_gives_its_name_artist_and_album() {
        let v = serde_json::json!({"data": [{
            "id": "1", "attributes": {"name": "Song", "artistName": "Band", "durationInMillis": 201000},
            "relationships": {"albums": {"data": [{"id": "999"}]}}
        }]});
        assert_eq!(
            parse_song(&v),
            Some(SongMeta { name: "Song".into(), artist: "Band".into(), album_id: Some("999".into()), duration_ms: Some(201000) })
        );
        assert_eq!(parse_song(&serde_json::json!({"data": []})), None);
        assert_eq!(parse_song(&serde_json::json!({})), None);
    }

    #[test]
    fn a_song_id_must_be_digits() {
        assert_eq!(song_meta("../x"), None);
    }

    #[test]
    fn closing_hides_to_the_tray_only_when_there_is_one() {
        assert!(!keeps_in_tray(false));
    }

    // ---- on the headless platform ----

    use gpui::{TestAppContext, VisualTestContext};

    fn open(cx: &mut TestAppContext) -> (Entity<App>, &mut VisualTestContext) {
        crate::prefs::set("history", Value::Bool(false));
        cx.add_window_view(|_, cx| App::bare(Source::New, true, "Tester".into(), cx))
    }

    /// Showing the window from inside an update of the app (a tray click does) used to panic: opening it read the app.
    #[gpui::test]
    fn showing_a_hidden_window_from_an_update_opens_it(cx: &mut TestAppContext) {
        let (app, cx) = open(cx);
        let before = cx.update(|_, cx| cx.windows().len());
        app.update_in(cx, |a, _, cx| {
            a.desk.window = None;
            a.show_main(cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| cx.windows().len()), before + 1, "a window opened");
    }

    /// Clicking the tray icon again and again hides, shows, hides and shows the window, with no panic and one window at a time.
    #[gpui::test]
    fn the_tray_toggles_the_window_every_time(cx: &mut TestAppContext) {
        let (app, cx) = open(cx);
        // The window the test made is the app's window.
        app.update_in(cx, |a, window, _| a.desk.window = Some(window.window_handle()));
        for round in 0..6 {
            app.update(cx, |a, cx| a.on_tray(TrayCmd::Toggle, cx));
            cx.run_until_parked();
            let visible = round % 2 == 1;
            assert_eq!(app.read_with(cx, |a, _| a.desk.window.is_some()), visible, "round {round}");
        }
    }

    fn song(n: usize) -> Item {
        Item { id: format!("{}", 100 + n), kind: "songs".into(), name: format!("Song {n}"), ..Default::default() }
    }

    fn playing(n: usize) -> Now {
        Now {
            id: format!("{}", 100 + n),
            name: format!("Song {n}"),
            subtitle: "Artist \u{2014} Album".into(),
            art: None,
            playing: true,
            pos_ms: 12_000,
            seeking: None,
            pos_at: std::time::Instant::now(),
            len_ms: 200_000,
            loading: false,
            error: None,
        }
    }

    #[gpui::test]
    fn a_link_the_app_cannot_open_says_so_in_a_toast(cx: &mut TestAppContext) {
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, cx| a.open_link("daap://host", cx));
        app.read_with(cx, |a, _| assert!(a.toast.is_some(), "a refused link shows why"));
        app.update_in(cx, |a, _, cx| {
            a.toast = None;
            a.open_link("not a link at all", cx);
        });
        app.read_with(cx, |a, _| assert!(a.toast.is_some(), "so does one that is not a link"));
    }

    #[gpui::test]
    fn the_tray_commands_drive_the_player(cx: &mut TestAppContext) {
        let (app, cx) = open(cx);
        app.update_in(cx, |a, _, cx| {
            a.queue = (0..3).map(song).collect();
            a.queue_pos = 1;
            a.now = Some(playing(1));
            a.on_tray(TrayCmd::Next, cx);
            assert_eq!(a.queue_pos, 2, "Next in the tray plays the next song");
            a.now = Some(playing(2));
            a.now.as_mut().unwrap().pos_ms = 500;
            a.on_tray(TrayCmd::Previous, cx);
            assert_eq!(a.queue_pos, 1, "Previous goes back");
            a.on_tray(TrayCmd::PlayPause, cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn what_the_tray_sends_is_handled_on_the_next_tick(cx: &mut TestAppContext) {
        let (app, cx) = open(cx);
        let (tray_tx, tray_rx) = std::sync::mpsc::channel();
        app.update_in(cx, |a, _, cx| {
            a.queue = (0..3).map(song).collect();
            a.queue_pos = 0;
            a.now = Some(playing(0));
            a.desk.tray_rx = Some(tray_rx);
            tray_tx.send(TrayCmd::Next).unwrap();
            a.desk_tick(cx);
            assert_eq!(a.queue_pos, 1, "the tray command ran");
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_mini_player_opens_follows_the_player_and_closes(cx: &mut TestAppContext) {
        let (app, cx) = open(cx);
        app.update_in(cx, |a, window, cx| {
            // Nothing is playing yet: the mini player shows its idle state.
            let idle = a.mini_state();
            assert!(idle.idle && idle.title.is_empty());
            a.shuffle = true;
            a.repeat = 1;
            a.volume = 40;
            a.queue = (0..2).map(song).collect();
            a.now = Some(playing(0));
            let s = a.mini_state();
            assert_eq!((s.title.as_str(), s.artist.as_str()), ("Song 0", "Artist"), "the artist is cut before the album");
            assert!(s.playing && s.shuffle && s.repeat == 1 && s.volume == 40 && !s.idle);
            assert_eq!(s.len_ms, 200_000);
            a.toggle_mini(window, cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| cx.windows().len()), 2, "the mini window opened beside the main one");
        // Without a window to hide, the main window is not recorded as hidden for it.
        app.read_with(cx, |a, _| assert!(!a.desk.hid_for_mini));
        // With no mini handle to update, syncing and leaving are harmless.
        app.update_in(cx, |a, _, cx| {
            a.now.as_mut().unwrap().playing = false;
            a.sync_mini(cx);
            a.leave_mini(cx);
        });
        cx.run_until_parked();
    }
}

#[cfg(test)]
mod desk_tests;
