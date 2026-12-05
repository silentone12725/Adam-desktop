//! Box headers and the boxes that are only bytes: ftyp, free, skip, mdat and everything unknown.

use std::fmt;
use std::io::Read;

use crate::{BOX_HEADER_SIZE, Box, LARGE_SIZE_LEN};

/// What the fork reports. `Eof` is a bare `io.EOF` (no byte of a header was there), `UnexpectedEof` an
/// `io.ErrUnexpectedEOF`; callers treat the first as a clean end of stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Eof,
    UnexpectedEof,
    Msg(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Eof => f.write_str("EOF"),
            Error::UnexpectedEof => f.write_str("unexpected EOF"),
            Error::Msg(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

pub(crate) fn msg<T>(m: impl Into<String>) -> Result<T, Error> {
    Err(Error::Msg(m.into()))
}

/// Four bytes of box type; not necessarily text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fourcc(pub [u8; 4]);

impl fmt::Display for Fourcc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(&self.0))
    }
}

impl PartialEq<&str> for Fourcc {
    fn eq(&self, o: &&str) -> bool {
        self.0 == o.as_bytes()
    }
}

/// Go's `io.ReadFull`, returning how many bytes arrived: fewer than asked means the reader ended.
pub fn read_full(r: &mut impl Read, buf: &mut [u8]) -> Result<usize, Error> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Error::Msg(e.to_string())),
        }
    }
    Ok(n)
}

/// A decoded box header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub name: Fourcc,
    /// The whole box, header included.
    pub size: u64,
    /// 8, or 16 with a large size.
    pub hdrlen: u64,
}

impl Header {
    pub fn payload_len(&self) -> u64 {
        self.size - self.hdrlen
    }
}

/// `mp4.DecodeHeader`.
pub fn decode_header(r: &mut impl Read) -> Result<Header, Error> {
    let mut buf = [0u8; 8];
    match read_full(r, &mut buf)? {
        0 => return Err(Error::Eof),
        n if n < 8 => return Err(Error::UnexpectedEof),
        _ => {}
    }
    let mut size = u64::from(u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]));
    let mut hdrlen = BOX_HEADER_SIZE;
    match size {
        1 => {
            let mut big = [0u8; 8];
            match read_full(r, &mut big)? {
                0 => return Err(Error::Eof),
                n if n < 8 => return Err(Error::UnexpectedEof),
                _ => {}
            }
            size = u64::from_be_bytes(big);
            hdrlen += LARGE_SIZE_LEN;
        }
        0 => return msg("Size 0, meaning to end of file, not supported"),
        _ => {}
    }
    if hdrlen > size {
        return msg(format!("box header size {hdrlen} exceeds box size {size}"));
    }
    Ok(Header {
        name: Fourcc([buf[4], buf[5], buf[6], buf[7]]),
        size,
        hdrlen,
    })
}

/// `readBoxBody`: the box's payload, which must all be there.
fn read_body(r: &mut impl Read, h: &Header) -> Result<Vec<u8>, Error> {
    if h.hdrlen == h.size {
        return Ok(Vec::new());
    }
    let body_len = h.size - h.hdrlen;
    let mut body = Vec::new();
    // A length that does not fit an int64 reads nothing in Go (a negative LimitReader), so it fails below.
    let limit = if body_len > i64::MAX as u64 { 0 } else { body_len };
    r.take(limit)
        .read_to_end(&mut body)
        .map_err(|e| Error::Msg(e.to_string()))?;
    if body.len() as u64 != body_len {
        return msg(format!(
            "read box body length {} does not match expected length {body_len}",
            body.len()
        ));
    }
    Ok(body)
}

/// `mp4.DecodeBox`: reads one box that starts at `start_pos`.
pub fn decode_box(start_pos: u64, r: &mut impl Read) -> Result<Box, Error> {
    let h = decode_header(r)?;
    let wrap = |e: Error| match e {
        Error::Msg(m) => Error::Msg(format!("decode {} pos {start_pos}: {m}", h.name)),
        e => e,
    };
    match &h.name.0 {
        b"ftyp" => read_body(r, &h).map(|data| Box::Ftyp(Ftyp { data })),
        b"free" | b"skip" => read_body(r, &h).map(|data| Box::Free(Free { name: h.name, data })),
        b"mdat" => read_body(r, &h).map(|data| {
            Box::Mdat(Mdat {
                start_pos,
                data,
                large_size: h.hdrlen > BOX_HEADER_SIZE,
            })
        }),
        _ => read_body(r, &h).map(|payload| {
            Box::Unknown(Unknown {
                name: h.name,
                size: h.size,
                payload,
            })
        }),
    }
    .map_err(wrap)
}

