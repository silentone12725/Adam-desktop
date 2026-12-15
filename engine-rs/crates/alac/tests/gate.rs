//! The decode-equality gate (spec section 9; decision D1).
//!
//! Every committed source is an ALAC stream FFmpeg's encoder wrote. Its packets are re-boxed into the shapes below and
//! decoded by this crate; the PCM must equal FFmpeg's decode of the original, sample for sample, and its SHA-256 is pinned
//! here so the check does not need FFmpeg to run (the live comparison runs when `ffmpeg` is on `PATH`).
//!
//! # D1: Symphonia against FFmpeg's libavcodec (measured 2026-12-08, FFmpeg n9.1, libavcodec 63.24)
//!
//! Both candidates were fed the same 11 sources (mono, stereo, 3 to 8 channels; 16 and 24 bit; 44.1, 48 and 96 kHz) and
//! compared with `ffmpeg -f s32le`:
//!
//! * `symphonia-codec-alac` 0.6.1 behind this crate's wrapper: 11 of 11 identical, after the wrapper reorders the 7 and 8
//!   channel layouts (Symphonia's order differs from FFmpeg's there; see `CHANNEL_ORDER_NOTE`).
//! * libavcodec's own ALAC decoder driven packet by packet through `ffmpeg-sys-next` 9.1.1: 11 of 11 identical.
//! * Speed on the 24-bit 96 kHz stereo source, 300 passes: Symphonia (including the container reader) 254 times real
//!   time, libavcodec 220 times. Neither is a bottleneck.
//!
//! Both pass, so the spec's rule picks Symphonia: pure Rust, no `unsafe` in our code, no new C library. The libavcodec
//! wrapper needs `unsafe` (the new crates forbid it) and links `libavcodec.so`.

mod common;

use std::io::Cursor;

use adam_alac::fixture::*;
use adam_alac::*;
use common::*;

/// SHA-256 of FFmpeg's decode of each source, as interleaved little-endian `i32` (see `pcm_bytes`).
const PINS: &[(&str, &str)] = &[
    (
        "s16_44100_mono.m4a",
        "e45af70e90ba7c90a12f66b68467ed98e2116f91e4ad2abb5cad7e242e130a18",
    ),
    (
        "s16_44100_stereo.m4a",
        "ffa6c148d6fbcf43614e1ba8198c82a7b202a238dbae93a3dcb3b171d310318b",
    ),
    (
        "s16_48000_3p0.m4a",
        "ba09fd9b5888dc7ee12a902d5e64d605c37cc635f013246b45c8b6549577addd",
    ),
    (
        "s16_48000_4p0.m4a",
        "94f20c0f48167132599b0776e76347ce0fd658135df18b6c206978634de6b245",
    ),
    (
        "s16_48000_5p0.m4a",
        "8873c5142dbabf3e5cbdc02e18d18b828b2cc7799418618ffecb9ee08a87af6c",
    ),
    (
        "s16_48000_6p1.m4a",
        "dcc3698f4ef3ceb8b1b306e7387c272da77e8615d220434658de15b7e45169be",
    ),
    (
        "s16_48000_7p1.m4a",
        "e18ba4b596aeb3ea2e21ce8bc6f70417690001dd2636ecd2b9d763c4caa10842",
    ),
    (
        "s24_48000_5p1.m4a",
        "61387ba234ff4acd82cc2a690acb0193858d64c298319ed82806ac784dfd9f7c",
    ),
    (
        "s24_48000_mono.m4a",
        "ef2ea20242dd26f516ff3b143f45850611c6f68253ceb7590c6538dba6f9deb7",
    ),
    (
        "s24_48000_stereo.m4a",
        "72409b30340a01c0c2c564c3c28a73e621ee114a8291d6ad4df6188e5d00bb6a",
    ),
    (
        "s24_96000_stereo.m4a",
        "069f10b51754f295c6f44a8779f66cb768ad5c6026d1ab824d7cd056cf7ecddb",
    ),
];

