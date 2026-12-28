//! Fragmented MP4 to a raw E-AC-3 stream. Cavern's pipe server reads from a queue it cannot seek in, and its MP4 reader has to
//! seek, so the Atmos track (a decrypted fragmented MP4) is unpacked here and the server gets the E-AC-3 frames alone.

use std::io::{self, Write};

/// Wraps a writer: bytes that start like an MP4 file or fragment come out as the concatenated samples of their fragments;
/// anything else passes through unchanged.
pub struct Ec3Demux<W: Write> {
    out: W,
    buf: Vec<u8>,
    /// Absolute stream offset of `buf[0]`.
    pos: u64,
    mode: Mode,
    /// Samples (absolute offset, size) announced by the last `moof`, waiting for their `mdat`.
    pending: Vec<(u64, u32)>,
}

#[derive(PartialEq)]
enum Mode {
    Unknown,
    Mp4,
    Raw,
}

impl<W: Write> Ec3Demux<W> {
    pub fn new(out: W) -> Self {
        Ec3Demux {
            out,
            buf: Vec::new(),
            pos: 0,
            mode: Mode::Unknown,
            pending: Vec::new(),
        }
    }

    pub fn into_inner(self) -> W {
        self.out
    }

    pub fn get_ref(&self) -> &W {
        &self.out
    }

    pub fn get_mut(&mut self) -> &mut W {
        &mut self.out
    }

    /// Handles every complete box in the buffer.
    fn drain(&mut self) -> io::Result<()> {
        loop {
            if self.buf.len() < 8 {
                return Ok(());
            }
            let b = &self.buf;
            let size32 = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
            let typ = [b[4], b[5], b[6], b[7]];
            let (hdr, size) = match size32 {
                1 => {
                    if b.len() < 16 {
                        return Ok(());
                    }
                    (16usize, u64::from_be_bytes(b[8..16].try_into().expect("8 bytes")))
                }
                0 => (8, u64::MAX), // to the end of the stream
                n => (8, u64::from(n)),
            };
            if size < hdr as u64 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "mp4: bad box size"));
            }
            if size == u64::MAX {
                // A box with no end: only the last mdat is written like that; take what is here as its payload.
                if &typ == b"mdat" {
                    let total = self.buf.len() as u64;
                    self.take_mdat(hdr, total)?;
                }
                return Ok(());
            }
            if (self.buf.len() as u64) < size {
                return Ok(());
            }
            let size = size as usize;
            match &typ {
                b"moof" => self.pending = parse_moof(&self.buf[hdr..size], self.pos)?,
                b"mdat" => self.take_mdat(hdr, size as u64)?,
                _ => {}
            }
            self.buf.drain(..size);
            self.pos += size as u64;
        }
    }

    /// Writes the pending samples that lie inside this `mdat` (box start = `self.pos`).
    fn take_mdat(&mut self, hdr: usize, size: u64) -> io::Result<()> {
        let start = self.pos + hdr as u64;
        let end = self.pos + size;
        for (off, len) in std::mem::take(&mut self.pending) {
            if off >= start && off.checked_add(u64::from(len)).is_some_and(|stop| stop <= end) {
                let a = (off - self.pos) as usize;
                self.out.write_all(&self.buf[a..a + len as usize])?;
            }
        }
        Ok(())
    }
}

fn be32(b: &[u8], at: usize) -> io::Result<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "mp4: short box"))
}

/// The children of a container box payload as (type, payload) pairs.
fn children(mut b: &[u8]) -> io::Result<Vec<([u8; 4], &[u8])>> {
    let mut v = Vec::new();
    while b.len() >= 8 {
        let n = be32(b, 0)? as usize;
        if n < 8 || n > b.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "mp4: bad child size"));
        }
        v.push(([b[4], b[5], b[6], b[7]], &b[8..n]));
        b = &b[n..];
    }
    Ok(v)
}

/// More than any fragment holds: hours of 32 ms frames.
const MAX_SAMPLES: usize = 1 << 20;

