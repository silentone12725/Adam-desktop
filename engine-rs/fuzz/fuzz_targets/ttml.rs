#![no_main]
//! TTML conversion must never panic, whatever the document: every malformed one is an error.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(s) = std::str::from_utf8(data) else { return };
    let _ = bad_apple_lyrics::ttml_to_lrc(s);
    let _ = bad_apple_lyrics::ttml_to_srt(s);
    let _ = bad_apple_lyrics::ttml_to_vtt(s);
});
