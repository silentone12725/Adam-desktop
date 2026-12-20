//! Fixture builders for the decode-equality gate (spec section 9).
//!
//! Nothing here uses `bad-apple-mp4`'s encoder: the container is written byte by byte, so the reader under test is not checked
//! against the code that produced its input. The audio comes from two places that do not share code with the decoder:
//! FFmpeg's ALAC encoder (progressive `.m4a` sources committed under `testdata/`, parsed back into packets by
//! [`PacketSet::from_progressive_m4a`]) and [`escape_packet`], which writes uncompressed ("escape") ALAC frames so that
//! every decoded sample is known exactly, for any channel count and frame length.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::cookie::AlacCookie;

// ── byte writing ────────────────────────────────────────────────────────────────────────────

pub fn boxed(name: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + payload.len());
    v.extend(((8 + payload.len()) as u32).to_be_bytes());
    v.extend(name);
    v.extend(payload);
    v
}

pub fn full_box(name: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(4 + payload.len());
    p.push(version);
    p.extend(&flags.to_be_bytes()[1..]);
    p.extend(payload);
    boxed(name, &p)
}

fn be32(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

// ── packets ─────────────────────────────────────────────────────────────────────────────────

/// ALAC packets with the cookie they decode under: what a container carries.
#[derive(Debug, Clone)]
pub struct PacketSet {
    pub cookie: AlacCookie,
    /// `(bytes, frames)` per packet. `frames` is the decoded length.
    pub packets: Vec<(Vec<u8>, u32)>,
}

impl PacketSet {
    pub fn channels(&self) -> u8 {
        self.cookie.num_channels
    }

    pub fn total_frames(&self) -> u64 {
        self.packets.iter().map(|p| u64::from(p.1)).sum()
    }

    /// The first `n` packets, repeated as often as it takes. ALAC packets are independent, so this is a valid stream; it
    /// is how the 161-packet fragments of the 11x16+1x1 shape are made from a small committed source.
    pub fn cycled(&self, n: usize) -> PacketSet {
        let packets = (0..n).map(|i| self.packets[i % self.packets.len()].clone()).collect();
        PacketSet {
            cookie: self.cookie,
            packets,
        }
    }

    /// Parses a progressive `.m4a` as FFmpeg writes it: one audio track, `mdat` holding the samples back to back in
    /// `stsz` order, durations from `stts`.
    pub fn from_progressive_m4a(file: &[u8]) -> Result<PacketSet, String> {
        let moov = find_box(file, b"moov").ok_or("no moov")?;
        let trak = find_box(moov, b"trak").ok_or("no trak")?;
        let mdia = find_box(trak, b"mdia").ok_or("no mdia")?;
        let minf = find_box(mdia, b"minf").ok_or("no minf")?;
        let stbl = find_box(minf, b"stbl").ok_or("no stbl")?;
        let stsd = find_box(stbl, b"stsd").ok_or("no stsd")?;
        let stsz = find_box(stbl, b"stsz").ok_or("no stsz")?;
        let stts = find_box(stbl, b"stts").ok_or("no stts")?;
        let mdat = find_box(file, b"mdat").ok_or("no mdat")?;
        // stsd: version/flags, entry count, then the entry box.
        let entry = stsd.get(8..).ok_or("short stsd")?;
        let entry_payload =
            entry.get(8..u32::from_be_bytes(entry[..4].try_into().map_err(|_| "short entry")?) as usize);
        let entry_payload = entry_payload.ok_or("bad entry size")?;
        let children = entry_payload.get(28..).ok_or("short alac entry")?;
        let cookie_box = find_box(children, b"alac").ok_or("no alac cookie box")?;
        let mut cookie =
            AlacCookie::parse(cookie_box.get(4..).ok_or("short cookie box")?).map_err(|e| e.to_string())?;
        if let Some(chan) = find_box(children, b"chan") {
            let tag = u32::from_be_bytes(
                chan.get(4..8)
                    .ok_or("short chan")?
                    .try_into()
                    .map_err(|_| "short chan")?,
            );
            cookie = cookie.with_layout_tag(tag);
        }
        // stsz: version/flags, sample_size, count, entries.
        let count = u32::from_be_bytes(stsz[8..12].try_into().map_err(|_| "short stsz")?) as usize;
        let sizes: Vec<usize> = (0..count)
            .map(|i| u32::from_be_bytes(stsz[12 + 4 * i..16 + 4 * i].try_into().unwrap_or([0; 4])) as usize)
            .collect();
        // stts: version/flags, entry count, (count, delta) pairs.
        let n = u32::from_be_bytes(stts[4..8].try_into().map_err(|_| "short stts")?) as usize;
        let mut durations = Vec::new();
        for i in 0..n {
            let at = 8 + 8 * i;
            let c = u32::from_be_bytes(stts[at..at + 4].try_into().map_err(|_| "short stts")?);
            let d = u32::from_be_bytes(stts[at + 4..at + 8].try_into().map_err(|_| "short stts")?);
            durations.extend(std::iter::repeat_n(d, c as usize));
        }
        if durations.len() != sizes.len() {
            return Err(format!("{} durations for {} samples", durations.len(), sizes.len()));
        }
        let mut at = 0;
        let mut packets = Vec::new();
        for (s, d) in sizes.iter().zip(durations) {
            packets.push((mdat.get(at..at + s).ok_or("mdat shorter than stsz")?.to_vec(), d));
            at += s;
        }
        Ok(PacketSet { cookie, packets })
    }

    /// Uncompressed ALAC packets whose samples are `sample(frame, channel)` in ALAC channel order (the order the elements
    /// carry them), `frame_length` frames per packet, the last one short when `total_frames` does not divide.
    pub fn escape(
        rate: u32,
        channels: u8,
        bit_depth: u8,
        frame_length: u32,
        total_frames: u64,
        sample: impl Fn(u64, u8) -> i32,
    ) -> PacketSet {
        let cookie = AlacCookie {
            frame_length,
            compatible_version: 0,
            bit_depth,
            pb: 40,
            mb: 10,
            kb: 14,
            num_channels: channels,
            max_run: 255,
            max_frame_bytes: 0,
            avg_bit_rate: 0,
            sample_rate: rate,
            layout_tag: None,
        };
        let mut packets = Vec::new();
        let mut at = 0u64;
        while at < total_frames {
            let n = u64::from(frame_length).min(total_frames - at) as usize;
            let chans: Vec<Vec<i32>> = (0..channels)
                .map(|c| (0..n as u64).map(|i| sample(at + i, c)).collect())
                .collect();
            packets.push((escape_packet(channels, bit_depth, frame_length, &chans), n as u32));
            at += n as u64;
        }
        PacketSet { cookie, packets }
    }
}

fn find_box<'a>(mut data: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    while data.len() >= 8 {
        let size = u32::from_be_bytes(data[..4].try_into().ok()?) as usize;
        if size < 8 || size > data.len() {
            return None;
        }
        if &data[4..8] == name {
            return Some(&data[8..size]);
        }
        data = &data[size..];
    }
    None
}

