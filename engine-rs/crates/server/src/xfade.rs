//! Adaptive crossfade: the length of the fade follows how the playing track ends, as the Electron app's `_xfAnalyzeEnding`
//! does. A song that already fades out gets a short crossfade; one that ends at full level gets a long one.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use crate::engine::Engine;
use crate::gates::playback_cache_qualifier;

const MIN_MS: f32 = 2000.;
const MAX_MS: f32 = 10_000.;
const RATE: usize = 8000;

/// The fade for the track playing now, when its file is wholly cached and FFmpeg is installed.
pub(crate) fn ending_ms(e: &Arc<Engine>) -> Option<u32> {
    let sess = e.pm.as_ref()?.get_session(&e.direct.owner()?)?;
    let qualifier = playback_cache_qualifier(&sess.codec, sess.sample_rate);
    let path = e.disk_cache.as_ref()?.path(&sess.asset_id, &qualifier)?;
    let ff = bad_apple_dsp::ffmpeg::Env::system().ffmpeg_path()?;
    let tail = decode_tail(&ff, Path::new(&path))?;
    (!tail.is_empty()).then(|| fade_ms(&tail))
}

/// The last 12 s as mono samples.
fn decode_tail(ff: &Path, file: &Path) -> Option<Vec<f32>> {
    let out = bad_apple_appdir::command(ff)
        .args(["-v", "error", "-sseof", "-12", "-i"])
        .arg(file)
        .args(["-vn", "-ac", "1", "-ar", &RATE.to_string(), "-f", "f32le", "-"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| {
        out.stdout
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    })
}

/// The last half second's level against the loudest half second: 0.7 and up is an abrupt end, 0.3 and down a faded one.
fn fade_ms(tail: &[f32]) -> u32 {
    let mut peak = 0f32;
    let mut last = 0f32;
    for w in tail.chunks(RATE / 2) {
        last = (w.iter().map(|s| s * s).sum::<f32>() / w.len() as f32).sqrt();
        peak = peak.max(last);
    }
    if peak < 1e-4 {
        return MIN_MS as u32;
    }
    let f = ((last / peak - 0.3) / 0.4).clamp(0., 1.);
    (MIN_MS + (MAX_MS - MIN_MS) * f).round() as u32
}

#[cfg(test)]
mod tests {
    use super::{RATE, fade_ms};

    #[test]
    fn an_abrupt_end_fades_long_and_a_faded_one_short() {
        assert_eq!(fade_ms(&vec![0.5; RATE * 4]), 10_000);
        let mut faded = vec![0.5; RATE * 3];
        faded.extend(vec![0.01; RATE]);
        assert_eq!(fade_ms(&faded), 2000);
        let mut half = vec![0.5; RATE * 3];
        half.extend(vec![0.25; RATE]);
        assert_eq!(fade_ms(&half), 6000);
        assert_eq!(fade_ms(&vec![0.; RATE]), 2000, "silence");
    }
}
