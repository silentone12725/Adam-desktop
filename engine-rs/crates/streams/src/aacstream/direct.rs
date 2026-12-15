//! `direct.go`: fragment-level seek (the "direct" path).
//!
//! An HLS video segment is a flat run of `moof` and `mdat` fragments, each starting on a sync sample and carrying its own
//! `senc`, so a fragment decrypts on its own. A seek needs only the fragment that holds the target and everything after
//! it, not the bytes of the segment before. [`plan_direct_seek`] maps the segment with small range reads (there is no
//! `sidx`); [`DirectPlan::stream`] then writes `[init][fragments from the target][following segments]` as one raw, still
//! encrypted fMP4 stream, which the normal decrypt stage turns into clear output.

use std::io::{Cursor, Read, Write};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_core::wrap;
use bad_apple_mp4::Box as Mp4Box;

use super::cache::get_cached_mv_segment;
use super::download::{download_mv_segments_streaming, fetch_mv_segment, mv_client};
use super::license::{mv_retry, segment_status_err, stable_cache_key};
use super::priority::gate;
use super::stream::read_init_segment;

/// `ErrDirectUnsupported`: the segment layout cannot be seeked at fragment level (a byte-range playlist entry, an
/// unexpected box, no `Range` support). Callers fall back to the whole-segment path. The text after the sentinel, when
/// there is any, says why.
#[derive(Debug)]
pub struct DirectUnsupported(Option<String>);

impl std::fmt::Display for DirectUnsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("fragment-level seek unsupported for this segment")?;
        if let Some(d) = &self.0 {
            write!(f, ": {d}")?;
        }
        Ok(())
    }
}

impl std::error::Error for DirectUnsupported {}

/// `ErrDirectUnsupported` by itself, with nothing after it.
pub fn direct_unsupported() -> anyhow::Error {
    DirectUnsupported(None).into()
}

fn unsupported(detail: impl Into<String>) -> anyhow::Error {
    DirectUnsupported(Some(detail.into())).into()
}

/// A range read past the end of the resource (`io.EOF` in Go).
#[derive(Debug)]
struct RangeEof;

impl std::fmt::Display for RangeEof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EOF")
    }
}

impl std::error::Error for RangeEof {}

/// Moof headers are a few KiB; an `mdat` is only peeked at (8 bytes).
pub const DIRECT_PROBE_WINDOW: i64 = 16 << 10;
/// Seconds a fragment may start after the target and still be chosen.
const DIRECT_TARGET_SLACK: f64 = 0.05;
/// Sanity bound on the fragments mapped in one segment.
const DIRECT_MAX_FRAGS: usize = 512;
/// A moof is a few KiB; anything near this is a corrupt size.
const DIRECT_MAX_MOOF: i64 = 1 << 20;

/// `DirectPlan`: the result of mapping the segment that holds a seek target.
#[derive(Debug, Default)]
pub struct DirectPlan {
    pub(super) init_bytes: Vec<u8>,
    pub(super) seg_url: String,
    /// Set when the whole segment was already in the MV cache.
    pub(super) seg_cached: Option<Vec<u8>>,
    pub(super) seg_size: i64,
    /// Byte offset of the first fragment to emit.
    pub(super) frag_off: i64,
    /// Whole segments that follow, streamed by [`download_mv_segments_streaming`].
    pub(super) rest: Vec<String>,
    /// The first emitted fragment's `tfdt` in seconds on the raw timeline, and the same for the segment's first fragment.
    /// Their difference from the playlist time is the constant HLS timeline offset.
    pub raw_frag_start: f64,
    pub raw_seg_start: f64,
    /// Range requests spent on mapping, for logging.
    pub probes: i64,
}

type RangeFn<'a> = dyn FnMut(&Context, i64, i64) -> Result<(Vec<u8>, i64)> + 'a;

/// `PlanDirectSeek`: maps `seg_url` and picks the fragment holding the target, given as seconds into the segment (the
/// target minus the segment's playlist start). The raw `tfdt` timeline sits at a constant offset from the playlist's, so
/// the target is resolved against the segment's own first fragment. `init_url` and `rest` come from the HLS playlist.
pub fn plan_direct_seek(
    ctx: &Context,
    init_url: &str,
    seg_url: &str,
    rest: Vec<String>,
    offset_in_seg: f64,
) -> Result<DirectPlan> {
    if seg_url.contains("#bytes=") || init_url.contains("#bytes=") {
        return Err(DirectUnsupported(None).into());
    }
    let init_bytes = fetch_mv_segment(ctx, init_url).map_err(|e| wrap("init", e))?;
    let (init_seg, _) = read_init_segment(&mut Cursor::new(&init_bytes)).map_err(|e| wrap("init parse", e))?;
    let ts = video_timescale(&init_seg);
    if ts == 0 {
        return Err(unsupported("no video timescale"));
    }
    let mut p = DirectPlan {
        init_bytes,
        seg_url: seg_url.to_owned(),
        rest,
        ..DirectPlan::default()
    };
    let mut probes = 0i64;
    if let Some(cached) = get_cached_mv_segment(&stable_cache_key(seg_url)) {
        p.seg_cached = Some(cached.clone());
        let mut rng = mem_range(cached);
        map_fragments(&mut p, ctx, &mut rng, ts, offset_in_seg)?;
    } else {
        let url = seg_url.to_owned();
        let mut rng = |ctx: &Context, off: i64, end: i64| {
            probes += 1;
            fetch_range(ctx, &url, off, end)
        };
        let r = map_fragments(&mut p, ctx, &mut rng, ts, offset_in_seg);
        p.probes = probes;
        r?;
    }
    Ok(p)
}

