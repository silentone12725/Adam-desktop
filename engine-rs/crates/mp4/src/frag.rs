//! The boxes of a media fragment: `moof` with `mfhd` and `traf` (`tfhd`, `tfdt`, `trun`, and the encryption
//! boxes), `mdat`, and `Fragment`, which holds them together.

use crate::crypto::within;
use crate::framing::{Error, Fourcc, Header, encode_header, msg};
use crate::init::{Trex, container_size, decode_children};
use crate::sr::Sr;
use crate::{BOX_HEADER_SIZE, Box, Mdat, Pssh};

const FLAGS_MASK: u32 = 0x00ff_ffff;

fn vf(version: u8, flags: u32) -> [u8; 4] {
    (u32::from(version) << 24).wrapping_add(flags).to_be_bytes()
}

// ── mfhd, tfdt, tfhd ────────────────────────────────────────────────────────────────────────

/// `mfhd`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mfhd {
    pub version: u8,
    pub flags: u32,
    pub sequence_number: u32,
}

impl Mfhd {
    /// `CreateMfhd`.
    pub fn create(sequence_number: u32) -> Mfhd {
        Mfhd {
            version: 0,
            flags: 0,
            sequence_number,
        }
    }

    pub(crate) fn decode(sr: &mut Sr) -> Result<Mfhd, Error> {
        let v = sr.u32();
        let b = Mfhd {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            sequence_number: sr.u32(),
        };
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + 8
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"mfhd"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend(self.sequence_number.to_be_bytes());
        within(self.size(), t, out)
    }
}

/// `tfdt`: the decode time of the fragment's first sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tfdt {
    pub version: u8,
    pub flags: u32,
    base_media_decode_time: u64,
}

impl Tfdt {
    /// `CreateTfdt`: version 1 when the time does not fit 32 bits.
    pub fn create(base_media_decode_time: u64) -> Tfdt {
        Tfdt {
            version: u8::from(base_media_decode_time >= 1 << 32),
            flags: 0,
            base_media_decode_time,
        }
    }

    pub fn base_media_decode_time(&self) -> u64 {
        self.base_media_decode_time
    }

    /// `SetBaseMediaDecodeTime`: also moves the version to what the value needs.
    pub fn set_base_media_decode_time(&mut self, t: u64) {
        self.version = u8::from(t >= 1 << 32);
        self.base_media_decode_time = t;
    }

    pub(crate) fn decode(sr: &mut Sr) -> Result<Tfdt, Error> {
        let v = sr.u32();
        let version = (v >> 24) as u8;
        let base = if version == 0 { u64::from(sr.u32()) } else { sr.u64() };
        sr.finish()?;
        Ok(Tfdt {
            version,
            flags: v & FLAGS_MASK,
            base_media_decode_time: base,
        })
    }

    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + 8 + 4 * u64::from(self.version)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"tfdt"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        if self.version == 0 {
            t.extend((self.base_media_decode_time as u32).to_be_bytes());
        } else {
            t.extend(self.base_media_decode_time.to_be_bytes());
        }
        within(self.size(), t, out)
    }
}

pub const TFHD_BASE_DATA_OFFSET_PRESENT: u32 = 0x000001;
pub const TFHD_SAMPLE_DESCRIPTION_INDEX_PRESENT: u32 = 0x000002;
pub const TFHD_DEFAULT_SAMPLE_DURATION_PRESENT: u32 = 0x000008;
pub const TFHD_DEFAULT_SAMPLE_SIZE_PRESENT: u32 = 0x000010;
pub const TFHD_DEFAULT_SAMPLE_FLAGS_PRESENT: u32 = 0x000020;
pub const TFHD_DEFAULT_BASE_IS_MOOF: u32 = 0x020000;

/// `tfhd`: the defaults of a track fragment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tfhd {
    pub version: u8,
    pub flags: u32,
    pub track_id: u32,
    pub base_data_offset: u64,
    pub sample_description_index: u32,
    pub default_sample_duration: u32,
    pub default_sample_size: u32,
    pub default_sample_flags: u32,
}

