//! The boxes of an init segment: the fixed-size headers the fork rebuilds on encode, the containers it walks,
//! the sample description, and the segment itself.

use crate::framing::{Error, Fourcc, Header, encode_header, msg};
use crate::sr::Sr;
use crate::{BOX_HEADER_SIZE, Box, Ftyp};

/// `containerSize`: an 8-byte header and the children.
pub(crate) fn container_size(children: &[Box]) -> u64 {
    BOX_HEADER_SIZE + children.iter().map(Box::size).sum::<u64>()
}

fn encode_container(typ: &str, children: &[Box], out: &mut Vec<u8>) -> Result<(), Error> {
    encode_header(
        Fourcc(typ.as_bytes().try_into().unwrap_or(*b"????")),
        container_size(children),
        out,
    )?;
    for c in children {
        c.encode(out)?;
    }
    Ok(())
}

/// `DecodeContainerChildrenSR`: children read one after another from `sr`, which has to account for every byte of
/// the parent, by the sizes the children report.
pub(crate) fn decode_children(start_pos: u64, end_pos: u64, sr: &mut Sr) -> Result<Vec<Box>, Error> {
    let mut children = Vec::new();
    let mut pos = start_pos;
    let init_pos = sr.pos();
    loop {
        if pos > end_pos {
            return msg(format!(
                "non-matching children box sizes, parentSize={}",
                end_pos.wrapping_sub(start_pos)
            ));
        }
        if pos == end_pos {
            return Ok(children);
        }
        let child = crate::decode::decode_box_sr(pos, sr)?;
        pos += child.size();
        let rel = (sr.pos() - init_pos) as u64;
        if pos - start_pos != rel {
            return msg(format!(
                "child {} size mismatch: {} - {rel}",
                child.typ(),
                pos - start_pos
            ));
        }
        children.push(child);
    }
}

fn container_children(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<Vec<Box>, Error> {
    decode_children(start_pos + 8, start_pos + h.size, sr)
}

// ── mvhd, tkhd, mdhd, trex ──────────────────────────────────────────────────────────────────

/// `mvhd`: always written back with the unity matrix and zero reserved fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mvhd {
    pub version: u8,
    pub flags: u32,
    pub creation_time: u64,
    pub modification_time: u64,
    pub timescale: u32,
    pub duration: u64,
    pub next_track_id: u32,
    pub rate: u32,
    pub volume: u16,
}

impl Mvhd {
    /// `CreateMvhd`.
    pub fn create() -> Mvhd {
        Mvhd {
            version: 0,
            flags: 0,
            creation_time: 0,
            modification_time: 0,
            timescale: 90000,
            duration: 0,
            next_track_id: 2,
            rate: 0x0001_0000,
            volume: 0x0100,
        }
    }

    pub(crate) fn decode(sr: &mut Sr) -> Result<Mvhd, Error> {
        let vf = sr.u32();
        let version = (vf >> 24) as u8;
        let mut m = Mvhd {
            version,
            flags: vf & 0x00ff_ffff,
            creation_time: 0,
            modification_time: 0,
            timescale: 0,
            duration: 0,
            next_track_id: 0,
            rate: 0,
            volume: 0,
        };
        if version == 1 {
            m.creation_time = sr.u64();
            m.modification_time = sr.u64();
            m.timescale = sr.u32();
            m.duration = sr.u64();
        } else {
            m.creation_time = u64::from(sr.u32());
            m.modification_time = u64::from(sr.u32());
            m.timescale = sr.u32();
            m.duration = u64::from(sr.u32());
        }
        m.rate = sr.u32();
        m.volume = sr.u16();
        sr.skip(10);
        sr.skip(36);
        sr.skip(24);
        m.next_track_id = sr.u32();
        sr.finish()?;
        Ok(m)
    }

