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

#[test]
fn he_aac_and_odd_channel_layouts_are_refused_with_a_reason() {
    // object type 5 (SBR): the reason names it
    let Err(AacError::NotAac(m)) = parse_asc(&[0x2b, 0x92]) else {
        panic!("SBR must be refused")
    };
    assert!(m.contains("only AAC-LC"), "{m}");
    // channel configuration 0 (defined in-band) and 15
    assert!(matches!(parse_asc(&[0x11, 0x80]), Err(AacError::NotAac(_))));
    // sampling index 14 is outside the table
    assert!(matches!(parse_asc(&[0x17, 0x10]), Err(AacError::Malformed(_))));
    // 7 means eight channels
    assert_eq!(parse_asc(&[0x11, 0xb8]).unwrap(), (48_000, 8));
}

#[test]
fn descriptor_lengths_read_one_to_four_bytes_and_stop_at_a_gap() {
    assert_eq!(varlen(&[0x05]), Some((5, 1)));
    assert_eq!(varlen(&[0x81, 0x00]), Some((128, 2)));
    assert_eq!(varlen(&[0x80, 0x80, 0x80, 0x22]), Some((0x22, 4)));
    assert_eq!(varlen(&[0x80, 0x80, 0x80, 0x80, 0x01]), None, "five bytes is too long");
    assert_eq!(varlen(&[]), None);
}

fn all_pcm(s: &mut AacStream<Cursor<Vec<u8>>>) -> Vec<i32> {
    let mut v = Vec::new();
    while s.read_block(&mut v).unwrap().is_some() {}
    v
}

#[test]
fn any_object_type_config_is_read() {
    // LC, 44.1 kHz, stereo
    let a = parse_asc_any(&[0x12, 0x10]).unwrap();
    assert_eq!(
        (a.object, a.rate, a.channel_config, a.sbr, a.ps),
        (2, 44_100, 2, false, false)
    );
    assert_eq!(a.channels().unwrap(), 2);
    // HE-AAC v1, explicit: object 5, core 24 kHz (index 6), stereo, extension 48 kHz (index 3), inner object 2
    // 00101 0110 0010 0011 00010 -> 0x2b 0x11 0x88 (padded)
    let a = parse_asc_any(&[0x2b, 0x11, 0x88]).unwrap();
    assert_eq!((a.object, a.rate, a.channel_config), (2, 24_000, 2));
    assert!(a.sbr && !a.ps);
    assert_eq!(a.ext_rate, Some(48_000));
    // HE-AAC v2, explicit: object 29, core 24 kHz, mono (1), extension 48 kHz, inner object 2: parametric stereo
    // 11101 0110 0001 0011 00010 -> 0xeb 0x09 0x88
    let a = parse_asc_any(&[0xeb, 0x09, 0x88]).unwrap();
    assert_eq!((a.object, a.rate, a.channel_config), (2, 24_000, 1));
    assert!(a.sbr && a.ps);
    assert_eq!(a.channels().unwrap(), 2, "a mono core plays as stereo");
    // implicit SBR is an LC config at the core's rate
    let a = parse_asc_any(&[0x13, 0x10]).unwrap();
    assert_eq!((a.object, a.rate, a.sbr), (2, 24_000, false));
    // an escaped sampling rate (index 15) carries 24 bits
    let a = parse_asc_any(&[0x17, 0x80, 0x17, 0x70, 0x10]).unwrap();
    assert_eq!(a.rate, 0x002EE0);
    // too short and out-of-range indexes
    assert!(parse_asc_any(&[0x12]).is_err());
    assert!(matches!(parse_asc_any(&[0x17, 0x10]), Err(AacError::Malformed(_))));
}