impl Tfhd {
    /// `CreateTfhd`.
    pub fn create(track_id: u32) -> Tfhd {
        Tfhd {
            version: 0,
            flags: TFHD_DEFAULT_BASE_IS_MOOF,
            track_id,
            base_data_offset: 0,
            sample_description_index: 1,
            default_sample_duration: 0,
            default_sample_size: 0,
            default_sample_flags: 0,
        }
    }

    pub fn has_base_data_offset(&self) -> bool {
        self.flags & TFHD_BASE_DATA_OFFSET_PRESENT != 0
    }

    pub fn has_sample_description_index(&self) -> bool {
        self.flags & TFHD_SAMPLE_DESCRIPTION_INDEX_PRESENT != 0
    }

    pub fn has_default_sample_duration(&self) -> bool {
        self.flags & TFHD_DEFAULT_SAMPLE_DURATION_PRESENT != 0
    }

    pub fn has_default_sample_size(&self) -> bool {
        self.flags & TFHD_DEFAULT_SAMPLE_SIZE_PRESENT != 0
    }

    pub fn has_default_sample_flags(&self) -> bool {
        self.flags & TFHD_DEFAULT_SAMPLE_FLAGS_PRESENT != 0
    }

    pub fn default_base_is_moof(&self) -> bool {
        self.flags & TFHD_DEFAULT_BASE_IS_MOOF != 0
    }

    pub(crate) fn decode(sr: &mut Sr) -> Result<Tfhd, Error> {
        let v = sr.u32();
        let mut t = Tfhd {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            track_id: sr.u32(),
            base_data_offset: 0,
            sample_description_index: 0,
            default_sample_duration: 0,
            default_sample_size: 0,
            default_sample_flags: 0,
        };
        if t.has_base_data_offset() {
            t.base_data_offset = sr.u64();
        }
        if t.has_sample_description_index() {
            t.sample_description_index = sr.u32();
        }
        if t.has_default_sample_duration() {
            t.default_sample_duration = sr.u32();
        }
        if t.has_default_sample_size() {
            t.default_sample_size = sr.u32();
        }
        if t.has_default_sample_flags() {
            t.default_sample_flags = sr.u32();
        }
        sr.finish()?;
        Ok(t)
    }

    pub fn size(&self) -> u64 {
        let mut s = BOX_HEADER_SIZE + 8;
        if self.has_base_data_offset() {
            s += 8;
        }
        for present in [
            self.has_sample_description_index(),
            self.has_default_sample_duration(),
            self.has_default_sample_size(),
            self.has_default_sample_flags(),
        ] {
            if present {
                s += 4;
            }
        }
        s
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"tfhd"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend(self.track_id.to_be_bytes());
        if self.has_base_data_offset() {
            t.extend(self.base_data_offset.to_be_bytes());
        }
        if self.has_sample_description_index() {
            t.extend(self.sample_description_index.to_be_bytes());
        }
        if self.has_default_sample_duration() {
            t.extend(self.default_sample_duration.to_be_bytes());
        }
        if self.has_default_sample_size() {
            t.extend(self.default_sample_size.to_be_bytes());
        }
        if self.has_default_sample_flags() {
            t.extend(self.default_sample_flags.to_be_bytes());
        }
        within(self.size(), t, out)
    }
}

// ── trun ────────────────────────────────────────────────────────────────────────────────────

pub const TRUN_DATA_OFFSET_PRESENT: u32 = 0x01;
pub const TRUN_FIRST_SAMPLE_FLAGS_PRESENT: u32 = 0x04;
pub const TRUN_SAMPLE_DURATION_PRESENT: u32 = 0x100;
pub const TRUN_SAMPLE_SIZE_PRESENT: u32 = 0x200;
pub const TRUN_SAMPLE_FLAGS_PRESENT: u32 = 0x400;
pub const TRUN_SAMPLE_COMPOSITION_TIME_OFFSET_PRESENT: u32 = 0x800;

/// `SyncSampleFlags`.
pub const SYNC_SAMPLE_FLAGS: u32 = 0x0200_0000;

/// One sample's description in a `trun`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sample {
    pub flags: u32,
    pub dur: u32,
    pub size: u32,
    pub composition_time_offset: i32,
}

/// A sample with its decode time and where its bytes are in the fragment's `mdat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullSample {
    pub sample: Sample,
    pub decode_time: u64,
    /// The byte range of the sample's data in the `mdat`'s payload.
    pub data: std::ops::Range<usize>,
}

