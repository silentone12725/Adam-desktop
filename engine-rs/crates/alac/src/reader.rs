//! The fragment reader (spec section 2): packets out of the plaintext, already patched fMP4 the engine's cache holds.
//!
//! The grammar is implemented once. A `trun` contributes its samples whatever their number; a sample's duration is the
//! trun's own, else the `tfhd` default, else the `trex` default; its size likewise. The real measured shape (one large
//! trun per `moof`, duration from the `tfhd` default) and the 11x16+1x1 shape are the same code path.

use std::io::{Read, Seek, SeekFrom};

use adam_mp4::{Box as Mp4Box, Moof, Moov, TFHD_BASE_DATA_OFFSET_PRESENT};

use crate::cookie::AlacCookie;
use crate::error::ReadError;
use crate::trim::Trim;

/// Largest `moov` or `moof` read into memory.
const MAX_BOX_BYTES: u64 = 16 << 20;
/// Largest single packet.
const MAX_PACKET_BYTES: u32 = 4 << 20;
/// The most packets a progressive file may declare (about 100 hours of 4096-frame packets at 44.1 kHz). The count comes
/// straight from the file, and a 20-byte `stsz` can claim billions.
const MAX_PROGRESSIVE_PACKETS: usize = 4 << 20;

/// One ALAC packet and where it sits on the media timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// Media frame the packet starts at (`tfdt` plus the durations before it).
    pub start: u64,
    /// Frames the container says it holds. The decoder's own count is authoritative; they differ only for a short last
    /// packet whose container duration is the default.
    pub frames: u32,
    pub data: Vec<u8>,
}

/// What the init segment says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInfo {
    pub track_id: u32,
    pub cookie: AlacCookie,
    pub sample_rate: u32,
    pub channels: u16,
    pub bit_depth: u8,
    pub frame_length: u32,
    /// From `edts/elst`, or [`Trim::NONE`].
    pub trim: Trim,
}

/// One fragment as the seek index remembers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FragmentEntry {
    pub moof_offset: u64,
    /// Media frame of its first sample.
    pub start: u64,
    pub frames: u64,
    pub packets: u32,
}

#[derive(Debug, Clone, Copy)]
struct PacketLoc {
    offset: u64,
    size: u32,
    start: u64,
    frames: u32,
}

#[derive(Debug)]
struct ParsedFragment {
    entry: FragmentEntry,
    moof_end: u64,
    packets: Vec<PacketLoc>,
}

/// Defaults from `mvex/trex`, where a `tfhd` has none.
#[derive(Debug, Clone, Copy, Default)]
struct TrexDefaults {
    duration: u32,
    size: u32,
}

/// Reads packets from a `Read + Seek` source. The source may be an in-progress download: reads past what has arrived
/// block until it does, and an aborted source's error comes out as [`ReadError::Io`]. Nothing here assumes the file is
/// complete or of known length.
pub struct FragmentReader<R> {
    src: R,
    info: StreamInfo,
    trex: TrexDefaults,
    /// Every fragment seen so far, in file order.
    index: Vec<FragmentEntry>,
    /// Where a scan for fragments not yet in the index continues, and the media frame the next one must start at.
    frontier_pos: u64,
    frontier_time: Option<u64>,
    /// The fragment being read, its index in `index`, and the next packet in it.
    cur: Option<(usize, ParsedFragment)>,
    next_packet: usize,
    /// The index of the next fragment to load once `cur` is used up.
    next_fragment: usize,
    /// A progressive file (`stbl` sample tables, no fragments): one "fragment" holding every packet, built when it was
    /// opened and never replaced.
    progressive: bool,
}

struct BoxHead {
    name: [u8; 4],
    /// Whole box; `None` for "to the end of the file".
    size: Option<u64>,
}

