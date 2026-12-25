//! A check that decrypted samples are ALAC. FairPlay can answer a decrypt call with success while the key context
//! behind it is the wrong one; the output is then noise that FFmpeg and VLC reject ("invalid samples per frame").
//! Without this check the noise is cached and replayed for as long as the file stays on disk.
//!
//! An ALAC frame starts with a 3-bit element tag: 0 is a single channel element (mono), 1 a channel pair element
//! (stereo). Apple Music serves mono or stereo ALAC only, so a correctly decrypted frame begins with 0 or 1. Random
//! bytes begin with 0 or 1 a quarter of the time.

use std::io::{BufReader, Read};
use std::ops::Range;

use bad_apple_mp4::{Box, InitSegment, SubSamplePattern};

use crate::{DecryptError, read_init_segment, read_next_fragment};

const TAG_SCE: u8 = 0;
const TAG_CPE: u8 = 1;
/// The fewest checkable samples worth judging. Below it (the last short fragment of a track) a verdict is luck.
const MIN_CHECKED: usize = 8;
/// The share of checked samples allowed to start with another tag. Real audio has none; noise has about three quarters.
const MAX_IMPLAUSIBLE_SHARE: f64 = 0.4;

/// What `decrypt_fragment_with` does besides decrypting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DecryptOptions {
    /// Verify that the decrypted samples look like ALAC and fail with [`DecryptError::Implausible`] when they do not.
    pub check_frames: bool,
}

impl DecryptOptions {
    /// The options for a track of `channels` channels: the check applies to mono and stereo only (0, or more than
    /// two, leaves it off, since other layouts start with other tags).
    pub fn frame_check(channels: usize) -> DecryptOptions {
        DecryptOptions {
            check_frames: channels == 1 || channels == 2,
        }
    }
}

/// The channel count of the first audio sample entry of `init`, or 0 when it cannot be read.
pub fn init_channel_count(init: &InitSegment) -> usize {
    for trak in init.moov().into_iter().flat_map(|m| m.traks()) {
        let Some(stsd) = trak
            .mdia()
            .and_then(|m| m.minf())
            .and_then(|m| m.stbl())
            .and_then(|s| s.stsd())
        else {
            continue;
        };
        for child in &stsd.children {
            if let Box::Audio(entry) = child {
                return usize::from(entry.channel_count);
            }
        }
    }
    0
}

/// Judges decrypted samples by their first element tag. A sample is checked only when its first 16 bytes were
/// decrypted: it is at least 16 bytes long and its first subsample has no clear prefix.
pub(crate) fn check_alac_frames(
    data: &[u8],
    ranges: &[Range<usize>],
    sub_samples: &[Vec<SubSamplePattern>],
) -> Result<(), DecryptError> {
    let (mut checked, mut implausible) = (0usize, 0usize);
    for (i, r) in ranges.iter().enumerate() {
        let Some(sample) = data.get(r.clone()) else { continue };
        if sample.len() < 16 {
            continue;
        }
        if sub_samples
            .get(i)
            .and_then(|s| s.first())
            .is_some_and(|s| s.bytes_of_clear_data != 0)
        {
            continue;
        }
        checked += 1;
        let tag = sample[0] >> 5;
        if tag != TAG_SCE && tag != TAG_CPE {
            implausible += 1;
        }
    }
    if checked < MIN_CHECKED {
        return Ok(());
    }
    if implausible as f64 > MAX_IMPLAUSIBLE_SHARE * checked as f64 {
        return Err(DecryptError::Implausible(format!(
            "{implausible} of {checked} samples do not start with an ALAC channel element"
        )));
    }
    Ok(())
}

