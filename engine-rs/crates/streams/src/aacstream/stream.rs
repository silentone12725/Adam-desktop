//! `stream.go`: the fragment-by-fragment decrypt and passthrough pipelines.
//!
//! Differences from Go, on purpose: the unused `iv` argument of `DecryptMP4Streaming` is dropped, and a fragment or
//! the init segment is encoded into memory and handed to the writer in one `write_all` (Go's `Encode(w)` may split
//! the same bytes over several writes; the bytes are the same).

use std::io::{self, BufReader, Read, Write};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_core::pipeline::{actual_start_from_context, seek_target_from_context};
use bad_apple_core::{UnexpectedEof, wrap};
use bad_apple_mp4::{Box as Mp4Box, Error as Mp4Error, Fragment, InitSegment, Tfdt, Trak};

use super::errors::is_no_senc_box;

const READ_AHEAD: usize = 1 << 20;

/// `adamDebug`: 0 = unset (read `ADAM_DEBUG`), 1 = off, 2 = on. Tests flip it with [`set_debug`].
static DEBUG: AtomicU8 = AtomicU8::new(0);

fn debug() -> bool {
    static ENV: OnceLock<bool> = OnceLock::new();
    match DEBUG.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *ENV.get_or_init(|| std::env::var("ADAM_DEBUG").is_ok_and(|v| v == "1")),
    }
}

#[cfg(test)]
pub(crate) fn set_debug(on: bool) {
    DEBUG.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

fn handler_type(trak: &Trak) -> Option<[u8; 4]> {
    trak.mdia()?.children.iter().find_map(|b| match b {
        Mp4Box::Hdlr(h) => Some(h.handler_type.0),
        _ => None,
    })
}

/// Keeps the first error the input returned, as it was. The MP4 layer turns a failed read into text, which would hide
/// what kind of failure it was (a network error says nothing about the key; a decrypt error might).
struct Tracked<R> {
    inner: R,
    slot: Arc<Mutex<Option<io::Error>>>,
}

impl<R: Read> Read for Tracked<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.inner.read(buf) {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => {
                let (kind, text) = (e.kind(), e.to_string());
                self.slot.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(e);
                Err(io::Error::new(kind, text))
            }
            r => r,
        }
    }
}

type Slot = Arc<Mutex<Option<io::Error>>>;

fn tracked<R: Read>(r: R) -> (BufReader<Tracked<R>>, Slot) {
    let slot: Slot = Arc::default();
    let t = Tracked {
        inner: r,
        slot: slot.clone(),
    };
    (BufReader::with_capacity(READ_AHEAD, t), slot)
}

/// The input's own error when it failed (that is what stopped the parse), else the parse error.
fn cause(slot: &Slot, parse: anyhow::Error) -> anyhow::Error {
    slot.lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .map_or(parse, anyhow::Error::from)
}

/// The MP4 layer's error as an error value: its `UnexpectedEof` is `io.ErrUnexpectedEOF`, which callers look for.
fn mp4_err(e: Mp4Error) -> anyhow::Error {
    match e {
        Mp4Error::UnexpectedEof => UnexpectedEof.into(),
        e => anyhow!("{e}"),
    }
}

/// `audioTimescale`: the timescale of the first track that has one, 44100 (standard AAC) when there is none.
pub fn audio_timescale(init: &InitSegment) -> u64 {
    if let Some(moov) = init.moov() {
        for trak in moov.traks() {
            if let Some(m) = trak.mdia().and_then(|m| m.mdhd())
                && m.timescale > 0
            {
                return u64::from(m.timescale);
            }
        }
    }
    44100
}

/// `fragDurationTicks`: the duration of the first run, from `tfhd`'s default sample duration (1024 when it has none,
/// one AAC-LC frame). Using the stream timescale as the fallback would give 44100 x samples, about 430 s, not 10 s.
pub fn frag_duration_ticks(frag: &Fragment) -> u64 {
    let Some(traf) = frag.moof().and_then(|m| m.traf()) else {
        return 0;
    };
    let Some(trun) = traf.truns().next() else {
        return 0;
    };
    let mut dur = 1024u32;
    if let Some(tfhd) = traf.tfhd()
        && tfhd.has_default_sample_duration()
        && tfhd.default_sample_duration > 0
    {
        dur = tfhd.default_sample_duration;
    }
    trun.duration(dur)
}

