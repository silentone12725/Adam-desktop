//! The music video's download buffer: the part of Electron's `SourceBuffer` the native player needs. The picture's fMP4
//! is taken as fast as it arrives, up to [`AHEAD_LIMIT_MS`] past the sound, and handed to the decoder at the decoder's
//! pace; each fragment's own timing says how far the download has got.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// Electron's `BUFFER_AHEAD`.
pub(crate) const AHEAD_LIMIT_MS: i64 = 12_000;
/// A ceiling on the bytes held, whatever the fragments claim.
const BYTE_LIMIT: usize = 192 << 20;

/// What the download and the sound tell each other.
#[derive(Default)]
pub(crate) struct Progress {
    /// Where the sound is.
    pub pos_ms: AtomicI64,
    /// The video time the download has reached.
    pub end_ms: AtomicI64,
    /// Where the last start or seek asked for: decoded pictures before it are not needed.
    pub from_ms: AtomicI64,
    /// Everything there was to download is here.
    pub complete: AtomicBool,
}

#[derive(Default)]
struct Chunks {
    queue: VecDeque<Vec<u8>>,
    bytes: usize,
    /// The download is over.
    closed: bool,
    /// The decoder is gone.
    abandoned: bool,
}

#[derive(Default)]
pub(crate) struct Buffer {
    chunks: Mutex<Chunks>,
    cv: Condvar,
}

impl Buffer {
    fn lock(&self) -> std::sync::MutexGuard<'_, Chunks> {
        self.chunks.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// No more will be written.
    pub fn close(&self) {
        self.lock().closed = true;
        self.cv.notify_all();
    }

    /// Writes everything buffered to `out` as it arrives, until the download ends or `stop` is set.
    pub fn pump(&self, out: &mut dyn Write, stop: &AtomicBool) {
        loop {
            let chunk = {
                let mut c = self.lock();
                loop {
                    if stop.load(Ordering::SeqCst) {
                        break None;
                    }
                    if let Some(v) = c.queue.pop_front() {
                        c.bytes -= v.len();
                        break Some(v);
                    }
                    if c.closed {
                        break None;
                    }
                    c = self
                        .cv
                        .wait_timeout(c, Duration::from_millis(50))
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
            };
            self.cv.notify_all();
            if chunk.is_none_or(|v| out.write_all(&v).is_err()) {
                break;
            }
        }
        self.lock().abandoned = true;
        self.cv.notify_all();
    }
}

/// The download's end of a [`Buffer`].
pub(crate) struct Filler<'a> {
    pub buffer: &'a Buffer,
    pub progress: &'a Progress,
    pub stop: &'a AtomicBool,
    /// The video time of the first fragment.
    pub base_ms: &'a Mutex<i64>,
    pub times: Times,
    /// Reads the closed captions from what goes to the decoder, into `shown`.
    pub captions: crate::captions::Reader,
    pub shown: &'a crate::captions::Captions,
}

