//! `playback_live_test.go` and `itun_live_test.go`: live checks against Apple with the DRM session on disk. Ignored by
//! default; run with `cargo test -p bad-apple-server -- --ignored live_`. The tokens come from the engine's own state (the web
//! developer token and the DRM session's media-user token) and are never printed.

use std::io::Write;
use std::process::Command;
use std::time::Duration;

use bad_apple_core::context::Context;
use bad_apple_core::pipeline::StreamKind;
use bad_apple_drm::backend::DrmProvider;
use bad_apple_playback::OpenRequest;
use sha2::{Digest, Sha256};

use crate::assemble::{ApiServer, ServerConfig};

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

/// Collects into a file and a hash, failing the write once `max` bytes are in (0: no cap).
struct CapWriter {
    file: std::fs::File,
    hash: Sha256,
    max: u64,
    n: u64,
}

impl Write for CapWriter {
    fn write(&mut self, p: &[u8]) -> std::io::Result<usize> {
        let take = if self.max > 0 && self.n + p.len() as u64 > self.max {
            (self.max - self.n) as usize
        } else {
            p.len()
        };
        self.file.write_all(&p[..take])?;
        self.hash.update(&p[..take]);
        self.n += take as u64;
        if take < p.len() {
            return Err(std::io::Error::other("byte cap reached"));
        }
        Ok(take)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The final `time=HH:MM:SS.xx` ffmpeg reported, in seconds.
fn last_time(out: &str) -> f64 {
    let Some(i) = out.rfind("time=") else { return 0.0 };
    let Some(t) = out.get(i + 5..i + 13) else { return 0.0 };
    let mut p = t.split(':');
    let (Some(h), Some(m), Some(s)) = (p.next(), p.next(), p.next()) else {
        return 0.0;
    };
    match (h.parse::<f64>(), m.parse::<f64>(), s.parse::<f64>()) {
        (Ok(h), Ok(m), Ok(s)) => h * 3600.0 + m * 60.0 + s,
        _ => 0.0,
    }
}

/// Live check of the real playback pipeline against Apple: open a session, stream it through the decrypt stages, then decode
/// the result with FFmpeg.
///
/// * `PLAY_ADAM`      catalog id (song or music video)
/// * `PLAY_KIND`      `alac` | `aac` | `atmos` | `mv` | `mvaudio` (default `alac`)
/// * `PLAY_DRM_DIR`   the drm directory (holds `files/` and `rootfs/`)
/// * `PLAY_SF`        storefront (default `in`)
/// * `PLAY_MAXMB`     stop after this many MiB of the stream (default: the whole stream)
#[test]
#[ignore = "live: needs PLAY_ADAM and PLAY_DRM_DIR and a signed-in DRM session"]
fn live_playback() {
    let (Some(adam), Some(drm_dir)) = (env("PLAY_ADAM"), env("PLAY_DRM_DIR")) else {
        eprintln!("skipped: PLAY_ADAM / PLAY_DRM_DIR not set");
        return;
    };
    let kind = env("PLAY_KIND").unwrap_or_else(|| "alac".into());
    let sf = env("PLAY_SF").unwrap_or_else(|| "in".into());
    let max_bytes = env("PLAY_MAXMB").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) << 20;

    let s = ApiServer::new(
        0,
        &ServerConfig {
            drm_binary_path: drm_dir.clone(),
            drm_base_dir: format!("{drm_dir}/files"),
            ..Default::default()
        },
    );
    let e = &s.engine;
    let (ctx, _c) = Context::background().with_timeout(Duration::from_secs(12 * 60));
    let token = e.amp.as_ref().expect("amp").get_token(&ctx).expect("developer token");
    let mut_ = e.media_user_token();
    assert!(!mut_.is_empty(), "no media-user token in the DRM session");
    let pm = e.pm.clone().expect("pm");
    let sess = pm
        .open(
            &ctx,
            &OpenRequest {
                asset_id: adam,
                storefront: sf,
                token,
                mut_,
                lossless: kind == "alac",
                atmos: kind == "atmos",
                video: kind == "mv" || kind == "mvaudio",
                private: true,
                ..Default::default()
            },
        )
        .unwrap_or_else(|err| panic!("open {kind} session: {err}"));
    eprintln!(
        "opened: codec={:?} spatial={:?} type={} dur={}ms audio={} video={}",
        sess.codec, sess.spatial_audio, sess.kind, sess.duration_ms, sess.capabilities.audio, sess.capabilities.video
    );
    let (stream_kind, suffix) = if kind == "mv" {
        (StreamKind::Video, ".mp4")
    } else {
        (StreamKind::Audio, ".m4a")
    };
    let path = std::env::temp_dir().join(format!("playlive-{}{suffix}", std::process::id()));
    let mut cw = CapWriter {
        file: std::fs::File::create(&path).expect("create"),
        hash: Sha256::new(),
        max: max_bytes,
        n: 0,
    };
    let res = pm.stream(&ctx, &sess.id, stream_kind, &mut cw);
    pm.release(&sess.id);
    let capped = res
        .as_ref()
        .err()
        .is_some_and(|e| e.chain().any(|c| c.to_string().contains("byte cap reached")));
    if let Err(e) = &res {
        assert!(capped, "stream {kind}: {e}");
    }
    eprintln!(
        "streamed {:.1} MiB (capped={capped}) SHA256 {:x}",
        cw.n as f64 / (1u64 << 20) as f64,
        cw.hash.clone().finalize()
    );
    assert!(cw.n > 0, "empty stream");

    // A wrong key turns the media into noise, which the decoder rejects packet after packet. An uncapped stream must decode
    // cleanly; one cut at the byte cap ends mid-fragment, which costs a handful of lines at the tail, so count the errors.
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-stats", "-i"])
        .arg(&path)
        .args(["-f", "null", "-"])
        .output()
        .expect("ffmpeg");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let err_lines = text
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains("time=") && !l.starts_with("size="))
        .count();
    let decoded = last_time(&text);
    let _ = std::fs::remove_file(&path);
    eprintln!("ffmpeg decoded {decoded:.1} s of the {kind} stream, {err_lines} error line(s), capped={capped}");
    assert!(
        decoded >= 3.0,
        "ffmpeg decoded only {decoded:.1} s: the stream is not valid media"
    );
    assert!(
        !(capped && err_lines > 10),
        "{err_lines} decode errors in a truncated stream: the decrypted data looks corrupt"
    );
    assert!(
        capped || (err_lines == 0 && out.status.success()),
        "ffmpeg could not decode the decrypted stream ({err_lines} error lines)"
    );
    s.stop();
}

