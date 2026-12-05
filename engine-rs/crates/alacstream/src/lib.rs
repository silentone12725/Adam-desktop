//! ALAC fMP4 stream utilities, a port of Go `utils/alacstream`: reading the init segment and fragments,
//! cleaning the init up for players, and the CBCS decryption exchange with the key service.

use std::collections::HashMap;
use std::io::{self, Read, Write};

use bad_apple_mp4::{Box, DecryptTrackInfo, Error, Fragment, InitSegment, Mvex, Trex, decrypt_init};

/// Removes what is known to upset downstream players and muxers from an init segment.
///
/// Every ALAC or EC-3 track carries two identical sample entries once its encryption is stripped (two IVs are
/// needed to decrypt it); they collapse to one. An `mvex` is added when missing, because players (VLC, mpv,
/// ffmpeg) need it to know the file is fragmented and otherwise stop after the first moof and mdat.
pub fn sanitize_init(init: Option<&mut InitSegment>) -> Result<(), String> {
    let no_track = || "init segment has no track".to_string();
    let init = init.ok_or_else(no_track)?;
    let moov = init.moov_mut().ok_or_else(no_track)?;
    if moov.traks().next().is_none() {
        return Err(no_track());
    }
    if moov.traks().count() > 1 {
        return Err("more than 1 track found".into());
    }
    let track_id;
    {
        let trak = moov.traks_mut().next().ok_or_else(no_track)?;
        let no_stsd = || "init segment track has no sample description".to_string();
        track_id = trak.tkhd().ok_or_else(no_stsd)?.track_id;
        let stsd = trak
            .mdia_mut()
            .and_then(|m| m.minf_mut())
            .and_then(|m| m.stbl_mut())
            .and_then(|m| m.stsd_mut())
            .ok_or_else(no_stsd)?;
        // Some programs (cuetools, for one) do not like more than one entry in stsd.
        if stsd.sample_count == 2 {
            if stsd.children[0].typ() != stsd.children[1].typ() {
                return Err("children in stsd are not of the same type".into());
            }
            stsd.children.truncate(1);
            stsd.sample_count = 1;
        } else if stsd.sample_count > 2 {
            return Err(format!(
                "expected only 1 or 2 entries in stsd, got {}",
                stsd.sample_count
            ));
        }
    }
    if moov.mvex().is_none() {
        let mut mvex = Mvex::default();
        mvex.add_child(Box::Trex(Trex {
            default_sample_duration: 4096,
            ..Trex::create(track_id)
        }));
        moov.add_child(Box::Mvex(mvex));
    }
    Ok(())
}

/// Reads boxes from `r` until a `moov`, keeping only `ftyp` and `moov`: a `pssh` or any other top-level box is
/// consumed and dropped, so Apple variants that put one before or between them still work. Returns the init
/// segment and the offset after the last box read.
pub fn read_init_segment(r: &mut impl Read) -> Result<(InitSegment, u64), (Error, u64)> {
    let mut offset = 0u64;
    let mut init = InitSegment::new();
    let mut has_moov = false;
    let mut i = 0;
    while i < 64 && !has_moov {
        let b = bad_apple_mp4::decode_box(offset, r).map_err(|e| (e, offset))?;
        offset += b.size();
        match &b {
            Box::Ftyp(_) => init.add_child(b),
            Box::Moov(_) => {
                has_moov = true;
                init.add_child(b);
            }
            _ => {}
        }
        i += 1;
    }
    if !has_moov {
        return Err((
            Error::Msg("no moov box found in init segment after 64 boxes".into()),
            offset,
        ));
    }
    Ok((init, offset))
}

/// A connection that can be closed after the last write.
pub trait CloseWrite: Write {
    fn close(&mut self) -> io::Result<()>;
}

/// The error text for a key-service answer that did not come in time.
pub const ERR_TIMEOUT: &str = "response timed out";

