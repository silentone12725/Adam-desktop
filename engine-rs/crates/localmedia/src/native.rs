//! Sound decoded in-process (Symphonia): nothing to install, sample-exact for lossless files.

use std::fs::File;
use std::path::{Path, PathBuf};

use bad_apple_player::{PcmSource, SourceError, TrackFormat};
use symphonia::core::codecs::audio::well_known::{CODEC_ID_AAC, CODEC_ID_ALAC};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase};

use crate::mp4gap;

/// Opens the container. A file is opened again to seek back once its end has been met: Symphonia's MP4 reader does not
/// recover from it.
fn open_reader(path: &Path) -> Result<Box<dyn FormatReader>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| format!("not a file the native reader knows: {e}"))
}

pub struct NativeSource {
    path: PathBuf,
    /// The reader has met the end, or failed to seek.
    spent: bool,
    /// AAC at a low rate: likely HE-AAC, whose upper half the decoder cannot rebuild.
    pub(crate) half_band: bool,
    /// The file states a sample depth: it is a lossless one.
    pub(crate) lossless: bool,
    /// The decoded frame the sound ends at, when the file says.
    end: u64,
    /// Frames decoded and dropped before a seek target.
    preroll: u64,
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    time_base: TimeBase,
    format: TrackFormat,
    /// The file frame that is this source's frame 0.
    origin: u64,
    /// The file frame output begins at; what decodes before it is dropped.
    from: u64,
    /// The file frame of the next decoded sample, once a packet has said where the reader is.
    cursor: Option<u64>,
    /// The reader was moved into the middle: its decoder has to warm up again.
    moved: bool,
    scratch: Vec<i32>,
}

impl NativeSource {
    pub fn open(path: &Path, start_us: i64) -> Result<NativeSource, String> {
        let reader = open_reader(path)?;
        if reader.tracks().iter().any(|t| t.track_type() == Some(TrackType::Video)) {
            return Err("the file has a picture".into());
        }
        let track = reader.default_track(TrackType::Audio).ok_or("no sound stream")?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or("no sound stream")?;
        let rate = params.sample_rate.ok_or("the file does not say its rate")?;
        let channels = params
            .channels
            .as_ref()
            .map(|c| c.count())
            .ok_or("the file does not say its channels")?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(|e| format!("no native decoder: {e}"))?;
        let time_base = track
            .time_base
            .or_else(|| TimeBase::try_new(1, rate))
            .ok_or("no time base")?;
        // For ALAC only the decoder's configuration is right (MP4 says nothing of the depth, CAF something else): byte 5 of
        // it, after the two wrapper atoms a CAF file may keep around it.
        let stated = match (params.codec, params.extra_data.as_deref()) {
            (CODEC_ID_ALAC, Some(c)) => {
                let at = if c.get(4..8) == Some(b"frma".as_slice()) { 24 } else { 0 };
                c.get(at + 5).map(|&b| u32::from(b))
            }
            _ => params.bits_per_sample,
        };
        // Lossy decoders work in floats and have no depth of their own: 16 bits.
        let bits = stated.filter(|&b| b > 0).map_or(16, |b| b.min(32) as u8);
        let mp4 = reader.format_info().short_name == "isomp4";
        let gap = if mp4 { mp4gap::read(path, rate) } else { None };
        let head = gap.map_or(0, |g| g.head);
        let end = gap.and_then(|g| g.length).map_or(u64::MAX, |n| head.saturating_add(n));
        let start = (u128::from(start_us.max(0) as u64) * u128::from(rate) / 1_000_000) as u64;
        let total = track
            .num_frames
            .map(|n| n.min(end).saturating_sub(head.saturating_add(start)));
        let id = track.id;
        let half_band = params.codec == CODEC_ID_AAC && rate <= 24_000;
        let mut s = NativeSource {
            path: path.to_owned(),
            spent: false,
            half_band,
            lossless: stated.is_some_and(|b| b > 0),
            end,
            preroll: if stated.is_some_and(|b| b > 0) { 0 } else { 4096 },
            reader,
            decoder,
            track: id,
            time_base,
            format: TrackFormat {
                rate,
                channels: channels as u16,
                bits,
                total_frames: total,
            },
            // Positions inside this source count decoded frames; the delay is before frame 0.
            origin: head.saturating_add(start),
            from: head.saturating_add(start),
            cursor: None,
            moved: false,
            scratch: Vec::new(),
        };
        if start > 0 {
            s.seek_file(s.origin).map_err(|e| e.0)?;
        }
        Ok(s)
    }