/// Reads a finished, decrypted fMP4 file and fails with [`DecryptError::Implausible`] for the first fragment whose
/// samples are not ALAC frames. Any other error means the file could not be read as fragments, which says nothing
/// about its audio.
pub fn scan_decrypted(r: impl Read) -> Result<(), DecryptError> {
    let mut br = BufReader::with_capacity(1 << 20, r);
    let (init, mut offset) = read_init_segment(&mut br).map_err(|(e, _)| DecryptError::Mp4(e))?;
    let Some(trex) = init.moov().and_then(|m| m.mvex()).and_then(|m| m.trex()) else {
        return Err(DecryptError::Msg("no track defaults in the init segment".into()));
    };
    let trex = trex.clone();
    let mut i = 0usize;
    loop {
        let (frag, next) = read_next_fragment(&mut br, offset).map_err(|(e, _)| DecryptError::Mp4(e))?;
        let Some(mut frag) = frag else { return Ok(()) };
        offset = next;
        let samples = frag.get_full_samples(Some(&trex))?;
        let ranges: Vec<Range<usize>> = samples.into_iter().map(|s| s.data).collect();
        let data = frag.mdat().map(|m| m.data.as_slice()).unwrap_or_default();
        if let Err(DecryptError::Implausible(why)) = check_alac_frames(data, &ranges, &[]) {
            return Err(DecryptError::Implausible(format!("fragment {i}: {why}")));
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bad_apple_mp4::{AudioSampleEntry, Fragment, InitSegment, Sample};
    use std::io::Cursor;

    /// A small deterministic byte source: tests need noise, not good randomness.
    fn noise(seed: &mut u64) -> u8 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (*seed >> 33) as u8
    }

    fn samples(n: usize, first: impl Fn(usize) -> u8) -> (Vec<u8>, Vec<Range<usize>>) {
        let mut data = vec![0u8; n * 64];
        let mut ranges = Vec::new();
        for i in 0..n {
            data[i * 64] = first(i);
            ranges.push(i * 64..(i + 1) * 64);
        }
        (data, ranges)
    }

    fn judged(n: usize, first: impl Fn(usize) -> u8) -> bool {
        let (data, ranges) = samples(n, first);
        check_alac_frames(&data, &ranges, &[]).is_err()
    }

    #[test]
    fn real_frames_pass_and_noise_fails() {
        let mut seed = 7;
        let cpe: Vec<u8> = (0..161).map(|_| 0x20 | (noise(&mut seed) & 0x1f)).collect();
        let sce: Vec<u8> = (0..161).map(|_| noise(&mut seed) & 0x1f).collect();
        let junk: Vec<u8> = (0..161).map(|_| noise(&mut seed)).collect();
        assert!(!judged(161, |i| cpe[i]), "stereo frames");
        assert!(!judged(161, |i| sce[i]), "mono frames");
        assert!(judged(161, |i| junk[i]), "noise");
    }

    #[test]
    fn the_verdict_needs_enough_samples_and_a_clear_majority() {
        assert!(judged(8, |_| 0xe0), "noise in a short fragment");
        assert!(!judged(7, |_| 0xe0), "too few samples to judge");
        assert!(
            !judged(100, |i| if i % 10 == 0 { 0xe0 } else { 0x20 }),
            "a few outliers stay under the limit"
        );
        assert!(
            judged(100, |i| if i % 2 == 0 { 0xe0 } else { 0x20 }),
            "half wrong is noise"
        );
    }

    #[test]
    fn samples_that_were_not_decrypted_from_their_first_byte_are_not_judged() {
        let (data, ranges) = samples(50, |_| 0xe0);
        let clear = vec![
            vec![SubSamplePattern {
                bytes_of_clear_data: 8,
                bytes_of_protected_data: 56
            }];
            50
        ];
        assert!(check_alac_frames(&data, &ranges, &clear).is_ok());
        let tiny: Vec<Range<usize>> = (0..50).map(|i| i * 64..i * 64 + 3).collect();
        assert!(check_alac_frames(&data, &tiny, &[]).is_ok(), "samples under 16 bytes");
    }

    #[test]
    fn the_check_is_for_mono_and_stereo_only() {
        for (ch, want) in [(0, false), (1, true), (2, true), (6, false)] {
            assert_eq!(DecryptOptions::frame_check(ch).check_frames, want, "{ch} channels");
        }
    }

    fn audio_init() -> InitSegment {
        let mut init = InitSegment::create_empty();
        init.add_empty_track(44100, "audio", "und");
        let stsd = init
            .moov_mut()
            .unwrap()
            .traks_mut()
            .next()
            .unwrap()
            .mdia_mut()
            .unwrap()
            .minf_mut()
            .unwrap()
            .stbl_mut()
            .unwrap()
            .stsd_mut()
            .unwrap();
        stsd.add_child(Box::Audio(AudioSampleEntry::create("alac", 2, 16, 44100, None)));
        init
    }

    #[test]
    fn the_channel_count_comes_from_the_sample_entry() {
        assert_eq!(init_channel_count(&audio_init()), 2);
        assert_eq!(init_channel_count(&InitSegment::create_empty()), 0);
    }

    fn file(frags: usize, per_frag: usize, mut first: impl FnMut(usize, usize) -> u8) -> Vec<u8> {
        let mut out = audio_init().encode_to_vec().unwrap();
        for f in 0..frags {
            let mut frag = Fragment::create(f as u32 + 1, 1);
            for s in 0..per_frag {
                let mut data = vec![0u8; 64];
                data[0] = first(f, s);
                let sample = Sample {
                    dur: 4096,
                    size: 64,
                    ..Default::default()
                };
                frag.add_full_sample(sample, 0, &data);
            }
            out.extend(frag.encode_to_vec().unwrap());
        }
        out
    }

    #[test]
    fn a_good_file_scans_clean() {
        assert!(scan_decrypted(Cursor::new(file(4, 12, |_, _| 0x20))).is_ok());
    }

    #[test]
    fn noise_after_a_good_first_fragment_is_found_at_the_second() {
        let mut seed = 3;
        let bytes = file(
            4,
            12,
            |f, _| if f == 0 { 0x20 } else { 0xe0 | (noise(&mut seed) & 0x1f) },
        );
        match scan_decrypted(Cursor::new(bytes)) {
            Err(DecryptError::Implausible(why)) => assert!(why.starts_with("fragment 1"), "{why}"),
            other => panic!("expected noise at fragment 1, got {other:?}"),
        }
    }

    #[test]
    fn an_unreadable_file_does_not_condemn_the_audio() {
        let r = scan_decrypted(Cursor::new(b"not an mp4 file at all".to_vec()));
        assert!(r.is_err() && !matches!(r, Err(DecryptError::Implausible(_))), "{r:?}");
    }
}
