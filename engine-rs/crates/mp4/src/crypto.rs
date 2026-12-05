//! The boxes that describe encryption: `sinf` and what is inside it, `pssh`, the sample-group boxes, the
//! auxiliary-information boxes and `senc`; and `DecryptInit`, which reads them out of an init segment.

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
                let remaining = (length.wrapping_sub(e.size() as u32) as i64) / 4;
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
        let raw_data = sr.bytes(h.payload_len() - 8);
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
        for i in 0..self.sample_count as usize {
            total += u64::from(self.per_sample_iv_size);
            if flags & USE_SUB_SAMPLE_ENCRYPTION != 0 {
                total += 2 + 6 * self.sub_samples.get(i).map_or(0, Vec::len) as u64;
            }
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
        for i in 0..self.sample_count as usize {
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
                Box::Unknown(u) if &u.name.0 == b"encv" => {
                    return (
                        di,
                        Some(Error::Msg("encv (video) sample entries are not ported yet".into())),
                    );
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
