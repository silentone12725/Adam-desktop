//! The ALAC fragment reader (custom-player-spec.md section 9): any bytes, as a file the cache might hold. Malformed
//! `trun`/`tfhd`/`moof` input must come out as an error, never a panic, a hang or an unbounded allocation. The packets it
//! does produce are also decoded, so the whole read path (index, seek, trim, decode) runs on the same input.
#![no_main]

use std::io::Cursor;

use bad_apple_alac::{FragmentReader, PcmStream, SymphoniaDecoder};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // the packet iterator alone
    if let Ok(mut r) = FragmentReader::open(Cursor::new(data)) {
        let mut n = 0;
        while let Ok(Some(p)) = r.next_packet() {
            assert!(!p.data.is_empty());
            n += 1;
            if n > 256 {
                break;
            }
        }
        let target = data.iter().take(8).fold(0u64, |a, b| (a << 8) | u64::from(*b));
        let _ = r.seek_to_frame(target % 1_000_000);
        let _ = r.next_packet();
    }
    // reader + decoder + trim
    if let Ok(mut s) = PcmStream::open(Cursor::new(data), SymphoniaDecoder::new()) {
        let mut out = Vec::new();
        for _ in 0..32 {
            out.clear();
            match s.read_block(&mut out) {
                Ok(Some(b)) => assert_eq!(out.len(), b.frames * usize::from(s.info().channels)),
                _ => break,
            }
        }
        let _ = s.seek(data.len() as u64);
        out.clear();
        let _ = s.read_block(&mut out);
    }
});
