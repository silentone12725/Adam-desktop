//! Reading boxes: from a reader (`DecodeBox`) and from a slice (`DecodeBoxSR`), which is how containers read
//! their children.

use std::io::Read;

use crate::framing::{Error, Fourcc, Free, Ftyp, Header, Mdat, Unknown, decode_header, msg, read_body};
use crate::init::{AudioSampleEntry, Mdhd, Moov, Mvhd, Stsd, Tkhd, Trex};
use crate::sr::Sr;
use crate::{BOX_HEADER_SIZE, Box, LARGE_SIZE_LEN};

/// The box types the fork decodes as audio sample entries.
const AUDIO_ENTRIES: [&[u8; 4]; 10] = [
    b"ac-3", b"ac-4", b"ec-3", b"enca", b"mha1", b"mha2", b"mhm1", b"mhm2", b"mp4a", b"Opus",
];

/// Decodes the box whose header is `h` and whose payload `sr` is positioned at.
fn decode_payload(h: &Header, start_pos: u64, sr: &mut Sr) -> Result<Box, Error> {
    match &h.name.0 {
        b"styp" => {
            let data = sr.bytes(h.payload_len());
            sr.finish()?;
            Ok(Box::Styp(crate::Styp { data }))
        }
        b"ftyp" => {
            let data = sr.bytes(h.payload_len());
            sr.finish()?;
            Ok(Box::Ftyp(Ftyp { data }))
        }
        b"free" | b"skip" => {
            let data = sr.bytes(h.payload_len());
            sr.finish()?;
            Ok(Box::Free(Free { name: h.name, data }))
        }
        b"mdat" => {
            let data = sr.bytes(h.payload_len());
            let go_cap = data.len();
            Ok(Box::Mdat(Mdat {
                start_pos,
                data,
                large_size: h.hdrlen > BOX_HEADER_SIZE,
                go_cap,
                lazy_data_size: 0,
            }))
        }
        b"moov" => Moov::decode(h, start_pos, sr).map(Box::Moov),
        b"mvhd" => Mvhd::decode(sr).map(Box::Mvhd),
        b"trak" => crate::init::Trak::decode(h, start_pos, sr).map(Box::Trak),
        b"tkhd" => Tkhd::decode(sr).map(Box::Tkhd),
        b"mdia" => crate::init::Mdia::decode(h, start_pos, sr).map(Box::Mdia),
        b"mdhd" => Mdhd::decode(sr).map(Box::Mdhd),
        b"minf" => crate::init::Minf::decode(h, start_pos, sr).map(Box::Minf),
        b"stbl" => crate::init::Stbl::decode(h, start_pos, sr).map(Box::Stbl),
        b"stsd" => Stsd::decode(h, start_pos, sr).map(Box::Stsd),
        b"mvex" => crate::init::Mvex::decode(h, start_pos, sr).map(Box::Mvex),
        b"trex" => Trex::decode(sr).map(Box::Trex),
        b"frma" => crate::Frma::decode(h, sr).map(Box::Frma),
        b"schm" => crate::Schm::decode(h, sr).map(Box::Schm),
        b"tenc" => crate::Tenc::decode(sr).map(Box::Tenc),
        b"schi" => crate::Schi::decode(h, start_pos, sr).map(Box::Schi),
        b"sinf" => crate::Sinf::decode(h, start_pos, sr).map(Box::Sinf),
        b"pssh" => crate::Pssh::decode(sr).map(Box::Pssh),
        b"sbgp" => crate::Sbgp::decode(h, sr).map(Box::Sbgp),
        b"sgpd" => crate::Sgpd::decode(sr).map(Box::Sgpd),
        b"saiz" => crate::Saiz::decode(h, sr).map(Box::Saiz),
        b"saio" => crate::Saio::decode(h, sr).map(Box::Saio),
        b"moof" => crate::Moof::decode(h, start_pos, sr).map(Box::Moof),
        b"mfhd" => crate::Mfhd::decode(sr).map(Box::Mfhd),
        b"traf" => crate::Traf::decode(h, start_pos, sr).map(Box::Traf),
        b"tfhd" => crate::Tfhd::decode(sr).map(Box::Tfhd),
        b"tfdt" => crate::Tfdt::decode(sr).map(Box::Tfdt),
        b"trun" => crate::Trun::decode(h, sr).map(Box::Trun),
        b"hdlr" => crate::Hdlr::decode(h, sr).map(Box::Hdlr),
        b"smhd" => crate::Smhd::decode(sr).map(Box::Smhd),
        b"vmhd" => crate::Vmhd::decode(sr).map(Box::Vmhd),
        b"nmhd" | b"sthd" => crate::EmptyMediaHeader::decode(h, sr).map(Box::EmptyMediaHeader),
        b"dinf" => crate::Dinf::decode(h, start_pos, sr).map(Box::Dinf),
        b"dref" => crate::Dref::decode(h, start_pos, sr).map(Box::Dref),
        b"url " => crate::UrlBox::decode(h, sr).map(Box::Url),
        b"stts" => crate::Stts::decode(h, sr).map(Box::Stts),
        b"stsc" => crate::Stsc::decode(h, sr).map(Box::Stsc),
        b"stsz" => crate::Stsz::decode(h, sr).map(Box::Stsz),
        b"stco" => crate::Stco::decode(h, sr).map(Box::Stco),
        b"btrt" => crate::Btrt::decode(sr).map(Box::Btrt),
        b"elst" => crate::Elst::decode(h, sr).map(Box::Elst),
        b"edts" => crate::Edts::decode(h, start_pos, sr).map(Box::Edts),
        b"stss" => crate::Stss::decode(h, sr).map(Box::Stss),
        b"co64" => crate::Co64::decode(h, sr).map(Box::Co64),
        b"ctts" => crate::Ctts::decode(h, sr).map(Box::Ctts),
        b"mehd" => crate::Mehd::decode(sr).map(Box::Mehd),
        n if crate::leaf2::VISUAL_ENTRIES.contains(&n) => {
            crate::VisualSampleEntry::decode(h, start_pos, sr).map(Box::Visual)
        }
        b"senc" => crate::Senc::decode(h, start_pos, sr).map(Box::Senc),
        n if AUDIO_ENTRIES.contains(&n) => AudioSampleEntry::decode(h, start_pos, sr).map(Box::Audio),
        _ => {
            let payload = sr.bytes(h.payload_len());
            sr.finish()?;
            Ok(Box::Unknown(Unknown {
                name: h.name,
                size: h.size,
                payload,
            }))
        }
    }
}

