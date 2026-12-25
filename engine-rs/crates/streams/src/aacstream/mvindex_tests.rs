//! `mvindex_test.go` and `mvindex_fuzz_test.go`.

use std::sync::mpsc::channel;
use std::time::Duration;

use bad_apple_mp4::{Fragment, InitSegment, Sample};

use super::mvindex::*;

/// A remux-shaped fMP4 (`ftyp` and `moov`, then a `moof` and `mdat` per fragment) with the expected init size and each
/// fragment's `(time, moof offset)`.
fn build_mv_stream(timescale: u32, dec_times: &[u64]) -> (Vec<u8>, i64, Vec<f64>, Vec<i64>) {
    let mut init = InitSegment::create_empty();
    init.add_empty_track(timescale, "video", "und");
    let mut buf = init.encode_to_vec().unwrap();
    let init_size = buf.len() as i64;
    let (mut times, mut offsets) = (Vec::new(), Vec::new());
    for (i, &dt) in dec_times.iter().enumerate() {
        let mut frag = Fragment::create(i as u32 + 1, 1);
        frag.add_full_sample(
            Sample {
                flags: 0,
                dur: 1000,
                size: 6,
                composition_time_offset: 0,
            },
            dt,
            &[0, 1, 2, 3, 4, 5],
        );
        offsets.push(buf.len() as i64); // the moof is the first box of the fragment
        times.push(dt as f64 / f64::from(timescale));
        buf.extend(frag.encode_to_vec().unwrap());
    }
    (buf, init_size, times, offsets)
}

fn feed_chunked(ix: &MvDecIndexer, data: &[u8], chunk: usize) {
    for c in data.chunks(chunk) {
        ix.feed(c);
    }
}

#[test]
fn the_index_is_correct_and_does_not_depend_on_how_the_stream_is_chunked() {
    let dec = [0u64, 1000, 2000, 3000, 4000];
    let (stream, init_size, want_times, want_offsets) = build_mv_stream(1000, &dec);
    for chunk in [1, 2, 3, 7, 64, 1024, stream.len()] {
        let ix = MvDecIndexer::new();
        feed_chunked(&ix, &stream, chunk);
        assert!(!ix.disabled(), "chunk={chunk}: disabled on valid input");
        let sh = ix.shared.read().unwrap();
        assert_eq!(sh.timescale, 1000, "chunk={chunk}");
        assert_eq!(sh.init_size, init_size, "chunk={chunk}");
        assert_eq!(sh.frags.len(), dec.len(), "chunk={chunk}");
        for (i, f) in sh.frags.iter().enumerate() {
            assert_eq!(f.off, want_offsets[i], "chunk={chunk} frag#{i}");
            assert_eq!(f.t, want_times[i], "chunk={chunk} frag#{i}");
        }
    }
}

#[test]
fn lookup_returns_the_latest_fragment_at_or_before_the_time_with_its_end() {
    let dec = [0u64, 2000, 4000, 6000];
    let (stream, init_size, _, offsets) = build_mv_stream(1000, &dec);
    let m = MvLiveIndex::new();
    m.write(&stream);
    assert_eq!(m.init_size(), Some(init_size));
    // The end of each fragment is the next moof's offset; the last is unbounded.
    for i in 0..dec.len() {
        let f = m.lookup(dec[i] as f64 / 1000.0).expect("fragment start");
        assert_eq!(f.off, offsets[i]);
        assert_eq!(f.end, if i + 1 < dec.len() { offsets[i + 1] } else { 0 }, "frag {i}");
    }
    let cases: [(f64, Option<usize>); 8] = [
        (-1.0, None),
        (0.0, Some(0)),
        (1.5, Some(0)),
        (2.0, Some(1)),
        (3.9, Some(1)),
        (4.0, Some(2)),
        (6.0, Some(3)),
        (99.0, Some(3)),
    ];
    for (t, want) in cases {
        match (m.lookup(t), want) {
            (None, None) => {}
            (Some(f), Some(w)) => assert_eq!(f.off, offsets[w], "Lookup({t})"),
            (got, want) => panic!("Lookup({t}) = {got:?}, want {want:?}"),
        }
    }
    // The availability test a handler uses: complete and fully downloaded.
    let f2 = m.lookup(4.0).unwrap();
    let written = f2.end;
    assert!(f2.end > 0 && f2.end <= written, "seekable when written >= end");
    let written = f2.end - 1;
    assert!(!(f2.end > 0 && f2.end <= written), "not seekable when written < end");
}

