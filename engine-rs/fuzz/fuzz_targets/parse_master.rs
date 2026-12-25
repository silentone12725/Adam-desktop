#![no_main]
// Go's FuzzParseMaster, plus the selection functions on whatever parsed.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(m) = bad_apple_hls::parse_master("https://example.test/a/master.m3u8", data) {
        let _ = m.select_audio_variant(&["audio-alac-stereo-48000-24", "audio-stereo-256"]);
        let _ = m.select_video_variant_with_codec(1080);
        let _ = m.select_alac(false);
        let _ = m.video_heights();
        for v in &m.variants {
            let _ = m.video_fallback(v);
        }
    }
});
