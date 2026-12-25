//! The zip handling behind identity bundles. Import treats the file as hostile, so the reader accepts exactly what Go's
//! `archive/zip` reader plus the engine's checks accept (`readStrictZip` in `identity_bundle.go`): the archive starts with
//! a local header and ends with its end-of-central-directory record carrying no comment, is not zip64, holds only the
//! expected names (each within its size limit), and no entry has encryption, extra fields, comments, overlapping data, a
//! deceptive size or a wrong checksum. Anything else is `None`; the caller says only "invalid".

use std::collections::{BTreeMap, HashMap};
use std::io::Read;

/// The largest bundle (and so the largest inner zip) the reader looks at.
pub const MAX_BUNDLE_BYTES: usize = 256 << 10;
/// Rejects a zip whose entries expand beyond any real identity file.
const MAX_ZIP_RATIO: u64 = 200;

fn u16le(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

struct Entry {
    name: Vec<u8>,
    creator_version: u16,
    flags: u16,
    method: u16,
    crc32: u32,
    comp: u64,
    uncomp: u64,
    extra_len: usize,
    comment_len: usize,
    ext_attrs: u32,
    header_offset: i64,
}

/// `readDirectoryHeader`: one central-directory entry at the start of `b`, and its length; `None` when `b` does not
/// start with a complete, well-signed entry.
fn directory_header(b: &[u8]) -> Option<(Entry, usize)> {
    if b.len() < 46 || u32le(b, 0) != 0x0201_4b50 {
        return None;
    }
    let (name_len, extra_len, comment_len) = (u16le(b, 28) as usize, u16le(b, 30) as usize, u16le(b, 32) as usize);
    let total = 46 + name_len + extra_len + comment_len;
    if b.len() < total {
        return None;
    }
    let e = Entry {
        name: b[46..46 + name_len].to_vec(),
        creator_version: u16le(b, 4),
        flags: u16le(b, 8),
        method: u16le(b, 10),
        crc32: u32le(b, 16),
        comp: u64::from(u32le(b, 20)),
        uncomp: u64::from(u32le(b, 24)),
        extra_len,
        comment_len,
        ext_attrs: u32le(b, 38),
        header_offset: i64::from(u32le(b, 42)),
    };
    // a zip64 extra block could replace sizes and the offset; bundles carry no extra fields, and an entry with one is
    // refused below, so the sizes read here are the ones that count
    Some((e, total))
}

/// `FileHeader.Mode` reduced to the one question asked of it: is this a plain regular file (not a directory, link,
/// device, pipe or socket)?
fn is_regular(e: &Entry) -> bool {
    let mut dir_or_special = e.name.last() == Some(&b'/');
    match e.creator_version >> 8 {
        3 | 19 => {
            // Unix or macOS: the mode is in the high half of the external attributes
            let m = e.ext_attrs >> 16;
            dir_or_special |= matches!(
                m & 0o170000,
                0o060000 | 0o020000 | 0o040000 | 0o010000 | 0o120000 | 0o140000
            );
        }
        11 | 14 | 0 => dir_or_special |= e.ext_attrs & 0x10 != 0,
        _ => {}
    }
    !dir_or_special
}

/// Reads a strict zip. `limits` names the entries allowed (each at most its limit), `required` those that must be there.
pub fn read_strict_zip(
    data: &[u8],
    limits: &HashMap<&str, u64>,
    required: &[&str],
) -> Option<BTreeMap<String, Vec<u8>>> {
    const EOCD: usize = 22;
    if data.len() < EOCD + 4 || data.len() > MAX_BUNDLE_BYTES {
        return None;
    }
    if !data.starts_with(b"PK\x03\x04") {
        return None;
    }
    let tail = &data[data.len() - EOCD..];
    if !tail.starts_with(b"PK\x05\x06") || tail[20] != 0 || tail[21] != 0 {
        return None;
    }
    if data.len() >= EOCD + 20 && data[data.len() - EOCD - 20..].starts_with(b"PK\x06\x07") {
        return None;
    }
    let size = data.len() as i64;
    let eocd_offset = size - EOCD as i64;
    let (records, dir_size, dir_offset) = (u16le(tail, 10), u32le(tail, 12), u32le(tail, 16));
    // the values that mean zip64 are refused (Go would look for a zip64 record that the checks above exclude)
    if records == 0xffff || dir_size == 0xffff_ffff || dir_offset == 0xffff_ffff {
        return None;
    }
    let mut base = eocd_offset - i64::from(dir_size) - i64::from(dir_offset);
    let o = base + i64::from(dir_offset);
    if o < 0 || o >= size {
        return None;
    }
    if base > 0 && directory_header(&data[(dir_offset as usize).min(data.len())..]).is_some() {
        base = 0;
    }
    let start = base + i64::from(dir_offset);
    if start < 0 || start > size {
        return None;
    }
    let mut files = Vec::new();
    let mut rest = &data[start as usize..];
    while let Some((e, n)) = directory_header(rest) {
        files.push(e);
        rest = &rest[n..];
    }
    if files.len() as u16 != records {
        return None;
    }
    if files.len() > limits.len() || files.len() < required.len() {
        return None;
    }

    let mut out: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut last_end: i64 = 0;
    for mut f in files {
        f.header_offset += base;
        let name = String::from_utf8(f.name.clone()).ok()?;
        let limit = *limits.get(name.as_str())?;
        if out.contains_key(&name) || !is_regular(&f) {
            return None;
        }
        if (f.method != 0 && f.method != 8) || f.flags & 0x1 != 0 || f.extra_len != 0 || f.comment_len != 0 {
            return None;
        }
        if f.uncomp > limit || f.comp > limit + 1024 {
            return None;
        }
        if f.comp > 0 && f.uncomp / f.comp > MAX_ZIP_RATIO {
            return None;
        }
        // the local header must be there, and entries must not overlap or share bytes
        let ho = usize::try_from(f.header_offset).ok()?;
        let local = data.get(ho..ho.checked_add(30)?)?;
        if u32le(local, 0) != 0x0403_4b50 {
            return None;
        }
        let off = f.header_offset + 30 + i64::from(u16le(local, 26)) + i64::from(u16le(local, 28));
        if off < last_end {
            return None;
        }
        last_end = off + f.comp as i64;
        let body = section(data, off, f.comp);
        let content = decompress(f.method, body, f.uncomp)?;
        if content.len() as u64 != f.uncomp {
            return None;
        }
        let crc = crc32fast::hash(&content);
        if f.flags & 0x8 != 0 {
            // a data descriptor follows the data: an optional signature, then the checksum
            let desc = section(data, off + f.comp as i64, 16);
            let crc_in_desc = if desc.len() >= 4 && u32le(desc, 0) == 0x0807_4b50 {
                if desc.len() < 16 { return None } else { u32le(desc, 4) }
            } else {
                if desc.len() < 12 { return None } else { u32le(desc, 0) }
            };
            if crc_in_desc != f.crc32 || crc != f.crc32 {
                return None;
            }
        } else if f.crc32 != 0 && crc != f.crc32 {
            return None;
        }
        out.insert(name, content);
    }
    required.iter().all(|n| out.contains_key(*n)).then_some(out)
}

/// `size` bytes of `data` at `off`, clipped to the end of the data (a section reader reads what is there).
fn section(data: &[u8], off: i64, size: u64) -> &[u8] {
    let Ok(off) = usize::try_from(off) else { return &[] };
    if off >= data.len() {
        return &[];
    }
    let end = off
        .saturating_add(usize::try_from(size).unwrap_or(usize::MAX))
        .min(data.len());
    &data[off..end]
}

/// The entry's content, which must come out at exactly `want` bytes: more is a lie about the size, fewer a short entry.
fn decompress(method: u16, body: &[u8], want: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let cap = want + 1;
    match method {
        0 => (&body[..body.len().min(cap as usize)]).read_to_end(&mut out).ok()?,
        _ => flate2::read::DeflateDecoder::new(body)
            .take(cap)
            .read_to_end(&mut out)
            .ok()?,
    };
    (out.len() as u64 == want).then_some(out)
}

/// Writes the named entries in order, stored, with no timestamps, extra fields or comments: exactly what the strict
/// reader accepts.
pub fn write_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let crc = crc32fast::hash(data);
        let offset = out.len() as u32;
        let n = name.len() as u16;
        let mut local = b"PK\x03\x04".to_vec();
        local.extend_from_slice(&20u16.to_le_bytes()); // version needed
        local.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]); // flags, method (store), time, date
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&n.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&local);
        out.extend_from_slice(data);

        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&(3u16 << 8 | 20).to_le_bytes()); // made by Unix, version 2.0
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&n.to_le_bytes());
        central.extend_from_slice(&[0; 6]); // extra, comment, disk
        central.extend_from_slice(&[0; 2]); // internal attributes
        central.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let dir_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&dir_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}
