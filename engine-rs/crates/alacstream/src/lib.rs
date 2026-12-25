//! ALAC fMP4 stream utilities, a port of Go `utils/alacstream`: reading the init segment and fragments,
//! cleaning the init up for players, and the CBCS decryption exchange with the key service.

use std::collections::HashMap;
use std::io::{self, Read, Write};

use bad_apple_mp4::{
    Box, DecryptTrackInfo, Error, Fragment, InitSegment, Mvex, SubSamplePattern, Tenc, Trex, decrypt_init,
};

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

// ── CBCS decryption through the key service ─────────────────────────────────────────────────

/// What can go wrong decrypting: the exchange with the key service, a malformed box, or a rule of the format.
#[derive(Debug)]
pub enum DecryptError {
    Io(io::Error),
    Mp4(Error),
    Msg(String),
    /// The decrypted samples are not ALAC: the key context decrypted to noise.
    Implausible(String),
}

impl std::fmt::Display for DecryptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecryptError::Io(e) => e.fmt(f),
            DecryptError::Mp4(e) => e.fmt(f),
            DecryptError::Msg(m) => f.write_str(m),
            DecryptError::Implausible(m) => write!(f, "decrypted audio is not valid ALAC: {m}"),
        }
    }
}

impl std::error::Error for DecryptError {}

impl From<io::Error> for DecryptError {
    fn from(e: io::Error) -> Self {
        DecryptError::Io(e)
    }
}

impl From<Error> for DecryptError {
    fn from(e: Error) -> Self {
        DecryptError::Mp4(e)
    }
}

fn dmsg<T>(m: impl Into<String>) -> Result<T, DecryptError> {
    Err(DecryptError::Msg(m.into()))
}

/// The connection to the key service: bytes written are buffered until `flush`, which is when the service
/// answers (the Go code uses a `bufio.ReadWriter`).
pub trait Conn: Read + Write {}
impl<T: Read + Write> Conn for T {}

/// Whole-block decryption of one protected range (ALAC, subsample pattern 0:0). Only whole 16-byte blocks go to
/// the service; the tail stays as it is.
fn cbcs_full_subsample_decrypt(data: &mut [u8], conn: &mut impl Conn) -> Result<(), DecryptError> {
    let n = data.len() & !0xf;
    // Nothing to decrypt (under one AES block): send nothing. A zero size is not an empty chunk on this wire, it
    // is the "end of this key" marker, and the decryptor would read the next sample's size as a new key header.
    if n == 0 {
        return Ok(());
    }
    conn.write_all(&(n as u32).to_le_bytes())?;
    conn.write_all(&data[..n])?;
    conn.flush()?;
    conn.read_exact(&mut data[..n])?;
    Ok(())
}

/// Pattern (stripe) decryption: `decrypt_len` bytes in every `decrypt_len + skip_len`, as video uses.
fn cbcs_stripe_decrypt(
    data: &mut [u8],
    conn: &mut impl Conn,
    decrypt_len: usize,
    skip_len: usize,
) -> Result<(), DecryptError> {
    let size = data.len();
    if size < decrypt_len {
        return Ok(());
    }
    let count = (size - decrypt_len) / (decrypt_len + skip_len) + 1;
    conn.write_all(&((count * decrypt_len) as u32).to_le_bytes())?;
    let mut pos = 0;
    loop {
        if size - pos < decrypt_len {
            break;
        }
        conn.write_all(&data[pos..pos + decrypt_len])?;
        pos += decrypt_len;
        if size - pos < skip_len {
            break;
        }
        pos += skip_len;
    }
    conn.flush()?;
    pos = 0;
    loop {
        if size - pos < decrypt_len {
            break;
        }
        conn.read_exact(&mut data[pos..pos + decrypt_len])?;
        pos += decrypt_len;
        if size - pos < skip_len {
            break;
        }
        pos += skip_len;
    }
    Ok(())
}

fn cbcs_decrypt_raw(
    data: &mut [u8],
    conn: &mut impl Conn,
    decrypt_len: usize,
    skip_len: usize,
) -> Result<(), DecryptError> {
    if skip_len == 0 {
        // Full encryption of the subsamples, as Apple Music ALAC.
        cbcs_full_subsample_decrypt(data, conn)
    } else {
        cbcs_stripe_decrypt(data, conn, decrypt_len, skip_len)
    }
}