/// `trun`: the samples of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trun {
    pub version: u8,
    pub flags: u32,
    pub data_offset: i32,
    first_sample_flags: u32,
    pub samples: Vec<Sample>,
    write_order_nr: u32,
}

impl Trun {
    /// `CreateTrun`.
    pub fn create(write_order_nr: u32) -> Trun {
        Trun {
            version: 1,
            flags: 0xf01,
            data_offset: 0,
            first_sample_flags: 0,
            samples: Vec::new(),
            write_order_nr,
        }
    }

    pub fn has_data_offset(&self) -> bool {
        self.flags & TRUN_DATA_OFFSET_PRESENT != 0
    }

    pub fn has_first_sample_flags(&self) -> bool {
        self.flags & TRUN_FIRST_SAMPLE_FLAGS_PRESENT != 0
    }

    pub fn has_sample_duration(&self) -> bool {
        self.flags & TRUN_SAMPLE_DURATION_PRESENT != 0
    }

    pub fn has_sample_size(&self) -> bool {
        self.flags & TRUN_SAMPLE_SIZE_PRESENT != 0
    }

    pub fn has_sample_flags(&self) -> bool {
        self.flags & TRUN_SAMPLE_FLAGS_PRESENT != 0
    }

    pub fn has_sample_composition_time_offset(&self) -> bool {
        self.flags & TRUN_SAMPLE_COMPOSITION_TIME_OFFSET_PRESENT != 0
    }

    /// `Duration`: the decode time the run covers, from its per-sample durations or, when it has none, the default
    /// times the sample count.
    pub fn duration(&self, default_sample_duration: u32) -> u64 {
        if !self.has_sample_duration() {
            return u64::from(default_sample_duration) * u64::from(self.sample_count());
        }
        self.samples.iter().map(|s| u64::from(s.dur)).sum()
    }

    pub fn sample_count(&self) -> u32 {
        self.samples.len() as u32
    }

    pub fn first_sample_flags(&self) -> (u32, bool) {
        (self.first_sample_flags, self.has_first_sample_flags())
    }

    fn expected_size(&self, sample_count: u32) -> u64 {
        let mut s = BOX_HEADER_SIZE + 8;
        if self.has_data_offset() {
            s += 4;
        }
        if self.has_first_sample_flags() {
            s += 4;
        }
        let per_sample = 4 * [
            self.has_sample_duration(),
            self.has_sample_size(),
            self.has_sample_flags(),
            self.has_sample_composition_time_offset(),
        ]
        .iter()
        .filter(|b| **b)
        .count() as u64;
        s + u64::from(sample_count) * per_sample
    }

    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Trun, Error> {
        let v = sr.u32();
        let sample_count = sr.u32();
        let mut t = Trun {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            data_offset: 0,
            first_sample_flags: 0,
            samples: Vec::new(),
            write_order_nr: 0,
        };
        if h.size != t.expected_size(sample_count) {
            return msg(format!(
                "trun: expected size {}, got {}",
                t.expected_size(sample_count),
                h.size
            ));
        }
        if sample_count > 1024
            && !t.has_sample_duration()
            && !t.has_sample_size()
            && !t.has_sample_flags()
            && !t.has_sample_composition_time_offset()
        {
            return msg(format!(
                "trun: sampleCount {sample_count} is big but no sample data present"
            ));
        }
        if t.has_data_offset() {
            t.data_offset = sr.i32();
        }
        if t.has_first_sample_flags() {
            t.first_sample_flags = sr.u32();
        }
        t.samples.reserve(sample_count.min(1 << 16) as usize);
        for i in 0..sample_count {
            let (mut dur, mut size, mut flags, mut cto) = (0, 0, 0, 0);
            if t.has_sample_duration() {
                dur = sr.u32();
            }
            if t.has_sample_size() {
                size = sr.u32();
            }
            if t.has_sample_flags() {
                flags = sr.u32();
            } else if t.has_first_sample_flags() && i == 0 {
                flags = t.first_sample_flags;
            }
            if t.has_sample_composition_time_offset() {
                cto = sr.i32();
            }
            t.samples.push(Sample {
                flags,
                dur,
                size,
                composition_time_offset: cto,
            });
        }
        sr.finish()?;
        Ok(t)
    }