/// Ends the exchange: five zero bytes reset the loops on the key service's side, then the connection is closed
/// whether or not they were written.
pub fn close<C: CloseWrite>(conn: &mut C) -> io::Result<()> {
    let r = conn.write_all(&[0, 0, 0, 0, 0]);
    let _ = conn.close();
    r
}

/// Four zero bytes: the next strings name a new key.
pub fn switch_keys(conn: &mut impl Write) -> io::Result<()> {
    conn.write_all(&[0, 0, 0, 0])
}

/// A one-byte length and the string, for an adam ID or a key URI. A longer string would desynchronise the stream,
/// so it is refused.
pub fn send_string(conn: &mut impl Write, uri: &str) -> io::Result<()> {
    if uri.len() > 255 {
        return Err(io::Error::other(format!(
            "string of {} bytes does not fit the one-byte length",
            uri.len()
        )));
    }
    conn.write_all(&[uri.len() as u8])?;
    conn.write_all(uri.as_bytes())
}

/// Reads the next fragment: `moof` (and `emsg`, `prft`) boxes up to and including the `mdat`. `Ok((None, _))` is a
/// clean end of the stream; a `moof` with no `mdat` after it means the stream was cut, not finished. Other boxes
/// in between are ignored. Returns the offset after what was read, also with an error.
pub fn read_next_fragment(r: &mut impl Read, mut offset: u64) -> Result<(Option<Fragment>, u64), (Error, u64)> {
    let mut frag = Fragment::new();
    loop {
        let b = match bad_apple_mp4::decode_box(offset, r) {
            Err(Error::Eof) => {
                if !frag.children.is_empty() {
                    return Err((Error::UnexpectedEof, offset));
                }
                return Ok((None, offset));
            }
            Err(e) => return Err((e, offset)),
            Ok(b) => b,
        };
        offset += b.size();
        match &b {
            Box::Moof(_) => frag.add_child(b),
            Box::Mdat(_) => {
                frag.add_child(b);
                break;
            }
            b if matches!(&b.typ().0, b"emsg" | b"prft") => frag.add_child(b.clone()),
            b => bad_apple_core::vlog!("[WARN] ignoring box mid-stream type={}", b.typ()),
        }
    }
    if frag.moof().is_none() {
        return Err((
            Error::Msg(format!("mdat without a preceding moof (box ends @ offset {offset})")),
            offset,
        ));
    }
    Ok((Some(frag), offset))
}

/// `FilterSbgpSgpd`: the children without the encryption-related `sbgp` and `sgpd` (grouping type `seam` or
/// `seig`), and how many bytes that removed. Others, such as `roll`, stay.
pub fn filter_sbgp_sgpd(children: Vec<Box>) -> (Vec<Box>, u64) {
    let mut removed = 0u64;
    let mut kept = Vec::with_capacity(children.len());
    for c in children {
        let encryption_group = match &c {
            Box::Sbgp(b) => matches!(&b.grouping_type.0, b"seam" | b"seig"),
            Box::Sgpd(b) => matches!(&b.grouping_type.0, b"seam" | b"seig"),
            _ => false,
        };
        if encryption_group {
            removed += c.size();
        } else {
            kept.push(c);
        }
    }
    (kept, removed)
}

/// `TransformInit`: the decryption info of every track by track ID, with the encryption-related boxes taken out
/// of the init. On an error the tracks found so far come back with it.
pub fn transform_init(init: &mut InitSegment) -> (HashMap<u32, DecryptTrackInfo>, Option<Error>) {
    let (di, err) = decrypt_init(init);
    let tracks: HashMap<u32, DecryptTrackInfo> = di.track_infos.into_iter().map(|t| (t.track_id, t)).collect();
    if err.is_some() {
        return (tracks, err);
    }
    if let Some(moov) = init.moov_mut() {
        for trak in moov.traks_mut() {
            if let Some(stbl) = trak.mdia_mut().and_then(|m| m.minf_mut()).and_then(|m| m.stbl_mut()) {
                stbl.children = filter_sbgp_sgpd(std::mem::take(&mut stbl.children)).0;
            }
        }
    }
    (tracks, None)
}

#[cfg(test)]
mod tests;
