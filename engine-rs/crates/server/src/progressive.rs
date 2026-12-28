//! A progressive MP4 (one `moov`, one `mdat`, as Apple serves an uploaded video) read as fragmented MP4, with no FFmpeg between.
//!
//! The sample tables of one track (sizes, chunk offsets, durations, sync samples) say where each sample lies in the file. From
//! them a fragmented view is built: an init segment (the track's own `trak` with empty tables), then a `moof` and `mdat` for
//! every half second of sound or every group of pictures. The view is [`Read`] and [`Seek`], and the sample bytes are fetched
//! only when read, with range requests through a few cached windows, so the AAC reader and the picture decoder take it as they
//! take a stream from a session.
//!
//! ```text
//! file (HTTP ranges) -> RangeFile (windows) -> FragReader (init, moof, mdat made on demand) -> AacStream / ffmpeg decoder
//! ```

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

use bad_apple_core::context::Context;
use bad_apple_http::{Client, HttpStream};

/// How much one range request asks for at least: the audio of a few seconds sits in a couple of megabytes of interleaved file.
const WINDOW: u64 = 1 << 20;
/// Windows kept (the sound and the picture read different places).
const WINDOWS: usize = 4;
/// A fragment of sound is cut after this much time.
const AUDIO_FRAGMENT_MS: u64 = 500;
/// Biggest `moov` read.
const MAX_MOOV: u64 = 64 << 20;

/// Where bytes come from: the file's length and any range of it.
#[allow(clippy::len_without_is_empty)] // a file length, not a collection
pub trait RangeSource: Send + Sync {
    fn len(&self) -> u64;
    /// The bytes `start..end` (end exclusive, clamped to the length).
    fn fetch(&self, start: u64, end: u64) -> io::Result<Vec<u8>>;
}

/// A file over HTTP.
pub struct HttpRange {
    client: Client,
    url: String,
    len: u64,
    ctx: Context,
}

impl HttpRange {
    pub fn open(url: &str, ctx: &Context) -> Result<HttpRange, String> {
        let client = Client::streaming();
        let r = client
            .get_stream_range(ctx, url, 0, Some(0))
            .map_err(|e| format!("reading the video file: {e}"))?;
        // `Content-Range: bytes 0-0/<length>`; a server that ignores ranges states the whole length.
        let len = r
            .headers
            .iter()
            .find(|(k, _)| k == "content-range")
            .and_then(|(_, v)| v.rsplit('/').next()?.trim().parse::<u64>().ok())
            .or(r.content_length.filter(|_| r.status == 200))
            .ok_or("the video file has no known length")?;
        if !(r.status == 206 || r.status == 200) {
            return Err(format!("the video file answered {}", r.status));
        }
        Ok(HttpRange {
            client,
            url: url.to_owned(),
            len,
            ctx: ctx.clone(),
        })
    }
}

impl RangeSource for HttpRange {
    fn len(&self) -> u64 {
        self.len
    }

    fn fetch(&self, start: u64, end: u64) -> io::Result<Vec<u8>> {
        let end = end.min(self.len);
        if start >= end {
            return Ok(Vec::new());
        }
        if let Some(e) = self.ctx.err() {
            return Err(io::Error::other(e.to_string()));
        }
        let r = self
            .client
            .get_stream_range(&self.ctx, &self.url, start, Some(end - 1))
            .map_err(|e| io::Error::other(e.to_string()))?;
        // A 200 is the whole file from its start: only a request from there may take it.
        if r.status != 206 && !(r.status == 200 && start == 0) {
            return Err(io::Error::other(format!("the video file answered {}", r.status)));
        }
        let mut out = Vec::with_capacity((end - start) as usize);
        r.body.take(end - start).read_to_end(&mut out)?;
        if (out.len() as u64) < end - start {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the video file ended early",
            ));
        }
        Ok(out)
    }
}

struct Window {
    start: u64,
    data: Vec<u8>,
}

/// A [`RangeSource`] read through a few windows, so many small reads in one region make one request.
pub struct RangeFile {
    src: Box<dyn RangeSource>,
    windows: Mutex<Vec<Window>>,
}

