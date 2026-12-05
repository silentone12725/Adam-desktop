#![no_main]
// Go's FuzzParseMedia: any bytes must parse or be refused, never panic or hang. The CBCS parser shares the
// decoder, so it is fed the same input.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = bad_apple_hls::parse_media("https://example.test/a/p.m3u8", data);
    let _ = bad_apple_hls::parse_media_cbcs("https://example.test/a/p.m3u8", data);
});
