//! AAC-LC out of the plain fragmented MP4 the engine hands out for non-lossless songs and for the audio of music videos
//! (an `mp4a` sample entry with an `esds`, `moof`/`mdat` fragments, no encryption left), as a [`PcmSource`] for the
//! direct-output player: the same sink, clock and volume as the lossless path.
//!
//! The source may be an in-progress download (reads past what has arrived block until it does, and an aborted source's
//! error comes out as an I/O error), so fragments are discovered as they are needed and nothing assumes a known length.
//! Output is 16-bit: the decoder's floats are rounded to 16 bits and placed MSB-aligned in an `i32`.

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};

use bad_apple_alac::Trim;
use bad_apple_mp4::{Box as Mp4Box, Moof, TFHD_BASE_DATA_OFFSET_PRESENT};
use bad_apple_player::{PcmSource, SourceError, TrackFormat};
use symphonia_core::audio::{Audio, GenericAudioBufferRef};
use symphonia_core::codecs::audio::well_known::CODEC_ID_AAC;
use symphonia_core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia_core::packet::PacketRef;
use symphonia_core::units::{Duration, Timestamp};

/// Largest `moov` or `moof` read into memory.
const MAX_BOX_BYTES: u64 = 16 << 20;
/// Largest single packet.
const MAX_PACKET_BYTES: u32 = 1 << 20;
/// Decoded packets thrown away before a seek target: the MDCT overlaps neighbours, so decoding starts a little early.
const PREROLL_PACKETS: usize = 2;

#[derive(Debug)]
pub enum AacError {
    Io(io::Error),
    /// A valid MP4 that is not plain AAC (still encrypted, another codec, no track).
    NotAac(String),
    Malformed(String),
    Decode(String),
}

impl fmt::Display for AacError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AacError::Io(e) => write!(f, "source: {e}"),
            AacError::NotAac(m) => write!(f, "not plain AAC: {m}"),
            AacError::Malformed(m) => write!(f, "malformed file: {m}"),
            AacError::Decode(m) => write!(f, "decoding: {m}"),
        }
    }
}

impl std::error::Error for AacError {}

impl From<io::Error> for AacError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            AacError::Malformed("the data ends inside a box or sample".into())
        } else {
            AacError::Io(e)
        }
    }
}

impl From<bad_apple_mp4::Error> for AacError {
    fn from(e: bad_apple_mp4::Error) -> Self {
        AacError::Malformed(format!("mp4: {e}"))
    }
}

impl From<AacError> for SourceError {
    fn from(e: AacError) -> Self {
        SourceError(e.to_string())
    }
}

#[derive(Debug, Clone, Copy)]
struct Loc {
    offset: u64,
    size: u32,
    start: u64,
    frames: u32,
}

#[derive(Debug, Clone, Copy, Default)]
struct Trex {
    duration: u32,
    size: u32,
}

/// What the init segment says.
#[derive(Debug, Clone)]
pub struct AacInfo {
    pub track_id: u32,
    pub sample_rate: u32,
    pub channels: u16,
    /// The `AudioSpecificConfig` from the `esds`.
    pub config: Vec<u8>,
    pub trim: Trim,
}

/// An AAC stream: fragments are found as they are needed, packets decoded one at a time.
pub struct AacStream<R> {
    src: R,
    info: AacInfo,
    trex: Trex,
    packets: Vec<Loc>,
    frontier_pos: u64,
    frontier_time: Option<u64>,
    /// The first fragment's decode time when there is no edit list: a live stream starts wherever its clock is, and
    /// the timeline played starts at 0.
    origin: Option<u64>,
    next: usize,
    ended: bool,
    decoder: symphonia_codec_aac::AacDecoder,
    /// Media frame below which output is dropped (a seek target), 0 otherwise.
    lo: u64,
    scratch: Vec<f32>,
}