    pub fn size(&self) -> u64 {
        if self.version == 1 { 12 + 80 + 28 } else { 12 + 80 + 16 }
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(Fourcc(*b"mvhd"), self.size(), out)?;
        out.extend((u32::from(self.version) << 24).wrapping_add(self.flags).to_be_bytes());
        if self.version == 0 {
            out.extend((self.creation_time as u32).to_be_bytes());
            out.extend((self.modification_time as u32).to_be_bytes());
            out.extend(self.timescale.to_be_bytes());
            out.extend((self.duration as u32).to_be_bytes());
        } else {
            out.extend(self.creation_time.to_be_bytes());
            out.extend(self.modification_time.to_be_bytes());
            out.extend(self.timescale.to_be_bytes());
            out.extend(self.duration.to_be_bytes());
        }
        out.extend(self.rate.to_be_bytes());
        out.extend(self.volume.to_be_bytes());
        out.extend([0u8; 10]);
        write_unity_matrix(out);
        out.extend([0u8; 24]);
        out.extend(self.next_track_id.to_be_bytes());
        Ok(())
    }
}

fn write_unity_matrix(out: &mut Vec<u8>) {
    for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        out.extend(v.to_be_bytes());
    }
}

/// `tkhd`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tkhd {
    pub version: u8,
    pub flags: u32,
    pub creation_time: u64,
    pub modification_time: u64,
    pub track_id: u32,
    pub duration: u64,
    pub layer: i16,
    pub alternate_group: i16,
    pub volume: u16,
    pub width: u32,
    pub height: u32,
}

impl Tkhd {
    /// `CreateTkhd`.
    pub fn create() -> Tkhd {
        Tkhd {
            version: 0,
            flags: 7,
            creation_time: 0,
            modification_time: 0,
            track_id: 1,
            duration: 0,
            layer: 0,
            alternate_group: 0,
            volume: 0,
            width: 0,
            height: 0,
        }
    }

    pub(crate) fn decode(sr: &mut Sr) -> Result<Tkhd, Error> {
        let vf = sr.u32();
        let version = (vf >> 24) as u8;
        let mut t = Tkhd {
            flags: vf & 0x00ff_ffff,
            version,
            ..Tkhd::create()
        };
        t.volume = 0;
        if version == 1 {
            t.creation_time = sr.u64();
            t.modification_time = sr.u64();
            t.track_id = sr.u32();
            sr.skip(4);
            t.duration = sr.u64();
        } else {
            t.creation_time = u64::from(sr.u32());
            t.modification_time = u64::from(sr.u32());
            t.track_id = sr.u32();
            sr.skip(4);
            t.duration = u64::from(sr.u32());
        }
        sr.skip(8);
        t.layer = sr.i16();
        t.alternate_group = sr.i16();
        t.volume = sr.i16() as u16;
        sr.skip(2);
        sr.skip(36);
        t.width = sr.u32();
        t.height = sr.u32();
        sr.finish()?;
        Ok(t)
    }

    pub fn size(&self) -> u64 {
        if self.version == 1 { 104 } else { 92 }
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(Fourcc(*b"tkhd"), self.size(), out)?;
        out.extend((u32::from(self.version) << 24).wrapping_add(self.flags).to_be_bytes());
        if self.version == 0 {
            out.extend((self.creation_time as u32).to_be_bytes());
            out.extend((self.modification_time as u32).to_be_bytes());
            out.extend(self.track_id.to_be_bytes());
            out.extend([0u8; 4]);
            out.extend((self.duration as u32).to_be_bytes());
        } else {
            out.extend(self.creation_time.to_be_bytes());
            out.extend(self.modification_time.to_be_bytes());
            out.extend(self.track_id.to_be_bytes());
            out.extend([0u8; 4]);
            out.extend(self.duration.to_be_bytes());
        }
        out.extend([0u8; 8]);
        out.extend(self.layer.to_be_bytes());
        out.extend(self.alternate_group.to_be_bytes());
        out.extend(self.volume.to_be_bytes());
        out.extend([0u8; 2]);
        write_unity_matrix(out);
        out.extend(self.width.to_be_bytes());
        out.extend(self.height.to_be_bytes());
        Ok(())
    }
}

/// `mdhd`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mdhd {
    pub version: u8,
    pub flags: u32,
    pub creation_time: u64,
    pub modification_time: u64,
    pub timescale: u32,
    pub duration: u64,
    pub language: u16,
}

