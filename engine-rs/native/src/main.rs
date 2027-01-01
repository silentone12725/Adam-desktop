//! The native client: draws the engine's pages (`bad_apple_ampapi::pages`) with GPUI.
//!
//! `adam-native [new|charts|genres|landing|search <term>]`. The public pages need no sign-in; they are fetched in
//! process with Apple's web developer token, exactly as the engine's `/api/v1/pages/*` routes do.
// A release build for Windows is a window program: no console opens with it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod activity;
mod autostart;
mod banner;
mod closing;
mod migrate;
mod bundled;
mod downloads;
mod engine;
mod i18n;
mod icons;
mod instance;
mod links;
mod library_sync;
mod load;
mod local;
mod media_types;
mod mpris;
mod mv;
mod pictures;
mod prefs;
mod sf_paths;
mod social;
mod telemetry;
mod theme;
mod tray;
mod update;
mod view;
mod wallpaper;
mod web_signin;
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
    bundled::use_shipped_tools();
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
    let link_args: Vec<instance::Msg> = args
        .iter()
        .filter_map(|a| {
            if links::is_link(a) {
                return Some(instance::Msg::Link(a.clone()));
            }
            // A file, made absolute here: the running app is in another folder.
            local::file_argument(a).and_then(|p| Some(instance::Msg::Open(p.to_str()?.to_owned())))
        })
        .collect();
    // A second start from a login entry (`--hidden`) is not a request to show the window.
    let quiet = args.iter().any(|a| a == "--hidden");
    let forwarded = match (link_args.is_empty(), quiet) {
        (true, false) => vec![instance::Msg::Show],
        _ => link_args.clone(),
    };
    // One copy, one window: another launch hands over what it was asked, or shows the running window, and ends.
    let waiting = std::time::Instant::now();
    loop {
        if instance::forward(&forwarded) {
            return;
        }
        if instance::claim() {
            break;
        }
        // The copy holding the lock is still starting, or closing.
        if waiting.elapsed() > std::time::Duration::from_secs(12) {
            eprintln!("Adam is already running and does not answer. Quit it first.");
            std::process::exit(1);
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    // Coming from the Electron app: its saved choices, and its way of starting at login, are taken over.
    migrate::run_without_holding_up(std::time::Duration::from_secs(3));
    web_signin::clean_up();
    autostart::take_over();
    // Apple's libraries are fetched as the app opens, not when lossless is first asked for.
    if std::env::var("ADAM_NATIVE_NO_DRM").as_deref() != Ok("1") {
        std::thread::spawn(|| bundled::fetch_fairplay(std::path::Path::new(&engine::drm_base_dir())));
    }
    let start = load::Source::from_args(&args);
    theme::load_scale();
    // A recorded sign-out is completed by the engine's start: before the window reads who is signed in.
    if engine::sign_out_pending() {
        let _ = engine::ensure();
    }
    closing::watch_signals();
    let _closing = closing::Closing;
    application()
        .with_assets(icons::Assets)
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx: &mut App| {
            view::load_fonts(cx);
            view::shell::launch(start, cx, link_args);
        });
}

/// The program to start again: where this one was started from. When that file has since been replaced (an update, a
/// rebuild) Linux calls the running one "path (deleted)", which cannot be started; the new file at the path can.
fn program() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if exe.exists() {
        return Some(exe);
    }
    let replaced = exe.to_str().and_then(|p| p.strip_suffix(" (deleted)")).map(std::path::PathBuf::from);
    // Removed and nothing put in its place: the copy that is running, which Linux still holds.
    replaced.filter(|p| p.exists()).or_else(|| Some("/proc/self/exe".into()))
}

/// Replaces this process with a fresh copy of the app.
fn relaunch() {
    let Some(exe) = program() else { return };
    let mut command = std::process::Command::new(exe);
    #[cfg(unix)]
    let error = std::os::unix::process::CommandExt::exec(&mut command);
    #[cfg(not(unix))]
    let error = match command.spawn() {
        Ok(_) => std::process::exit(0),
        Err(e) => e,
    };
    log::error!("could not restart: {error}");
}
