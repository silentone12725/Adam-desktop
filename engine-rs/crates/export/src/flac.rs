//! ALAC → FLAC without FFmpeg or VLC: the engine's own ALAC decoder reads the download, `flacenc` encodes it, and the
//! tags, lyrics and cover are written as FLAC metadata blocks. The samples are the same bit for bit.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use bad_apple_alac::{PcmStream, SymphoniaDecoder};
use bad_apple_core::context::Context;
use flacenc::bitsink::ByteSink;
use flacenc::component::BitRepr;
use flacenc::error::{SourceError, Verify};
use flacenc::source::{Fill, Source};

use crate::tagger::TrackMeta;

struct Pcm<'a> {
    stream: PcmStream<BufReader<File>, SymphoniaDecoder>,
    pending: Vec<i32>,
    used: usize,
    channels: usize,
    ctx: &'a Context,
    failed: &'a mut Option<String>,
}

impl Source for Pcm<'_> {
    fn channels(&self) -> usize {
        self.channels
    }

    fn bits_per_sample(&self) -> usize {
        usize::from(self.stream.info().bit_depth)
    }

    fn sample_rate(&self) -> usize {
        self.stream.info().sample_rate as usize
    }

    fn read_samples<F: Fill>(&mut self, block_size: usize, dest: &mut F) -> Result<usize, SourceError> {
        let want = block_size * self.channels;
        // The decoder's samples are left-justified in 32 bits; FLAC wants them in their own width.
        let shift = 32 - u32::from(self.stream.info().bit_depth);
        while self.pending.len() - self.used < want {
            if let Some(e) = self.ctx.err() {
                *self.failed = Some(e.to_string());
                break;
            }
            self.pending.drain(..self.used);
            self.used = 0;
            let from = self.pending.len();
            match self.stream.read_block(&mut self.pending) {
                Ok(Some(_)) => self.pending[from..].iter_mut().for_each(|s| *s >>= shift),
                Ok(None) => break,
                Err(e) => {
                    *self.failed = Some(e.to_string());
                    break;
                }
            }
        }
        let n = want.min(self.pending.len() - self.used);
        dest.fill_interleaved(&self.pending[self.used..self.used + n])?;
        self.used += n;
        Ok(n / self.channels)
    }
}

fn block(kind: u8, last: bool, body: &[u8], out: &mut Vec<u8>) {
    out.push(kind | if last { 0x80 } else { 0 });
    out.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    out.extend_from_slice(body);
}

fn comments(meta: &TrackMeta, lyrics: &str) -> Vec<u8> {
    let mut list = Vec::new();
    let mut add = |k: &str, v: &str| {
        if !v.is_empty() {
            list.push(format!("{k}={v}"));
        }
    };
    let number = |n: i64| if n > 0 { n.to_string() } else { String::new() };
    add("TITLE", &meta.title);
    add("ARTIST", &meta.artist_name);
    add("ALBUMARTIST", &meta.album_artist);
    add("ALBUM", &meta.album_name);
    add("TRACKNUMBER", &number(meta.track_number));
    add("TRACKTOTAL", &number(meta.track_total));
    add("DISCNUMBER", &number(meta.disc_number));
    add("DISCTOTAL", &number(meta.disc_total));
    add("DATE", &meta.release_date);
    add("GENRE", &meta.genre);
    add("COMPOSER", &meta.composer);
    add("COPYRIGHT", &meta.copyright);
    add("ORGANIZATION", &meta.record_label);
    add("ISRC", &meta.isrc);
    add("UPC", &meta.upc);
    add("LYRICS", lyrics);
    let mut body = Vec::new();
    let text = |s: &str, body: &mut Vec<u8>| {
        body.extend_from_slice(&(s.len() as u32).to_le_bytes());
        body.extend_from_slice(s.as_bytes());
    };
    text("Adam", &mut body);
    body.extend_from_slice(&(list.len() as u32).to_le_bytes());
    for c in &list {
        text(c, &mut body);
    }
    body
}

/// A PICTURE block: the front cover, its size and colours left unstated (players read them from the image).
fn picture(data: &[u8]) -> Vec<u8> {
    let mime: &[u8] = if data.starts_with(b"\x89PNG") {
        b"image/png"
    } else {
        b"image/jpeg"
    };
    let mut body = Vec::with_capacity(data.len() + 64);
    body.extend_from_slice(&3u32.to_be_bytes());
    body.extend_from_slice(&(mime.len() as u32).to_be_bytes());
    body.extend_from_slice(mime);
    body.extend_from_slice(&[0; 20]); // description length, width, height, depth, colours
    body.extend_from_slice(&(data.len() as u32).to_be_bytes());
    body.extend_from_slice(data);
    body
}

