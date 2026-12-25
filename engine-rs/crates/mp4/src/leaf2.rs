//! More leaf boxes the fork decodes: the bitrate box, the edit list, the sync-sample, composition-offset and
//! 64-bit chunk-offset tables, the movie extends header, and the visual sample entries.

use crate::crypto::within;
use crate::framing::{Error, Fourcc, Header, encode_header, msg};
use crate::init::{container_size, decode_children};
use crate::sr::Sr;
use crate::{BOX_HEADER_SIZE, Box, Sinf};

const FLAGS_MASK: u32 = 0x00ff_ffff;

fn vf(version: u8, flags: u32) -> [u8; 4] {
    (u32::from(version) << 24).wrapping_add(flags).to_be_bytes()
}

/// `btrt`: buffer size and bitrates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Btrt {
    pub buffer_size_db: u32,
    pub max_bitrate: u32,
    pub avg_bitrate: u32,
}

impl Btrt {
    pub(crate) fn decode(sr: &mut Sr) -> Result<Btrt, Error> {
        let b = Btrt {
            buffer_size_db: sr.u32(),
            max_bitrate: sr.u32(),
            avg_bitrate: sr.u32(),
        };
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        20
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"btrt"), self.size(), &mut t)?;
        for v in [self.buffer_size_db, self.max_bitrate, self.avg_bitrate] {
            t.extend(v.to_be_bytes());
        }
        within(self.size(), t, out)
    }
}

/// An edit list entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElstEntry {
    pub segment_duration: u64,
    pub media_time: i64,
    pub media_rate_integer: i16,
    pub media_rate_fraction: i16,
}

/// `elst`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elst {
    pub version: u8,
    pub flags: u32,
    pub entries: Vec<ElstEntry>,
}

impl Elst {
    fn expected_size(&self, n: u32) -> u64 {
        BOX_HEADER_SIZE + 8 + u64::from(n) * if self.version == 1 { 20 } else { 12 }
    }

    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Elst, Error> {
        let v = sr.u32();
        let version = (v >> 24) as u8;
        let n = sr.u32();
        let mut b = Elst {
            version,
            flags: v & FLAGS_MASK,
            entries: Vec::new(),
        };
        if h.size != b.expected_size(n) {
            return msg(format!("elst: expected size {}, got {}", b.expected_size(n), h.size));
        }
        for _ in 0..n {
            let e = match version {
                1 => ElstEntry {
                    segment_duration: sr.u64(),
                    media_time: sr.i64(),
                    media_rate_integer: sr.i16(),
                    media_rate_fraction: sr.i16(),
                },
                0 => ElstEntry {
                    segment_duration: u64::from(sr.u32()),
                    media_time: i64::from(sr.i32()),
                    media_rate_integer: sr.i16(),
                    media_rate_fraction: sr.i16(),
                },
                _ => return msg("unknown version for elst"),
            };
            b.entries.push(e);
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        self.expected_size(self.entries.len() as u32)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"elst"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend((self.entries.len() as u32).to_be_bytes());
        for e in &self.entries {
            if self.version == 1 {
                t.extend(e.segment_duration.to_be_bytes());
                t.extend(e.media_time.to_be_bytes());
            } else {
                t.extend((e.segment_duration as u32).to_be_bytes());
                t.extend((e.media_time as i32).to_be_bytes());
            }
            t.extend(e.media_rate_integer.to_be_bytes());
            t.extend(e.media_rate_fraction.to_be_bytes());
        }
        within(self.size(), t, out)
    }
}

/// `edts`: edit boxes, which may hold only `elst`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Edts {
    pub children: Vec<Box>,
}

impl Edts {
    pub(crate) fn decode(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<Edts, Error> {
        let children = decode_children(start_pos + 8, start_pos + h.size, sr)?;
        for c in &children {
            if !matches!(c, Box::Elst(_)) {
                return msg(format!("Box of type {} in edts", c.typ()));
            }
        }
        sr.finish()?;
        Ok(Edts { children })
    }

    pub fn size(&self) -> u64 {
        container_size(&self.children)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(Fourcc(*b"edts"), self.size(), out)?;
        for c in &self.children {
            c.encode(out)?;
        }
        Ok(())
    }
}

macro_rules! u32_table {
    ($name:ident, $typ:literal, $field:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, PartialEq, Eq, Default)]
        pub struct $name {
            pub version: u8,
            pub flags: u32,
            pub $field: Vec<u32>,
        }

