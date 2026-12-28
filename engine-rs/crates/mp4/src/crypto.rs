//! The boxes that describe encryption: `sinf` and what is inside it, `pssh`, the sample-group boxes, the
//! auxiliary-information boxes and `senc`; and `DecryptInit`, which reads them out of an init segment.

/// How many samples a `senc` may claim beyond what its data holds. Go fills the missing ones with empty entries, so a
/// small excess is kept the same; billions would be gigabytes of nothing.
const MAX_UNBACKED_SAMPLES: u32 = 1 << 20;

use crate::framing::{Error, Fourcc, Header, encode_header, msg};
use crate::init::{AudioSampleEntry, InitSegment, Trex, container_size, decode_children};
use crate::sr::Sr;
use crate::{BOX_HEADER_SIZE, Box};

/// Checks what an encoder wrote against the size the box reported, as the fork's fixed-size writer does: more
/// bytes than that is an error, fewer are simply written.
pub(crate) fn within(size: u64, tmp: Vec<u8>, out: &mut Vec<u8>) -> Result<(), Error> {
    if tmp.len() as u64 > size {
        return msg("slice write out of bounds");
    }
    out.extend(tmp);
    Ok(())
}

fn vf(version: u8, flags: u32) -> [u8; 4] {
    (u32::from(version) << 24).wrapping_add(flags).to_be_bytes()
}

const FLAGS_MASK: u32 = 0x00ff_ffff;

fn four(sr: &mut Sr) -> [u8; 4] {
    [sr.u8(), sr.u8(), sr.u8(), sr.u8()]
}

fn uuid(sr: &mut Sr) -> [u8; 16] {
    let b = sr.bytes(16);
    let mut u = [0u8; 16];
    if b.len() == 16 {
        u.copy_from_slice(&b);
    }
    u
}

// ── frma, schm, tenc, schi, sinf ────────────────────────────────────────────────────────────

/// `frma`: the original format of a protected entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frma {
    pub data_format: Fourcc,
}

impl Frma {
    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Frma, Error> {
        if h.payload_len() != 4 {
            return msg("frma content length is not 4");
        }
        let f = Frma {
            data_format: Fourcc(four(sr)),
        };
        sr.finish()?;
        Ok(f)
    }

    pub fn size(&self) -> u64 {
        12
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"frma"), self.size(), &mut t)?;
        t.extend(self.data_format.0);
        within(self.size(), t, out)
    }
}

/// `schm`: the protection scheme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schm {
    pub version: u8,
    pub flags: u32,
    pub scheme_type: Fourcc,
    pub scheme_version: u32,
    pub scheme_uri: Vec<u8>,
}

impl Schm {
    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Schm, Error> {
        let v = sr.u32();
        let mut b = Schm {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            scheme_type: Fourcc(four(sr)),
            scheme_version: sr.u32(),
            scheme_uri: Vec::new(),
        };
        if b.flags & 1 != 0 {
            b.scheme_uri = sr.zero_terminated(h.payload_len());
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        20 + if self.flags & 1 != 0 {
            self.scheme_uri.len() as u64 + 1
        } else {
            0
        }
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"schm"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend(self.scheme_type.0);
        t.extend(self.scheme_version.to_be_bytes());
        if self.flags & 1 != 0 {
            t.extend(&self.scheme_uri);
            t.push(0);
        }
        within(self.size(), t, out)
    }
}

/// `tenc`: the default track encryption parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tenc {
    pub version: u8,
    pub flags: u32,
    pub default_crypt_byte_block: u8,
    pub default_skip_byte_block: u8,
    pub default_is_protected: u8,
    pub default_per_sample_iv_size: u8,
    pub default_kid: [u8; 16],
    pub default_constant_iv: Vec<u8>,
}

impl Tenc {
    fn has_constant_iv(&self) -> bool {
        self.default_is_protected == 1 && self.default_per_sample_iv_size == 0
    }

    pub(crate) fn decode(sr: &mut Sr) -> Result<Tenc, Error> {
        let v = sr.u32();
        let version = (v >> 24) as u8;
        sr.u8();
        let (mut crypt, mut skip) = (0, 0);
        if version == 0 {
            sr.u8();
        } else {
            let info = sr.u8();
            crypt = info >> 4;
            skip = info & 0x0f;
        }
        let mut t = Tenc {
            version,
            flags: v & FLAGS_MASK,
            default_crypt_byte_block: crypt,
            default_skip_byte_block: skip,
            default_is_protected: sr.u8(),
            default_per_sample_iv_size: sr.u8(),
            default_kid: [0; 16],
            default_constant_iv: Vec::new(),
        };
        t.default_kid = uuid(sr);
        if t.has_constant_iv() {
            let n = u64::from(sr.u8());
            t.default_constant_iv = sr.bytes(n);
        }
        sr.finish()?;
        Ok(t)
    }

    pub fn size(&self) -> u64 {
        32 + if self.has_constant_iv() {
            1 + self.default_constant_iv.len() as u64
        } else {
            0
        }
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"tenc"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.push(0);
        t.push(if self.version == 0 {
            0
        } else {
            self.default_crypt_byte_block << 4 | self.default_skip_byte_block
        });
        t.push(self.default_is_protected);
        t.push(self.default_per_sample_iv_size);
        t.extend(self.default_kid);
        if self.has_constant_iv() {
            t.push(self.default_constant_iv.len() as u8);
            t.extend(&self.default_constant_iv);
        }
        within(self.size(), t, out)
    }
}

macro_rules! plain_container {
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
                encode_header(Fourcc(*$typ), self.size(), out)?;
                for c in &self.children {
                    c.encode(out)?;
                }
                Ok(())
            }

            pub(crate) fn decode(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<$name, Error> {
                let children = decode_children(start_pos + 8, start_pos + h.size, sr)?;
                sr.finish()?;
                Ok($name { children })
            }
        }
    };
}

