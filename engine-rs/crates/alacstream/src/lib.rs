//! ALAC fMP4 stream utilities, a port of Go `utils/alacstream`: reading the init segment and fragments,
//! cleaning the init up for players, and the CBCS decryption exchange with the key service.

use std::io::Read;

use bad_apple_mp4::{Box, Error, InitSegment, Moov, Mvex, Trex};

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

#[allow(dead_code)]
fn _uses(_: &Moov) {}

#[cfg(test)]
mod tests;