        impl $name {
            fn expected_size(n: u32) -> u64 {
                BOX_HEADER_SIZE + 8 + u64::from(n) * 4
            }

            pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<$name, Error> {
                let v = sr.u32();
                let n = sr.u32();
                if h.size != $name::expected_size(n) {
                    return msg(format!(
                        concat!($typ, ": expected size {}, got {}"),
                        $name::expected_size(n),
                        h.size
                    ));
                }
                let mut b = $name {
                    version: (v >> 24) as u8,
                    flags: v & FLAGS_MASK,
                    $field: Vec::new(),
                };
                for _ in 0..n {
                    b.$field.push(sr.u32());
                }
                Ok(b)
            }

            pub fn size(&self) -> u64 {
                $name::expected_size(self.$field.len() as u32)
            }

            pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
                let mut t = Vec::new();
                encode_header(
                    Fourcc(*$typ.as_bytes().first_chunk::<4>().unwrap_or(&[0; 4])),
                    self.size(),
                    &mut t,
                )?;
                t.extend(vf(self.version, self.flags));
                t.extend((self.$field.len() as u32).to_be_bytes());
                for v in &self.$field {
                    t.extend(v.to_be_bytes());
                }
                within(self.size(), t, out)
            }
        }
    };
}

u32_table!(Stss, "stss", sample_number, "`stss`: the sync samples.");

/// `co64`: chunk offsets, 64 bits.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Co64 {
    pub version: u8,
    pub flags: u32,
    pub chunk_offset: Vec<u64>,
}

impl Co64 {
    fn expected_size(n: u32) -> u64 {
        BOX_HEADER_SIZE + 8 + u64::from(n) * 8
    }

    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Co64, Error> {
        let v = sr.u32();
        let n = sr.u32();
        if h.size != Co64::expected_size(n) {
            return msg(format!(
                "co64: expected size {}, got {}",
                Co64::expected_size(n),
                h.size
            ));
        }
        let mut b = Co64 {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            chunk_offset: Vec::new(),
        };
        for _ in 0..n {
            b.chunk_offset.push(sr.u64());
            sr.finish()?;
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        Co64::expected_size(self.chunk_offset.len() as u32)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"co64"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend((self.chunk_offset.len() as u32).to_be_bytes());
        for o in &self.chunk_offset {
            t.extend(o.to_be_bytes());
        }
        within(self.size(), t, out)
    }
}

/// `ctts`: composition time offsets, kept as the fork keeps them (running sample numbers).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ctts {
    pub version: u8,
    pub flags: u32,
    pub end_sample_nr: Vec<u32>,
    pub sample_offset: Vec<i32>,
}

impl Ctts {
    fn expected_size(n: u32) -> u64 {
        BOX_HEADER_SIZE + 8 + u64::from(n) * 8
    }

    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Ctts, Error> {
        let v = sr.u32();
        let n = sr.u32();
        if h.size != Ctts::expected_size(n) {
            return msg(format!(
                "ctts: expected size {}, got {}",
                Ctts::expected_size(n),
                h.size
            ));
        }
        let mut b = Ctts {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            end_sample_nr: vec![0],
            sample_offset: Vec::new(),
        };
        let mut end = 0u32;
        for _ in 0..n {
            end = end.wrapping_add(sr.u32());
            b.end_sample_nr.push(end);
            b.sample_offset.push(sr.i32());
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        Ctts::expected_size(self.sample_offset.len() as u32)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"ctts"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend((self.sample_offset.len() as u32).to_be_bytes());
        for i in 0..self.sample_offset.len() {
            t.extend(
                self.end_sample_nr[i + 1]
                    .wrapping_sub(self.end_sample_nr[i])
                    .to_be_bytes(),
            );
            t.extend(self.sample_offset[i].to_be_bytes());
        }
        within(self.size(), t, out)
    }
}

/// `mehd`: the fragment duration of the whole movie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mehd {
    pub version: u8,
    pub flags: u32,
    pub fragment_duration: i64,
}

impl Mehd {
    pub(crate) fn decode(sr: &mut Sr) -> Result<Mehd, Error> {
        let v = sr.u32();
        let version = (v >> 24) as u8;
        let fragment_duration = if version == 0 { i64::from(sr.i32()) } else { sr.i64() };
        sr.finish()?;
        Ok(Mehd {
            version,
            flags: v & FLAGS_MASK,
            fragment_duration,
        })
    }

    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + 4 + if self.version == 0 { 4 } else { 8 }
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"mehd"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        if self.version == 0 {
            t.extend((self.fragment_duration as u32).to_be_bytes());
        } else {
            t.extend((self.fragment_duration as u64).to_be_bytes());
        }
        within(self.size(), t, out)
    }
}