impl<R: Read + Seek> FragmentReader<R> {
    /// Reads the init segment: boxes up to and including `moov`. Fails with [`ReadError::NotCacheFormat`] for anything
    /// but a bare `alac` sample entry (an `enca` entry means the file still has its encryption).
    pub fn open(mut src: R) -> Result<Self, ReadError> {
        let mut pos = 0u64;
        let moov = loop {
            let Some(h) = read_head(&mut src, pos)? else {
                return Err(ReadError::Malformed("no moov box".into()));
            };
            let Some(size) = h.size else {
                return Err(ReadError::Malformed("open-ended box before moov".into()));
            };
            match &h.name {
                b"moov" => {
                    let bytes = read_box_bytes(&mut src, pos, size)?;
                    let b = adam_mp4::decode_box(pos, &mut std::io::Cursor::new(bytes))?;
                    match b {
                        Mp4Box::Moov(m) => break (m, pos + size),
                        _ => return Err(ReadError::Malformed("moov did not decode as a moov".into())),
                    }
                }
                b"moof" => return Err(ReadError::Malformed("fragment data before moov".into())),
                _ => {
                    pos = pos
                        .checked_add(size)
                        .ok_or(ReadError::Malformed("box size overflows".into()))?
                }
            }
        };
        let (moov, frontier_pos) = moov;
        let (info, trex) = parse_moov(&moov)?;
        let mut r = FragmentReader {
            src,
            info,
            trex,
            index: Vec::new(),
            frontier_pos,
            frontier_time: None,
            cur: None,
            next_packet: 0,
            next_fragment: 0,
            progressive: false,
        };
        if let Some(f) = parse_progressive(&moov, r.info.track_id)? {
            r.index.push(f.entry);
            r.cur = Some((0, f));
            r.next_fragment = 1;
            r.progressive = true;
        }
        Ok(r)
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    /// The fragments seen so far.
    pub fn index(&self) -> &[FragmentEntry] {
        &self.index
    }

    pub fn into_inner(self) -> R {
        self.src
    }

    /// The next packet, or `None` after the last fragment.
    pub fn next_packet(&mut self) -> Result<Option<Packet>, ReadError> {
        loop {
            if let Some((_, f)) = &self.cur
                && let Some(loc) = f.packets.get(self.next_packet).copied()
            {
                self.next_packet += 1;
                return self.read_packet(loc).map(Some);
            }
            if !self.load_fragment(self.next_fragment)? {
                return Ok(None);
            }
            self.next_fragment += 1;
        }
    }

    /// Positions so the next packet is the one that holds media frame `target` (the first packet when `target` is before
    /// the media) and returns that packet's start frame. ALAC packets are independent, so any packet is a valid place to
    /// start decoding. A target after the last fragment is [`ReadError::SeekPastEnd`].
    pub fn seek_to_frame(&mut self, target: u64) -> Result<u64, ReadError> {
        // Extend the index until it covers the target or the file ends.
        while self.index.last().is_none_or(|l| target >= l.start + l.frames) {
            if !self.discover()? {
                let end = self.index.last().map_or(0, |l| l.start + l.frames);
                return Err(ReadError::SeekPastEnd { target, end });
            }
        }
        let i = self.index.partition_point(|e| e.start + e.frames <= target);
        let i = i.min(self.index.len() - 1);
        if !self.progressive {
            self.cur = None;
        }
        if !self.load_fragment(i)? {
            return Err(ReadError::Malformed("indexed fragment vanished".into()));
        }
        let Some((_, f)) = &self.cur else {
            return Err(ReadError::Malformed("no fragment loaded".into()));
        };
        let j = f.packets.partition_point(|p| p.start + u64::from(p.frames) <= target);
        let j = j.min(f.packets.len().saturating_sub(1));
        let Some(p) = f.packets.get(j) else {
            return Err(ReadError::Malformed("empty fragment".into()));
        };
        let start = p.start;
        self.next_packet = j;
        self.next_fragment = i + 1;
        Ok(start)
    }

    /// Loads fragment `i` into `cur`: from the index when known, else the next one found in the file. `false` at the end
    /// of the file.
    fn load_fragment(&mut self, i: usize) -> Result<bool, ReadError> {
        if self.progressive {
            self.next_packet = 0;
            return Ok(i == 0);
        }
        while i >= self.index.len() {
            if !self.discover()? {
                return Ok(false);
            }
        }
        let entry = self.index[i];
        let expected = Some(entry.start);
        let f = self.parse_fragment_at(entry.moof_offset, expected)?;
        match f {
            Some(f) => {
                self.cur = Some((i, f));
                self.next_packet = 0;
                Ok(true)
            }
            None => Err(ReadError::Malformed(
                "indexed fragment is no longer a fragment of this track".into(),
            )),
        }
    }

    /// Finds the next fragment of this track after the frontier and appends it to the index. `false` at the end.
    fn discover(&mut self) -> Result<bool, ReadError> {
        if self.progressive {
            return Ok(false);
        }
        let mut pos = self.frontier_pos;
        loop {
            let Some(h) = read_head(&mut self.src, pos)? else {
                self.frontier_pos = pos;
                return Ok(false);
            };
            let Some(size) = h.size else {
                // Only an `mdat` may run to the end of the file, and nothing follows it.
                self.frontier_pos = pos;
                if &h.name == b"mdat" {
                    return Ok(false);
                }
                return Err(ReadError::Malformed(format!(
                    "open-ended {} box",
                    String::from_utf8_lossy(&h.name)
                )));
            };
            if &h.name == b"moof" {
                let expected = self.frontier_time;
                match self.parse_fragment_at(pos, expected)? {
                    Some(f) => {
                        self.frontier_pos = f.moof_end;
                        self.frontier_time = Some(f.entry.start + f.entry.frames);
                        self.index.push(f.entry);
                        return Ok(true);
                    }
                    None => pos += size, // a fragment of some other track
                }
            } else {
                pos = pos
                    .checked_add(size)
                    .ok_or(ReadError::Malformed("box size overflows".into()))?;
            }
        }
    }

    /// Parses the `moof` at `pos`. `expected` is the media frame its samples must start at when known. `None` when it has
    /// no `traf` for this track.
    fn parse_fragment_at(&mut self, pos: u64, expected: Option<u64>) -> Result<Option<ParsedFragment>, ReadError> {
        let h = read_head(&mut self.src, pos)?.ok_or(ReadError::Truncated)?;
        let size = h.size.ok_or(ReadError::Malformed("open-ended moof".into()))?;
        let bytes = read_box_bytes(&mut self.src, pos, size)?;
        let b = adam_mp4::decode_box(pos, &mut std::io::Cursor::new(bytes))?;
        let Mp4Box::Moof(moof) = b else {
            return Err(ReadError::Malformed("moof did not decode as a moof".into()));
        };
        parse_moof(&moof, pos, size, self.info.track_id, self.trex, expected)
    }

    fn read_packet(&mut self, loc: PacketLoc) -> Result<Packet, ReadError> {
        self.src.seek(SeekFrom::Start(loc.offset))?;
        let mut data = vec![0u8; loc.size as usize];
        self.src.read_exact(&mut data)?;
        Ok(Packet {
            start: loc.start,
            frames: loc.frames,
            data,
        })
    }
}

fn parse_moof(
    moof: &Moof,
    moof_offset: u64,
    moof_size: u64,
    track_id: u32,
    trex: TrexDefaults,
    expected: Option<u64>,
) -> Result<Option<ParsedFragment>, ReadError> {
    let mut packets: Vec<PacketLoc> = Vec::new();
    let mut seen = false;
    let mut start_of_fragment = None;
    let mut time = expected;
    for traf in moof.trafs() {
        let Some(tfhd) = traf.tfhd() else {
            return Err(ReadError::Malformed("traf without tfhd".into()));
        };
        if tfhd.track_id != track_id {
            continue;
        }
        seen = true;
        if let Some(tfdt) = traf.tfdt() {
            let found = tfdt.base_media_decode_time();
            if let Some(exp) = time
                && exp != found
            {
                return Err(ReadError::TfdtMismatch { expected: exp, found });
            }
            time = Some(found);
        }
        let mut t = time.ok_or(ReadError::Malformed("first fragment has no tfdt".into()))?;
        start_of_fragment.get_or_insert(t);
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
                    .ok_or(ReadError::Malformed("data offset out of range".into()))?;
            }
            for s in &trun.samples {
                let dur = if trun.has_sample_duration() {
                    s.dur
                } else if tfhd.has_default_sample_duration() {
                    tfhd.default_sample_duration
                } else if trex.duration != 0 {
                    trex.duration
                } else {
                    return Err(ReadError::Malformed(
                        "sample has no duration (trun, tfhd and trex all lack one)".into(),
                    ));
                };
                let size = if trun.has_sample_size() {
                    s.size
                } else if tfhd.has_default_sample_size() {
                    tfhd.default_sample_size
                } else if trex.size != 0 {
                    trex.size
                } else {
                    return Err(ReadError::Malformed(
                        "sample has no size (trun, tfhd and trex all lack one)".into(),
                    ));
                };
                if dur == 0 {
                    return Err(ReadError::Malformed("sample of zero duration".into()));
                }
                if size == 0 || size > MAX_PACKET_BYTES {
                    return Err(ReadError::Malformed(format!("sample of {size} bytes")));
                }
                packets.push(PacketLoc {
                    offset: cursor,
                    size,
                    start: t,
                    frames: dur,
                });
                cursor = cursor
                    .checked_add(u64::from(size))
                    .ok_or(ReadError::Malformed("sample offset overflows".into()))?;
                t = t
                    .checked_add(u64::from(dur))
                    .ok_or(ReadError::Malformed("media time overflows".into()))?;
            }
        }
        time = Some(t);
    }
    if !seen {
        return Ok(None);
    }
    let start = start_of_fragment.unwrap_or(0);
    let end = time.unwrap_or(start);
    Ok(Some(ParsedFragment {
        entry: FragmentEntry {
            moof_offset,
            start,
            frames: end - start,
            packets: packets.len() as u32,
        },
        moof_end: moof_offset + moof_size,
        packets,
    }))
}