#[test]
fn an_adts_header_carries_profile_rate_channels_and_length() {
    let h = adts_header(2, 4, 2, 100).unwrap();
    // sync, MPEG-4 without CRC, LC (profile 1), 44.1 kHz (4), stereo
    assert_eq!(h[0], 0xff);
    assert_eq!(h[1], 0xf1);
    assert_eq!(h[2], (1 << 6) | (4 << 2));
    assert_eq!(h[3] >> 6, 2);
    // 107 bytes with the header
    let len = (usize::from(h[3] & 3) << 11) | (usize::from(h[4]) << 3) | usize::from(h[5] >> 5);
    assert_eq!(len, 107);
    assert_eq!(h[5] & 0x1f, 0x1f);
    assert_eq!(h[6], 0xfc);
    // six channels set the high bit of the channel field
    assert_eq!(adts_header(2, 3, 6, 1).unwrap()[2] & 1, 1);
    // a long packet uses the top length bits
    let h = adts_header(2, 3, 2, 4000).unwrap();
    assert_eq!(
        (usize::from(h[3] & 3) << 11) | (usize::from(h[4]) << 3) | usize::from(h[5] >> 5),
        4007
    );
}

#[test]
fn a_seek_starts_a_little_before_the_packet_that_holds_the_target() {
    // packets of 1024 frames starting at 0
    let p: Vec<(u64, u32)> = (0..10).map(|i| (i * 1024, 1024)).collect();
    assert_eq!(seek_index(&p, 0), 0);
    assert_eq!(seek_index(&p, 1023), 0);
    assert_eq!(
        seek_index(&p, 5 * 1024 + 7),
        3,
        "packet 5 holds it; two earlier for the overlap"
    );
    assert_eq!(
        seek_index(&p, 1024),
        0,
        "packet 1 holds it; preroll is clamped at the start"
    );
}

#[test]
fn ffmpeg_decoding_matches_the_in_process_decoder_on_a_real_file() {
    let Some(file) = ffmpeg_aac(2) else { return };
    let mut a = AacStream::open(Cursor::new(file.clone())).unwrap();
    let mut b = AacStream::open_external(Cursor::new(file)).unwrap();
    assert_eq!(a.format().rate, b.format().rate);
    assert_eq!(a.format().channels, b.format().channels);
    let (pa, pb) = (all_pcm(&mut a), all_pcm(&mut b));
    // The same length within a packet's worth, and the same sine: compare the loudness of the middle second.
    let ch = usize::from(a.info().channels);
    assert!(
        (pa.len() as i64 - pb.len() as i64).abs() <= 2048 * ch as i64,
        "{} vs {} samples",
        pa.len(),
        pb.len()
    );
    let mid = |v: &[i32]| -> f64 {
        let s = v.len() / 2;
        let w = &v[s..s + 4410 * ch];
        (w.iter().map(|x| (f64::from(*x >> 16)).powi(2)).sum::<f64>() / w.len() as f64).sqrt()
    };
    let (ra, rb) = (mid(&pa), mid(&pb));
    assert!(ra > 1000.0, "not silent: {ra}");
    assert!((ra - rb).abs() / ra < 0.05, "levels {ra} vs {rb}");
}

#[test]
fn an_ffmpeg_decoded_seek_lands_where_asked() {
    let Some(file) = ffmpeg_aac(3) else { return };
    let mut s = AacStream::open_external(Cursor::new(file)).unwrap();
    let mut buf = Vec::new();
    s.read_block(&mut buf).unwrap().unwrap();
    s.seek(44_100).unwrap();
    buf.clear();
    let (start, n) = s.read_block(&mut buf).unwrap().unwrap();
    assert_eq!(start, 44_100, "the first block after a seek starts at the target");
    assert!(n > 0);
    // and the rest plays to the end
    let mut total = n as u64;
    while let Some((_, n)) = s.read_block(&mut buf).unwrap() {
        total += n as u64;
    }
    assert!(total > 80_000, "{total}");
}

#[test]
fn a_missing_ffmpeg_is_a_clear_error() {
    let Some(file) = ffmpeg_aac(1) else { return };
    let mut s = AacStream::open_external(Cursor::new(file)).unwrap();
    s.ffmpeg_bin = "/nonexistent/ffmpeg".into();
    let r = s.read_block(&mut Vec::new());
    let msg = r.expect_err("must fail").to_string();
    assert!(msg.contains("needs ffmpeg"), "{msg}");
}

