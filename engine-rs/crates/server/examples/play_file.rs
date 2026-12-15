//! Plays a regular ALAC `.m4a` through the direct-output player from the terminal, with the real device layer of this platform
//! (ALSA on Linux, exclusive WASAPI on Windows). No engine, no HTTP, no path confinement: it is a test tool.
//!
//!   cargo run -p bad-apple-server --example play_file -- /path/song.m4a [--start-ms 30000] [--volume 40] [--pipewire]
//!
//! While it plays, type a command and press Enter: `p` pause, `r` resume, `s <ms>` seek, `v <0-100>` volume, `i` status,
//! `q` quit. It prints the format the device agreed to, and the position once a second.

use std::io::BufRead;
use std::sync::Arc;
use std::time::Duration;

use bad_apple_server::direct::{Direct, platform_factory};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(path) = args.get(1).filter(|a| !a.starts_with("--")) else {
        return eprintln!("usage: play_file <file.m4a> [--start-ms N] [--volume 0-100] [--pipewire]");
    };
    let direct = Arc::new(Direct::new(platform_factory()));
    if !direct.supported() {
        return eprintln!("no audio output on this platform");
    }
    direct.set_enabled(true);
    direct.set_pipewire(args.iter().any(|a| a == "--pipewire"));
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => return eprintln!("{path}: {e}"),
    };
    let (track, length_ms) = match direct.prepare_file(file) {
        Ok(v) => v,
        Err((msg, _)) => return eprintln!("{msg}"),
    };
    let start_ms: i64 = arg(&args, "--start-ms").and_then(|v| v.parse().ok()).unwrap_or(0);
    if let Err(e) = direct.begin("terminal", track, start_ms, length_ms) {
        return eprintln!("the device could not play it: {e}");
    }
    if let Some(v) = arg(&args, "--volume").and_then(|v| v.parse().ok()) {
        direct.set_volume(v);
    }
    println!("length {length_ms} ms; {}", direct.status()["label"]);
    println!("commands: p pause, r resume, s <ms> seek, v <0-100> volume, i status, q quit");

    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(line) => {
                let mut w = line.split_whitespace();
                match (w.next(), w.next().and_then(|v| v.parse::<i64>().ok())) {
                    (Some("q"), _) => break,
                    (Some("p"), _) => println!("pause: {}", direct.pause()),
                    (Some("r"), _) => println!("resume: {}", direct.resume()),
                    (Some("s"), Some(ms)) => println!("seek: {:?}", direct.seek(ms)),
                    (Some("v"), Some(v)) => direct.set_volume(v as i32),
                    (Some("i"), _) => println!("{}", direct.status()),
                    _ => println!("p, r, s <ms>, v <0-100>, i, q"),
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
        let Some(t) = direct.time() else { break };
        println!("{} / {} ms  {}", t["posMs"], t["lengthMs"], t["state"]);
        if t["eof"] == serde_json::json!(true) {
            break;
        }
    }
    direct.shutdown();
}