// ── the escape-frame encoder ────────────────────────────────────────────────────────────────

struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    nbits: u32,
}

impl BitWriter {
    fn new() -> Self {
        BitWriter {
            out: Vec::new(),
            acc: 0,
            nbits: 0,
        }
    }

    fn put(&mut self, value: u64, bits: u32) {
        for i in (0..bits).rev() {
            self.acc = (self.acc << 1) | ((value >> i) & 1);
            self.nbits += 1;
            if self.nbits == 8 {
                self.out.push(self.acc as u8);
                self.acc = 0;
                self.nbits = 0;
            }
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.nbits > 0 {
            let pad = 8 - self.nbits;
            self.put(0, pad);
        }
        self.out
    }
}

/// The elements of each ALAC channel layout, as (tag, first channel): 0 = SCE, 1 = CPE, 3 = LFE.
fn elements(channels: u8) -> &'static [(u8, u8)] {
    match channels {
        1 => &[(0, 0)],
        2 => &[(1, 0)],
        3 => &[(0, 0), (1, 1)],
        4 => &[(0, 0), (1, 1), (0, 3)],
        5 => &[(0, 0), (1, 1), (1, 3)],
        6 => &[(0, 0), (1, 1), (1, 3), (3, 5)],
        7 => &[(0, 0), (1, 1), (1, 3), (0, 5), (3, 6)],
        8 => &[(0, 0), (1, 1), (1, 3), (1, 5), (3, 7)],
        _ => &[],
    }
}