/// The packets of a progressive file, from the track's sample tables: `stsz` sizes, `stts` durations, and `stsc` with
/// `stco`/`co64` for where each chunk starts. `None` when the track has no samples in its tables (a fragmented file).
fn parse_progressive(moov: &Moov, track_id: u32) -> Result<Option<ParsedFragment>, ReadError> {
    let Some(stbl) = moov
        .traks()
        .find(|t| t.tkhd().is_some_and(|h| h.track_id == track_id))
        .and_then(|t| t.mdia())
        .and_then(|m| m.minf())
        .and_then(|m| m.stbl())
    else {
        return Ok(None);
    };
    let mut stsz = None;
    let mut stsc = None;
    let mut offsets: Option<Vec<u64>> = None;
    for b in &stbl.children {
        match b {
            Mp4Box::Stsz(z) => stsz = Some(z),
            Mp4Box::Stsc(c) => stsc = Some(c),
            Mp4Box::Stco(c) => offsets = Some(c.chunk_offset.iter().map(|&o| u64::from(o)).collect()),
            Mp4Box::Co64(c) => offsets = Some(c.chunk_offset.clone()),
            _ => {}
        }
    }
    let Some(stsz) = stsz else { return Ok(None) };
    let count = stsz.sample_number as usize;
    if count == 0 {
        return Ok(None);
    }
    let bad = |m: &str| ReadError::Malformed(format!("progressive file: {m}"));
    let stts = stbl.stts().ok_or_else(|| bad("no stts"))?;
    let stsc = stsc.ok_or_else(|| bad("no stsc"))?;
    let offsets = offsets.ok_or_else(|| bad("no stco or co64"))?;
    // What the file can hold is bounded by its tables, not by the count it states: refuse a count the chunk tables
    // cannot reach, or one no real file has, before anything is allocated for it.
    if count > MAX_PROGRESSIVE_PACKETS {
        return Err(bad(&format!("{count} samples is more than a file can hold")));
    }
    let reachable = offsets
        .iter()
        .enumerate()
        .map(|(ci, _)| {
            let chunk_no = ci as u32 + 1;
            stsc.entries
                .iter()
                .rev()
                .find(|(first, _)| *first <= chunk_no)
                .map_or(0, |(_, n)| *n as usize)
        })
        .fold(0usize, usize::saturating_add);
    if reachable < count {
        return Err(bad(&format!(
            "the chunks hold at most {reachable} samples, stsz says {count}"
        )));
    }
    let size_of = |i: usize| -> Result<u32, ReadError> {
        let s = if stsz.sample_uniform_size > 0 {
            stsz.sample_uniform_size
        } else {
            *stsz
                .sample_size
                .get(i)
                .ok_or_else(|| bad("stsz shorter than its count"))?
        };
        if s == 0 || s > MAX_PACKET_BYTES {
            return Err(bad(&format!("sample of {s} bytes")));
        }
        Ok(s)
    };
    // Durations: the stts runs expanded lazily.
    let mut runs = stts.sample_count.iter().zip(&stts.sample_time_delta);
    let (mut run_left, mut run_delta) = (0u32, 0u32);
    let mut next_duration = || -> Result<u32, ReadError> {
        while run_left == 0 {
            let (&c, &d) = runs.next().ok_or_else(|| bad("stts has fewer samples than stsz"))?;
            (run_left, run_delta) = (c, d);
        }
        run_left -= 1;
        if run_delta == 0 {
            return Err(bad("sample of zero duration"));
        }
        Ok(run_delta)
    };
    let mut packets = Vec::with_capacity(count);
    let (mut sample, mut time) = (0usize, 0u64);
    'chunks: for (ci, &chunk_off) in offsets.iter().enumerate() {
        let chunk_no = ci as u32 + 1;
        let per_chunk = stsc
            .entries
            .iter()
            .rev()
            .find(|(first, _)| *first <= chunk_no)
            .map(|(_, n)| *n)
            .ok_or_else(|| bad("stsc does not cover the first chunk"))?;
        let mut off = chunk_off;
        for _ in 0..per_chunk {
            if sample == count {
                break 'chunks;
            }
            let size = size_of(sample)?;
            let frames = next_duration()?;
            packets.push(PacketLoc {
                offset: off,
                size,
                start: time,
                frames,
            });
            off = off
                .checked_add(u64::from(size))
                .ok_or_else(|| bad("offset overflows"))?;
            time = time
                .checked_add(u64::from(frames))
                .ok_or_else(|| bad("media time overflows"))?;
            sample += 1;
        }
    }
    if sample != count {
        return Err(bad(&format!("the chunks hold {sample} samples, stsz says {count}")));
    }
    Ok(Some(ParsedFragment {
        entry: FragmentEntry {
            moof_offset: 0,
            start: 0,
            frames: time,
            packets: count as u32,
        },
        moof_end: 0,
        packets,
    }))
}

