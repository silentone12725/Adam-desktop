//! Where the sound of an MP4 file really starts and ends. An AAC encoder writes samples before and after it; the file says
//! how many in an edit list or, as iTunes does, in an `iTunSMPB` tag. Symphonia's reader applies neither.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// In frames at the track's rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gap {
    /// Decoded frames before the first real one.
    pub head: u64,
    /// Real frames, when the file says.
    pub length: Option<u64>,
}

/// A `moov` larger than this is not read.
const MOOV_LIMIT: u64 = 64 << 20;

pub(crate) fn read(path: &Path, rate: u32) -> Option<Gap> {
    let mut file = File::open(path).ok()?;
    let mut at = 0u64;
    loop {
        let mut head = [0u8; 16];
        file.seek(SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut head[..8]).ok()?;
        let (mut size, mut header) = (u64::from(be32(&head)), 8);
        if size == 1 {
            file.read_exact(&mut head[8..]).ok()?;
            (size, header) = (be64(&head[8..]), 16);
        }
        if size < header {
            return None;
        }
        if &head[4..8] == b"moov" {
            let len = size - header;
            if len > MOOV_LIMIT {
                return None;
            }
            let mut moov = vec![0; usize::try_from(len).ok()?];
            file.read_exact(&mut moov).ok()?;
            return parse(&moov, rate);
        }
        at = at.checked_add(size)?;
    }
}

fn be32(b: &[u8]) -> u32 {
    b.first_chunk::<4>().map_or(0, |b| u32::from_be_bytes(*b))
}

fn be64(b: &[u8]) -> u64 {
    b.first_chunk::<8>().map_or(0, |b| u64::from_be_bytes(*b))
}

/// The boxes in `data`, as (type, body).
fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size = be32(data) as usize;
        let body = data.get(8..size)?;
        let kind = data.get(4..8)?;
        data = &data[size..];
        Some((kind, body))
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8]) -> Option<&'a [u8]> {
    boxes(data).find(|b| b.0 == kind).map(|b| b.1)
}

/// The timescale of an `mvhd` or `mdhd`.
fn timescale(header: &[u8]) -> u64 {
    let at = if header.first() == Some(&1) { 20 } else { 12 };
    u64::from(header.get(at..).map_or(0, be32))
}

fn parse(moov: &[u8], rate: u32) -> Option<Gap> {
    edit_list(moov, rate).or_else(|| smpb(moov))
}

/// The first edit of the sound track that plays something.
fn edit_list(moov: &[u8], rate: u32) -> Option<Gap> {
    let movie_scale = timescale(child(moov, b"mvhd")?);
    let trak = boxes(moov)
        .filter(|b| b.0 == b"trak")
        .find(|t| {
            child(t.1, b"mdia")
                .and_then(|m| child(m, b"hdlr"))
                .is_some_and(|h| h.get(8..12) == Some(b"soun"))
        })?
        .1;
    let media_scale = timescale(child(child(trak, b"mdia")?, b"mdhd")?);
    let elst = child(child(trak, b"edts")?, b"elst")?;
    let wide = elst.first() == Some(&1);
    let entry = if wide { 20 } else { 12 };
    let count = be32(elst.get(4..)?) as usize;
    let (length, start) = elst.get(8..)?.chunks_exact(entry).take(count).find_map(|e| {
        let (length, start) = if wide {
            (be64(e), be64(&e[8..]) as i64)
        } else {
            (u64::from(be32(e)), i64::from(be32(&e[4..]) as i32))
        };
        u64::try_from(start).ok().map(|s| (length, s))
    })?;
    let frames = |v: u64, scale: u64| -> Option<u64> {
        u64::try_from((u128::from(v) * u128::from(rate) + u128::from(scale / 2)).checked_div(u128::from(scale))?).ok()
    };
    Some(Gap {
        head: frames(start, media_scale)?,
        length: frames(length, movie_scale).filter(|&n| n > 0),
    })
}

/// `iTunSMPB`: hexadecimal words, of which the second is the delay, the third the padding and the fourth the length.
fn smpb(moov: &[u8]) -> Option<Gap> {
    let find = |d: &[u8], what: &[u8]| d.windows(what.len()).position(|w| w == what);
    let tag = &moov[find(moov, b"iTunSMPB")?..];
    // The `data` box after the name: size, "data", type, locale, then the text.
    let data = find(tag, b"data")?;
    let size = be32(tag.get(data.checked_sub(4)?..)?) as usize;
    let text = std::str::from_utf8(tag.get(data + 12..data - 4 + size)?).ok()?;
    let mut words = text.split_ascii_whitespace().map(|w| u64::from_str_radix(w, 16).ok());
    words.next()??;
    let head = words.next()??;
    words.next()??;
    let length = words.next()??;
    Some(Gap {
        head,
        length: (length > 0).then_some(length),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &str, body: &[u8]) -> Vec<u8> {
        let mut b = (body.len() as u32 + 8).to_be_bytes().to_vec();
        b.extend_from_slice(kind.as_bytes());
        b.extend_from_slice(body);
        b
    }

    #[test]
    fn itunes_tag_gives_delay_and_length() {
        let text = b" 00000000 00000840 000001CA 00000000003F31F6 00000000";
        let mut data = vec![0, 0, 0, 1, 0, 0, 0, 0];
        data.extend_from_slice(text);
        let mut moov = boxed("name", b"\0\0\0\0iTunSMPB");
        moov.extend(boxed("data", &data));
        let want = Gap {
            head: 0x840,
            length: Some(0x3F31F6),
        };
        assert_eq!(parse(&moov, 44_100), Some(want));
    }

    #[test]
    fn junk_is_no_gap() {
        assert_eq!(parse(b"\0\0\0\x08iTunSMPB data", 44_100), None);
        assert_eq!(parse(&boxed("mvhd", &[0; 4]), 44_100), None);
    }
}
