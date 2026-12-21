//! The native client: draws the engine's pages (`adam_ampapi::pages`) with GPUI.
//!
//! `adam-native [new|charts|genres|landing|search <term>]`. The public pages need no sign-in; they are fetched in
//! process with Apple's web developer token, exactly as the engine's `/api/v1/pages/*` routes do.
//! `adam-native --local [file.m4a]` opens the local ALAC player without loading catalog pages.

mod icons;
mod load;
mod view;

use gpui::{App, Bounds, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let mut args = std::env::args_os().skip(1).peekable();
    let local_only = args.peek().is_some_and(|arg| arg == "--local");
    let local_file = if local_only {
        args.nth(1).map(std::path::PathBuf::from)
    } else {
        None
    };
    let start = load::Source::from_args(&args.map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>());
    application().with_assets(icons::Assets).run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |_, cx| cx.new(|cx| view::App::new(start, local_only, local_file, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