#[test]
fn lookup_complete_falls_back_to_an_earlier_complete_fragment() {
    let dec = [0u64, 2000, 4000, 6000];
    let (stream, _, _, offsets) = build_mv_stream(1000, &dec);
    let m = MvLiveIndex::new();
    m.write(&stream);
    let all = stream.len() as i64;
    assert_eq!(m.lookup_complete(5.0, all).unwrap().off, offsets[2]);
    // Only the first two fragments written: frag 2's end is beyond `written`.
    assert_eq!(m.lookup_complete(5.0, offsets[2]).unwrap().off, offsets[1]);
    // Only fragment 0 complete.
    assert_eq!(m.lookup_complete(5.0, offsets[2] - 1).unwrap().off, offsets[0]);
    assert!(m.lookup_complete(-1.0, all).is_none(), "before the first fragment");
}

#[test]
fn a_fragment_is_ready_by_index_only_when_fully_written() {
    let (stream, init_size, _, offsets) = build_mv_stream(1000, &[0, 1000, 2000, 3000]);
    let total = stream.len() as i64;
    let idx = MvLiveIndex::new();
    idx.write(&stream);
    idx.finalize(total); // the last fragment has no following moof
    assert!(idx.frag_by_index(-1, total).is_none());
    let n = idx.frag_count() as i64;
    assert!(idx.frag_by_index(n, total).is_none(), "n == FragCount");
    let f0 = idx.frag_by_index(0, total).expect("fragment 0");
    assert_eq!(f0.off, offsets[0]);
    assert!(f0.off >= init_size);
    let f1 = idx.frag_by_index(1, total).expect("fragment 1");
    assert!(idx.frag_by_index(1, f1.end - 1).is_none(), "not yet written");
}

#[test]
fn the_init_size_is_known_once_the_first_moof_is_seen() {
    let (stream, want, _, _) = build_mv_stream(1000, &[0, 1000]);
    let idx = MvLiveIndex::new();
    assert_eq!(idx.init_size(), None, "before any byte");
    idx.write(&stream);
    assert_eq!(idx.init_size(), Some(want));
}

#[test]
fn finalize_ends_the_last_fragment() {
    let (stream, _, _, _) = build_mv_stream(1000, &[0, 1000, 2000]);
    let total = stream.len() as i64;
    let idx = MvLiveIndex::new();
    idx.write(&stream);
    let last = idx.frag_count() as i64 - 1;
    assert!(idx.frag_by_index(last, total).is_none(), "before Finalize");
    idx.finalize(total);
    assert_eq!(idx.frag_by_index(last, total).expect("ready").end, total);
    assert!(idx.frag_by_index(last, total - 1).is_none(), "written < end");
}

#[test]
fn an_index_out_of_range_is_not_found() {
    let (stream, _, _, _) = build_mv_stream(1000, &[0, 1000]);
    let idx = MvLiveIndex::new();
    idx.write(&stream);
    idx.finalize(stream.len() as i64);
    let n = idx.frag_count() as i64;
    for bad in [-1, -100, n, n + 1, n + 100] {
        assert!(idx.frag_by_index(bad, stream.len() as i64).is_none(), "{bad}");
    }
}

#[test]
fn a_forward_seek_beyond_the_index_is_not_past_the_base() {
    let (stream, ..) = build_mv_stream(1000, &[0, 10000, 20000, 30000, 40000]);
    let written = stream.len() as i64;
    let idx = MvLiveIndex::new();
    idx.write(&stream);
    idx.finalize(written);
    let (n, frag) = idx.frag_index_for_time(164.0, written).expect("the last fragment");
    assert!(frag.t < 164.0);
    assert!(
        !(idx.frag_count() > n + 1),
        "no later fragment exists for a forward seek"
    );
}

#[test]
fn a_backward_seek_finds_a_later_fragment_so_the_base_is_past() {
    let dec: Vec<u64> = (0..10).map(|i| i * 10000).collect();
    let (stream, ..) = build_mv_stream(1000, &dec);
    let written = stream.len() as i64;
    let idx = MvLiveIndex::new();
    idx.write(&stream);
    idx.finalize(written);
    let (n, frag) = idx.frag_index_for_time(30.0, written).expect("a fragment");
    assert!(frag.t <= 30.0);
    assert!(idx.frag_count() > n + 1, "a later fragment exists");
}

