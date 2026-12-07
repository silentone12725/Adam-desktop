//! `mvindex.go`: the fragment index of a remuxed music-video fMP4 while it is being written.
//!
//! The plaintext box stream is parsed inline, across arbitrary write chunks, recording per fragment its start time and the
//! byte offset of its `moof`, so a seek can serve the init segment plus the fragment that covers a time without running
//! FFmpeg again. Constraints (from Go): pure byte arithmetic over what is in hand (no thread, it cannot stall the
//! write path); best effort (on any anomaly it disables itself and seeks fall back to the re-transcode path); bounded
//! memory (only small `moov`/`moof` boxes are buffered, an `mdat` is skipped by offset arithmetic).
//!
//! Offsets are plaintext byte positions. The JSON of [`MvFragEntry`] (`t`, `off`, and `end` when it is not 0) is the
//! server's to write; this crate holds the values.

use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, RwLock};

use bad_apple_mp4::Box as Mp4Box;

/// A box larger than this is not a real top-level box.
const MAX_BOX_SIZE: i64 = 512 << 20;
/// A `moov`/`moof` body larger than this is not a header box: give up.
const MAX_COLLECT_SIZE: usize = 8 << 20;
/// Sanity cap on the fragment count.
const MAX_FRAGS: usize = 1 << 16;

/// `MVFragEntry`: one indexed fragment. `end` is the offset one past it (the next `moof`'s `off`), 0 while it is the
/// still-open latest. `mdat_end` is where the first `mdat` after the `moof` ends, known as soon as its header is parsed
/// (for a single-track remux it equals `end`), so a live reader has an exact limit while `end` is unknown; not persisted.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MvFragEntry {
    pub t: f64,
    pub off: i64,
    pub end: i64,
    pub mdat_end: i64,
}

/// `MVDecIndex`: the sidecar written next to a finished decrypted-cache file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MvDecIndex {
    pub timescale: u64,
    pub init_size: i64,
    pub frags: Vec<MvFragEntry>,
}

/// `VsegFragTiming`: one fragment's start time and index.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VsegFragTiming {
    pub t: f64,
    pub n: usize,
}

/// What readers on other threads see.
#[derive(Default)]
pub(super) struct Shared {
    pub(super) timescale: u64,
    pub(super) n_tracks: usize,
    pub(super) video_track_id: u32,
    pub(super) init_size: i64,
    pub(super) init_set: bool,
    pub(super) frags: Vec<MvFragEntry>,
}

struct Parser {
    disabled: bool,
    pos: i64,
    box_start: i64,
    hdr: Vec<u8>,
    hdr_need: usize,
    box_type: String,
    remaining: i64,
    collect: bool,
    body: Vec<u8>,
    /// Apple's raw `tfdt` is absolute media time (the first fragment is near 10 s, not 0); the index is 0-based so
    /// lookups use the clock of the audio element.
    base_time: f64,
    base_time_set: bool,
    dbg_n: u32,
}

/// `mvDecIndexer`: parses top-level MP4 boxes across arbitrary write chunks.
pub struct MvDecIndexer {
    parser: Mutex<Parser>,
    pub(super) shared: RwLock<Shared>,
    parsed_pos: AtomicI64,
}

impl Default for MvDecIndexer {
    fn default() -> Self {
        Self::new()
    }
}

impl MvDecIndexer {
    pub fn new() -> MvDecIndexer {
        MvDecIndexer {
            parser: Mutex::new(Parser {
                disabled: false,
                pos: 0,
                box_start: 0,
                hdr: Vec::new(),
                hdr_need: 8,
                box_type: String::new(),
                remaining: 0,
                collect: false,
                body: Vec::new(),
                base_time: 0.0,
                base_time_set: false,
                dbg_n: 0,
            }),
            shared: RwLock::new(Shared::default()),
            parsed_pos: AtomicI64::new(0),
        }
    }

