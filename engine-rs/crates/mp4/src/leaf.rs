//! The leaf boxes of an init segment's media information: handler, media headers, data references and the
//! (empty, in a fragmented file) sample tables. The fork reads each of them by what it understands and writes it
//! back in its own form, so a damaged one fails or reads differently from raw bytes; they are modelled so a
//! damaged init segment reads as the Go engine reads it.

use crate::crypto::within;
use crate::framing::{Error, Fourcc, Header, encode_header, msg};
use crate::init::{container_size, decode_children};
use crate::sr::Sr;
use crate::{BOX_HEADER_SIZE, Box};

const FLAGS_MASK: u32 = 0x00ff_ffff;

fn vf(version: u8, flags: u32) -> [u8; 4] {
    (u32::from(version) << 24).wrapping_add(flags).to_be_bytes()
}

// ── hdlr ────────────────────────────────────────────────────────────────────────────────────

/// `hdlr`: the handler of a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hdlr {
    pub version: u8,
    pub flags: u32,
    pub pre_defined: u32,
    pub handler_type: Fourcc,
    pub name: Vec<u8>,
    pub lacks_null_termination: bool,
}

impl Hdlr {
    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Hdlr, Error> {
        let v = sr.u32();
        let mut b = Hdlr {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            pre_defined: sr.u32(),
            handler_type: Fourcc([sr.u8(), sr.u8(), sr.u8(), sr.u8()]),
            name: Vec::new(),
            lacks_null_termination: false,
        };
        sr.skip(12);
        let left = h.payload_len() as i64 - 24;
        if left > 0 {
            let bytes = sr.bytes(left as u64);
            match bytes.last() {
                Some(0) => b.name = bytes[..bytes.len() - 1].to_vec(),
                Some(_) => {
                    b.lacks_null_termination = true;
                    b.name = bytes;
                }
                None => {}
            }
        } else {
            b.lacks_null_termination = true;
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + 24 + self.name.len() as u64 + u64::from(!self.lacks_null_termination)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"hdlr"), self.size(), &mut t)?;
        t.extend((u32::from(self.version) << 24 | self.flags).to_be_bytes());
        t.extend(self.pre_defined.to_be_bytes());
        t.extend(self.handler_type.0);
        t.extend([0u8; 12]);
        t.extend(&self.name);
        if !self.lacks_null_termination {
            t.push(0);
        }
        within(self.size(), t, out)
    }
}

// ── smhd, vmhd, nmhd, sthd ──────────────────────────────────────────────────────────────────

/// `smhd`: the sound media header.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Smhd {
    pub version: u8,
    pub flags: u32,
    pub balance: u16,
}

impl Smhd {
    pub(crate) fn decode(sr: &mut Sr) -> Result<Smhd, Error> {
        let v = sr.u32();
        let b = Smhd {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            balance: sr.u16(),
        };
        sr.skip(2);
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + 8
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"smhd"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend(self.balance.to_be_bytes());
        t.extend([0u8; 2]);
        within(self.size(), t, out)
    }
}

/// `vmhd`: the video media header.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Vmhd {
    pub version: u8,
    pub flags: u32,
    pub graphics_mode: u16,
    pub op_color: [u16; 3],
}

impl Vmhd {
    pub(crate) fn decode(sr: &mut Sr) -> Result<Vmhd, Error> {
        let v = sr.u32();
        let mut b = Vmhd {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            graphics_mode: sr.u16(),
            op_color: [0; 3],
        };
        for c in &mut b.op_color {
            *c = sr.u16();
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + 12
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"vmhd"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend(self.graphics_mode.to_be_bytes());
        for c in self.op_color {
            t.extend(c.to_be_bytes());
        }
        within(self.size(), t, out)
    }
}

/// `nmhd` and `sthd`: media headers that are only a version and flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmptyMediaHeader {
    pub name: Fourcc,
    pub version: u8,
    pub flags: u32,
}

impl EmptyMediaHeader {
    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<EmptyMediaHeader, Error> {
        let v = sr.u32();
        sr.finish()?;
        Ok(EmptyMediaHeader {
            name: h.name,
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
        })
    }

    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + 4
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(self.name, self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        within(self.size(), t, out)
    }
}