/// One uncompressed ALAC packet. `chans[c][i]` is sample `i` of ALAC channel `c`, a signed value of `bit_depth` bits.
/// The element header carries the real sample count when it is shorter than `frame_length`.
pub fn escape_packet(channels: u8, bit_depth: u8, frame_length: u32, chans: &[Vec<i32>]) -> Vec<u8> {
    let n = chans.first().map_or(0, Vec::len);
    let mut w = BitWriter::new();
    let mut instance = [0u64; 8];
    for &(tag, first) in elements(channels) {
        w.put(u64::from(tag), 3);
        w.put(instance[usize::from(tag)], 4);
        instance[usize::from(tag)] += 1;
        w.put(0, 12); // unused header bits
        let partial = n != frame_length as usize;
        w.put(u64::from(partial), 1);
        w.put(0, 2); // no separate low bytes
        w.put(1, 1); // uncompressed
        if partial {
            w.put(n as u64, 32);
        }
        let pair = tag == 1;
        let mask = (1u64 << bit_depth) - 1;
        if pair {
            for (l, r) in chans[usize::from(first)].iter().zip(&chans[usize::from(first) + 1]) {
                w.put((*l as u64) & mask, u32::from(bit_depth));
                w.put((*r as u64) & mask, u32::from(bit_depth));
            }
        } else {
            for v in &chans[usize::from(first)] {
                w.put((*v as u64) & mask, u32::from(bit_depth));
            }
        }
    }
    w.put(7, 3); // END
    w.finish()
}

/// Where each output channel comes from in ALAC order: `output[i] = alac[perm[i]]`. The output order is FFmpeg's
/// (see `CHANNEL_ORDER_NOTE`), so a layout names the same speaker in the same slot on every platform.
pub fn alac_to_output_order(channels: u8) -> &'static [usize] {
    match channels {
        1 => &[0],
        2 => &[0, 1],
        3 => &[1, 2, 0],
        4 => &[1, 2, 0, 3],
        5 => &[1, 2, 0, 3, 4],
        6 => &[1, 2, 0, 5, 3, 4],
        7 => &[1, 2, 0, 6, 3, 4, 5],
        8 => &[3, 4, 0, 7, 5, 6, 1, 2],
        _ => &[],
    }
}

// ── audio ───────────────────────────────────────────────────────────────────────────────────

/// Deterministic test audio, interleaved `i32` MSB-aligned: per channel a few sines at different pitches and phases,
/// a little noise (a linear congruential generator, so the same on every machine), a stretch of digital silence and a
/// full-scale burst, so Rice runs, long predictors and the escape path all occur.
pub fn synth(rate: u32, channels: u8, bits: u8, frames: usize, seed: u64, noise_bits: u32) -> Vec<i32> {
    let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let mut out = Vec::with_capacity(frames * usize::from(channels));
    let full = f64::from(1u32 << (bits - 1));
    let noise_amp = f64::from(1u32 << noise_bits);
    for i in 0..frames {
        for c in 0..channels {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let noise = ((state >> 33) as f64 / f64::from(1u32 << 31) - 0.5) * 2.0 * noise_amp;
            let t = i as f64 / f64::from(rate);
            let f = 220.0 * (1.0 + f64::from(c) * 0.37);
            let tone = 0.35 * (std::f64::consts::TAU * f * t + f64::from(c)).sin()
                + 0.15 * (std::f64::consts::TAU * f * 2.7 * t).sin();
            let mut v = (tone * full + noise).round();
            if (1000..1400).contains(&i) {
                v = 0.0; // silence
            } else if (2000..2060).contains(&i) {
                v = if (i / 7) % 2 == 0 { full - 1.0 } else { -full }; // full-scale burst
            }
            let v = v.clamp(-full, full - 1.0) as i32;
            out.push(v << (32 - bits));
        }
    }
    out
}

// ── containers ──────────────────────────────────────────────────────────────────────────────

