//! `cbcs.go`: the CBCS sources and the fragment patching.
//!
//! Differences from Go, on purpose:
//!  * the download reader is a thread feeding a channel, because the HTTP client cannot interrupt a blocked read; the
//!    stall rule is the same (a 30 s window that only a read of 256 bytes or more restarts, measured by the consumer's
//!    wall clock, so a consumer that stops reading for 30 s makes the next read fail, as Go's timer did);
//!  * `Content-Length` of the download goes to the response through the `HeaderSink` in the context, because a
//!    `&mut dyn Write` cannot be asked "are you a `HeaderWriter`";
//!  * redirects follow `bad-apple-http`'s policy (no https-to-http downgrade), which is stricter than Go's default.

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_alacstream as alac;
use bad_apple_core::cbcs::{CbcsDialer, Conn};
use bad_apple_core::context::Context;
use bad_apple_core::pipeline::{HeaderSink, ResumableSource, ResumePoint, ResumeRefused, SeekableSource, Source};
use bad_apple_core::tracer::Tracer;
use bad_apple_hls::CbcsMedia;
use bad_apple_http::HttpStream;
use bad_apple_mp4::{Box as Mp4Box, Fragment, InitSegment, Tfdt};

/// The generic FairPlay key URI every Apple Music catalog enhanced-HLS variant names. The key service treats it
/// specially: the caller sends "0" as the adam ID instead of the track's.
pub const CBCS_PREFETCH_KEY: &str = "skd://itunes.apple.com/P000000000/s1/e1";

/// How long a read of the download may stall before it is considered hung.
pub const CBCS_STALL_TIMEOUT: Duration = Duration::from_secs(30);
const STALL_THRESHOLD: usize = 256;

/// How long the key-service connection may sit idle between fragments before it is proactively reconnected.
pub const DRM_CONN_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
/// Fragments per connection before a proactive reconnect; 0 disables it.
pub const DRM_CONN_FRAG_LIMIT: u32 = 0;

const MAX_RETRIES: usize = 3;

// ── the connection ──────────────────────────────────────────────────────────────────────────

/// A connection with a read buffer and a write buffer (Go's `bufio.ReadWriter`): bytes written reach the service
/// only at `flush`, which is when it answers.
pub struct BufConn {
    inner: Box<dyn Conn>,
    rbuf: Vec<u8>,
    rpos: usize,
    rend: usize,
    wbuf: Vec<u8>,
}

impl BufConn {
    pub fn new(inner: Box<dyn Conn>) -> BufConn {
        BufConn {
            inner,
            rbuf: vec![0; 4096],
            rpos: 0,
            rend: 0,
            wbuf: Vec::new(),
        }
    }

    /// `alacstream.Close`: five zero bytes reset the service's loops, written straight to the connection (anything
    /// still buffered is dropped), then the connection closes by being dropped.
    fn close(mut self) {
        let _ = self.inner.write_all(&[0, 0, 0, 0, 0]);
    }
}

impl Read for BufConn {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.rpos == self.rend {
            self.rpos = 0;
            self.rend = self.inner.read(&mut self.rbuf)?;
            if self.rend == 0 {
                return Ok(0);
            }
        }
        let n = out.len().min(self.rend - self.rpos);
        out[..n].copy_from_slice(&self.rbuf[self.rpos..self.rpos + n]);
        self.rpos += n;
        Ok(n)
    }
}

impl Write for BufConn {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.wbuf.extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let r = self.inner.write_all(&self.wbuf);
        self.wbuf.clear();
        r?;
        self.inner.flush()
    }
}

/// `drmConn`: a key-service connection that is replaced before it is expected to fail.
pub(crate) struct DrmConn {
    dialer: Arc<dyn CbcsDialer>,
    in_process: bool,
    ctx: Context,
    conn: Option<BufConn>,
    pub(crate) last_used: Instant,
    frags_since_connect: u32,
}

impl DrmConn {
    pub(crate) fn new(ctx: &Context, dialer: &Arc<dyn CbcsDialer>, conn: Box<dyn Conn>) -> DrmConn {
        DrmConn {
            in_process: dialer.in_process(),
            dialer: dialer.clone(),
            ctx: ctx.clone(),
            conn: Some(BufConn::new(conn)),
            last_used: Instant::now(),
            frags_since_connect: 0,
        }
    }

    fn rw(&mut self) -> &mut BufConn {
        self.conn
            .as_mut()
            .expect("the connection is only taken while replacing it")
    }

    /// Replaces the connection after a failure: closes the old one, dials a new one.
    fn replace(&mut self, conn: Box<dyn Conn>) {
        if let Some(old) = self.conn.take() {
            old.close();
        }
        self.conn = Some(BufConn::new(conn));
        self.frags_since_connect = 0;
        self.last_used = Instant::now();
    }