impl<R: Read + Seek> AacStream<R> {
    pub fn open(mut src: R) -> Result<Self, AacError> {
        let mut pos = 0u64;
        let (moov_bytes, after) = loop {
            let Some((name, size)) = read_head(&mut src, pos)? else {
                return Err(AacError::Malformed("no moov box".into()));
            };
            let size = size.ok_or_else(|| AacError::Malformed("open-ended box before moov".into()))?;
            match &name {
                b"moov" => {
                    if size > MAX_BOX_BYTES {
                        return Err(AacError::Malformed("moov is too large".into()));
                    }
                    break (read_box_bytes(&mut src, pos, size)?, pos + size);
                }
                b"moof" => return Err(AacError::Malformed("fragment data before moov".into())),
                _ => {
                    pos = pos
                        .checked_add(size)
                        .ok_or_else(|| AacError::Malformed("overflow".into()))?
                }
            }
        };
        let moov = match bad_apple_mp4::decode_box(0, &mut io::Cursor::new(moov_bytes.clone()))? {
            Mp4Box::Moov(m) => m,
            _ => return Err(AacError::Malformed("moov did not decode as a moov".into())),
        };
        let movie_timescale = moov.mvhd().map_or(0, |m| m.timescale);
        let mut other = None;
        for trak in moov.traks() {
            let Some(tkhd) = trak.tkhd() else { continue };
            let Some(mdia) = trak.mdia() else { continue };
            let Some(timescale) = mdia.mdhd().map(|m| m.timescale) else {
                continue;
            };
            let Some(entry) = mdia
                .minf()
                .and_then(|m| m.stbl())
                .and_then(|s| s.stsd())
                .and_then(|s| s.children.first())
            else {
                continue;
            };
            let name = match entry {
                Mp4Box::Audio(a) => a.name.to_string(),
                Mp4Box::Unknown(u) => u.name.to_string(),
                other => other.typ().to_string(),
            };
            if name != "mp4a" {
                other.get_or_insert(name);
                continue;
            }
            let config =
                find_asc(&moov_bytes).ok_or_else(|| AacError::Malformed("no esds with a decoder config".into()))?;
            let (rate_asc, channels) = parse_asc(&config)?;
            let sample_rate = if timescale >= 8000 { timescale } else { rate_asc };
            let trim = trak
                .children
                .iter()
                .find_map(|b| match b {
                    Mp4Box::Edts(e) => e.children.iter().find_map(|c| match c {
                        Mp4Box::Elst(l) => Some(l),
                        _ => None,
                    }),
                    _ => None,
                })
                .map_or(Trim::NONE, |l| Trim::from_elst(l, movie_timescale, timescale));
            let trex = moov
                .mvex()
                .and_then(|m| m.get_trex(tkhd.track_id))
                .map(|t| Trex {
                    duration: t.default_sample_duration,
                    size: t.default_sample_size,
                })
                .unwrap_or_default();
            let mut params = AudioCodecParameters::new();
            params
                .for_codec(CODEC_ID_AAC)
                .with_sample_rate(sample_rate)
                .with_extra_data(config.clone().into_boxed_slice());
            let decoder = symphonia_codec_aac::AacDecoder::try_new(&params, &AudioDecoderOptions::default())
                .map_err(|e| AacError::NotAac(e.to_string()))?;
            return Ok(AacStream {
                src,
                info: AacInfo {
                    track_id: tkhd.track_id,
                    sample_rate,
                    channels,
                    config,
                    trim,
                },
                trex,
                packets: Vec::new(),
                frontier_pos: after,
                frontier_time: None,
                origin: None,
                next: 0,
                ended: false,
                decoder,
                lo: 0,
                scratch: Vec::new(),
            });
        }
        Err(AacError::NotAac(match other {
            Some(n) => format!("sample entry {n:?}"),
            None => "no track".into(),
        }))
    }

    pub fn info(&self) -> &AacInfo {
        &self.info
    }