/// Writes `flac` with the comments and the cover put after its STREAMINFO block.
fn write_with_metadata(
    out: &mut impl std::io::Write,
    flac: &[u8],
    meta: &TrackMeta,
    lyrics: &str,
    art: Option<&[u8]>,
) -> Result<()> {
    const INFO_END: usize = 4 + 4 + 34;
    if flac.len() < INFO_END || &flac[..4] != b"fLaC" || flac[4] & 0x7f != 0 || flac[4] & 0x80 == 0 {
        bail!("unexpected FLAC header");
    }
    // A block holds at most 16 MiB; a cover that large is left out.
    let art = art.filter(|a| !a.is_empty() && a.len() < (1 << 24) - 1024);
    let mut head = flac[..INFO_END].to_vec();
    head[4] &= 0x7f;
    block(4, art.is_none(), &comments(meta, lyrics), &mut head);
    if let Some(a) = art {
        block(6, true, &picture(a), &mut head);
    }
    out.write_all(&head)?;
    out.write_all(&flac[INFO_END..])?;
    Ok(())
}

/// Converts the ALAC MP4 at `src` to a FLAC file at `dst`.
pub fn alac_to_flac(
    ctx: &Context,
    src: &Path,
    dst: &Path,
    meta: &TrackMeta,
    lyrics: &str,
    art: Option<&[u8]>,
) -> Result<()> {
    let file = BufReader::new(File::open(src)?);
    let stream = PcmStream::open(file, SymphoniaDecoder::new()).map_err(|e| anyhow!("read ALAC: {e}"))?;
    let channels = usize::from(stream.info().channels);
    // The fixed predictors are off: flacenc 0.5.1 writes 24-bit audio a thousand times too large with them (lossless
    // still, but useless). Its linear prediction alone codes both depths properly.
    let mut config = flacenc::config::Encoder::default();
    config.subframe_coding.use_fixed = false;
    let config = config.into_verified().map_err(|e| anyhow!("encoder: {e:?}"))?;
    let mut failed = None;
    let pcm = Pcm {
        stream,
        pending: Vec::new(),
        used: 0,
        channels,
        ctx,
        failed: &mut failed,
    };
    let encoded = flacenc::encode_with_fixed_block_size(&config, pcm, config.block_size);
    if let Some(e) = failed {
        bail!("decode ALAC: {e}");
    }
    let encoded = encoded.map_err(|e| anyhow!("encode FLAC: {e:?}"))?;
    let mut sink = ByteSink::new();
    encoded.write(&mut sink).map_err(|e| anyhow!("write FLAC: {e:?}"))?;
    // Straight to the file: no second copy of the whole stream in memory.
    let mut out = std::io::BufWriter::new(File::create(dst)?);
    write_with_metadata(&mut out, sink.as_slice(), meta, lyrics, art)?;
    std::io::Write::flush(&mut out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bad_apple_alac::fixture::{BuildOpts, PacketSet, build_fmp4, synth};

    fn alac(rate: u32, bits: u8, pcm: &[i32]) -> Vec<u8> {
        let set = PacketSet::escape(rate, 2, bits, 4096, (pcm.len() / 2) as u64, |f, c| {
            pcm[f as usize * 2 + usize::from(c)] >> (32 - bits)
        });
        build_fmp4(&set, &BuildOpts::real(set.packets.len(), 4))
    }

    #[test]
    fn the_flac_holds_the_same_samples_and_the_tags() {
        let dir = tempfile::tempdir().unwrap();
        for bits in [16u8, 24] {
            let pcm = synth(44_100, 2, bits, 4096 * 8, 7, 6);
            let (src, dst) = (dir.path().join("a.m4a"), dir.path().join("a.flac"));
            std::fs::write(&src, alac(44_100, bits, &pcm)).unwrap();
            let meta = TrackMeta {
                title: "Song".into(),
                track_number: 3,
                ..Default::default()
            };
            alac_to_flac(&Context::background(), &src, &dst, &meta, "la", Some(b"\x89PNGxx")).unwrap();
            let out = std::fs::read(&dst).unwrap();
            assert!(out.starts_with(b"fLaC"));
            let raw = pcm.len() * usize::from(bits / 8);
            assert!(out.len() < raw, "{bits}-bit: {} bytes for {raw} of samples", out.len());
            let has = |s: &[u8]| out.windows(s.len()).any(|w| w == s);
            assert!(has(b"TITLE=Song") && has(b"TRACKNUMBER=3") && has(b"LYRICS=la") && has(b"image/png"));
            // The samples, checked without the stand-in cover (which is not an image FFmpeg can read).
            if bad_apple_alac::fixture::ffmpeg_available() {
                alac_to_flac(&Context::background(), &src, &dst, &meta, "", None).unwrap();
                let ours = bad_apple_alac::fixture::ffmpeg_decode_s32(&dst).unwrap();
                let original = bad_apple_alac::fixture::ffmpeg_decode_s32(&src).unwrap();
                assert_eq!(ours, original, "{bits}-bit");
            }
        }
    }
}
