//! Sources against FFmpeg's own decode of the same file, and through the player. Needs `ffmpeg` and `ffprobe` to make the
//! fixtures; without them the tests skip.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use bad_apple_localmedia::{Open, Opened, clock, open_audio, probe};
use bad_apple_player::{Player, PlayerConfig, PlayerState, Track};
use bad_apple_sink::FakeSink;

fn run(args: &[&str]) -> Vec<u8> {
    let o = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    o.stdout
}

/// (name, rate, FFmpeg output arguments, lossless)
const FIXTURES: [(&str, u32, &[&str], bool); 13] = [
    ("a 16.flac", 44_100, &["-sample_fmt", "s16"], true),
    ("b24.flac", 96_000, &["-sample_fmt", "s32"], true),
    ("c.wav", 48_000, &["-c:a", "pcm_s24le"], true),
    ("d.m4a", 44_100, &["-c:a", "alac", "-sample_fmt", "s16p"], true),
    (
        "frag.m4a",
        48_000,
        &[
            "-c:a",
            "alac",
            "-movflags",
            "+frag_keyframe+empty_moov+default_base_moof",
            "-frag_duration",
            "500000",
        ],
        true,
    ),
    // Samples in `moov` and in fragments both.
    (
        "hybrid.m4a",
        44_100,
        &[
            "-c:a",
            "alac",
            "-sample_fmt",
            "s16p",
            "-movflags",
            "+faststart+frag_keyframe",
            "-frag_duration",
            "500000",
        ],
        true,
    ),
    ("hi24.m4a", 96_000, &["-c:a", "alac", "-sample_fmt", "s32p"], true),
    ("i24.caf", 48_000, &["-c:a", "alac", "-sample_fmt", "s32p"], true),
    ("e.mp3", 44_100, &["-c:a", "libmp3lame"], false),
    ("f.ogg", 48_000, &["-c:a", "libvorbis"], false),
    // No noise substitution: decoded noise is random, so a seek could not be compared with playing through.
    ("g.m4a", 44_100, &["-c:a", "aac", "-aac_pns", "0"], false),
    ("h – ünï.opus", 48_000, &["-c:a", "libopus"], false),
    ("-dash:colon.wma", 44_100, &["-c:a", "wmav2"], false),
];

fn fixtures() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(dir) = std::env::var_os("ADAM_TEST_NO_FFMPEG") {
            return Some(dir.into());
        }
        Command::new("ffmpeg").arg("-version").output().ok()?;
        Command::new("ffprobe").arg("-version").output().ok()?;
        let dir = std::env::temp_dir().join(format!("adam-localmedia-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, rate, args, _) in FIXTURES {
            let noise = format!("anoisesrc=r={rate}:d=3:a=0.3:s=1");
            let out = format!("file:{}", dir.join(name).display());
            let mut a = vec!["-f", "lavfi", "-i", &noise, "-ac", "2"];
            a.extend_from_slice(args);
            a.push(&out);
            run(&a);
        }
        Some(dir)
    })
    .as_deref()
}

fn reference(path: &Path) -> Vec<i32> {
    let input = format!("file:{}", path.display());
    run(&["-i", &input, "-f", "s32le", "pipe:1"])
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| i32::from_le_bytes(*b))
        .collect()
}

/// Every sample of a track, checking that the blocks are contiguous from `first`.
#[track_caller]
fn drain(track: &mut Track, first: u64) -> Vec<i32> {
    let channels = usize::from(track.source.format().channels);
    let (mut all, mut block, mut at) = (Vec::new(), Vec::new(), first);
    loop {
        block.clear();
        let Some((start, frames)) = track.source.read_block(&mut block).unwrap() else {
            return all;
        };
        assert_eq!((start, block.len()), (at, frames * channels));
        at += frames as u64;
        all.extend_from_slice(&block);
    }
}