impl Mdhd {
    pub(crate) fn decode(sr: &mut Sr) -> Result<Mdhd, Error> {
        let vf = sr.u32();
        let version = (vf >> 24) as u8;
        let mut m = Mdhd {
            version,
            flags: vf & 0x00ff_ffff,
            creation_time: 0,
            modification_time: 0,
            timescale: 0,
            duration: 0,
            language: 0,
        };
        match version {
            1 => {
                m.creation_time = sr.u64();
                m.modification_time = sr.u64();
                m.timescale = sr.u32();
                m.duration = sr.u64();
            }
            0 => {
                m.creation_time = u64::from(sr.u32());
                m.modification_time = u64::from(sr.u32());
                m.timescale = sr.u32();
                m.duration = u64::from(sr.u32());
            }
            v => return msg(format!("unknown mdhd version {v}")),
        }
        m.language = sr.u16();
        sr.skip(2);
        sr.finish()?;
        Ok(m)
    }

    pub fn size(&self) -> u64 {
        if self.version == 1 { 44 } else { 32 }
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(Fourcc(*b"mdhd"), self.size(), out)?;
        out.extend((u32::from(self.version) << 24).wrapping_add(self.flags).to_be_bytes());
        if self.version == 1 {
            out.extend(self.creation_time.to_be_bytes());
            out.extend(self.modification_time.to_be_bytes());
            out.extend(self.timescale.to_be_bytes());
            out.extend(self.duration.to_be_bytes());
        } else {
            out.extend((self.creation_time as u32).to_be_bytes());
            out.extend((self.modification_time as u32).to_be_bytes());
            out.extend(self.timescale.to_be_bytes());
            out.extend((self.duration as u32).to_be_bytes());
        }
        out.extend(self.language.to_be_bytes());
        out.extend([0u8; 2]);
        Ok(())
    }
}

/// `trex`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Trex {
    pub version: u8,
    pub flags: u32,
    pub track_id: u32,
    pub default_sample_description_index: u32,
    pub default_sample_duration: u32,
    pub default_sample_size: u32,
    pub default_sample_flags: u32,
}

impl Trex {
    /// `CreateTrex`.
    pub fn create(track_id: u32) -> Trex {
        Trex {
            track_id,
            default_sample_description_index: 1,
            ..Trex::default()
        }
    }

    pub(crate) fn decode(sr: &mut Sr) -> Result<Trex, Error> {
        let vf = sr.u32();
        let t = Trex {
            version: (vf >> 24) as u8,
            flags: vf & 0x00ff_ffff,
            track_id: sr.u32(),
            default_sample_description_index: sr.u32(),
            default_sample_duration: sr.u32(),
            default_sample_size: sr.u32(),
            default_sample_flags: sr.u32(),
        };
        sr.finish()?;
        Ok(t)
    }

    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + 4 + 20
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(Fourcc(*b"trex"), self.size(), out)?;
        out.extend((u32::from(self.version) << 24).wrapping_add(self.flags).to_be_bytes());
        for v in [
            self.track_id,
            self.default_sample_description_index,
            self.default_sample_duration,
            self.default_sample_size,
            self.default_sample_flags,
        ] {
            out.extend(v.to_be_bytes());
        }
        Ok(())
    }
}

// ── containers ──────────────────────────────────────────────────────────────────────────────

macro_rules! container {
    ($name:ident, $typ:literal, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, PartialEq, Eq, Default)]
        pub struct $name {
            pub children: Vec<Box>,
        }

        impl $name {
            pub fn size(&self) -> u64 {
                container_size(&self.children)
            }

            pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
                encode_container($typ, &self.children, out)
            }

            pub(crate) fn decode(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<$name, Error> {
                Ok($name {
                    children: container_children(h, start_pos, sr)?,
                })
            }
        }
    };
}

container!(Trak, "trak", "`trak`: a track.");
container!(Mdia, "mdia", "`mdia`: the media of a track.");
container!(Minf, "minf", "`minf`: media information.");
container!(Stbl, "stbl", "`stbl`: the sample table.");
container!(
    Mvex,
    "mvex",
    "`mvex`: movie extends (the track defaults of a fragmented file)."
);