impl RangeFile {
    pub fn new(src: Box<dyn RangeSource>) -> Arc<RangeFile> {
        Arc::new(RangeFile {
            src,
            windows: Mutex::new(Vec::new()),
        })
    }

    #[allow(clippy::len_without_is_empty)] // a file length, not a collection
    pub fn len(&self) -> u64 {
        self.src.len()
    }

    /// Fills `out` from the file at `off`.
    pub fn read_at(&self, mut off: u64, out: &mut [u8]) -> io::Result<()> {
        if off.checked_add(out.len() as u64).is_none_or(|end| end > self.len()) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "past the end of the video file",
            ));
        }
        let mut done = 0;
        while done < out.len() {
            let want = out.len() - done;
            let w = self.windows.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(win) = w
                .iter()
                .find(|win| off >= win.start && off < win.start + win.data.len() as u64)
            {
                let at = (off - win.start) as usize;
                let n = want.min(win.data.len() - at);
                out[done..done + n].copy_from_slice(&win.data[at..at + n]);
                done += n;
                off += n as u64;
                continue;
            }
            // Not held: ask for a window from here, at least as long as the rest of this read.
            drop(w);
            let size = WINDOW.max(want as u64);
            let data = self.src.fetch(off, off + size)?;
            if data.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the video file gave no bytes",
                ));
            }
            let mut w = self.windows.lock().unwrap_or_else(|e| e.into_inner());
            if w.len() >= WINDOWS {
                w.remove(0);
            }
            w.push(Window { start: off, data });
        }
        Ok(())
    }
}

// ── the sample tables ──

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Audio,
    Video,
}

/// One track's samples.
pub struct Track {
    pub kind: Kind,
    id: u32,
    pub timescale: u32,
    /// The track's `trak` box with empty sample tables.
    init_trak: Vec<u8>,
    mvhd: Vec<u8>,
    sizes: Vec<u32>,
    offs: Vec<u64>,
    durs: Vec<u32>,
    cts: Vec<i32>,
    /// `None`: every sample is a sync sample.
    sync: Option<Vec<bool>>,
}

struct B {
    t: [u8; 4],
    s: usize,
    e: usize,
}

fn kids(b: &[u8], s: usize, e: usize) -> Vec<B> {
    let mut r = Vec::new();
    let mut p = s;
    while p + 8 <= e && e <= b.len() {
        let sz = u32::from_be_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]) as usize;
        if sz < 8 || p + sz > e {
            break;
        }
        r.push(B {
            t: [b[p + 4], b[p + 5], b[p + 6], b[p + 7]],
            s: p,
            e: p + sz,
        });
        p += sz;
    }
    r
}

fn child<'a>(all: &'a [B], t: &[u8; 4]) -> Option<&'a B> {
    all.iter().find(|k| &k.t == t)
}

fn u32at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

fn u64at(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(o..o + 8)?.try_into().ok()?))
}

fn put(out: &mut Vec<u8>, t: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(t);
    out.extend_from_slice(body);
}

/// `trak` with the sample tables of its `stbl` emptied (the description, `stsd`, is kept).
fn rebuild(b: &[u8], x: &B) -> Vec<u8> {
    let mut body = Vec::new();
    for k in kids(b, x.s + 8, x.e) {
        match &k.t {
            b"mdia" | b"minf" => body.extend(rebuild(b, &k)),
            b"stbl" => {
                let mut stbl = Vec::new();
                for t in kids(b, k.s + 8, k.e) {
                    if &t.t == b"stsd" {
                        stbl.extend_from_slice(&b[t.s..t.e]);
                    }
                }
                for name in [b"stts", b"stsc", b"stco"] {
                    put(&mut stbl, name, &[0; 8]);
                }
                put(&mut stbl, b"stsz", &[0; 12]);
                put(&mut body, b"stbl", &stbl);
            }
            _ => body.extend_from_slice(&b[k.s..k.e]),
        }
    }
    let mut out = Vec::new();
    put(&mut out, &x.t, &body);
    out
}