// ── dinf, dref, url ─────────────────────────────────────────────────────────────────────────

/// `dinf`: data information.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Dinf {
    pub children: Vec<Box>,
}

impl Dinf {
    pub fn size(&self) -> u64 {
        container_size(&self.children)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(Fourcc(*b"dinf"), self.size(), out)?;
        for c in &self.children {
            c.encode(out)?;
        }
        Ok(())
    }

    pub(crate) fn decode(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<Dinf, Error> {
        Ok(Dinf {
            children: decode_children(start_pos + 8, start_pos + h.size, sr)?,
        })
    }
}

/// `dref`: the data references.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Dref {
    pub version: u8,
    pub flags: u32,
    pub entry_count: u32,
    pub children: Vec<Box>,
}

impl Dref {
    pub(crate) fn decode(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<Dref, Error> {
        let v = sr.u32();
        let entry_count = sr.u32();
        let children = decode_children(start_pos + 16, start_pos + h.size, sr)?;
        let d = Dref {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            entry_count: children.len() as u32,
            children,
        };
        if entry_count != d.entry_count {
            return msg("inconsistent entry count in Dref");
        }
        sr.finish()?;
        Ok(d)
    }

    pub fn size(&self) -> u64 {
        container_size(&self.children) + 8
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"dref"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend(self.entry_count.to_be_bytes());
        for c in &self.children {
            c.encode(&mut t)?;
        }
        within(self.size(), t, out)
    }
}

/// `url `: where the media is (a location, or none when it is in the file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub version: u8,
    pub flags: u32,
    pub location: Vec<u8>,
    pub no_location: bool,
    pub no_zero_termination: bool,
}

impl Url {
    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Url, Error> {
        let v = sr.u32();
        let max_len = h.payload_len() as i64 - 4;
        let mut b = Url {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            location: Vec::new(),
            no_location: true,
            no_zero_termination: false,
        };
        if max_len > 0 {
            b.no_location = false;
            // Up to max_len bytes, ending at a zero (which is consumed) or at the limit.
            let start = sr.pos();
            let bytes = sr.peek(max_len as usize);
            match bytes.iter().position(|&c| c == 0) {
                Some(i) => {
                    b.location = bytes[..i].to_vec();
                    sr.skip(i + 1);
                }
                None => {
                    b.location = bytes.to_vec();
                    sr.skip(bytes.len());
                    b.no_zero_termination = true;
                }
            }
            let _ = start;
            if b.location.len() as i64 == max_len {
                b.no_zero_termination = true;
            }
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        let mut s = BOX_HEADER_SIZE + 4;
        if !self.no_location {
            s += self.location.len() as u64 + 1;
            if self.no_zero_termination {
                s -= 1;
            }
        }
        s
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"url "), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        if !self.no_location {
            t.extend(&self.location);
            if !self.no_zero_termination {
                t.push(0);
            }
        }
        within(self.size(), t, out)
    }
}

// ── stts, stsc, stsz, stco ──────────────────────────────────────────────────────────────────

/// `stts`: sample durations.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stts {
    pub version: u8,
    pub flags: u32,
    pub sample_count: Vec<u32>,
    pub sample_time_delta: Vec<u32>,
}

impl Stts {
    fn expected_size(entries: u32) -> u64 {
        BOX_HEADER_SIZE + 8 + u64::from(entries) * 8
    }

    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Stts, Error> {
        let v = sr.u32();
        let n = sr.u32();
        if h.size != Stts::expected_size(n) {
            return msg(format!(
                "stts: expected size {}, got {}",
                Stts::expected_size(n),
                h.size
            ));
        }
        let mut b = Stts {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            ..Stts::default()
        };
        for _ in 0..n {
            b.sample_count.push(sr.u32());
            b.sample_time_delta.push(sr.u32());
        }
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        Stts::expected_size(self.sample_count.len() as u32)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"stts"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend((self.sample_count.len() as u32).to_be_bytes());
        for (c, d) in self.sample_count.iter().zip(&self.sample_time_delta) {
            t.extend(c.to_be_bytes());
            t.extend(d.to_be_bytes());
        }
        within(self.size(), t, out)
    }
}