/// Reads an ADTS header back: (profile, rate index, channel config, frame length).
fn read_adts(h: &[u8; 7]) -> (u8, u8, u8, usize) {
    assert_eq!((h[0], h[1] & 0xf0), (0xff, 0xf0), "syncword");
    let len = (usize::from(h[3] & 3) << 11) | (usize::from(h[4]) << 3) | usize::from(h[5] >> 5);
    (h[2] >> 6, (h[2] >> 2) & 0xf, ((h[2] & 1) << 2) | (h[3] >> 6), len)
}

#[test]
fn an_adts_header_reads_back_for_every_rate_index_channel_config_and_object() {
    for object in 1..=4u8 {
        for rate in 0..=12u8 {
            for ch in 1..=7u8 {
                let h = adts_header(object, rate, ch, 321).unwrap();
                assert_eq!(
                    read_adts(&h),
                    (object - 1, rate, ch, 328),
                    "object {object} rate {rate} ch {ch}"
                );
                assert_eq!((h[5] & 0x1f, h[6]), (0x1f, 0xfc), "buffer fullness and one raw block");
            }
        }
    }
}

#[test]
fn an_adts_frame_length_is_thirteen_bits_and_a_packet_past_it_is_refused() {
    // The largest frame is 8191 bytes: 7 of header and 8184 of packet.
    let h = adts_header(2, 4, 2, 8184).unwrap();
    assert_eq!(read_adts(&h).3, 8191);
    assert_eq!(adts_header(2, 4, 2, 0).map(|h| read_adts(&h).3), Some(7));
    // One byte more does not fit, and is not wrapped into a short length.
    assert!(adts_header(2, 4, 2, 8185).is_none());
    assert!(adts_header(2, 4, 2, 100_000).is_none());
}

/// A shell script standing in for ffmpeg.
#[cfg(unix)]
fn fake_ffmpeg(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join("fake-ffmpeg");
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// Runs `f` on another thread and fails the test rather than hang when it does not come back in time.
#[cfg(unix)]
fn within<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(std::time::Duration::from_secs(20))
        .unwrap_or_else(|_| panic!("hung: {what}"))
}

#[cfg(unix)]
fn pid_gone(pid: u32) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::path::Path::new(&format!("/proc/{pid}")).exists() {
        if std::time::Instant::now() > end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    true
}

#[cfg(unix)]
#[test]
fn ffmpeg_killed_in_the_middle_of_a_stream_is_an_error_not_a_hang() {
    let Some(file) = ffmpeg_aac(3) else { return };
    let dir = tempfile::tempdir().unwrap();
    // Takes some input, then dies the way a crash or the OOM killer would end it.
    let bin = fake_ffmpeg(dir.path(), "head -c 3000 > /dev/null\nkill -9 $$");
    let r = within("a read after ffmpeg was killed", move || {
        let mut s = AacStream::open_external(Cursor::new(file)).unwrap();
        s.ffmpeg_bin = bin.into();
        let mut buf = Vec::new();
        loop {
            match s.read_block(&mut buf) {
                Ok(Some(_)) => buf.clear(),
                other => return other.map(|o| o.map(|(_, n)| n)),
            }
        }
    });
    let msg = r.expect_err("a killed decoder is not a clean end").to_string();
    assert!(msg.contains("ffmpeg stopped"), "{msg}");
}

#[cfg(unix)]
#[test]
fn ffmpeg_that_exits_cleanly_after_the_whole_stream_is_a_normal_end() {
    let Some(file) = ffmpeg_aac(1) else { return };
    let mut s = AacStream::open_external(Cursor::new(file)).unwrap();
    let pcm = all_pcm(&mut s);
    assert!(pcm.len() > 44_100, "{}", pcm.len());
}