/// How a file is laid out.
#[derive(Debug, Clone)]
pub struct BuildOpts {
    /// Per `moof`, the packet count of each of its `trun`s. The packets are used in order; the set must hold enough.
    pub moofs: Vec<Vec<usize>>,
    /// Durations in each trun instead of the `tfhd` default (the real files use the default).
    pub durations_in_trun: bool,
    /// `tfhd.default_sample_size` as a fallback hint, as in the real files.
    pub tfhd_default_size: bool,
    /// `mvex/trex` defaults instead of `tfhd` ones (duration only).
    pub trex_duration: bool,
    /// `(media_time, segment_duration in movie timescale)` of an `elst`, and the movie timescale.
    pub edit: Option<(i64, u64)>,
    pub movie_timescale: u32,
    /// An `enca` entry with a `sinf`, as before the engine removes the encryption.
    pub encrypted: bool,
    /// Write the `chan` box with this tag.
    pub chan_tag: Option<u32>,
    /// First `tfdt` (0 in every real file).
    pub first_tfdt: u64,
    /// Make the second fragment's `tfdt` this much too large (0: correct).
    pub tfdt_skew: u64,
}

impl BuildOpts {
    /// The measured shape: `per_moof` packets in one trun per `moof`, duration from the `tfhd` default, explicit sizes.
    pub fn real(total_packets: usize, per_moof: usize) -> BuildOpts {
        let mut left = total_packets;
        let mut moofs = Vec::new();
        while left > 0 {
            let n = left.min(per_moof);
            moofs.push(vec![n]);
            left -= n;
        }
        BuildOpts {
            moofs,
            durations_in_trun: false,
            tfhd_default_size: true,
            trex_duration: false,
            edit: None,
            movie_timescale: 0,
            encrypted: false,
            chan_tag: None,
            first_tfdt: 0,
            tfdt_skew: 0,
        }
    }

    /// The shape documented elsewhere: each `moof` has 11 truns, ten of 16 packets and one of 1 (161 packets).
    pub fn eleven_by_sixteen_plus_one(fragments: usize) -> BuildOpts {
        let mut o = BuildOpts::real(0, 1);
        o.moofs = (0..fragments)
            .map(|_| {
                let mut t = vec![16; 10];
                t.push(1);
                t
            })
            .collect();
        o
    }

    pub fn packets_needed(&self) -> usize {
        self.moofs.iter().flatten().sum()
    }
}

/// An fMP4 file: `ftyp`, `moov`, then `moof` + `mdat` pairs.
pub fn build_fmp4(set: &PacketSet, o: &BuildOpts) -> Vec<u8> {
    build_fmp4_inner(set, o, None)
}

/// How the engine's CBCS path sees an Apple Music ALAC file: full-sample encryption (pattern 0:0) with AES-128-CBC, the same
/// constant IV for every sample, no subsamples, and a `senc` box in every `traf`. The `tenc` carries the constant IV.
#[derive(Debug, Clone, Copy)]
pub struct Cbcs {
    pub key: [u8; 16],
    pub iv: [u8; 16],
}

/// [`build_fmp4`] with every sample encrypted as `cbcs` describes, so the real decryption path can be run over it.
pub fn build_fmp4_cbcs(set: &PacketSet, o: &BuildOpts, cbcs: Cbcs) -> Vec<u8> {
    build_fmp4_inner(set, o, Some(cbcs))
}

/// What Apple's key service does to one sample on the way out: the whole 16-byte blocks are encrypted, CBC from the constant IV;
/// the tail that is not a whole block stays as it is.
fn cbcs_encrypt_sample(sample: &[u8], c: &Cbcs) -> Vec<u8> {
    use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::NoPadding};
    let mut out = sample.to_vec();
    let n = out.len() & !0xf;
    if n > 0 {
        let enc = cbc::Encryptor::<aes::Aes128>::new_from_slices(&c.key, &c.iv).expect("16-byte key and IV");
        enc.encrypt_padded_mut::<NoPadding>(&mut out[..n], n)
            .expect("whole blocks");
    }
    out
}