    /// Finds the next fragment of this track and appends its packets. `false` at the end of the file.
    fn discover(&mut self) -> Result<bool, AacError> {
        let mut pos = self.frontier_pos;
        loop {
            let Some((name, size)) = read_head(&mut self.src, pos)? else {
                self.frontier_pos = pos;
                return Ok(false);
            };
            let Some(size) = size else {
                self.frontier_pos = pos;
                return if &name == b"mdat" {
                    Ok(false)
                } else {
                    Err(AacError::Malformed("open-ended box".into()))
                };
            };
            if &name == b"moof" {
                if size > MAX_BOX_BYTES {
                    return Err(AacError::Malformed("moof is too large".into()));
                }
                let bytes = read_box_bytes(&mut self.src, pos, size)?;
                let Mp4Box::Moof(moof) = bad_apple_mp4::decode_box(pos, &mut io::Cursor::new(bytes))? else {
                    return Err(AacError::Malformed("moof did not decode as a moof".into()));
                };
                let from = self.packets.len();
                let end = parse_moof(
                    &moof,
                    pos,
                    self.info.track_id,
                    self.trex,
                    self.frontier_time,
                    (&mut self.origin, self.info.trim == Trim::NONE),
                    &mut self.packets,
                )?;
                self.frontier_pos = pos + size;
                if let Some(end) = end {
                    self.frontier_time = Some(end);
                    return Ok(true);
                }
                debug_assert_eq!(from, self.packets.len());
                pos += size;
            } else {
                pos = pos
                    .checked_add(size)
                    .ok_or_else(|| AacError::Malformed("overflow".into()))?;
            }
        }
    }

    fn packet(&mut self, i: usize) -> Result<Option<Loc>, AacError> {
        while i >= self.packets.len() {
            if !self.discover()? {
                return Ok(None);
            }
        }
        Ok(Some(self.packets[i]))
    }

    /// Decodes packet `i` into `scratch`; returns the frames and the media frame it starts at.
    fn decode(&mut self, loc: Loc) -> Result<usize, AacError> {
        self.src.seek(SeekFrom::Start(loc.offset))?;
        let mut data = vec![0u8; loc.size as usize];
        self.src.read_exact(&mut data)?;
        let channels = usize::from(self.info.channels);
        let dec = &mut self.decoder;
        let scratch = &mut self.scratch;
        let r = catch_unwind(AssertUnwindSafe(|| {
            let pkt = PacketRef::new(0, Timestamp::ZERO, Duration::ZERO, &data);
            match dec.decode_ref(&pkt) {
                Ok(GenericAudioBufferRef::F32(buf)) => {
                    let frames = buf.frames();
                    if buf.num_planes() != channels {
                        return Err(AacError::Decode(format!(
                            "decoded {} planes, expected {channels}",
                            buf.num_planes()
                        )));
                    }
                    scratch.resize(frames * channels, 0.0);
                    buf.copy_to_slice_interleaved(&mut scratch[..]);
                    Ok(frames)
                }
                Ok(_) => Err(AacError::Decode(
                    "decoder produced a sample format other than f32".into(),
                )),
                Err(e) => Err(AacError::Decode(e.to_string())),
            }
        }));
        r.unwrap_or_else(|_| Err(AacError::Decode("the decoder panicked".into())))
    }
}

/// Rounds a float sample to 16 bits and places it MSB-aligned.
fn to_i32(s: f32) -> i32 {
    let v = (s * 32768.0).round().clamp(-32768.0, 32767.0) as i32;
    v << 16
}

impl<R: Read + Seek + Send> PcmSource for AacStream<R> {
    fn format(&self) -> TrackFormat {
        TrackFormat {
            rate: self.info.sample_rate,
            channels: self.info.channels,
            bits: 16,
            total_frames: self.info.trim.frames(),
        }
    }

    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        let trim = self.info.trim;
        let channels = usize::from(self.info.channels);
        loop {
            if self.ended {
                return Ok(None);
            }
            let Some(loc) = self.packet(self.next)? else {
                self.ended = true;
                return Ok(None);
            };
            self.next += 1;
            if trim.is_past(loc.start) {
                self.ended = true;
                return Ok(None);
            }
            let frames = self.decode(loc)?;
            // A packet may decode to a different count than the container's duration (HE-AAC doubles it); trust the decoder.
            let frames = frames.min(loc.frames.max(1024) as usize * 2);
            let keep = trim.keep(loc.start, frames, self.lo);
            if keep.is_empty() {
                continue;
            }
            out.extend(
                self.scratch[keep.start * channels..keep.end * channels]
                    .iter()
                    .map(|s| to_i32(*s)),
            );
            return Ok(Some((loc.start + keep.start as u64 - trim.start, keep.len())));
        }
    }

    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        let trim = self.info.trim;
        let target = trim.start.saturating_add(frame);
        self.ended = false;
        self.decoder.reset();
        if trim.end.is_some_and(|e| target >= e) {
            self.ended = true;
            return Ok(());
        }
        // Extend the index until it covers the target or the file ends.
        loop {
            if self
                .packets
                .last()
                .is_some_and(|l| target < l.start + u64::from(l.frames))
            {
                break;
            }
            if !self.discover()? {
                self.ended = true;
                return Ok(());
            }
        }
        let j = self
            .packets
            .partition_point(|p| p.start + u64::from(p.frames) <= target);
        self.next = j.saturating_sub(PREROLL_PACKETS);
        self.lo = target;
        Ok(())
    }
}