#[test]
fn the_last_fragment_has_no_later_one_by_count_even_when_done() {
    let (stream, ..) = build_mv_stream(1000, &[0, 10000, 20000]);
    let written = stream.len() as i64;
    let idx = MvLiveIndex::new();
    idx.write(&stream);
    idx.finalize(written);
    let (n, _) = idx.frag_index_for_time(20.0, written).expect("a fragment");
    // The count-based test says false for the last fragment, so a caller must also check that the producer is done.
    assert!(!(idx.frag_count() > n + 1));
}

#[test]
fn a_live_reader_can_bound_an_open_fragment_from_its_mdat_before_the_next_moof() {
    let (stream, _, _, offsets) = build_mv_stream(1000, &[0, 1000, 2000]);
    let m = MvLiveIndex::new();
    // Everything up to, not including, the second moof: fragment 0 is complete in the stream but its end is unknown.
    let cut = offsets[1] as usize;
    m.write(&stream[..cut]);
    assert!(
        m.frag_end_by_index(0).is_none(),
        "the end is unknown before the next moof"
    );
    assert_eq!(m.frag_limit_by_index(0), Some(offsets[1]), "the mdat bounds it");
    assert_eq!(m.parsed_bytes(), cut as i64);
    // Part of fragment 1's moof only: its limit is unknown and the frontier covers what was written.
    m.write(&stream[cut..cut + 5]);
    assert!(m.frag_limit_by_index(1).is_none(), "fragment 1 is not indexed yet");
    assert_eq!(m.parsed_bytes(), cut as i64 + 5);
    // Finish: every limit is the next moof, or the end of the stream.
    m.write(&stream[cut + 5..]);
    m.finalize(stream.len() as i64);
    for (n, want) in [offsets[1], offsets[2], stream.len() as i64].into_iter().enumerate() {
        assert_eq!(m.frag_limit_by_index(n as i64), Some(want), "frag {n}");
    }
}

fn fz_box(typ: &str, payload: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(8 + payload.len());
    b.extend(((8 + payload.len()) as u32).to_be_bytes());
    b.extend(typ.as_bytes());
    b.extend(payload);
    b
}

#[test]
fn a_header_only_box_is_consumed_not_read_for_ever() {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let ix = MvLiveIndex::new();
        ix.write(&fz_box("free", &[]));
        ix.write(&[fz_box("moov", &[]), fz_box("moof", &[])].concat());
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(2))
        .expect("the indexer spun for ever on a header-only box");
}

/// The Go fuzz seeds, and some of their splits, as plain tests: no input may panic the index or a query.
#[test]
fn the_fuzz_seeds_never_panic_the_index() {
    let mut seed = fz_box("ftyp", b"isom\x00\x00\x02\x00");
    seed.extend(fz_box("moov", &[]));
    seed.extend(fz_box("moof", &fz_box("traf", &[])));
    seed.extend(fz_box("mdat", &[0; 32]));
    let big = vec![
        0, 0, 0, 1, b'm', b'o', b'o', b'f', 255, 255, 255, 255, 255, 255, 255, 255,
    ];
    for (data, split) in [(seed, 7u8), (big, 3), (Vec::new(), 1)] {
        let ix = MvLiveIndex::new();
        let step = usize::from(split) % 64 + 1;
        for c in data.chunks(step) {
            ix.write(c);
        }
        let w = data.len() as i64;
        ix.init_size();
        ix.lookup(1.5);
        ix.lookup_complete(1.5, w);
        ix.frag_by_index(0, w);
        ix.frag_by_index(-1, w);
        ix.frag_off_by_index(0);
        ix.frag_end_by_index(0);
        ix.frag_index_for_time(1.5, w);
        ix.all_frag_timings();
        ix.finalize(w);
        ix.frag_count();
        ix.timescale();
    }
}

#[test]
fn a_box_that_cannot_be_walked_switches_the_index_off() {
    let ix = MvDecIndexer::new();
    let mut large = 1u32.to_be_bytes().to_vec();
    large.extend_from_slice(b"free");
    large.extend_from_slice(&16u64.to_be_bytes());
    ix.feed(&large);
    assert!(!ix.disabled(), "a header-only box with a 64-bit size is skipped");
    ix.feed(&[0, 0, 0, 0, b'm', b'd', b'a', b't']);
    assert!(ix.disabled(), "a box that runs to the end of the file");
    ix.feed(&large);
    let oversized = MvDecIndexer::new();
    oversized.feed(&(u32::MAX - 1).to_be_bytes());
    oversized.feed(b"moov");
    for _ in 0..1100 {
        oversized.feed(&[0; 64 * 1024]);
        if oversized.disabled() {
            break;
        }
    }
    assert!(oversized.disabled(), "a misread size cannot collect without end");
}