impl Write for Filler<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut c = self.buffer.lock();
        loop {
            if self.stop.load(Ordering::SeqCst) || c.abandoned {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "the picture was stopped"));
            }
            let ahead = self.progress.end_ms.load(Ordering::SeqCst) - self.progress.pos_ms.load(Ordering::SeqCst);
            // Never hold the download while the decoder has nothing: it may need more to make a frame.
            if c.queue.is_empty() || (ahead <= AHEAD_LIMIT_MS && c.bytes < BYTE_LIMIT) {
                break;
            }
            c = self
                .buffer
                .cv
                .wait_timeout(c, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        c.bytes += data.len();
        c.queue.push_back(data.to_vec());
        drop(c);
        self.buffer.cv.notify_all();
        let base = *self.base_ms.lock().unwrap_or_else(|e| e.into_inner());
        self.captions.feed(data, base, self.shown);
        if let Some(ms) = self.times.feed(data) {
            self.progress.end_ms.store(base + ms, Ordering::SeqCst);
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Follows an fMP4 stream box by box and says how much video its whole fragments cover.
#[derive(Default)]
pub(crate) struct Times {
    /// The bytes of the box being read, when it is one worth reading.
    held: Vec<u8>,
    /// What is left of a box being passed over.
    skip: u64,
    timescale: u64,
    default_duration: u32,
    first: Option<u64>,
    /// The end of the fragment whose data is arriving, and of the last one that fully did.
    pending: Option<u64>,
    end: u64,
}

impl Times {
    /// Takes the next bytes; the video's length so far (ms) when another fragment has fully arrived.
    pub fn feed(&mut self, mut data: &[u8]) -> Option<i64> {
        let mut grew = None;
        while !data.is_empty() {
            if self.skip > 0 {
                let n = self.skip.min(data.len() as u64);
                self.skip -= n;
                data = &data[n as usize..];
                if self.skip == 0 {
                    grew = self.arrived().or(grew);
                }
                continue;
            }
            let want = match self.head() {
                Some((size, _, _)) => size as usize,
                None if self.held.len() < 8 => 8,
                None => 16,
            };
            let n = want.saturating_sub(self.held.len()).min(data.len());
            self.held.extend_from_slice(&data[..n]);
            data = &data[n..];
            let Some((size, header, name)) = self.head() else {
                continue;
            };
            if size < header as u64 {
                // Not a box: stop following rather than guess.
                self.skip = u64::MAX;
                self.held.clear();
            } else if &name != b"moov" && &name != b"moof" {
                self.skip = size - self.held.len() as u64;
                self.held.clear();
                if self.skip == 0 {
                    grew = self.arrived().or(grew);
                }
            } else if self.held.len() as u64 == size {
                let body = std::mem::take(&mut self.held);
                self.read(&name, &body[header..]);
            }
        }
        grew
    }

    fn head(&self) -> Option<(u64, usize, [u8; 4])> {
        let h = &self.held;
        let size = u64::from(be32(h, 0)?);
        let name: [u8; 4] = h.get(4..8)?.try_into().ok()?;
        if size == 1 {
            Some((be64(h, 8)?, 16, name))
        } else {
            Some((size, 8, name))
        }
    }

    /// The data of the last `moof` is all here.
    fn arrived(&mut self) -> Option<i64> {
        let end = self.pending.take()?;
        self.end = self.end.max(end);
        let span = self.end.saturating_sub(self.first?);
        (self.timescale > 0).then(|| (span * 1000 / self.timescale) as i64)
    }

    fn read(&mut self, name: &[u8; 4], body: &[u8]) {
        if name == b"moov" {
            for (n, trak) in boxes(body) {
                if &n == b"trak"
                    && let Some(mdhd) = find(trak, &[b"mdia", b"mdhd"])
                {
                    let at = if mdhd.first() == Some(&1) { 20 } else { 12 };
                    self.timescale = be32(mdhd, at).map_or(0, u64::from);
                }
            }
            if let Some(trex) = find(body, &[b"mvex", b"trex"]) {
                self.default_duration = be32(trex, 12).unwrap_or(0);
            }
            return;
        }
        let Some(traf) = find(body, &[b"traf"]) else { return };
        let mut duration = self.default_duration;
        if let Some(tfhd) = find(traf, &[b"tfhd"]) {
            let flags = be32(tfhd, 0).unwrap_or(0) & 0x00ff_ffff;
            if flags & 0x08 != 0 {
                let at = 8 + if flags & 0x01 != 0 { 8 } else { 0 } + if flags & 0x02 != 0 { 4 } else { 0 };
                duration = be32(tfhd, at).unwrap_or(duration);
            }
        }
        let Some(tfdt) = find(traf, &[b"tfdt"]) else { return };
        let start = if tfdt.first() == Some(&1) {
            be64(tfdt, 4)
        } else {
            be32(tfdt, 4).map(u64::from)
        };
        let Some(start) = start else { return };
        let mut length = 0u64;
        for (n, trun) in boxes(traf) {
            if &n != b"trun" {
                continue;
            }
            let flags = be32(trun, 0).unwrap_or(0) & 0x00ff_ffff;
            let count = be32(trun, 4).unwrap_or(0) as usize;
            if flags & 0x100 == 0 {
                length += u64::from(duration) * count as u64;
                continue;
            }
            let mut at = 8 + if flags & 0x01 != 0 { 4 } else { 0 } + if flags & 0x04 != 0 { 4 } else { 0 };
            let stride = 4 * (flags & 0xf00).count_ones() as usize;
            for _ in 0..count {
                let Some(d) = be32(trun, at) else { break };
                length += u64::from(d);
                at += stride;
            }
        }
        self.first.get_or_insert(start);
        self.pending = Some(start + length);
    }
}

pub(crate) fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

pub(crate) fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

/// The boxes directly inside `body`.
pub(crate) fn boxes(mut body: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let size = be32(body, 0)? as usize;
        let name: [u8; 4] = body.get(4..8)?.try_into().ok()?;
        let inner = body.get(8..size)?;
        body = body.get(size..)?;
        Some((name, inner))
    })
}

pub(crate) fn find<'a>(mut body: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    for want in path {
        body = boxes(body).find(|(n, _)| n == *want)?.1;
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(seconds: u32) -> Option<Vec<u8>> {
        let out = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg(format!("testsrc2=size=320x180:rate=24000/1001:duration={seconds}"))
            .args(["-c:v", "libx264", "-g", "24", "-pix_fmt", "yuv420p", "-movflags"])
            .args(["frag_keyframe+empty_moov+default_base_moof", "-f", "mp4", "pipe:1"])
            .output()
            .ok()?;
        (out.status.success() && !out.stdout.is_empty()).then_some(out.stdout)
    }

    #[test]
    fn the_fragments_say_how_far_the_video_reaches_however_the_bytes_are_cut() {
        let Some(data) = clip(6) else { return };
        for cut in [7, 4096, data.len()] {
            let mut t = Times::default();
            let mut seen = Vec::new();
            for part in data.chunks(cut) {
                seen.extend(t.feed(part));
            }
            let last = *seen.last().expect("fragments were followed");
            assert!((5_900..=6_100).contains(&last), "{cut}: {last}");
            assert!(seen.windows(2).all(|w| w[0] <= w[1]));
        }
    }

    #[test]
    fn bytes_that_are_not_mp4_are_passed_over() {
        let mut t = Times::default();
        assert_eq!(t.feed(&[0u8; 64]), None);
        assert_eq!(t.feed(&[0xffu8; 64]), None);
    }
}