    pub fn disabled(&self) -> bool {
        self.parser.lock().unwrap_or_else(|e| e.into_inner()).disabled
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Shared> {
        self.shared.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Shared> {
        self.shared.write().unwrap_or_else(|e| e.into_inner())
    }

    /// `feed`: advances the parser over `p`, the plaintext just written to the cache. It never fails and never blocks; on
    /// trouble it disables itself. A malformed stream must never take down the write path, so a panic disables it too.
    pub fn feed(&self, p: &[u8]) {
        let mut ps = self.parser.lock().unwrap_or_else(|e| e.into_inner());
        if ps.disabled {
            return;
        }
        if catch_unwind(AssertUnwindSafe(|| self.feed_inner(&mut ps, p))).is_err() {
            ps.disabled = true;
        }
        self.parsed_pos.store(ps.pos, Ordering::SeqCst);
    }

    fn feed_inner(&self, ps: &mut Parser, mut p: &[u8]) {
        while !p.is_empty() {
            if ps.remaining == 0 && ps.hdr_need > 0 {
                // Reading a box header.
                if ps.hdr.is_empty() {
                    ps.box_start = ps.pos;
                }
                let take = (ps.hdr_need - ps.hdr.len()).min(p.len());
                ps.hdr.extend_from_slice(&p[..take]);
                ps.pos += take as i64;
                p = &p[take..];
                if ps.hdr.len() < ps.hdr_need {
                    return; // more header bytes needed
                }
                if ps.hdr_need == 8 {
                    let size32 = u32::from_be_bytes(ps.hdr[0..4].try_into().expect("4 bytes"));
                    if size32 == 1 {
                        ps.hdr_need = 16; // a 64-bit size follows
                        continue;
                    }
                    let typ = String::from_utf8_lossy(&ps.hdr[4..8]).into_owned();
                    if !self.start_box(ps, i64::from(size32), typ) {
                        return;
                    }
                } else {
                    let size64 = u64::from_be_bytes(ps.hdr[8..16].try_into().expect("8 bytes")) as i64;
                    let typ = String::from_utf8_lossy(&ps.hdr[4..8]).into_owned();
                    if !self.start_box(ps, size64, typ) {
                        return;
                    }
                }
                if ps.remaining == 0 {
                    // A header-only box (an empty `free`): complete it now, or the header stays buffered and the loop
                    // reads it for ever.
                    self.end_box(ps);
                }
                continue;
            }

            // Consuming a box body.
            let take = (ps.remaining.min(p.len() as i64)) as usize;
            if ps.collect {
                ps.body.extend_from_slice(&p[..take]);
                if ps.body.len() > MAX_COLLECT_SIZE {
                    eprintln!(
                        "[mv-idx] disabled: {} box body exceeded {MAX_COLLECT_SIZE}B (misread size?)",
                        ps.box_type
                    );
                    ps.disabled = true;
                    return;
                }
            }
            ps.remaining -= take as i64;
            ps.pos += take as i64;
            p = &p[take..];
            if ps.remaining == 0 {
                self.end_box(ps);
            }
        }
    }

    fn end_box(&self, ps: &mut Parser) {
        self.finish_box(ps);
        ps.hdr.clear();
        ps.hdr_need = 8;
        ps.body = Vec::new();
        ps.collect = false;
    }

    /// Called once a box header is read. False when the indexer disabled itself.
    fn start_box(&self, ps: &mut Parser, size: i64, typ: String) -> bool {
        // size 0 means "to the end of the file" (a trailing mdat): nothing more to index.
        if size == 0 {
            eprintln!("[mv-idx] disabled: box {typ:?} size=0 (to-EOF) at off={}", ps.box_start);
            ps.disabled = true;
            return false;
        }
        let hdr_len = ps.hdr.len() as i64;
        if size < hdr_len || size > MAX_BOX_SIZE {
            eprintln!("[mv-idx] disabled: box {typ:?} bad size={size} at off={}", ps.box_start);
            ps.disabled = true;
            return false;
        }
        ps.remaining = size - hdr_len;
        if typ == "mdat" {
            let mut sh = self.write();
            if let Some(last) = sh.frags.last_mut()
                && last.end == 0
                && last.mdat_end == 0
            {
                last.mdat_end = ps.box_start + size;
            }
        }
        ps.collect = typ == "moov" || typ == "moof";
        if ps.collect {
            ps.body.clear();
            ps.body.extend_from_slice(&ps.hdr); // seeded with the header
        }
        // The first moof marks the end of the init segment.
        if typ == "moof" {
            let mut sh = self.write();
            if !sh.init_set {
                sh.init_size = ps.box_start;
                sh.init_set = true;
            }
        }
        ps.box_type = typ;
        true
    }

    /// Called once a collected box is fully buffered.
    fn finish_box(&self, ps: &mut Parser) {
        if !ps.collect || ps.body.is_empty() {
            return;
        }
        let b = match bad_apple_mp4::decode_box(0, &mut Cursor::new(&ps.body)) {
            Ok(b) => b,
            Err(e) => {
                if ps.dbg_n < 8 {
                    ps.dbg_n += 1;
                    eprintln!("[mv-idx] DecodeBox({}, {}B) failed: {e}", ps.box_type, ps.body.len());
                }
                return; // skip this box, keep indexing the others
            }
        };
        match b {
            Mp4Box::Moov(moov) => {
                // Times come from the VIDEO track: the raw input is multi-track (audio, video, subtitles), so the first
                // trak is often audio with another timescale.
                let hdlr = |t: &bad_apple_mp4::Trak| {
                    t.mdia().and_then(|m| {
                        m.children.iter().find_map(|c| match c {
                            Mp4Box::Hdlr(h) => Some(h.handler_type.0),
                            _ => None,
                        })
                    })
                };
                let mut v_track_id = 0u32;
                let mut v_timescale = 0u64;
                for trak in moov.traks() {
                    if hdlr(trak) == Some(*b"vide")
                        && let Some(m) = trak.mdia().and_then(|m| m.mdhd())
                        && m.timescale > 0
                    {
                        // A trak with no tkhd would be a nil dereference in Go, caught by its recover.
                        let Some(tk) = trak.tkhd() else {
                            ps.disabled = true;
                            return;
                        };
                        v_track_id = tk.track_id;
                        v_timescale = u64::from(m.timescale);
                        break;
                    }
                }
                if v_timescale == 0 {
                    // Single track, or no handler: the first track that has a timescale.
                    for trak in moov.traks() {
                        if let Some(m) = trak.mdia().and_then(|m| m.mdhd())
                            && m.timescale > 0
                        {
                            v_timescale = u64::from(m.timescale);
                            if let Some(tk) = trak.tkhd() {
                                v_track_id = tk.track_id;
                            }
                            break;
                        }
                    }
                }
                if v_timescale > 0 {
                    let mut sh = self.write();
                    sh.timescale = v_timescale;
                    sh.n_tracks = moov.traks().count();
                    sh.video_track_id = v_track_id;
                }
            }
            Mp4Box::Moof(moof) => {
                let (timescale, n_tracks, video_id) = {
                    let sh = self.read();
                    (sh.timescale, sh.n_tracks, sh.video_track_id)
                };
                if timescale == 0 {
                    if ps.dbg_n < 8 {
                        ps.dbg_n += 1;
                        eprintln!("[mv-idx] moof skipped: timescale==0 (moov not indexed)");
                    }
                    return;
                }
                // The video traf of a multi-track moof, by track ID.
                let mut vtraf = moof
                    .trafs()
                    .find(|t| video_id != 0 && t.tfhd().is_some_and(|h| h.track_id == video_id));
                // Only single-track input may fall back to the first traf (its track ID need not match the moov's). With
                // several tracks a moof without the video traf is audio or subtitles, and indexing it under the video
                // timescale would add a bogus fragment.
                if vtraf.is_none() && (n_tracks <= 1 || video_id == 0) {
                    vtraf = moof.traf();
                }
                let Some(tfdt) = vtraf.and_then(|t| t.tfdt()) else {
                    if ps.dbg_n < 8 {
                        ps.dbg_n += 1;
                        eprintln!(
                            "[mv-idx] moof skipped: nTrafs={} vtraf={} tfdt=false",
                            moof.trafs().count(),
                            vtraf.is_some()
                        );
                    }
                    return;
                };
                if self.read().frags.len() >= MAX_FRAGS {
                    ps.disabled = true;
                    return;
                }
                let mut t = tfdt.base_media_decode_time() as f64 / timescale as f64;
                if !ps.base_time_set {
                    ps.base_time = t;
                    ps.base_time_set = true;
                }
                t -= ps.base_time;
                let mut sh = self.write();
                // This moof begins where the previous fragment ends.
                if let Some(last) = sh.frags.last_mut() {
                    last.end = ps.box_start;
                }
                sh.frags.push(MvFragEntry {
                    t,
                    off: ps.box_start,
                    end: 0,
                    mdat_end: 0,
                });
            }
            _ => {}
        }
    }

    /// `lookup`: the latest fragment whose start is at or before `t`, as a copy; none when no fragment is that early.
    pub fn lookup(&self, t: f64) -> Option<MvFragEntry> {
        let sh = self.read();
        let i = sh.frags.partition_point(|f| f.t <= t);
        if i == 0 { None } else { Some(sh.frags[i - 1]) }
    }

    /// `initSizeLive`: the init segment size (`ftyp` and `moov`) once the first `moof` has been seen.
    pub fn init_size_live(&self) -> Option<i64> {
        let sh = self.read();
        sh.init_set.then_some(sh.init_size)
    }
}

/// `MVLiveIndex`: a thread-safe, incrementally fed fragment index for the growing-file path. Feed it with
/// [`MvLiveIndex::write`] beside the growing cache file; the queries are safe to call from other threads meanwhile.
#[derive(Default)]
pub struct MvLiveIndex {
    ix: MvDecIndexer,
}

impl MvLiveIndex {
    pub fn new() -> MvLiveIndex {
        MvLiveIndex::default()
    }

    /// `Write`: feeds plaintext fMP4 bytes. Best effort: it disables itself on any anomaly and never fails.
    pub fn write(&self, p: &[u8]) -> usize {
        self.ix.feed(p);
        p.len()
    }

    /// `Lookup`: the latest fragment starting at or before `t`. A caller must still check the fragment is complete and
    /// downloaded (`end > 0 && end <= bytes written`) before serving it from the growing file.
    pub fn lookup(&self, t: f64) -> Option<MvFragEntry> {
        self.ix.lookup(t)
    }

    /// `LookupComplete`: the latest fragment that is at or before `t` and fully written (`end > 0 && end <= written`),
    /// an earlier complete one when the exact fragment is not done yet, so the first chunk of a seek is on disk already.
    pub fn lookup_complete(&self, t: f64, written: i64) -> Option<MvFragEntry> {
        self.frag_index_for_time(t, written).map(|(_, f)| f)
    }

    /// `InitSize`.
    pub fn init_size(&self) -> Option<i64> {
        self.ix.init_size_live()
    }

    /// `FragByIndex`: fragment `n` if it is fully on disk. `end == 0` means it is still open.
    pub fn frag_by_index(&self, n: i64, written: i64) -> Option<MvFragEntry> {
        let sh = self.ix.read();
        let f = *sh.frags.get(usize::try_from(n).ok()?)?;
        (f.end != 0 && f.end <= written).then_some(f)
    }

    /// `FragOffByIndex`: the offset of fragment `n`'s `moof` as soon as it is indexed, even while its end is unknown.
    pub fn frag_off_by_index(&self, n: i64) -> Option<i64> {
        let sh = self.ix.read();
        sh.frags.get(usize::try_from(n).ok()?).map(|f| f.off)
    }

    /// `FragEndByIndex`: the end of fragment `n` once known (the next `moof` parsed, or [`Self::finalize`] for the last).
    pub fn frag_end_by_index(&self, n: i64) -> Option<i64> {
        let sh = self.ix.read();
        sh.frags.get(usize::try_from(n).ok()?).map(|f| f.end).filter(|&e| e > 0)
    }

    /// `FragLimitByIndex`: the exact end of fragment `n` without waiting for the next `moof`: `end` if set, else the end
    /// of its `mdat` once that header is parsed. Unknown means a caller must not stream past the parsed frontier.
    pub fn frag_limit_by_index(&self, n: i64) -> Option<i64> {
        let sh = self.ix.read();
        let f = sh.frags.get(usize::try_from(n).ok()?)?;
        if f.end > 0 {
            Some(f.end)
        } else if f.mdat_end > 0 {
            Some(f.mdat_end)
        } else {
            None
        }
    }

    /// `ParsedBytes`: how many bytes the indexer has examined. Bytes beyond may hold a `moof` the index does not know
    /// yet, so a live reader must not count them as part of an open fragment.
    pub fn parsed_bytes(&self) -> i64 {
        self.ix.parsed_pos.load(Ordering::SeqCst)
    }

    /// `FragCount`.
    pub fn frag_count(&self) -> usize {
        self.ix.read().frags.len()
    }

    /// `Timescale`: the video track's, 0 until the `moov` is parsed.
    pub fn timescale(&self) -> u64 {
        self.ix.read().timescale
    }

    /// `Finalize`: closes the last open fragment at `total_written`, once the producer has written everything.
    pub fn finalize(&self, total_written: i64) {
        let mut sh = self.ix.write();
        if let Some(last) = sh.frags.last_mut()
            && last.end == 0
        {
            last.end = total_written;
        }
    }

    /// `FragIndexForTime`: the index and entry of the last complete fragment starting at or before `t_sec`.
    pub fn frag_index_for_time(&self, t_sec: f64, written: i64) -> Option<(usize, MvFragEntry)> {
        let sh = self.ix.read();
        let mut best = None;
        for (i, f) in sh.frags.iter().enumerate() {
            if f.t > t_sec {
                break;
            }
            if f.end > 0 && f.end <= written {
                best = Some(i);
            }
        }
        best.map(|i| (i, sh.frags[i]))
    }

    /// `AllFragTimings`: every fragment's start time and index; `None` (Go's nil, which encodes as `null`) before any.
    pub fn all_frag_timings(&self) -> Option<Vec<VsegFragTiming>> {
        let sh = self.ix.read();
        if sh.frags.is_empty() {
            return None;
        }
        Some(
            sh.frags
                .iter()
                .enumerate()
                .map(|(n, f)| VsegFragTiming { t: f.t, n })
                .collect(),
        )
    }
}