/// More samples than a day of 60 fps video.
const MAX_SAMPLES: usize = 6_000_000;

/// The tracks of a progressive file's `moov` box (the whole box, header included).
pub fn parse_tracks(moov: &[u8]) -> Result<Vec<Track>, String> {
    let top = kids(moov, 8, moov.len());
    let mvhd = child(&top, b"mvhd")
        .map(|m| moov[m.s..m.e].to_vec())
        .ok_or("no movie header")?;
    let bad = || "the video file's index is damaged".to_owned();
    let mut tracks = Vec::new();
    for tr in top.iter().filter(|k| &k.t == b"trak") {
        let tk = kids(moov, tr.s + 8, tr.e);
        let tkhd = child(&tk, b"tkhd").ok_or_else(bad)?;
        let id = if moov.get(tkhd.s + 8) == Some(&1) {
            u32at(moov, tkhd.s + 28)
        } else {
            u32at(moov, tkhd.s + 20)
        }
        .ok_or_else(bad)?;
        let mdia = child(&tk, b"mdia").ok_or_else(bad)?;
        let md = kids(moov, mdia.s + 8, mdia.e);
        let kind = match moov
            .get(child(&md, b"hdlr").ok_or_else(bad)?.s + 16..)
            .and_then(|h| h.get(..4))
        {
            Some(b"soun") => Kind::Audio,
            Some(b"vide") => Kind::Video,
            _ => continue,
        };
        let mdhd = child(&md, b"mdhd").ok_or_else(bad)?;
        let timescale = if moov.get(mdhd.s + 8) == Some(&1) {
            u32at(moov, mdhd.s + 28)
        } else {
            u32at(moov, mdhd.s + 20)
        }
        .ok_or_else(bad)?;
        let minf = child(&md, b"minf").ok_or_else(bad)?;
        let mi = kids(moov, minf.s + 8, minf.e);
        let stbl = child(&mi, b"stbl").ok_or_else(bad)?;
        let st = kids(moov, stbl.s + 8, stbl.e);
        let get = |n: &[u8; 4]| child(&st, n);

        let stsz = get(b"stsz").ok_or_else(bad)?;
        let (fixed, count) = (
            u32at(moov, stsz.s + 12).ok_or_else(bad)?,
            u32at(moov, stsz.s + 16).ok_or_else(bad)? as usize,
        );
        // The counts come from the file: none may size a buffer or a loop beyond any real video.
        if count > MAX_SAMPLES {
            return Err(bad());
        }
        let mut sizes = Vec::with_capacity(count);
        for i in 0..count {
            sizes.push(if fixed != 0 {
                fixed
            } else {
                u32at(moov, stsz.s + 20 + 4 * i).ok_or_else(bad)?
            });
        }
        let stsc = get(b"stsc").ok_or_else(bad)?;
        let runs: Vec<(u32, u32)> = (0..u32at(moov, stsc.s + 12).ok_or_else(bad)? as usize)
            .map(|i| Some((u32at(moov, stsc.s + 16 + 12 * i)?, u32at(moov, stsc.s + 20 + 12 * i)?)))
            .collect::<Option<_>>()
            .ok_or_else(bad)?;
        let (chunk_box, wide) = match get(b"stco") {
            Some(c) => (c, false),
            None => (get(b"co64").ok_or_else(bad)?, true),
        };
        let chunks = u32at(moov, chunk_box.s + 12).ok_or_else(bad)? as usize;
        let mut offs = Vec::with_capacity(count);
        let mut sample = 0usize;
        for c in 0..chunks {
            let mut at = if wide {
                u64at(moov, chunk_box.s + 16 + 8 * c).ok_or_else(bad)?
            } else {
                u64::from(u32at(moov, chunk_box.s + 16 + 4 * c).ok_or_else(bad)?)
            };
            // The run of the chunk: the last whose first chunk is at or before it (chunks count from 1).
            let per = runs.iter().rev().find(|r| r.0 as usize <= c + 1).map_or(0, |r| r.1) as usize;
            for _ in 0..per {
                if sample >= count {
                    break;
                }
                offs.push(at);
                at = at.checked_add(u64::from(sizes[sample])).ok_or_else(bad)?;
                sample += 1;
            }
        }
        if offs.len() != count || count == 0 {
            return Err(bad());
        }
        let stts = get(b"stts").ok_or_else(bad)?;
        let mut durs = Vec::with_capacity(count);
        for i in 0..u32at(moov, stts.s + 12).ok_or_else(bad)? as usize {
            let (n, d) = (
                u32at(moov, stts.s + 16 + 8 * i).ok_or_else(bad)?,
                u32at(moov, stts.s + 20 + 8 * i).ok_or_else(bad)?,
            );
            durs.resize(durs.len() + (n as usize).min(count - durs.len()), d);
        }
        if durs.len() != count {
            return Err(bad());
        }
        let mut cts = vec![0i32; count];
        if let Some(c) = get(b"ctts") {
            let mut i = 0usize;
            for e in 0..u32at(moov, c.s + 12).ok_or_else(bad)? as usize {
                let (n, o) = (
                    u32at(moov, c.s + 16 + 8 * e).ok_or_else(bad)?,
                    u32at(moov, c.s + 20 + 8 * e).ok_or_else(bad)? as i32,
                );
                let end = i + (n as usize).min(count - i);
                cts[i..end].fill(o);
                i = end;
            }
        }
        let sync = get(b"stss").map(|s| {
            let mut v = vec![false; count];
            for e in 0..u32at(moov, s.s + 12).unwrap_or(0) as usize {
                // Past the end of the box the table is over, whatever it claims.
                let Some(n) = u32at(moov, s.s + 16 + 4 * e) else { break };
                if n >= 1 && (n as usize) <= count {
                    v[n as usize - 1] = true;
                }
            }
            v
        });
        tracks.push(Track {
            kind,
            id,
            timescale,
            init_trak: rebuild(moov, tr),
            mvhd: mvhd.clone(),
            sizes,
            offs,
            durs,
            cts,
            sync,
        });
    }
    if tracks.is_empty() {
        return Err("the video file has no sound or picture".into());
    }
    Ok(tracks)
}