    pub fn size(&self) -> u64 {
        self.expected_size(self.sample_count())
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"trun"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend(self.sample_count().to_be_bytes());
        if self.has_data_offset() {
            if self.data_offset == 0 {
                // The fork panics here.
                return msg("trun data offset not set");
            }
            t.extend(self.data_offset.to_be_bytes());
        }
        if self.has_first_sample_flags() {
            t.extend(self.first_sample_flags.to_be_bytes());
        }
        for s in &self.samples {
            if self.has_sample_duration() {
                t.extend(s.dur.to_be_bytes());
            }
            if self.has_sample_size() {
                t.extend(s.size.to_be_bytes());
            }
            if self.has_sample_flags() {
                t.extend(s.flags.to_be_bytes());
            }
            if self.has_sample_composition_time_offset() {
                t.extend(s.composition_time_offset.to_be_bytes());
            }
        }
        within(self.size(), t, out)
    }

    /// `AddSampleDefaultValues`: fills what the samples do not carry from the `tfhd` and `trex` defaults, and
    /// returns the run's total duration.
    pub fn add_sample_default_values(&mut self, tfhd: &Tfhd, trex: Option<&Trex>) -> u64 {
        let pick =
            |has: bool, from_tfhd: u32, from_trex: Option<u32>| if has { from_tfhd } else { from_trex.unwrap_or(0) };
        let default_dur = pick(
            tfhd.has_default_sample_duration(),
            tfhd.default_sample_duration,
            trex.map(|t| t.default_sample_duration),
        );
        let default_size = pick(
            tfhd.has_default_sample_size(),
            tfhd.default_sample_size,
            trex.map(|t| t.default_sample_size),
        );
        let default_flags = pick(
            tfhd.has_default_sample_flags(),
            tfhd.default_sample_flags,
            trex.map(|t| t.default_sample_flags),
        );
        let (has_dur, has_size, has_flags, has_first) = (
            self.has_sample_duration(),
            self.has_sample_size(),
            self.has_sample_flags(),
            self.has_first_sample_flags(),
        );
        let mut total = 0u64;
        for (i, s) in self.samples.iter_mut().enumerate() {
            if !has_dur {
                s.dur = default_dur;
            }
            total += u64::from(s.dur);
            if !has_size {
                s.size = default_size;
            }
            if !has_flags && (i > 0 || !has_first) {
                s.flags = default_flags;
            }
        }
        total
    }

    /// `SizeOfData`.
    pub fn size_of_data(&self) -> u64 {
        self.samples.iter().map(|s| u64::from(s.size)).sum()
    }
}

// ── traf, moof ──────────────────────────────────────────────────────────────────────────────

/// `traf`: a track fragment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Traf {
    pub children: Vec<Box>,
}

macro_rules! last_child {
    ($name:ident, $name_mut:ident, $variant:ident, $ty:ty) => {
        pub fn $name(&self) -> Option<&$ty> {
            self.children
                .iter()
                .rev()
                .find_map(|b| if let Box::$variant(t) = b { Some(t) } else { None })
        }

        pub fn $name_mut(&mut self) -> Option<&mut $ty> {
            self.children
                .iter_mut()
                .rev()
                .find_map(|b| if let Box::$variant(t) = b { Some(t) } else { None })
        }
    };
}

impl Traf {
    last_child!(tfhd, tfhd_mut, Tfhd, Tfhd);
    last_child!(tfdt, tfdt_mut, Tfdt, Tfdt);
    last_child!(senc, senc_mut, Senc, crate::Senc);

    /// Every `trun`, in order.
    pub fn truns(&self) -> impl Iterator<Item = &Trun> {
        self.children
            .iter()
            .filter_map(|b| if let Box::Trun(t) = b { Some(t) } else { None })
    }

    pub fn truns_mut(&mut self) -> impl Iterator<Item = &mut Trun> {
        self.children
            .iter_mut()
            .filter_map(|b| if let Box::Trun(t) = b { Some(t) } else { None })
    }