#[cfg(unix)]
#[test]
fn an_abort_unblocks_a_stream_stuck_feeding_ffmpeg_and_the_child_is_reaped() {
    // About 160 kB of packets against a decoder that never reads its input: the feeding blocks on the full pipe.
    let Some(file) = ffmpeg_aac(10) else { return };
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("pid");
    let bin = fake_ffmpeg(
        dir.path(),
        &format!("echo $$ > '{}'\nexec sleep 300", pidfile.display()),
    );
    let mut s = AacStream::open_external(Cursor::new(file)).unwrap();
    s.ffmpeg_bin = bin.into();
    let abort = s.abort_handle();
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let r = s.read_block(&mut Vec::new());
        let _ = tx.send(());
        (r, s)
    });
    // Wait until it is really blocked: the child is up and the read has not come back.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !pidfile.exists() {
        assert!(std::time::Instant::now() < end, "ffmpeg never started");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        rx.recv_timeout(std::time::Duration::from_millis(700)).is_err(),
        "the read is blocked on the decoder"
    );
    let pid: u32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
    abort();
    rx.recv_timeout(std::time::Duration::from_secs(10))
        .expect("the abort unblocks the read");
    let (r, s) = reader.join().unwrap();
    assert!(matches!(r, Ok(None)), "an aborted stream just ends: {r:?}");
    drop(s);
    assert!(pid_gone(pid), "the child is reaped, not left as a process or zombie");
}

#[cfg(unix)]
#[test]
fn dropping_the_stream_kills_and_reaps_ffmpeg() {
    let Some(file) = ffmpeg_aac(1) else { return };
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("pid");
    let bin = fake_ffmpeg(
        dir.path(),
        &format!("echo $$ > '{}'\nexec sleep 300", pidfile.display()),
    );
    let mut s = AacStream::open_external(Cursor::new(file)).unwrap();
    s.ffmpeg_bin = bin.into();
    s.abort_handle()(); // aborted before it ever started: the child is killed at once
    assert!(matches!(s.read_block(&mut Vec::new()), Ok(None)));
    let pid: u32 = std::fs::read_to_string(&pidfile)
        .map(|t| t.trim().parse().unwrap())
        .unwrap_or(0);
    drop(s);
    if pid != 0 {
        assert!(pid_gone(pid));
    }
}

#[test]
fn a_damaged_file_is_an_error_and_never_a_panic() {
    let Some(whole) = ffmpeg_aac(1) else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let read = |bytes: Vec<u8>| -> u64 {
        let Ok(mut s) = AacStream::open(Cursor::new(bytes)) else {
            return 0;
        };
        let (mut frames, mut block) = (0u64, Vec::new());
        for _ in 0..10_000 {
            match s.read_block(&mut block) {
                Ok(Some((_, n))) => frames += n as u64,
                _ => break,
            }
        }
        frames
    };
    let all = read(whole.clone());
    assert!(all > 40_000, "{all}");
    for len in (0..whole.len().min(1200)).chain((1200..whole.len()).step_by(211)) {
        assert!(read(whole[..len].to_vec()) <= all);
    }
    let first_data = whole.windows(4).position(|w| w == b"mdat").expect("mdat");
    for at in 0..first_data {
        for value in [0x00u8, 0x01, 0x7f, 0xff] {
            let mut bad = whole.clone();
            bad[at] = value;
            read(bad);
        }
        let mut bad = whole.clone();
        bad[at..at + 4].copy_from_slice(&[0x7f, 0xff, 0xff, 0xf0]);
        read(bad);
    }
}

#[test]
fn descriptors_nested_without_end_are_given_up_on_not_recursed_into() {
    // ES descriptors inside ES descriptors: each level is a tag, a four-byte length and three bytes of header.
    const LEVELS: usize = 200_000;
    let mut es = Vec::new();
    for i in 0..LEVELS {
        let n = 3 + (LEVELS - 1 - i) * 8;
        es.extend([
            3,
            0x80 | (n >> 21) as u8,
            0x80 | (n >> 14) as u8,
            0x80 | (n >> 7) as u8,
            (n & 0x7f) as u8,
        ]);
        es.extend([0, 1, 0]);
    }
    assert_eq!(descriptor_asc(&es), None);
}