plain_container!(Schi, b"schi", "`schi`: scheme information, which holds the `tenc`.");
plain_container!(Sinf, b"sinf", "`sinf`: protection scheme information.");

impl Schi {
    pub fn tenc(&self) -> Option<&Tenc> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Tenc(t) = b { Some(t) } else { None })
    }
}

impl Sinf {
    pub fn frma(&self) -> Option<&Frma> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Frma(t) = b { Some(t) } else { None })
    }

    pub fn schm(&self) -> Option<&Schm> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Schm(t) = b { Some(t) } else { None })
    }

    pub fn schi(&self) -> Option<&Schi> {
        self.children
            .iter()
            .rev()
            .find_map(|b| if let Box::Schi(t) = b { Some(t) } else { None })
    }
}

// ── pssh ────────────────────────────────────────────────────────────────────────────────────

/// `pssh`: protection system specific header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pssh {
    pub version: u8,
    pub flags: u32,
    pub system_id: [u8; 16],
    pub kids: Vec<[u8; 16]>,
    pub data: Vec<u8>,
}

impl Pssh {
    pub(crate) fn decode(sr: &mut Sr) -> Result<Pssh, Error> {
        let v = sr.u32();
        let mut b = Pssh {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            system_id: uuid(sr),
            kids: Vec::new(),
            data: Vec::new(),
        };
        if b.version > 0 {
            let n = sr.u32();
            for _ in 0..n {
                b.kids.push(uuid(sr));
                sr.finish()?;
            }
        }
        let len = u64::from(sr.u32());
        if len > 0 {
            b.data = sr.bytes(len);
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        let mut s = 12 + 16 + 4 + self.data.len() as u64;
        if self.version > 0 {
            s += 4 + 16 * self.kids.len() as u64;
        }
        s
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"pssh"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend(self.system_id);
        if self.version > 0 {
            t.extend((self.kids.len() as u32).to_be_bytes());
            for k in &self.kids {
                t.extend(k);
            }
        }
        t.extend((self.data.len() as u32).to_be_bytes());
        t.extend(&self.data);
        within(self.size(), t, out)
    }
}

// ── sbgp, sgpd ──────────────────────────────────────────────────────────────────────────────

/// `sbgp`: sample to group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sbgp {
    pub version: u8,
    pub flags: u32,
    pub grouping_type: Fourcc,
    pub grouping_type_parameter: u32,
    pub sample_counts: Vec<u32>,
    pub group_description_indices: Vec<u32>,
}

impl Sbgp {
    fn expected_size(&self, entry_count: u32) -> u64 {
        let mut s = BOX_HEADER_SIZE + 12;
        if self.version == 1 {
            s += 4;
        }
        s + 8 * u64::from(entry_count)
    }

    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Sbgp, Error> {
        let v = sr.u32();
        let mut b = Sbgp {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            grouping_type: Fourcc(four(sr)),
            grouping_type_parameter: 0,
            sample_counts: Vec::new(),
            group_description_indices: Vec::new(),
        };
        if b.version == 1 {
            b.grouping_type_parameter = sr.u32();
        }
        let n = sr.u32();
        if h.size != b.expected_size(n) {
            return msg(format!("sbgp: expected size {}, got {}", b.expected_size(n), h.size));
        }
        for _ in 0..n {
            b.sample_counts.push(sr.u32());
            b.group_description_indices.push(sr.u32());
            sr.finish()?;
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        self.expected_size(self.group_description_indices.len() as u32)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"sbgp"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend(self.grouping_type.0);
        if self.version == 1 {
            t.extend(self.grouping_type_parameter.to_be_bytes());
        }
        t.extend((self.sample_counts.len() as u32).to_be_bytes());
        for (c, i) in self.sample_counts.iter().zip(&self.group_description_indices) {
            t.extend(c.to_be_bytes());
            t.extend(i.to_be_bytes());
        }
        within(self.size(), t, out)
    }
}

/// An entry of an `sgpd`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SampleGroupEntry {
    Seig {
        crypt_byte_block: u8,
        skip_byte_block: u8,
        is_protected: u8,
        per_sample_iv_size: u8,
        kid: [u8; 16],
        constant_iv: Vec<u8>,
    },
    Roll {
        roll_distance: i16,
    },
    Rap {
        num_leading_samples_known: u8,
        num_leading_samples: u8,
    },
    Alst {
        roll_count: u16,
        first_output_sample: u16,
        sample_offset: Vec<u32>,
        num_output_samples: Vec<u16>,
        num_total_samples: Vec<u16>,
    },
    Unknown {
        name: Fourcc,
        data: Vec<u8>,
    },
}

impl SampleGroupEntry {
    pub fn size(&self) -> u64 {
        match self {
            SampleGroupEntry::Seig {
                is_protected,
                per_sample_iv_size,
                constant_iv,
                ..
            } => {
                20 + if *is_protected == 1 && *per_sample_iv_size == 0 {
                    1 + constant_iv.len() as u64
                } else {
                    0
                }
            }
            SampleGroupEntry::Roll { .. } => 2,
            SampleGroupEntry::Rap { .. } => 1,
            SampleGroupEntry::Alst {
                sample_offset,
                num_output_samples,
                num_total_samples,
                ..
            } => (4 + 4 * sample_offset.len() + 2 * num_output_samples.len() + 2 * num_total_samples.len()) as u64,
            SampleGroupEntry::Unknown { data, .. } => data.len() as u64,
        }
    }