fn parse_moof(
    moof: &Moof,
    moof_offset: u64,
    track_id: u32,
    trex: Trex,
    expected: Option<u64>,
    (origin, use_origin): (&mut Option<u64>, bool),
    out: &mut Vec<Loc>,
) -> Result<Option<u64>, AacError> {
    let mut seen = false;
    let mut time = expected;
    for traf in moof.trafs() {
        let tfhd = traf
            .tfhd()
            .ok_or_else(|| AacError::Malformed("traf without tfhd".into()))?;
        if tfhd.track_id != track_id {
            continue;
        }
        seen = true;
        // The timeline is the packets' own durations laid end to end: a fragment's decode time says where the first one
        // starts, and later ones follow on (a live stream's segments, or repeated decode times, never leave a hole).
        if time.is_none()
            && let Some(tfdt) = traf.tfdt()
        {
            let t = tfdt.base_media_decode_time();
            if use_origin {
                time = Some(t - *origin.get_or_insert(t));
            } else {
                time = Some(t);
            }
        }
        let mut t = time.ok_or_else(|| AacError::Malformed("first fragment has no tfdt".into()))?;
        let base = if tfhd.flags & TFHD_BASE_DATA_OFFSET_PRESENT != 0 {
            tfhd.base_data_offset
        } else {
            moof_offset
        };
        let mut cursor = base;
        for trun in traf.truns() {
            if trun.has_data_offset() {
                cursor = base
                    .checked_add_signed(i64::from(trun.data_offset))
                    .ok_or_else(|| AacError::Malformed("data offset out of range".into()))?;
            }
            for s in &trun.samples {
                let dur = if trun.has_sample_duration() {
                    s.dur
                } else if tfhd.has_default_sample_duration() {
                    tfhd.default_sample_duration
                } else if trex.duration != 0 {
                    trex.duration
                } else {
                    return Err(AacError::Malformed("sample has no duration".into()));
                };
                let size = if trun.has_sample_size() {
                    s.size
                } else if tfhd.has_default_sample_size() {
                    tfhd.default_sample_size
                } else if trex.size != 0 {
                    trex.size
                } else {
                    return Err(AacError::Malformed("sample has no size".into()));
                };
                if dur == 0 || size == 0 || size > MAX_PACKET_BYTES {
                    return Err(AacError::Malformed(format!("sample of {size} bytes, {dur} frames")));
                }
                out.push(Loc {
                    offset: cursor,
                    size,
                    start: t,
                    frames: dur,
                });
                cursor += u64::from(size);
                t += u64::from(dur);
            }
        }
        time = Some(t);
    }
    Ok(if seen { time } else { None })
}

/// `(size, name)` of the box at `pos`; `None` at the end of the source. A size of `None` means "to the end of the file".
type Head = ([u8; 4], Option<u64>);