    /// Positions at file frame `frame`.
    fn seek_file(&mut self, frame: u64) -> Result<(), SourceError> {
        self.from = frame;
        self.cursor = None;
        self.decoder.reset();
        if self.spent {
            self.reader = open_reader(&self.path).map_err(SourceError)?;
            self.spent = false;
        }
        // A lossy decoder needs some packets before its output is right again: start earlier and drop them.
        let early = frame.saturating_sub(self.preroll);
        self.moved = early > 0;
        let ns = u128::from(early) * 1_000_000_000 / u128::from(self.format.rate);
        let time = Time::from_nanos(i64::try_from(ns).unwrap_or(i64::MAX));
        let to = SeekTo::Time {
            time,
            track_id: Some(self.track),
        };
        match self.reader.seek(SeekMode::Accurate, to) {
            Ok(_) => Ok(()),
            // Past the end: the next read finds nothing.
            Err(Error::SeekError(_)) | Err(Error::IoError(_)) => {
                self.from = u64::MAX;
                self.spent = true;
                Ok(())
            }
            Err(e) => Err(SourceError(format!("seeking: {e}"))),
        }
    }
}

impl PcmSource for NativeSource {
    fn format(&self) -> TrackFormat {
        self.format
    }

    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        let channels = usize::from(self.format.channels);
        loop {
            if self.from == u64::MAX {
                return Ok(None);
            }
            let packet = match self.reader.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => {
                    self.spent = true;
                    return Ok(None);
                }
                Err(e) => return Err(SourceError(format!("reading: {e}"))),
            };
            if packet.track_id != self.track {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(d) => d,
                // A damaged packet: skip it, as players do.
                Err(Error::DecodeError(_)) => continue,
                Err(e) => return Err(SourceError(format!("decoding: {e}"))),
            };
            self.scratch.clear();
            decoded.copy_to_vec_interleaved(&mut self.scratch);
            // Vorbis gives nothing for the first packet after a jump; its time is not where the sound starts.
            if self.scratch.is_empty() && self.moved && self.cursor.is_none() {
                continue;
            }
            let at = *self.cursor.get_or_insert_with(|| {
                let ns = self
                    .time_base
                    .calc_time(packet.pts)
                    .map_or(0, |t| t.as_nanos().max(0) as u128);
                ((ns * u128::from(self.format.rate) + 500_000_000) / 1_000_000_000) as u64
            });
            // Encoder padding the container marks.
            let frames = self.scratch.len() / channels;
            if at >= self.end {
                return Ok(None);
            }
            let head = (packet.trim_start.get() as usize).min(frames);
            let tail = (packet.trim_end.get() as usize).min(frames - head);
            let kept = (frames - head - tail).min(usize::try_from(self.end - at).unwrap_or(usize::MAX));
            if kept == 0 {
                continue;
            }
            self.cursor = Some(at + kept as u64);
            let skip = (self.from.saturating_sub(at) as usize).min(kept);
            if skip == kept {
                continue;
            }
            out.extend_from_slice(&self.scratch[(head + skip) * channels..(head + kept) * channels]);
            return Ok(Some((at + skip as u64 - self.origin, kept - skip)));
        }
    }

    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        self.seek_file(self.origin.saturating_add(frame))
    }
}
