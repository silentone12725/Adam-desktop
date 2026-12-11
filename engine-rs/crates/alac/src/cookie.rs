//! The ALAC magic cookie (spec section 2.2): the 24 bytes after the `alac` box's own version/flags, and the optional
//! channel layout tag from a `chan` box.

use crate::error::ReadError;

/// `ALACSpecificConfig`, big endian on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlacCookie {
    /// Samples per full-length frame (4096 in both real files seen).
    pub frame_length: u32,
    pub compatible_version: u8,
    pub bit_depth: u8,
    /// Rice parameters, opaque to the reader.
    pub pb: u8,
    pub mb: u8,
    pub kb: u8,
    pub num_channels: u8,
    pub max_run: u16,
    pub max_frame_bytes: u32,
    pub avg_bit_rate: u32,
    pub sample_rate: u32,
    /// The Core Audio layout tag of a `chan` box, kept only when it is one the decoder knows and agrees with
    /// `num_channels`.
    pub layout_tag: Option<u32>,
}

/// Core Audio layout tags ALAC defines, with the channel count each implies.
const LAYOUTS: [(u32, u8); 8] = [
    (0x64_0001, 1),
    (0x65_0002, 2),
    (0x71_0003, 3),
    (0x74_0004, 4),
    (0x78_0005, 5),
    (0x7c_0006, 6),
    (0x8e_0007, 7),
    (0x7f_0008, 8),
];

/// Size of the cookie proper.
pub const COOKIE_LEN: usize = 24;

impl AlacCookie {
    /// Parses the 24 cookie bytes. Bit depths other than 16, 20, 24 and 32, zero or more than 8 channels, a zero frame
    /// length or rate and a version other than 0 are errors, not clamped.
    pub fn parse(b: &[u8]) -> Result<AlacCookie, ReadError> {
        if b.len() != COOKIE_LEN {
            return Err(ReadError::Malformed(format!(
                "ALAC cookie is {} bytes, not {COOKIE_LEN}",
                b.len()
            )));
        }
        let u32_at = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let c = AlacCookie {
            frame_length: u32_at(0),
            compatible_version: b[4],
            bit_depth: b[5],
            pb: b[6],
            mb: b[7],
            kb: b[8],
            num_channels: b[9],
            max_run: u16::from_be_bytes([b[10], b[11]]),
            max_frame_bytes: u32_at(12),
            avg_bit_rate: u32_at(16),
            sample_rate: u32_at(20),
            layout_tag: None,
        };
        c.validate()?;
        Ok(c)
    }

    fn validate(&self) -> Result<(), ReadError> {
        let bad = |m: &str| Err(ReadError::Malformed(format!("ALAC cookie: {m}")));
        if self.compatible_version != 0 {
            return Err(ReadError::NotCacheFormat(format!(
                "ALAC compatible version {}",
                self.compatible_version
            )));
        }
        if !matches!(self.bit_depth, 16 | 20 | 24 | 32) {
            return bad(&format!("bit depth {}", self.bit_depth));
        }
        if self.num_channels == 0 || self.num_channels > 8 {
            return bad(&format!("{} channels", self.num_channels));
        }
        if self.frame_length == 0 || self.frame_length > MAX_FRAME_LENGTH {
            return bad(&format!("frame length {}", self.frame_length));
        }
        if self.sample_rate == 0 {
            return bad("sample rate 0");
        }
        Ok(())
    }

    /// The cookie with a `chan` box's tag, when the tag is a known one for this channel count (anything else is ignored:
    /// the layout then follows from the channel count, as for a file without a `chan` box).
    pub fn with_layout_tag(mut self, tag: u32) -> AlacCookie {
        if LAYOUTS.contains(&(tag, self.num_channels)) {
            self.layout_tag = Some(tag);
        }
        self
    }

    pub fn to_bytes(&self) -> [u8; COOKIE_LEN] {
        let mut o = [0u8; COOKIE_LEN];
        o[0..4].copy_from_slice(&self.frame_length.to_be_bytes());
        o[4] = self.compatible_version;
        o[5] = self.bit_depth;
        o[6] = self.pb;
        o[7] = self.mb;
        o[8] = self.kb;
        o[9] = self.num_channels;
        o[10..12].copy_from_slice(&self.max_run.to_be_bytes());
        o[12..16].copy_from_slice(&self.max_frame_bytes.to_be_bytes());
        o[16..20].copy_from_slice(&self.avg_bit_rate.to_be_bytes());
        o[20..24].copy_from_slice(&self.sample_rate.to_be_bytes());
        o
    }

    /// The decoder's configuration blob: the 24 cookie bytes, followed by the 24-byte `chan` box when a layout tag is
    /// kept.
    pub fn extra_data(&self) -> Vec<u8> {
        let mut v = self.to_bytes().to_vec();
        if let Some(tag) = self.layout_tag {
            v.extend(24u32.to_be_bytes());
            v.extend(b"chan");
            v.extend(0u32.to_be_bytes());
            v.extend(tag.to_be_bytes());
            v.extend(0u32.to_be_bytes());
            v.extend(0u32.to_be_bytes());
        }
        v
    }
}

/// The largest frame length accepted (Symphonia's own limit: 16 standard frames).
pub const MAX_FRAME_LENGTH: u32 = 4096 * 16;