/// A fragment: samples `first..first + count`, its `moof`, where it starts in the view and how long it is.
struct Frag {
    first: usize,
    count: usize,
    moof: Vec<u8>,
    start: u64,
    len: u64,
    /// When its first sample is decoded, in ms.
    at_ms: i64,
}

/// A track as a fragmented MP4 (see the module).
pub struct FragReader {
    file: Arc<RangeFile>,
    track: Arc<Track>,
    init: Vec<u8>,
    frags: Vec<Frag>,
    /// `cum[i]`: bytes of samples before `i`.
    cum: Vec<u64>,
    total: u64,
    pos: u64,
}

impl FragReader {
    pub fn new(file: Arc<RangeFile>, track: Arc<Track>) -> FragReader {
        let init = init_segment(&track);
        let n = track.sizes.len();
        let mut cum = Vec::with_capacity(n + 1);
        let mut c = 0u64;
        cum.push(0);
        for s in &track.sizes {
            c += u64::from(*s);
            cum.push(c);
        }
        // Where to cut: a half second of sound, or each group of pictures.
        let mut cuts = vec![0usize];
        let mut acc = 0u64;
        for i in 0..n {
            acc += u64::from(track.durs[i]);
            let next = i + 1;
            if next >= n {
                break;
            }
            let cut = match track.kind {
                Kind::Audio => acc * 1000 >= AUDIO_FRAGMENT_MS * u64::from(track.timescale),
                Kind::Video => track.sync.as_ref().is_some_and(|s| s[next]),
            };
            if cut {
                cuts.push(next);
                acc = 0;
            }
        }
        cuts.push(n);
        let mut frags = Vec::new();
        let mut start = init.len() as u64;
        let mut base = 0u64;
        let mut at = 0usize;
        for (seq, w) in cuts.windows(2).enumerate() {
            let (first, count) = (w[0], w[1] - w[0]);
            let moof = build_moof(&track, seq as u32 + 1, first, count, base);
            let payload = cum[first + count] - cum[first];
            let len = moof.len() as u64 + 8 + payload;
            frags.push(Frag {
                first,
                count,
                moof,
                start,
                len,
                at_ms: (base * 1000 / u64::from(track.timescale.max(1))) as i64,
            });
            start += len;
            base += track.durs[at..at + count].iter().map(|d| u64::from(*d)).sum::<u64>();
            at += count;
        }
        FragReader {
            file,
            track,
            init,
            frags,
            cum,
            total: start,
            pos: 0,
        }
    }