fn mem_range(b: Vec<u8>) -> impl FnMut(&Context, i64, i64) -> Result<(Vec<u8>, i64)> {
    move |_, off, mut end| {
        let total = b.len() as i64;
        if off >= total {
            return Err(RangeEof.into());
        }
        if end >= total {
            end = total - 1;
        }
        Ok((b[off as usize..=end as usize].to_vec(), total))
    }
}

/// `videoTimescale`: the timescale of the first track that has a media header.
fn video_timescale(init: &bad_apple_mp4::InitSegment) -> u64 {
    init.moov()
        .and_then(|m| m.traks().find_map(|t| t.mdia().and_then(|m| m.mdhd())))
        .map_or(0, |m| u64::from(m.timescale))
}

/// `mapFragments`: walks the segment's `moof`/`mdat` chain reading only box headers until it passes the target.
/// Everything after the chosen fragment is streamed as one range, so later fragments need no mapping.
fn map_fragments(p: &mut DirectPlan, ctx: &Context, rng: &mut RangeFn<'_>, ts: u64, offset_in_seg: f64) -> Result<()> {
    let offset_in_seg = offset_in_seg.max(0.0);
    let (mut off, mut total) = (0i64, 0i64);
    let mut chosen = -1i64;
    for i in 0..DIRECT_MAX_FRAGS {
        let end = off + DIRECT_PROBE_WINDOW - 1;
        let (mut hdr, tot) = match rng(ctx, off, end) {
            Ok(r) => r,
            Err(e) => {
                if bad_apple_core::is::<RangeEof>(&e) && chosen >= 0 {
                    break;
                }
                return Err(wrap(format!("probe fragment {i}"), e));
            }
        };
        total = tot;
        if hdr.len() < 16 {
            return Err(unsupported(format!("short header at {off}")));
        }
        let moof_size = i64::from(u32::from_be_bytes(hdr[..4].try_into().expect("4 bytes")));
        if moof_size > DIRECT_MAX_MOOF {
            // A size off the wire sizes the read below.
            return Err(unsupported(format!("implausible moof size {moof_size} at {off}")));
        }
        if &hdr[4..8] != b"moof" || moof_size < 16 {
            return Err(unsupported(format!(
                "expected moof at {off}, got {:?}",
                String::from_utf8_lossy(&hdr[4..8])
            )));
        }
        if moof_size + 16 > hdr.len() as i64 {
            // The moof is larger than the window: fetch it whole.
            match rng(ctx, off, off + moof_size + 15) {
                Ok((h, _)) if h.len() as i64 >= moof_size + 8 => hdr = h,
                _ => return Err(unsupported(format!("moof at {off} unreadable"))),
            }
        }
        let tfdt = moof_tfdt(&hdr[..moof_size as usize]).map_err(|e| unsupported(e.to_string()))?;
        let mut mh = hdr[moof_size as usize..].to_vec();
        if mh.len() < 8 {
            match rng(ctx, off + moof_size, off + moof_size + 15) {
                Ok((h, _)) if h.len() >= 8 => mh = h,
                _ => return Err(unsupported(format!("mdat header at {} unreadable", off + moof_size))),
            }
        }
        if &mh[4..8] != b"mdat" {
            return Err(unsupported(format!("expected mdat after moof at {off}")));
        }
        let mut mdat_size = i64::from(u32::from_be_bytes(mh[..4].try_into().expect("4 bytes")));
        if mdat_size == 1 {
            // A 64-bit largesize.
            if mh.len() < 16 {
                return Err(unsupported("truncated largesize mdat"));
            }
            mdat_size = u64::from_be_bytes(mh[8..16].try_into().expect("8 bytes")) as i64;
        }
        if mdat_size < 8 {
            return Err(unsupported(format!("bad mdat size {mdat_size}")));
        }

        let start = tfdt as f64 / ts as f64;
        if i == 0 {
            p.raw_seg_start = start;
        }
        if start <= p.raw_seg_start + offset_in_seg + DIRECT_TARGET_SLACK || chosen < 0 {
            chosen = off;
            p.raw_frag_start = start;
        } else {
            break;
        }
        if moof_size < 0 || mdat_size < 0 || mdat_size > total - off || moof_size > total - off - mdat_size {
            return Err(unsupported("fragment sizes run past the file"));
        }
        off += moof_size + mdat_size;
        if off >= total {
            break;
        }
    }
    if chosen < 0 {
        return Err(unsupported("no fragment found"));
    }
    p.frag_off = chosen;
    p.seg_size = total;
    Ok(())
}