    fn decode(name: Fourcc, length: u32, sr: &mut Sr) -> Result<SampleGroupEntry, Error> {
        match &name.0 {
            b"seig" => {
                sr.u8();
                let two = sr.u8();
                let (is_protected, per_sample_iv_size) = (sr.u8(), sr.u8());
                let kid = uuid(sr);
                let mut constant_iv = Vec::new();
                if is_protected == 1 && per_sample_iv_size == 0 {
                    let n = u64::from(sr.u8());
                    constant_iv = sr.bytes(n);
                }
                let e = SampleGroupEntry::Seig {
                    crypt_byte_block: two >> 4,
                    skip_byte_block: two & 0xf,
                    is_protected,
                    per_sample_iv_size,
                    kid,
                    constant_iv,
                };
                if u64::from(length) != e.size() {
                    return msg(format!(
                        "seig: given length {length} different from calculated size {}",
                        e.size()
                    ));
                }
                sr.finish()?;
                Ok(e)
            }
            b"roll" => {
                let e = SampleGroupEntry::Roll {
                    roll_distance: sr.i16(),
                };
                sr.finish()?;
                Ok(e)
            }
            b"rap " => {
                let b = sr.u8();
                sr.finish()?;
                Ok(SampleGroupEntry::Rap {
                    num_leading_samples_known: b >> 7,
                    num_leading_samples: b & 0x7f,
                })
            }
            b"alst" => {
                let roll_count = sr.u16();
                let first_output_sample = sr.u16();
                let mut sample_offset = Vec::new();
                for _ in 0..roll_count {
                    sample_offset.push(sr.u32());
                }
                let mut e = SampleGroupEntry::Alst {
                    roll_count,
                    first_output_sample,
                    sample_offset,
                    num_output_samples: Vec::new(),
                    num_total_samples: Vec::new(),
                };
                // A length smaller than the entry wraps to billions; no more pairs can exist than the data holds.
                let remaining = ((length.wrapping_sub(e.size() as u32) as i64) / 4).min(sr.remaining() as i64 / 4);
                if remaining > 0 {
                    let (mut out, mut tot) = (Vec::new(), Vec::new());
                    for _ in 0..remaining {
                        out.push(sr.u16());
                        tot.push(sr.u16());
                    }
                    if let SampleGroupEntry::Alst {
                        num_output_samples,
                        num_total_samples,
                        ..
                    } = &mut e
                    {
                        *num_output_samples = out;
                        *num_total_samples = tot;
                    }
                }
                sr.finish()?;
                Ok(e)
            }
            _ => {
                let data = sr.bytes(u64::from(length));
                sr.finish()?;
                Ok(SampleGroupEntry::Unknown { name, data })
            }
        }
    }

    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            SampleGroupEntry::Seig {
                crypt_byte_block,
                skip_byte_block,
                is_protected,
                per_sample_iv_size,
                kid,
                constant_iv,
            } => {
                out.push(0);
                out.push(crypt_byte_block << 4 | skip_byte_block);
                out.push(*is_protected);
                out.push(*per_sample_iv_size);
                out.extend(kid);
                if *is_protected == 1 && *per_sample_iv_size == 0 {
                    out.push(constant_iv.len() as u8);
                    out.extend(constant_iv);
                }
            }
            SampleGroupEntry::Roll { roll_distance } => out.extend(roll_distance.to_be_bytes()),
            SampleGroupEntry::Rap {
                num_leading_samples_known,
                num_leading_samples,
            } => out.push(num_leading_samples_known << 7 | num_leading_samples),
            SampleGroupEntry::Alst {
                roll_count,
                first_output_sample,
                sample_offset,
                num_output_samples,
                num_total_samples,
            } => {
                out.extend(roll_count.to_be_bytes());
                out.extend(first_output_sample.to_be_bytes());
                for o in sample_offset {
                    out.extend(o.to_be_bytes());
                }
                for (a, b) in num_output_samples.iter().zip(num_total_samples) {
                    out.extend(a.to_be_bytes());
                    out.extend(b.to_be_bytes());
                }
            }
            SampleGroupEntry::Unknown { data, .. } => out.extend(data),
        }
    }
}

/// `sgpd`: sample group description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sgpd {
    pub version: u8,
    pub flags: u32,
    pub grouping_type: Fourcc,
    pub default_length: u32,
    pub default_group_description_index: u32,
    pub description_lengths: Vec<u32>,
    pub entries: Vec<SampleGroupEntry>,
}

impl Sgpd {
    pub(crate) fn decode(sr: &mut Sr) -> Result<Sgpd, Error> {
        let v = sr.u32();
        let mut b = Sgpd {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            grouping_type: Fourcc(four(sr)),
            default_length: 0,
            default_group_description_index: 0,
            description_lengths: Vec::new(),
            entries: Vec::new(),
        };
        if b.version >= 1 {
            b.default_length = sr.u32();
        }
        if b.version >= 2 {
            b.default_group_description_index = sr.u32();
        }
        let n = sr.u32();
        for _ in 0..n {
            let mut len = b.default_length;
            if b.version >= 1 && b.default_length == 0 {
                len = sr.u32();
                b.description_lengths.push(len);
            }
            if len == 0 {
                return msg("sgpd: invalid descriptionLength of 0");
            }
            b.entries.push(SampleGroupEntry::decode(b.grouping_type, len, sr)?);
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        let mut s = BOX_HEADER_SIZE + 12;
        if self.version >= 1 {
            s += 4;
        }
        if self.version >= 2 {
            s += 4;
        }
        if self.version >= 1 {
            if self.default_length != 0 {
                s += (self.entries.len() as u64).wrapping_mul(u64::from(self.default_length));
            } else {
                for l in &self.description_lengths {
                    s += 4 + u64::from(*l);
                }
            }
        }
        s
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"sgpd"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        t.extend(self.grouping_type.0);
        if self.version >= 1 {
            t.extend(self.default_length.to_be_bytes());
        }
        if self.version >= 2 {
            t.extend(self.default_group_description_index.to_be_bytes());
        }
        t.extend((self.entries.len() as u32).to_be_bytes());
        for (i, e) in self.entries.iter().enumerate() {
            if self.default_length == 0 {
                match self.description_lengths.get(i) {
                    Some(l) => t.extend(l.to_be_bytes()),
                    None => return msg("index out of range"),
                }
            }
            e.encode(&mut t);
        }
        within(self.size(), t, out)
    }
}

// ── saiz, saio ──────────────────────────────────────────────────────────────────────────────

/// `saiz`: sample auxiliary information sizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saiz {
    pub version: u8,
    pub flags: u32,
    pub aux_info_type: Fourcc,
    pub aux_info_type_parameter: u32,
    pub sample_count: u32,
    pub sample_info: Vec<u8>,
    pub default_sample_info_size: u8,
}

