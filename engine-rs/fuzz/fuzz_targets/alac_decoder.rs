//! The ALAC decoder's packet call (custom-player-spec.md section 9): a cookie and packets from arbitrary bytes. The
//! wrapper's `catch_unwind` is a backstop; a panic it has to catch is a bug in the decoder worth knowing about, so this
//! target fails on `DecodeError::Panicked`.
#![no_main]

use bad_apple_alac::{AlacCookie, AlacDecoder, DecodeError, SymphoniaDecoder};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() < 24 {
        return;
    }
    let Ok(cookie) = AlacCookie::parse(&data[..24]) else { return };
    let mut d = SymphoniaDecoder::new();
    if d.configure(&cookie).is_err() {
        return;
    }
    let mut out = vec![0i32; cookie.frame_length as usize * usize::from(cookie.num_channels)];
    // the rest is a run of packets, each prefixed by one length byte
    let mut rest = &data[24..];
    while let Some((&len, tail)) = rest.split_first() {
        let n = usize::from(len).min(tail.len());
        let r = d.decode(&tail[..n], &mut out);
        assert_ne!(r, Err(DecodeError::Panicked), "decoder panicked");
        if let Ok(frames) = r {
            assert!(frames <= cookie.frame_length as usize);
        }
        rest = &tail[n..];
    }
});