/// The container layouts every source is decoded from. All must give the same PCM.
fn shapes(n: usize) -> Vec<(&'static str, BuildOpts)> {
    let mut v = vec![
        ("measured: one trun per moof, 3 packets", BuildOpts::real(n, 3)),
        ("measured: one moof for everything", BuildOpts::real(n, n)),
        ("measured: one packet per moof", BuildOpts::real(n, 1)),
    ];
    let mut o = BuildOpts::real(n, 4);
    o.durations_in_trun = true;
    v.push(("durations in the trun", o));
    let mut o = BuildOpts::real(n, 4);
    o.trex_duration = true;
    v.push(("duration from trex only", o));
    let mut o = BuildOpts::real(n, 2);
    o.tfhd_default_size = false;
    v.push(("no tfhd default size", o));
    // several truns per moof, uneven
    let mut o = BuildOpts::real(0, 1);
    let mut left = n;
    while left > 0 {
        let a = left.min(2);
        left -= a;
        let b = left.min(1);
        left -= b;
        o.moofs.push(if b > 0 { vec![a, b] } else { vec![a] });
    }
    v.push(("several truns per moof", o));
    v
}

#[test]
fn every_source_in_every_shape_matches_the_pinned_sha() {
    for (name, want) in PINS {
        let set = source(name);
        for (shape, opts) in shapes(set.packets.len()) {
            let got = sha_hex(&decode_all(build_fmp4(&set, &opts)));
            assert_eq!(&got, want, "{name}, {shape}");
        }
    }
}

#[test]
fn every_source_matches_ffmpeg_live() {
    if !have_ffmpeg() {
        return;
    }
    for (name, _) in PINS {
        let set = source(name);
        let theirs = ffmpeg_decode_s32(&testdata(name)).expect("ffmpeg decode of the source");
        // ... and ffmpeg reads the re-boxed fragmented file the same way (this also checks the fixture builder).
        let file = build_fmp4(&set, &BuildOpts::real(set.packets.len(), 3));
        let path = tmp(&format!("{name}.frag.mp4"));
        std::fs::write(&path, &file).unwrap();
        let theirs_frag = ffmpeg_decode_s32(&path).expect("ffmpeg decode of the fragmented file");
        let ours = decode_all(file);
        assert!(ours == theirs, "{name}: differs from ffmpeg's decode of the source");
        assert!(
            ours == theirs_frag,
            "{name}: differs from ffmpeg's decode of the rebuilt file"
        );
    }
}

#[test]
fn the_pins_are_what_ffmpeg_decodes() {
    if !have_ffmpeg() {
        return;
    }
    for (name, want) in PINS {
        let theirs = ffmpeg_decode_s32(&testdata(name)).unwrap();
        assert_eq!(&sha_hex(&theirs), want, "{name}");
    }
}

/// The 11x16+1x1 shape (161 packets in each `moof`) through the same reader, built from a committed source whose full
/// packets are cycled: ALAC packets are independent, so the expected PCM is those packets' PCM in the same order.
#[test]
fn eleven_by_sixteen_plus_one_shape() {
    let set = source("s16_44100_stereo.m4a");
    let full: Vec<_> = set
        .packets
        .iter()
        .filter(|p| p.1 == set.cookie.frame_length)
        .cloned()
        .collect();
    assert_eq!(full.len(), 5);
    let base = PacketSet {
        cookie: set.cookie,
        packets: full,
    };
    let per_packet = base.cookie.frame_length as usize * 2;
    let reference = decode_all(build_fmp4(&base, &BuildOpts::real(base.packets.len(), 5)));
    assert_eq!(reference.len(), 5 * per_packet);

    let opts = BuildOpts::eleven_by_sixteen_plus_one(2);
    assert_eq!(opts.packets_needed(), 322);
    let cycled = base.cycled(322);
    let file = build_fmp4(&cycled, &opts);
    let got = decode_all(file.clone());
    let expected: Vec<i32> = (0..322)
        .flat_map(|i| reference[(i % 5) * per_packet..(i % 5 + 1) * per_packet].to_vec())
        .collect();
    assert_eq!(got.len(), expected.len());
    assert!(
        got == expected,
        "11x16+1x1 shape decodes differently from the same packets in the measured shape"
    );
    assert_eq!(
        sha_hex(&got),
        "25caf487e8829f88de8cfd72917eda7a7dadadf79eea9c9938239e829faeb52d"
    );

    // The reader sees 2 fragments of 161 packets, with the timeline continuing across them (the TFDT rule: summing every
    // trun, not just the first, is what keeps the second tfdt consistent).
    let r = FragmentReader::open(Cursor::new(file)).unwrap();
    let mut r = r;
    let mut n = 0;
    let mut last_end = 0;
    while let Some(p) = r.next_packet().unwrap() {
        assert_eq!(p.start, last_end, "packet {n}");
        last_end = p.start + u64::from(p.frames);
        n += 1;
    }
    assert_eq!(n, 322);
    assert_eq!(r.index().len(), 2);
    assert_eq!(r.index()[0].packets, 161);
    assert_eq!(r.index()[1].start, 161 * 4096);

    if have_ffmpeg() {
        let path = tmp("11x16.mp4");
        std::fs::write(&path, build_fmp4(&cycled, &opts)).unwrap();
        assert!(
            ffmpeg_decode_s32(&path).unwrap() == expected,
            "ffmpeg decodes the 11x16+1x1 file differently"
        );
    }
}