fn parse_moov(moov: &Moov) -> Result<(StreamInfo, TrexDefaults), ReadError> {
    let movie_timescale = moov.mvhd().map_or(0, |m| m.timescale);
    let mut first_other = None;
    for trak in moov.traks() {
        let tkhd = trak.tkhd().ok_or(ReadError::Malformed("trak without tkhd".into()))?;
        let mdia = trak.mdia().ok_or(ReadError::Malformed("trak without mdia".into()))?;
        let media_timescale = mdia
            .mdhd()
            .ok_or(ReadError::Malformed("mdia without mdhd".into()))?
            .timescale;
        let stsd = mdia
            .minf()
            .and_then(|m| m.stbl())
            .and_then(|s| s.stsd())
            .ok_or(ReadError::Malformed("trak without stsd".into()))?;
        let entry = stsd.children.first().ok_or(ReadError::Malformed("empty stsd".into()))?;
        let (name, payload): (String, &[u8]) = match entry {
            Mp4Box::Unknown(u) => (u.name.to_string(), &u.payload),
            Mp4Box::Audio(a) => (a.name.to_string(), &[]),
            other => (other.typ().to_string(), &[]),
        };
        if name != "alac" {
            first_other.get_or_insert(name);
            continue;
        }
        let (cookie, entry_channels, entry_rate) = parse_alac_entry(payload)?;
        if u16::from(cookie.num_channels) != entry_channels {
            return Err(ReadError::Malformed(format!(
                "sample entry says {entry_channels} channels, the cookie {}",
                cookie.num_channels
            )));
        }
        // The entry's rate field is 16 bits wide: for a rate that does not fit, writers put whatever they like there (FFmpeg
        // writes half of 96 kHz), and the cookie, which holds the real rate, decides.
        if cookie.sample_rate <= 0xffff && entry_rate != 0 && entry_rate != cookie.sample_rate as u16 {
            return Err(ReadError::Malformed(format!(
                "sample entry rate {entry_rate} does not match the cookie's {}",
                cookie.sample_rate
            )));
        }
        if media_timescale != cookie.sample_rate {
            return Err(ReadError::NotCacheFormat(format!(
                "media timescale {media_timescale} is not the sample rate {}",
                cookie.sample_rate
            )));
        }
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
            .map_or(Trim::NONE, |l| Trim::from_elst(l, movie_timescale, media_timescale));
        let trex = moov
            .mvex()
            .and_then(|m| m.get_trex(tkhd.track_id))
            .map(|t| TrexDefaults {
                duration: t.default_sample_duration,
                size: t.default_sample_size,
            })
            .unwrap_or_default();
        return Ok((
            StreamInfo {
                track_id: tkhd.track_id,
                sample_rate: cookie.sample_rate,
                channels: u16::from(cookie.num_channels),
                bit_depth: cookie.bit_depth,
                frame_length: cookie.frame_length,
                cookie,
                trim,
            },
            trex,
        ));
    }
    Err(ReadError::NotCacheFormat(match first_other {
        Some(n) => format!("sample entry {n:?}, not a bare alac entry"),
        None => "no track".into(),
    }))
}

