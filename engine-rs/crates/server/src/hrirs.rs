//! The impulse responses the player renders a bed with: the ones the FFmpeg render uses (the user's `hrtf.wav`, else the
//! system SOFA set), read once and brought to the stream's rate. Without either, a modelled head.

use std::io::Cursor;
use std::process::Stdio;
use std::sync::{Arc, OnceLock};

use bad_apple_dsp::ffmpeg::{Env, HrtfSet};
use bad_apple_player::{Hrirs, PcmSource};

use crate::wavstream::WavStream;

/// The order [`Hrirs::measured`] takes, by the extracted files' names.
const NAMES: [&str; 8] = ["FL", "FR", "FC", "LFE", "BL", "BR", "SL", "SR"];
/// The pairs of the custom 14-channel file, in the order the FFmpeg render reads them (the LFE shares the centre's).
const CUSTOM: [usize; 8] = [0, 2, 1, 1, 3, 4, 5, 6];

pub(crate) fn for_rate(rate: u32) -> Arc<Hrirs> {
    static LOADED: OnceLock<Arc<Hrirs>> = OnceLock::new();
    LOADED
        .get_or_init(|| Arc::new(measured(rate).unwrap_or_else(|| Hrirs::model(rate))))
        .clone()
}

fn measured(rate: u32) -> Option<Hrirs> {
    let env = Env::system();
    let ffmpeg = env.ffmpeg_path()?;
    let set: Arc<HrtfSet> = env
        .hrtf
        .get()
        .inspect_err(|e| eprintln!("[spatial] measured head responses unavailable, using a modelled head: {e}"))
        .ok()??;
    // A file resampled to `rate`, as its channels.
    let read = |path: &str| -> Option<Vec<Vec<f32>>> {
        let out = bad_apple_appdir::command(&ffmpeg)
            .args(["-v", "error", "-i", path, "-ar", &rate.to_string()])
            .args(["-c:a", "pcm_f32le", "-f", "wav", "pipe:1"])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        channels(out.stdout)
    };
    let pairs = if set.mode == "multich" {
        let all = read(&set.multich_wav)?;
        CUSTOM
            .iter()
            .map(|&p| Some((all.get(p * 2)?.clone(), all.get(p * 2 + 1)?.clone())))
            .collect::<Option<Vec<_>>>()?
    } else {
        NAMES
            .iter()
            .map(|n| {
                let mut two = read(set.ir_paths.get(*n)?)?.into_iter();
                Some((two.next()?, two.next()?))
            })
            .collect::<Option<Vec<_>>>()?
    };
    Hrirs::measured(pairs)
}

fn channels(wav: Vec<u8>) -> Option<Vec<Vec<f32>>> {
    let mut s = WavStream::open(Cursor::new(wav)).ok()?;
    let n = usize::from(s.format().channels);
    let mut all = Vec::new();
    while s.read_block(&mut all).ok()?.is_some() {}
    Some(
        (0..n)
            .map(|c| {
                all.iter()
                    .skip(c)
                    .step_by(n)
                    .map(|x| *x as f32 / 2_147_483_648.0)
                    .collect()
            })
            .collect(),
    )
}
