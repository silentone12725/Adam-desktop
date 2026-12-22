use std::io::Cursor;
use std::process::{Command, Stdio};

use super::*;

#[test]
fn an_audio_specific_config_gives_rate_and_channels() {
    // AAC-LC, 44.1 kHz, stereo
    assert_eq!(parse_asc(&[0x12, 0x10]).unwrap(), (44_100, 2));
    // AAC-LC, 48 kHz, stereo
    assert_eq!(parse_asc(&[0x11, 0x90]).unwrap(), (48_000, 2));
    // SBR (object type 5) is not decoded
    assert!(matches!(parse_asc(&[0x2b, 0x92]), Err(AacError::NotAac(_))));
    assert!(parse_asc(&[0x12]).is_err());
}

#[test]
fn the_decoder_config_is_found_in_an_esds() {
    // esds: version/flags, ES_Descr(3){ES_ID, flags=0, DecoderConfig(4){13 bytes, DecSpecific(5){0x12 0x10}}, SLConfig(6)}
    let mut cfg = vec![0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    cfg.extend([5, 2, 0x12, 0x10]);
    let mut es = vec![0, 1, 0];
    es.extend([4, cfg.len() as u8]);
    es.extend(&cfg);
    es.extend([6, 1, 2]);
    let mut moov = b"....esds".to_vec();
    moov.extend([0, 0, 0, 0, 3, es.len() as u8]);
    moov.extend(&es);
    assert_eq!(find_asc(&moov), Some(vec![0x12, 0x10]));
}

#[test]
fn samples_round_to_sixteen_bits() {
    assert_eq!(to_i32(0.0), 0);
    assert_eq!(to_i32(1.0), 32767 << 16);
    assert_eq!(to_i32(-1.0), -32768 << 16);
    assert_eq!(to_i32(0.5), 16384 << 16);
}

/// A real fragmented AAC file made by FFmpeg, when it is installed (the test is skipped without it).
fn ffmpeg_aac(secs: u32) -> Option<Vec<u8>> {
    let dir = tempfile::tempdir().ok()?;
    let path = dir.path().join("t.m4a");
    let ok = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:sample_rate=44100:duration={secs}"))
        .args([
            "-ac",
            "2",
            "-c:a",
            "aac",
            "-b:a",
            "128k",
            "-movflags",
            "frag_keyframe+empty_moov+default_base_moof",
            "-y",
        ])
        .arg(&path)
        .stderr(Stdio::null())
        .status()
        .ok()?
        .success();
    ok.then(|| std::fs::read(&path).ok()).flatten()
}

fn drain(s: &mut AacStream<Cursor<Vec<u8>>>) -> (u64, f64) {
    let (mut frames, mut peak) = (0u64, 0f64);
    let mut buf = Vec::new();
    let mut expect = None;
    while let Some((start, n)) = s.read_block(&mut buf).unwrap() {
        if let Some(e) = expect {
            assert_eq!(start, e, "blocks are contiguous");
        }
        expect = Some(start + n as u64);
        frames += n as u64;
    }
    for v in &buf {
        peak = peak.max(f64::from(*v >> 16).abs());
    }
    (frames, peak)
}

#[test]
fn a_real_aac_file_decodes_to_the_right_length_and_is_not_silent() {
    let Some(bytes) = ffmpeg_aac(3) else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let mut s = AacStream::open(Cursor::new(bytes)).expect("opens");
    assert_eq!((s.info().sample_rate, s.info().channels), (44_100, 2));
    let f = s.format();
    assert_eq!((f.rate, f.channels, f.bits), (44_100, 2, 16));
    let (frames, peak) = drain(&mut s);
    // 3 s of audio, within the encoder's padding
    assert!((130_000..=135_500).contains(&frames), "{frames} frames");
    assert!(peak > 2_000.0, "a 440 Hz sine at full level, peak {peak}");
}

#[test]
fn a_seek_lands_where_asked_and_the_rest_plays() {
    let Some(bytes) = ffmpeg_aac(4) else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let mut s = AacStream::open(Cursor::new(bytes)).expect("opens");
    let mut buf = Vec::new();
    let target = 2 * 44_100u64;
    s.seek(target).unwrap();
    let (start, _) = s.read_block(&mut buf).unwrap().expect("a block after the seek");
    assert_eq!(start, target, "the first block starts exactly at the target");
    let (rest, _) = drain(&mut s);
    assert!(rest > 40_000, "{rest} frames after the seek");
    // past the end: ended, not an error
    s.seek(100 * 44_100).unwrap();
    assert!(s.read_block(&mut buf).unwrap().is_none());
    // and back to the start
    s.seek(0).unwrap();
    let (start, _) = s.read_block(&mut buf).unwrap().unwrap();
    assert_eq!(start, 0);
}

#[test]
fn something_that_is_not_aac_is_refused_with_a_reason() {
    assert!(AacStream::open(Cursor::new(b"not an mp4 at all".to_vec())).is_err());
}
