//! Port of engine/cmd: the `engine-rs` binary. Only argument parsing exists so far.

use std::process::ExitCode;

const USAGE: &str = "Usage of engine:\n  -api int\n    \tStart local HTTP API server on given port (e.g. --api 20025)";

/// Outcome of parsing the command line, mirroring Go's `flag` package behaviour for `--api`.
#[derive(Debug, PartialEq, Eq)]
enum Parsed {
    Port(i64),
    Help,
    Error(String),
}

/// Parse an integer like Go's `strconv.ParseInt(s, 0, 64)`: optional sign, base prefixes, `_` after a prefix.
fn parse_go_int(s: &str) -> Option<i64> {
    let (neg, rest) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    let (radix, digits, prefixed) = match rest.get(..2) {
        Some("0x" | "0X") => (16, &rest[2..], true),
        Some("0b" | "0B") => (2, &rest[2..], true),
        Some("0o" | "0O") => (8, &rest[2..], true),
        _ if rest.len() > 1 && rest.starts_with('0') => (8, &rest[1..], true),
        _ => (10, rest, false),
    };
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
        return None;
    }
    if !prefixed && digits.contains('_') {
        return None; // Go only allows underscores with a base prefix
    }
    let clean: String = digits.chars().filter(|c| *c != '_').collect();
    let v = i128::from_str_radix(&clean, radix).ok()?;
    i64::try_from(if neg { -v } else { v }).ok()
}

/// Whether `s` is a well-formed integer that does not fit an `i64` (Go's `ErrRange`, as opposed to a syntax error).
fn is_out_of_range(s: &str) -> bool {
    let t = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (radix, digits) = match t.get(..2) {
        Some("0x" | "0X") => (16, &t[2..]),
        Some("0b" | "0B") => (2, &t[2..]),
        Some("0o" | "0O") => (8, &t[2..]),
        _ if t.len() > 1 && t.starts_with('0') => (8, &t[1..]),
        _ => (10, t),
    };
    let clean: String = digits.chars().filter(|c| *c != '_').collect();
    !clean.is_empty()
        && clean.chars().all(|c| c.is_digit(radix))
        && i128::from_str_radix(&clean, radix).map_or(true, |v| {
            i64::try_from(if s.starts_with('-') { -v } else { v }).is_err()
        })
}

/// Go's flag package accepts `-api`, `--api`, `-api=N` and `--api=N`; parsing stops at the first non-flag.
fn parse(args: &[String]) -> Parsed {
    let mut port = 0;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if a == "-" || a == "--" || !a.starts_with('-') {
            break;
        }
        let body = a.trim_start_matches('-');
        if a.starts_with("---") || body.starts_with('=') {
            return Parsed::Error(format!("bad flag syntax: {a}"));
        }
        let (name, inline) = match body.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (body, None),
        };
        if name == "h" || name == "help" {
            return Parsed::Help;
        }
        if name != "api" {
            return Parsed::Error(format!("flag provided but not defined: -{name}"));
        }
        let value = match inline {
            Some(v) => v,
            None => match args.get(i) {
                Some(v) => {
                    i += 1;
                    v.clone()
                }
                None => return Parsed::Error("flag needs an argument: -api".to_string()),
            },
        };
        match parse_go_int(&value) {
            Some(n) => port = n,
            None => {
                let why = if is_out_of_range(&value) {
                    "value out of range"
                } else {
                    "parse error"
                };
                return Parsed::Error(format!("invalid value \"{value}\" for flag -api: {why}"));
            }
        }
    }
    Parsed::Port(port)
}

/// Why the engine stops: it sends the first reason it gets.
type Stop = std::sync::mpsc::SyncSender<&'static str>;