impl Saiz {
    fn expected_size(&self) -> u64 {
        let mut s = BOX_HEADER_SIZE + 9;
        if self.flags & 1 != 0 {
            s += 8;
        }
        if self.default_sample_info_size == 0 {
            s += u64::from(self.sample_count);
        }
        s
    }

    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Saiz, Error> {
        let v = sr.u32();
        let mut b = Saiz {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            aux_info_type: Fourcc([0; 4]),
            aux_info_type_parameter: 0,
            sample_count: 0,
            sample_info: Vec::new(),
            default_sample_info_size: 0,
        };
        if b.flags & 1 != 0 {
            b.aux_info_type = Fourcc(four(sr));
            b.aux_info_type_parameter = sr.u32();
        }
        b.default_sample_info_size = sr.u8();
        b.sample_count = sr.u32();
        if h.size != b.expected_size() {
            return msg(format!("saiz: expected size {}, got {}", b.expected_size(), h.size));
        }
        if b.default_sample_info_size == 0 {
            for _ in 0..b.sample_count {
                b.sample_info.push(sr.u8());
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
        encode_header(Fourcc(*b"saiz"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        if self.flags & 1 != 0 {
            t.extend(self.aux_info_type.0);
            t.extend(self.aux_info_type_parameter.to_be_bytes());
        }
        t.push(self.default_sample_info_size);
        t.extend(self.sample_count.to_be_bytes());
        if self.default_sample_info_size == 0 {
            for i in 0..self.sample_count as usize {
                match self.sample_info.get(i) {
                    Some(b) => t.push(*b),
                    None => return msg("index out of range"),
                }
            }
        }
        within(self.size(), t, out)
    }
}

/// `saio`: sample auxiliary information offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saio {
    pub version: u8,
    pub flags: u32,
    pub aux_info_type: Fourcc,
    pub aux_info_type_parameter: u32,
    pub offset: Vec<i64>,
}

impl Saio {
    fn expected_size(&self, entry_count: u32) -> u64 {
        let mut s = BOX_HEADER_SIZE + 8;
        if self.flags & 1 != 0 {
            s += 8;
        }
        s + if self.version == 0 { 4 } else { 8 } * u64::from(entry_count)
    }

    pub(crate) fn decode(h: &Header, sr: &mut Sr) -> Result<Saio, Error> {
        let v = sr.u32();
        let mut b = Saio {
            version: (v >> 24) as u8,
            flags: v & FLAGS_MASK,
            aux_info_type: Fourcc([0; 4]),
            aux_info_type_parameter: 0,
            offset: Vec::new(),
        };
        if b.flags & 1 != 0 {
            b.aux_info_type = Fourcc(four(sr));
            b.aux_info_type_parameter = sr.u32();
        }
        let n = sr.u32();
        if h.size != b.expected_size(n) {
            return msg(format!("saio: expected size {}, got {}", b.expected_size(n), h.size));
        }
        for _ in 0..n {
            b.offset
                .push(if b.version == 0 { i64::from(sr.i32()) } else { sr.i64() });
            sr.finish()?;
        }
        sr.finish()?;
        Ok(b)
    }

    pub fn size(&self) -> u64 {
        self.expected_size(self.offset.len() as u32)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut t = Vec::new();
        encode_header(Fourcc(*b"saio"), self.size(), &mut t)?;
        t.extend(vf(self.version, self.flags));
        if self.flags & 1 != 0 {
            t.extend(self.aux_info_type.0);
            t.extend(self.aux_info_type_parameter.to_be_bytes());
        }
        t.extend((self.offset.len() as u32).to_be_bytes());
        for o in &self.offset {
            if self.version == 0 {
                t.extend((*o as i32).to_be_bytes());
            } else {
                t.extend(o.to_be_bytes());
            }
        }
        within(self.size(), t, out)
    }
}

// ── senc ────────────────────────────────────────────────────────────────────────────────────

/// The flag that says `senc` entries carry subsample ranges.
pub const USE_SUB_SAMPLE_ENCRYPTION: u32 = 0x2;

/// A clear range followed by a protected one inside a sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubSamplePattern {
    pub bytes_of_clear_data: u16,
    pub bytes_of_protected_data: u32,
}

/// `senc`: per-sample IVs and subsample ranges. Read raw first and parsed later, because the IV size is only
/// known from the `tenc` of the track it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Senc {
    pub version: u8,
    read_but_not_parsed: bool,
    per_sample_iv_size: u8,
    pub flags: u32,
    pub sample_count: u32,
    pub start_pos: u64,
    raw_data: Vec<u8>,
    pub ivs: Vec<Vec<u8>>,
    pub sub_samples: Vec<Vec<SubSamplePattern>>,
    read_box_size: u64,
}

impl Senc {
    pub(crate) fn decode(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<Senc, Error> {
        if h.size < 16 {
            return msg(format!("box size {} less than min size 16", h.size));
        }
        let v = sr.u32();
        let version = (v >> 24) as u8;
        if version > 0 {
            return msg(format!("version {version} not supported"));
        }
        let flags = v & FLAGS_MASK;
        let sample_count = sr.u32();
        if flags & USE_SUB_SAMPLE_ENCRYPTION != 0 && (h.size - 16) < 2 * u64::from(sample_count) {
            return msg(format!(
                "box size {} too small for {sample_count} samples and subSampleEncryption",
                h.size
            ));
        }
        // A large-size header takes 8 more of those 16 bytes, so the version and count may not fit.
        let Some(raw_len) = h.payload_len().checked_sub(8) else {
            return msg(format!("box size {} less than min size 24 with a large header", h.size));
        };
        let raw_data = sr.bytes(raw_len);
        let mut s = Senc {
            version,
            read_but_not_parsed: true,
            per_sample_iv_size: 0,
            flags,
            sample_count,
            start_pos,
            raw_data,
            ivs: Vec::new(),
            sub_samples: Vec::new(),
            read_box_size: h.size,
        };
        if s.sample_count == 0 || s.raw_data.is_empty() {
            s.read_but_not_parsed = false;
        }
        sr.finish()?;
        Ok(s)
    }

    pub fn read_but_not_parsed(&self) -> bool {
        self.read_but_not_parsed
    }

    pub fn per_sample_iv_size(&self) -> usize {
        usize::from(self.per_sample_iv_size)
    }

    /// The flags as they are written: the subsample flag is set when any sample has subsamples.
    fn effective_flags(&self) -> u32 {
        if self.sub_samples.iter().any(|s| !s.is_empty()) {
            self.flags | USE_SUB_SAMPLE_ENCRYPTION
        } else {
            self.flags
        }
    }

    /// `ParseReadBox`: reads the raw payload now that the IV size is known (0 means infer it).
    pub fn parse_read_box(&mut self, per_sample_iv_size: u8) -> Result<(), Error> {
        if !self.read_but_not_parsed {
            return msg("senc box already parsed");
        }
        let mut ivs = per_sample_iv_size;
        if ivs != 0 {
            self.per_sample_iv_size = ivs;
        }
        let raw = std::mem::take(&mut self.raw_data);
        let mut sr = Sr::new(&raw);
        let left = sr.remaining() as u32;
        let result = (|| {
            if self.flags & USE_SUB_SAMPLE_ENCRYPTION == 0 {
                if ivs == 0 {
                    ivs = (left / self.sample_count) as u8;
                    self.per_sample_iv_size = ivs;
                }
                self.ivs = Vec::new();
                match ivs {
                    0 => {}
                    8 | 16 => {
                        // A count of billions would push billions of empty vectors before the data ran out.
                        if u64::from(self.sample_count) * u64::from(ivs) > sr.remaining() as u64
                            && self.sample_count > MAX_UNBACKED_SAMPLES
                        {
                            return msg(format!(
                                "senc: {} samples do not fit in {} bytes",
                                self.sample_count, left
                            ));
                        }
                        for _ in 0..self.sample_count {
                            self.ivs.push(sr.bytes(u64::from(ivs)));
                        }
                    }
                    n => return msg(format!("strange derived PerSampleIVSize: {n}")),
                }
                self.read_but_not_parsed = false;
                return Ok(());
            }
            if ivs != 0 {
                if !self.parse_and_fill(&mut sr, ivs) {
                    return msg(format!("error decoding senc with perSampleIVSize = {ivs}"));
                }
                self.read_but_not_parsed = false;
                return Ok(());
            }
            let start = sr.pos();
            let mut ok = false;
            for size in [0u8, 8, 16] {
                sr.set_pos(start);
                ok = self.parse_and_fill(&mut sr, size);
                if ok {
                    break;
                }
            }
            if !ok {
                return msg("could not decode senc");
            }
            self.read_but_not_parsed = false;
            Ok(())
        })();
        self.raw_data = raw;
        result
    }

    fn parse_and_fill(&mut self, sr: &mut Sr, iv_size: u8) -> bool {
        let mut ok = true;
        if self.sample_count as usize > sr.remaining() && self.sample_count > MAX_UNBACKED_SAMPLES {
            return false; // every sample takes at least a byte, so this count cannot be real
        }
        self.sub_samples = vec![Vec::new(); self.sample_count as usize];
        for i in 0..self.sample_count as usize {
            if iv_size > 0 {
                if sr.remaining() < usize::from(iv_size) {
                    ok = false;
                    break;
                }
                self.ivs.push(sr.bytes(u64::from(iv_size)));
            }
            if sr.remaining() < 2 {
                ok = false;
                break;
            }
            let n = usize::from(sr.u16());
            if sr.remaining() < n * 6 {
                ok = false;
                break;
            }
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                v.push(SubSamplePattern {
                    bytes_of_clear_data: sr.u16(),
                    bytes_of_protected_data: sr.u32(),
                });
            }
            self.sub_samples[i] = v;
        }
        if !ok || sr.remaining() != 0 {
            self.ivs = Vec::new();
            self.sub_samples = Vec::new();
            ok = false;
        }
        self.per_sample_iv_size = iv_size;
        ok
    }