/// Live check that the DRM libraries reach Apple for the progressive music-video asset (`ITUN_ADAM`, `ITUN_DRM_DIR`). The
/// progressive path ends where the Go test's `ITUN_URL_ONLY` mode does: the asset is returned, and the engine's "no sinf"
/// refusal is the deliberate answer for a file it cannot decrypt.
#[test]
#[ignore = "live: needs ITUN_ADAM and ITUN_DRM_DIR and a signed-in DRM session"]
fn live_itun_progressive_url() {
    let (Some(adam), Some(drm_dir)) = (env("ITUN_ADAM"), env("ITUN_DRM_DIR")) else {
        eprintln!("skipped: ITUN_ADAM / ITUN_DRM_DIR not set");
        return;
    };
    let adam: u64 = adam.parse().expect("ITUN_ADAM is a catalog id");
    let s = ApiServer::new(
        0,
        &ServerConfig {
            drm_binary_path: drm_dir.clone(),
            drm_base_dir: format!("{drm_dir}/files"),
            ..Default::default()
        },
    );
    let dm = s
        .engine
        .dm
        .clone()
        .expect("no DRM manager: the libdrm_client library was not found");
    let (ctx, _c) = Context::background().with_timeout(Duration::from_secs(25 * 60));
    match dm.get_progressive_mv_url(&ctx, adam) {
        Ok((cdn, download_key)) => {
            // Host and path only: the query carries signed access parameters.
            let host = cdn.split('/').nth(2).unwrap_or("");
            eprintln!(
                "progressive URL: host={host} queryLen={} downloadKeyLen={}",
                cdn.split('?').nth(1).map_or(0, str::len),
                download_key.len()
            );
            assert!(cdn.starts_with("https://"), "progressive URL does not parse");
        }
        Err(e) => {
            if env("ITUN_URL_ONLY").is_some() && e.to_string().contains("no sinf") {
                eprintln!("reached Apple, asset returned; engine refused as expected: {e}");
            } else {
                panic!("get_progressive_mv_url: {e}");
            }
        }
    }
    s.stop();
}
