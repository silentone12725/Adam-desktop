//! Box headers and the boxes that are only bytes: ftyp, free, skip, mdat and everything unknown.

use std::fmt;
use std::io::Read;

use crate::{BOX_HEADER_SIZE, LARGE_SIZE_LEN};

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
pub(crate) fn read_body(r: &mut impl Read, h: &Header) -> Result<Vec<u8>, Error> {
    if h.hdrlen == h.size {
        return Ok(Vec::new());
    }
    let body_len = h.size - h.hdrlen;
    // Room for it at once, up to 64 MiB: the length comes from the file.
    let mut body = Vec::with_capacity(body_len.min(1 << 26) as usize);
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

/// `EncodeHeader`: a 32-bit size and the type.
pub(crate) fn encode_header(typ: Fourcc, size: u64, out: &mut Vec<u8>) -> Result<(), Error> {
    if size >= 1 << 32 {
        return msg(format!("Box size {size} is too big for normal 4-byte size field"));
    }
    out.extend((size as u32).to_be_bytes());
    out.extend(typ.0);
    Ok(())
}

/// `EncodeHeaderWithSize`.
pub(crate) fn encode_header_with_size(typ: Fourcc, size: u64, large: bool, out: &mut Vec<u8>) -> Result<(), Error> {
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
    /// The capacity Go's slice of `data` would have, which is how far a sample may reach past the data; the
    /// bytes between are zeros. Equal to the length when the box was built here.
    pub go_cap: usize,
    /// The payload size of an `mdat` decoded lazily (without its data); 0 otherwise.
    pub lazy_data_size: u64,
}

impl Mdat {
    /// An `mdat` holding `data`.
    pub fn new(start_pos: u64, data: Vec<u8>) -> Mdat {
        let go_cap = data.len();
        Mdat {
            start_pos,
            data,
            large_size: false,
            go_cap,
            lazy_data_size: 0,
        }
    }

    pub fn is_lazy(&self) -> bool {
        self.lazy_data_size > 0
    }

    fn payload_len(&self) -> u64 {
        if self.lazy_data_size > 0 {
            self.lazy_data_size
        } else {
            self.data.len() as u64
        }
    }

    fn is_large(&self) -> bool {
        self.large_size || self.payload_len() > MAX_NORMAL_PAYLOAD
    }

    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + self.payload_len() + if self.is_large() { LARGE_SIZE_LEN } else { 0 }
    }

    /// Runs `f` over `range` of the payload as Go's slice would show it: bytes past the data (up to its capacity)
    /// are zeros, and what `f` leaves there is dropped.
    pub fn with_range<R>(&mut self, range: std::ops::Range<usize>, f: impl FnOnce(&mut [u8]) -> R) -> R {
        if range.end <= self.data.len() {
            return f(&mut self.data[range]);
        }
        let mut tmp = vec![0u8; range.end - range.start];
        let have = self.data.len().saturating_sub(range.start);
        if have > 0 {
            tmp[..have].copy_from_slice(&self.data[range.start..self.data.len()]);
        }
        let r = f(&mut tmp);
        if have > 0 {
            self.data[range.start..range.start + have].copy_from_slice(&tmp[..have]);
        }
        r
    }

    /// The bytes of `range` as Go's slice shows them (zeros past the data).
    pub fn read_range(&self, range: std::ops::Range<usize>) -> Vec<u8> {
        let mut out = vec![0u8; range.end - range.start];
        let have = self.data.len().saturating_sub(range.start).min(out.len());
        if have > 0 {
            out[..have].copy_from_slice(&self.data[range.start..range.start + have]);
        }
        out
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

/// `styp`: the segment type box, the same shape as `ftyp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Styp {
    pub data: Vec<u8>,
}

impl Styp {
    /// `CreateStyp`.
    pub fn create() -> Styp {
        Styp {
            data: Ftyp::new("cmfs", 0, &["dash", "msdh"]).data,
        }
    }

    pub fn size(&self) -> u64 {
        BOX_HEADER_SIZE + self.data.len() as u64
    }

    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        encode_header(Fourcc(*b"styp"), self.size(), out)?;
        out.extend(&self.data);
        Ok(())
    }
}