#[test]
fn every_fixture_plays_and_lossless_is_exact() {
    let Some(dir) = fixtures() else { return };
    let mut wrong = Vec::new();
    for (name, rate, _, lossless) in FIXTURES {
        let path = dir.join(name);
        let Opened { mut track, native, .. } =
            open_audio(&path, Open::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let got = drain(&mut track, 0);
        let want = reference(&path);
        println!(
            "{name}: native={native} frames {} ffmpeg {}",
            got.len() / 2,
            want.len() / 2
        );
        if lossless && got != want {
            wrong.push(format!("{name}: not sample-exact"));
        }
        // Lossy decoders differ in the last bits and in how much padding they trim.
        let slack = rate / 20;
        if (got.len() as i64 / 2 - want.len() as i64 / 2).abs() > i64::from(slack) {
            wrong.push(format!(
                "{name}: {} frames, ffmpeg has {}",
                got.len() / 2,
                want.len() / 2
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn starting_and_seeking_land_on_the_frame() {
    let Some(dir) = fixtures() else { return };
    let mut wrong = Vec::new();
    for (name, rate, _, lossless) in FIXTURES {
        if !lossless {
            continue;
        }
        let path = dir.join(name);
        let want = reference(&path);
        let at = rate as usize * 2 * 2; // 2 s, stereo
        // Opened there: frame 0 is that moment.
        let Opened { mut track, .. } = open_audio(
            &path,
            Open {
                start_us: 2_000_000,
                ..Open::default()
            },
        )
        .unwrap();
        if drain(&mut track, 0) != want[at..] {
            wrong.push(format!("{name}: start at 2 s"));
        }
        // Sought there and back.
        let Opened { mut track, .. } = open_audio(&path, Open::default()).unwrap();
        for frame in [u64::from(rate) * 2, 1001] {
            track.source.seek(frame).unwrap();
            if drain(&mut track, frame) != want[frame as usize * 2..] {
                wrong.push(format!("{name}: seek to {frame}"));
            }
        }
        // Past the end.
        track
            .source
            .seek(u64::from(rate) * 60)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        if !drain(&mut track, u64::from(rate) * 60).is_empty() {
            wrong.push(format!("{name}: past the end"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn speed_shortens_the_output_and_the_clock_maps_it_back() {
    let Some(dir) = fixtures() else { return };
    for speed in [50, 150, 200] {
        let open = Open {
            start_us: 1_000_000,
            speed,
            ..Open::default()
        };
        let Opened { mut track, native, .. } = open_audio(&dir.join("a 16.flac"), open).unwrap();
        assert!(!native);
        let frames = drain(&mut track, 0).len() as u64 / 2;
        let end = clock::media_us(1_000_000, frames, 44_100, speed);
        assert!((end - 3_000_000).abs() < 45_000, "{speed}%: ends at {end}");
    }
    let bad = Open {
        speed: 10,
        ..Open::default()
    };
    assert!(open_audio(&dir.join("a 16.flac"), bad).is_err());
}

#[test]
fn abort_ends_a_read_and_leaves_no_process() {
    let Some(dir) = fixtures() else { return };
    let Opened { mut track, native, .. } = open_audio(&dir.join("h – ünï.opus"), Open::default()).unwrap();
    assert!(!native);
    let abort = track.abort.clone().unwrap();
    abort();
    let mut out = Vec::new();
    let t = Instant::now();
    // What is already in the pipe may still be read; then it is an error, not an end of track.
    while track.source.read_block(&mut out).is_ok_and(|b| b.is_some()) {}
    assert!(track.source.seek(0).is_err());
    assert!(t.elapsed() < Duration::from_secs(2));
}

#[test]
fn plays_to_the_end_through_the_player() {
    let Some(dir) = fixtures() else { return };
    for name in ["a 16.flac", "h – ünï.opus"] {
        let sink = FakeSink::new();
        let player = Player::new(sink.clone(), PlayerConfig::default());
        let Opened { track, .. } = open_audio(&dir.join(name), Open::default()).unwrap();
        player.play(track).unwrap();
        assert!(
            sink.wait_until(Duration::from_secs(5), |s| s.heard_frames() > 0),
            "{name}"
        );
        let t = Instant::now();
        while !matches!(player.state(), PlayerState::Stopped) {
            assert!(t.elapsed() < Duration::from_secs(10), "{name}: {:?}", player.state());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(sink.heard_frames() >= 3 * 44_100, "{name}: {}", sink.heard_frames());
    }
}

#[test]
fn a_broken_file_is_an_error_that_names_both_readers() {
    let Some(dir) = fixtures() else { return };
    let junk = dir.join("junk.flac");
    std::fs::write(&junk, b"not audio at all").unwrap();
    let e = open_audio(&junk, Open::default()).err().unwrap();
    assert!(
        e.starts_with("not a file the native reader knows") && e.contains("; "),
        "{e}"
    );
    assert!(probe::probe(&dir.join("missing.mp3")).is_err());
}

/// Lossy sound must start where FFmpeg's does, or it is out of step with a picture and with the position shown.
#[test]
fn lossy_sound_is_aligned() {
    let Some(dir) = fixtures() else { return };
    let mut wrong = Vec::new();
    for (name, rate, _, lossless) in FIXTURES {
        if lossless || name.ends_with("wma") {
            continue;
        }
        let path = dir.join(name);
        let Opened { mut track, .. } = open_audio(&path, Open::default()).unwrap();
        let (got, want) = (drain(&mut track, 0), reference(&path));
        // The left channel around 1 s, against FFmpeg's shifted by each lag.
        let mid = rate as i64;
        let lag = (-4000i64..=4000)
            .min_by_key(|lag| {
                (mid..mid + 2000)
                    .map(|i| {
                        (i64::from(got[(i + lag) as usize * 2] >> 16) - i64::from(want[i as usize * 2] >> 16)).abs()
                    })
                    .sum::<i64>()
            })
            .unwrap();
        println!("{name}: {lag} frames late");
        if lag.abs() > i64::from(rate) / 200 {
            wrong.push(format!("{name}: {lag} frames late"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Run in a process of its own with no FFmpeg to be found (the environment cannot be changed safely in this one).
#[test]
fn without_ffmpeg_native_files_still_play() {
    let Some(dir) = fixtures() else { return };
    if std::env::var_os("ADAM_TEST_NO_FFMPEG").is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "without_ffmpeg_native_files_still_play", "--nocapture"])
            .envs([
                ("ADAM_FFMPEG", "/nonexistent/ffmpeg"),
                ("ADAM_FFPROBE", "/nonexistent/ffprobe"),
            ])
            .env("ADAM_TEST_NO_FFMPEG", dir)
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    for name in ["a 16.flac", "d.m4a", "g.m4a", "e.mp3"] {
        let Opened { mut track, native, .. } =
            open_audio(&dir.join(name), Open::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(native && !drain(&mut track, 0).is_empty(), "{name}");
    }
    let e = open_audio(&dir.join("h – ünï.opus"), Open::default()).err().unwrap();
    assert!(e.contains("ffprobe"), "{e}");
}

/// A file of your own: `ADAM_TEST_FILE=song.m4a cargo test -p bad-apple-localmedia own_file -- --nocapture`.
#[test]
fn own_file_is_exact() {
    let Some(path) = std::env::var_os("ADAM_TEST_FILE").map(PathBuf::from) else {
        return;
    };
    let Opened { mut track, native, .. } = open_audio(&path, Open::default()).unwrap();
    let format = track.source.format();
    let (got, want) = (drain(&mut track, 0), reference(&path));
    println!("native={native} {format:?}");
    assert_eq!(got.len(), want.len());
    assert!(got == want, "not sample-exact");
}

/// The player cuts samples to the depth the source states, so an understated one loses sound.
#[test]
fn the_stated_depth_is_the_files() {
    let Some(dir) = fixtures() else { return };
    for (name, bits) in [
        ("a 16.flac", 16),
        ("b24.flac", 24),
        ("c.wav", 24),
        ("d.m4a", 16),
        ("frag.m4a", 24),
        ("hi24.m4a", 24),
        ("i24.caf", 24),
    ] {
        let Opened { track, native, .. } = open_audio(&dir.join(name), Open::default()).unwrap();
        assert!(native, "{name}");
        assert_eq!(track.source.format().bits, bits, "{name}");
    }
}

/// AAC is read natively, without the encoder's delay and padding: exactly the source's length, and the same after a seek.
/// FFmpeg's own decode is not the measure: 8.0 keeps the end padding, 9.1 cuts it.
#[test]
fn aac_has_no_gap() {
    let Some(dir) = fixtures() else { return };
    let path = dir.join("g.m4a");
    let Opened { mut track, native, .. } = open_audio(&path, Open::default()).unwrap();
    assert!(native);
    let all = drain(&mut track, 0);
    let ffmpeg = reference(&path).len();
    assert_eq!(all.len(), 3 * 44_100 * 2);
    assert!(ffmpeg >= all.len() && ffmpeg - all.len() < 2 * 1024, "{ffmpeg}");
    assert_eq!(track.source.format().total_frames, Some(all.len() as u64 / 2));
    track.source.seek(44_100).unwrap();
    let rest = drain(&mut track, 44_100);
    assert_eq!(rest.len(), all.len() - 88_200);
    let off = rest[..8192]
        .iter()
        .zip(&all[88_200..])
        .map(|(a, b)| (i64::from(*a >> 16) - i64::from(*b >> 16)).abs())
        .max();
    assert!(off <= Some(64), "{off:?}");
}

#[test]
fn a_frame_of_a_video_is_saved_even_when_it_is_shorter_than_asked() {
    let dir = std::env::temp_dir().join(format!("adam-frame-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let video = dir.join("v.mp4");
    let Ok(made) = std::process::Command::new(std::env::var("ADAM_FFMPEG").unwrap_or_else(|_| "ffmpeg".into()))
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=s=640x360:d=1",
            "-c:v",
            "mpeg4",
        ])
        .arg(&video)
        .status()
    else {
        return; // no ffmpeg on this machine
    };
    assert!(made.success());
    for (name, at) in [("a.jpg", 500_000), ("b.jpg", 30_000_000)] {
        bad_apple_localmedia::save_frame(&video, at, &dir.join(name)).unwrap();
        assert!(dir.join(name).metadata().unwrap().len() > 0);
    }
    bad_apple_localmedia::save_blurred(&dir.join("a.jpg"), &dir.join("soft.jpg")).unwrap();
    assert!(dir.join("soft.jpg").metadata().unwrap().len() < dir.join("a.jpg").metadata().unwrap().len());
    std::fs::write(dir.join("junk.mp4"), b"x").unwrap();
    assert!(bad_apple_localmedia::save_frame(&dir.join("junk.mp4"), 0, &dir.join("c.jpg")).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

/// A jump lands where it says: what follows is what a straight read has there. Vorbis labelled it a block early.
#[test]
fn a_seek_lands_on_the_frame_it_names() {
    let Some(dir) = fixtures() else { return };
    let path = dir.join("f.ogg");
    let mut track = open_audio(&path, Open::default()).unwrap().track;
    let channels = usize::from(track.source.format().channels);
    let all = drain(&mut track, 0);
    for want in [0u64, 100, 5000, 48_000, 100_000] {
        track.source.seek(want).unwrap();
        let mut got = Vec::new();
        let (at, _) = track.source.read_block(&mut got).unwrap().unwrap();
        assert_eq!(at, want);
        let from = want as usize * channels;
        let worst = got
            .iter()
            .zip(&all[from..])
            .map(|(a, b)| (i64::from(*a) - i64::from(*b)).abs())
            .max()
            .unwrap();
        assert!(worst < 1 << 21, "seek to {want}: {worst}");
    }
}
