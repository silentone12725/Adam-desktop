//! AAC-LC out of the plain fragmented MP4 the engine hands out for non-lossless songs and for the audio of music videos
//! (an `mp4a` sample entry with an `esds`, `moof`/`mdat` fragments, no encryption left), as a [`PcmSource`] for the
//! direct-output player: the same sink, clock and volume as the lossless path.
//!
//! The source may be an in-progress download (reads past what has arrived block until it does, and an aborted source's
//! error comes out as an I/O error), so fragments are discovered as they are needed and nothing assumes a known length.
//! Output is 16-bit: the decoder's floats are rounded to 16 bits and placed MSB-aligned in an `i32`.

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};

use bad_apple_alac::Trim;
use bad_apple_mp4::{Box as Mp4Box, Moof, TFHD_BASE_DATA_OFFSET_PRESENT};
use bad_apple_player::{PcmSource, SourceError, TrackFormat};
use symphonia_core::audio::{Audio, GenericAudioBufferRef};
use symphonia_core::codecs::audio::well_known::CODEC_ID_AAC;
use symphonia_core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia_core::packet::PacketRef;
use symphonia_core::units::{Duration, Timestamp};

/// Largest `moov` or `moof` read into memory.
const MAX_BOX_BYTES: u64 = 16 << 20;
/// Largest single packet.
const MAX_PACKET_BYTES: u32 = 1 << 20;
/// Decoded packets thrown away before a seek target: the MDCT overlaps neighbours, so decoding starts a little early.
const PREROLL_PACKETS: usize = 2;

#[derive(Debug)]
pub enum AacError {
    Io(io::Error),
    /// A valid MP4 that is not plain AAC (still encrypted, another codec, no track).
    NotAac(String),
    Malformed(String),
    Decode(String),
}

impl fmt::Display for AacError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AacError::Io(e) => write!(f, "source: {e}"),
            AacError::NotAac(m) => write!(f, "not plain AAC: {m}"),
            AacError::Malformed(m) => write!(f, "malformed file: {m}"),
            AacError::Decode(m) => write!(f, "decoding: {m}"),
        }
    }
}

impl std::error::Error for AacError {}

impl From<io::Error> for AacError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            AacError::Malformed("the data ends inside a box or sample".into())
        } else {
            AacError::Io(e)
        }
    }
}

impl From<bad_apple_mp4::Error> for AacError {
    fn from(e: bad_apple_mp4::Error) -> Self {
        AacError::Malformed(format!("mp4: {e}"))
    }
}

impl From<AacError> for SourceError {
    fn from(e: AacError) -> Self {
        SourceError(e.to_string())
    }
}

#[derive(Debug, Clone, Copy)]
struct Loc {
    offset: u64,
    size: u32,
    start: u64,
    frames: u32,
}

#[derive(Debug, Clone, Copy, Default)]
struct Trex {
    duration: u32,
    size: u32,
}

/// What the init segment says.
#[derive(Debug, Clone)]
pub struct AacInfo {
    pub track_id: u32,
    pub sample_rate: u32,
    pub channels: u16,
    /// The `AudioSpecificConfig` from the `esds`.
    pub config: Vec<u8>,
    pub trim: Trim,
}

/// An AAC stream: fragments are found as they are needed, packets decoded one at a time.
pub struct AacStream<R> {
    src: R,
    info: AacInfo,
    trex: Trex,
    packets: Vec<Loc>,
    frontier_pos: u64,
    frontier_time: Option<u64>,
    /// The first fragment's decode time when there is no edit list: a live stream starts wherever its clock is, and
    /// the timeline played starts at 0.
    origin: Option<u64>,
    next: usize,
    ended: bool,
    /// The in-process decoder (AAC-LC); `None` when the stream goes through ffmpeg ([`Ext`]).
    decoder: Option<symphonia_codec_aac::AacDecoder>,
    /// The stream's profile, for the ADTS headers of the ffmpeg path.
    asc: Asc,
    ext: Option<Ext>,
    /// The ffmpeg that decodes when the stream needs it.
    ffmpeg_bin: std::ffi::OsString,
    abort: Arc<ExtAbort>,
    /// Media frame below which output is dropped (a seek target), 0 otherwise.
    lo: u64,
    scratch: Vec<f32>,
}