    /// `refreshIfNeeded`: reconnects when the connection has been idle too long or has served too many fragments.
    /// Returns whether it did. A failed reconnect keeps the current connection.
    // The fragment limit is 0 (disabled), as in Go; the comparison stays so the limit can be turned on by a constant.
    #[allow(clippy::absurd_extreme_comparisons)]
    pub(crate) fn refresh_if_needed(&mut self) -> bool {
        let frag_limit_hit = DRM_CONN_FRAG_LIMIT > 0 && self.frags_since_connect >= DRM_CONN_FRAG_LIMIT;
        // An in-process pipe has no socket for a peer to drop, so idleness proves nothing, and a reconnect is expensive:
        // it opens fresh key contexts in the Android library.
        if self.in_process && !frag_limit_hit {
            return false;
        }
        if self.last_used.elapsed() < DRM_CONN_IDLE_TIMEOUT && !frag_limit_hit {
            return false;
        }
        let reason = if frag_limit_hit {
            format!("fragment limit ({DRM_CONN_FRAG_LIMIT})")
        } else {
            "idle".into()
        };
        match self.dialer.dial_cbcs(&self.ctx) {
            Err(e) => {
                eprintln!("cbcs: proactive reconnect ({reason}) failed: {e}, continuing with current connection");
                false
            }
            Ok(c2) => {
                self.replace(c2);
                eprintln!("cbcs: proactive reconnect ({reason}) succeeded");
                true
            }
        }
    }

    fn record_use(&mut self) {
        self.last_used = Instant::now();
        self.frags_since_connect += 1;
    }

    pub(crate) fn close(mut self) {
        if let Some(c) = self.conn.take() {
            c.close();
        }
    }
}

// ── the download ────────────────────────────────────────────────────────────────────────────

/// `stallDetector` on a body that is read on a thread of its own, so a read blocked on the network can be abandoned.
pub(crate) struct StallReader {
    timeout: Duration,
    rx: Receiver<io::Result<Vec<u8>>>,
    cur: Vec<u8>,
    pos: usize,
    pub(crate) deadline: Instant,
    done: bool,
}

impl StallReader {
    fn new(body: Box<dyn Read + Send>) -> StallReader {
        StallReader::with_timeout(body, CBCS_STALL_TIMEOUT)
    }

