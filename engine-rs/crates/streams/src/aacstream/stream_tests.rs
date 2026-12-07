//! `stream_fmp4_test.go`.

use std::io::{Cursor, Write};

use bad_apple_core::context::{Context, CtxError};
use bad_apple_core::pipeline::{context_with_actual_start, context_with_seek_target};
use bad_apple_mp4::{DecodeFlags, File, Fragment, InitSegment, SYNC_SAMPLE_FLAGS, Sample, decode_file};

use super::errors::{NoSencBox, is_no_senc_box};
use super::stream::*;

const SAMPLE_DUR: u32 = 1024;
const SAMPLES_PER: u32 = 4;
const FRAG_TICKS: u64 = (SAMPLE_DUR * SAMPLES_PER) as u64;
const SAMPLE_BYTES: usize = 16;

fn raw(typ: &str, payload: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(8 + payload.len());
    b.extend(((8 + payload.len()) as u32).to_be_bytes());
    b.extend(typ.as_bytes());
    b.extend(payload);
    b
}

/// An init segment with one track of `media_type` and `timescale`; `extra` boxes sit between `ftyp` and `moov`, the
/// way Apple's streams interleave `pssh` and `free`.
fn test_init(media_type: &str, timescale: u32, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut init = InitSegment::create_empty();
    init.add_empty_track(timescale, media_type, "und");
    let all = init.encode_to_vec().unwrap();
    let ftyp_len = u32::from_be_bytes(all[..4].try_into().unwrap()) as usize;
    let mut out = all[..ftyp_len].to_vec();
    for e in extra {
        out.extend(e);
    }
    out.extend(&all[ftyp_len..]);
    out
}

/// One `moof` and `mdat` of four samples in `track_id`, with `tfdt` at `decode_time`.
fn test_fragment(seq: u32, track_id: u32, decode_time: u64) -> Vec<u8> {
    let mut f = Fragment::create(seq, track_id);
    for i in 0..SAMPLES_PER {
        f.add_full_sample(
            Sample {
                flags: SYNC_SAMPLE_FLAGS,
                dur: SAMPLE_DUR,
                size: SAMPLE_BYTES as u32,
                composition_time_offset: 0,
            },
            decode_time + u64::from(i * SAMPLE_DUR),
            &[seq as u8; SAMPLE_BYTES],
        );
    }
    f.encode_to_vec().unwrap()
}

fn concat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn decode_out(b: &[u8]) -> File {
    decode_file(&mut Cursor::new(b), DecodeFlags::default()).expect("output is not a valid fMP4")
}

fn fragments(f: &File) -> Vec<&Fragment> {
    f.segments.iter().flat_map(|s| s.fragments.iter()).collect()
}