// ── visual sample entries ───────────────────────────────────────────────────────────────────

/// The box types the fork decodes as visual sample entries.
pub(crate) const VISUAL_ENTRIES: [&[u8; 4]; 11] = [
    b"avc1", b"avc3", b"avs3", b"av01", b"encv", b"hev1", b"hvc1", b"vp08", b"vp09", b"vvc1", b"vvi1",
];

/// A video sample entry (`avc1`, `hvc1`, `encv`, ...): fixed fields, a compressor name, and child boxes
/// (`avcC`, `hvcC`, `pasp`, `sinf`, ...; only `sinf` and `btrt` are modelled, the rest are raw bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisualSampleEntry {
    pub name: Fourcc,
    pub data_reference_index: u16,
    pub width: u16,
    pub height: u16,
    pub horiz_resolution: u32,
    pub vert_resolution: u32,
    pub frame_count: u16,
    pub compressor_name: Vec<u8>,
    pub children: Vec<Box>,
    pub trailing_bytes: Vec<u8>,
}

impl VisualSampleEntry {
    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + 78 + container_size(&self.children) - BOX_HEADER_SIZE + self.trailing_bytes.len() as u64
    }

    pub(crate) fn decode(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<VisualSampleEntry, Error> {
        sr.skip(6);
        let data_reference_index = sr.u16();
        sr.skip(4);
        sr.skip(12);
        let (width, height) = (sr.u16(), sr.u16());
        let (horiz_resolution, vert_resolution) = (sr.u32(), sr.u32());
        sr.u32();
        let frame_count = sr.u16();
        let name_len = sr.u8();
        if name_len > 31 {
            return msg("too long compressor name length");
        }
        let compressor_name = sr.bytes(u64::from(name_len));
        sr.skip(usize::from(31 - name_len));
        sr.skip(2);
        sr.u16();
        let mut b = VisualSampleEntry {
            name: h.name,
            data_reference_index,
            width,
            height,
            horiz_resolution,
            vert_resolution,
            frame_count,
            compressor_name,
            children: Vec::new(),
            trailing_bytes: Vec::new(),
        };
        let mut pos = start_pos + 86;
        let end = start_pos + h.hdrlen + h.payload_len();
        while pos < end {
            let remaining = end - pos;
            if remaining < BOX_HEADER_SIZE {
                b.trailing_bytes = sr.bytes(remaining);
                break;
            }
            let c = crate::decode::decode_box_sr(pos, sr)
                .map_err(|e| Error::Msg(format!("error decoding childBox of VisualSampleEntry: {e}")))?;
            pos += c.size();
            b.children.push(c);
        }
        sr.finish()?;
        Ok(b)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(self.name, self.size(), &mut t)?;
        t.extend([0u8; 6]);
        t.extend(self.data_reference_index.to_be_bytes());
        t.extend([0u8; 16]);
        t.extend(self.width.to_be_bytes());
        t.extend(self.height.to_be_bytes());
        t.extend(self.horiz_resolution.to_be_bytes());
        t.extend(self.vert_resolution.to_be_bytes());
        t.extend([0u8; 4]);
        t.extend(self.frame_count.to_be_bytes());
        let n = self.compressor_name.len() as u8;
        t.push(n);
        t.extend(&self.compressor_name);
        t.extend(vec![0u8; 31usize.saturating_sub(usize::from(n))]);
        t.extend(0x0018u16.to_be_bytes());
        t.extend(0xffffu16.to_be_bytes());
        for c in &self.children {
            c.encode(&mut t)?;
        }
        t.extend(&self.trailing_bytes);
        within(self.size(), t, out)
    }

    /// `RemoveEncryption`: as for audio, for an `encv` entry.
    pub fn remove_encryption(&mut self) -> Result<Sinf, Error> {
        if &self.name.0 != b"encv" {
            return msg(format!("is not encrypted: {}", self.name));
        }
        let Some(sinf) = self
            .children
            .iter()
            .rev()
            .find_map(|b| if let Box::Sinf(s) = b { Some(s.clone()) } else { None })
        else {
            return msg("does not have sinf box");
        };
        if let Some(i) = self.children.iter().position(|b| matches!(b, Box::Sinf(_))) {
            self.children.remove(i);
        }
        let Some(frma) = sinf.frma() else {
            return msg("sinf has no frma");
        };
        self.name = frma.data_format;
        Ok(sinf)
    }
}
