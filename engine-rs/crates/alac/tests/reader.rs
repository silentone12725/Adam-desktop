//! Reader, stream, seek and error behaviour (spec sections 2.2, 2.3, 4).

mod common;

use std::io::{Cursor, Read, Seek};

use bad_apple_alac::fixture::*;
use bad_apple_alac::*;
use common::*;

/// 24-bit stereo, where channel 0 of frame `f` is `f` and channel 1 is `!f`, so any output frame says where it came from.
fn marker_set(total_frames: u64, frame_length: u32) -> PacketSet {
    PacketSet::escape(48000, 2, 24, frame_length, total_frames, |f, c| {
        if c == 0 { f as i32 } else { !(f as i32) }
    })
}

fn marker_of(out: &[i32], i: usize) -> u64 {
    assert_eq!(out[i * 2 + 1], (!(out[i * 2] >> 8)) << 8, "marker pair at {i}");
    (out[i * 2] >> 8) as u64
}

fn open(file: Vec<u8>) -> PcmStream<Cursor<Vec<u8>>, SymphoniaDecoder> {
    PcmStream::open(Cursor::new(file), SymphoniaDecoder::new()).expect("open")
}

#[test]
fn the_stream_is_exactly_the_marker_sequence() {
    let set = marker_set(10_000, 1024);
    let mut s = open(build_fmp4(&set, &BuildOpts::real(set.packets.len(), 3)));
    let mut out = Vec::new();
    let mut next = 0u64;
    while let Some(b) = s.read_block(&mut out).unwrap() {
        assert_eq!(b.start_frame, next);
        assert_eq!(out.len(), (next as usize + b.frames) * 2);
        next += b.frames as u64;
    }
    assert_eq!(next, 10_000);
    for i in (0..10_000).step_by(37) {
        assert_eq!(marker_of(&out, i), i as u64);
    }
}

/// Random seeks land on the exact frame, in any shape, and the stream continues without a gap or a repeat.
#[test]
fn seeks_land_on_the_requested_frame() {
    let total = 40_000u64;
    let set = marker_set(total, 4096);
    for opts in [
        BuildOpts::real(set.packets.len(), 3),
        BuildOpts::real(set.packets.len(), 1),
        BuildOpts::real(set.packets.len(), set.packets.len()),
    ] {
        let mut s = open(build_fmp4(&set, &opts));
        let mut rng = 0x1234_5678_9abc_def0u64;
        let mut targets = vec![0, 1, 4095, 4096, 4097, total - 1, total - 2, 8191, 8192, 12288, 12289];
        for _ in 0..60 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            targets.push((rng >> 33) % total);
        }
        for t in targets {
            s.seek(t).unwrap();
            let mut out = Vec::new();
            let b = s
                .read_block(&mut out)
                .unwrap()
                .expect("a block after a seek inside the stream");
            assert_eq!(b.start_frame, t, "first block after seek({t})");
            assert_eq!(marker_of(&out, 0), t);
            assert_eq!(marker_of(&out, b.frames - 1), t + b.frames as u64 - 1);
            // the rest of the stream is contiguous
            let mut next = t + b.frames as u64;
            while let Some(b) = s.read_block(&mut out).unwrap() {
                assert_eq!(b.start_frame, next);
                next += b.frames as u64;
            }
            assert_eq!(next, total);
            assert_eq!(marker_of(&out, out.len() / 2 - 1), total - 1);
        }
    }
}

#[test]
fn seeking_past_the_end_ends_the_stream_and_a_later_seek_recovers() {
    let set = marker_set(9000, 4096);
    let mut s = open(build_fmp4(&set, &BuildOpts::real(set.packets.len(), 2)));
    for t in [9000u64, 9001, 1 << 40] {
        s.seek(t).unwrap();
        let mut out = Vec::new();
        assert!(s.read_block(&mut out).unwrap().is_none(), "seek({t})");
    }
    s.seek(8999).unwrap();
    let mut out = Vec::new();
    let b = s.read_block(&mut out).unwrap().unwrap();
    assert_eq!((b.start_frame, b.frames), (8999, 1));
}

#[test]
fn seeking_with_a_trim_counts_from_the_trimmed_start() {
    let set = marker_set(30_000, 4096);
    let mut o = BuildOpts::real(set.packets.len(), 2);
    o.movie_timescale = 1000;
    o.edit = Some((2112, 400)); // 19200 frames
    let mut s = open(build_fmp4(&set, &o));
    assert_eq!(s.total_frames(), Some(19_200));
    for t in [0u64, 1, 5000, 19_199] {
        s.seek(t).unwrap();
        let mut out = Vec::new();
        let b = s.read_block(&mut out).unwrap().unwrap();
        assert_eq!(b.start_frame, t);
        assert_eq!(marker_of(&out, 0), t + 2112);
    }
    s.seek(19_200).unwrap();
    assert!(s.read_block(&mut Vec::new()).unwrap().is_none());
}

