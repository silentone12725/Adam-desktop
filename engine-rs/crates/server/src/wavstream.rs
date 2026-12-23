//! A streaming WAV as a player source: what the Cavern lossless render writes (a 44-byte header whose sizes are 0xFFFFFFFF,
//! then float32 PCM) and ordinary WAVs (integer 16, 24 and 32 bit, float 32 bit, plain or extensible).
//!
//! Samples come out as the player takes them: interleaved `i32`, MSB-aligned. Float is clamped to [-1, 1] and scaled to the
//! full 32-bit range; the track is announced as 24-bit (what the sink is asked for), 16-bit WAVs as 16.

use std::io::{self, Read, Seek, SeekFrom};

use bad_apple_player::{PcmSource, SourceError, TrackFormat};

/// Frames per block.
const BLOCK_FRAMES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Enc {
    Int,
    Float,
}

#[derive(Debug)]
pub struct WavInfo {
    pub rate: u32,
    pub channels: u16,
    /// The sample width in the file.
    pub bits: u16,
    enc: Enc,
    /// Where the samples start.
    data_start: u64,
    /// Their length when the header says; `None` for 0 or 0xFFFFFFFF (until the stream ends).
    data_len: Option<u64>,
}

pub struct WavStream<R> {
    src: R,
    info: WavInfo,
    /// The next frame to deliver.
    frame: u64,
    carry: Vec<u8>,
    ended: bool,
}

fn bad(m: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m.into())
}

impl<R: Read + Seek> WavStream<R> {
    pub fn open(mut src: R) -> io::Result<Self> {
        src.seek(SeekFrom::Start(0))?;
        let mut head = [0u8; 12];
        src.read_exact(&mut head)?;
        if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
            return Err(bad("not a WAV stream"));
        }
        let mut pos = 12u64;
        let mut fmt: Option<(Enc, u16, u32, u16)> = None;
        loop {
            let mut h = [0u8; 8];
            src.read_exact(&mut h)?;
            pos += 8;
            let size = u32::from_le_bytes([h[4], h[5], h[6], h[7]]);
            match &h[0..4] {
                b"fmt " => {
                    if !(16..=4096).contains(&size) {
                        return Err(bad("fmt chunk of an odd size"));
                    }
                    let mut f = vec![0u8; size as usize];
                    src.read_exact(&mut f)?;
                    let tag = u16::from_le_bytes([f[0], f[1]]);
                    let channels = u16::from_le_bytes([f[2], f[3]]);
                    let rate = u32::from_le_bytes([f[4], f[5], f[6], f[7]]);
                    let bits = u16::from_le_bytes([f[14], f[15]]);
                    // WAVE_FORMAT_EXTENSIBLE: the sub-format's first two bytes are the real tag.
                    let tag = if tag == 0xfffe && f.len() >= 26 {
                        u16::from_le_bytes([f[24], f[25]])
                    } else {
                        tag
                    };
                    let enc = match (tag, bits) {
                        (1, 16 | 24 | 32) => Enc::Int,
                        (3, 32) => Enc::Float,
                        _ => return Err(bad(format!("WAV format {tag} at {bits} bits is not supported"))),
                    };
                    if channels == 0 || channels > 16 || rate == 0 {
                        return Err(bad("WAV channels or rate out of range"));
                    }
                    fmt = Some((enc, channels, rate, bits));
                    pos += u64::from(size);
                    if size % 2 == 1 {
                        src.seek(SeekFrom::Current(1))?;
                        pos += 1;
                    }
                }
                b"data" => {
                    let (enc, channels, rate, bits) = fmt.ok_or_else(|| bad("data before fmt"))?;
                    let data_len = (size != 0 && size != u32::MAX).then_some(u64::from(size));
                    return Ok(WavStream {
                        src,
                        info: WavInfo {
                            rate,
                            channels,
                            bits,
                            enc,
                            data_start: pos,
                            data_len,
                        },
                        frame: 0,
                        carry: Vec::new(),
                        ended: false,
                    });
                }
                _ => {
                    // LIST and the like: skipped.
                    let skip = u64::from(size) + u64::from(size % 2);
                    pos += skip;
                    src.seek(SeekFrom::Start(pos))?;
                }
            }
        }
    }

    pub fn info(&self) -> &WavInfo {
        &self.info
    }

    fn frame_bytes(&self) -> usize {
        usize::from(self.info.channels) * usize::from(self.info.bits / 8)
    }

    fn total_frames(&self) -> Option<u64> {
        self.info.data_len.map(|l| l / self.frame_bytes() as u64)
    }
}