/// Channel counts 1 to 8, both depths, several frame lengths, written as uncompressed ALAC so every sample is known: the
/// decoder's channel order must be the documented one, not merely FFmpeg's.
#[test]
fn channel_order_for_every_layout_from_known_samples() {
    for channels in 1..=8u8 {
        for (bits, frame_length) in [(16u8, 64u32), (24, 512), (24, 4096)] {
            let frames = u64::from(frame_length) * 2 + 17;
            let sample = |f: u64, c: u8| -> i32 {
                let v = (f as i32 % 1000) * 7 + i32::from(c) * 10_001 - 30_000;
                v.clamp(-(1 << (bits - 1)), (1 << (bits - 1)) - 1)
            };
            let set = PacketSet::escape(48000, channels, bits, frame_length, frames, sample);
            let file = build_fmp4(&set, &BuildOpts::real(set.packets.len(), 2));
            let got = decode_all(file.clone());
            let perm = alac_to_output_order(channels);
            let mut want = Vec::new();
            for f in 0..frames {
                for &src in perm {
                    want.push(sample(f, src as u8) << (32 - bits));
                }
            }
            assert!(
                got == want,
                "{channels} channels, {bits} bit, frame length {frame_length}"
            );
            if have_ffmpeg() && frame_length == 4096 {
                let path = tmp(&format!("esc{channels}_{bits}.mp4"));
                std::fs::write(&path, &file).unwrap();
                assert!(
                    ffmpeg_decode_s32(&path).unwrap() == want,
                    "ffmpeg disagrees: {channels} channels, {bits} bit"
                );
            }
        }
    }
}

/// A `chan` box with a known tag reaches the decoder (the 48-byte configuration); an unknown one is ignored.
#[test]
fn chan_box_is_accepted() {
    let set = PacketSet::escape(48000, 6, 24, 256, 600, |f, c| (f as i32 + i32::from(c) * 1000) % 5000);
    let mut o = BuildOpts::real(set.packets.len(), 2);
    o.chan_tag = Some(0x7c_0006);
    let with = decode_all(build_fmp4(&set, &o));
    o.chan_tag = Some(0xdead_beef);
    let unknown = decode_all(build_fmp4(&set, &o));
    o.chan_tag = None;
    let without = decode_all(build_fmp4(&set, &o));
    assert!(with == without && unknown == without);
    let r = FragmentReader::open(Cursor::new({
        let mut o = BuildOpts::real(set.packets.len(), 2);
        o.chan_tag = Some(0x7c_0006);
        build_fmp4(&set, &o)
    }))
    .unwrap();
    assert_eq!(r.info().cookie.layout_tag, Some(0x7c_0006));
    assert_eq!(r.info().cookie.extra_data().len(), 48);
}

/// The trim: leading and trailing frames of an `elst` are dropped, whatever the packet boundaries.
#[test]
fn edit_list_trims_both_ends() {
    let set = source("s24_48000_stereo.m4a");
    let reference = decode_all(build_fmp4(&set, &BuildOpts::real(set.packets.len(), 3)));
    let ch = 2;
    // movie timescale 1000: 250 ms = 12000 frames at 48 kHz
    for (media_time, seg_ms, want_frames) in [
        (2112i64, 250u64, 12000usize),
        (0, 100, 4800),
        (4096, 150, 7200),
        (5, 1, 48),
    ] {
        let mut o = BuildOpts::real(set.packets.len(), 3);
        o.movie_timescale = 1000;
        o.edit = Some((media_time, seg_ms));
        let file = build_fmp4(&set, &o);
        let mut s = PcmStream::open(Cursor::new(file.clone()), SymphoniaDecoder::new()).unwrap();
        assert_eq!(s.info().trim.start, media_time as u64);
        assert_eq!(s.total_frames(), Some(want_frames as u64));
        let got = decode_all(file);
        let a = media_time as usize * ch;
        assert_eq!(got.len(), want_frames * ch, "length for media_time {media_time}");
        assert!(got == reference[a..a + want_frames * ch], "window at {media_time}");
        // block positions start at 0 on the trimmed timeline and are contiguous
        let mut out = Vec::new();
        let mut next = 0;
        while let Some(b) = s.read_block(&mut out).unwrap() {
            assert_eq!(b.start_frame, next);
            next += b.frames as u64;
        }
        assert_eq!(next, want_frames as u64);
    }
    // a segment duration of 0 means "to the end"; an empty edit before the real one is ignored
    let mut o = BuildOpts::real(set.packets.len(), 3);
    o.movie_timescale = 1000;
    o.edit = Some((1105, 0));
    let got = decode_all(build_fmp4(&set, &o));
    assert!(got == reference[1105 * ch..]);
}

