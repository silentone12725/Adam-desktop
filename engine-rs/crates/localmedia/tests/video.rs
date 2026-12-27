//! A video's picture and sound against each other: a file with a white flash and a beep at the same moment, decoded the
//! way the player decodes it, from the start, after seeks, and at other speeds. Skipped without FFmpeg.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use bad_apple_localmedia::subtitles::{self, Source};
use bad_apple_localmedia::{Open, Picture, picture_command, picture_size, probe::probe, video_sound};

const FPS: f64 = 25.0;

fn ffmpeg(args: &[&str], out: &Path) -> bool {
    let program = std::env::var_os("ADAM_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
    Command::new(program)
        .args(["-nostdin", "-v", "error", "-y"])
        .args(args)
        .arg(out)
        .status()
        .is_ok_and(|s| s.success())
}

/// Black and silent but for a white flash and a beep at `mark` seconds, `length` seconds long. `extra` goes before the
/// output's name.
fn marked(dir: &Path, name: &str, mark: f64, length: f64, extra: &[&str]) -> Option<PathBuf> {
    let path = dir.join(name);
    let video =
        format!("color=black:s=160x90:r={FPS}:d={length},drawbox=c=white:t=fill:enable='between(t,{mark},{mark}+0.2)'");
    let audio = format!("aevalsrc='if(between(t,{mark},{mark}+0.2),sin(2*PI*1000*t),0)':s=48000:d={length}");
    let mut args = vec!["-f", "lavfi", "-i", &video, "-f", "lavfi", "-i", &audio];
    args.extend([
        "-pix_fmt", "yuv420p", "-c:v", "libx264", "-g", "50", "-c:a", "flac", "-strict", "-2",
    ]);
    args.extend(extra);
    ffmpeg(&args, &path).then_some(path)
}

/// Seconds from `at_ms` of the file to the flash, in played time.
fn flash(path: &Path, at_ms: i64) -> Option<f64> {
    let info = probe(path).unwrap();
    let p = Picture {
        at_us: at_ms * 1000,
        max_height: 1080,
        hardware: None,
        burn: None,
    };
    let mut child = picture_command(path, &info, &p)?.spawn().unwrap();
    let mut out = Vec::new();
    child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
    child.wait().unwrap();
    let header_end = out.iter().position(|&b| b == b'\n')?;
    let header = String::from_utf8_lossy(&out[..header_end]).into_owned();
    let rate = header
        .split_whitespace()
        .find_map(|t| t.strip_prefix('F'))?
        .split_once(':')?;
    let rate = rate.0.parse::<f64>().ok()? / rate.1.parse::<f64>().ok()?;
    let (w, h) = picture_size(&info, 1080)?;
    let frame = 6 + (w * h * 3 / 2) as usize;
    out[header_end + 1..]
        .chunks_exact(frame)
        .position(|f| f[6 + (w * h / 2) as usize] > 128)
        .map(|n| n as f64 / rate)
}

/// Seconds of the file from `at_ms` to the beep, and to the sound's end, played at `speed` percent.
fn beep(path: &Path, at_ms: i64, speed: u32) -> (Option<f64>, f64) {
    let info = probe(path).unwrap();
    let (mut track, tape) = bad_apple_player::tape(video_sound(path, &info, Open::default()).unwrap(), speed);
    let f = track.source.format();
    let rate = u64::from(f.rate);
    let from = at_ms as u64 * rate / 1000;
    track.source.seek(from).unwrap();
    let (mut block, mut found, mut end) = (Vec::new(), None, from);
    loop {
        block.clear();
        let Some((start, frames)) = track.source.read_block(&mut block).unwrap() else {
            break;
        };
        end = start + frames as u64;
        if found.is_none() {
            found = block
                .chunks_exact(usize::from(f.channels))
                .position(|s| s[0].unsigned_abs() > 1 << (f.bits - 4))
                .map(|n| (tape.media(start + n as u64) - from) as f64 / rate as f64);
        }
    }
    (found, tape.media(end) as f64 / rate as f64)
}

/// The flash and the beep each `expected` seconds after `at_ms`, and so together.
fn check(path: &Path, at_ms: i64, speed: u32, expected: f64) {
    let (picture, (sound, _)) = (flash(path, at_ms), beep(path, at_ms, speed));
    let (Some(picture), Some(sound)) = (picture, sound) else {
        panic!("{path:?} at {at_ms} ms, {speed}%: flash {picture:?}, beep {sound:?}");
    };
    let what = format!("{path:?} at {at_ms} ms, {speed}%: flash {picture:.3}, beep {sound:.3}, expected {expected:.3}");
    // One frame of the decoded picture, or 20 ms, whichever is larger. Stretched, the sound is placed within a piece
    // of the stretcher (20 ms of output) of where it would be exactly.
    let frame = (1.0 / FPS).max(0.020) + 0.001;
    let stretch = if speed == 100 {
        0.0
    } else {
        0.020 * f64::from(speed) / 100.0
    };
    assert!((picture - expected).abs() <= frame, "{what}");
    assert!((sound - expected).abs() <= 0.020 + stretch, "{what}");
    assert!((picture - sound).abs() <= 0.045, "{what}");
}

#[test]
fn flash_and_beep_stay_together_from_the_start_after_seeks_and_at_other_speeds() {
    let dir = tempfile::tempdir().unwrap();
    let Some(plain) = marked(dir.path(), "plain.mkv", 8.0, 20.0, &[]) else {
        eprintln!("skipped: no ffmpeg with libx264");
        return;
    };
    check(&plain, 0, 100, 8.0);
    check(&plain, 7_000, 100, 1.0);
    check(&plain, 7_930, 100, 0.070);
    check(&plain, 0, 200, 8.0);
    check(&plain, 6_000, 50, 2.0);
    // Timestamps that do not start at zero.
    let shifted = dir.path().join("shifted.mkv");
    let source = plain.to_str().unwrap();
    assert!(ffmpeg(
        &["-i", source, "-c", "copy", "-output_ts_offset", "1000"],
        &shifted
    ));
    check(&shifted, 0, 100, 8.0);
    check(&shifted, 7_000, 100, 1.0);
}

#[test]
fn a_late_picture_is_black_until_it_starts_and_the_sound_lasts_the_whole_file() {
    let dir = tempfile::tempdir().unwrap();
    let Some(plain) = marked(dir.path(), "a.mkv", 3.0, 6.0, &[]) else {
        eprintln!("skipped: no ffmpeg with libx264");
        return;
    };
    // The same picture and sound, the picture starting two seconds later.
    let late = dir.path().join("late.mkv");
    let source = plain.to_str().unwrap();
    let made = ffmpeg(
        &[
            "-itsoffset",
            "2",
            "-i",
            source,
            "-i",
            source,
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-c",
            "copy",
        ],
        &late,
    );
    assert!(made);
    let (picture, (sound, length)) = (flash(&late, 0).unwrap(), beep(&late, 0, 100));
    assert!((picture - 5.0).abs() < 0.05, "{picture}");
    assert!((sound.unwrap() - 3.0).abs() < 0.03, "{sound:?}");
    assert!((length - 8.0).abs() < 0.1, "padded to the picture's end: {length}");

    // A video with no sound plays in silence for its whole length.
    let mute = dir.path().join("mute.mkv");
    assert!(ffmpeg(&["-i", source, "-an", "-c", "copy"], &mute));
    let (sound, length) = beep(&mute, 1_000, 100);
    assert!(sound.is_none() && (length - 6.0).abs() < 0.1, "{sound:?} {length}");
}

#[test]
fn a_picture_is_decoded_as_it_is_meant_to_be_seen() {
    let dir = tempfile::tempdir().unwrap();
    let Some(plain) = marked(dir.path(), "a.mp4", 1.0, 2.0, &["-strict", "-2"]) else {
        eprintln!("skipped: no ffmpeg with libx264");
        return;
    };
    let size = |p: &Path, max| picture_size(&probe(p).unwrap(), max).unwrap();
    assert_eq!(size(&plain, 1080), (160, 90));
    assert_eq!(size(&plain, 46), (82, 46), "capped, both sides even");
    let source = plain.to_str().unwrap();
    let turned = dir.path().join("turned.mp4");
    if ffmpeg(
        &["-display_rotation", "90", "-i", source, "-c", "copy", "-strict", "-2"],
        &turned,
    ) {
        assert_eq!(size(&turned, 1080), (90, 160));
    }
    let wide = dir.path().join("wide.mp4");
    assert!(ffmpeg(
        &["-i", source, "-c", "copy", "-aspect", "32:9", "-strict", "-2"],
        &wide
    ));
    assert_eq!(size(&wide, 1080), (320, 90));
}

#[test]
fn subtitles_inside_a_file_and_beside_it_are_on_media_time() {
    let dir = tempfile::tempdir().unwrap();
    let Some(plain) = marked(dir.path(), "a.mkv", 1.0, 6.0, &[]) else {
        eprintln!("skipped: no ffmpeg with libx264");
        return;
    };
    let srt = dir.path().join("lines.srt");
    std::fs::write(&srt, "1\n00:00:02,000 --> 00:00:03,000\nHello\n\n").unwrap();
    let with = dir.path().join("with.mkv");
    let (source, lines) = (plain.to_str().unwrap(), srt.to_str().unwrap());
    assert!(ffmpeg(
        &[
            "-i",
            source,
            "-i",
            lines,
            "-map",
            "0",
            "-map",
            "1",
            "-c",
            "copy",
            "-output_ts_offset",
            "100"
        ],
        &with
    ));
    let info = probe(&with).unwrap();
    let inside = subtitles::embedded(&info).next().expect("a subtitle stream").index;
    for source in [Source::Stream(inside), Source::File(srt.clone())] {
        let cues = subtitles::cues(&with, &info, &source).unwrap();
        assert_eq!(cues.len(), 1, "{source:?}");
        assert!(
            (cues[0].start_ms - 2000).abs() <= 20,
            "{source:?}: {}",
            cues[0].start_ms
        );
        assert_eq!(cues[0].text, "Hello");
    }
}

/// A PGS stream showing one white block, bottom centre of a 320x180 picture, from `from` to `to` seconds.
fn pgs(from: u32, to: u32) -> Vec<u8> {
    fn segment(out: &mut Vec<u8>, at: u32, kind: u8, body: &[u8]) {
        out.extend_from_slice(b"PG");
        out.extend_from_slice(&(at * 90_000).to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        out.push(kind);
        out.extend_from_slice(&(body.len() as u16).to_be_bytes());
        out.extend_from_slice(body);
    }
    let be = |values: &[u16]| values.iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();
    let (w, h, x, y) = (100u16, 20u16, 110u16, 150u16);
    let composition = |number: u16, shown: bool| {
        let mut b = be(&[320, 180]);
        b.push(0x10);
        b.extend(number.to_be_bytes());
        b.extend([if shown { 0x80 } else { 0 }, 0, 0, u8::from(shown)]);
        if shown {
            b.extend(be(&[0, 0, x, y]));
        }
        b
    };
    let mut window = vec![1, 0];
    window.extend(be(&[x, y, w, h]));
    // A run of `w` pixels of palette entry 1, then the end of the line.
    let lines: Vec<u8> = (0..h)
        .flat_map(|_| [0, 0xc0 | (w >> 8) as u8, w as u8, 1, 0, 0])
        .collect();
    let mut object = vec![0, 0, 0, 0xc0];
    object.extend_from_slice(&(lines.len() as u32 + 4).to_be_bytes()[1..]);
    object.extend(be(&[w, h]));
    object.extend(&lines);
    let mut out = Vec::new();
    segment(&mut out, from, 0x16, &composition(0, true));
    segment(&mut out, from, 0x17, &window);
    segment(&mut out, from, 0x14, &[0, 0, 1, 235, 128, 128, 255]);
    segment(&mut out, from, 0x15, &object);
    segment(&mut out, from, 0x80, &[]);
    segment(&mut out, to, 0x16, &composition(1, false));
    segment(&mut out, to, 0x17, &window);
    segment(&mut out, to, 0x80, &[]);
    out
}

#[test]
fn a_picture_subtitle_already_on_screen_survives_a_seek() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("block.sup"), pgs(2, 40)).unwrap();
    let file = dir.path().join("subs.mkv");
    let block = dir.path().join("block.sup");
    let args = "-f lavfi -i color=c=black:s=320x180:r=10:d=50 -f sup -i";
    let mut args: Vec<&str> = args.split(' ').collect();
    args.push(block.to_str().unwrap());
    args.extend("-map 0 -map 1 -c:v libx264 -g 10 -c:s copy".split(' '));
    assert!(ffmpeg(&args, &file), "FFmpeg could not make the file");
    let info = probe(&file).unwrap();
    let sub = subtitles::embedded(&info).next().expect("the subtitle stream");
    assert!(subtitles::is_picture(sub));
    // The brightest pixel where the block goes, in the first frame from `at`.
    let lit_in = |file: &Path, at_s: i64| {
        let what = Picture {
            at_us: at_s * 1_000_000,
            max_height: 180,
            hardware: None,
            burn: Some(&bad_apple_localmedia::Burn::Pictures(sub.index)),
        };
        let info = probe(file).unwrap();
        let out = picture_command(file, &info, &what).unwrap().output().unwrap().stdout;
        let header = out.iter().position(|&b| b == b'\n').unwrap() + 1 + "FRAME\n".len();
        out[header + 160 * 320 + 160]
    };
    let lit = |at_s| lit_in(&file, at_s);
    assert!(lit(20) > 200, "shown since 2 s, asked for at 20 s: {}", lit(20));
    assert!(lit(45) < 40, "gone again: {}", lit(45));
    // The same block as a DVD's pictures.
    let dvd = dir.path().join("dvd.mkv");
    assert!(ffmpeg(
        &[
            "-i",
            file.to_str().unwrap(),
            "-map",
            "0",
            "-c:v",
            "copy",
            "-c:s",
            "dvdsub"
        ],
        &dvd
    ));
    assert!(subtitles::is_picture(
        subtitles::embedded(&probe(&dvd).unwrap())
            .next()
            .expect("the DVD stream")
    ));
    assert!(lit_in(&dvd, 20) > 150, "DVD pictures: {}", lit_in(&dvd, 20));
}