/// Reads until `buf` is full or the stream ends.
fn fill<R: Read>(src: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match src.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

fn float_to_i32(x: f32) -> i32 {
    if x.is_nan() {
        return 0;
    }
    (f64::from(x.clamp(-1.0, 1.0)) * 2_147_483_647.0) as i32
}

impl<R: Read + Seek + Send> PcmSource for WavStream<R> {
    fn format(&self) -> TrackFormat {
        TrackFormat {
            rate: self.info.rate,
            channels: self.info.channels,
            bits: match (self.info.enc, self.info.bits) {
                (Enc::Int, 16) => 16,
                _ => 24,
            },
            total_frames: self.total_frames(),
        }
    }

    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        if self.ended {
            return Ok(None);
        }
        let fb = self.frame_bytes();
        let mut want = BLOCK_FRAMES;
        if let Some(t) = self.total_frames() {
            if self.frame >= t {
                self.ended = true;
                return Ok(None);
            }
            want = want.min((t - self.frame) as usize);
        }
        let mut buf = vec![0u8; want * fb];
        let have = self.carry.len().min(buf.len());
        buf[..have].copy_from_slice(&self.carry[..have]);
        self.carry.clear();
        let got = fill(&mut self.src, &mut buf[have..]).map_err(|e| SourceError(format!("the render: {e}")))? + have;
        // A frame cut by the end of the stream is dropped.
        let frames = got / fb;
        if frames == 0 {
            self.ended = true;
            return Ok(None);
        }
        let bytes = &buf[..frames * fb];
        let width = usize::from(self.info.bits / 8);
        out.extend(bytes.chunks_exact(width).map(|c| match (self.info.enc, width) {
            (Enc::Float, _) => float_to_i32(f32::from_le_bytes([c[0], c[1], c[2], c[3]])),
            (Enc::Int, 2) => i32::from(i16::from_le_bytes([c[0], c[1]])) << 16,
            (Enc::Int, 3) => i32::from_le_bytes([0, c[0], c[1], c[2]]),
            (Enc::Int, _) => i32::from_le_bytes([c[0], c[1], c[2], c[3]]),
        }));
        let start = self.frame;
        self.frame += frames as u64;
        Ok(Some((start, frames)))
    }

    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        self.ended = false;
        self.carry.clear();
        let fb = self.frame_bytes() as u64;
        if self.total_frames().is_some_and(|t| frame >= t) {
            self.frame = frame;
            self.ended = true;
            return Ok(());
        }
        self.src
            .seek(SeekFrom::Start(self.info.data_start + frame * fb))
            .map_err(|e| SourceError(format!("seeking the render: {e}")))?;
        self.frame = frame;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A WAV: `tag` 1 or 3, `data_size` as the header declares it.
    fn wav(tag: u16, channels: u16, rate: u32, bits: u16, data_size: u32, data: &[u8]) -> Vec<u8> {
        let mut v = b"RIFF".to_vec();
        v.extend(0xFFFF_FFFFu32.to_le_bytes());
        v.extend(b"WAVE");
        v.extend(b"fmt ");
        v.extend(16u32.to_le_bytes());
        v.extend(tag.to_le_bytes());
        v.extend(channels.to_le_bytes());
        v.extend(rate.to_le_bytes());
        v.extend((rate * u32::from(channels) * u32::from(bits / 8)).to_le_bytes());
        v.extend((channels * (bits / 8)).to_le_bytes());
        v.extend(bits.to_le_bytes());
        v.extend(b"data");
        v.extend(data_size.to_le_bytes());
        v.extend(data);
        v
    }

    fn floats(xs: &[f32]) -> Vec<u8> {
        xs.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    fn all(s: &mut WavStream<Cursor<Vec<u8>>>) -> Vec<i32> {
        let mut v = Vec::new();
        while s.read_block(&mut v).unwrap().is_some() {}
        v
    }

    #[test]
    fn the_header_the_engine_writes_parses_and_the_size_means_until_the_end() {
        let data = floats(&[0.0, 0.5, -0.5, 1.0]);
        for size in [0xFFFF_FFFF, 0] {
            let mut s = WavStream::open(Cursor::new(wav(3, 2, 48_000, 32, size, &data))).unwrap();
            let f = s.format();
            assert_eq!((f.rate, f.channels, f.bits, f.total_frames), (48_000, 2, 24, None));
            let pcm = all(&mut s);
            assert_eq!(pcm.len(), 4);
            assert_eq!(pcm[0], 0);
            assert_eq!(pcm[3], i32::MAX);
        }
    }

    #[test]
    fn float_samples_are_scaled_and_clipped() {
        let data = floats(&[-1.0, 0.0, 1.0, 0.5, 1.5, -1.5]);
        let mut s = WavStream::open(Cursor::new(wav(3, 1, 48_000, 32, u32::MAX, &data))).unwrap();
        let pcm = all(&mut s);
        assert_eq!(pcm[0], -i32::MAX);
        assert_eq!(pcm[1], 0);
        assert_eq!(pcm[2], i32::MAX);
        assert!((i64::from(pcm[3]) - 1_073_741_823).abs() <= 1);
        assert_eq!(pcm[4], i32::MAX, "clipped");
        assert_eq!(pcm[5], -i32::MAX, "clipped");
    }

    #[test]
    fn int16_and_int24_are_placed_msb_aligned() {
        let d16: Vec<u8> = [0i16, 1, -1, i16::MAX].iter().flat_map(|x| x.to_le_bytes()).collect();
        let mut s = WavStream::open(Cursor::new(wav(1, 2, 44_100, 16, 8, &d16))).unwrap();
        assert_eq!(s.format().bits, 16);
        assert_eq!(s.format().total_frames, Some(2));
        assert_eq!(all(&mut s), [0, 1 << 16, -(1 << 16), i32::from(i16::MAX) << 16]);
        // 24-bit: 0x000001, 0xFFFFFF (-1), 0x7FFFFF
        let d24 = [1u8, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f];
        let mut s = WavStream::open(Cursor::new(wav(1, 1, 96_000, 24, 9, &d24))).unwrap();
        assert_eq!(s.format().bits, 24);
        assert_eq!(all(&mut s), [1 << 8, -(1 << 8), 0x7fff_ff00]);
    }

    #[test]
    fn a_trailing_partial_frame_is_dropped() {
        let mut data = floats(&[0.25, 0.5, 0.75]);
        data.push(0x12);
        let mut s = WavStream::open(Cursor::new(wav(3, 2, 48_000, 32, u32::MAX, &data))).unwrap();
        assert_eq!(
            all(&mut s).len(),
            2,
            "one stereo frame; the lone sample and the odd byte are cut"
        );
    }

    #[test]
    fn a_declared_length_ends_the_stream_before_trailing_bytes() {
        let data = floats(&[0.1, 0.2, 0.3, 0.4]);
        let mut s = WavStream::open(Cursor::new(wav(3, 1, 48_000, 32, 8, &data))).unwrap();
        assert_eq!(s.format().total_frames, Some(2));
        assert_eq!(all(&mut s).len(), 2);
    }

    #[test]
    fn a_seek_goes_to_the_frame_and_blocks_continue_from_it() {
        let data = floats(&[0.1, 0.2, 0.3, 0.4, 0.5, 0.6]);
        let mut s = WavStream::open(Cursor::new(wav(3, 2, 48_000, 32, u32::MAX, &data))).unwrap();
        s.seek(2).unwrap();
        let mut v = Vec::new();
        let (start, n) = s.read_block(&mut v).unwrap().unwrap();
        assert_eq!((start, n), (2, 1));
        assert_eq!(v[0], float_to_i32(0.5));
    }

    #[test]
    fn a_header_split_across_reads_is_read_whole() {
        struct Dribble(Cursor<Vec<u8>>);
        impl Read for Dribble {
            fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
                let n = b.len().min(3);
                self.0.read(&mut b[..n])
            }
        }
        impl Seek for Dribble {
            fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
                self.0.seek(p)
            }
        }
        let data = floats(&[0.5, -0.5]);
        let mut s = WavStream::open(Dribble(Cursor::new(wav(3, 2, 48_000, 32, u32::MAX, &data)))).unwrap();
        let mut v = Vec::new();
        assert_eq!(s.read_block(&mut v).unwrap(), Some((0, 1)));
    }

    #[test]
    fn something_that_is_not_a_wav_is_refused() {
        assert!(WavStream::open(Cursor::new(b"ID3\x04 not a wav at all, really".to_vec())).is_err());
        assert!(
            WavStream::open(Cursor::new(wav(2, 2, 48_000, 16, 0, &[]))).is_err(),
            "ADPCM"
        );
        assert!(
            WavStream::open(Cursor::new(wav(3, 0, 48_000, 32, 0, &[]))).is_err(),
            "no channels"
        );
    }

    #[test]
    fn other_chunks_before_the_data_are_skipped() {
        let mut v = b"RIFF".to_vec();
        v.extend(100u32.to_le_bytes());
        v.extend(b"WAVE");
        v.extend(b"LIST");
        v.extend(3u32.to_le_bytes());
        v.extend([1, 2, 3, 0]); // padded to even
        v.extend(b"fmt ");
        v.extend(16u32.to_le_bytes());
        v.extend(3u16.to_le_bytes());
        v.extend(1u16.to_le_bytes());
        v.extend(48_000u32.to_le_bytes());
        v.extend((48_000u32 * 4).to_le_bytes());
        v.extend(4u16.to_le_bytes());
        v.extend(32u16.to_le_bytes());
        v.extend(b"data");
        v.extend(4u32.to_le_bytes());
        v.extend(floats(&[0.5]));
        let mut s = WavStream::open(Cursor::new(v)).unwrap();
        assert_eq!(all(&mut s), [float_to_i32(0.5)]);
    }
}