#[test]
fn trim_ranges() {
    let t = Trim {
        start: 10,
        end: Some(30),
    };
    assert!(t.keep(0, 8, 0).is_empty()); // wholly before the window
    assert_eq!(t.keep(8, 8, 0), 2..8);
    assert_eq!(t.keep(16, 8, 0), 0..8);
    assert_eq!(t.keep(24, 8, 0), 0..6); // cut by the end
    assert!(t.keep(32, 8, 0).is_empty());
    assert_eq!(t.keep(16, 8, 20), 4..8); // a seek target inside the packet
    assert!(t.keep(16, 8, 100).is_empty());
    assert!(t.is_past(30) && !t.is_past(29));
    assert_eq!(Trim::NONE.keep(5, 4, 0), 0..4);
    assert_eq!(Trim::NONE.frames(), None);
    assert_eq!(t.frames(), Some(20));
}

#[test]
fn reads_what_a_real_fragment_has_that_the_fixtures_vary() {
    // tfdt of the first fragment need not be 0
    let set = source("s16_44100_mono.m4a");
    let mut o = BuildOpts::real(set.packets.len(), 2);
    o.first_tfdt = 8192;
    let mut r = FragmentReader::open(Cursor::new(build_fmp4(&set, &o))).unwrap();
    assert_eq!(r.next_packet().unwrap().unwrap().start, 8192);
    // 64-bit-looking times: a first tfdt past u32
    o.first_tfdt = 1 << 40;
    let mut r = FragmentReader::open(Cursor::new(build_fmp4(&set, &o))).unwrap();
    assert_eq!(r.next_packet().unwrap().unwrap().start, 1 << 40);
}

/// A regular `.m4a` (sample tables in `moov`, no fragments) opened as it is: every committed source decodes to the pinned
/// PCM, with no re-boxing.
#[test]
fn progressive_files_decode_to_the_pinned_pcm() {
    for (name, want) in PINS {
        let pcm = decode_all(std::fs::read(testdata(name)).unwrap());
        assert_eq!(&sha_hex(&pcm), want, "{name}");
    }
}

/// Seeking in a progressive file lands on exactly the frame asked for: the blocks after a seek are the tail of a straight
/// decode, for a target inside a packet and one on a packet boundary, and a target past the end ends the stream.
#[test]
fn progressive_seek_is_frame_exact() {
    let file = std::fs::read(testdata("s16_44100_stereo.m4a")).unwrap();
    let all = decode_all(file.clone());
    let ch = 2usize;
    let total = (all.len() / ch) as u64;
    let frame_length = u64::from(
        PcmStream::open(Cursor::new(file.clone()), SymphoniaDecoder::new())
            .unwrap()
            .info()
            .frame_length,
    );
    for target in [0, 1, frame_length - 1, frame_length, frame_length + 7, total - 1] {
        let mut s = PcmStream::open(Cursor::new(file.clone()), SymphoniaDecoder::new()).unwrap();
        let mut skip = Vec::new();
        s.read_block(&mut skip).unwrap(); // a seek after reading, not only on a fresh stream
        s.seek(target).unwrap();
        let mut out = Vec::new();
        let first = s.read_block(&mut out).unwrap().expect("a block at the target");
        assert_eq!(first.start_frame, target, "target {target}");
        while s.read_block(&mut out).unwrap().is_some() {}
        assert_eq!(out, all[target as usize * ch..], "target {target}");
    }
    let mut s = PcmStream::open(Cursor::new(file), SymphoniaDecoder::new()).unwrap();
    s.seek(total + 10).unwrap();
    assert!(s.read_block(&mut Vec::new()).unwrap().is_none());
}