/// What an `AudioSpecificConfig` says, for any object type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asc {
    /// The audio object type of the core (2 is LC); for SBR/PS signalled explicitly, the type inside.
    pub object: u8,
    /// The core's sampling rate (half the output rate for SBR).
    pub rate: u32,
    /// The core's channel configuration (1 mono ... 6, 7 = eight channels, 0 = in-band).
    pub channel_config: u8,
    /// Spectral band replication is signalled in the config (object type 5 or 29).
    pub sbr: bool,
    /// Parametric stereo is signalled (object type 29): a mono core plays as stereo.
    pub ps: bool,
    /// The output rate the config gives for SBR.
    pub ext_rate: Option<u32>,
}

impl Asc {
    /// Output channels: parametric stereo turns a mono core into two.
    pub fn channels(&self) -> Result<u16, AacError> {
        if self.ps {
            return Ok(2);
        }
        match self.channel_config {
            c @ 1..=6 => Ok(u16::from(c)),
            7 => Ok(8),
            c => Err(AacError::NotAac(format!("channel configuration {c}"))),
        }
    }
}

/// An AAC stream decoded by an `ffmpeg` child (HE-AAC and anything else the in-process decoder refuses): ADTS-wrapped packets
/// go in, 16-bit PCM comes out, a thread drains the output so neither pipe can fill and stall the other.
struct Ext {
    child: Arc<Mutex<Child>>,
    stdin: Option<ChildStdin>,
    rx: Receiver<Vec<u8>>,
    left: Vec<u8>,
    /// The media frame the next output frame is at.
    pos: u64,
    /// No more packets will be fed.
    fed_all: bool,
}

impl Drop for Ext {
    fn drop(&mut self) {
        self.stdin = None;
        let mut c = self.child.lock().unwrap_or_else(|e| e.into_inner());
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// Lets another thread stop a read that is waiting on ffmpeg: the child is killed, its pipes close and the blocked read or
/// write returns. Cloned out of the stream with [`AacStream::abort_handle`].
#[derive(Default)]
struct ExtAbort {
    stopped: AtomicBool,
    child: Mutex<Option<Arc<Mutex<Child>>>>,
}

impl ExtAbort {
    fn kill(&self) {
        if let Some(c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = c.lock().unwrap_or_else(|e| e.into_inner()).kill();
        }
    }
}

/// The ffmpeg to run: `$ADAM_FFMPEG`, else `ffmpeg` on the path.
fn ffmpeg_path() -> std::ffi::OsString {
    std::env::var_os("ADAM_FFMPEG")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "ffmpeg".into())
}

/// The seven-byte ADTS header for a raw AAC packet: `object` is the audio object type (2 is LC; the profile field holds one
/// less), `rate_index` the core's sampling index, `channel_config` the core's channel configuration.
/// `None` when the packet does not fit: the frame length field is 13 bits, so a payload is at most 8184 bytes.
pub fn adts_header(object: u8, rate_index: u8, channel_config: u8, payload: usize) -> Option<[u8; 7]> {
    let len = payload + 7;
    if len > 0x1fff {
        return None;
    }
    let profile = object.saturating_sub(1) & 3;
    Some([
        0xff,
        0xf1, // MPEG-4, layer 0, no CRC
        (profile << 6) | ((rate_index & 0xf) << 2) | ((channel_config >> 2) & 1),
        ((channel_config & 3) << 6) | ((len >> 11) & 3) as u8,
        ((len >> 3) & 0xff) as u8,
        (((len & 7) << 5) as u8) | 0x1f,
        0xfc,
    ])
}

/// The index of the packet to start decoding at for a seek to `target`: the one holding it, a little earlier for the codec's
/// overlap. `None` when the index does not reach the target yet.
pub fn seek_index(starts_and_frames: &[(u64, u32)], target: u64) -> usize {
    let j = starts_and_frames.partition_point(|(s, f)| s + u64::from(*f) <= target);
    j.saturating_sub(PREROLL_PACKETS)
}

impl<R: Read + Seek> AacStream<R> {
    /// A function that stops a read blocked on the ffmpeg decoder (no effect on the in-process one): call it from the thread
    /// that stops playback. After it the stream ends.
    pub fn abort_handle(&self) -> Arc<dyn Fn() + Send + Sync> {
        let a = self.abort.clone();
        Arc::new(move || {
            a.stopped.store(true, Ordering::SeqCst);
            a.kill();
        })
    }