/// `stsc`: samples per chunk.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stsc {
    pub version: u8,
    pub flags: u32,
    single_sample_description_id: u32,
    /// `(first chunk, samples per chunk)`.
    pub entries: Vec<(u32, u32)>,
    sample_description_id: Vec<u32>,
}

impl Stsc {
    fn expected_size(entries: usize) -> u64 {
        BOX_HEADER_SIZE + 8 + entries as u64 * 12
    }

    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Stsc, Error> {
        let v = sr.u32();
        let n = sr.u32();
        if h.size != Stsc::expected_size(n as usize) {
            return msg("invalid stsc box size");
        }
        let mut b = Stsc {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            ..Stsc::default()
        };
        for i in 0..n as usize {
            let first_chunk = sr.u32();
            let per_chunk = sr.u32();
            b.entries.push((first_chunk, per_chunk));
            let sdi = sr.u32();
            if sdi == 0 {
                return msg("stsc sample description id is 0");
            }
            if i == 0 {
                b.single_sample_description_id = sdi;
            } else if sdi != b.single_sample_description_id {
                if b.single_sample_description_id != 0 {
                    b.sample_description_id = vec![b.single_sample_description_id; i];
                    b.sample_description_id.resize(n as usize, 0);
                    b.single_sample_description_id = 0;
                }
                b.sample_description_id[i] = sdi;
            }
        }
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        Stsc::expected_size(self.entries.len())
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"stsc"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend((self.entries.len() as u32).to_be_bytes());
        for (i, (first, per)) in self.entries.iter().enumerate() {
            t.extend(first.to_be_bytes());
            t.extend(per.to_be_bytes());
            let sdi = if self.single_sample_description_id != 0 {
                self.single_sample_description_id
            } else {
                *self
                    .sample_description_id
                    .get(i)
                    .ok_or_else(|| Error::Msg("index out of range".into()))?
            };
            t.extend(sdi.to_be_bytes());
        }
        within(self.size(), t, out)
    }
}

/// `stsz`: sample sizes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stsz {
    pub version: u8,
    pub flags: u32,
    pub sample_uniform_size: u32,
    pub sample_number: u32,
    pub sample_size: Vec<u32>,
}

impl Stsz {
    fn expected_size(&self) -> u64 {
        if self.sample_uniform_size > 0 {
            BOX_HEADER_SIZE + 12
        } else {
            BOX_HEADER_SIZE + 12 + u64::from(self.sample_number) * 4
        }
    }

    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Stsz, Error> {
        let v = sr.u32();
        let mut b = Stsz {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            sample_uniform_size: sr.u32(),
            sample_number: sr.u32(),
            sample_size: Vec::new(),
        };
        if h.size != b.expected_size() {
            return msg(format!("stsz: expected size {}, got {}", b.expected_size(), h.size));
        }
        if b.sample_uniform_size == 0 {
            for _ in 0..b.sample_number {
                b.sample_size.push(sr.u32());
            }
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        self.expected_size()
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"stsz"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend(self.sample_uniform_size.to_be_bytes());
        if self.sample_size.is_empty() {
            t.extend(self.sample_number.to_be_bytes());
        } else {
            t.extend((self.sample_size.len() as u32).to_be_bytes());
            for s in &self.sample_size {
                t.extend(s.to_be_bytes());
            }
        }
        within(self.size(), t, out)
    }
}

/// `stco`: chunk offsets.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stco {
    pub version: u8,
    pub flags: u32,
    pub chunk_offset: Vec<u32>,
}

impl Stco {
    fn expected_size(entries: u32) -> u64 {
        BOX_HEADER_SIZE + 8 + u64::from(entries) * 4
    }

    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Stco, Error> {
        let v = sr.u32();
        let n = sr.u32();
        if h.size != Stco::expected_size(n) {
            return msg(format!(
                "stco: expected size {}, got {}",
                Stco::expected_size(n),
                h.size
            ));
        }
        let mut b = Stco {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            chunk_offset: Vec::new(),
        };
        for _ in 0..n {
            b.chunk_offset.push(sr.u32());
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        Stco::expected_size(self.chunk_offset.len() as u32)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"stco"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend((self.chunk_offset.len() as u32).to_be_bytes());
        for o in &self.chunk_offset {
            t.extend(o.to_be_bytes());
        }
        within(self.size(), t, out)
    }
}