    /// The length of the track, in ms.
    pub fn duration_ms(&self) -> i64 {
        let t: u64 = self.track.durs.iter().map(|d| u64::from(*d)).sum();
        (t * 1000 / u64::from(self.track.timescale.max(1))) as i64
    }

    /// Index of the fragment a decoder should start from to show `ms`: the last that begins at or before it.
    pub fn fragment_at(&self, ms: i64) -> usize {
        self.frags.partition_point(|f| f.at_ms <= ms).saturating_sub(1)
    }

    /// When fragment `i` begins, in ms.
    pub fn fragment_ms(&self, i: usize) -> i64 {
        self.frags.get(i).map_or(0, |f| f.at_ms)
    }

    /// Writes the init segment and then every fragment from `from` on, until `stop` says so or the end.
    pub fn write_from(&mut self, from: usize, w: &mut dyn Write, stop: &dyn Fn() -> bool) -> io::Result<()> {
        w.write_all(&self.init)?;
        let Some(f) = self.frags.get(from) else { return Ok(()) };
        self.pos = f.start;
        let mut buf = vec![0u8; 256 << 10];
        while self.pos < self.total {
            if stop() {
                return Ok(());
            }
            let n = self.read(&mut buf)?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n])?;
        }
        Ok(())
    }
}

impl Read for FragReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.pos >= self.total {
            return Ok(0);
        }
        let init_len = self.init.len() as u64;
        if self.pos < init_len {
            let at = self.pos as usize;
            let n = out.len().min(self.init.len() - at);
            out[..n].copy_from_slice(&self.init[at..at + n]);
            self.pos += n as u64;
            return Ok(n);
        }
        let i = self.frags.partition_point(|f| f.start <= self.pos) - 1;
        let f = &self.frags[i];
        let o = (self.pos - f.start) as usize;
        let moof = f.moof.len();
        let n = if o < moof {
            let n = out.len().min(moof - o);
            out[..n].copy_from_slice(&f.moof[o..o + n]);
            n
        } else if o < moof + 8 {
            let mut head = Vec::with_capacity(8);
            head.extend_from_slice(&((f.len as usize - moof) as u32).to_be_bytes());
            head.extend_from_slice(b"mdat");
            let k = o - moof;
            let n = out.len().min(8 - k);
            out[..n].copy_from_slice(&head[k..k + n]);
            n
        } else {
            // The payload: the samples one after another; find the one holding this offset.
            let mut p = (o - moof - 8) as u64 + self.cum[f.first];
            let end = self.cum[f.first + f.count];
            let mut done = 0usize;
            while done < out.len() && p < end {
                let s = self.cum.partition_point(|c| *c <= p) - 1;
                let into = p - self.cum[s];
                let take = (u64::from(self.track.sizes[s]) - into)
                    .min((out.len() - done) as u64)
                    .min(end - p) as usize;
                self.file
                    .read_at(self.track.offs[s] + into, &mut out[done..done + take])?;
                done += take;
                p += take as u64;
            }
            done
        };
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for FragReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let p = match to {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::Current(d) => self.pos as i64 + d,
            SeekFrom::End(d) => self.total as i64 + d,
        };
        if p < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"));
        }
        self.pos = p as u64;
        Ok(self.pos)
    }
}