/// The samples of every track fragment of a `moof` payload; `moof_start` is the stream offset of the `moof` box.
fn parse_moof(payload: &[u8], moof_start: u64) -> io::Result<Vec<(u64, u32)>> {
    let mut out = Vec::new();
    for (t, traf) in children(payload)? {
        if &t != b"traf" {
            continue;
        }
        let (mut base, mut default_size) = (moof_start, 0u32);
        for (t, p) in children(traf)? {
            match &t {
                b"tfhd" => {
                    let flags = be32(p, 0)? & 0x00FF_FFFF;
                    let mut at = 8;
                    if flags & 0x1 != 0 {
                        let hi = u64::from(be32(p, at)?);
                        base = (hi << 32) | u64::from(be32(p, at + 4)?);
                        at += 8;
                    }
                    if flags & 0x2 != 0 {
                        at += 4;
                    }
                    if flags & 0x8 != 0 {
                        at += 4;
                    }
                    if flags & 0x10 != 0 {
                        default_size = be32(p, at)?;
                    }
                }
                b"trun" => {
                    let flags = be32(p, 0)? & 0x00FF_FFFF;
                    let count = be32(p, 4)? as usize;
                    let mut at = 8;
                    let mut off = base;
                    if flags & 0x1 != 0 {
                        let d = i64::from(be32(p, at)? as i32);
                        off = base.wrapping_add_signed(d);
                        at += 4;
                    }
                    if flags & 0x4 != 0 {
                        at += 4;
                    }
                    // The count alone sizes the list: a `trun` without per-sample fields is 8 bytes for any number.
                    if count > MAX_SAMPLES.saturating_sub(out.len()) {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "mp4: too many samples"));
                    }
                    for _ in 0..count {
                        if flags & 0x100 != 0 {
                            at += 4;
                        }
                        let size = if flags & 0x200 != 0 {
                            let s = be32(p, at)?;
                            at += 4;
                            s
                        } else {
                            default_size
                        };
                        if flags & 0x400 != 0 {
                            at += 4;
                        }
                        if flags & 0x800 != 0 {
                            at += 4;
                        }
                        out.push((off, size));
                        off = off.saturating_add(u64::from(size));
                    }
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

impl<W: Write> Write for Ec3Demux<W> {
    fn write(&mut self, p: &[u8]) -> io::Result<usize> {
        if self.mode == Mode::Raw {
            return self.out.write(p);
        }
        self.buf.extend_from_slice(p);
        if self.mode == Mode::Unknown {
            if self.buf.len() < 8 {
                return Ok(p.len());
            }
            self.mode = if matches!(&self.buf[4..8], b"ftyp" | b"styp" | b"moof" | b"moov") {
                Mode::Mp4
            } else {
                Mode::Raw
            };
            if self.mode == Mode::Raw {
                let held = std::mem::take(&mut self.buf);
                self.out.write_all(&held)?;
                return Ok(p.len());
            }
        }
        self.drain()?;
        Ok(p.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(t: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(t);
        v.extend_from_slice(body);
        v
    }

    /// A fragment of `sizes` samples with the data offset relative to the moof, as Apple and ffmpeg write it.
    fn fragment(samples: &[&[u8]], default_size: bool) -> Vec<u8> {
        let mut tfhd = vec![0, 0x02, 0, 0x20]; // default-base-is-moof, default-sample-size when asked
        if default_size {
            tfhd = vec![0, 0x02, 0, 0x30];
        }
        tfhd.extend_from_slice(&1u32.to_be_bytes());
        if default_size {
            tfhd.extend_from_slice(&(samples[0].len() as u32).to_be_bytes());
        }
        let flags: u32 = if default_size { 0x1 } else { 0x201 };
        let mut trun = flags.to_be_bytes().to_vec();
        trun.extend_from_slice(&(samples.len() as u32).to_be_bytes());
        let trun_at = trun.len();
        trun.extend_from_slice(&0u32.to_be_bytes()); // data offset, set below
        if !default_size {
            for s in samples {
                trun.extend_from_slice(&(s.len() as u32).to_be_bytes());
            }
        }
        let traf = bx(b"traf", &[bx(b"tfhd", &tfhd), bx(b"trun", &trun)].concat());
        let moof_len = 8 + traf.len();
        let off = (moof_len + 8) as u32;
        let mut trun2 = trun.clone();
        trun2[trun_at..trun_at + 4].copy_from_slice(&off.to_be_bytes());
        let traf = bx(b"traf", &[bx(b"tfhd", &tfhd), bx(b"trun", &trun2)].concat());
        let mdat = bx(b"mdat", &samples.concat());
        [bx(b"moof", &traf), mdat].concat()
    }

    fn demux(chunks: &[&[u8]]) -> Vec<u8> {
        let mut d = Ec3Demux::new(Vec::new());
        for c in chunks {
            d.write_all(c).unwrap();
        }
        d.into_inner()
    }

    #[test]
    fn the_samples_of_every_fragment_come_out_in_order() {
        let s1: &[u8] = &[0x0B, 0x77, 1, 2, 3];
        let s2: &[u8] = &[0x0B, 0x77, 4, 5];
        let s3: &[u8] = &[0x0B, 0x77, 6];
        let file = [
            bx(b"ftyp", b"iso5"),
            bx(b"moov", b"xx"),
            fragment(&[s1, s2], false),
            fragment(&[s3], true),
        ]
        .concat();
        let want = [s1, s2, s3].concat();
        assert_eq!(demux(&[&file]), want);
        // Fed a byte at a time, and in odd pieces, the result is the same.
        let singles: Vec<&[u8]> = file.chunks(1).collect();
        assert_eq!(demux(&singles), want);
        let odd: Vec<&[u8]> = file.chunks(7).collect();
        assert_eq!(demux(&odd), want);
    }

    #[test]
    fn a_raw_stream_passes_through_untouched() {
        let raw = [0x0B, 0x77, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        assert_eq!(demux(&[&raw[..3], &raw[3..]]), raw);
        assert_eq!(
            demux(&[b"abc"]),
            b"",
            "fewer than 8 bytes are held until the kind is known"
        );
    }

    #[test]
    fn a_damaged_box_is_an_error() {
        let mut d = Ec3Demux::new(Vec::new());
        let mut bad = bx(b"ftyp", b"iso5");
        bad.extend_from_slice(&[0, 0, 0, 4, b'm', b'o', b'o', b'f']); // size 4 < header
        assert!(d.write_all(&bad).is_err());
    }

    #[test]
    fn long_and_open_ended_boxes_are_read_and_damaged_ones_refused() {
        // A 64-bit box size, then an mdat that runs to the end of the stream.
        let mut long = 1u32.to_be_bytes().to_vec();
        long.extend_from_slice(b"free");
        long.extend_from_slice(&20u64.to_be_bytes());
        long.extend_from_slice(&[0; 4]);
        let mut open = 0u32.to_be_bytes().to_vec();
        open.extend_from_slice(b"mdat");
        open.extend_from_slice(b"abc");
        let file = [bx(b"ftyp", b"iso5"), long.clone(), open].concat();
        assert!(demux(&[&file]).is_empty(), "no fragment announced any sample");
        // The long size may arrive in pieces.
        let mut d = Ec3Demux::new(Vec::new());
        d.write_all(&bx(b"ftyp", b"iso5")).unwrap();
        d.write_all(&long[..10]).unwrap();
        d.write_all(&long[10..]).unwrap();
        d.flush().unwrap();
        d.get_mut().push(7);
        assert_eq!(d.get_ref(), &[7]);

        for bad in [
            [bx(b"ftyp", b"iso5"), 4u32.to_be_bytes().to_vec(), b"free".to_vec()].concat(),
            [bx(b"ftyp", b"iso5"), bx(b"moof", &3u32.to_be_bytes().repeat(2))].concat(),
            [bx(b"ftyp", b"iso5"), bx(b"moof", &bx(b"traf", &bx(b"tfhd", &[0, 0])))].concat(),
        ] {
            assert!(Ec3Demux::new(Vec::new()).write_all(&bad).is_err());
        }
        // Not MP4 at all: passed through as it is.
        assert_eq!(demux(&[b"\x0bwraw e-ac-3", b" more"]), b"\x0bwraw e-ac-3 more");
    }

    #[test]
    fn a_fragment_announcing_absurd_samples_is_refused() {
        // A trun with no per-sample fields costs 8 bytes however many samples it claims.
        let trun = [0u32.to_be_bytes(), u32::MAX.to_be_bytes()].concat();
        let many = bx(b"moof", &bx(b"traf", &bx(b"trun", &trun)));
        assert!(Ec3Demux::new(Vec::new()).write_all(&many).is_err());
        // A base data offset at the end of the address space must not wrap round into the buffer.
        let mut tfhd = 1u32.to_be_bytes().to_vec();
        tfhd.extend_from_slice(&1u32.to_be_bytes());
        tfhd.extend_from_slice(&(u64::MAX - 1).to_be_bytes());
        let trun = [0x200u32.to_be_bytes(), 1u32.to_be_bytes(), 16u32.to_be_bytes()].concat();
        let far = bx(
            b"moof",
            &bx(b"traf", &[bx(b"tfhd", &tfhd), bx(b"trun", &trun)].concat()),
        );
        assert!(demux(&[&far, &bx(b"mdat", &[0; 16])]).is_empty());
    }
}