#[test]
fn reader_index_grows_as_the_file_is_read_and_seeks_scan_ahead() {
    let set = marker_set(30_000, 1000);
    let mut r = FragmentReader::open(Cursor::new(build_fmp4(&set, &BuildOpts::real(set.packets.len(), 5)))).unwrap();
    assert!(r.index().is_empty());
    r.next_packet().unwrap().unwrap();
    assert_eq!(r.index().len(), 1);
    // a seek far ahead scans the fragments in between, without decoding them
    let start = r.seek_to_frame(26_500).unwrap();
    assert_eq!(start, 26_000);
    assert_eq!(r.index().len(), 6);
    let p = r.next_packet().unwrap().unwrap();
    assert_eq!(p.start, 26_000);
    assert!(matches!(
        r.seek_to_frame(30_000),
        Err(ReadError::SeekPastEnd {
            target: 30_000,
            end: 30_000
        })
    ));
    // and back
    assert_eq!(r.seek_to_frame(3).unwrap(), 0);
}

#[test]
fn an_encrypted_entry_is_not_the_cache_format() {
    let set = marker_set(2000, 1000);
    let mut o = BuildOpts::real(set.packets.len(), 2);
    o.encrypted = true;
    match FragmentReader::open(Cursor::new(build_fmp4(&set, &o))) {
        Err(ReadError::NotCacheFormat(m)) => assert!(m.contains("enca"), "{m}"),
        Err(e) => panic!("wrong error: {e}"),
        Ok(_) => panic!("opened an enca file"),
    }
}

