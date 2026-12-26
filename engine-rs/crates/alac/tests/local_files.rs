//! Local `.m4a` files made by FFmpeg, decoded by the reader the engine's local route uses, compared sample for sample with
//! FFmpeg's own decode. Skipped where no `ffmpeg` is installed.

use std::fs::File;
use std::path::Path;
use std::process::Command;

use bad_apple_alac::{PcmStream, SymphoniaDecoder};

fn ffmpeg(args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .output()
        .ok()?;
    assert!(out.status.success(), "ffmpeg: {}", String::from_utf8_lossy(&out.stderr));
    Some(out.stdout)
}

/// Two seconds of two different tones plus noise, so swapped channels or shifted samples cannot pass.
fn fixture(path: &Path, rate: u32, fmt: &str, movflags: &str) -> Option<()> {
    let src = format!("aevalsrc=sin(440*2*PI*t)*0.5+random(0)*0.1|sin(997*2*PI*t)*0.3:s={rate}:d=2");
    let mut args = vec![
        "-f",
        "lavfi",
        "-i",
        &src,
        "-c:a",
        "alac",
        "-sample_fmt",
        fmt,
        "-movflags",
        movflags,
    ];
    if movflags != "+faststart" {
        args.extend(["-frag_duration", "500000"]);
    }
    args.push(path.to_str()?);
    ffmpeg(&args).map(drop)
}

/// FFmpeg's decode, MSB-aligned `i32` like the player's.
fn reference(path: &Path) -> Vec<i32> {
    let raw = ffmpeg(&["-i", path.to_str().unwrap(), "-f", "s32le", "-"]).unwrap();
    raw.chunks_exact(4)
        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

fn ours(path: &Path) -> Result<Vec<i32>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut stream = PcmStream::open(file, SymphoniaDecoder::new()).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while stream.read_block(&mut out).map_err(|e| e.to_string())?.is_some() {}
    Ok(out)
}

#[test]
fn local_alac_files_decode_like_ffmpeg() {
    let dir = std::env::temp_dir().join(format!("adam-alac-local-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fragmented = "+frag_keyframe+empty_moov+default_base_moof";
    let mut failures = Vec::new();
    for (rate, fmt) in [(44_100, "s16p"), (48_000, "s32p"), (96_000, "s32p")] {
        for (shape, flags) in [
            ("fragmented", fragmented),
            ("ordinary", "+faststart"),
            ("hybrid", "+faststart+frag_keyframe"),
        ] {
            let path = dir.join(format!("{shape}-{rate}-{fmt}.m4a"));
            if fixture(&path, rate, fmt, flags).is_none() {
                eprintln!("skipped: no ffmpeg");
                return;
            }
            let want = reference(&path);
            match ours(&path) {
                Ok(got) if got == want => eprintln!("{shape} {rate} {fmt}: exact ({} samples)", got.len()),
                // Samples in `moov` and in fragments: the reader stops early without an error. Local playback must send
                // this layout to another decoder.
                Ok(_) if shape == "hybrid" => eprintln!("{shape} {rate} {fmt}: KNOWN GAP, truncated"),
                Ok(got) => failures.push(format!(
                    "{shape} {rate} {fmt}: {} samples, FFmpeg {}",
                    got.len(),
                    want.len()
                )),
                // A layout the reader cannot take may be refused; fragmented and ordinary files must decode.
                Err(e) if shape == "hybrid" => eprintln!("{shape} {rate} {fmt}: refused: {e}"),
                Err(e) => failures.push(format!("{shape} {rate} {fmt}: {e}")),
            }
        }
    }
    std::fs::remove_dir_all(&dir).ok();
    assert!(failures.is_empty(), "{failures:#?}");
}
