//! Regenerates the committed ALAC sources under `testdata/` with FFmpeg's encoder and prints their packet counts and the
//! SHA-256-ready PCM dump paths. Run: `cargo run -p bad-apple-alac --features fixtures --example gen_fixtures -- <dir>`.
//!
//! With a second argument (`<testdata dir> <corpus dir>`) it only writes the fuzz seeds.
//!
//! Only the encoder's output is committed; the container shapes are built from it at test time.

use std::path::PathBuf;

use bad_apple_alac::fixture::{BuildOpts, PacketSet, build_fmp4, ffmpeg_encode_m4a, synth};

struct Spec {
    name: &'static str,
    rate: u32,
    channels: u8,
    bits: u8,
    frames: usize,
    noise_bits: u32,
}

const SPECS: &[Spec] = &[
    Spec {
        name: "s16_44100_stereo",
        rate: 44100,
        channels: 2,
        bits: 16,
        frames: 4096 * 5 + 1500,
        noise_bits: 4,
    },
    Spec {
        name: "s24_96000_stereo",
        rate: 96000,
        channels: 2,
        bits: 24,
        frames: 4096 * 4 + 777,
        noise_bits: 8,
    },
    Spec {
        name: "s24_48000_stereo",
        rate: 48000,
        channels: 2,
        bits: 24,
        frames: 4096 * 3 + 2048,
        noise_bits: 8,
    },
    Spec {
        name: "s16_44100_mono",
        rate: 44100,
        channels: 1,
        bits: 16,
        frames: 4096 * 5 + 100,
        noise_bits: 4,
    },
    Spec {
        name: "s24_48000_mono",
        rate: 48000,
        channels: 1,
        bits: 24,
        frames: 4096 * 5 + 3000,
        noise_bits: 8,
    },
    Spec {
        name: "s24_48000_5p1",
        rate: 48000,
        channels: 6,
        bits: 24,
        frames: 4096 + 1408,
        noise_bits: 6,
    },
    Spec {
        name: "s16_48000_7p1",
        rate: 48000,
        channels: 8,
        bits: 16,
        frames: 4096 + 900,
        noise_bits: 2,
    },
    Spec {
        name: "s16_48000_3p0",
        rate: 48000,
        channels: 3,
        bits: 16,
        frames: 4096 + 300,
        noise_bits: 2,
    },
    Spec {
        name: "s16_48000_4p0",
        rate: 48000,
        channels: 4,
        bits: 16,
        frames: 4096 + 300,
        noise_bits: 2,
    },
    Spec {
        name: "s16_48000_5p0",
        rate: 48000,
        channels: 5,
        bits: 16,
        frames: 4096 + 300,
        noise_bits: 2,
    },
    Spec {
        name: "s16_48000_6p1",
        rate: 48000,
        channels: 7,
        bits: 16,
        frames: 4096 + 300,
        noise_bits: 2,
    },
];

/// Fuzz seeds: small fragmented files for `alac_packets`, cookie + length-prefixed escape packets for `alac_decoder`.
fn write_seeds(testdata: &std::path::Path, out: &std::path::Path) {
    std::fs::create_dir_all(out.join("alac_packets")).expect("dir");
    std::fs::create_dir_all(out.join("alac_decoder")).expect("dir");
    for name in ["s16_44100_mono", "s16_48000_3p0"] {
        let set = PacketSet::from_progressive_m4a(&std::fs::read(testdata.join(format!("{name}.m4a"))).expect("src"))
            .expect("parse");
        let file = build_fmp4(&set, &BuildOpts::real(set.packets.len(), 3));
        std::fs::write(out.join("alac_packets").join(name), file).expect("seed");
    }
    let set = PacketSet::escape(48000, 2, 16, 16, 64, |f, c| {
        (f as i32 * 37 + i32::from(c) * 1000) % 20000
    });
    let mut seed = set.cookie.to_bytes().to_vec();
    for (p, _) in &set.packets {
        seed.push(p.len() as u8);
        seed.extend(p);
    }
    std::fs::write(out.join("alac_decoder").join("escape_stereo"), seed).expect("seed");
}

fn main() {
    if let Some(seeds) = std::env::args().nth(2) {
        let dir = PathBuf::from(std::env::args().nth(1).expect("testdata directory"));
        write_seeds(&dir, &PathBuf::from(seeds));
        return;
    }
    let dir = PathBuf::from(std::env::args().nth(1).expect("output directory"));
    std::fs::create_dir_all(&dir).expect("create dir");
    for s in SPECS {
        let pcm = synth(
            s.rate,
            s.channels,
            s.bits,
            s.frames,
            7 + u64::from(s.channels),
            s.noise_bits,
        );
        let out = dir.join(format!("{}.m4a", s.name));
        ffmpeg_encode_m4a(&pcm, s.rate, s.channels, s.bits, &out).expect("encode");
        let bytes = std::fs::read(&out).expect("read back");
        let set = PacketSet::from_progressive_m4a(&bytes).expect("parse back");
        println!(
            "{}: {} bytes, {} packets, {} frames",
            s.name,
            bytes.len(),
            set.packets.len(),
            set.total_frames()
        );
    }
}