/// `ftyp`, then a `moov` with the movie header, the track and an `mvex`.
fn init_segment(t: &Track) -> Vec<u8> {
    let mut out = Vec::new();
    put(&mut out, b"ftyp", b"iso5\0\0\0\0iso5iso6mp41");
    let mut trex = vec![0u8; 4];
    trex.extend_from_slice(&t.id.to_be_bytes());
    trex.extend_from_slice(&1u32.to_be_bytes());
    trex.extend_from_slice(&[0; 12]);
    let mut mvex = Vec::new();
    put(&mut mvex, b"trex", &trex);
    let mut moov = t.mvhd.clone();
    moov.extend_from_slice(&t.init_trak);
    put(&mut moov, b"mvex", &mvex);
    put(&mut out, b"moov", &moov);
    out
}

/// The `moof` of samples `first..first + count`, decoded from `base` (in the track's time scale).
fn build_moof(t: &Track, seq: u32, first: usize, count: usize, base: u64) -> Vec<u8> {
    let video = t.kind == Kind::Video;
    let mut mfhd = vec![0u8; 4];
    mfhd.extend_from_slice(&seq.to_be_bytes());
    let mut tfhd = Vec::new();
    tfhd.extend_from_slice(&0x0002_0000u32.to_be_bytes()); // offsets are from the start of the moof
    tfhd.extend_from_slice(&t.id.to_be_bytes());
    let mut tfdt = Vec::new();
    tfdt.extend_from_slice(&0x0100_0000u32.to_be_bytes());
    tfdt.extend_from_slice(&base.to_be_bytes());
    let flags: u32 = 0x0000_0301 | if video { 0x0000_0c00 } else { 0 };
    let mut trun = Vec::new();
    trun.extend_from_slice(&(0x0100_0000 | flags).to_be_bytes()); // version 1: composition offsets may be negative
    trun.extend_from_slice(&(count as u32).to_be_bytes());
    let per = if video { 16 } else { 8 };
    let moof_len = 8 + (8 + mfhd.len()) + (8 + (8 + tfhd.len()) + (8 + tfdt.len()) + (8 + 8 + 4 + count * per));
    trun.extend_from_slice(&((moof_len + 8) as u32).to_be_bytes()); // the data starts after the `mdat` header
    for i in first..first + count {
        trun.extend_from_slice(&t.durs[i].to_be_bytes());
        trun.extend_from_slice(&t.sizes[i].to_be_bytes());
        if video {
            let sync = t.sync.as_ref().is_none_or(|s| s[i]);
            let f: u32 = if sync { 0x0200_0000 } else { 0x0101_0000 };
            trun.extend_from_slice(&f.to_be_bytes());
            trun.extend_from_slice(&t.cts[i].to_be_bytes());
        }
    }
    let mut traf = Vec::new();
    put(&mut traf, b"tfhd", &tfhd);
    put(&mut traf, b"tfdt", &tfdt);
    put(&mut traf, b"trun", &trun);
    let mut moof = Vec::new();
    put(&mut moof, b"mfhd", &mfhd);
    put(&mut moof, b"traf", &traf);
    let mut out = Vec::new();
    put(&mut out, b"moof", &moof);
    debug_assert_eq!(out.len(), moof_len);
    out
}

