#![no_main]
//! `FuzzMVLiveIndex`: arbitrary bytes, split at arbitrary points as FFmpeg's output would arrive, must never panic
//! the index or any of its queries.

use bad_apple_streams::aacstream::mvindex::MvLiveIndex;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (&[u8], u8)| {
    let (data, split) = input;
    let ix = MvLiveIndex::new();
    let step = usize::from(split) % 64 + 1;
    for chunk in data.chunks(step) {
        ix.write(chunk);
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
});