    pub fn open(src: R) -> Result<Self, AacError> {
        Self::open_with(src, false)
    }

    /// Opens a stream that is decoded by ffmpeg even when it is plain LC (tests and diagnostics).
    pub fn open_external(src: R) -> Result<Self, AacError> {
        Self::open_with(src, true)
    }

    fn open_with(mut src: R, force_ext: bool) -> Result<Self, AacError> {
        let mut pos = 0u64;
        let (moov_bytes, after) = loop {
            let Some((name, size)) = read_head(&mut src, pos)? else {
                return Err(AacError::Malformed("no moov box".into()));
            };
            let size = size.ok_or_else(|| AacError::Malformed("open-ended box before moov".into()))?;
            match &name {
                b"moov" => {
                    if size > MAX_BOX_BYTES {
                        return Err(AacError::Malformed("moov is too large".into()));
                    }
                    break (read_box_bytes(&mut src, pos, size)?, pos + size);
                }
                b"moof" => return Err(AacError::Malformed("fragment data before moov".into())),
                _ => {
                    pos = pos
                        .checked_add(size)
                        .ok_or_else(|| AacError::Malformed("overflow".into()))?
                }
            }
        };
        let moov = match bad_apple_mp4::decode_box(0, &mut io::Cursor::new(moov_bytes.clone()))? {
            Mp4Box::Moov(m) => m,
            _ => return Err(AacError::Malformed("moov did not decode as a moov".into())),
        };
        let movie_timescale = moov.mvhd().map_or(0, |m| m.timescale);
        let mut other = None;
        for trak in moov.traks() {
            let Some(tkhd) = trak.tkhd() else { continue };
            let Some(mdia) = trak.mdia() else { continue };
            let Some(timescale) = mdia.mdhd().map(|m| m.timescale) else {
                continue;
            };
            let Some(entry) = mdia
                .minf()
                .and_then(|m| m.stbl())
                .and_then(|s| s.stsd())
                .and_then(|s| s.children.first())
            else {
                continue;
            };
            let name = match entry {
                Mp4Box::Audio(a) => a.name.to_string(),
                Mp4Box::Unknown(u) => u.name.to_string(),
                other => other.typ().to_string(),
            };
            if name != "mp4a" {
                other.get_or_insert(name);
                continue;
            }
            let config =
                find_asc(&moov_bytes).ok_or_else(|| AacError::Malformed("no esds with a decoder config".into()))?;
            let asc = parse_asc_any(&config)?;
            let channels = asc.channels()?;
            let sample_rate = if timescale >= 8000 {
                timescale
            } else {
                asc.ext_rate.unwrap_or(asc.rate)
            };
            // HE-AAC (explicit, or implicit: the container runs at twice the core's rate) and the object types other than LC
            // are decoded by ffmpeg; plain LC stays in process.
            let external = force_ext || asc.object != 2 || asc.sbr || timescale >= 2 * asc.rate;
            let trim = trak
                .children
                .iter()
                .find_map(|b| match b {
                    Mp4Box::Edts(e) => e.children.iter().find_map(|c| match c {
                        Mp4Box::Elst(l) => Some(l),
                        _ => None,
                    }),
                    _ => None,
                })
                .map_or(Trim::NONE, |l| Trim::from_elst(l, movie_timescale, timescale));
            let trex = moov
                .mvex()
                .and_then(|m| m.get_trex(tkhd.track_id))
                .map(|t| Trex {
                    duration: t.default_sample_duration,
                    size: t.default_sample_size,
                })
                .unwrap_or_default();
            let decoder = if external {
                None
            } else {
                let mut params = AudioCodecParameters::new();
                params
                    .for_codec(CODEC_ID_AAC)
                    .with_sample_rate(sample_rate)
                    .with_extra_data(config.clone().into_boxed_slice());
                Some(
                    symphonia_codec_aac::AacDecoder::try_new(&params, &AudioDecoderOptions::default())
                        .map_err(|e| AacError::NotAac(e.to_string()))?,
                )
            };
            return Ok(AacStream {
                src,
                info: AacInfo {
                    track_id: tkhd.track_id,
                    sample_rate,
                    channels,
                    config,
                    trim,
                },
                trex,
                packets: Vec::new(),
                frontier_pos: after,
                frontier_time: None,
                origin: None,
                next: 0,
                ended: false,
                decoder,
                asc,
                ext: None,
                ffmpeg_bin: ffmpeg_path(),
                abort: Arc::new(ExtAbort::default()),
                lo: 0,
                scratch: Vec::new(),
            });
        }
        Err(AacError::NotAac(match other {
            Some(n) => format!("sample entry {n:?}"),
            None => "no track".into(),
        }))
    }