#[test]
fn styled_text_is_drawn_into_the_picture_on_time() {
    let dir = tempfile::tempdir().unwrap();
    let Some(plain) = marked(dir.path(), "a.mkv", 9.0, 9.5, &[]) else {
        eprintln!("skipped: no ffmpeg with libx264");
        return;
    };
    // Names with what a filter graph treats as its own.
    let ass = dir.path().join("it's [a], b;c: d.ass");
    let text = "[Script Info]\nPlayResX: 160\nPlayResY: 90\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, Alignment\n\
Style: D,Sans,40,&H00FFFFFF,5\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
Dialogue: 0,0:00:03.00,0:00:05.00,D,,0,0,0,,MMMM\n";
    std::fs::write(&ass, text).unwrap();
    let with = dir.path().join("o'k, [x];.mkv");
    let source = plain.to_str().unwrap();
    let made = ffmpeg(
        &[
            "-i",
            source,
            "-i",
            ass.to_str().unwrap(),
            "-map",
            "0",
            "-map",
            "1",
            "-c",
            "copy",
            "-output_ts_offset",
            "100",
        ],
        &with,
    );
    assert!(made);
    let info = probe(&with).unwrap();
    let inside = subtitles::embedded(&info).next().expect("a subtitle stream").index;
    // The brightest luma of the first picture from `at_ms`.
    let brightest = |source: &Source, offset_ms, at_ms: i64| {
        let burn = bad_apple_localmedia::Burn::Styled {
            source: source.clone(),
            offset_ms,
        };
        let what = Picture {
            at_us: at_ms * 1000,
            max_height: 90,
            hardware: None,
            burn: Some(&burn),
        };
        let out = picture_command(&with, &info, &what).unwrap().output().unwrap().stdout;
        let header = out.iter().position(|&b| b == b'\n').expect("no picture") + 1;
        out[header + 6..][..160 * 90].iter().copied().max().unwrap()
    };
    for source in [Source::Stream(inside), Source::File(ass.clone())] {
        assert!(brightest(&source, 0, 2_000) < 200, "{source:?}: not yet");
        assert!(brightest(&source, 0, 4_000) > 200, "{source:?}: shown");
        assert!(brightest(&source, 0, 6_000) < 200, "{source:?}: gone");
        assert!(brightest(&source, 2_000, 6_000) > 200, "{source:?}: two seconds later");
    }
}

