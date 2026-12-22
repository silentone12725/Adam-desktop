//! A headless check against Apple with a signed-in session: starts the engine in this process without the DRM layer, plays a
//! catalog song (AAC) or a live station through the direct player at volume 0, and prints the player's clock. Never prints a
//! token. `ADAM_TOKENS=<json {dev,user}> cargo run -p bad-apple-server --example live_check -- song <id> | radio <station> [hash]`.

use bad_apple_server::assemble::{ApiServer, ServerConfig};
use serde_json::{Value, json};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = std::env::var("ADAM_TOKENS").expect("ADAM_TOKENS");
    let t: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let (dev, user) = (
        t["dev"].as_str().unwrap().to_owned(),
        t["user"].as_str().unwrap().to_owned(),
    );
    let srv = ApiServer::new(
        20041,
        &ServerConfig {
            drm_binary_path: "/nonexistent-adam-drm".into(),
            drm_base_dir: std::env::temp_dir()
                .join("adam-live-check")
                .to_string_lossy()
                .into_owned(),
            get_m3u8_from_device: false,
            ..Default::default()
        },
    );
    srv.start().expect("start");
    srv.engine.direct.set_enabled(true);
    let call = |m: &str, p: &str, b: Option<Value>| {
        let (c, out) = srv.call(m, p, b.map(|v| v.to_string().into_bytes()).as_deref());
        (c, String::from_utf8_lossy(&out).into_owned())
    };
    // Silence first: the level is kept for the player the track opens.
    srv.engine.direct.set_volume(0);
    let mut sid = String::new();
    match args.first().map(String::as_str) {
        Some("song") => {
            let (c, out) = call(
                "POST",
                "/api/v1/playback",
                Some(
                    json!({"assetId": args[1], "storefront": "us", "token": dev, "mediaUserToken": user,
                    "capabilities": {"lossless": true}}),
                ),
            );
            assert_eq!(c, 201, "playback: {}", out.chars().take(200).collect::<String>());
            let s: Value = serde_json::from_str(&out).unwrap();
            println!("session codec={} durationMs={}", s["codec"], s["durationMs"]);
            let id = s["sessionId"].as_str().unwrap();
            sid = id.to_owned();
            let (c, out) = call(
                "POST",
                "/api/v1/vlc/load",
                Some(json!({"sessionId": id, "assetId": args[1], "startMs": 0})),
            );
            println!("load -> {c} {}", out.trim());
        }
        Some("radio") => {
            let (c, out) = call(
                "POST",
                "/api/v1/radio/play",
                Some(
                    json!({"stationId": args[1], "stationHash": args.get(2).cloned().unwrap_or_default(),
                    "token": dev, "mediaUserToken": user}),
                ),
            );
            println!("radio -> {c} {}", out.trim());
        }
        Some("mv") => {
            let mv = bad_apple_server::mvplay::Mv::start(
                &srv.engine,
                &bad_apple_server::mvplay::MvRequest {
                    asset_id: args[1].clone(),
                    storefront: "us".into(),
                    token: dev.clone(),
                    media_user_token: user.clone(),
                    max_height: 360,
                },
            )
            .expect("mv start");
            println!("mv session durationMs={}", mv.info().duration_ms);
            for i in 0..10 {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let (_, t) = call("GET", "/api/v1/vlc/time", None);
                let pos = serde_json::from_str::<Value>(&t).unwrap()["posMs"]
                    .as_i64()
                    .unwrap_or(0);
                let f = mv.frame_at(pos);
                println!(
                    "t+{}s pos={pos} frame={:?} err={:?}",
                    i + 1,
                    f.as_ref().map(|f| (
                        f.width,
                        f.height,
                        f.pts_ms,
                        f.bgra.iter().step_by(97).map(|b| u64::from(*b)).sum::<u64>()
                            / (f.bgra.len() as u64 / 97).max(1)
                    )),
                    mv.error()
                );
                if i == 5 {
                    let (c, _) = call(
                        "POST",
                        "/api/v1/vlc/seek",
                        Some(json!({"posMs": 90000, "sessionId": mv.info().session_id})),
                    );
                    mv.seek(90000);
                    println!("seek 90s -> {c}");
                }
            }
            mv.stop();
            srv.stop();
            return;
        }
        _ => panic!("song <id> | radio <station> [hash]"),
    }
    call("POST", "/api/v1/vlc/volume", Some(json!({"volume": 0})));
    for i in 0..8 {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let (_, t) = call("GET", "/api/v1/vlc/time", None);
        println!("t+{}s {}", i + 1, t.trim());
        if i == 3 && args[0] == "song" {
            let (c, o) = call(
                "POST",
                "/api/v1/vlc/seek",
                Some(json!({"posMs": 60000, "sessionId": sid})),
            );
            println!("seek -> {c} {}", o.trim());
        }
    }
    let (_, st) = call("GET", "/api/v1/audio/output", None);
    println!("output {}", st.trim());
    srv.stop();
}
