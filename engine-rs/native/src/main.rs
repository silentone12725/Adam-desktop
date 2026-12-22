//! The native client: draws the engine's pages (`bad_apple_ampapi::pages`) with GPUI.
//!
//! `adam-native [new|charts|genres|landing|search <term>]`. The public pages need no sign-in; they are fetched in
//! process with Apple's web developer token, exactly as the engine's `/api/v1/pages/*` routes do.

mod banner;
mod engine;
mod i18n;
mod icons;
mod load;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // MPRIS is Linux-only; the types stay for the shared player code
mod mpris;
mod mv;
mod prefs;
mod sf_paths;
mod social;
mod theme;
mod view;

use gpui::{App, Bounds, WindowBackgroundAppearance, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;

// Adam. Because they never would.
const _CODENAME: &str = "Bad Apple";

fn main() {
    // One provider for every TLS user in the process (the loopback server and the HTTP client): with two enabled, rustls cannot
    // pick a default and panics on the first TLS use (seen on Windows).
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).format_target(false).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let start = load::Source::from_args(&args);
    theme::load_scale();
    application().with_assets(icons::Assets).run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            },
            move |window, cx| {
                let app = cx.new(|cx| view::App::new(start, cx));
                app.update(cx, |app, cx| app.focus_shell(window, cx));
                app
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    // The window is closed: the sound card and the Apple session's lock go back before the process ends.
    engine::shutdown();
}