fn read_head<R: Read + Seek>(src: &mut R, pos: u64) -> Result<Option<Head>, AacError> {
    src.seek(SeekFrom::Start(pos))?;
    let mut b = [0u8; 8];
    let mut n = 0;
    while n < 8 {
        match src.read(&mut b[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(AacError::Io(e)),
        }
    }
    if n == 0 {
        return Ok(None);
    }
    if n < 8 {
        return Err(AacError::Malformed("the data ends inside a box header".into()));
    }
    let size32 = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    let name = [b[4], b[5], b[6], b[7]];
    let (size, hdr) = match size32 {
        0 => (None, 8),
        1 => {
            let mut big = [0u8; 8];
            src.read_exact(&mut big)?;
            (Some(u64::from_be_bytes(big)), 16)
        }
        n => (Some(u64::from(n)), 8),
    };
    if size.is_some_and(|s| s < hdr) {
        return Err(AacError::Malformed("box smaller than its header".into()));
    }
    Ok(Some((name, size)))
}

fn read_box_bytes<R: Read + Seek>(src: &mut R, pos: u64, size: u64) -> Result<Vec<u8>, AacError> {
    if size > MAX_BOX_BYTES {
        return Err(AacError::Malformed("box is too large".into()));
    }
    src.seek(SeekFrom::Start(pos))?;
    let mut v = vec![0u8; size as usize];
    src.read_exact(&mut v)?;
    Ok(v)
}

/// The `DecoderSpecificInfo` (the `AudioSpecificConfig`) of the first `esds` in `moov`.
fn find_asc(moov: &[u8]) -> Option<Vec<u8>> {
    let at = moov.windows(4).position(|w| w == b"esds")?;
    // version and flags, then the descriptors
    let body = moov.get(at + 4 + 4..)?;
    descriptor_asc(body)
}

/// Walks MPEG-4 descriptors: `ES_Descriptor` (3) holds `DecoderConfigDescriptor` (4), which holds the config (5).
fn descriptor_asc(mut d: &[u8]) -> Option<Vec<u8>> {
    while d.len() >= 2 {
        let tag = d[0];
        let (len, used) = varlen(&d[1..])?;
        let body = d.get(1 + used..1 + used + len)?;
        match tag {
            3 => {
                // ES_ID (2), flags (1), then optional fields the flags announce
                let flags = *body.get(2)?;
                let mut off = 3;
                if flags & 0x80 != 0 {
                    off += 2;
                }
                if flags & 0x40 != 0 {
                    off += 1 + usize::from(*body.get(off)?);
                }
                if flags & 0x20 != 0 {
                    off += 2;
                }
                if let Some(v) = descriptor_asc(body.get(off..)?) {
                    return Some(v);
                }
            }
            // objectTypeIndication, streamType, bufferSizeDB (3), maxBitrate, avgBitrate, then more descriptors
            4 => {
                if let Some(v) = descriptor_asc(body.get(13..)?) {
                    return Some(v);
                }
            }
            5 => return Some(body.to_vec()),
            _ => {}
        }
        d = &d[1 + used + len..];
    }
    None
}

fn varlen(b: &[u8]) -> Option<(usize, usize)> {
    let mut v = 0usize;
    for (i, &x) in b.iter().take(4).enumerate() {
        v = (v << 7) | usize::from(x & 0x7f);
        if x & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

const RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000, 7_350,
];

/// `(sample rate, channels)` from an `AudioSpecificConfig`.
fn parse_asc(asc: &[u8]) -> Result<(u32, u16), AacError> {
    if asc.len() < 2 {
        return Err(AacError::Malformed(
            "AudioSpecificConfig is shorter than two bytes".into(),
        ));
    }
    let bits = u16::from_be_bytes([asc[0], asc[1]]);
    let object = bits >> 11;
    if object != 2 {
        return Err(AacError::NotAac(format!(
            "audio object type {object}, only AAC-LC is decoded"
        )));
    }
    let idx = usize::from((bits >> 7) & 0xf);
    let rate = *RATES
        .get(idx)
        .ok_or_else(|| AacError::Malformed("sampling index out of range".into()))?;
    let cfg = (bits >> 3) & 0xf;
    let channels = match cfg {
        1..=6 => cfg,
        7 => 8,
        _ => return Err(AacError::NotAac(format!("channel configuration {cfg}"))),
    };
    Ok((rate, channels))
}

#[cfg(test)]
mod tests;