impl Trak {
    /// The last `tkhd` child (the fork keeps the last it saw).
    pub fn tkhd(&self) -> Option<&Tkhd> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Tkhd(t) = b { Some(t) } else { None })
    }

    pub fn tkhd_mut(&mut self) -> Option<&mut Tkhd> {
        self.children
            .iter_mut()
            .rev()
            .find_map(|b| if let Box::Tkhd(t) = b { Some(t) } else { None })
    }

    pub fn mdia(&self) -> Option<&Mdia> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Mdia(t) = b { Some(t) } else { None })
    }

    pub fn mdia_mut(&mut self) -> Option<&mut Mdia> {
        self.children
            .iter_mut()
            .rev()
            .find_map(|b| if let Box::Mdia(t) = b { Some(t) } else { None })
    }
}

impl Mdia {
    pub fn mdhd(&self) -> Option<&Mdhd> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Mdhd(t) = b { Some(t) } else { None })
    }

    pub fn mdhd_mut(&mut self) -> Option<&mut Mdhd> {
        self.children
            .iter_mut()
            .rev()
            .find_map(|b| if let Box::Mdhd(t) = b { Some(t) } else { None })
    }

    pub fn minf(&self) -> Option<&Minf> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Minf(t) = b { Some(t) } else { None })
    }

    pub fn minf_mut(&mut self) -> Option<&mut Minf> {
        self.children
            .iter_mut()
            .rev()
            .find_map(|b| if let Box::Minf(t) = b { Some(t) } else { None })
    }
}

impl Minf {
    pub fn stbl(&self) -> Option<&Stbl> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Stbl(t) = b { Some(t) } else { None })
    }

    pub fn stbl_mut(&mut self) -> Option<&mut Stbl> {
        self.children
            .iter_mut()
            .rev()
            .find_map(|b| if let Box::Stbl(t) = b { Some(t) } else { None })
    }
}

impl Stbl {
    pub fn stsd(&self) -> Option<&Stsd> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Stsd(t) = b { Some(t) } else { None })
    }

    pub fn stsd_mut(&mut self) -> Option<&mut Stsd> {
        self.children
            .iter_mut()
            .rev()
            .find_map(|b| if let Box::Stsd(t) = b { Some(t) } else { None })
    }

    /// The last `stts` child.
    pub fn stts(&self) -> Option<&crate::Stts> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Stts(t) = b { Some(t) } else { None })
    }

    /// Drops every `stsd` child (what clearing the fork's `Stsd` pointer is used for in tests).
    pub fn remove_stsd(&mut self) {
        self.children.retain(|b| !matches!(b, Box::Stsd(_)));
    }
}

impl Mvex {
    /// The first `trex` child.
    pub fn trex(&self) -> Option<&Trex> {
        self.children
            .iter()
            .find_map(|b| if let Box::Trex(t) = b { Some(t) } else { None })
    }

    /// `GetTrex`.
    pub fn get_trex(&self, track_id: u32) -> Option<&Trex> {
        self.children.iter().find_map(|b| match b {
            Box::Trex(t) if t.track_id == track_id => Some(t),
            _ => None,
        })
    }

    pub fn add_child(&mut self, child: Box) {
        self.children.push(child);
    }
}

/// `moov`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Moov {
    pub children: Vec<Box>,
    pub start_pos: u64,
}

impl Moov {
    pub fn size(&self) -> u64 {
        container_size(&self.children)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_container("moov", &self.children, out)
    }