/// `EncodeHeader`: a 32-bit size and the type.
fn encode_header(typ: Fourcc, size: u64, out: &mut Vec<u8>) -> Result<(), Error> {
    if size >= 1 << 32 {
        return msg(format!("Box size {size} is too big for normal 4-byte size field"));
    }
    out.extend((size as u32).to_be_bytes());
    out.extend(typ.0);
    Ok(())
}

/// `EncodeHeaderWithSize`.
fn encode_header_with_size(typ: Fourcc, size: u64, large: bool, out: &mut Vec<u8>) -> Result<(), Error> {
    if !large && size >= 1 << 32 {
        return msg(format!("Box size {size} is too big for normal 4-byte size field"));
    }
    if large {
        out.extend(1u32.to_be_bytes());
        out.extend(typ.0);
        out.extend(size.to_be_bytes());
    } else {
        out.extend((size as u32).to_be_bytes());
        out.extend(typ.0);
    }
    Ok(())
}

/// `ftyp`: the payload as it came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ftyp {
    pub data: Vec<u8>,
}

impl Ftyp {
    /// `NewFtyp`.
    pub fn new(major_brand: &str, minor_version: u32, compatible: &[&str]) -> Ftyp {
        let mut data = vec![0u8; 8 + 4 * compatible.len()];
        let mb = major_brand.as_bytes();
        data[..mb.len().min(4)].copy_from_slice(&mb[..mb.len().min(4)]);
        data[4..8].copy_from_slice(&minor_version.to_be_bytes());
        for (i, cb) in compatible.iter().enumerate() {
            let b = cb.as_bytes();
            data[8 + 4 * i..8 + 4 * i + b.len().min(4)].copy_from_slice(&b[..b.len().min(4)]);
        }
        Ftyp { data }
    }

    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + self.data.len() as u64
    }

    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(Fourcc(*b"ftyp"), self.size(), out)?;
        out.extend(&self.data);
        Ok(())
    }
}

/// `free` and `skip`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Free {
    pub name: Fourcc,
    pub data: Vec<u8>,
}

impl Free {
    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + self.data.len() as u64
    }

    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(self.name, self.size(), out)?;
        out.extend(&self.data);
        Ok(())
    }
}

/// A payload length above this makes the box use a large-size header.
const MAX_NORMAL_PAYLOAD: u64 = (1 << 32) - 1 - 8;

/// `mdat`: the media bytes, and whether the header it came with was a large-size one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mdat {
    pub start_pos: u64,
    pub data: Vec<u8>,
    pub large_size: bool,
}

impl Mdat {
    fn is_large(&self) -> bool {
        self.large_size || self.data.len() as u64 > MAX_NORMAL_PAYLOAD
    }

    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + self.data.len() as u64 + if self.is_large() { LARGE_SIZE_LEN } else { 0 }
    }

    /// `HeaderSize`: 8, or 16 with a large size.
    pub fn header_size(&self) -> u64 {
        BOX_HEADER_SIZE + if self.large_size { LARGE_SIZE_LEN } else { 0 }
    }

    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header_with_size(Fourcc(*b"mdat"), self.size(), self.is_large(), out)?;
        out.extend(&self.data);
        Ok(())
    }
}

/// A box the fork does not decode. Its size is the original header's, whatever the encoder then writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unknown {
    pub name: Fourcc,
    pub size: u64,
    pub payload: Vec<u8>,
}

impl Unknown {
    /// `CreateUnknownBox`.
    pub fn new(name: Fourcc, size: u64, payload: Vec<u8>) -> Unknown {
        Unknown { name, size, payload }
    }

    /// Writes a 32-bit header holding the recorded size, then the payload. A box that came with a large-size
    /// header therefore re-encodes with a size that no longer matches its bytes; that is the fork's behaviour.
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(self.name, self.size, out)?;
        out.extend(&self.payload);
        Ok(())
    }
}
