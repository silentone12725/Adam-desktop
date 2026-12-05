//! The part of the `mp4ff` fork (`github.com/itouakirai/mp4ff`) that the engine uses, ported.
//!
//! The fork re-encodes every box it has parsed, so the bytes the engine writes depend on its encoder and not
//! only on its input: fixed sizes for some boxes, a rebuilt header for others, sizes taken from the original
//! header for boxes it does not understand. This port follows it box by box, and an oracle recorded from the Go
//! library (`utils/alacstream/mp4_compat_test.go`) checks every box type against it. Boxes the engine never
//! touches stay raw bytes ([`Unknown`]).

mod framing;

pub use framing::{Error, Fourcc, Free, Ftyp, Header, Mdat, Unknown, decode_box, decode_header, read_full};

/// The size of a normal box header.
pub const BOX_HEADER_SIZE: u64 = 8;
/// The size of the extension a large-size header adds.
pub const LARGE_SIZE_LEN: u64 = 8;

/// A decoded box. Types the engine does not touch decode to [`Box::Unknown`] and re-encode as they came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Box {
    Ftyp(Ftyp),
    Free(Free),
    Mdat(Mdat),
    Unknown(Unknown),
}

impl Box {
    /// The four type bytes.
    pub fn typ(&self) -> Fourcc {
        match self {
            Box::Ftyp(_) => Fourcc(*b"ftyp"),
            Box::Free(b) => b.name,
            Box::Mdat(_) => Fourcc(*b"mdat"),
            Box::Unknown(b) => b.name,
        }
    }

    /// The encoded size, as the fork computes it.
    pub fn size(&self) -> u64 {
        match self {
            Box::Ftyp(b) => b.size(),
            Box::Free(b) => b.size(),
            Box::Mdat(b) => b.size(),
            Box::Unknown(b) => b.size,
        }
    }

    /// Appends the box as the fork encodes it.
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        match self {
            Box::Ftyp(b) => b.encode(out),
            Box::Free(b) => b.encode(out),
            Box::Mdat(b) => b.encode(out),
            Box::Unknown(b) => b.encode(out),
        }
    }

    pub fn encode_to_vec(&self) -> Result<Vec<u8>, Error> {
        let mut v = Vec::with_capacity(self.size() as usize);
        self.encode(&mut v)?;
        Ok(v)
    }
}

#[cfg(test)]
mod tests;