    pub fn info(&self) -> &AacInfo {
        &self.info
    }

    /// Finds the next fragment of this track and appends its packets. `false` at the end of the file.
    fn discover(&mut self) -> Result<bool, AacError> {
        let mut pos = self.frontier_pos;
        loop {
            let Some((name, size)) = read_head(&mut self.src, pos)? else {
                self.frontier_pos = pos;
                return Ok(false);
            };
            let Some(size) = size else {
                self.frontier_pos = pos;
                return if &name == b"mdat" {
                    Ok(false)
                } else {
                    Err(AacError::Malformed("open-ended box".into()))
                };
            };
            if &name == b"moof" {
                if size > MAX_BOX_BYTES {
                    return Err(AacError::Malformed("moof is too large".into()));
                }
                let bytes = read_box_bytes(&mut self.src, pos, size)?;
                let Mp4Box::Moof(moof) = bad_apple_mp4::decode_box(pos, &mut io::Cursor::new(bytes))? else {
                    return Err(AacError::Malformed("moof did not decode as a moof".into()));
                };
                let from = self.packets.len();
                let end = parse_moof(
                    &moof,
                    pos,
                    self.info.track_id,
                    self.trex,
                    self.frontier_time,
                    (&mut self.origin, self.info.trim == Trim::NONE),
                    &mut self.packets,
                )?;
                self.frontier_pos = pos + size;
                if let Some(end) = end {
                    self.frontier_time = Some(end);
                    return Ok(true);
                }
                debug_assert_eq!(from, self.packets.len());
                pos += size;
            } else {
                pos = pos
                    .checked_add(size)
                    .ok_or_else(|| AacError::Malformed("overflow".into()))?;
            }
        }
    }

    fn packet(&mut self, i: usize) -> Result<Option<Loc>, AacError> {
        while i >= self.packets.len() {
            if !self.discover()? {
                return Ok(None);
            }
        }
        Ok(Some(self.packets[i]))
    }