impl Mdat {
    /// `ReadData`: the bytes at file offset `start`, `size` of them: read from the file when the `mdat` is lazy,
    /// else taken from the data it holds.
    pub fn read_data<R: Read + std::io::Seek>(
        &self,
        start: i64,
        size: i64,
        rs: Option<&mut R>,
    ) -> Result<Vec<u8>, Error> {
        if self.lazy_data_size > 0 {
            let Some(rs) = rs else {
                return msg("lazy mdat mode - expects non-nil readseeker to read data");
            };
            rs.seek(std::io::SeekFrom::Start(start as u64))
                .map_err(|_| Error::Msg(format!("lazy mdat mode - unable to seek to {start}")))?;
            let mut buf = vec![0u8; size.max(0) as usize];
            rs.read_exact(&mut buf).map_err(|e| match e.kind() {
                std::io::ErrorKind::UnexpectedEof => Error::UnexpectedEof,
                _ => Error::Msg(e.to_string()),
            })?;
            return Ok(buf);
        }
        let range = self.range_in_data(start, size)?;
        Ok(self.data[range].to_vec())
    }

    /// `CopyData`: like [`Mdat::read_data`], written to `w`; returns the bytes written.
    pub fn copy_data<R: Read + std::io::Seek>(
        &self,
        start: i64,
        size: i64,
        rs: Option<&mut R>,
        w: &mut impl std::io::Write,
    ) -> Result<i64, Error> {
        if self.lazy_data_size > 0 {
            let Some(rs) = rs else {
                return msg("lazy mdat mode - expects non-nil readseeker to read data");
            };
            rs.seek(std::io::SeekFrom::Start(start as u64))
                .map_err(|_| Error::Msg(format!("lazy mdat mode - unable to seek to {start}")))?;
            let n = std::io::copy(&mut rs.take(size.max(0) as u64), w).map_err(|e| Error::Msg(e.to_string()))?;
            return Ok(n as i64);
        }
        let range = self.range_in_data(start, size)?;
        w.write_all(&self.data[range.clone()])
            .map_err(|e| Error::Msg(e.to_string()))?;
        Ok((range.end - range.start) as i64)
    }

    /// The payload range of a file range, refused when it does not lie strictly inside the data (the fork's
    /// check also refuses a range that ends exactly at the end).
    fn range_in_data(&self, start: i64, size: i64) -> Result<std::ops::Range<usize>, Error> {
        let offset = (start as u64).wrapping_sub(self.start_pos + self.header_size());
        let end = offset.wrapping_add(size as u64);
        let len = self.data.len() as u64;
        if offset >= len || end >= len {
            return msg("normal mdat mode - invalid range provided");
        }
        Ok(offset as usize..end as usize)
    }
}

/// The header of the box at `pos` in a seekable file: its name and whole size (`None`: it runs to the end of the file,
/// which [`decode_header`] refuses but a file being walked box by box may hold). `Ok(None)` when the data ends exactly at
/// `pos`. `UnexpectedEof` for a cut header, `InvalidData` for a size smaller than the header.
pub fn read_head_at<R: std::io::Read + std::io::Seek>(
    src: &mut R,
    pos: u64,
) -> std::io::Result<Option<([u8; 4], Option<u64>)>> {
    use std::io::{Error, ErrorKind, SeekFrom};
    src.seek(SeekFrom::Start(pos))?;
    let mut b = [0u8; 8];
    let mut n = 0;
    while n < b.len() {
        match src.read(&mut b[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    if n == 0 {
        return Ok(None);
    }
    if n < b.len() {
        return Err(Error::new(
            ErrorKind::UnexpectedEof,
            "the data ends inside a box header",
        ));
    }
    let name = [b[4], b[5], b[6], b[7]];
    let (size, header) = match u32::from_be_bytes([b[0], b[1], b[2], b[3]]) {
        0 => (None, 8),
        1 => {
            let mut big = [0u8; 8];
            src.read_exact(&mut big)?;
            (Some(u64::from_be_bytes(big)), 16)
        }
        n => (Some(u64::from(n)), 8),
    };
    if let Some(s) = size
        && s < header
    {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!("box of size {s} is smaller than its header"),
        ));
    }
    Ok(Some((name, size)))
}

/// The `size` bytes of the box at `pos`. The caller bounds `size` first: it comes from the file.
pub fn read_box_at<R: std::io::Read + std::io::Seek>(src: &mut R, pos: u64, size: u64) -> std::io::Result<Vec<u8>> {
    src.seek(std::io::SeekFrom::Start(pos))?;
    let mut v = vec![0u8; size as usize];
    src.read_exact(&mut v)?;
    Ok(v)
}