fn normalise_ids(frag: &mut Fragment) {
    if let Some(tfhd) = frag.moof_mut().and_then(|m| m.traf_mut()).and_then(|t| t.tfhd_mut()) {
        tfhd.track_id = 1;
        if tfhd.has_sample_description_index() {
            tfhd.sample_description_index = 1;
        }
    }
}

/// `patchFragTfdt`: sets `tfdt` to the accumulated time (adding the box before the run when there is none), makes
/// the track ID and sample description index 1, moves the first run's data offset by what the `moof` grew by, and
/// returns the decode time of the next fragment. Mirrors the ALAC patch.
pub fn patch_frag_tfdt(frag: &mut Fragment, accumulated_tfdt: u64, _timescale: u64) -> u64 {
    let Some(old_size) = frag.moof().filter(|m| m.traf().is_some()).map(|m| m.size()) else {
        return accumulated_tfdt;
    };
    {
        let traf = frag.moof_mut().and_then(|m| m.traf_mut()).expect("checked above");
        if let Some(t) = traf.tfdt_mut() {
            t.set_base_media_decode_time(accumulated_tfdt);
            t.version = 1;
        } else {
            let mut tfdt = Tfdt::create(accumulated_tfdt);
            tfdt.version = 1;
            let mut children = Vec::with_capacity(traf.children.len() + 1);
            for child in std::mem::take(&mut traf.children) {
                if matches!(child, Mp4Box::Trun(_)) {
                    children.push(Mp4Box::Tfdt(tfdt.clone()));
                }
                children.push(child);
            }
            traf.children = children;
        }
    }
    normalise_ids(frag);
    let new_size = frag.moof().expect("checked above").size();
    let diff = new_size as i32 - old_size as i32;
    if diff != 0
        && let Some(trun) = frag
            .moof_mut()
            .and_then(|m| m.traf_mut())
            .and_then(|t| t.truns_mut().next())
        && trun.has_data_offset()
    {
        trun.data_offset += diff;
    }
    accumulated_tfdt + frag_duration_ticks(frag)
}

/// `normalizeAudioFrag`: the fields that must be constant for MSE (track ID, sample description index, `tfdt`
/// version 1) without moving the decode time: a seek stream that starts at segment N keeps its absolute times, so the
/// renderer's `currentTime` lands inside the buffered range.
pub fn normalise_audio_frag(frag: &mut Fragment) {
    if frag.moof().and_then(|m| m.traf()).is_none() {
        return;
    }
    normalise_ids(frag);
    if let Some(t) = frag.moof_mut().and_then(|m| m.traf_mut()).and_then(|t| t.tfdt_mut()) {
        let now = t.base_media_decode_time();
        t.set_base_media_decode_time(now);
        t.version = 1;
    }
}

/// `readInitSegment`: reads boxes until the `moov`; only `ftyp` and `moov` enter the init segment (a `pssh` is
/// consumed and dropped, or mpv refuses to render the video). At most 64 boxes. Returns the offset after all of them.
pub fn read_init_segment(r: &mut impl Read) -> Result<(InitSegment, u64)> {
    let mut init = InitSegment::new();
    let mut offset = 0u64;
    let mut has_moov = false;
    let mut i = 0;
    while i < 64 && !has_moov {
        let b = bad_apple_mp4::decode_box(offset, r).map_err(|e| wrap(format!("init box {i}"), mp4_err(e)))?;
        offset += b.size();
        match &b {
            Mp4Box::Ftyp(_) => init.add_child(b),
            Mp4Box::Moov(_) => {
                has_moov = true;
                init.add_child(b);
            }
            _ => {}
        }
        i += 1;
    }
    if !has_moov {
        return Err(anyhow!("no moov box found in init segment"));
    }
    Ok((init, offset))
}

/// `readNextFragment`: one `moof` (with `emsg`/`prft`) and its `mdat`, `Ok(None)` for a clean end between fragments.
/// `styp`, `sidx` and `ssix` between fragments are skipped, as is an `mdat` with no `moof`. A stream cut inside a
/// box, or after a `moof` with no `mdat`, is an error: callers take the clean end as "complete".
pub fn read_next_fragment(r: &mut impl Read, offset: &mut u64) -> Result<Option<Fragment>> {
    let mut frag = Fragment::new();
    let mut has_moof = false;
    loop {
        let b = match bad_apple_mp4::decode_box(*offset, r) {
            Ok(b) => b,
            Err(Mp4Error::Eof) if !has_moof => return Ok(None),
            Err(Mp4Error::Eof | Mp4Error::UnexpectedEof) => {
                return Err(wrap("truncated fragment", UnexpectedEof.into()));
            }
            Err(e) => return Err(mp4_err(e)),
        };
        *offset += b.size();
        match &b {
            Mp4Box::Moof(_) => {
                frag.add_child(b);
                has_moof = true;
            }
            Mp4Box::Mdat(_) => {
                if !has_moof {
                    continue;
                }
                frag.add_child(b);
                return Ok(Some(frag));
            }
            other if matches!(&other.typ().0, b"emsg" | b"prft") => {
                frag.add_child(b);
                has_moof = true;
            }
            other if matches!(&other.typ().0, b"styp" | b"sidx" | b"ssix") => {}
            _ => {
                if has_moof {
                    frag.add_child(b);
                }
            }
        }
    }
}