fn build_fmp4_inner(set: &PacketSet, o: &BuildOpts, cbcs: Option<Cbcs>) -> Vec<u8> {
    assert!(
        set.packets.len() >= o.packets_needed(),
        "not enough packets for the shape"
    );
    let rate = set.cookie.sample_rate;
    let mut file = Vec::new();
    file.extend(boxed(b"ftyp", b"M4A \0\0\0\0M4A isomiso6"));
    file.extend(moov(set, o, cbcs.as_ref()));
    let mut next = 0usize;
    let mut time = o.first_tfdt;
    for (fi, truns) in o.moofs.iter().enumerate() {
        let count: usize = truns.iter().sum();
        let pk = &set.packets[next..next + count];
        next += count;
        let tfdt = if fi == 1 { time + o.tfdt_skew } else { time };
        let dur_of = |p: &(Vec<u8>, u32)| {
            if o.durations_in_trun {
                p.1
            } else {
                set.cookie.frame_length
            }
        };
        // The moof's size depends on the data offsets, which depend on its size: build it twice.
        let mut moof = build_moof(set, o, fi as u32 + 1, tfdt, truns, pk, 0, cbcs.is_some());
        moof = build_moof(set, o, fi as u32 + 1, tfdt, truns, pk, moof.len(), cbcs.is_some());
        file.extend(&moof);
        let payload: usize = pk.iter().map(|p| p.0.len()).sum();
        file.extend(((8 + payload) as u32).to_be_bytes());
        file.extend(b"mdat");
        for p in pk {
            match &cbcs {
                Some(c) => file.extend(cbcs_encrypt_sample(&p.0, c)),
                None => file.extend(&p.0),
            }
        }
        time += pk.iter().map(|p| u64::from(dur_of(p))).sum::<u64>();
    }
    let _ = rate;
    file
}

#[allow(clippy::too_many_arguments)]
fn build_moof(
    set: &PacketSet,
    o: &BuildOpts,
    seq: u32,
    tfdt: u64,
    truns: &[usize],
    pk: &[(Vec<u8>, u32)],
    moof_len: usize,
    with_senc: bool,
) -> Vec<u8> {
    let mfhd = full_box(b"mfhd", 0, 0, &be32(seq));
    // tfhd: default-base-is-moof, plus the defaults this shape carries.
    let mut tf_flags = 0x02_0000u32;
    let mut tf = be32(1).to_vec();
    if !o.durations_in_trun && !o.trex_duration {
        tf_flags |= 0x08;
        tf.extend(be32(set.cookie.frame_length));
    }
    if o.tfhd_default_size {
        tf_flags |= 0x10;
        tf.extend(be32(pk.first().map_or(0, |p| p.0.len() as u32)));
    }
    let tfhd = full_box(b"tfhd", 0, tf_flags, &tf);
    let tfdt_box = full_box(b"tfdt", 1, 0, &tfdt.to_be_bytes());
    let mut traf = Vec::new();
    traf.extend(&tfhd);
    traf.extend(&tfdt_box);
    if with_senc {
        // No per-sample IV (the IV is constant) and no subsamples: the box is just the sample count.
        traf.extend(full_box(b"senc", 0, 0, &be32(pk.len() as u32)));
    }
    let mut data_at = moof_len + 8; // after the mdat header
    let mut i = 0;
    for &n in truns {
        let run = &pk[i..i + n];
        i += n;
        let mut flags = 0x01 | 0x200; // data offset, sample sizes
        if o.durations_in_trun {
            flags |= 0x100;
        }
        let mut p = Vec::new();
        p.extend(be32(n as u32));
        p.extend((data_at as i32).to_be_bytes());
        for s in run {
            if o.durations_in_trun {
                p.extend(be32(s.1));
            }
            p.extend(be32(s.0.len() as u32));
        }
        traf.extend(full_box(b"trun", 0, flags, &p));
        data_at += run.iter().map(|s| s.0.len()).sum::<usize>();
    }
    let mut moof = mfhd;
    moof.extend(boxed(b"traf", &traf));
    boxed(b"moof", &moof)
}