    pub(crate) fn decode(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<Moov, Error> {
        let children = container_children(h, start_pos, sr)?;
        let mut m = Moov {
            children: Vec::with_capacity(children.len()),
            start_pos,
        };
        for c in children {
            m.add_child(c);
        }
        Ok(m)
    }

    /// `AddChild`, including its placement rule: a `trak` added after another `trak` that is not the last
    /// child goes right behind that `trak`, ahead of whatever follows it.
    pub fn add_child(&mut self, child: Box) {
        if let Box::Trak(_) = child {
            let mut last_trak_idx = 0;
            for (i, c) in self.children.iter().enumerate() {
                if matches!(c, Box::Trak(_)) {
                    last_trak_idx = i;
                }
            }
            if last_trak_idx != 0 && last_trak_idx != self.children.len() - 1 {
                self.children.insert(last_trak_idx + 1, child);
                return;
            }
        }
        self.children.push(child);
    }

    /// The last `mvhd`.
    pub fn mvhd(&self) -> Option<&Mvhd> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Mvhd(t) = b { Some(t) } else { None })
    }

    pub fn mvhd_mut(&mut self) -> Option<&mut Mvhd> {
        self.children
            .iter_mut()
            .rev()
            .find_map(|b| if let Box::Mvhd(t) = b { Some(t) } else { None })
    }

    /// Every `trak`, in order.
    pub fn traks(&self) -> impl Iterator<Item = &Trak> {
        self.children
            .iter()
            .filter_map(|b| if let Box::Trak(t) = b { Some(t) } else { None })
    }

    pub fn traks_mut(&mut self) -> impl Iterator<Item = &mut Trak> {
        self.children
            .iter_mut()
            .filter_map(|b| if let Box::Trak(t) = b { Some(t) } else { None })
    }

    /// The first `trak`.
    pub fn trak(&self) -> Option<&Trak> {
        self.traks().next()
    }

    /// The first sample entry of the track with this ID. The fork indexes `Children[0]` and dereferences the
    /// tables on the way, and panics where one is missing; here that is an error.
    fn first_sample_entry(&self, track_id: u32) -> Result<Option<&Box>, Error> {
        for trak in self.traks() {
            let tkhd = trak.tkhd().ok_or_else(|| Error::Msg("trak without tkhd".into()))?;
            if tkhd.track_id == track_id {
                let stsd = trak
                    .mdia()
                    .and_then(Mdia::minf)
                    .and_then(Minf::stbl)
                    .and_then(Stbl::stsd)
                    .ok_or_else(|| Error::Msg("trak without a sample description".into()))?;
                return stsd
                    .children
                    .first()
                    .map(Some)
                    .ok_or_else(|| Error::Msg("index out of range: no sample entry".into()));
            }
        }
        Ok(None)
    }

    /// `IsEncrypted`: whether the first sample entry of the track is `enca` or `encv`.
    pub fn is_encrypted(&self, track_id: u32) -> Result<bool, Error> {
        Ok(match self.first_sample_entry(track_id)? {
            Some(Box::Visual(v)) => &v.name.0 == b"encv",
            Some(Box::Audio(a)) => &a.name.0 == b"enca",
            _ => false,
        })
    }

    /// `GetSinf`: the `sinf` of the first sample entry of the track (the last one it holds).
    pub fn get_sinf(&self, track_id: u32) -> Result<Option<&crate::Sinf>, Error> {
        let children = match self.first_sample_entry(track_id)? {
            Some(Box::Visual(v)) => &v.children,
            Some(Box::Audio(a)) => &a.children,
            _ => return Ok(None),
        };
        Ok(children
            .iter()
            .rev()
            .find_map(|b| if let Box::Sinf(s) = b { Some(s) } else { None }))
    }

    /// The last `mvex`.
    pub fn mvex(&self) -> Option<&Mvex> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Mvex(t) = b { Some(t) } else { None })
    }

    pub fn mvex_mut(&mut self) -> Option<&mut Mvex> {
        self.children
            .iter_mut()
            .rev()
            .find_map(|b| if let Box::Mvex(t) = b { Some(t) } else { None })
    }
}

// ── stsd and the audio sample entries ───────────────────────────────────────────────────────

/// `stsd`: the sample descriptions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stsd {
    pub version: u8,
    pub flags: u32,
    pub sample_count: u32,
    pub children: Vec<Box>,
}

impl Stsd {
    /// `AddChild`: appends and counts.
    pub fn add_child(&mut self, b: Box) {
        self.children.push(b);
        self.sample_count += 1;
    }

    pub fn size(&self) -> u64 {
        container_size(&self.children) + 8
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(Fourcc(*b"stsd"), self.size(), out)?;
        out.extend((u32::from(self.version) << 24).wrapping_add(self.flags).to_be_bytes());
        out.extend(self.sample_count.to_be_bytes());
        for c in &self.children {
            c.encode(out)?;
        }
        Ok(())
    }