/// Decrypts one cbcs sample in place.
pub fn cbcs_decrypt_sample(
    sample: &mut [u8],
    conn: &mut impl Conn,
    sub_samples: &[SubSamplePattern],
    tenc: &Tenc,
) -> Result<(), DecryptError> {
    let decrypt_len = usize::from(tenc.default_crypt_byte_block) * 16;
    let skip_len = usize::from(tenc.default_skip_byte_block) * 16;
    if sub_samples.is_empty() {
        return cbcs_decrypt_raw(sample, conn, decrypt_len, skip_len);
    }
    let mut pos: u32 = 0;
    for (j, ss) in sub_samples.iter().enumerate() {
        pos = pos.wrapping_add(u32::from(ss.bytes_of_clear_data));
        if ss.bytes_of_protected_data == 0 {
            continue;
        }
        // The sizes come from the file: a malformed senc is an error, not a slice panic.
        if u64::from(pos) + u64::from(ss.bytes_of_protected_data) > sample.len() as u64 {
            return dmsg(format!(
                "subsample {j} exceeds sample ({pos}+{} > {})",
                ss.bytes_of_protected_data,
                sample.len()
            ));
        }
        let (a, b) = (pos as usize, (pos + ss.bytes_of_protected_data) as usize);
        cbcs_decrypt_raw(&mut sample[a..b], conn, decrypt_len, skip_len)?;
        pos += ss.bytes_of_protected_data;
    }
    Ok(())
}

/// Decrypts the samples, each in place, with the subsample ranges `senc` holds for them.
pub fn cbcs_decrypt_samples(
    samples: &mut [&mut [u8]],
    conn: &mut impl Conn,
    tenc: &Tenc,
    sub_samples: &[Vec<SubSamplePattern>],
) -> Result<(), DecryptError> {
    if !sub_samples.is_empty() && sub_samples.len() < samples.len() {
        return dmsg(format!(
            "senc has {} subsample entries for {} samples",
            sub_samples.len(),
            samples.len()
        ));
    }
    for (i, sample) in samples.iter_mut().enumerate() {
        let subs: &[SubSamplePattern] = if sub_samples.is_empty() { &[] } else { &sub_samples[i] };
        cbcs_decrypt_sample(sample, conn, subs, tenc)?;
    }
    Ok(())
}

/// Decrypts every encrypted track fragment of `frag` through the key service and strips what described the
/// encryption (the `senc`, `saiz`, `saio` and `seig` sample groups, the `pssh`), moving the run data offsets by
/// the bytes taken out.
pub fn decrypt_fragment(
    frag: &mut Fragment,
    tracks: &HashMap<u32, DecryptTrackInfo>,
    conn: &mut impl Conn,
) -> Result<(), DecryptError> {
    decrypt_fragment_with(frag, tracks, conn, DecryptOptions::default())
}