struct FailWriter;
impl Write for FailWriter {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("disk full"))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct FailAfter {
    n: usize,
    written: usize,
}
impl Write for FailAfter {
    fn write(&mut self, p: &[u8]) -> std::io::Result<usize> {
        if self.written >= self.n {
            return Err(std::io::Error::other("disk full"));
        }
        self.written += p.len();
        Ok(p.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn key() -> &'static [u8] {
    b"0123456789abcdef"
}

#[test]
fn the_audio_timescale_comes_from_the_first_track_or_falls_back_to_44100() {
    let (init, _) = read_init_segment(&mut Cursor::new(test_init("audio", 48000, &[]))).unwrap();
    assert_eq!(audio_timescale(&init), 48000);
    assert_eq!(audio_timescale(&InitSegment::new()), 44100, "no moov");
    assert_eq!(
        audio_timescale(&InitSegment::create_empty()),
        44100,
        "a moov with no tracks"
    );
}

#[test]
fn a_fragment_duration_uses_the_default_sample_duration_of_the_header() {
    assert_eq!(frag_duration_ticks(&Fragment::new()), 0, "no moof");
    assert_eq!(frag_duration_ticks(&Fragment::create(1, 1)), 0, "no samples");
    let f = decode_out(&concat(&[&test_init("audio", 44100, &[]), &test_fragment(1, 1, 0)]));
    assert_eq!(frag_duration_ticks(fragments(&f)[0]), FRAG_TICKS);
}

#[test]
fn patching_a_fragment_sets_the_accumulated_time_and_track_id() {
    let mut f = decode_out(&concat(&[&test_init("audio", 44100, &[]), &test_fragment(1, 7, 99999)]));
    let frag = &mut f.segments[0].fragments[0];
    let next = patch_frag_tfdt(frag, 8192, 44100);
    assert_eq!(next, 8192 + FRAG_TICKS);
    let traf = frag.moof().unwrap().traf().unwrap();
    assert_eq!(traf.tfdt().unwrap().base_media_decode_time(), 8192);
    assert_eq!(traf.tfdt().unwrap().version, 1);
    assert_eq!(traf.tfhd().unwrap().track_id, 1);
    assert_eq!(
        patch_frag_tfdt(&mut Fragment::new(), 123, 44100),
        123,
        "a fragment with no moof leaves the accumulator alone"
    );
}

#[test]
fn patching_a_fragment_adds_a_missing_tfdt_before_the_run() {
    let mut f = decode_out(&concat(&[&test_init("audio", 44100, &[]), &test_fragment(1, 1, 0)]));
    let frag = &mut f.segments[0].fragments[0];
    frag.moof_mut()
        .unwrap()
        .traf_mut()
        .unwrap()
        .children
        .retain(|c| &c.typ().0 != b"tfdt");
    let before = frag.moof().unwrap().size();
    patch_frag_tfdt(frag, 4096, 44100);
    let traf = frag.moof().unwrap().traf().unwrap();
    assert_eq!(traf.tfdt().expect("tfdt").base_media_decode_time(), 4096);
    assert!(frag.moof().unwrap().size() > before, "adding a tfdt must grow the moof");
    let order: Vec<_> = traf.children.iter().map(|c| c.typ().0).collect();
    let tfdt = order.iter().position(|t| t == b"tfdt").expect("tfdt");
    let trun = order.iter().position(|t| t == b"trun").expect("trun");
    assert!(tfdt < trun, "tfdt must come before trun, order = {order:?}");
}

#[test]
fn normalising_an_audio_fragment_keeps_the_decode_time() {
    let mut f = decode_out(&concat(&[
        &test_init("audio", 44100, &[]),
        &test_fragment(1, 5, 123456),
    ]));
    let frag = &mut f.segments[0].fragments[0];
    normalise_audio_frag(frag);
    let traf = frag.moof().unwrap().traf().unwrap();
    assert_eq!(traf.tfhd().unwrap().track_id, 1);
    assert_eq!(traf.tfdt().unwrap().base_media_decode_time(), 123456);
    assert_eq!(traf.tfdt().unwrap().version, 1);
    normalise_audio_frag(&mut Fragment::new()); // no moof: must not panic
}

#[test]
fn the_init_segment_keeps_only_ftyp_and_moov() {
    let junk = raw("free", b"padding");
    let (init, off) = read_init_segment(&mut Cursor::new(test_init(
        "audio",
        44100,
        &[junk, raw("pssh", &[0; 24])],
    )))
    .unwrap();
    assert!(init.moov().is_some() && init.ftyp().is_some());
    assert!(off > 0, "the offset must advance past every consumed box");
    let out = init.encode_to_vec().unwrap();
    assert!(
        !out.windows(4).any(|w| w == b"pssh" || w == b"free"),
        "only ftyp and moov may reach the output"
    );
    assert!(
        read_init_segment(&mut Cursor::new(Vec::new())).is_err(),
        "an empty stream has no init segment"
    );
    let only_junk: Vec<u8> = (0..70).flat_map(|_| raw("free", &[])).collect();
    assert!(
        read_init_segment(&mut Cursor::new(only_junk)).is_err(),
        "a stream that never produces a moov must stop after a bounded number of boxes"
    );
}

#[test]
fn a_fragment_is_read_past_cmaf_boxes_and_truncation_is_never_a_clean_end() {
    let frag1 = test_fragment(1, 1, 0);
    let input = concat(&[&raw("styp", b"msdh"), &raw("sidx", &[0; 24]), &raw("free", &[]), &frag1]);
    let mut off = 0;
    let got = read_next_fragment(&mut Cursor::new(input), &mut off)
        .unwrap()
        .expect("a fragment");
    assert!(got.moof().is_some() && got.mdat().is_some());

    let mut off = 0;
    assert!(
        read_next_fragment(&mut Cursor::new(Vec::new()), &mut off)
            .unwrap()
            .is_none(),
        "a clean end between fragments"
    );
    let mut off = 0;
    assert!(
        read_next_fragment(&mut Cursor::new(raw("mdat", b"orphan")), &mut off)
            .unwrap()
            .is_none(),
        "an mdat with no moof is skipped, leaving a clean end"
    );
    // Callers take a clean end as "complete", so a short stream must be an error.
    let moof_len = u32::from_be_bytes(frag1[..4].try_into().unwrap()) as usize;
    for (name, data) in [
        ("cut inside a box", frag1[..frag1.len() - 5].to_vec()),
        ("moof without an mdat", frag1[..moof_len].to_vec()),
    ] {
        let mut off = 0;
        read_next_fragment(&mut Cursor::new(data), &mut off).expect_err(name);
    }
}

#[test]
fn unencrypted_audio_passes_through_with_its_absolute_times() {
    let input = concat(&[
        &test_init("audio", 44100, &[]),
        &test_fragment(1, 3, 0),
        &test_fragment(2, 3, FRAG_TICKS),
    ]);
    let mut out = Vec::new();
    decrypt_mp4_streaming(&Context::background(), Cursor::new(input), key(), &mut out).unwrap();
    let f = decode_out(&out);
    let frags = fragments(&f);
    assert_eq!(frags.len(), 2);
    for (i, fr) in frags.iter().enumerate() {
        let traf = fr.moof().unwrap().traf().unwrap();
        assert_eq!(
            traf.tfhd().unwrap().track_id,
            1,
            "fragment {i}: the audio track id is normalised to 1"
        );
        assert_eq!(
            traf.tfdt().unwrap().base_media_decode_time(),
            i as u64 * FRAG_TICKS,
            "fragment {i}"
        );
        assert_eq!(
            fr.mdat().unwrap().data,
            vec![(i + 1) as u8; (SAMPLES_PER as usize) * SAMPLE_BYTES],
            "fragment {i}: payload changed"
        );
    }
}

#[test]
fn video_fragments_are_left_untouched() {
    let input = concat(&[&test_init("video", 90000, &[]), &test_fragment(1, 4, 777)]);
    let mut out = Vec::new();
    decrypt_mp4_streaming(&Context::background(), Cursor::new(input), key(), &mut out).unwrap();
    let f = decode_out(&out);
    let traf = fragments(&f)[0].moof().unwrap().traf().unwrap();
    assert_eq!(traf.tfhd().unwrap().track_id, 4);
    assert_eq!(traf.tfdt().unwrap().base_media_decode_time(), 777);
}

#[test]
fn debug_logging_never_changes_the_output() {
    let input = concat(&[
        &test_init("audio", 44100, &[]),
        &test_fragment(1, 1, 0),
        &test_fragment(2, 1, FRAG_TICKS),
    ]);
    let (mut plain, mut logged) = (Vec::new(), Vec::new());
    set_debug(false);
    decrypt_mp4_streaming(&Context::background(), Cursor::new(input.clone()), b"k", &mut plain).unwrap();
    set_debug(true);
    let r = decrypt_mp4_streaming(&Context::background(), Cursor::new(input), b"k", &mut logged);
    set_debug(false);
    r.unwrap();
    assert_eq!(plain, logged);
}

#[test]
fn a_broken_stream_or_writer_is_an_error() {
    let good = concat(&[&test_init("audio", 44100, &[]), &test_fragment(1, 1, 0)]);
    let ctx = Context::background();
    for (name, input, want) in [
        ("no init segment", Vec::new(), "init segment"),
        ("truncated fragment", good[..good.len() - 4].to_vec(), "read fragment"),
    ] {
        let e = decrypt_mp4_streaming(&ctx, Cursor::new(input), key(), &mut std::io::sink()).expect_err(name);
        assert!(e.to_string().contains(want), "{name}: {e}, want it to mention {want:?}");
    }
    let (cancelled, cancel) = ctx.with_cancel();
    cancel.cancel();
    let e = decrypt_mp4_streaming(&cancelled, Cursor::new(good.clone()), key(), &mut std::io::sink()).unwrap_err();
    assert!(
        bad_apple_core::is::<CtxError>(&e),
        "a cancelled context must stop the stream, got {e}"
    );
    assert!(decrypt_mp4_streaming(&ctx, Cursor::new(good.clone()), key(), &mut FailWriter).is_err());
    // The error from writing a fragment, not only the init segment.
    let n = test_init("audio", 44100, &[]).len();
    let mut w = FailAfter { n, written: 0 };
    assert!(decrypt_mp4_streaming(&ctx, Cursor::new(good), key(), &mut w).is_err());
}

#[test]
fn passthrough_makes_apples_repeated_decode_times_monotonic() {
    let input = concat(&[
        &test_init("audio", 44100, &[]),
        &test_fragment(1, 9, 5000),
        &test_fragment(2, 9, 5000),
        &test_fragment(3, 9, 5000),
    ]);
    let mut out = Vec::new();
    passthrough_streaming(&Context::background(), Cursor::new(input), &mut out).unwrap();
    let f = decode_out(&out);
    for (i, fr) in fragments(&f).iter().enumerate() {
        let traf = fr.moof().unwrap().traf().unwrap();
        assert_eq!(
            traf.tfdt().unwrap().base_media_decode_time(),
            i as u64 * FRAG_TICKS,
            "fragment {i}"
        );
        assert_eq!(traf.tfhd().unwrap().track_id, 1, "fragment {i}");
    }
}

#[test]
fn passthrough_drops_the_fragments_that_end_before_the_seek_target() {
    let mut parts = vec![test_init("audio", 44100, &[])];
    parts.extend((1..=5).map(|i| test_fragment(i, 1, 0)));
    let input = parts.concat();
    // The segment starts at 100 s; the user asked for 100 s + 2.5 fragments, so two fragments are dropped.
    let ctx = context_with_actual_start(&Context::background(), 100.0);
    let ctx = context_with_seek_target(&ctx, 100.0 + 2.5 * FRAG_TICKS as f64 / 44100.0);
    let mut out = Vec::new();
    passthrough_streaming(&ctx, Cursor::new(input), &mut out).unwrap();
    let f = decode_out(&out);
    let got = fragments(&f);
    assert_eq!(got.len(), 3, "the first two end before the seek target");
    let want = 100 * 44100 + 2 * FRAG_TICKS;
    assert_eq!(
        got[0]
            .moof()
            .unwrap()
            .traf()
            .unwrap()
            .tfdt()
            .unwrap()
            .base_media_decode_time(),
        want
    );
}

#[test]
fn passthrough_errors_are_reported() {
    let ctx = Context::background();
    assert!(passthrough_streaming(&ctx, Cursor::new(Vec::new()), &mut std::io::sink()).is_err());
    let good = concat(&[&test_init("audio", 44100, &[]), &test_fragment(1, 1, 0)]);
    assert!(passthrough_streaming(&ctx, Cursor::new(good[..good.len() - 3].to_vec()), &mut std::io::sink()).is_err());
    let (cancelled, cancel) = ctx.with_cancel();
    cancel.cancel();
    let e = passthrough_streaming(&cancelled, Cursor::new(good.clone()), &mut std::io::sink()).unwrap_err();
    assert!(bad_apple_core::is::<CtxError>(&e), "{e}");
    assert!(passthrough_streaming(&ctx, Cursor::new(good.clone()), &mut FailWriter).is_err());
    let mut w = FailAfter {
        n: test_init("audio", 44100, &[]).len(),
        written: 0,
    };
    assert!(passthrough_streaming(&ctx, Cursor::new(good), &mut w).is_err());
}

#[test]
fn the_no_senc_error_is_recognised_by_identity_message_and_wrapping() {
    assert!(is_no_senc_box(&anyhow::Error::new(NoSencBox)));
    assert!(is_no_senc_box(&anyhow::anyhow!("no senc box in traf")));
    assert!(is_no_senc_box(&bad_apple_core::wrap(
        "x",
        anyhow::Error::new(NoSencBox)
    )));
    assert!(!is_no_senc_box(&anyhow::anyhow!("other")));
}

#[test]
fn normalising_a_bare_fragment_keeps_its_decode_time() {
    use bad_apple_mp4::{Box as B, Moof, Tfdt, Tfhd, Traf};
    let traf = Traf {
        children: vec![B::Tfhd(Tfhd::create(7)), B::Tfdt(Tfdt::create(441000))],
    };
    let mut frag = Fragment::new();
    frag.add_child(B::Moof(Moof {
        children: vec![B::Traf(traf)],
        start_pos: 0,
    }));
    normalise_audio_frag(&mut frag);
    let traf = frag.moof().unwrap().traf().unwrap();
    assert_eq!(
        traf.tfdt().unwrap().base_media_decode_time(),
        441000,
        "seek streams need absolute decode times"
    );
    assert_eq!((traf.tfhd().unwrap().track_id, traf.tfdt().unwrap().version), (1, 1));
}
