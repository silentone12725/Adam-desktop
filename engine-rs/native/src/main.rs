//! The native client: draws the engine's pages (`bad_apple_ampapi::pages`) with GPUI.
//!
//! `adam-native [new|charts|genres|landing|search <term>]`. The public pages need no sign-in; they are fetched in
//! process with Apple's web developer token, exactly as the engine's `/api/v1/pages/*` routes do.

mod activity;
mod autostart;
mod banner;
mod downloads;
mod engine;
mod i18n;
mod icons;
mod instance;
mod links;
mod library_sync;
mod load;
mod mpris;
mod mv;
mod prefs;
mod sf_paths;
mod social;
mod telemetry;
mod theme;
mod tray;
mod view;
mod wallpaper;
mod win_blur;

use gpui::App;
use gpui_platform::application;

// Adam. Because they never would.
const _CODENAME: &str = "Bad Apple";

fn main() {
    // One provider for every TLS user in the process (the loopback server and the HTTP client): with two enabled, rustls cannot
    // pick a default and panics on the first TLS use (seen on Windows).
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).format_target(false).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--register-links [apple]`: makes the system hand `adam://` (and with `apple`, Apple Music) links to this program.
    if args.first().map(String::as_str) == Some("--register-links") {
        let apple = args.get(1).map(String::as_str) == Some("apple");
        match links::register(if apple { &links::APPLE_SCHEMES } else { &[] }) {
            Ok(note) => println!("{note}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    // A link given on the command line (what the system does with a registered scheme) goes to the running app, if any.
    let link_args: Vec<instance::Msg> =
        args.iter().filter(|a| links::is_link(a)).map(|a| instance::Msg::Link(a.clone())).collect();
    let forwarded = if link_args.is_empty() { vec![instance::Msg::Show] } else { link_args.clone() };
    if instance::forward(&forwarded) {
        return;
    }
    let start = load::Source::from_args(&args);
    theme::load_scale();
    application()
        .with_assets(icons::Assets)
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx: &mut App| {
            view::load_fonts(cx);
            view::shell::launch(start, cx, link_args.into_iter().filter_map(|m| match m {
                instance::Msg::Link(u) => Some(u),
                instance::Msg::Show => None,
            }).collect());
        });
    instance::cleanup();
    // The window is closed: the sound card and the Apple session's lock go back before the process ends.
    engine::shutdown();
}