    /// Decodes packet `i` into `scratch`; returns the frames and the media frame it starts at.
    fn decode(&mut self, loc: Loc) -> Result<usize, AacError> {
        self.src.seek(SeekFrom::Start(loc.offset))?;
        let mut data = vec![0u8; loc.size as usize];
        self.src.read_exact(&mut data)?;
        let channels = usize::from(self.info.channels);
        let Some(dec) = self.decoder.as_mut() else {
            return Err(AacError::Decode("no in-process decoder".into()));
        };
        let scratch = &mut self.scratch;
        let r = catch_unwind(AssertUnwindSafe(|| {
            let pkt = PacketRef::new(0, Timestamp::ZERO, Duration::ZERO, &data);
            match dec.decode_ref(&pkt) {
                Ok(GenericAudioBufferRef::F32(buf)) => {
                    let frames = buf.frames();
                    if buf.num_planes() != channels {
                        return Err(AacError::Decode(format!(
                            "decoded {} planes, expected {channels}",
                            buf.num_planes()
                        )));
                    }
                    scratch.resize(frames * channels, 0.0);
                    buf.copy_to_slice_interleaved(&mut scratch[..]);
                    Ok(frames)
                }
                Ok(_) => Err(AacError::Decode(
                    "decoder produced a sample format other than f32".into(),
                )),
                Err(e) => Err(AacError::Decode(e.to_string())),
            }
        }));
        r.unwrap_or_else(|_| Err(AacError::Decode("the decoder panicked".into())))
    }
}

impl<R: Read + Seek> AacStream<R> {
    /// Starts ffmpeg for the stream at packet `self.next`.
    fn start_ext(&mut self) -> Result<(), AacError> {
        let first = self.packet(self.next)?;
        let pos = first.map_or(0, |l| l.start);
        let mut child = Command::new(&self.ffmpeg_bin)
            .args(["-v", "error", "-nostdin", "-f", "aac", "-i", "pipe:0", "-f", "s16le", "-ac"])
            .arg(self.info.channels.to_string())
            .arg("-ar")
            .arg(self.info.sample_rate.to_string())
            .arg("pipe:1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                AacError::NotAac(format!(
                    "this stream (HE-AAC or another profile) needs ffmpeg to decode, which could not be started: {e} (set ADAM_FFMPEG)"
                ))
            })?;
        let stdin = child.stdin.take();
        let mut out = child
            .stdout
            .take()
            .ok_or_else(|| AacError::Decode("no ffmpeg output".into()))?;
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("adam-aac-ffmpeg".into())
            .spawn(move || {
                let mut b = vec![0u8; 16 * 1024];
                while let Ok(n) = out.read(&mut b) {
                    if n == 0 || tx.send(b[..n].to_vec()).is_err() {
                        break;
                    }
                }
            })
            .map_err(AacError::Io)?;
        let child = Arc::new(Mutex::new(child));
        {
            let mut g = self.abort.child.lock().unwrap_or_else(|e| e.into_inner());
            *g = Some(child.clone());
        }
        if self.abort.stopped.load(Ordering::SeqCst) {
            self.abort.kill();
        }
        self.ext = Some(Ext {
            child,
            stdin,
            rx,
            left: Vec::new(),
            pos,
            fed_all: false,
        });
        Ok(())
    }

    /// Feeds the next packet to ffmpeg; `false` when there are no more (its input is then closed).
    fn feed_ext(&mut self) -> Result<bool, AacError> {
        let trim = self.info.trim;
        let loc = match self.packet(self.next)? {
            Some(l) if !trim.is_past(l.start) => l,
            _ => {
                if let Some(e) = self.ext.as_mut() {
                    e.stdin = None;
                    e.fed_all = true;
                }
                return Ok(false);
            }
        };
        self.next += 1;
        self.src.seek(SeekFrom::Start(loc.offset))?;
        let mut data = vec![0u8; loc.size as usize];
        self.src.read_exact(&mut data)?;
        let rate_index = RATES.iter().position(|r| *r == self.asc.rate).unwrap_or(4) as u8;
        let Some(head) = adts_header(self.asc.object, rate_index, self.asc.channel_config, data.len()) else {
            return Err(AacError::Decode(format!(
                "a {}-byte packet does not fit an ADTS frame (at most 8184)",
                data.len()
            )));
        };
        let mut framed = head.to_vec();
        framed.extend_from_slice(&data);
        if let Some(e) = self.ext.as_mut()
            && let Some(w) = e.stdin.as_mut()
            && w.write_all(&framed).is_err()
        {
            // ffmpeg went away: what it already made is still read, then the stream ends.
            e.stdin = None;
            e.fed_all = true;
        }
        Ok(true)
    }

    fn read_block_ext(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, AacError> {
        if self.ended {
            return Ok(None);
        }
        if self.ext.is_none() {
            self.start_ext()?;
        }
        let trim = self.info.trim;
        let channels = usize::from(self.info.channels);
        let frame_bytes = channels * 2;
        loop {
            let e = self.ext.as_mut().expect("started");
            if e.left.len() >= frame_bytes {
                let n = (e.left.len() / frame_bytes).min(4096);
                let start = e.pos;
                let bytes: Vec<u8> = e.left.drain(..n * frame_bytes).collect();
                e.pos += n as u64;
                let keep = trim.keep(start, n, self.lo);
                if keep.is_empty() {
                    continue;
                }
                out.extend(
                    bytes[keep.start * frame_bytes..keep.end * frame_bytes]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| i32::from(i16::from_le_bytes([b[0], b[1]])) << 16),
                );
                return Ok(Some((start + keep.start as u64 - trim.start, keep.len())));
            }
            match e.rx.try_recv() {
                Ok(c) => {
                    e.left.extend_from_slice(&c);
                    continue;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return self.ext_finished(),
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            if !e.fed_all {
                self.feed_ext()?;
            }
            let e = self.ext.as_mut().expect("started");
            // Waiting for output: a little while after feeding, as long as it takes once everything is in.
            let wait = if e.fed_all {
                std::time::Duration::from_secs(10)
            } else {
                std::time::Duration::from_millis(3)
            };
            match e.rx.recv_timeout(wait) {
                Ok(c) => e.left.extend_from_slice(&c),
                Err(RecvTimeoutError::Timeout) if !e.fed_all => {}
                Err(RecvTimeoutError::Timeout) => {
                    self.ended = true;
                    return Err(AacError::Decode("ffmpeg stopped answering".into()));
                }
                Err(RecvTimeoutError::Disconnected) => return self.ext_finished(),
            }
        }
    }

    /// ffmpeg's output has closed: a clean end when it was told to stop or finished the stream, an error when it died first.
    fn ext_finished(&mut self) -> Result<Option<(u64, usize)>, AacError> {
        self.ended = true;
        if self.abort.stopped.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let e = self.ext.as_mut().expect("started");
        let status = e.child.lock().unwrap_or_else(|x| x.into_inner()).wait();
        match status {
            Ok(s) if s.success() && e.fed_all => Ok(None),
            Ok(s) => Err(AacError::Decode(format!(
                "ffmpeg stopped before the end of the stream ({s})"
            ))),
            Err(x) => Err(AacError::Decode(format!("ffmpeg: {x}"))),
        }
    }
}

/// Rounds a float sample to 16 bits and places it MSB-aligned.
fn to_i32(s: f32) -> i32 {
    let v = (s * 32768.0).round().clamp(-32768.0, 32767.0) as i32;
    v << 16
}

impl<R: Read + Seek + Send> PcmSource for AacStream<R> {
    fn format(&self) -> TrackFormat {
        TrackFormat {
            rate: self.info.sample_rate,
            channels: self.info.channels,
            bits: 16,
            total_frames: self.info.trim.frames(),
        }
    }

    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        if self.decoder.is_none() {
            return Ok(self.read_block_ext(out)?);
        }
        let trim = self.info.trim;
        let channels = usize::from(self.info.channels);
        loop {
            if self.ended {
                return Ok(None);
            }
            let Some(loc) = self.packet(self.next)? else {
                self.ended = true;
                return Ok(None);
            };
            self.next += 1;
            if trim.is_past(loc.start) {
                self.ended = true;
                return Ok(None);
            }
            let frames = self.decode(loc)?;
            // A packet may decode to a different count than the container's duration (HE-AAC doubles it); trust the decoder.
            let frames = frames.min(loc.frames.max(1024) as usize * 2);
            let keep = trim.keep(loc.start, frames, self.lo);
            if keep.is_empty() {
                continue;
            }
            out.extend(
                self.scratch[keep.start * channels..keep.end * channels]
                    .iter()
                    .map(|s| to_i32(*s)),
            );
            return Ok(Some((loc.start + keep.start as u64 - trim.start, keep.len())));
        }
    }

    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        let trim = self.info.trim;
        let target = trim.start.saturating_add(frame);
        self.ended = false;
        if let Some(d) = self.decoder.as_mut() {
            d.reset();
        }
        self.ext = None;
        if trim.end.is_some_and(|e| target >= e) {
            self.ended = true;
            return Ok(());
        }
        // Extend the index until it covers the target or the file ends.
        loop {
            if self
                .packets
                .last()
                .is_some_and(|l| target < l.start + u64::from(l.frames))
            {
                break;
            }
            if !self.discover()? {
                self.ended = true;
                return Ok(());
            }
        }
        let spans: Vec<(u64, u32)> = self.packets.iter().map(|p| (p.start, p.frames)).collect();
        self.next = seek_index(&spans, target);
        self.lo = target;
        Ok(())
    }
}