    pub(crate) fn decode(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<Stsd, Error> {
        let vf = sr.u32();
        let sample_count = sr.u32();
        let children = decode_children(start_pos + 16, start_pos + h.size, sr)?;
        if children.len() != sample_count as usize {
            return msg("stsd sample count  mismatch");
        }
        let mut s = Stsd {
            version: (vf >> 24) as u8,
            flags: vf & 0x00ff_ffff,
            sample_count: 0,
            children: Vec::new(),
        };
        for c in children {
            s.add_child(c);
        }
        Ok(s)
    }
}

/// An audio sample entry (`mp4a`, `ec-3`, `enca`, ...): fixed fields, then child boxes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSampleEntry {
    pub name: Fourcc,
    pub data_reference_index: u16,
    pub channel_count: u16,
    pub sample_size: u16,
    pub sample_rate: u16,
    pub children: Vec<Box>,
}

const AUDIO_BYTES_BEFORE_CHILDREN: u64 = 36;

impl AudioSampleEntry {
    /// `CreateAudioSampleEntryBox`.
    pub fn create(
        name: &str,
        channels: u16,
        sample_size: u16,
        sample_rate: u16,
        child: Option<Box>,
    ) -> AudioSampleEntry {
        let mut n = [b' '; 4];
        n[..name.len().min(4)].copy_from_slice(&name.as_bytes()[..name.len().min(4)]);
        AudioSampleEntry {
            name: Fourcc(n),
            data_reference_index: 1,
            channel_count: channels,
            sample_size,
            sample_rate,
            children: child.into_iter().collect(),
        }
    }

    pub fn size(&self) -> u64 {
        AUDIO_BYTES_BEFORE_CHILDREN + self.children.iter().map(Box::size).sum::<u64>()
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(self.name, self.size(), out)?;
        out.extend([0u8; 6]);
        out.extend(self.data_reference_index.to_be_bytes());
        out.extend([0u8; 8]);
        out.extend(self.channel_count.to_be_bytes());
        out.extend(self.sample_size.to_be_bytes());
        out.extend([0u8; 4]);
        out.extend((u32::from(self.sample_rate) << 16).to_be_bytes());
        for c in &self.children {
            c.encode(out)?;
        }
        Ok(())
    }

    pub(crate) fn decode(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<AudioSampleEntry, Error> {
        sr.skip(6);
        let data_reference_index = sr.u16();
        sr.skip(8);
        let channel_count = sr.u16();
        let sample_size = sr.u16();
        sr.skip(4);
        let sample_rate = (sr.u32() >> 16) as u16;
        let mut a = AudioSampleEntry {
            name: h.name,
            data_reference_index,
            channel_count,
            sample_size,
            sample_rate,
            children: Vec::new(),
        };
        let mut pos = start_pos + AUDIO_BYTES_BEFORE_CHILDREN;
        let last = start_pos + h.size;
        while pos < last {
            let b = crate::decode::decode_box_sr(pos, sr)?;
            pos += b.size();
            a.children.push(b);
        }
        sr.finish()?;
        Ok(a)
    }
}

// ── the init segment ────────────────────────────────────────────────────────────────────────

/// An init segment: the boxes read from the front of a stream, with the `ftyp` and `moov` among them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InitSegment {
    pub children: Vec<Box>,
}

impl InitSegment {
    /// `NewMP4Init`.
    pub fn new() -> InitSegment {
        InitSegment::default()
    }

    /// `CreateEmptyInit`: ftyp, a moov holding an mvhd and an empty mvex.
    pub fn create_empty() -> InitSegment {
        let mut init = InitSegment::new();
        init.add_child(Box::Ftyp(Ftyp::new("cmfc", 0, &["dash", "iso6"])));
        let mut moov = Moov::default();
        moov.add_child(Box::Mvhd(Mvhd::create()));
        moov.add_child(Box::Mvex(Mvex::default()));
        init.add_child(Box::Moov(moov));
        init
    }

    pub fn add_child(&mut self, b: Box) {
        self.children.push(b);
    }