/// The `alac` sample entry's payload: 28 fixed bytes, then child boxes (`alac` cookie box, optional `chan`). Returns the
/// cookie, the entry's own channel count and the low 16 bits of its rate.
fn parse_alac_entry(p: &[u8]) -> Result<(AlacCookie, u16, u16), ReadError> {
    if p.len() < 28 {
        return Err(ReadError::Malformed(
            "alac sample entry shorter than its fixed fields".into(),
        ));
    }
    let version = u16::from_be_bytes([p[8], p[9]]);
    if version != 0 {
        return Err(ReadError::NotCacheFormat(format!(
            "sound description version {version}"
        )));
    }
    let channels = u16::from_be_bytes([p[16], p[17]]);
    let rate = u16::from_be_bytes([p[24], p[25]]);
    let mut cookie = None;
    let mut tag = None;
    let mut rest = &p[28..];
    while rest.len() >= 8 {
        let size = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        if size < 8 || size > rest.len() {
            return Err(ReadError::Malformed(
                "child box of the alac entry has a bad size".into(),
            ));
        }
        let body = &rest[8..size];
        match &rest[4..8] {
            // version/flags, then the 24 cookie bytes
            b"alac" if body.len() == 4 + crate::cookie::COOKIE_LEN => {
                cookie = Some(AlacCookie::parse(&body[4..])?);
            }
            // version/flags, layout tag, bitmap, description count
            b"chan" if body.len() >= 8 => tag = Some(u32::from_be_bytes([body[4], body[5], body[6], body[7]])),
            _ => {}
        }
        rest = &rest[size..];
    }
    let mut cookie = cookie.ok_or(ReadError::Malformed("alac entry has no cookie box".into()))?;
    if let Some(t) = tag {
        cookie = cookie.with_layout_tag(t);
    }
    Ok((cookie, channels, rate))
}