#[test]
fn every_kind_of_text_subtitle_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let Some(plain) = marked(dir.path(), "a.mkv", 1.0, 6.0, &[]) else {
        eprintln!("skipped: no ffmpeg with libx264");
        return;
    };
    let srt = dir.path().join("lines.srt");
    std::fs::write(&srt, "1\n00:00:02,000 --> 00:00:03,000\nHello\n\n").unwrap();
    let vtt = dir.path().join("lines.vtt");
    std::fs::write(&vtt, "WEBVTT\n\n00:02.000 --> 00:03.000\nHello\n").unwrap();
    let (video, lines) = (plain.to_str().unwrap(), srt.to_str().unwrap());
    let mut found = vec![(plain.clone(), Source::File(vtt.clone()))];
    for (name, codec) in [("v.webm.mkv", "webvtt"), ("m.mp4", "mov_text"), ("s.mkv", "srt")] {
        let with = dir.path().join(name);
        let args = [
            "-i", video, "-i", lines, "-map", "0:v", "-map", "1", "-c:v", "copy", "-c:s", codec,
        ];
        assert!(ffmpeg(&args, &with), "{codec}");
        let index = subtitles::embedded(&probe(&with).unwrap()).next().expect(codec).index;
        found.push((with, Source::Stream(index)));
    }
    for (file, source) in found {
        let cues = subtitles::cues(&file, &probe(&file).unwrap(), &source).unwrap();
        assert_eq!(cues.len(), 1, "{file:?} {source:?}");
        assert!((cues[0].start_ms - 2000).abs() <= 50, "{file:?}: {}", cues[0].start_ms);
        assert_eq!(cues[0].text, "Hello");
    }
}