/// How deep containers may nest. Real files nest about 8 levels (`moov/trak/mdia/minf/stbl/stsd/...`); a hostile one
/// nests a box inside itself 8 bytes at a time, which overflows the stack and aborts the process.
const MAX_DEPTH: u32 = 64;

thread_local! {
    static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// One level of box nesting on this thread, given back when dropped.
struct Depth;

impl Depth {
    fn enter() -> Result<Depth, Error> {
        DEPTH.with(|d| {
            if d.get() >= MAX_DEPTH {
                return msg(format!("boxes nested deeper than {MAX_DEPTH} levels"));
            }
            d.set(d.get() + 1);
            Ok(Depth)
        })
    }
}

impl Drop for Depth {
    fn drop(&mut self) {
        DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

/// Decoding errors come out wrapped, so a bare end of stream inside a box is no longer a clean one; an
/// unexpected end stays recognisable.
fn wrap(h: &Header, start_pos: u64, e: Error) -> Error {
    match e {
        Error::Msg(m) => Error::Msg(format!("decode {} pos {start_pos}: {m}", h.name)),
        Error::Eof => Error::Msg(format!("decode {} pos {start_pos}: EOF", h.name)),
        e => e,
    }
}

/// `DecodeContainerChildren`: children read straight from the stream until their sizes add up to the parent's.
/// A bare end of stream ends the list quietly, as the fork's does.
fn decode_children_reader(start_pos: u64, end_pos: u64, r: &mut impl Read) -> Result<Vec<Box>, Error> {
    let mut children = Vec::new();
    let mut pos = start_pos;
    loop {
        match decode_box(pos, r) {
            Err(Error::Eof) => return Ok(children),
            Err(e) => return Err(e),
            Ok(child) => {
                pos += child.size();
                children.push(child);
                if pos == end_pos {
                    return Ok(children);
                } else if pos > end_pos {
                    return msg(format!(
                        "non-matching children box sizes, parentSize={}",
                        end_pos.wrapping_sub(start_pos)
                    ));
                }
            }
        }
    }
}

fn read_u32(r: &mut impl Read) -> Result<u32, Error> {
    let mut b = [0u8; 4];
    match crate::framing::read_full(r, &mut b)? {
        4 => Ok(u32::from_be_bytes(b)),
        0 => Err(Error::Msg("EOF".into())),
        _ => Err(Error::UnexpectedEof),
    }
}

/// The top-level containers the fork reads child by child from the stream (a different path from the one that
/// reads a body first and decodes it from memory); inside a `moov` or `moof` they come through the other path.
fn decode_container_from_stream(h: &Header, start_pos: u64, r: &mut impl Read) -> Result<Option<Box>, Error> {
    let kids = |r: &mut dyn Read| decode_children_reader(start_pos + 8, start_pos + h.size, &mut ReadRef(r));
    Ok(Some(match &h.name.0 {
        b"trak" => Box::Trak(crate::Trak { children: kids(r)? }),
        b"mdia" => Box::Mdia(crate::Mdia { children: kids(r)? }),
        b"minf" => Box::Minf(crate::Minf { children: kids(r)? }),
        b"stbl" => Box::Stbl(crate::Stbl { children: kids(r)? }),
        b"mvex" => Box::Mvex(crate::Mvex { children: kids(r)? }),
        b"sinf" => Box::Sinf(crate::Sinf { children: kids(r)? }),
        b"schi" => Box::Schi(crate::Schi { children: kids(r)? }),
        b"traf" => Box::Traf(crate::Traf { children: kids(r)? }),
        b"dinf" => Box::Dinf(crate::Dinf { children: kids(r)? }),
        b"stsd" => {
            let v = read_u32(r)?;
            let count = read_u32(r)?;
            let children = decode_children_reader(start_pos + 16, start_pos + h.size, r)?;
            if children.len() != count as usize {
                return msg("stsd sample count  mismatch");
            }
            let mut s = crate::Stsd {
                version: (v >> 24) as u8,
                flags: v & 0x00ff_ffff,
                sample_count: 0,
                children: Vec::new(),
            };
            for c in children {
                s.add_child(c);
            }
            Box::Stsd(s)
        }
        b"dref" => {
            let v = read_u32(r)?;
            let count = read_u32(r)?;
            let children = decode_children_reader(start_pos + 16, start_pos + h.size, r)?;
            let d = crate::Dref {
                version: (v >> 24) as u8,
                flags: v & 0x00ff_ffff,
                entry_count: children.len() as u32,
                children,
            };
            if count != d.entry_count {
                return msg("inconsistent entry count in Dref");
            }
            Box::Dref(d)
        }
        _ => return Ok(None),
    }))
}

/// A `&mut dyn Read` as a sized reader.
struct ReadRef<'a>(&'a mut dyn Read);

impl Read for ReadRef<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

/// A top-level sample entry: the body is read first, then its children are decoded from the stream of what is left.
fn decode_audio_entry_from_stream(h: &Header, start_pos: u64, body: &[u8]) -> Result<Box, Error> {
    let mut sr = Sr::new(body);
    sr.skip(6);
    let data_reference_index = sr.u16();
    sr.skip(8);
    let channel_count = sr.u16();
    let sample_size = sr.u16();
    sr.skip(4);
    let sample_rate = (sr.u32() >> 16) as u16;
    let rest = sr.rest();
    let mut a = AudioSampleEntry {
        name: h.name,
        data_reference_index,
        channel_count,
        sample_size,
        sample_rate,
        children: Vec::new(),
    };
    let mut cur = std::io::Cursor::new(rest);
    let mut pos = start_pos + 36;
    loop {
        match decode_box(pos, &mut cur) {
            Err(Error::Eof) => break,
            Err(e) => return Err(e),
            Ok(b) => {
                pos += b.size();
                a.children.push(b);
                if pos == start_pos + h.size {
                    break;
                } else if pos > start_pos + h.size {
                    return msg(format!("bad size when decoding {}", h.name));
                }
            }
        }
    }
    Ok(Box::Audio(a))
}

/// `mp4.DecodeBox`: reads one box that starts at `start_pos`.
pub fn decode_box(start_pos: u64, r: &mut impl Read) -> Result<Box, Error> {
    let _depth = Depth::enter()?;
    let h = decode_header(r)?;
    decode_after_header(&h, start_pos, r)
}

/// Everything `DecodeBox` does once the header is read.
fn decode_after_header(h: &Header, start_pos: u64, r: &mut impl Read) -> Result<Box, Error> {
    let h = *h;
    if let Some(b) = decode_container_from_stream(&h, start_pos, r).map_err(|e| wrap(&h, start_pos, e))? {
        return Ok(b);
    }
    let body = read_body(r, &h).map_err(|e| wrap(&h, start_pos, e))?;
    if AUDIO_ENTRIES.contains(&&h.name.0) {
        return decode_audio_entry_from_stream(&h, start_pos, &body).map_err(|e| wrap(&h, start_pos, e));
    }
    let mut sr = Sr::new(&body);
    let mut b = decode_payload(&h, start_pos, &mut sr).map_err(|e| wrap(&h, start_pos, e))?;
    if let Box::Mdat(m) = &mut b {
        // A body read from a stream is an io.ReadAll result, and has the spare room ReadAll leaves.
        m.go_cap = crate::goalloc::read_all_cap(body.len());
    }
    Ok(b)
}

/// `mp4.DecodeBoxLazyMdat`: like [`decode_box`], but an `mdat` is not read: it keeps only its size, and the
/// reader is moved past its payload.
pub fn decode_box_lazy_mdat<R: Read + std::io::Seek>(start_pos: u64, r: &mut R) -> Result<Box, Error> {
    let h = decode_header(r)?;
    if &h.name.0 == b"mdat" {
        let lazy = h.size - h.hdrlen;
        let m = Mdat {
            start_pos,
            data: Vec::new(),
            large_size: h.hdrlen > BOX_HEADER_SIZE,
            go_cap: 0,
            lazy_data_size: lazy,
        };
        r.seek(std::io::SeekFrom::Current(lazy as i64))
            .map_err(|e| Error::Msg(format!("decode box \"mdat\": {e}")))?;
        return Ok(Box::Mdat(m));
    }
    decode_after_header(&h, start_pos, r).map_err(|e| match e {
        Error::Msg(m) => Error::Msg(m),
        e => e,
    })
}

/// `DecodeHeaderSR`.
fn decode_header_sr(sr: &mut Sr) -> Result<Header, Error> {
    if sr.remaining() < BOX_HEADER_SIZE as usize {
        return msg(format!(
            "not enough bytes to read box header, need {BOX_HEADER_SIZE}, have {}",
            sr.remaining()
        ));
    }
    let mut size = u64::from(sr.u32());
    let name = Fourcc([sr.u8(), sr.u8(), sr.u8(), sr.u8()]);
    let mut hdrlen = BOX_HEADER_SIZE;
    match size {
        1 => {
            size = sr.u64();
            hdrlen += LARGE_SIZE_LEN;
        }
        0 => return msg("Size 0, meaning to end of file, not supported"),
        _ => {}
    }
    if hdrlen > size {
        return msg(format!("box header size {hdrlen} exceeds box size {size}"));
    }
    sr.finish()?;
    Ok(Header { name, size, hdrlen })
}

/// `DecodeBoxSR`: reads one box from the cursor.
pub(crate) fn decode_box_sr(start_pos: u64, sr: &mut Sr) -> Result<Box, Error> {
    let _depth = Depth::enter()?;
    let h = decode_header_sr(sr)?;
    let max_size = sr.remaining() as u64 + h.hdrlen;
    // An mdat is let through so that the first kilobytes of a file can be parsed for its init part.
    if h.size > max_size && &h.name.0 != b"mdat" {
        return msg(format!(
            "decode box {:?}, size {} too big (max {max_size})",
            h.name.to_string(),
            h.size
        ));
    }
    decode_payload(&h, start_pos, sr).map_err(|e| wrap(&h, start_pos, e))
}