fn moov(set: &PacketSet, o: &BuildOpts, cbcs: Option<&Cbcs>) -> Vec<u8> {
    let rate = set.cookie.sample_rate;
    let movie_ts = if o.movie_timescale == 0 {
        rate
    } else {
        o.movie_timescale
    };
    let mut mvhd = Vec::new();
    mvhd.extend(be32(0)); // creation
    mvhd.extend(be32(0)); // modification
    mvhd.extend(be32(movie_ts));
    mvhd.extend(be32(0)); // duration
    mvhd.extend(be32(0x0001_0000)); // rate
    mvhd.extend([0x01, 0x00]); // volume
    mvhd.extend([0; 10]);
    for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        mvhd.extend(be32(v));
    }
    mvhd.extend([0; 24]);
    mvhd.extend(be32(2)); // next track id
    let mvhd = full_box(b"mvhd", 0, 0, &mvhd);

    let mut tkhd = Vec::new();
    tkhd.extend(be32(0));
    tkhd.extend(be32(0));
    tkhd.extend(be32(1)); // track id
    tkhd.extend(be32(0));
    tkhd.extend(be32(0)); // duration
    tkhd.extend([0; 8]);
    tkhd.extend([0, 0, 0, 0]); // layer, alternate group
    tkhd.extend([0x01, 0x00, 0, 0]); // volume
    for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        tkhd.extend(be32(v));
    }
    tkhd.extend(be32(0));
    tkhd.extend(be32(0));
    let tkhd = full_box(b"tkhd", 0, 3, &tkhd);

    let edts = o.edit.map(|(media_time, seg)| {
        let mut e = Vec::new();
        e.extend(be32(1));
        e.extend(be32(seg as u32));
        e.extend((media_time as i32).to_be_bytes());
        e.extend([0, 1, 0, 0]); // media rate 1.0
        boxed(b"edts", &full_box(b"elst", 0, 0, &e))
    });

    let mut mdhd = Vec::new();
    mdhd.extend(be32(0));
    mdhd.extend(be32(0));
    mdhd.extend(be32(rate));
    mdhd.extend(be32(0));
    mdhd.extend([0x55, 0xc4, 0, 0]);
    let mdhd = full_box(b"mdhd", 0, 0, &mdhd);
    let mut hdlr = Vec::new();
    hdlr.extend(be32(0));
    hdlr.extend(b"soun");
    hdlr.extend([0; 12]);
    hdlr.extend(b"SoundHandler\0");
    let hdlr = full_box(b"hdlr", 0, 0, &hdlr);

    let smhd = full_box(b"smhd", 0, 0, &[0; 4]);
    let url = full_box(b"url ", 0, 1, &[]);
    let mut dref = be32(1).to_vec();
    dref.extend(&url);
    let dinf = boxed(b"dinf", &full_box(b"dref", 0, 0, &dref));

    // the sample entry
    let mut entry = Vec::new();
    entry.extend([0; 6]);
    entry.extend([0, 1]); // data reference index
    entry.extend([0; 8]);
    entry.extend(u16::from(set.cookie.num_channels).to_be_bytes());
    entry.extend(u16::from(set.cookie.bit_depth).to_be_bytes());
    entry.extend([0; 4]);
    entry.extend(be32(rate << 16));
    let cookie_box = full_box(b"alac", 0, 0, &set.cookie.to_bytes());
    entry.extend(&cookie_box);
    if let Some(tag) = o.chan_tag {
        let mut c = Vec::new();
        c.extend(be32(tag));
        c.extend(be32(0));
        c.extend(be32(0));
        entry.extend(full_box(b"chan", 0, 0, &c));
    }
    let entry_box = if o.encrypted || cbcs.is_some() {
        let frma = boxed(b"frma", b"alac");
        let mut schm = Vec::new();
        schm.extend(b"cbcs");
        schm.extend(be32(0x0001_0000));
        let schm = full_box(b"schm", 0, 0, &schm);
        let mut tenc = vec![0u8, 0, 1, 9];
        tenc.extend([0u8; 16]);
        if let Some(c) = cbcs {
            // version 0: reserved, pattern 0:0, protected, no per-sample IV; the KID, then the constant IV (size and bytes).
            tenc = vec![0u8, 0, 1, 0];
            tenc.extend([0u8; 16]);
            tenc.push(16);
            tenc.extend(c.iv);
        }
        let tenc = full_box(b"tenc", 0, 0, &tenc);
        let schi = boxed(b"schi", &tenc);
        let mut sinf = frma;
        sinf.extend(schm);
        sinf.extend(schi);
        entry.extend(boxed(b"sinf", &sinf));
        boxed(b"enca", &entry)
    } else {
        boxed(b"alac", &entry)
    };
    let mut stsd = be32(1).to_vec();
    stsd.extend(&entry_box);
    let stsd = full_box(b"stsd", 0, 0, &stsd);
    let empty = |name: &[u8; 4]| full_box(name, 0, 0, &be32(0));
    let mut stbl = stsd;
    stbl.extend(empty(b"stts"));
    stbl.extend(empty(b"stsc"));
    stbl.extend(full_box(b"stsz", 0, 0, &[0; 8]));
    stbl.extend(empty(b"stco"));
    let stbl = boxed(b"stbl", &stbl);
    let mut minf = smhd;
    minf.extend(dinf);
    minf.extend(stbl);
    let minf = boxed(b"minf", &minf);
    let mut mdia = mdhd;
    mdia.extend(hdlr);
    mdia.extend(minf);
    let mdia = boxed(b"mdia", &mdia);
    let mut trak = tkhd;
    if let Some(e) = edts {
        trak.extend(e);
    }
    trak.extend(mdia);
    let trak = boxed(b"trak", &trak);

    let mut trex = Vec::new();
    trex.extend(be32(1));
    trex.extend(be32(1));
    trex.extend(be32(if o.trex_duration { set.cookie.frame_length } else { 0 }));
    trex.extend(be32(0));
    trex.extend(be32(0));
    let mvex = boxed(b"mvex", &full_box(b"trex", 0, 0, &trex));

    let mut moov = mvhd;
    moov.extend(trak);
    moov.extend(mvex);
    boxed(b"moov", &moov)
}