/// SIGINT, SIGTERM and SIGHUP stop the engine cleanly; a second signal means the first shutdown is taking too long.
fn watch_signals(stop: Stop) {
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
            return;
        };
        rt.block_on(async move {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                let (Ok(mut a), Ok(mut b), Ok(mut c)) = (
                    signal(SignalKind::interrupt()),
                    signal(SignalKind::terminate()),
                    signal(SignalKind::hangup()),
                ) else {
                    return;
                };
                let mut next = async || {
                    tokio::select! { _ = a.recv() => (), _ = b.recv() => (), _ = c.recv() => () }
                };
                next().await;
                let _ = stop.try_send("signal");
                next().await;
            }
            #[cfg(not(unix))]
            {
                // Windows has no signal that reaches a child: only Ctrl-C and Ctrl-Break; the stdin pipe is the stop request.
                let _ = tokio::signal::ctrl_c().await;
                let _ = stop.try_send("signal");
                let _ = tokio::signal::ctrl_c().await;
            }
            eprintln!("ERROR Second signal during shutdown: exiting now");
            std::process::exit(1);
        });
    });
}

/// `main` with a port: config, the server, then wait for a reason to stop.
fn run(port: i64) -> ExitCode {
    // The config file is read from the working directory; a missing or broken one means defaults, not a crash.
    let cfg = match bad_apple_server::assemble::load_config(std::path::Path::new(".")) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("load config failed ({e}); using defaults");
            bad_apple_core::config::ConfigSet::defaults()
        }
    };
    bad_apple_streams::aacstream::cache::warm_cache();
    let Ok(port) = u16::try_from(port) else {
        eprintln!("ERROR API server failed to start err=listen tcp: address {port}: invalid port");
        return ExitCode::from(1);
    };
    let srv = bad_apple_server::assemble::ApiServer::new(
        port,
        &bad_apple_server::assemble::ServerConfig {
            drm_binary_path: cfg.drm_binary_path.clone(),
            drm_base_dir: cfg.drm_base_dir.clone(),
            export_floor_kbps: cfg.export_throttle_floor_kbps,
            alac_max: cfg.alac_max,
            get_m3u8_from_device: cfg.get_m3u8_from_device,
            get_m3u8_all: cfg.get_m3u8_mode == "all",
        },
    );
    if let Err(e) = srv.start() {
        eprintln!("ERROR API server failed to start err={e}");
        return ExitCode::from(1);
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<&'static str>(1);
    watch_signals(tx.clone());
    // Windows has no signal that reaches a child, and a parent that is killed outright cannot send one. The parent therefore
    // holds the engine's stdin open, and its closing is the stop request on every platform and however the parent went away.
    if std::env::var("ADAM_EXIT_ON_STDIN_EOF").as_deref() == Ok("1") {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            let _ = tx.try_send("parent closed stdin");
        });
    }
    let reason = rx.recv().unwrap_or("stopped");
    eprintln!("INFO Shutting down API server reason={reason:?}");
    // A stop that hangs must not leave the engine running with nobody to stop it.
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(20));
        eprintln!("ERROR Shutdown timed out: exiting");
        std::process::exit(1);
    });
    srv.stop();
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse(&args) {
        // Go: flag.ExitOnError prints the error and usage, exit 2.
        Parsed::Error(msg) => {
            eprintln!("{msg}\n{USAGE}");
            ExitCode::from(2)
        }
        // Go: -h prints usage and exits 0.
        Parsed::Help => {
            eprintln!("{USAGE}");
            ExitCode::SUCCESS
        }
        Parsed::Port(p) if p > 0 => run(p),
        // Go: slog.Error("Usage: engine --api <port>"); os.Exit(1)
        Parsed::Port(_) => {
            eprintln!("ERROR Usage: engine --api <port>");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Parsed {
        parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn parses_port_forms() {
        assert_eq!(p(&["--api", "20030"]), Parsed::Port(20030));
        assert_eq!(p(&["-api=20030"]), Parsed::Port(20030));
        assert_eq!(p(&[]), Parsed::Port(0));
        assert_eq!(p(&["--api", "0x10"]), Parsed::Port(16));
    }

    #[test]
    fn a_number_beyond_the_integer_range_says_so() {
        assert!(matches!(p(&["--api", "99999999999999999999"]), Parsed::Error(m) if m.ends_with("value out of range")));
        assert!(matches!(p(&["--api", "12ab"]), Parsed::Error(m) if m.ends_with("parse error")));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(matches!(p(&["--api", "x"]), Parsed::Error(_)));
        assert!(matches!(p(&["--api"]), Parsed::Error(_)));
        assert!(matches!(p(&["--nope"]), Parsed::Error(_)));
        assert_eq!(p(&["-h"]), Parsed::Help);
    }
}