    /// `ContainsSencBox`: whether there is a `senc`, and whether the first one has been parsed.
    pub fn contains_senc_box(&self) -> (bool, bool) {
        for c in &self.children {
            if let Box::Senc(s) = c {
                return (true, !s.read_but_not_parsed());
            }
        }
        (false, false)
    }

    /// `RemoveEncryptionBoxes`: drops `saiz`, `saio`, `senc` and the `seig`/`seam` sample groups; returns the
    /// bytes that took out.
    pub fn remove_encryption_boxes(&mut self) -> u64 {
        let mut removed = 0;
        let mut kept = Vec::with_capacity(self.children.len());
        for c in std::mem::take(&mut self.children) {
            let drop = match &c {
                Box::Saiz(_) | Box::Saio(_) | Box::Senc(_) => true,
                Box::Sbgp(b) => matches!(&b.grouping_type.0, b"seig" | b"seam"),
                Box::Sgpd(b) => matches!(&b.grouping_type.0, b"seig" | b"seam"),
                _ => false,
            };
            if drop {
                removed += c.size();
            } else {
                kept.push(c);
            }
        }
        self.children = kept;
        removed
    }

    pub fn size(&self) -> u64 {
        container_size(&self.children)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(Fourcc(*b"traf"), self.size(), out)?;
        for c in &self.children {
            c.encode(out)?;
        }
        Ok(())
    }

    pub(crate) fn decode(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<Traf, Error> {
        Ok(Traf {
            children: decode_children(start_pos + 8, start_pos + h.size, sr)?,
        })
    }
}

/// `moof`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Moof {
    pub children: Vec<Box>,
    pub start_pos: u64,
}

impl Moof {
    last_child!(mfhd, mfhd_mut, Mfhd, Mfhd);

    /// Every `traf`, in order.
    pub fn trafs(&self) -> impl Iterator<Item = &Traf> {
        self.children
            .iter()
            .filter_map(|b| if let Box::Traf(t) = b { Some(t) } else { None })
    }

    pub fn trafs_mut(&mut self) -> impl Iterator<Item = &mut Traf> {
        self.children
            .iter_mut()
            .filter_map(|b| if let Box::Traf(t) = b { Some(t) } else { None })
    }

    /// The first `traf`.
    pub fn traf(&self) -> Option<&Traf> {
        self.trafs().next()
    }

    pub fn traf_mut(&mut self) -> Option<&mut Traf> {
        self.trafs_mut().next()
    }

    /// `RemovePsshs`: the `pssh` children, taken out, and their total size.
    pub fn remove_psshs(&mut self) -> (Vec<Pssh>, u64) {
        let mut out = Vec::new();
        let mut total = 0;
        let mut kept = Vec::with_capacity(self.children.len());
        for c in std::mem::take(&mut self.children) {
            match c {
                Box::Pssh(p) => {
                    total += p.size();
                    out.push(p);
                }
                c => kept.push(c),
            }
        }
        self.children = kept;
        (out, total)
    }

    pub fn size(&self) -> u64 {
        container_size(&self.children)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let Some(traf) = self.traf() else {
            return msg("moof has no traf");
        };
        for trun in traf.truns() {
            if trun.has_data_offset() && trun.data_offset == 0 {
                return msg("dataoffset in trun not set");
            }
        }
        let mut t = Vec::new();
        encode_header(Fourcc(*b"moof"), self.size(), &mut t)?;
        for c in &self.children {
            c.encode(&mut t)?;
        }
        within(self.size(), t, out)
    }

    pub(crate) fn decode(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<Moof, Error> {
        let children = decode_children(start_pos + 8, start_pos + h.size, sr)?;
        sr.finish()?;
        Ok(Moof { children, start_pos })
    }
}

// ── Fragment ────────────────────────────────────────────────────────────────────────────────

/// A fragment: the top-level boxes of one moof/mdat unit, in order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Fragment {
    pub children: Vec<Box>,
    pub start_pos: u64,
}

impl Fragment {
    /// `NewFragment`.
    pub fn new() -> Fragment {
        Fragment::default()
    }