fn log_init(init: &InitSegment, key_len: usize) {
    let mut infos = Vec::new();
    if let Some(moov) = init.moov() {
        for trak in moov.traks() {
            let hdlr = handler_type(trak).map_or("?".to_string(), |h| String::from_utf8_lossy(&h).into_owned());
            let entries: Vec<String> = trak
                .mdia()
                .and_then(|m| m.minf())
                .and_then(|m| m.stbl())
                .and_then(|m| m.stsd())
                .map(|s| s.children.iter().map(|c| c.typ().to_string()).collect())
                .unwrap_or_default();
            infos.push(format!("{hdlr}[{}]", entries.join(",")));
        }
    }
    let info = if init.moov().is_none() {
        "no-tracks".to_string()
    } else {
        infos.join(" ")
    };
    eprintln!("[INTERCEPT] INIT stsd-entries: {info}  key-len={key_len}");
}

fn log_decrypt_init(info: &bad_apple_mp4::DecryptInfo) {
    let mut infos: Vec<String> = info
        .track_infos
        .iter()
        .map(|ti| match &ti.sinf {
            None => format!("track{}:sinf=nil(CLEAR-INIT→no-decrypt)", ti.track_id),
            Some(s) => format!(
                "track{}:scheme={}",
                ti.track_id,
                s.schm().map_or("?".to_string(), |m| m.scheme_type.to_string())
            ),
        })
        .collect();
    if infos.is_empty() {
        infos.push("NO-TRACKS-IN-DECRYPT-INFO".into());
    }
    eprintln!("[INTERCEPT] DecryptInit result: {}", infos.join(" "));
}

fn log_frag(n: usize, frag: &Fragment, t0: &mut Option<i64>) {
    let traf = frag.moof().and_then(|m| m.traf());
    let has_senc = traf.is_some_and(|t| t.senc().is_some());
    let samples = traf.and_then(|t| t.truns().next()).map_or(0, |t| t.sample_count());
    let mdat = frag.mdat().map_or(0, |m| m.size());
    let orig = traf
        .and_then(|t| t.tfdt())
        .map_or(0, |t| t.base_media_decode_time() as i64);
    let base = *t0.get_or_insert(orig);
    eprintln!(
        "[INTERCEPT] FRAG#{n} hasSenc={has_senc} samples={samples} mdat={mdat}B origTfdt={orig} shifted={}",
        orig - base
    );
}

fn log_decrypt_result(n: usize, err: Option<&anyhow::Error>, frag: &Fragment) {
    if err.is_some_and(is_no_senc_box) {
        eprintln!("[INTERCEPT] FRAG#{n} → CLEAR (no senc, passthrough)");
        return;
    }
    if frag.moof().and_then(|m| m.traf()).is_some_and(|t| t.senc().is_some()) {
        eprintln!("[INTERCEPT] FRAG#{n} → DECRYPT SKIPPED (sinf=nil), senc STILL PRESENT — browser cannot decode!");
    } else {
        eprintln!("[INTERCEPT] FRAG#{n} → decrypted OK, senc removed");
    }
}

fn write_init(init: &InitSegment, w: &mut dyn Write) -> Result<()> {
    let mut buf = Vec::new();
    init.encode(&mut buf).map_err(|e| anyhow!("write init: {e}"))?;
    w.write_all(&buf).map_err(|e| wrap("write init", e.into()))
}

fn write_frag(frag: &mut Fragment, w: &mut dyn Write) -> Result<()> {
    let mut buf = Vec::new();
    frag.encode(&mut buf).map_err(|e| anyhow!("write fragment: {e}"))?;
    w.write_all(&buf).map_err(|e| wrap("write fragment", e.into()))
}