/// [`decrypt_fragment`] with options: with `check_frames` the decrypted samples must look like ALAC, or the fragment
/// fails with [`DecryptError::Implausible`] before anything is stripped from it.
pub fn decrypt_fragment_with(
    frag: &mut Fragment,
    tracks: &HashMap<u32, DecryptTrackInfo>,
    conn: &mut impl Conn,
    opts: DecryptOptions,
) -> Result<(), DecryptError> {
    let Some(n_trafs) = frag.moof().map(|m| m.trafs().count()) else {
        return dmsg("fragment has no moof");
    };
    let mut bytes_removed = 0u64;
    for i in 0..n_trafs {
        let (track_id, has_tfhd) = {
            let traf = frag
                .moof()
                .and_then(|m| m.trafs().nth(i))
                .ok_or_else(|| DecryptError::Msg("traf vanished".into()))?;
            (traf.tfhd().map(|t| t.track_id), traf.tfhd().is_some())
        };
        let (true, Some(track_id)) = (has_tfhd, track_id) else {
            return dmsg("traf without tfhd");
        };
        let Some(ti) = tracks.get(&track_id) else {
            return dmsg(format!("could not find decryption info for track {track_id}"));
        };
        let Some(sinf) = &ti.sinf else {
            continue; // an unencrypted track
        };
        let (Some(schm), Some(tenc)) = (sinf.schm(), sinf.schi().and_then(|s| s.tenc())) else {
            return dmsg(format!("track {track_id}: incomplete sinf (schm/schi/tenc)"));
        };
        if &schm.scheme_type.0 != b"cbcs" {
            return dmsg(format!("scheme type {} not supported", schm.scheme_type));
        }
        {
            let traf = frag
                .moof_mut()
                .and_then(|m| m.trafs_mut().nth(i))
                .ok_or_else(|| DecryptError::Msg("traf vanished".into()))?;
            let (has_senc, parsed) = traf.contains_senc_box();
            if !has_senc {
                return dmsg("no senc box in traf");
            }
            if !parsed && let Some(senc) = traf.senc_mut() {
                // The sbgp and sgpd of type seig are ignored: they only say which KID applies to which sample.
                senc.parse_read_box(tenc.default_per_sample_iv_size)?;
            }
        }
        let sub_samples = frag
            .moof()
            .and_then(|m| m.trafs().nth(i))
            .and_then(|t| t.senc())
            .map(|s| s.sub_samples.clone())
            .unwrap_or_default();
        let samples = frag.get_full_samples(ti.trex.as_ref())?;
        let mdat = frag
            .mdat_mut()
            .ok_or_else(|| DecryptError::Msg("fragment has no mdat".into()))?;
        let ranges: Vec<std::ops::Range<usize>> = samples.iter().map(|s| s.data.clone()).collect();
        decrypt_ranges(mdat, &ranges, conn, tenc, &sub_samples)?;
        if opts.check_frames {
            check_alac_frames(&mdat.data, &ranges, &sub_samples)?;
        }
        bytes_removed += frag
            .moof_mut()
            .and_then(|m| m.trafs_mut().nth(i))
            .map_or(0, bad_apple_mp4::Traf::remove_encryption_boxes);
    }
    if let Some(moof) = frag.moof_mut() {
        bytes_removed += moof.remove_psshs().1;
        for traf in moof.trafs_mut() {
            for trun in traf.truns_mut() {
                trun.data_offset = trun.data_offset.wrapping_sub(bytes_removed as i32);
            }
        }
    }
    Ok(())
}

/// Decrypts the samples at `ranges` of the `mdat`, in order, each in place. Ranges inside the data that do not
/// overlap go to [`cbcs_decrypt_samples`] as separate slices. Ranges that overlap (a damaged `trun` can point two
/// samples at the same bytes) or reach past the data into the zeros Go's slice capacity leaves there are decrypted
/// one after the other through a copy, so a later sample sees what an earlier one left, as aliased slices do.
fn decrypt_ranges(
    mdat: &mut bad_apple_mp4::Mdat,
    ranges: &[std::ops::Range<usize>],
    conn: &mut impl Conn,
    tenc: &Tenc,
    sub_samples: &[Vec<SubSamplePattern>],
) -> Result<(), DecryptError> {
    let mut order: Vec<usize> = (0..ranges.len()).collect();
    order.sort_by_key(|&i| ranges[i].start);
    let disjoint = order.windows(2).all(|w| ranges[w[0]].end <= ranges[w[1]].start);
    let inside = ranges.iter().all(|r| r.end <= mdat.data.len());
    if !disjoint || !inside {
        if !sub_samples.is_empty() && sub_samples.len() < ranges.len() {
            return dmsg(format!(
                "senc has {} subsample entries for {} samples",
                sub_samples.len(),
                ranges.len()
            ));
        }
        for (i, r) in ranges.iter().enumerate() {
            let subs: &[SubSamplePattern] = if sub_samples.is_empty() { &[] } else { &sub_samples[i] };
            mdat.with_range(r.clone(), |tmp| cbcs_decrypt_sample(tmp, conn, subs, tenc))?;
        }
        return Ok(());
    }
    // Split the data into disjoint slices in file order, then put them back in sample order.
    let mut slices: Vec<Option<&mut [u8]>> = (0..ranges.len()).map(|_| None).collect();
    let mut rest: &mut [u8] = &mut mdat.data;
    let mut consumed = 0usize;
    for &i in &order {
        let r = &ranges[i];
        let (_, tail) = std::mem::take(&mut rest).split_at_mut(r.start - consumed);
        let (head, tail) = tail.split_at_mut(r.end - r.start);
        slices[i] = Some(head);
        rest = tail;
        consumed = r.end;
    }
    let mut refs: Vec<&mut [u8]> = slices.into_iter().map(|s| s.unwrap_or_default()).collect();
    cbcs_decrypt_samples(&mut refs, conn, tenc, sub_samples)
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

mod framecheck;
use framecheck::check_alac_frames;
pub use framecheck::{DecryptOptions, init_channel_count, scan_decrypted};

#[cfg(test)]
mod tests;