fn parse_moof(
    moof: &Moof,
    moof_offset: u64,
    track_id: u32,
    trex: Trex,
    expected: Option<u64>,
    (origin, use_origin): (&mut Option<u64>, bool),
    out: &mut Vec<Loc>,
) -> Result<Option<u64>, AacError> {
    let mut seen = false;
    let mut time = expected;
    for traf in moof.trafs() {
        let tfhd = traf
            .tfhd()
            .ok_or_else(|| AacError::Malformed("traf without tfhd".into()))?;
        if tfhd.track_id != track_id {
            continue;
        }
        seen = true;
        // The timeline is the packets' own durations laid end to end: a fragment's decode time says where the first one
        // starts, and later ones follow on (a live stream's segments, or repeated decode times, never leave a hole).
        if time.is_none()
            && let Some(tfdt) = traf.tfdt()
        {
            let t = tfdt.base_media_decode_time();
            if use_origin {
                time = Some(t - *origin.get_or_insert(t));
            } else {
                time = Some(t);
            }
        }
        let mut t = time.ok_or_else(|| AacError::Malformed("first fragment has no tfdt".into()))?;
        let base = if tfhd.flags & TFHD_BASE_DATA_OFFSET_PRESENT != 0 {
            tfhd.base_data_offset
        } else {
            moof_offset
        };
        let mut cursor = base;
        for trun in traf.truns() {
            if trun.has_data_offset() {
                cursor = base
                    .checked_add_signed(i64::from(trun.data_offset))
                    .ok_or_else(|| AacError::Malformed("data offset out of range".into()))?;
            }
            for s in &trun.samples {
                let dur = if trun.has_sample_duration() {
                    s.dur
                } else if tfhd.has_default_sample_duration() {
                    tfhd.default_sample_duration
                } else if trex.duration != 0 {
                    trex.duration
                } else {
                    return Err(AacError::Malformed("sample has no duration".into()));
                };
                let size = if trun.has_sample_size() {
                    s.size
                } else if tfhd.has_default_sample_size() {
                    tfhd.default_sample_size
                } else if trex.size != 0 {
                    trex.size
                } else {
                    return Err(AacError::Malformed("sample has no size".into()));
                };
                if dur == 0 || size == 0 || size > MAX_PACKET_BYTES {
                    return Err(AacError::Malformed(format!("sample of {size} bytes, {dur} frames")));
                }
                out.push(Loc {
                    offset: cursor,
                    size,
                    start: t,
                    frames: dur,
                });
                cursor += u64::from(size);
                t += u64::from(dur);
            }
        }
        time = Some(t);
    }
    Ok(if seen { time } else { None })
}

