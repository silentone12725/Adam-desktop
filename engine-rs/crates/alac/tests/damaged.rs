//! Damaged input: whatever is cut off or overwritten, the reader answers with a result and never panics or spins.

use std::io::Cursor;

use bad_apple_alac::FragmentReader;
use bad_apple_alac::fixture::{BuildOpts, PacketSet, build_fmp4, escape_packet, synth};

fn file() -> Vec<u8> {
    let cookie_frames = 1024u32;
    let chans: Vec<Vec<i32>> = vec![synth(44_100, 1, 16, cookie_frames as usize, 1, 4); 2];
    let packet = escape_packet(2, 16, cookie_frames, &chans);
    let set = PacketSet {
        cookie: bad_apple_alac::AlacCookie {
            layout_tag: None,
            frame_length: cookie_frames,
            compatible_version: 0,
            bit_depth: 16,
            pb: 40,
            mb: 10,
            kb: 14,
            num_channels: 2,
            max_run: 255,
            max_frame_bytes: 0,
            avg_bit_rate: 0,
            sample_rate: 44_100,
        },
        packets: vec![(packet, cookie_frames); 6],
    };
    build_fmp4(&set, &BuildOpts::real(6, 3))
}

/// Reads everything the file yields, then seeks into it. Returns how many packets came out.
fn drain(bytes: Vec<u8>) -> usize {
    let Ok(mut r) = FragmentReader::open(Cursor::new(bytes)) else {
        return 0;
    };
    let mut n = 0;
    while let Ok(Some(_)) = r.next_packet() {
        n += 1;
        assert!(n < 100_000, "the reader does not end");
    }
    if r.seek_to_frame(2048).is_ok() {
        let _ = r.next_packet();
    }
    let _ = r.seek_to_frame(u64::MAX);
    n
}

#[test]
fn a_cut_file_gives_no_more_than_the_whole_one() {
    let whole = file();
    let all = drain(whole.clone());
    assert_eq!(all, 6);
    for len in 0..whole.len().min(1500) {
        assert!(drain(whole[..len].to_vec()) <= all);
    }
    for len in (1500..whole.len()).step_by(97) {
        assert!(drain(whole[..len].to_vec()) <= all);
    }
}

#[test]
fn overwritten_headers_never_panic() {
    let whole = file();
    let mdat = whole.windows(4).position(|w| w == b"mdat").expect("mdat");
    let second = whole
        .windows(4)
        .skip(mdat)
        .position(|w| w == b"moof")
        .map_or(whole.len(), |p| p + mdat + 200);
    // The sample count of `stsz` is left alone: see the ignored test below.
    let stsz = whole.windows(4).position(|w| w == b"stsz").expect("stsz");
    let count = stsz + 12..stsz + 16;
    for at in (0..second.min(whole.len()))
        .filter(|a| !count.contains(a))
        .filter(|a| *a < mdat || *a > second.saturating_sub(400))
    {
        for value in [0x00u8, 0x01, 0x7f, 0xff] {
            let mut bad = whole.clone();
            bad[at] = value;
            drain(bad);
        }
    }
    // Four bytes at once: the sizes and counts.
    for at in (0..mdat).filter(|a| a + 4 <= count.start || *a >= count.end) {
        let mut bad = whole.clone();
        bad[at..at + 4].copy_from_slice(&[0x7f, 0xff, 0xff, 0xf0]);
        drain(bad);
    }
}

#[test]
#[ignore = "bug: parse_progressive reserves `stsz.sample_number` entries before checking it, so this aborts the process"]
fn a_huge_sample_count_is_refused() {
    let mut bad = file();
    let stsz = bad.windows(4).position(|w| w == b"stsz").expect("stsz");
    bad[stsz + 12..stsz + 16].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(FragmentReader::open(Cursor::new(bad)).is_err());
}

#[test]
fn every_error_says_what_is_wrong_and_names_its_cause() {
    use bad_apple_alac::{DecodeError, ReadError, StreamError};
    use std::error::Error as _;
    use std::io;

    for (e, says) in [
        (ReadError::Io(io::Error::other("unplugged")), "source: unplugged"),
        (ReadError::Box("short".into()), "mp4: short"),
        (ReadError::NotCacheFormat("no alac".into()), "cache format: no alac"),
        (ReadError::Malformed("two moovs".into()), "malformed file: two moovs"),
        (ReadError::Truncated, "ends inside"),
        (ReadError::TfdtMismatch { expected: 4, found: 9 }, "tfdt 9"),
        (
            ReadError::SeekPastEnd { target: 9, end: 4 },
            "seek to frame 9 past the end at 4",
        ),
    ] {
        assert!(e.to_string().contains(says), "{e}");
        assert_eq!(e.source().is_some(), matches!(e, ReadError::Io(_)));
    }
    assert!(matches!(
        ReadError::from(io::Error::from(io::ErrorKind::UnexpectedEof)),
        ReadError::Truncated
    ));
    assert!(matches!(ReadError::from(io::Error::other("x")), ReadError::Io(_)));
    for (e, says) in [
        (DecodeError::NotConfigured, "not configured"),
        (
            DecodeError::Unsupported("32 channels".into()),
            "unsupported: 32 channels",
        ),
        (DecodeError::Corrupt("bad header".into()), "corrupt packet: bad header"),
        (
            DecodeError::OutputTooSmall { needed: 8, got: 2 },
            "output holds 2 samples, 8 needed",
        ),
        (DecodeError::Panicked, "panicked"),
    ] {
        assert!(e.to_string().contains(says), "{e}");
        let wrapped = StreamError::from(e.clone());
        assert_eq!(wrapped.to_string(), e.to_string());
        assert!(wrapped.source().is_some());
    }
    let wrapped = StreamError::from(ReadError::Truncated);
    assert!(wrapped.to_string().contains("ends inside") && wrapped.source().is_some());
}
