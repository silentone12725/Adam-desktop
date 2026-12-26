//! The compatibility table in `docs/local-formats.md`: every row there is a file made here and played the way the app
//! plays it. A format the installed FFmpeg cannot write is reported and skipped.

use std::path::Path;
use std::process::Command;

use bad_apple_localmedia::{Open, Picture, open_audio, picture_command, probe::probe, video_sound};
use bad_apple_player::Track;

fn ffmpeg(args: &[&str], out: &Path) -> bool {
    Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .arg(out)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Seconds of sound, and whether any of it is not silence.
fn play(mut track: Track) -> (f64, bool) {
    let f = track.source.format();
    let (mut block, mut frames, mut heard) = (Vec::new(), 0, false);
    loop {
        block.clear();
        let Some((_, n)) = track.source.read_block(&mut block).expect("it reads") else {
            break;
        };
        frames += n;
        heard |= block.iter().any(|&s| s.unsigned_abs() > 1 << (f.bits - 6));
    }
    (frames as f64 / f64::from(f.rate), heard)
}

/// File name, then how FFmpeg is told to write it.
const SOUND: &[(&str, &[&str])] = &[
    ("a.flac", &["-c:a", "flac"]),
    ("a.mp3", &["-c:a", "libmp3lame"]),
    ("aac.m4a", &["-c:a", "aac"]),
    ("alac.m4a", &["-c:a", "alac"]),
    ("a.m4b", &["-c:a", "aac", "-f", "ipod"]),
    ("a.aac", &["-c:a", "aac"]),
    ("vorbis.ogg", &["-c:a", "libvorbis"]),
    ("a.oga", &["-c:a", "flac", "-f", "ogg"]),
    ("a.opus", &["-c:a", "libopus"]),
    ("16.wav", &["-c:a", "pcm_s16le"]),
    ("24.wav", &["-c:a", "pcm_s24le"]),
    ("float.wav", &["-c:a", "pcm_f32le"]),
    ("a.aif", &["-c:a", "pcm_s16be"]),
    ("a.aiff", &["-c:a", "pcm_s24be"]),
    ("a.caf", &["-c:a", "alac"]),
    ("a.wma", &["-c:a", "wmav2"]),
    ("a.wv", &["-c:a", "wavpack"]),
    ("a.tta", &["-c:a", "tta"]),
    ("a.ac3", &["-c:a", "ac3"]),
];

/// File name, then its picture and sound codecs.
const VIDEO: &[(&str, &str, &str)] = &[
    ("h264.mp4", "libx264", "aac"),
    ("hevc.mp4", "libx265", "aac"),
    ("av1.mp4", "libsvtav1", "aac"),
    ("h264.m4v", "libx264", "aac"),
    ("h264.mov", "libx264", "pcm_s16le"),
    ("prores.mov", "prores_ks", "pcm_s24le"),
    ("h264.mkv", "libx264", "flac"),
    ("hevc.mkv", "libx265", "ac3"),
    ("av1.mkv", "libsvtav1", "libopus"),
    ("vp9.mkv", "libvpx-vp9", "libvorbis"),
    ("vp9.webm", "libvpx-vp9", "libopus"),
    ("vp8.webm", "libvpx", "libvorbis"),
    ("eac3.mkv", "libx264", "eac3"),
    ("dts.mkv", "libx264", "dca"),
    ("truehd.mkv", "libx264", "truehd"),
    ("mpeg4.avi", "mpeg4", "libmp3lame"),
    ("wmv2.wmv", "wmv2", "wmav2"),
    ("mpeg1.mpg", "mpeg1video", "mp2"),
    ("mpeg2.mpeg", "mpeg2video", "mp2"),
    ("h264.ts", "libx264", "aac"),
    ("mpeg2.m2ts", "mpeg2video", "ac3"),
    ("theora.ogv", "libtheora", "libvorbis"),
];

#[test]
fn every_sound_format_in_the_table_plays() {
    let dir = tempfile::tempdir().unwrap();
    let mut bad = Vec::new();
    for (name, args) in SOUND {
        let path = dir.path().join(name);
        let mut all = vec![
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=2",
            "-ac",
            "2",
        ];
        all.extend_from_slice(args);
        if !ffmpeg(&all, &path) {
            eprintln!("not tested: this FFmpeg cannot write {name}");
            continue;
        }
        match open_audio(&path, Open::default()) {
            Ok(file) => {
                let (seconds, heard) = play(file.track);
                if !heard || (seconds - 2.0).abs() > 0.15 {
                    bad.push(format!("{name}: {seconds:.3} s, heard {heard}"));
                }
            }
            Err(e) => bad.push(format!("{name}: {e}")),
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn every_video_format_in_the_table_plays() {
    let dir = tempfile::tempdir().unwrap();
    let mut bad = Vec::new();
    for (name, picture, sound) in VIDEO {
        let path = dir.path().join(name);
        // MPEG-1 has a short list of frame rates and needs even sizes: 25 fps at 320x240 suits them all.
        let all = [
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=25:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=sample_rate=48000:duration=2",
            "-ac",
            "2",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            picture,
            "-c:a",
            sound,
            "-strict",
            "-2",
        ];
        if !ffmpeg(&all, &path) {
            eprintln!("not tested: this FFmpeg cannot write {name}");
            continue;
        }
        let info = match probe(&path) {
            Ok(info) => info,
            Err(e) => {
                bad.push(format!("{name}: {e}"));
                continue;
            }
        };
        let what = Picture {
            at_us: 0,
            max_height: 240,
            hardware: None,
            burn: None,
        };
        let out = picture_command(&path, &info, &what)
            .map(|mut c| c.output().unwrap().stdout)
            .unwrap_or_default();
        let frames = out.len() / (320 * 240 * 3 / 2 + 6);
        match video_sound(&path, &info, Open::default()) {
            Ok(track) => {
                let (seconds, heard) = play(track);
                if !heard || (seconds - 2.0).abs() > 0.2 || !(45..=55).contains(&frames) {
                    bad.push(format!(
                        "{name}: {frames} pictures, {seconds:.3} s of sound, heard {heard}"
                    ));
                }
            }
            Err(e) => bad.push(format!("{name}: {e}")),
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}