/// `(size, name)` of the box at `pos`; `None` at the end of the source. A size of `None` means "to the end of the file".
type Head = ([u8; 4], Option<u64>);

fn read_head<R: Read + Seek>(src: &mut R, pos: u64) -> Result<Option<Head>, AacError> {
    src.seek(SeekFrom::Start(pos))?;
    let mut b = [0u8; 8];
    let mut n = 0;
    while n < 8 {
        match src.read(&mut b[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(AacError::Io(e)),
        }
    }
    if n == 0 {
        return Ok(None);
    }
    if n < 8 {
        return Err(AacError::Malformed("the data ends inside a box header".into()));
    }
    let size32 = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    let name = [b[4], b[5], b[6], b[7]];
    let (size, hdr) = match size32 {
        0 => (None, 8),
        1 => {
            let mut big = [0u8; 8];
            src.read_exact(&mut big)?;
            (Some(u64::from_be_bytes(big)), 16)
        }
        n => (Some(u64::from(n)), 8),
    };
    if size.is_some_and(|s| s < hdr) {
        return Err(AacError::Malformed("box smaller than its header".into()));
    }
    Ok(Some((name, size)))
}

fn read_box_bytes<R: Read + Seek>(src: &mut R, pos: u64, size: u64) -> Result<Vec<u8>, AacError> {
    if size > MAX_BOX_BYTES {
        return Err(AacError::Malformed("box is too large".into()));
    }
    src.seek(SeekFrom::Start(pos))?;
    let mut v = vec![0u8; size as usize];
    src.read_exact(&mut v)?;
    Ok(v)
}

/// The `DecoderSpecificInfo` (the `AudioSpecificConfig`) of the first `esds` in `moov`.
fn find_asc(moov: &[u8]) -> Option<Vec<u8>> {
    let at = moov.windows(4).position(|w| w == b"esds")?;
    // version and flags, then the descriptors
    let body = moov.get(at + 4 + 4..)?;
    descriptor_asc(body)
}

/// Walks MPEG-4 descriptors: `ES_Descriptor` (3) holds `DecoderConfigDescriptor` (4), which holds the config (5).
fn descriptor_asc(mut d: &[u8]) -> Option<Vec<u8>> {
    while d.len() >= 2 {
        let tag = d[0];
        let (len, used) = varlen(&d[1..])?;
        let body = d.get(1 + used..1 + used + len)?;
        match tag {
            3 => {
                // ES_ID (2), flags (1), then optional fields the flags announce
                let flags = *body.get(2)?;
                let mut off = 3;
                if flags & 0x80 != 0 {
                    off += 2;
                }
                if flags & 0x40 != 0 {
                    off += 1 + usize::from(*body.get(off)?);
                }
                if flags & 0x20 != 0 {
                    off += 2;
                }
                if let Some(v) = descriptor_asc(body.get(off..)?) {
                    return Some(v);
                }
            }
            // objectTypeIndication, streamType, bufferSizeDB (3), maxBitrate, avgBitrate, then more descriptors
            4 => {
                if let Some(v) = descriptor_asc(body.get(13..)?) {
                    return Some(v);
                }
            }
            5 => return Some(body.to_vec()),
            _ => {}
        }
        d = &d[1 + used + len..];
    }
    None
}

fn varlen(b: &[u8]) -> Option<(usize, usize)> {
    let mut v = 0usize;
    for (i, &x) in b.iter().take(4).enumerate() {
        v = (v << 7) | usize::from(x & 0x7f);
        if x & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

const RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000, 7_350,
];

fn read_bits(bits: &[u8], at: &mut usize, n: usize) -> Option<u32> {
    let mut v = 0u32;
    for _ in 0..n {
        let byte = *bits.get(*at / 8)?;
        v = (v << 1) | u32::from((byte >> (7 - *at % 8)) & 1);
        *at += 1;
    }
    Some(v)
}

fn read_rate(bits: &[u8], at: &mut usize) -> Option<u32> {
    let idx = read_bits(bits, at, 4)?;
    if idx == 15 {
        return read_bits(bits, at, 24);
    }
    RATES.get(idx as usize).copied()
}

/// Reads an `AudioSpecificConfig` of any object type: AAC-LC, SBR (5) and parametric stereo (29) signalled explicitly, and
/// the others by their type. Implicit SBR is not in the config; the container's rate shows it.
pub fn parse_asc_any(asc: &[u8]) -> Result<Asc, AacError> {
    let short = || AacError::Malformed("AudioSpecificConfig is too short".into());
    if asc.len() < 2 {
        return Err(AacError::Malformed(
            "AudioSpecificConfig is shorter than two bytes".into(),
        ));
    }
    let mut at = 0;
    let mut object = read_bits(asc, &mut at, 5).ok_or_else(short)?;
    if object == 31 {
        object = 32 + read_bits(asc, &mut at, 6).ok_or_else(short)?;
    }
    let rate = read_rate(asc, &mut at).ok_or_else(|| AacError::Malformed("sampling index out of range".into()))?;
    let channel_config = read_bits(asc, &mut at, 4).ok_or_else(short)? as u8;
    let (mut sbr, mut ps, mut ext_rate) = (false, false, None);
    if object == 5 || object == 29 {
        sbr = true;
        ps = object == 29;
        ext_rate = Some(
            read_rate(asc, &mut at)
                .ok_or_else(|| AacError::Malformed("extension sampling index out of range".into()))?,
        );
        object = read_bits(asc, &mut at, 5).ok_or_else(short)?;
        if object == 31 {
            object = 32 + read_bits(asc, &mut at, 6).ok_or_else(short)?;
        }
    }
    Ok(Asc {
        object: object as u8,
        rate,
        channel_config,
        sbr,
        ps,
        ext_rate,
    })
}

/// `(sample rate, channels)` from an `AudioSpecificConfig` that is AAC-LC.
#[cfg(test)]
fn parse_asc(asc: &[u8]) -> Result<(u32, u16), AacError> {
    if asc.len() < 2 {
        return Err(AacError::Malformed(
            "AudioSpecificConfig is shorter than two bytes".into(),
        ));
    }
    let bits = u16::from_be_bytes([asc[0], asc[1]]);
    let object = bits >> 11;
    if object != 2 {
        return Err(AacError::NotAac(format!(
            "audio object type {object}, only AAC-LC is decoded"
        )));
    }
    let idx = usize::from((bits >> 7) & 0xf);
    let rate = *RATES
        .get(idx)
        .ok_or_else(|| AacError::Malformed("sampling index out of range".into()))?;
    let cfg = (bits >> 3) & 0xf;
    let channels = match cfg {
        1..=6 => cfg,
        7 => 8,
        _ => return Err(AacError::NotAac(format!("channel configuration {cfg}"))),
    };
    Ok((rate, channels))
}

#[cfg(test)]
mod tests;