#[test]
fn a_tfdt_that_does_not_continue_is_an_error_not_something_to_trust() {
    let set = marker_set(8000, 1000);
    let mut o = BuildOpts::real(set.packets.len(), 2);
    o.tfdt_skew = 7;
    let mut r = FragmentReader::open(Cursor::new(build_fmp4(&set, &o))).unwrap();
    r.next_packet().unwrap().unwrap();
    r.next_packet().unwrap().unwrap();
    match r.next_packet() {
        Err(ReadError::TfdtMismatch {
            expected: 2000,
            found: 2007,
        }) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_sample_with_no_duration_anywhere_is_malformed() {
    let set = marker_set(2000, 1000);
    let mut o = BuildOpts::real(set.packets.len(), 2);
    o.trex_duration = true;
    let mut file = build_fmp4(&set, &o);
    // zero the trex default duration: bytes 'trex' + version/flags + track + desc index, then the duration
    let at = file.windows(4).position(|w| w == b"trex").unwrap() + 4 + 4 + 4 + 4;
    file[at..at + 4].copy_from_slice(&[0; 4]);
    let mut r = FragmentReader::open(Cursor::new(file)).unwrap();
    assert!(matches!(r.next_packet(), Err(ReadError::Malformed(m)) if m.contains("duration")));
}

#[test]
fn truncated_files_fail_cleanly_at_every_cut() {
    let set = marker_set(5000, 1000);
    let file = build_fmp4(&set, &BuildOpts::real(set.packets.len(), 2));
    let mut clean_ends = 0;
    for cut in 0..file.len() {
        let r = FragmentReader::open(Cursor::new(file[..cut].to_vec()));
        let Ok(mut r) = r else { continue };
        loop {
            match r.next_packet() {
                Ok(Some(_)) => {}
                Ok(None) => {
                    clean_ends += 1;
                    break;
                }
                Err(_) => break,
            }
        }
    }
    // cuts that land exactly between fragments are an ordinary end of data
    assert!(clean_ends >= 1);
}

#[test]
fn garbage_after_the_header_never_panics() {
    let set = marker_set(3000, 1000);
    let file = build_fmp4(&set, &BuildOpts::real(set.packets.len(), 2));
    let mut rng = 99u64;
    for _ in 0..300 {
        let mut f = file.clone();
        for _ in 0..4 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let i = (rng >> 33) as usize % f.len();
            f[i] ^= 1 << ((rng >> 20) & 7);
        }
        if let Ok(mut s) = PcmStream::open(Cursor::new(f), SymphoniaDecoder::new()) {
            let mut out = Vec::new();
            for _ in 0..10 {
                match s.read_block(&mut out) {
                    Ok(Some(_)) => {}
                    _ => break,
                }
            }
        }
    }
}

#[test]
fn decoder_errors() {
    let set = marker_set(1000, 1000);
    let mut d = SymphoniaDecoder::new();
    let mut out = vec![0i32; 2000];
    assert_eq!(d.decode(&set.packets[0].0, &mut out), Err(DecodeError::NotConfigured));
    d.configure(&set.cookie).unwrap();
    assert!(matches!(
        d.decode(&set.packets[0].0, &mut out[..10]),
        Err(DecodeError::OutputTooSmall { needed: 2000, got: 10 })
    ));
    assert_eq!(d.decode(&set.packets[0].0, &mut out), Ok(1000));
    // garbage and an empty packet are errors, and the decoder still works afterwards
    assert!(d.decode(&[0xff; 40], &mut out).is_err());
    assert!(d.decode(&[], &mut out).is_err());
    assert_eq!(d.decode(&set.packets[0].0, &mut out), Ok(1000));
    // a cookie the codec cannot take
    let mut c = set.cookie;
    c.frame_length = 4096 * 17;
    assert!(SymphoniaDecoder::new().configure(&c).is_err());
}

#[test]
fn cookie_validation() {
    let ok = marker_set(10, 10).cookie;
    assert_eq!(AlacCookie::parse(&ok.to_bytes()).unwrap(), ok);
    let mut b = ok.to_bytes();
    b[5] = 12; // 12-bit
    assert!(matches!(AlacCookie::parse(&b), Err(ReadError::Malformed(_))));
    let mut b = ok.to_bytes();
    b[9] = 9;
    assert!(AlacCookie::parse(&b).is_err());
    let mut b = ok.to_bytes();
    b[4] = 1;
    assert!(matches!(AlacCookie::parse(&b), Err(ReadError::NotCacheFormat(_))));
    assert!(AlacCookie::parse(&b[..23]).is_err());
}

/// The source may be a download in progress: bytes arrive while the reader runs, reads that outrun them wait.
#[test]
fn reads_a_file_that_is_still_arriving() {
    let set = source("s24_48000_stereo.m4a");
    let file = build_fmp4(&set, &BuildOpts::real(set.packets.len(), 1));
    let want = decode_all(file.clone());
    let src = Growing::new();
    let feeder = src.clone();
    let bytes = file.clone();
    let t = std::thread::spawn(move || {
        for chunk in bytes.chunks(1500) {
            feeder.push(chunk);
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        feeder.finish();
    });
    let mut s = PcmStream::open(src, SymphoniaDecoder::new()).unwrap();
    let mut out = Vec::new();
    while s.read_block(&mut out).unwrap().is_some() {}
    t.join().unwrap();
    assert!(out == want);
}

/// A source that stalls and is then aborted unblocks the reader with an error; it neither hangs nor returns a clean end.
#[test]
fn a_stalled_source_is_unblocked_by_abort() {
    let set = source("s16_44100_stereo.m4a");
    let file = build_fmp4(&set, &BuildOpts::real(set.packets.len(), 2));
    let src = Growing::new();
    // the init segment and half of the first fragment arrive, then nothing
    let moof_at = file.windows(4).position(|w| w == b"moof").unwrap() - 4;
    src.push(&file[..moof_at + 40]);
    let aborter = src.clone();
    let h = std::thread::spawn(move || {
        let mut s = PcmStream::open(src, SymphoniaDecoder::new()).unwrap();
        let mut out = Vec::new();
        s.read_block(&mut out)
    });
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(!h.is_finished(), "the reader should be blocked on the missing bytes");
    aborter.abort();
    match h.join().unwrap() {
        Err(StreamError::Read(ReadError::Io(e))) => assert_eq!(e.to_string(), "aborted"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn read_error_of_the_source_is_reported_not_swallowed() {
    struct Failing(Cursor<Vec<u8>>, u64);
    impl Read for Failing {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0.position() >= self.1 {
                return Err(std::io::Error::other("disk gone"));
            }
            self.0.read(buf)
        }
    }
    impl Seek for Failing {
        fn seek(&mut self, p: std::io::SeekFrom) -> std::io::Result<u64> {
            self.0.seek(p)
        }
    }
    let set = marker_set(6000, 1000);
    let file = build_fmp4(&set, &BuildOpts::real(set.packets.len(), 2));
    let moof_at = file.windows(4).position(|w| w == b"moof").unwrap() as u64 - 4;
    let mut s = PcmStream::open(Failing(Cursor::new(file), moof_at + 4), SymphoniaDecoder::new()).unwrap();
    let r = s.read_block(&mut Vec::new());
    assert!(matches!(r, Err(StreamError::Read(ReadError::Io(_)))), "{r:?}");
}

/// Seeks in the 11x16+1x1 shape: 322 packets of 64 frames, 161 to a `moof`, found by the same index and packet search.
#[test]
fn seeks_in_the_eleven_by_sixteen_shape() {
    let total = 322 * 64;
    let set = marker_set(total, 64);
    assert_eq!(set.packets.len(), 322);
    let mut s = open(build_fmp4(&set, &BuildOpts::eleven_by_sixteen_plus_one(2)));
    assert_eq!(s.reader().index().len(), 0);
    for t in [0, 63, 64, 161 * 64 - 1, 161 * 64, 161 * 64 + 1, total - 1, 5000, 10_000] {
        s.seek(t).unwrap();
        let mut out = Vec::new();
        let b = s.read_block(&mut out).unwrap().unwrap();
        assert_eq!(b.start_frame, t);
        assert_eq!(marker_of(&out, 0), t);
    }
    assert_eq!(s.reader().index().len(), 2);
}