/// The header of the box at `pos`; `None` when the data ends exactly there.
fn read_head<R: Read + Seek>(src: &mut R, pos: u64) -> Result<Option<BoxHead>, ReadError> {
    src.seek(SeekFrom::Start(pos))?;
    let mut b = [0u8; 8];
    let n = read_up_to(src, &mut b)?;
    if n == 0 {
        return Ok(None);
    }
    if n < 8 {
        return Err(ReadError::Truncated);
    }
    let size32 = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    let name = [b[4], b[5], b[6], b[7]];
    let (size, hdrlen) = match size32 {
        0 => (None, 8),
        1 => {
            let mut big = [0u8; 8];
            src.read_exact(&mut big)?;
            (Some(u64::from_be_bytes(big)), 16)
        }
        n => (Some(u64::from(n)), 8),
    };
    if let Some(s) = size
        && s < hdrlen
    {
        return Err(ReadError::Malformed(format!(
            "box of size {s} is smaller than its header"
        )));
    }
    Ok(Some(BoxHead { name, size }))
}

fn read_up_to<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<usize, ReadError> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(ReadError::Io(e)),
        }
    }
    Ok(n)
}

fn read_box_bytes<R: Read + Seek>(src: &mut R, pos: u64, size: u64) -> Result<Vec<u8>, ReadError> {
    if size > MAX_BOX_BYTES {
        return Err(ReadError::Malformed(format!(
            "box of {size} bytes is over the {MAX_BOX_BYTES} byte limit"
        )));
    }
    src.seek(SeekFrom::Start(pos))?;
    let mut v = vec![0u8; size as usize];
    src.read_exact(&mut v)?;
    Ok(v)
}