    /// `CreateFragment`: an `mfhd`, one `traf` with a `tfhd`, `tfdt` and `trun`, and an empty `mdat`.
    pub fn create(sequence_number: u32, track_id: u32) -> Fragment {
        let traf = Traf {
            children: vec![
                Box::Tfhd(Tfhd::create(track_id)),
                Box::Tfdt(Tfdt {
                    version: 0,
                    flags: 0,
                    base_media_decode_time: 0,
                }),
                Box::Trun(Trun::create(0)),
            ],
        };
        let moof = Moof {
            children: vec![Box::Mfhd(Mfhd::create(sequence_number)), Box::Traf(traf)],
            start_pos: 0,
        };
        Fragment {
            children: vec![Box::Moof(moof), Box::Mdat(Mdat::new(0, Vec::new()))],
            start_pos: 0,
        }
    }

    pub fn add_child(&mut self, b: Box) {
        self.children.push(b);
    }

    /// The last `moof` (the fork keeps the last it saw).
    pub fn moof(&self) -> Option<&Moof> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Moof(t) = b { Some(t) } else { None })
    }

    pub fn moof_mut(&mut self) -> Option<&mut Moof> {
        self.children
            .iter_mut()
            .rev()
            .find_map(|b| if let Box::Moof(t) = b { Some(t) } else { None })
    }

    pub fn mdat(&self) -> Option<&Mdat> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Mdat(t) = b { Some(t) } else { None })
    }

    pub fn mdat_mut(&mut self) -> Option<&mut Mdat> {
        self.children
            .iter_mut()
            .rev()
            .find_map(|b| if let Box::Mdat(t) = b { Some(t) } else { None })
    }

    pub fn size(&self) -> u64 {
        self.children.iter().map(Box::size).sum()
    }

    /// `AddFullSample`: appends a sample to the first track's first run, with its data.
    pub fn add_full_sample(&mut self, s: Sample, decode_time: u64, data: &[u8]) {
        if let Some(traf) = self.moof_mut().and_then(Moof::traf_mut) {
            if traf.truns().next().is_some_and(|t| t.sample_count() == 0)
                && let Some(tfdt) = traf.tfdt_mut()
            {
                tfdt.set_base_media_decode_time(decode_time);
            }
            if let Some(trun) = traf.truns_mut().next() {
                trun.samples.push(s);
            }
        }
        if let Some(mdat) = self.mdat_mut() {
            mdat.data.extend(data);
        }
    }

    /// `GetFullSamples`: the samples of one track of the fragment (the first track when `trex` is `None`), with
    /// their decode times and where their bytes are in the `mdat`. It fills each run's missing sample fields
    /// from the defaults, which stays in the runs, as in the fork.
    pub fn get_full_samples(&mut self, trex: Option<&Trex>) -> Result<Vec<FullSample>, Error> {
        let mdat_info = self
            .mdat()
            .map(|m| (m.data.len() as u64, m.start_pos + m.header_size(), m.go_cap as u64));
        let Some((mdat_len, mdat_payload_abs, mdat_cap)) = mdat_info else {
            return msg("fragment has no mdat");
        };
        let Some(moof) = self.moof_mut() else {
            return msg("fragment has no moof");
        };
        let moof_start = moof.start_pos;
        let traf = match trex {
            Some(trex) => {
                let mut found = None;
                for t in moof.trafs_mut() {
                    let Some(tfhd) = t.tfhd() else {
                        return msg("traf without tfhd");
                    };
                    if tfhd.track_id == trex.track_id {
                        found = Some(t);
                        break;
                    }
                }
                match found {
                    Some(t) => t,
                    None => return Ok(Vec::new()), // this track may not exist for this fragment
                }
            }
            None => match moof.traf_mut() {
                Some(t) => t,
                None => return msg("moof has no traf"),
            },
        };
        let Some(tfhd) = traf.tfhd().cloned() else {
            return msg("traf without tfhd");
        };
        let mut base_time = traf.tfdt().map_or(0, Tfdt::base_media_decode_time);
        let n_truns = traf.truns().count();
        let mut out = Vec::new();
        // Index the runs so the next one can be read while this one is changed.
        let offsets: Vec<(bool, i32)> = traf.truns().map(|t| (t.has_data_offset(), t.data_offset)).collect();
        for (i, trun) in traf.truns_mut().enumerate() {
            let total_dur = trun.add_sample_default_values(&tfhd, trex);
            if !trun.has_sample_size() && n_truns - i != 1 && trun.has_data_offset() && offsets[i + 1].0 {
                let size = offsets[i + 1]
                    .1
                    .wrapping_sub(trun.data_offset)
                    .checked_div(trun.sample_count() as i32);
                match size {
                    Some(size) => {
                        for s in &mut trun.samples {
                            s.size = size as u32;
                        }
                    }
                    None => return msg("integer divide by zero"),
                }
            }
            let mut base_offset = moof_start;
            if tfhd.has_base_data_offset() {
                base_offset = tfhd.base_data_offset;
            }
            if trun.has_data_offset() {
                base_offset = (i64::from(trun.data_offset).wrapping_add(base_offset as i64)) as u64;
            }
            let offset_in_mdat = if base_offset > 0 {
                let o = base_offset.wrapping_sub(mdat_payload_abs);
                if o > mdat_len {
                    return msg("offset in mdata beyond size");
                }
                o
            } else {
                0
            };
            let mut offset = offset_in_mdat as u32;
            let mut acc = 0u64;
            for s in &trun.samples {
                let end = offset.wrapping_add(s.size);
                if u64::from(end) > mdat_cap || offset > end {
                    return msg("slice bounds out of range");
                }
                out.push(FullSample {
                    sample: *s,
                    decode_time: base_time + acc,
                    data: offset as usize..end as usize,
                });
                acc += u64::from(s.dur);
                offset = end;
            }
            base_time += total_dur;
        }
        Ok(out)
    }

    /// `SetTrunDataOffsets`: a single run's data offset is where the `mdat` payload starts; with several runs and
    /// no write order the offsets are left alone.
    fn set_trun_data_offsets(&mut self) -> Result<(), Error> {
        let Some(moof) = self.moof() else {
            return msg("moof not set in fragment");
        };
        let moof_size = moof.size();
        let mdat_header = self.mdat().map_or(8, Mdat::header_size);
        let mut n = 0;
        let mut write_order_set = false;
        for traf in moof.trafs() {
            for t in traf.truns() {
                n += 1;
                write_order_set |= t.write_order_nr != 0;
            }
        }
        if !write_order_set && n > 1 {
            return Ok(());
        }
        // Order the runs by write order (stable here, where the fork's sort is not: equal numbers only
        // happen for one run per track, which keep their order).
        let mut order: Vec<(u32, usize, usize)> = Vec::new();
        let mut k = 0;
        for (ti, traf) in self.moof().into_iter().flat_map(Moof::trafs).enumerate() {
            for t in traf.truns() {
                order.push((t.write_order_nr, ti, k));
                k += 1;
            }
        }
        order.sort_by_key(|(w, _, k)| (*w, *k));
        let mut data_offset = moof_size + mdat_header;
        let mut sizes: Vec<(usize, u64)> = Vec::new();
        let flat: Vec<u64> = self
            .moof()
            .into_iter()
            .flat_map(Moof::trafs)
            .flat_map(Traf::truns)
            .map(Trun::size_of_data)
            .collect();
        for (_, _, k) in &order {
            sizes.push((*k, data_offset));
            data_offset += flat[*k];
        }
        let moof = self
            .moof_mut()
            .ok_or_else(|| Error::Msg("moof not set in fragment".into()))?;
        let mut idx = 0;
        for traf in moof.trafs_mut() {
            for t in traf.truns_mut() {
                if let Some((_, off)) = sizes.iter().find(|(k, _)| *k == idx) {
                    t.data_offset = *off as i32;
                }
                idx += 1;
            }
        }
        Ok(())
    }

    /// `Encode`: sets the run data offsets, then writes every top-level box.
    pub fn encode(&mut self, out: &mut Vec<u8>) -> Result<(), Error> {
        if self.moof().is_none() {
            return msg("moof not set in fragment");
        }
        if self.moof().and_then(Moof::traf).is_none() {
            return msg("moof has no traf");
        }
        if self.mdat().is_none() {
            return msg("mdat not set in fragment");
        }
        self.set_trun_data_offsets()?;
        for c in &self.children {
            c.encode(out)?;
        }
        Ok(())
    }

    pub fn encode_to_vec(&mut self) -> Result<Vec<u8>, Error> {
        let mut v = Vec::new();
        self.encode(&mut v)?;
        Ok(v)
    }
}