/// `moofTfdt`: the decode time of the first track fragment of a `moof`.
fn moof_tfdt(moof_bytes: &[u8]) -> Result<u64> {
    let b = bad_apple_mp4::decode_box(0, &mut Cursor::new(moof_bytes)).map_err(|e| anyhow!("decode moof: {e}"))?;
    match b {
        Mp4Box::Moof(m) => m
            .traf()
            .and_then(|t| t.tfdt())
            .map(|t| t.base_media_decode_time())
            .ok_or_else(|| anyhow!("moof without traf/tfdt")),
        _ => Err(anyhow!("moof without traf/tfdt")),
    }
}

impl DirectPlan {
    /// `Stream`: writes the raw (encrypted) stream: the init segment, the target fragment onward within the mapped
    /// segment, then the following whole segments.
    pub fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        w.write_all(&self.init_bytes)?;
        if let Some(cached) = &self.seg_cached {
            w.write_all(&cached[self.frag_off as usize..])?;
        } else {
            stream_range(ctx, &self.seg_url, self.frag_off, self.seg_size - 1, w)
                .map_err(|e| wrap("segment tail", e))?;
        }
        if self.rest.is_empty() {
            return Ok(());
        }
        eprintln!(
            "[direct] target segment tail done ({} probes, from byte {} of {}); continuing with {} segments",
            self.probes,
            self.frag_off,
            self.seg_size,
            self.rest.len()
        );
        download_mv_segments_streaming(ctx, &self.rest, w, 5)
    }
}

/// `fetchRange`: bytes `[off, end]` of `url` and the resource's total size. The reply must be 206; a 200 means `Range`
/// was ignored and is reported as unsupported; a 416 is a read past the end.
fn fetch_range(ctx: &Context, url: &str, off: i64, end: i64) -> Result<(Vec<u8>, i64)> {
    let hdr = format!("bytes={off}-{end}");
    let (resp, headers) = mv_client()
        .get_with_headers(ctx, url, &[("Range", &hdr)])
        .map_err(|e| wrap("fetch", e))?;
    match resp.status {
        206 => {}
        416 => return Err(RangeEof.into()),
        200 => return Err(unsupported("server ignored Range")),
        s => return Err(anyhow!("HTTP {s}")),
    }
    let cr = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-range"))
        .map_or("", |(_, v)| v.as_str());
    let total = total_from_content_range(cr).map_err(|e| unsupported(e.to_string()))?;
    let mut data = Vec::new();
    resp.body
        .take((end - off + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|e| anyhow!("read: {e}"))?;
    Ok((data, total))
}

/// `totalFromContentRange`: the total after the `/` of a `Content-Range` value.
pub fn total_from_content_range(cr: &str) -> Result<i64> {
    let Some(i) = cr.rfind('/') else {
        return Err(anyhow!("bad Content-Range {cr:?}"));
    };
    match cr[i + 1..].parse::<i64>() {
        Ok(n) if n > 0 => Ok(n),
        _ => Err(anyhow!("bad Content-Range total {cr:?}")),
    }
}

/// `streamRange`: pipes bytes `[off, end]` of `url` to `w` as they arrive. It never retries once bytes have been
/// written (a retry would duplicate them) and is paused by a background hold like any other background download.
fn stream_range(ctx: &Context, url: &str, off: i64, end: i64, w: &mut dyn Write) -> Result<()> {
    let hdr = format!("bytes={off}-{end}");
    const MAX_RETRIES: u32 = 3;
    for attempt in 0..MAX_RETRIES {
        ctx.check().map_err(anyhow::Error::from)?;
        let resp = match mv_client().get(ctx, url, &[("Range", &hdr)]) {
            Ok(r) => r,
            Err(e) => {
                if !mv_retry(ctx, attempt, MAX_RETRIES) {
                    return Err(wrap("fetch", e));
                }
                continue;
            }
        };
        if let Err(e) = segment_status_err(resp.status, &hdr) {
            drop(resp);
            if !mv_retry(ctx, attempt, MAX_RETRIES) {
                return Err(e);
            }
            continue;
        }
        let mut body = gate(ctx, resp.body);
        let copied = std::io::copy(&mut *body, w);
        drop(body);
        let n = copied.map_err(|e| wrap("stream body", e.into()))?;
        let want = (end - off + 1) as u64;
        if n != want {
            return Err(anyhow!("short range body: {n} of {want} bytes"));
        }
        return Ok(());
    }
    Err(anyhow!("all retries exhausted"))
}