/// `DecryptMP4Streaming`: decrypts an fMP4 stream fragment by fragment and writes each as soon as it is done. It copes
/// with a variable number of init boxes, `styp`/`sidx` between segments, `cbcs` and `cenc`, and a fragment with no
/// `senc` (not encrypted), which passes through. Video fragments are left untouched (their `elst`-aligned decode
/// times must not change or Chrome reports `CHUNK_DEMUXER_ERROR_APPEND_FAILED`); audio gets [`normalise_audio_frag`].
pub fn decrypt_mp4_streaming(ctx: &Context, r: impl Read, key: &[u8], w: &mut dyn Write) -> Result<()> {
    decrypt_mp4_streaming_opt(ctx, r, key, w, true)
}

/// [`decrypt_mp4_streaming`] with the init segment optional: a live stream appends the fragments of many segments to one
/// output, so only the first segment's init is written (Go's `decryptMP4Streaming`).
pub fn decrypt_mp4_streaming_opt(
    ctx: &Context,
    r: impl Read,
    key: &[u8],
    w: &mut dyn Write,
    write_init: bool,
) -> Result<()> {
    let (mut br, slot) = tracked(r);
    let (mut init, mut offset) = read_init_segment(&mut br).map_err(|e| wrap("init segment", cause(&slot, e)))?;
    if debug() {
        log_init(&init, key.len());
    }
    let (info, err) = bad_apple_mp4::decrypt_init(&mut init);
    if let Some(e) = err {
        return Err(anyhow!("decrypt init: {e}"));
    }
    if debug() {
        log_decrypt_init(&info);
    }
    if write_init {
        self::write_init(&init, w)?;
    }

    let is_video = init
        .moov()
        .is_some_and(|m| m.traks().any(|t| handler_type(t) == Some(*b"vide")));
    let mut t0 = None;
    let mut n = 0usize;
    loop {
        ctx.check().map_err(anyhow::Error::from)?;
        let frag = read_next_fragment(&mut br, &mut offset).map_err(|e| wrap("read fragment", cause(&slot, e)))?;
        let Some(mut frag) = frag else {
            eprintln!("[INTERCEPT] stream done after {n} fragments");
            return Ok(());
        };
        n += 1;
        if debug() {
            log_frag(n, &frag, &mut t0);
        }
        if !is_video {
            normalise_audio_frag(&mut frag);
        }
        let dec = bad_apple_mp4::decrypt_fragment(&mut frag, &info, key).map_err(|e| anyhow!("{e}"));
        if let Err(e) = &dec
            && !is_no_senc_box(e)
        {
            eprintln!("[INTERCEPT] FRAG#{n} DECRYPT ERROR: {e}");
            return Err(anyhow!("decrypt fragment: {e}"));
        }
        if debug() {
            log_decrypt_result(n, dec.as_ref().err(), &frag);
        }
        write_frag(&mut frag, w)?;
    }
}

/// `PassthroughStreaming`: copies an fMP4 stream whose content Apple serves without content-level encryption, with
/// the `pssh` stripped from the init segment (Chromium's MSE would otherwise start a CDM for clear content and block).
/// Apple's decode times repeat, so they are made monotonic from the start, or from the seek's actual start; on a
/// seek, leading fragments that end before the target are dropped.
pub fn passthrough_streaming(ctx: &Context, r: impl Read, w: &mut dyn Write) -> Result<()> {
    let (mut br, slot) = tracked(r);
    let (init, mut offset) = read_init_segment(&mut br).map_err(|e| wrap("init segment", cause(&slot, e)))?;
    write_init(&init, w)?;

    let timescale = audio_timescale(&init);
    let mut accumulated = 0u64;
    if let Some(start) = actual_start_from_context(ctx)
        && start > 0.0
    {
        accumulated = (start * timescale as f64) as u64;
    }
    let seek = seek_target_from_context(ctx);
    let seek_ticks = (seek.unwrap_or(0.0) * timescale as f64) as u64;
    let mut seeking = seek.is_some();

    loop {
        ctx.check().map_err(anyhow::Error::from)?;
        let frag = read_next_fragment(&mut br, &mut offset).map_err(|e| wrap("read fragment", cause(&slot, e)))?;
        let Some(mut frag) = frag else { return Ok(()) };
        if seeking {
            let dur = frag_duration_ticks(&frag);
            if dur > 0 && accumulated + dur <= seek_ticks {
                accumulated += dur;
                continue;
            }
            seeking = false;
        }
        accumulated = patch_frag_tfdt(&mut frag, accumulated, timescale);
        write_frag(&mut frag, w)?;
    }
}
