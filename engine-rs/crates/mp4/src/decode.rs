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
        b"mdat" => Ok(Box::Mdat(Mdat {
            start_pos,
            data: sr.bytes(h.payload_len()),
            large_size: h.hdrlen > BOX_HEADER_SIZE,
        })),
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

fn wrap(h: &Header, start_pos: u64, e: Error) -> Error {
    match e {
        Error::Msg(m) => Error::Msg(format!("decode {} pos {start_pos}: {m}", h.name)),
        e => e,
    }
}

/// `mp4.DecodeBox`: reads one box that starts at `start_pos`.
pub fn decode_box(start_pos: u64, r: &mut impl Read) -> Result<Box, Error> {
    let h = decode_header(r)?;
    let body = read_body(r, &h).map_err(|e| wrap(&h, start_pos, e))?;
    let mut sr = Sr::new(&body);
    decode_payload(&h, start_pos, &mut sr).map_err(|e| wrap(&h, start_pos, e))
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