    /// `AddEmptyTrack` for an audio or video track with a three-letter language: a `trak` tree for an empty
    /// fragmented track, and its `trex`. Panics when there is no `moov` with an `mvhd` and `mvex`, as the
    /// fork's builder does.
    pub fn add_empty_track(&mut self, timescale: u32, media_type: &str, language: &str) {
        let moov = self.moov_mut().expect("add_empty_track needs a moov");
        let track_id = moov.traks().count() as u32 + 1;
        moov.mvhd_mut().expect("add_empty_track needs an mvhd").next_track_id = track_id + 1;
        moov.add_child(Box::Trak(create_empty_trak(track_id, timescale, media_type, language)));
        moov.mvex_mut()
            .expect("add_empty_track needs an mvex")
            .add_child(Box::Trex(Trex::create(track_id)));
    }

    pub fn ftyp(&self) -> Option<&Ftyp> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Ftyp(t) = b { Some(t) } else { None })
    }

    pub fn moov(&self) -> Option<&Moov> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Moov(t) = b { Some(t) } else { None })
    }

    pub fn moov_mut(&mut self) -> Option<&mut Moov> {
        self.children
            .iter_mut()
            .rev()
            .find_map(|b| if let Box::Moov(t) = b { Some(t) } else { None })
    }

    pub fn size(&self) -> u64 {
        self.children.iter().map(Box::size).sum()
    }

    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        for b in &self.children {
            b.encode(out)?;
        }
        Ok(())
    }

    pub fn encode_to_vec(&self) -> Result<Vec<u8>, Error> {
        let mut v = Vec::new();
        self.encode(&mut v)?;
        Ok(v)
    }
}

/// An `Unknown` box made from its type and payload, the way the fork's builders make boxes it does not model.
pub fn raw_box(typ: &str, payload: &[u8]) -> Box {
    let mut name = [b' '; 4];
    name.copy_from_slice(&typ.as_bytes()[..4]);
    Box::Unknown(crate::Unknown {
        name: Fourcc(name),
        size: 8 + payload.len() as u64,
        payload: payload.to_vec(),
    })
}

/// `CreateEmptyTrak`: the `trak` tree of an empty fragmented track (no samples, an empty `stsd`).
pub fn create_empty_trak(track_id: u32, timescale: u32, media_type: &str, language: &str) -> Trak {
    let mut trak = Trak::default();
    let mut tkhd = Tkhd::create();
    tkhd.track_id = track_id;
    if media_type == "audio" {
        tkhd.volume = 0x0100;
    }
    trak.children.push(Box::Tkhd(tkhd));
    let mut lang = 0u16;
    for (i, c) in language.chars().take(3).enumerate() {
        lang += (((c as u32).wrapping_sub(0x60) & 0x1f) as u16) << (5 * (2 - i));
    }
    let mdhd = Mdhd {
        version: 0,
        flags: 0,
        creation_time: 0,
        modification_time: 0,
        timescale,
        duration: 0,
        language: lang,
    };
    let (handler, name, media_header): (&[u8; 4], &str, Box) = match media_type {
        "video" => (
            b"vide",
            "mp4ff video handler",
            raw_box("vmhd", &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]),
        ),
        _ => (b"soun", "mp4ff audio handler", raw_box("smhd", &[0; 8])),
    };
    let mut hdlr = vec![0u8; 8];
    hdlr.extend(handler);
    hdlr.extend([0u8; 12]);
    hdlr.extend(name.as_bytes());
    hdlr.push(0);
    let dinf = {
        let mut url = vec![0, 0, 0, 1];
        let mut dref = vec![0, 0, 0, 0, 0, 0, 0, 1];
        dref.extend(12u32.to_be_bytes());
        dref.extend(b"url ");
        dref.append(&mut url);
        raw_box("dinf", &{
            let mut v = (8 + dref.len() as u32).to_be_bytes().to_vec();
            v.extend(b"dref");
            v.extend(dref);
            v
        })
    };
    let stbl = Stbl {
        children: vec![
            Box::Stsd(Stsd::default()),
            raw_box("stts", &[0; 8]),
            raw_box("stsc", &[0; 8]),
            raw_box("stsz", &[0; 12]),
            raw_box("stco", &[0; 8]),
        ],
    };
    let minf = Minf {
        children: vec![media_header, dinf, Box::Stbl(stbl)],
    };
    let mdia = Mdia {
        children: vec![Box::Mdhd(mdhd), raw_box("hdlr", &hdlr), Box::Minf(minf)],
    };
    trak.children.push(Box::Mdia(mdia));
    trak
}