// ── FFmpeg as the oracle ────────────────────────────────────────────────────────────────────

/// Encodes interleaved MSB-aligned `pcm` with FFmpeg's ALAC encoder into the progressive file `out`.
pub fn ffmpeg_encode_m4a(pcm: &[i32], rate: u32, channels: u8, bits: u8, out: &Path) -> Result<(), String> {
    let (fmt, bytes): (&str, Vec<u8>) = if bits == 16 {
        (
            "s16le",
            pcm.iter().flat_map(|s| ((s >> 16) as i16).to_le_bytes()).collect(),
        )
    } else {
        ("s32le", pcm.iter().flat_map(|s| s.to_le_bytes()).collect())
    };
    let mut child = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", fmt, "-ar"])
        .arg(rate.to_string())
        .args(["-ch_layout"])
        .arg(match channels {
            1 => "mono",
            2 => "stereo",
            3 => "3.0",
            4 => "4.0",
            5 => "5.0",
            6 => "5.1",
            7 => "6.1(back)",
            _ => "7.1(wide)",
        })
        .args(["-i", "pipe:0", "-c:a", "alac", "-f", "ipod"])
        .arg(out)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().ok_or("no stdin")?;
        let w = std::thread::spawn(move || stdin.write_all(&bytes));
        let st = child.wait().map_err(|e| e.to_string())?;
        let _ = w.join();
        if !st.success() {
            return Err(format!("ffmpeg exited {st}"));
        }
    }
    Ok(())
}

/// Decodes `file` with FFmpeg to interleaved `i32` (what `-f s32le` gives: 16-bit audio shifted left 16, 24-bit left 8).
pub fn ffmpeg_decode_s32(file: &Path) -> Result<Vec<i32>, String> {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(file)
        .args(["-vn", "-c:a", "pcm_s32le", "-f", "s32le", "pipe:1"])
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ffmpeg exited {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(out
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| i32::from_le_bytes(*b))
        .collect())
}

/// Whether `ffmpeg` runs here.
pub fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Lowercase hex of SHA-256 over the little-endian bytes of `pcm`. Implemented by the caller's hasher; this only fixes
/// the byte layout that is hashed so every test pins the same thing.
pub fn pcm_bytes(pcm: &[i32]) -> Vec<u8> {
    pcm.iter().flat_map(|s| s.to_le_bytes()).collect()
}