    pub fn size(&self) -> u64 {
        if self.read_box_size > 0 {
            self.read_box_size
        } else {
            self.calc_size()
        }
    }

    fn calc_size(&self) -> u64 {
        let flags = self.effective_flags();
        let mut total = BOX_HEADER_SIZE + 8;
        // Multiplied, not counted: a box without IVs or subsamples may claim billions of samples.
        let samples = u64::from(self.sample_count);
        total += samples * u64::from(self.per_sample_iv_size);
        if flags & USE_SUB_SAMPLE_ENCRYPTION != 0 {
            let listed = self.sub_samples.iter().take(self.sample_count as usize);
            total += 2 * samples + 6 * listed.map(|s| s.len() as u64).sum::<u64>();
        }
        total
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        let flags = self.effective_flags();
        let mut t = Vec::new();
        encode_header(Fourcc(*b"senc"), self.size(), &mut t)?;
        t.extend(vf(self.version, flags));
        t.extend(self.sample_count.to_be_bytes());
        if self.read_but_not_parsed {
            t.extend(&self.raw_data);
            return within(self.size(), t, out);
        }
        // With neither IVs nor subsamples there is nothing to write per sample, however many are claimed.
        let empty = self.per_sample_iv_size == 0 && flags & USE_SUB_SAMPLE_ENCRYPTION == 0;
        for i in 0..if empty { 0 } else { self.sample_count as usize } {
            if self.per_sample_iv_size > 0 {
                match self.ivs.get(i) {
                    Some(iv) => t.extend(iv),
                    None => return msg("index out of range"),
                }
            }
            if flags & USE_SUB_SAMPLE_ENCRYPTION != 0 {
                let subs = self
                    .sub_samples
                    .get(i)
                    .ok_or_else(|| Error::Msg("index out of range".into()))?;
                t.extend((subs.len() as u16).to_be_bytes());
                for s in subs {
                    t.extend(s.bytes_of_clear_data.to_be_bytes());
                    t.extend(s.bytes_of_protected_data.to_be_bytes());
                }
            }
        }
        within(self.size(), t, out)
    }
}

// ── removing encryption, DecryptInit ────────────────────────────────────────────────────────

impl AudioSampleEntry {
    /// `RemoveEncryption`: drops the first `sinf`, restores the original format name, and returns the `sinf`
    /// the entry's cache pointed at (its last one).
    pub fn remove_encryption(&mut self) -> Result<Sinf, Error> {
        if &self.name.0 != b"enca" {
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

impl crate::Moov {
    /// `RemovePsshs`: takes every `pssh` child out of the box.
    pub fn remove_psshs(&mut self) -> Vec<Pssh> {
        let mut out = Vec::new();
        let mut kept = Vec::with_capacity(self.children.len());
        for c in std::mem::take(&mut self.children) {
            match c {
                Box::Pssh(p) => out.push(p),
                c => kept.push(c),
            }
        }
        self.children = kept;
        out
    }
}

/// What it takes to decrypt one track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecryptTrackInfo {
    pub track_id: u32,
    pub sinf: Option<Sinf>,
    pub trex: Option<Trex>,
    pub psshs: Vec<Pssh>,
}

/// What `DecryptInit` found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DecryptInfo {
    pub psshs: Vec<Pssh>,
    pub track_infos: Vec<DecryptTrackInfo>,
}

/// `DecryptInit`: reads the protection of every track out of the init segment and strips it from the sample
/// entries (and the `pssh` boxes from the `moov`). On an error the infos found so far come back with it, as the
/// fork returns them.
pub fn decrypt_init(init: &mut InitSegment) -> (DecryptInfo, Option<Error>) {
    let mut di = DecryptInfo::default();
    let Some(moov) = init.moov_mut() else {
        return (di, Some(Error::Msg("init segment has no moov".into())));
    };
    for trak in moov.traks_mut() {
        let Some(track_id) = trak.tkhd().map(|t| t.track_id) else {
            return (di, Some(Error::Msg("trak has no tkhd".into())));
        };
        let Some(stsd) = trak
            .mdia_mut()
            .and_then(|m| m.minf_mut())
            .and_then(|m| m.stbl_mut())
            .and_then(|m| m.stsd_mut())
        else {
            return (di, Some(Error::Msg("trak has no stsd".into())));
        };
        let mut scheme_type: Vec<u8> = Vec::new();
        for child in &mut stsd.children {
            match child {
                Box::Audio(a) if &a.name.0 == b"enca" => {
                    let sinf = match a.remove_encryption() {
                        Ok(s) => s,
                        Err(e) => return (di, Some(e)),
                    };
                    let Some(schm) = sinf.schm() else {
                        return (di, Some(Error::Msg("sinf has no schm".into())));
                    };
                    scheme_type = schm.scheme_type.0.to_vec();
                    di.track_infos.push(DecryptTrackInfo {
                        track_id,
                        sinf: Some(sinf),
                        trex: None,
                        psshs: Vec::new(),
                    });
                }
                Box::Visual(v) if &v.name.0 == b"encv" => {
                    let sinf = match v.remove_encryption() {
                        Ok(s) => s,
                        Err(e) => return (di, Some(e)),
                    };
                    let Some(schm) = sinf.schm() else {
                        return (di, Some(Error::Msg("sinf has no schm".into())));
                    };
                    scheme_type = schm.scheme_type.0.to_vec();
                    di.track_infos.push(DecryptTrackInfo {
                        track_id,
                        sinf: Some(sinf),
                        trex: None,
                        psshs: Vec::new(),
                    });
                }
                _ => {}
            }
        }
        if !scheme_type.is_empty() && scheme_type != b"cenc" && scheme_type != b"cbcs" {
            return (
                di,
                Some(Error::Msg(format!(
                    "scheme type {} not supported",
                    String::from_utf8_lossy(&scheme_type)
                ))),
            );
        }
        if scheme_type.is_empty() {
            di.track_infos.push(DecryptTrackInfo {
                track_id,
                sinf: None,
                trex: None,
                psshs: Vec::new(),
            });
        }
    }
    let Some(mvex) = moov.mvex() else {
        return (di, Some(Error::Msg("init segment has no mvex".into())));
    };
    let trexs: Vec<Trex> = mvex
        .children
        .iter()
        .filter_map(|b| if let Box::Trex(t) = b { Some(t.clone()) } else { None })
        .collect();
    for trex in trexs {
        if let Some(ti) = di.track_infos.iter_mut().find(|t| t.track_id == trex.track_id) {
            ti.trex = Some(trex);
        }
    }
    di.psshs = moov.remove_psshs();
    (di, None)
}

// ── decrypting with a key we hold ───────────────────────────────────────────────────────────

use aes::cipher::{BlockDecryptMut, KeyIvInit, StreamCipher, generic_array::GenericArray};

fn bad_key(len: usize) -> Error {
    Error::Msg(format!("crypto/aes: invalid key size {len}"))
}

/// `CryptSampleCenc`: AES-CTR over the protected ranges (the whole sample without subsamples).
pub fn crypt_sample_cenc(
    sample: &mut [u8],
    key: &[u8],
    iv: &[u8],
    sub_samples: &[SubSamplePattern],
) -> Result<(), Error> {
    macro_rules! run {
        ($aes:ty) => {{
            let mut stream = ctr::Ctr128BE::<$aes>::new_from_slices(key, iv)
                .map_err(|_| Error::Msg("cipher.NewCTR: IV length must equal block size".into()))?;
            if sub_samples.is_empty() {
                stream.apply_keystream(sample);
            } else {
                let mut pos: u32 = 0;
                for ss in sub_samples {
                    pos = pos.wrapping_add(u32::from(ss.bytes_of_clear_data));
                    let n = ss.bytes_of_protected_data;
                    if n > 0 {
                        let (a, b) = (pos as usize, pos as usize + n as usize);
                        if b > sample.len() {
                            return msg("slice bounds out of range");
                        }
                        stream.apply_keystream(&mut sample[a..b]);
                        pos = pos.wrapping_add(n);
                    }
                }
            }
        }};
    }
    match key.len() {
        16 => run!(aes::Aes128),
        24 => run!(aes::Aes192),
        32 => run!(aes::Aes256),
        n => return Err(bad_key(n)),
    }
    Ok(())
}

/// One in-place CBC decryption of a protected range: the whole blocks if `skip` is 0, else `crypt` bytes in every
/// `crypt + skip`, the chain carried across them.
fn cbcs_crypt(data: &mut [u8], key: &[u8], iv: &[u8], crypt: usize, skip: usize) -> Result<(), Error> {
    macro_rules! run {
        ($aes:ty) => {{
            let mut c = cbc::Decryptor::<$aes>::new_from_slices(key, iv)
                .map_err(|_| Error::Msg("cipher.NewCBCDecrypter: IV length must equal block size".into()))?;
            let mut blocks = |d: &mut [u8]| {
                for b in d.as_chunks_mut::<16>().0 {
                    c.decrypt_block_mut(GenericArray::from_mut_slice(b));
                }
            };
            if skip == 0 {
                let n = data.len() & !0xf;
                blocks(&mut data[..n]);
            } else {
                let (size, mut pos) = (data.len(), 0usize);
                while size - pos >= crypt {
                    blocks(&mut data[pos..pos + crypt]);
                    pos += crypt;
                    if size - pos < skip {
                        break;
                    }
                    pos += skip;
                }
            }
        }};
    }
    match key.len() {
        16 => run!(aes::Aes128),
        24 => run!(aes::Aes192),
        32 => run!(aes::Aes256),
        n => return Err(bad_key(n)),
    }
    Ok(())
}

/// `DecryptSampleCbcs`.
pub fn decrypt_sample_cbcs(
    sample: &mut [u8],
    key: &[u8],
    iv: &[u8],
    sub_samples: &[SubSamplePattern],
    tenc: &Tenc,
) -> Result<(), Error> {
    let crypt = usize::from(tenc.default_crypt_byte_block) * 16;
    let skip = usize::from(tenc.default_skip_byte_block) * 16;
    if sub_samples.is_empty() {
        return cbcs_crypt(sample, key, iv, crypt, skip);
    }
    let mut pos: u32 = 0;
    for ss in sub_samples {
        pos = pos.wrapping_add(u32::from(ss.bytes_of_clear_data));
        if ss.bytes_of_protected_data > 0 {
            let (a, b) = (pos as usize, pos as usize + ss.bytes_of_protected_data as usize);
            if b > sample.len() {
                return msg("slice bounds out of range");
            }
            cbcs_crypt(&mut sample[a..b], key, iv, crypt, skip)?;
        }
        pos = pos.wrapping_add(ss.bytes_of_protected_data);
    }
    Ok(())
}

impl crate::Traf {
    /// `ParseReadSenc`: parses the `senc` once the IV size is known, from the `tenc` default or, when the track
    /// has a one-entry `seig` sample group, from that.
    pub fn parse_read_senc(&mut self, default_iv_size: u8, moof_start_pos: u64) -> Result<(), Error> {
        let senc_start = match self.senc() {
            Some(s) => s.start_pos,
            None => return msg("no senc box or uuid senc box"),
        };
        if let Some(saio) = self
            .children
            .iter()
            .rev()
            .find_map(|b| if let Box::Saio(s) = b { Some(s) } else { None })
        {
            let Some(first) = saio.offset.first() else {
                return msg("index out of range");
            };
            let pos = first.wrapping_add(moof_start_pos as i64);
            if pos as u64 != senc_start + 16 {
                return msg(format!(
                    "offset from saio ({pos}) relative moof start differs from senc data start {}",
                    senc_start + 16
                ));
            }
        }
        let mut iv_size = default_iv_size;
        let sbgp = self
            .children
            .iter()
            .rev()
            .find_map(|b| if let Box::Sbgp(s) = b { Some(s) } else { None });
        let sgpd = self
            .children
            .iter()
            .rev()
            .find_map(|b| if let Box::Sgpd(s) = b { Some(s) } else { None });
        if let (Some(sbgp), Some(sgpd)) = (sbgp, sgpd)
            && &sbgp.grouping_type.0 == b"seig"
            && &sgpd.grouping_type.0 == b"seig"
        {
            if sbgp.sample_counts.len() != 1 {
                return msg(format!(
                    "sbgp entries = {}, only 1 supported for now",
                    sbgp.sample_counts.len()
                ));
            }
            let nr = sbgp.group_description_indices[0];
            if nr != 65536 + 1 {
                return msg("sgpd entry number must be first inside = 65536 + 1");
            }
            match sgpd.entries.get((nr - 65536 - 1) as usize) {
                Some(SampleGroupEntry::Seig { per_sample_iv_size, .. }) => iv_size = *per_sample_iv_size,
                _ => return msg("sgpd entry is not a seig entry"),
            }
        }
        self.senc_mut()
            .ok_or_else(|| Error::Msg("no senc box or uuid senc box".into()))?
            .parse_read_box(iv_size)
    }
}

/// `DecryptFragment` of the `mp4` package: decrypts a fragment in place with a key held here (`cenc` AES-CTR or
/// `cbcs`), then drops the encryption boxes and the `pssh` and moves the run data offsets by what that removed.
pub fn decrypt_fragment(frag: &mut crate::Fragment, di: &DecryptInfo, key: &[u8]) -> Result<(), Error> {
    let Some(n_trafs) = frag.moof().map(|m| m.trafs().count()) else {
        return msg("fragment has no moof");
    };
    let moof_start = frag.moof().map_or(0, |m| m.start_pos);
    let mut removed = 0u64;
    for i in 0..n_trafs {
        let Some(track_id) = frag
            .moof()
            .and_then(|m| m.trafs().nth(i))
            .and_then(|t| t.tfhd())
            .map(|t| t.track_id)
        else {
            return msg("traf without tfhd");
        };
        let ti = di.track_infos.iter().find(|t| t.track_id == track_id);
        let Some(sinf) = ti.and_then(|t| t.sinf.as_ref()) else {
            continue;
        };
        let Some(schm) = sinf.schm() else {
            return msg("sinf has no schm");
        };
        let scheme: Vec<u8> = schm.scheme_type.0.to_vec();
        if scheme != b"cenc" && scheme != b"cbcs" {
            return msg(format!(
                "scheme type {} not supported",
                String::from_utf8_lossy(&scheme)
            ));
        }
        let (has_senc, parsed) = frag
            .moof()
            .and_then(|m| m.trafs().nth(i))
            .map_or((false, false), crate::Traf::contains_senc_box);
        if !has_senc {
            return msg("no senc box in traf");
        }
        let Some(tenc) = sinf.schi().and_then(|s| s.tenc()).cloned() else {
            return msg("sinf has no schi/tenc");
        };
        if !parsed {
            let traf = frag
                .moof_mut()
                .and_then(|m| m.trafs_mut().nth(i))
                .ok_or_else(|| Error::Msg("traf vanished".into()))?;
            traf.parse_read_senc(tenc.default_per_sample_iv_size, moof_start)
                .map_err(|e| Error::Msg(format!("parseReadSenc: {e}")))?;
        }
        let samples = frag.get_full_samples(ti.and_then(|t| t.trex.as_ref()))?;
        let senc = frag
            .moof()
            .and_then(|m| m.trafs().nth(i))
            .and_then(|t| t.senc())
            .cloned()
            .ok_or_else(|| Error::Msg("no senc".into()))?;
        let mdat = frag
            .mdat_mut()
            .ok_or_else(|| Error::Msg("fragment has no mdat".into()))?;
        let mut iv = [0u8; 16];
        let civ = &tenc.default_constant_iv;
        iv[..civ.len().min(16)].copy_from_slice(&civ[..civ.len().min(16)]);
        for (k, s) in samples.iter().enumerate() {
            if senc.ivs.len() == samples.len() {
                if senc.ivs[k].len() < 16 {
                    iv = [0; 16];
                }
                let n = senc.ivs[k].len().min(16);
                iv[..n].copy_from_slice(&senc.ivs[k][..n]);
            }
            let subs: &[SubSamplePattern] = if senc.sub_samples.is_empty() {
                &[]
            } else {
                senc.sub_samples
                    .get(k)
                    .map(Vec::as_slice)
                    .ok_or_else(|| Error::Msg("index out of range".into()))?
            };
            mdat.with_range(s.data.clone(), |data| {
                if scheme == b"cenc" {
                    crypt_sample_cenc(data, key, &iv, subs)
                } else {
                    decrypt_sample_cbcs(data, key, &iv, subs, &tenc)
                }
            })?;
        }
        removed += frag
            .moof_mut()
            .and_then(|m| m.trafs_mut().nth(i))
            .map_or(0, crate::Traf::remove_encryption_boxes);
    }
    if let Some(moof) = frag.moof_mut() {
        removed += moof.remove_psshs().1;
        for traf in moof.trafs_mut() {
            for trun in traf.truns_mut() {
                trun.data_offset = trun.data_offset.wrapping_sub(removed as i32);
            }
        }
    }
    let moof_start = frag.moof().map_or(0, |m| m.start_pos);
    if let Some(mdat) = frag.mdat_mut()
        && mdat.start_pos > moof_start
    {
        mdat.start_pos -= removed;
    }
    Ok(())
}