/// Reads a progressive file's `moov` through `file` and returns its tracks.
pub fn open_tracks(file: &Arc<RangeFile>) -> Result<Vec<Arc<Track>>, String> {
    let (len, mut pos) = (file.len(), 0u64);
    while pos + 8 <= len {
        let mut h = [0u8; 16];
        let n = (len - pos).min(16) as usize;
        file.read_at(pos, &mut h[..n]).map_err(|e| e.to_string())?;
        let size32 = u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
        let size = match size32 {
            0 => len - pos,
            1 if n >= 16 => u64::from_be_bytes(h[8..16].try_into().unwrap()),
            1 => return Err("the video file's index is damaged".into()),
            s => s,
        };
        if size < 8 || pos + size > len {
            return Err("the video file's index is damaged".into());
        }
        if &h[4..8] == b"moov" {
            if size > MAX_MOOV {
                return Err("the video file's index is too large".into());
            }
            let mut moov = vec![0u8; size as usize];
            file.read_at(pos, &mut moov).map_err(|e| e.to_string())?;
            return Ok(parse_tracks(&moov)?.into_iter().map(Arc::new).collect());
        }
        pos += size;
    }
    Err("the video file has no index (moov box)".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file on disk read as ranges.
    struct Local(Vec<u8>);

    impl RangeSource for Local {
        fn len(&self) -> u64 {
            self.0.len() as u64
        }
        fn fetch(&self, start: u64, end: u64) -> io::Result<Vec<u8>> {
            let end = end.min(self.len()) as usize;
            Ok(self.0[(start as usize).min(end)..end].to_vec())
        }
    }

    fn ffmpeg() -> String {
        std::env::var("ADAM_FFMPEG")
            .ok()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| "ffmpeg".into())
    }

    /// A progressive file with sound and picture (or none when this ffmpeg cannot make one).
    fn sample(dir: &std::path::Path, secs: u32) -> Option<Vec<u8>> {
        let p = dir.join("p.mp4");
        let ok = std::process::Command::new(ffmpeg())
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("sine=frequency=440:duration={secs}:sample_rate=48000"))
            .args(["-f", "lavfi", "-i"])
            .arg(format!("testsrc=duration={secs}:size=160x120:rate=25"))
            .args([
                "-c:a",
                "aac",
                "-b:a",
                "96k",
                "-c:v",
                "libx264",
                "-g",
                "25",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
            ])
            .arg(&p)
            .status()
            .ok()?
            .success();
        ok.then(|| std::fs::read(&p).unwrap())
    }

    /// A `moov` of one sound track with one sample, its `hdlr` and `co64` as given.
    fn damaged_moov(hdlr: &[u8], chunk_at: u64) -> Vec<u8> {
        let boxed = |t: &[u8; 4], body: &[u8]| {
            let mut out = Vec::new();
            put(&mut out, t, body);
            out
        };
        let words = |w: &[u32]| w.iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();
        let mut co64 = words(&[0, 1]);
        co64.extend_from_slice(&chunk_at.to_be_bytes());
        let stbl = [
            boxed(b"stsz", &words(&[0, 100, 1])),
            boxed(b"stsc", &words(&[0, 1, 1, 1, 1])),
            boxed(b"co64", &co64),
            boxed(b"stts", &words(&[0, 1, 1, 1024])),
        ]
        .concat();
        let mdia = [
            boxed(b"mdhd", &words(&[0, 0, 0, 48_000, 1024])),
            boxed(b"minf", &boxed(b"stbl", &stbl)),
            boxed(b"hdlr", hdlr),
        ]
        .concat();
        let trak = [boxed(b"tkhd", &words(&[0, 0, 0, 1])), boxed(b"mdia", &mdia)].concat();
        boxed(b"moov", &[boxed(b"mvhd", &[0; 100]), boxed(b"trak", &trak)].concat())
    }

    #[test]
    fn a_damaged_index_is_refused_not_a_panic() {
        let soun = b"\0\0\0\0\0\0\0\0soun";
        assert!(parse_tracks(&damaged_moov(soun, 40)).is_ok());
        // A handler box cut short at the very end of the index.
        let mut short = damaged_moov(&[0; 10], 40);
        assert!(parse_tracks(&short).is_err());
        short.truncate(short.len() - 1);
        let _ = parse_tracks(&short);
        // A sample said to lie where offsets run out.
        assert!(parse_tracks(&damaged_moov(soun, u64::MAX - 10)).is_err());
    }

    #[test]
    fn the_sound_reads_as_fragments_without_ffmpeg() {
        use bad_apple_player::PcmSource;
        let d = tempfile::tempdir().unwrap();
        let Some(bytes) = sample(d.path(), 4) else {
            eprintln!("skipped: no ffmpeg with libx264");
            return;
        };
        let file = RangeFile::new(Box::new(Local(bytes)));
        let tracks = open_tracks(&file).unwrap();
        let audio = tracks.iter().find(|t| t.kind == Kind::Audio).unwrap().clone();
        let reader = FragReader::new(file, audio);
        assert!(
            reader.frags.len() >= 7,
            "a fragment every half second: {}",
            reader.frags.len()
        );
        let mut s = bad_apple_aac::AacStream::open(reader).expect("the AAC reader opens the view");
        let (mut frames, mut block) = (0u64, Vec::new());
        while let Ok(Some((_, f))) = s.read_block(&mut block) {
            frames += f as u64;
        }
        assert!(
            (190_000..=196_000).contains(&frames),
            "{frames} frames of 4 s at 48 kHz"
        );
        // A seek lands where asked and the rest plays.
        s.seek(2 * 48_000).unwrap();
        let (start, _) = s.read_block(&mut block).unwrap().expect("a block after the seek");
        assert_eq!(start, 2 * 48_000);
    }

    #[test]
    fn the_picture_view_starts_on_a_group_of_pictures() {
        let d = tempfile::tempdir().unwrap();
        let Some(bytes) = sample(d.path(), 4) else {
            eprintln!("skipped: no ffmpeg with libx264");
            return;
        };
        let file = RangeFile::new(Box::new(Local(bytes)));
        let tracks = open_tracks(&file).unwrap();
        let video = tracks.iter().find(|t| t.kind == Kind::Video).unwrap().clone();
        let mut r = FragReader::new(file, video);
        assert!(r.frags.len() >= 3, "a group of pictures a second: {}", r.frags.len());
        let i = r.fragment_at(2_300);
        assert_eq!(r.fragment_ms(i), 2_000, "the last group at or before 2.3 s");
        assert!((r.duration_ms() - 4_000).abs() < 100);
        // Decodable: ffmpeg reads what is written from the middle.
        let mut bytes = Vec::new();
        r.write_from(i, &mut bytes, &|| false).unwrap();
        let p = d.path().join("v.mp4");
        std::fs::write(&p, &bytes).unwrap();
        let out = std::process::Command::new(ffmpeg())
            .args(["-v", "error", "-i"])
            .arg(&p)
            .args(["-f", "null", "-"])
            .output()
            .unwrap();
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn a_damaged_index_is_an_error() {
        let file = RangeFile::new(Box::new(Local(b"\0\0\0\x10ftypisom\0\0\0\0".to_vec())));
        assert!(open_tracks(&file).is_err());
        assert!(parse_tracks(&[0, 0, 0, 8, b'm', b'o', b'o', b'v']).is_err());
    }

    #[test]
    fn a_damaged_index_is_an_error_and_never_a_panic() {
        let d = tempfile::tempdir().unwrap();
        let Some(whole) = sample(d.path(), 1) else {
            eprintln!("skipped: no ffmpeg with libx264");
            return;
        };
        let open = |bytes: Vec<u8>| {
            let file = RangeFile::new(Box::new(Local(bytes)));
            let Ok(tracks) = open_tracks(&file) else { return 0 };
            for t in &tracks {
                let mut r = FragReader::new(file.clone(), t.clone());
                let from = r.fragment_at(500);
                let mut out = Vec::new();
                let _ = r.write_from(from, &mut out, &|| false);
            }
            tracks.len()
        };
        assert_eq!(open(whole.clone()), 2);
        let data = whole.windows(4).position(|w| w == b"mdat").expect("mdat");
        for len in (0..data.min(64)).chain((64..data).step_by(7)) {
            assert!(open(whole[..len].to_vec()) <= 2);
        }
    }

    #[test]
    fn a_huge_entry_count_is_refused_quickly() {
        let d = tempfile::tempdir().unwrap();
        let Some(mut whole) = sample(d.path(), 1) else {
            eprintln!("skipped: no ffmpeg with libx264");
            return;
        };
        let at = whole
            .windows(4)
            .position(|w| w == b"stss")
            .expect("a sync sample table");
        whole[at + 8..at + 12].copy_from_slice(&u32::MAX.to_be_bytes());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = open_tracks(&RangeFile::new(Box::new(Local(whole))));
            let _ = tx.send(());
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok(),
            "still parsing"
        );
    }
}