    pub(crate) fn with_timeout(mut body: Box<dyn Read + Send>, timeout: Duration) -> StallReader {
        let (tx, rx) = sync_channel::<io::Result<Vec<u8>>>(2);
        std::thread::spawn(move || {
            loop {
                let mut buf = vec![0u8; 64 * 1024];
                match body.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.truncate(n);
                        if tx.send(Ok(buf)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        StallReader {
            timeout,
            rx,
            cur: Vec::new(),
            pos: 0,
            deadline: Instant::now() + timeout,
            done: false,
        }
    }
}

impl Read for StallReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.done {
            return Ok(0);
        }
        if self.pos < self.cur.len() {
            let n = out.len().min(self.cur.len() - self.pos);
            out[..n].copy_from_slice(&self.cur[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(n);
        }
        let now = Instant::now();
        if now >= self.deadline {
            return Err(io::Error::other(alac::ERR_TIMEOUT));
        }
        match self.rx.recv_timeout(self.deadline - now) {
            Ok(Ok(chunk)) => {
                if chunk.len() >= STALL_THRESHOLD {
                    self.deadline = Instant::now() + self.timeout;
                }
                self.cur = chunk;
                self.pos = 0;
                self.read(out)
            }
            Ok(Err(e)) => Err(e),
            Err(RecvTimeoutError::Timeout) => Err(io::Error::other(alac::ERR_TIMEOUT)),
            Err(RecvTimeoutError::Disconnected) => {
                self.done = true;
                Ok(0)
            }
        }
    }
}

/// `writeTracker`.
struct WriteTracker<'a> {
    w: &'a mut dyn Write,
    wrote: u64,
}

impl Write for WriteTracker<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let n = self.w.write(b)?;
        self.wrote += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

// ── key helpers ─────────────────────────────────────────────────────────────────────────────

/// `isSentinelKeyURI`: the shared prefetch key. It is a real key (it encrypts segment 0) but is opened under adam ID
/// "0" and pre-warmed once by the DRM backend, so per-track warming skips it.
pub fn is_sentinel_key_uri(uri: &str) -> bool {
    uri.eq_ignore_ascii_case(CBCS_PREFETCH_KEY)
}

/// `upstreamKeyURIs`: keeps the prefetch key until the first content key, wherever the transition occurs. Later
/// tags can name keys the server will not open, so everything after the first content key is dropped (`""`).
pub fn upstream_key_uris(key_uris: &[String]) -> Vec<String> {
    let mut out = vec![String::new(); key_uris.len()];
    for (i, key) in key_uris.iter().enumerate() {
        out[i] = key.clone();
        if !key.is_empty() && !is_sentinel_key_uri(key) {
            break;
        }
    }
    out
}

/// `FirstAudioKeyURI`: the track's own content key (the first one that is not the shared prefetch key), or "".
pub fn first_audio_key_uri(key_uris: &[String]) -> String {
    upstream_key_uris(key_uris)
        .into_iter()
        .find(|k| !k.is_empty() && !is_sentinel_key_uri(k))
        .unwrap_or_default()
}

/// `effectiveKeyURI`: the key in force at fragment `i`, the last non-empty one at or before it ("" when none).
pub fn effective_key_uri(key_uris: &[String], i: usize) -> String {
    if key_uris.is_empty() {
        return String::new();
    }
    for j in (0..=i.min(key_uris.len() - 1)).rev() {
        if !key_uris[j].is_empty() {
            return key_uris[j].clone();
        }
    }
    String::new()
}

/// `keyAdamID`: the adam ID sent with a key URI.
pub fn key_adam_id<'a>(adam_id: &'a str, uri: &str) -> &'a str {
    if uri == CBCS_PREFETCH_KEY { "0" } else { adam_id }
}

/// `sendKeyHandshake`: selects `uri` on a connection that has no key yet (fresh or just reconnected). Unlike a
/// mid-stream switch it must not be preceded by a key switch: the server's first read on a new connection is the adam ID.
pub(crate) fn send_key_handshake(w: &mut impl Write, adam_id: &str, uri: &str) -> Result<()> {
    if uri.is_empty() {
        return Ok(());
    }
    alac::send_string(w, key_adam_id(adam_id, uri)).map_err(|e| bad_apple_core::wrap("cbcs: send adamID", e.into()))?;
    alac::send_string(w, uri).map_err(|e| bad_apple_core::wrap("cbcs: send key", e.into()))?;
    Ok(())
}

/// `WarmCBCSKey`: opens a throwaway connection, sends the key handshake and closes it. That makes the DRM backend
/// fetch the FairPlay key from Apple and cache it, so the real connection later gets it in milliseconds. It blocks;
/// call it on its own thread as soon as the adam ID and key URI are known.
pub fn warm_cbcs_key(ctx: &Context, dialer: Option<&Arc<dyn CbcsDialer>>, adam_id: &str, key_uri: &str) {
    let Some(dialer) = dialer else { return };
    if adam_id.is_empty() || key_uri.is_empty() || is_sentinel_key_uri(key_uri) {
        return;
    }
    let (ctx, _cancel) = ctx.with_timeout(Duration::from_secs(30));
    let Ok(mut conn) = dialer.dial_cbcs(&ctx) else { return };
    // [1-byte len][adamID][1-byte len][keyURI], written in one piece so the server reads both fields before the
    // connection closes.
    let eff = key_adam_id(adam_id, key_uri);
    let mut msg = Vec::with_capacity(3 + eff.len() + key_uri.len());
    msg.push(eff.len() as u8);
    msg.extend_from_slice(eff.as_bytes());
    msg.push(key_uri.len() as u8);
    msg.extend_from_slice(key_uri.as_bytes());
    let _ = conn.write_all(&msg);
}

// ── fragment patching ───────────────────────────────────────────────────────────────────────

/// `patchMoovDuration`: fixes the `mvhd`, `tkhd` and `mdhd` durations so a player shows the whole length. Apple's CMAF
/// stores 0 in the `moov`, and without this patch mpv stops after the first fragment.
pub fn patch_moov_duration(init: &mut InitSegment, duration_ms: i64) {
    if duration_ms <= 0 {
        return;
    }
    let Some(moov) = init.moov_mut() else { return };
    let Some(mvhd) = moov.mvhd_mut() else { return };
    let ts = if mvhd.timescale == 0 {
        1000
    } else {
        u64::from(mvhd.timescale)
    };
    let total = duration_ms as u64 * ts / 1000;
    mvhd.duration = total;
    for trak in moov.traks_mut() {
        if let Some(tkhd) = trak.tkhd_mut() {
            tkhd.duration = total;
        }
        if let Some(mdhd) = trak.mdia_mut().and_then(|m| m.mdhd_mut()) {
            mdhd.duration = duration_ms as u64 * u64::from(mdhd.timescale) / 1000;
        }
    }
}

/// `skipFragTfdtDelta`: the decode time `frag` covers, without changing it.
pub fn skip_frag_tfdt_delta(frag: &Fragment) -> u64 {
    let Some(traf) = frag.moof().and_then(|m| m.traf()) else {
        return 0;
    };
    let mut dur = 4096u32;
    if let Some(tfhd) = traf.tfhd()
        && tfhd.has_default_sample_duration()
        && tfhd.default_sample_duration > 0
    {
        dur = tfhd.default_sample_duration;
    }
    traf.truns().map(|t| t.duration(dur)).sum()
}

/// `patchAlacFragment`: sets `tfdt`, normalises `tfhd` and the run data offsets, and returns the decode time for the
/// next fragment. A no-op without a `moof` and `traf`.
///
/// It accumulates over ALL the runs: an ALAC `moof` carries 11. Using only the first run gives a 65536-sample step
/// instead of 659456, which made VLC report "Fragment sequence discontinuity" at about 28 s.
pub fn patch_alac_fragment(frag: &mut Fragment, mut accumulated_tfdt: u64) -> u64 {
    let Some(old_size) = frag.moof().filter(|m| m.traf().is_some()).map(|m| m.size()) else {
        return accumulated_tfdt;
    };
    {
        let traf = frag.moof_mut().and_then(|m| m.traf_mut()).expect("checked above");
        if let Some(t) = traf.tfdt_mut() {
            t.set_base_media_decode_time(accumulated_tfdt);
            t.version = 1;
        } else {
            // The Go loop adds the tfdt in front of EVERY run (an ISOBMFF file wants it before the first one). With one
            // run that is right; with Apple's 11 it repeats the box. Kept as it is.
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
    // Apple's CDN sometimes mutates TrackID and SampleDescriptionIndex in later fragments, which makes ffmpeg skip the
    // run.
    let mut dur = 4096u32;
    {
        let traf = frag.moof_mut().and_then(|m| m.traf_mut()).expect("checked above");
        if let Some(tfhd) = traf.tfhd_mut() {
            tfhd.track_id = 1;
            if tfhd.has_sample_description_index() {
                tfhd.sample_description_index = 1;
            }
            if tfhd.has_default_sample_duration() && tfhd.default_sample_duration > 0 {
                dur = tfhd.default_sample_duration;
            }
        }
    }
    let new_size = frag.moof().expect("checked above").size();
    let diff = new_size as i32 - old_size as i32;
    let traf = frag.moof_mut().and_then(|m| m.traf_mut()).expect("checked above");
    if diff != 0 {
        for t in traf.truns_mut() {
            if t.has_data_offset() {
                t.data_offset += diff;
            }
        }
    }
    for t in traf.truns() {
        accumulated_tfdt += t.duration(dur);
    }
    accumulated_tfdt
}

/// `patchAlacFragmentSeq`: also sets `mfhd.sequence_number`. Apple's fMP4 starts at 1 (legal) but VLC's demuxer counts
/// from 0 and reports a discontinuity on the first fragment otherwise.
pub fn patch_alac_fragment_seq(frag: &mut Fragment, seq: u32, accumulated_tfdt: u64) -> u64 {
    if let Some(mfhd) = frag.moof_mut().and_then(|m| m.mfhd_mut()) {
        mfhd.sequence_number = seq;
    }
    patch_alac_fragment(frag, accumulated_tfdt)
}

// ── sources ─────────────────────────────────────────────────────────────────────────────────

/// What a CBCS source needs from the outside.
#[derive(Clone)]
pub struct CbcsEnv {
    pub dialer: Arc<dyn CbcsDialer>,
    pub http: Arc<dyn HttpStream>,
}

/// `cbcsSource` and `cbcsSkipSource`: the encrypted file at `file_url` streamed out decrypted, fragment by fragment.
/// With `start_frag > 0` the first fragments are read and discarded and the decode time carried through them.
pub struct CbcsSource {
    env: CbcsEnv,
    adam_id: String,
    file_url: String,
    pub(crate) key_uris: Vec<String>,
    duration_ms: i64,
    /// The seek variant (`cbcsSkipSource`): it runs even when the seek lands in fragment 0.
    skip: bool,
    start_frag: usize,
    start_key: String,
    /// Refuse decrypted noise. Off only in tests whose fixtures carry random bytes instead of ALAC frames.
    pub(crate) frame_check: bool,
}

/// `CBCSSource`: production uses [`CbcsSeekableSource`]; tests use this to exercise the same streaming loop.
/// `duration_ms` patches `mvhd.duration` (0 leaves the `moov` unchanged).
pub fn cbcs_source(env: CbcsEnv, adam_id: &str, file_url: &str, key_uris: &[String], duration_ms: i64) -> CbcsSource {
    CbcsSource {
        env,
        adam_id: adam_id.to_owned(),
        file_url: file_url.to_owned(),
        key_uris: upstream_key_uris(key_uris),
        duration_ms,
        skip: false,
        start_frag: 0,
        start_key: String::new(),
        frame_check: true,
    }
}

impl Source for CbcsSource {
    /// Up to three attempts with a backoff of 1 s and 2 s, retrying the whole download and decrypt on any error, but
    /// only while nothing has reached `w`: a second init segment in an open response would be invalid fMP4.
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        self.stream_with(ctx, w, None, None)
    }

    fn as_resumable(&self) -> Option<&dyn ResumableSource> {
        Some(self)
    }
}

impl ResumableSource for CbcsSource {
    fn stream_resumable(
        &self,
        ctx: &Context,
        w: &mut dyn Write,
        from: Option<&ResumePoint>,
        progress: &mut dyn FnMut(&ResumePoint),
    ) -> Result<()> {
        self.stream_with(ctx, w, from, Some(progress))
    }
}

/// A fingerprint of the source file and its keys: the file's name without the query (whose tokens change from one playlist
/// fetch to the next) and the key list. A resume point made for one file is never applied to another.
pub(crate) fn fingerprint(file_url: &str, key_uris: &[String]) -> String {
    let path = file_url.split(['?', '#']).next().unwrap_or(file_url);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325; // FNV-1a
    for b in path
        .bytes()
        .chain(key_uris.iter().flat_map(|k| k.bytes().chain(std::iter::once(0))))
    {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

impl CbcsSource {
    /// [`Source::stream`] and [`ResumableSource::stream_resumable`]: the same attempts and retries, the same bytes. `from` takes
    /// the download up where an earlier one stopped; `progress` hears of each fragment once it is written.
    fn stream_with(
        &self,
        ctx: &Context,
        w: &mut dyn Write,
        from: Option<&ResumePoint>,
        mut progress: Option<&mut (dyn FnMut(&ResumePoint) + '_)>,
    ) -> Result<()> {
        let tr = Tracer::from_context(ctx);
        let mut tw = WriteTracker { w, wrote: 0 };
        let mut last: Option<anyhow::Error> = None;
        for attempt in 0..MAX_RETRIES {
            match self.stream_attempt(ctx, &mut tw, from, progress.as_deref_mut()) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    // A point for another file is refused outright: trying again would be refused again.
                    if e.downcast_ref::<ResumeRefused>().is_some() {
                        return Err(e);
                    }
                    if tw.wrote > 0 {
                        eprintln!(
                            "cbcs: attempt {} failed after {} bytes written, not retrying: {e}",
                            attempt + 1,
                            tw.wrote
                        );
                        return Err(e);
                    }
                    if attempt < MAX_RETRIES - 1 {
                        tr.record_retry();
                        let wait = Duration::from_secs(1 << attempt);
                        eprintln!("cbcs: attempt {} failed ({e}), retrying in {wait:?}…", attempt + 1);
                        ctx.sleep(wait)?;
                    }
                    last = Some(e);
                }
            }
        }
        Err(last.expect("at least one attempt ran"))
    }
}

impl CbcsSource {
    fn seek(&self) -> bool {
        self.skip
    }

    fn label(&self) -> &'static str {
        if self.seek() { "cbcs seek" } else { "cbcs" }
    }

    /// `streamAttempt` and `streamAttemptSkip`, which differ only in the skipped fragments and the key sends.
    fn stream_attempt(
        &self,
        ctx: &Context,
        w: &mut dyn Write,
        from: Option<&ResumePoint>,
        progress: Option<&mut (dyn FnMut(&ResumePoint) + '_)>,
    ) -> Result<()> {
        let label = self.label();
        let err = |what: &str, e: anyhow::Error| bad_apple_core::wrap(format!("{label}: {what}"), e);
        let tr = Tracer::from_context(ctx);
        tr.record_cbcs_download_start();
        let fp = fingerprint(&self.file_url, &self.key_uris);
        let (resp, init_body, source_len) = match from {
            None => {
                let resp = self
                    .env
                    .http
                    .get_stream(ctx, &self.file_url)
                    .map_err(|e| err("download", e))?;
                if resp.status != 200 {
                    return Err(anyhow!("{label}: download: HTTP {}", resp.status));
                }
                let len = resp.content_length.unwrap_or(0);
                (resp, None, len)
            }
            Some(p) => {
                if p.fingerprint != fp {
                    return Err(ResumeRefused(
                        "the file or its keys are not the ones the download was made for".into(),
                    )
                    .into());
                }
                // Two reads of the same file: the init segment (for what decrypting needs to know) and then everything from
                // the next fragment on.
                let init = self
                    .env
                    .http
                    .get_stream_range(ctx, &self.file_url, 0, Some(p.init_end.saturating_sub(1)))
                    .map_err(|e| err("download init", e))?;
                let rest = self
                    .env
                    .http
                    .get_stream_range(ctx, &self.file_url, p.source_offset, None)
                    .map_err(|e| err("download", e))?;
                if init.status != 206 || rest.status != 206 {
                    return Err(anyhow!("{label}: resume: HTTP {} and {}", init.status, rest.status));
                }
                // A file of another length is another file.
                if let Some(len) = rest.content_length
                    && p.source_len > 0
                    && len != p.source_len.saturating_sub(p.source_offset)
                {
                    return Err(ResumeRefused("the file has a different length now".into()).into());
                }
                (rest, Some(StallReader::new(init.body)), p.source_len)
            }
        };
        if !self.seek()
            && from.is_none()
            && let (Some(len), Some(sink)) = (resp.content_length, ctx.value::<HeaderSink>())
            && len > 0
        {
            (sink.0)("Content-Length", &len.to_string());
        }
        let stalled = StallReader::new(resp.body);

        tr.record_cbcs_dial_start();
        let conn = self.env.dialer.dial_cbcs(ctx).map_err(|e| err("dial", e))?;
        tr.record_cbcs_dial_connected();
        let mut dc = DrmConn::new(ctx, &self.env.dialer, conn);
        let r = self.run_fragments(
            ctx, &mut dc, stalled, init_body, w, &tr, from, source_len, &fp, progress,
        );
        dc.close();
        r
    }

    /// The fragment loop. `from` takes it up after fragment `from.fragments`: the init segment then comes from `init_body` (it
    /// is read for what decrypting needs but not written again), `body` starts at the next fragment, and the decode time and
    /// the output count carry on from the point. `progress` hears of every fragment once it is written and flushed.
    #[allow(clippy::too_many_arguments)]
    fn run_fragments(
        &self,
        ctx: &Context,
        dc: &mut DrmConn,
        body: StallReader,
        init_body: Option<StallReader>,
        w: &mut dyn Write,
        tr: &Tracer,
        from: Option<&ResumePoint>,
        source_len: u64,
        fp: &str,
        mut progress: Option<&mut (dyn FnMut(&ResumePoint) + '_)>,
    ) -> Result<()> {
        let label = self.label();
        let err = |what: String, e: anyhow::Error| bad_apple_core::wrap(format!("{label}: {what}"), e);
        let mut in_buf = BufReader::new(body);
        let mut out = BufWriter::new(w);

        let (mut init, mut offset, init_end) = match (init_body, from) {
            (Some(ib), Some(p)) => {
                let (init, _) = alac::read_init_segment(&mut BufReader::new(ib))
                    .map_err(|(e, _)| err("read init".into(), anyhow!("{e}")))?;
                (init, p.source_offset, p.init_end)
            }
            _ => {
                let (init, off) =
                    alac::read_init_segment(&mut in_buf).map_err(|(e, _)| err("read init".into(), anyhow!("{e}")))?;
                (init, off, off)
            }
        };
        let (tracks, terr) = alac::transform_init(&mut init);
        if let Some(e) = terr {
            return Err(err("transform init".into(), anyhow!("{e}")));
        }
        if let Err(e) = alac::sanitize_init(Some(&mut init)) {
            eprintln!("{label}: warning: sanitize init: {e}");
        }
        // Refuse noise: a key context that decrypts "successfully" to the wrong bytes must fail the fragment, not reach
        // the cache.
        let frame_check = if self.frame_check {
            alac::DecryptOptions::frame_check(alac::init_channel_count(&init))
        } else {
            alac::DecryptOptions::default()
        };
        patch_moov_duration(&mut init, self.duration_ms);
        let mut bytes = Vec::new();
        init.encode(&mut bytes)
            .map_err(|e| err("encode init".into(), anyhow!("{e}")))?;
        let mut out_bytes = bytes.len() as u64;
        if let Some(p) = from {
            // Already in the output: only what follows it is written now.
            out_bytes = p.out_bytes;
        } else {
            out.write_all(&bytes).map_err(|e| err("encode init".into(), e.into()))?;
            out.flush().map_err(|e| err("flush init".into(), e.into()))?;
        }

        // Seek: read and discard the leading fragments, keeping the decode time they cover. A resume carries the time it had.
        let mut accumulated_tfdt = from.map_or(0, |p| p.accumulated_tfdt);
        for i in 0..self.start_frag {
            let (frag, next) = alac::read_next_fragment(&mut in_buf, offset)
                .map_err(|(e, _)| err(format!("skip fragment {i}"), anyhow!("{e}")))?;
            let Some(frag) = frag else {
                return Err(anyhow!("cbcs seek: EOF before startFrag {} (at {i})", self.start_frag));
            };
            offset = next;
            accumulated_tfdt += skip_frag_tfdt_delta(&frag);
        }
        if self.seek() {
            send_key_handshake(dc.rw(), &self.adam_id, &self.start_key)?;
        }

        let mut armed = String::new(); // the key this attempt's connection holds; a new connection holds none
        let mut i = from.map_or(self.start_frag, |p| p.fragments as usize);
        if from.is_some() {
            // A new connection holds no key: it gets the one in force at the fragment the download takes up at.
            let key = effective_key_uri(&self.key_uris, i);
            if !key.is_empty() {
                send_key_handshake(dc.rw(), &self.adam_id, &key).map_err(|e| err(format!("key at resume {i}"), e))?;
                armed = key;
            }
        }
        loop {
            let (frag, next) = alac::read_next_fragment(&mut in_buf, offset)
                .map_err(|(e, _)| err(format!("read fragment {i}"), anyhow!("{e}")))?;
            let Some(mut frag) = frag else { break };
            offset = next;

            // A fresh connection has no key, so it gets a handshake for the key in force at `i`; otherwise only a key
            // change at `i` is sent.
            if dc.refresh_if_needed() {
                let key = effective_key_uri(&self.key_uris, i);
                send_key_handshake(dc.rw(), &self.adam_id, &key)
                    .map_err(|e| err(format!("key after proactive reconnect {i}"), e))?;
                armed = key;
            } else if self.seek() {
                self.send_seek_frag_key(i, dc.rw())?;
            } else {
                self.send_frag_key(i, dc.rw(), &mut armed);
            }

            // Snapshot the data before the in-place decrypt, to restore it if the connection fails.
            let backup = frag.mdat().map(|m| m.data.clone()).unwrap_or_default();
            if let Err(e) = alac::decrypt_fragment_with(&mut frag, &tracks, dc.rw(), frame_check) {
                eprintln!("{label}: decrypt fragment {i} failed ({e}), reconnecting DRM socket…");
                if let Some(old) = dc.conn.take() {
                    old.close();
                }
                // A cancelled context closes the pipe because the server side ended, which is not a transient error;
                // dialling then would open key contexts against a backend that is shutting down.
                ctx.check()?;
                let conn2 = self
                    .env
                    .dialer
                    .dial_cbcs(ctx)
                    .map_err(|e| err(format!("reconnect after fragment {i}"), e))?;
                dc.conn = None;
                dc.replace(conn2);
                if let Some(m) = frag.mdat_mut() {
                    m.data.copy_from_slice(&backup);
                }
                let key = effective_key_uri(&self.key_uris, i);
                send_key_handshake(dc.rw(), &self.adam_id, &key)
                    .map_err(|e| err(format!("key after reconnect {i}"), e))?;
                armed = key;
                if let Err(e2) = alac::decrypt_fragment_with(&mut frag, &tracks, dc.rw(), frame_check) {
                    return Err(err(format!("decrypt fragment {i} after reconnect"), anyhow!("{e2}")));
                }
                eprintln!("{label}: fragment {i} decrypted after reconnect");
            }
            // Patch the decode times only after decrypting: a longer `tfdt` changes the `moof` size, and the sample data
            // is located by the original offsets.
            accumulated_tfdt = if self.seek() {
                patch_alac_fragment(&mut frag, accumulated_tfdt)
            } else {
                patch_alac_fragment_seq(&mut frag, i as u32, accumulated_tfdt)
            };
            dc.record_use();
            let mut bytes = Vec::new();
            frag.encode(&mut bytes)
                .map_err(|e| err(format!("encode fragment {i}"), anyhow!("{e}")))?;
            out.write_all(&bytes)
                .map_err(|e| err(format!("encode fragment {i}"), e.into()))?;
            out.flush().map_err(|e| err(format!("flush fragment {i}"), e.into()))?;
            out_bytes += bytes.len() as u64;
            if let Some(p) = progress.as_deref_mut() {
                p(&ResumePoint {
                    fragments: (i + 1) as u64,
                    out_bytes,
                    source_offset: offset,
                    init_end,
                    accumulated_tfdt,
                    source_len,
                    fingerprint: fp.to_owned(),
                });
            }
            if i == self.start_frag {
                tr.record_playback_ready();
            }
            i += 1;
        }
        Ok(())
    }

    /// `sendFragKey`: the key URI for fragment `i`. Errors are ignored on purpose: a failure here shows up as a decrypt
    /// error on the next fragment.
    pub(crate) fn send_frag_key(&self, i: usize, rw: &mut BufConn, armed: &mut String) {
        if i >= self.key_uris.len() || self.key_uris[i].is_empty() {
            return;
        }
        let key = &self.key_uris[i];
        if key == armed {
            return;
        }
        if !armed.is_empty() {
            let _ = alac::switch_keys(rw);
        }
        let _ = alac::send_string(rw, key_adam_id(&self.adam_id, key));
        let _ = alac::send_string(rw, key);
        *armed = key.clone();
    }

    /// `sendSeekFragKey`: switches keys at fragment `i` when a new key URI appears in the kept region (the first kept
    /// fragment's key was sent up front).
    fn send_seek_frag_key(&self, i: usize, rw: &mut BufConn) -> Result<()> {
        if i <= self.start_frag || i >= self.key_uris.len() || self.key_uris[i].is_empty() {
            return Ok(());
        }
        alac::switch_keys(rw).map_err(|e| bad_apple_core::wrap(format!("cbcs seek: switch keys at {i}"), e.into()))?;
        alac::send_string(rw, key_adam_id(&self.adam_id, &self.key_uris[i]))
            .map_err(|e| bad_apple_core::wrap(format!("cbcs seek: send adamID {i}"), e.into()))?;
        alac::send_string(rw, &self.key_uris[i])
            .map_err(|e| bad_apple_core::wrap(format!("cbcs seek: send key {i}"), e.into()))?;
        Ok(())
    }
}

/// `CBCSSeekableSource`: the same file, seekable by segment: `source_from` returns a source that reads and discards
/// the fragments before the seek point, so no byte-range tricks are needed.
pub struct CbcsSeekableSource {
    env: CbcsEnv,
    adam_id: String,
    media: CbcsMedia,
    duration_ms: i64,
    /// As on [`CbcsSource`].
    pub(crate) frame_check: bool,
}

pub fn cbcs_seekable_source(env: CbcsEnv, adam_id: &str, media: &CbcsMedia, duration_ms: i64) -> CbcsSeekableSource {
    CbcsSeekableSource {
        env,
        adam_id: adam_id.to_owned(),
        media: media.clone(),
        duration_ms,
        frame_check: true,
    }
}

impl CbcsSeekableSource {
    fn plain(&self) -> CbcsSource {
        CbcsSource {
            env: self.env.clone(),
            adam_id: self.adam_id.clone(),
            file_url: self.media.file_url.clone(),
            key_uris: upstream_key_uris(&self.media.key_uris),
            duration_ms: self.duration_ms,
            skip: false,
            start_frag: 0,
            start_key: String::new(),
            frame_check: self.frame_check,
        }
    }
}

impl Source for CbcsSeekableSource {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        let r = self.plain().stream(ctx, w);
        if let Err(e) = &r {
            eprintln!("[cbcs] SeekableSource.Stream END: adamID={} err={e}", self.adam_id);
        }
        r
    }

    fn as_seekable(&self) -> Option<&dyn SeekableSource> {
        Some(self)
    }

    fn as_resumable(&self) -> Option<&dyn ResumableSource> {
        Some(self)
    }
}

impl ResumableSource for CbcsSeekableSource {
    fn stream_resumable(
        &self,
        ctx: &Context,
        w: &mut dyn Write,
        from: Option<&ResumePoint>,
        progress: &mut dyn FnMut(&ResumePoint),
    ) -> Result<()> {
        let r = self.plain().stream_resumable(ctx, w, from, progress);
        if let Err(e) = &r {
            eprintln!(
                "[cbcs] SeekableSource.StreamResumable END: adamID={} err={e}",
                self.adam_id
            );
        }
        r
    }
}

impl SeekableSource for CbcsSeekableSource {
    fn source_from(&self, start_sec: f64) -> (Arc<dyn Source>, f64) {
        let durs = &self.media.segment_durations;
        if start_sec <= 0.0 || durs.is_empty() {
            return (Arc::new(self.plain()), 0.0);
        }
        let mut acc = 0.0f64;
        let mut start_frag: Option<usize> = None;
        let mut actual_start = 0.0f64;
        for (i, d) in durs.iter().enumerate() {
            if acc + d > start_sec {
                start_frag = Some(i);
                actual_start = acc;
                break;
            }
            acc += d;
        }
        // Past the end: clamp to the last segment and report ITS start time.
        let start_frag = start_frag.unwrap_or_else(|| {
            actual_start = acc - durs[durs.len() - 1];
            durs.len() - 1
        });
        let keys = upstream_key_uris(&self.media.key_uris);
        let start_key = effective_key_uri(&keys, start_frag);
        let mut src = self.plain();
        src.key_uris = keys;
        src.skip = true;
        src.start_frag = start_frag;
        src.start_key = start_key;
        (Arc::new(src), actual_start)
    }
}