/// Some tools write `mdat` before `moov`, some `moov` first; both are the same file to the reader. The fixtures have the
/// first layout, so the second is made by moving `moov` to the front and adding its size to every chunk offset.
#[test]
fn progressive_files_read_with_moov_first_or_last() {
    let file = std::fs::read(testdata("s16_44100_stereo.m4a")).unwrap();
    let mut boxes = Vec::new();
    let mut at = 0;
    while at < file.len() {
        let size = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        boxes.push((file[at + 4..at + 8].to_vec(), file[at..at + size].to_vec()));
        at += size;
    }
    let order: Vec<&[u8]> = boxes.iter().map(|b| b.0.as_slice()).collect();
    let moov_pos = order.iter().position(|n| *n == b"moov").unwrap();
    let mdat_pos = order.iter().position(|n| *n == b"mdat").unwrap();
    assert!(mdat_pos < moov_pos, "the fixture is expected to have moov last");
    let mut moov = boxes[moov_pos].1.clone();
    // Patch every stco entry: the moov now precedes the mdat, so the data moves by the moov's size.
    let stco = moov.windows(4).position(|w| w == b"stco").expect("stco");
    let n = u32::from_be_bytes(moov[stco + 8..stco + 12].try_into().unwrap()) as usize;
    for i in 0..n {
        let p = stco + 12 + 4 * i;
        let v = u32::from_be_bytes(moov[p..p + 4].try_into().unwrap()) + moov.len() as u32;
        moov[p..p + 4].copy_from_slice(&v.to_be_bytes());
    }
    let mut moved = Vec::new();
    for (i, (_, bytes)) in boxes.iter().enumerate() {
        if i == moov_pos {
            continue;
        }
        if i == mdat_pos {
            moved.extend_from_slice(&moov);
        }
        moved.extend_from_slice(bytes);
    }
    assert_eq!(decode_all(moved), decode_all(file));
}

/// A damaged sample table is an error, never wrong audio.
#[test]
fn a_progressive_file_with_inconsistent_tables_is_refused() {
    let mut file = std::fs::read(testdata("s16_44100_stereo.m4a")).unwrap();
    let stsz = file.windows(4).position(|w| w == b"stsz").expect("stsz");
    // The sample count says one more than the table holds.
    let count_at = stsz + 12;
    let n = u32::from_be_bytes(file[count_at..count_at + 4].try_into().unwrap()) + 1;
    file[count_at..count_at + 4].copy_from_slice(&n.to_be_bytes());
    assert!(PcmStream::open(Cursor::new(file), SymphoniaDecoder::new()).is_err());
}

/// A uniform-size `stsz` is 20 bytes whatever its count says, so a few bytes of file can claim billions of samples.
/// The reader must refuse that, not allocate for it (it used to abort the whole process).
#[test]
fn a_progressive_file_claiming_billions_of_samples_is_refused_without_allocating() {
    let mut file = std::fs::read(testdata("s16_44100_stereo.m4a")).unwrap();
    let name = file.windows(4).position(|w| w == b"stsz").expect("stsz");
    let start = name - 4;
    let old = u32::from_be_bytes(file[start..name].try_into().unwrap()) as usize;
    // Replace the box by a 20-byte one: version/flags, one size for every sample, and a huge count.
    let mut tiny = Vec::new();
    tiny.extend_from_slice(&20u32.to_be_bytes());
    tiny.extend_from_slice(b"stsz");
    tiny.extend_from_slice(&0u32.to_be_bytes());
    tiny.extend_from_slice(&100u32.to_be_bytes());
    tiny.extend_from_slice(&0xFFFF_FFF0u32.to_be_bytes());
    let shrink = old - 20;
    file.splice(start..start + old, tiny);
    // Every box that contains it gets smaller by the same amount (the fixture has its moov last, so no offsets move).
    for parent in [&b"stbl"[..], b"minf", b"mdia", b"trak", b"moov"] {
        let at = file.windows(4).position(|w| w == parent).expect("parent box") - 4;
        let size = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        assert!(at < start && start < at + size, "{parent:?} must contain the stsz");
        file[at..at + 4].copy_from_slice(&((size - shrink) as u32).to_be_bytes());
    }
    assert!(PcmStream::open(Cursor::new(file), SymphoniaDecoder::new()).is_err());
}
