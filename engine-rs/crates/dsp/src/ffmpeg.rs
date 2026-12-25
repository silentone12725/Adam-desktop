//! `core/ffmpeg`: audio transcoding stages built on the system `ffmpeg`.
//!
//! The binaural pipeline is the Linux equivalent of DTS Sound Unbound's HRTF renderer and Dolby's headphone virtualizer:
//!
//! - HRTF mode (preferred): each channel of the 7.1 bed is convolved with its speaker position's impulse response (MIT
//!   KEMAR from libmysofa's SOFA file, or a user's 14-channel HeSuVi WAV at `~/.config/adam/hrtf.wav`) by FFmpeg's
//!   `headphone` filter and summed to binaural stereo.
//! - Crossfeed (fallback): an ITU-R BS.775-3 downmix followed by Bauer's `bs2b` crossfeed.
//!
//! The output is fragmented MP4 with AAC LC at 256 kbps, suitable for MSE.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Result, anyhow, bail};
use bad_apple_core::context::Context;
use bad_apple_core::pipeline::Source;
use serde::{Deserialize, Serialize};

use crate::autoeq::AutoEq;
use crate::proc::{Watch, exit_text, look_path_in, wait_shared};

// ── the binaural source ──

/// The fallback `-af` for multichannel input: an ITU-R BS.775 downmix, `bs2b` crossfeed and a 48 kHz resample.
pub const CROSSFEED_FILTER: &str = "pan=stereo|FL<FL+0.707*FC+0.707*BL+0.707*SL+0.1*LFE|FR<FR+0.707*FC+0.707*BR+0.707*SR+0.1*LFE,bs2b=profile=default,aresample=48000";

/// The `-af` for stereo input: crossfeed only.
pub const STEREO_FILTER: &str = "bs2b=profile=default,aresample=48000";

/// What a source looks things up in: the search path for `ffmpeg`, the saved EQ and the HRTF set.
#[derive(Clone)]
pub struct Env {
    /// `None` is the process's `PATH`.
    pub search_path: Option<OsString>,
    pub autoeq: Arc<AutoEq>,
    pub hrtf: Arc<HrtfCache>,
}

impl Env {
    /// The engine's own: `PATH`, `~/.config/adam/eq.json` and the system SOFA file.
    pub fn system() -> Env {
        static SYSTEM: OnceLock<Env> = OnceLock::new();
        SYSTEM
            .get_or_init(|| Env {
                search_path: None,
                autoeq: Arc::new(AutoEq::new()),
                hrtf: HrtfCache::system(),
            })
            .clone()
    }

    /// Whether an `ffmpeg` binary can be found.
    pub fn has_ffmpeg(&self) -> bool {
        self.ffmpeg().is_some()
    }

    /// The `ffmpeg` binary this environment finds, if any.
    pub fn ffmpeg_path(&self) -> Option<PathBuf> {
        self.ffmpeg()
    }

    fn ffmpeg(&self) -> Option<PathBuf> {
        let env = std::env::var_os("PATH");
        look_path_in("ffmpeg", self.search_path.as_deref().or(env.as_deref()))
    }

    /// `eqFilterChain`: the FFmpeg fragment for the saved EQ, or "" when none is set or it cannot be read.
    pub fn eq_filter_chain(&self) -> String {
        self.autoeq.active_now().ffmpeg_chain()
    }

    /// `appendEQ`: the EQ chain after an existing filter string.
    pub fn append_eq(&self, base: &str) -> String {
        let eq = self.eq_filter_chain();
        if eq.is_empty() {
            base.to_owned()
        } else {
            format!("{base},{eq}")
        }
    }
}

/// `BinauralSource`: wraps an audio source and transcodes it to binaural stereo AAC.
pub struct BinauralSource {
    inner: Arc<dyn Source>,
    is_stereo: bool,
    env: Env,
}

impl BinauralSource {
    /// `NewBinauralSource`: for a multichannel (EC-3 7.1) source. HRTF convolution is tried first; crossfeed is the fallback.
    pub fn new(inner: Arc<dyn Source>) -> BinauralSource {
        BinauralSource::with_env(inner, false, Env::system())
    }

    /// `NewBinauralStereoSource`: for a stereo source (ALAC): `bs2b` only, no pan matrix and no HRTF.
    pub fn new_stereo(inner: Arc<dyn Source>) -> BinauralSource {
        BinauralSource::with_env(inner, true, Env::system())
    }

    pub fn with_env(inner: Arc<dyn Source>, is_stereo: bool, env: Env) -> BinauralSource {
        BinauralSource { inner, is_stereo, env }
    }

    /// `streamHRTF`: `multich` mode uses one 14-channel WAV, `stereo` mode one stereo IR per speaker.
    pub fn stream_hrtf(&self, ctx: &Context, w: &mut dyn Write, hrtf: &HrtfSet) -> Result<()> {
        if hrtf.mode == "multich" {
            self.stream_hrtf_multich(ctx, w, hrtf)
        } else {
            self.stream_hrtf_stereo(ctx, w, hrtf)
        }
    }

    fn stream_hrtf_multich(&self, ctx: &Context, w: &mut dyn Write, hrtf: &HrtfSet) -> Result<()> {
        let af = self.env.append_eq("aresample=48000");
        let fc = format!("[0:a][1:a]headphone=map='FL|FC|FR|BL|BR|SL|SR':hrir=multich,loudnorm,{af}");
        let mut args = strings(&["-v", "error", "-i", "pipe:0", "-i"]);
        args.push(hrtf.multich_wav.clone());
        args.extend(strings(&["-filter_complex"]));
        args.push(fc);
        args.extend(output_args());
        self.run_ffmpeg(ctx, w, &args)
    }

    /// `streamHRTFStereo`: per-channel HRTF convolution, the equivalent of `DtsHrtfEnc::ProcessSingleBlock` for the 7.1 bed.
    /// Input 0 is the piped EC-3 and inputs 1 to 8 are the impulse-response WAVs for FL FR FC BL BR SL SR LFE.
    fn stream_hrtf_stereo(&self, ctx: &Context, w: &mut dyn Write, hrtf: &HrtfSet) -> Result<()> {
        const ORDER: [&str; 8] = ["FL", "FR", "FC", "BL", "BR", "SL", "SR", "LFE"];
        let mut args = strings(&["-v", "error", "-i", "pipe:0"]);
        for ch in ORDER {
            args.push("-i".into());
            args.push(hrtf.ir_paths.get(ch).cloned().unwrap_or_default());
        }
        let mut fc = String::new();
        for i in 0..=ORDER.len() {
            fc += &format!("[{i}:a]");
        }
        fc += "headphone=map='FL|FR|FC|BL|BR|SL|SR|LFE':hrir=stereo,loudnorm,";
        fc += &self.env.append_eq("aresample=48000");
        args.push("-filter_complex".into());
        args.push(fc);
        args.extend(output_args());
        self.run_ffmpeg(ctx, w, &args)
    }

    /// `streamCrossfeedFilter`: renders with the given `-af`, with the saved EQ appended.
    fn stream_crossfeed_filter(&self, ctx: &Context, w: &mut dyn Write, af: &str) -> Result<()> {
        let mut args = strings(&["-v", "error", "-i", "pipe:0", "-af"]);
        args.push(self.env.append_eq(af));
        args.extend(output_args());
        self.run_ffmpeg(ctx, w, &args)
    }

    /// `runFFmpeg`: pipes the inner source through ffmpeg with the given arguments.
    pub fn run_ffmpeg(&self, ctx: &Context, w: &mut dyn Write, args: &[String]) -> Result<()> {
        let Some(path) = self.env.ffmpeg() else {
            bail!("binaural: ffmpeg: exec: \"ffmpeg\": executable file not found in $PATH");
        };
        let mut child = bad_apple_appdir::command(path)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow!("binaural: ffmpeg: {e}"))?;
        let mut stdin = child.stdin.take().expect("piped");
        let mut stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let child = Arc::new(Mutex::new(child));
        let watch = Watch::new(ctx, child.clone());

        let (inner, ictx) = (self.inner.clone(), ctx.clone());
        let feeder = std::thread::spawn(move || {
            let r = inner.stream(&ictx, &mut stdin);
            drop(stdin); // the end of input
            r
        });
        let errs = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });

        // ffmpeg's stdout is the output, whatever its size.
        let mut buf = vec![0u8; 64 << 10];
        let mut write_err: Option<io::Error> = None;
        loop {
            match stdout.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Err(e) = w.write_all(&buf[..n]) {
                        write_err = Some(e);
                        let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let status = wait_shared(&child);
        let killed = watch.finish();
        let stderr_text = errs.join().unwrap_or_default();

        let run_err: Option<String> = if let Some(e) = write_err {
            Some(e.to_string())
        } else if killed && ctx.err().is_some() {
            ctx.err().map(|e| e.to_string())
        } else {
            match status {
                Ok(s) if s.success() => None,
                Ok(s) => Some(exit_text(s)),
                Err(e) => Some(e.to_string()),
            }
        };
        if let Some(err) = run_err {
            // The inner source stops with a closed pipe once ffmpeg's stdin is gone; nothing waits on it here.
            let se = stderr_text.trim();
            return Err(if se.is_empty() {
                anyhow!("binaural: ffmpeg: {err}")
            } else {
                anyhow!("binaural: ffmpeg: {err} ({se})")
            });
        }
        match feeder.join() {
            Ok(Err(e)) if !is_eof(&e) && !is_closed_pipe(&e) => Err(anyhow!("binaural: inner source: {e}")),
            Ok(_) => Ok(()),
            Err(_) => Err(anyhow!("binaural: inner source: panic")),
        }
    }
}

/// An Atmos stream decoded to its bed (5.1 or 7.1 float WAV), for a player that places the speakers itself. FFmpeg only
/// decodes here: no filters and no re-encoding, so the audio starts as soon as the first of it arrives.
pub struct BedSource(BinauralSource);

impl BedSource {
    pub fn new(inner: Arc<dyn Source>) -> BedSource {
        BedSource(BinauralSource::new(inner))
    }
}

impl Source for BedSource {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        let args = strings(&[
            "-v",
            "error",
            "-i",
            "pipe:0",
            "-c:a",
            "pcm_f32le",
            "-f",
            "wav",
            "pipe:1",
        ]);
        self.0.run_ffmpeg(ctx, w, &args)
    }
}

impl Source for BinauralSource {
    /// `Stream`: transcodes the inner source to binaural stereo AAC and writes fragmented MP4 to `w`.
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        if self.env.ffmpeg().is_none() {
            bail!("binaural: ffmpeg not found in PATH: exec: \"ffmpeg\": executable file not found in $PATH");
        }
        // Stereo input: crossfeed only.
        if self.is_stereo {
            return self.stream_crossfeed_filter(ctx, w, STEREO_FILTER);
        }
        let hrtf = match self.env.hrtf.get() {
            Ok(h) => h,
            Err(e) => {
                eprintln!("binaural: HRTF extraction failed ({e}), using crossfeed fallback");
                None
            }
        };
        match hrtf {
            Some(h) => self.stream_hrtf(ctx, w, &h),
            None => self.stream_crossfeed_filter(ctx, w, CROSSFEED_FILTER),
        }
    }
}

fn strings(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

/// The encoder and container arguments every stage ends with.
fn output_args() -> Vec<String> {
    strings(&[
        "-acodec",
        "aac",
        "-b:a",
        "256k",
        "-movflags",
        "frag_keyframe+empty_moov+default_base_moof",
        "-f",
        "mp4",
        "pipe:1",
    ])
}

fn is_eof(e: &anyhow::Error) -> bool {
    e.chain()
        .filter_map(|c| c.downcast_ref::<io::Error>())
        .any(|io| io.kind() == io::ErrorKind::UnexpectedEof)
}

fn is_closed_pipe(e: &anyhow::Error) -> bool {
    e.chain()
        .filter_map(|c| c.downcast_ref::<io::Error>())
        .any(|io| io.kind() == io::ErrorKind::BrokenPipe)
}

// ── HRTF ──

/// The canonical MIT KEMAR SOFA location installed by libmysofa.
pub const SOFA_PATH: &str = "/usr/share/libmysofa/MIT_KEMAR_normal_pinna.sofa";

/// The 7.1 ITU-R BS.775-3 speaker positions in SOFA azimuth convention (0° front, 90° left, counter-clockwise).
pub const HRTF_7_1: [(&str, f64, f64); 8] = [
    ("FL", 30.0, 0.0),  // front-left 30° left
    ("FR", 330.0, 0.0), // front-right 30° right
    ("FC", 0.0, 0.0),   // centre
    ("BL", 110.0, 0.0), // back-left 110° left
    ("BR", 250.0, 0.0), // back-right 110° right
    ("SL", 90.0, 0.0),  // side-left 90° left
    ("SR", 270.0, 0.0), // side-right 90° right
    ("LFE", 0.0, 0.0),  // the LFE uses the front response (it is low-passed anyway)
];

/// HRTF impulse-response data for the binaural renderer. Mode `stereo`: one stereo WAV per channel, extracted from a SOFA
/// dataset. Mode `multich`: one 14-channel WAV in HeSuVi layout (FL FR FC BL BR SL SR, L+R each).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HrtfSet {
    pub mode: String,
    pub ir_paths: BTreeMap<String, String>,
    pub multich_wav: String,
    /// "kemar", "custom", ...
    pub preset_name: String,
    pub sample_rate: i64,
}

/// `GetHRTFSet`'s once-per-process cache, over given directories.
pub struct HrtfCache {
    config_dir: PathBuf,
    cache_dir: PathBuf,
    sofa: PathBuf,
    cell: OnceLock<std::result::Result<Option<Arc<HrtfSet>>, String>>,
}

impl HrtfCache {
    /// The engine's: `~/.config/adam/hrtf.wav`, `~/.cache/adam/hrtf` and [`SOFA_PATH`].
    pub fn system() -> Arc<HrtfCache> {
        HrtfCache::with(
            bad_apple_appdir::config(),
            bad_apple_appdir::cache().join("hrtf"),
            PathBuf::from(SOFA_PATH),
        )
    }

    pub fn with(config_dir: PathBuf, cache_dir: PathBuf, sofa: PathBuf) -> Arc<HrtfCache> {
        Arc::new(HrtfCache {
            config_dir,
            cache_dir,
            sofa,
            cell: OnceLock::new(),
        })
    }

    /// `GetHRTFSet`, in priority order: the user's `hrtf.wav` (multich), the system SOFA extracted per channel (stereo), or
    /// none (the crossfeed fallback). The answer, error included, is kept for the life of the cache.
    pub fn get(&self) -> Result<Option<Arc<HrtfSet>>> {
        self.cell
            .get_or_init(|| self.detect())
            .clone()
            .map_err(|e| anyhow!("{e}"))
    }

    fn detect(&self) -> std::result::Result<Option<Arc<HrtfSet>>, String> {
        // Priority 1: a user-provided HeSuVi-format 14-channel WAV.
        let custom = self.config_dir.join("hrtf.wav");
        if custom.exists() {
            match wav_sample_rate(&custom) {
                Ok(sr) => {
                    return Ok(Some(Arc::new(HrtfSet {
                        mode: "multich".into(),
                        multich_wav: custom.to_string_lossy().into_owned(),
                        preset_name: "custom".into(),
                        sample_rate: sr,
                        ..Default::default()
                    })));
                }
                Err(e) => eprintln!(
                    "hrtf: custom WAV at {} unreadable ({e}), falling back to SOFA",
                    custom.display()
                ),
            }
        }
        // Priority 2: the system SOFA (MIT KEMAR).
        if !self.sofa.exists() {
            return Ok(None); // silent crossfeed fallback
        }
        match self.extract(&self.sofa) {
            Ok(mut s) => {
                s.mode = "stereo".into();
                s.preset_name = "kemar".into();
                Ok(Some(Arc::new(s)))
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// `extractHRTFSet`: the 7.1 impulse responses of a SOFA file as per-channel WAVs in the cache directory, skipped when a
    /// stamp says they were made from this very file.
    pub fn extract(&self, sofa: &Path) -> Result<HrtfSet> {
        std::fs::create_dir_all(&self.cache_dir).map_err(|e| anyhow!("hrtf: cache dir: {e}"))?;
        let dir = &self.cache_dir;
        let meta = std::fs::metadata(sofa).map_err(|e| anyhow!("hrtf: stat: {e}"))?;
        let sofa_str = sofa.to_string_lossy().into_owned();
        let mod_ns = mod_nanos(&meta);

        let stamp = dir.join("stamp.json");
        if let Ok(raw) = std::fs::read(&stamp)
            && let Ok(rec) = serde_json::from_slice::<StampRecord>(&raw)
            && rec.sofa_path == sofa_str
            && rec.mod_ns == mod_ns
            && let Some(paths) = collect_wav_paths(dir)
        {
            return Ok(HrtfSet {
                mode: "stereo".into(),
                ir_paths: paths,
                sample_rate: rec.sr,
                ..Default::default()
            });
        }

        let (ir, sr) = read_sofa_data(sofa).map_err(|e| anyhow!("hrtf: read sofa: {e}"))?;
        let mut paths = BTreeMap::new();
        for (name, az, el) in HRTF_7_1 {
            let idx = nearest_sofa_measurement(&ir.positions, az, el);
            let wav = dir.join(format!("{name}.wav"));
            write_stereo_wav(&wav, &ir.ir_left[idx], &ir.ir_right[idx], sr)
                .map_err(|e| anyhow!("hrtf: write {name}: {e}"))?;
            paths.insert(name.to_owned(), wav.to_string_lossy().into_owned());
        }
        let rec = StampRecord {
            sofa_path: sofa_str,
            mod_ns,
            sr,
        };
        if let Ok(raw) = serde_json::to_vec(&rec) {
            let _ = std::fs::write(&stamp, raw);
        }
        Ok(HrtfSet {
            mode: "stereo".into(),
            ir_paths: paths,
            sample_rate: sr,
            ..Default::default()
        })
    }
}

fn mod_nanos(m: &std::fs::Metadata) -> i64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as i64)
}

/// Serialised to `stamp.json` to detect SOFA file changes.
#[derive(Serialize, Deserialize)]
pub struct StampRecord {
    pub sofa_path: String,
    pub mod_ns: i64,
    #[serde(rename = "sample_rate")]
    pub sr: i64,
}

/// `wavSampleRate`: the sample rate from bytes 24 to 27 of a WAV header.
pub fn wav_sample_rate(path: &Path) -> Result<i64> {
    let mut f = std::fs::File::open(path)?;
    let mut buf = [0u8; 28];
    f.read_exact(&mut buf).map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            anyhow!("unexpected EOF")
        } else {
            anyhow!("{e}")
        }
    })?;
    let sr = u32::from_le_bytes(buf[24..28].try_into().expect("four bytes"));
    if sr == 0 {
        bail!("invalid sample rate 0 in WAV header");
    }
    Ok(i64::from(sr))
}

/// `collectWAVPaths`: the eight channel WAVs, when all of them exist.
pub fn collect_wav_paths(dir: &Path) -> Option<BTreeMap<String, String>> {
    let mut paths = BTreeMap::new();
    for (name, _, _) in HRTF_7_1 {
        let p = dir.join(format!("{name}.wav"));
        if !p.exists() {
            return None;
        }
        paths.insert(name.to_owned(), p.to_string_lossy().into_owned());
    }
    Some(paths)
}

/// Parsed SOFA impulse responses, indexed `[measurement][tap]`.
#[derive(Debug, Default)]
pub struct SofaIrData {
    pub ir_left: Vec<Vec<f64>>,
    pub ir_right: Vec<Vec<f64>>,
    /// `[measurement]` as (azimuth, elevation).
    pub positions: Vec<[f64; 2]>,
}

const PY_SCRIPT: &str = r#"
import sys, struct, h5py, numpy as np
path = sys.argv[1]
with h5py.File(path, 'r') as f:
    ir  = np.array(f['Data.IR'], dtype=np.float64)        # [M,2,N]
    pos = np.array(f['SourcePosition'], dtype=np.float64)  # [M,3]
    sr  = int(np.array(f['Data.SamplingRate']).flatten()[0])
M, _, N = ir.shape
sys.stdout.buffer.write(b'SOFA')
sys.stdout.buffer.write(struct.pack('<iii', M, N, sr))
sys.stdout.buffer.write(ir.tobytes())                 # M*2*N float64, C-order
sys.stdout.buffer.write(pos[:, :2].astype(np.float64).tobytes())  # M*2 float64
"#;

/// `readSOFAData`: shells out to Python and h5py to parse the SOFA HDF5 file; the blob it writes is read by
/// [`parse_sofa_blob`].
pub fn read_sofa_data(sofa: &Path) -> Result<(SofaIrData, i64)> {
    let mut script = tempfile::Builder::new().prefix("adam_sofa_").suffix(".py").tempfile()?;
    script.write_all(PY_SCRIPT.as_bytes())?;
    script.flush()?;
    let out = bad_apple_appdir::command("python3")
        .arg("-I")
        .arg(script.path())
        .arg(sofa)
        .output()
        .map_err(|e| anyhow!("python3 sofa reader: {e}"))?;
    if !out.status.success() {
        bail!(
            "python3 sofa reader: {} ({})",
            exit_text(out.status),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    parse_sofa_blob(&out.stdout)
}

/// `parseSOFABlob`: the binary blob the script writes: `SOFA`, i32 M, N and sample rate, then `M*2*N` f64 impulse responses
/// (measurement-major, ear L then R, tap innermost) and `M*2` f64 azimuth and elevation, all little-endian.
pub fn parse_sofa_blob(raw: &[u8]) -> Result<(SofaIrData, i64)> {
    if raw.len() < 16 || &raw[..4] != b"SOFA" {
        bail!("hrtf: invalid sofa blob (len={})", raw.len());
    }
    let i32_at = |o: usize| i64::from(i32::from_le_bytes(raw[o..o + 4].try_into().expect("four bytes")));
    let (m, n, sr) = (i32_at(4), i32_at(8), i32_at(12));
    // The dimensions come from a SOFA file that may be user-supplied. They are bounded before they size an allocation: a
    // crafted header would otherwise overflow the length check and ask for gigabytes.
    const MAX: i64 = 1 << 16;
    if m <= 0 || n <= 0 || sr <= 0 || m > MAX || n > MAX {
        bail!("hrtf: implausible sofa dimensions (M={m} N={n} sr={sr})");
    }
    let (mu, nu) = (m as usize, n as usize);
    let want = mu * 2 * nu * 8 + mu * 2 * 8;
    if raw.len() < 16 + want {
        bail!("hrtf: blob too short (have {}, need {})", raw.len(), 16 + want);
    }
    let mut off = 16;
    let mut f64_at = || {
        let v = f64::from_le_bytes(raw[off..off + 8].try_into().expect("eight bytes"));
        off += 8;
        v
    };
    let mut d = SofaIrData::default();
    for _ in 0..mu {
        d.ir_left.push((0..nu).map(|_| f64_at()).collect());
        d.ir_right.push((0..nu).map(|_| f64_at()).collect());
    }
    for _ in 0..mu {
        let az = f64_at();
        let el = f64_at();
        d.positions.push([az, el]);
    }
    Ok((d, sr))
}

/// `nearestSOFAMeasurement`: the index of the measurement nearest (Euclidean, in degrees) to the target; 0 when there are
/// none. An azimuth is the shorter way round, so 359° is one degree from 0°.
pub fn nearest_sofa_measurement(positions: &[[f64; 2]], target_az: f64, target_el: f64) -> usize {
    let (mut best, mut best_dist) = (0, f64::MAX);
    for (i, p) in positions.iter().enumerate() {
        let mut daz = (p[0] - target_az).abs() % 360.0;
        if daz > 180.0 {
            daz = 360.0 - daz;
        }
        let d = daz.hypot(p[1] - target_el);
        if d < best_dist {
            best_dist = d;
            best = i;
        }
    }
    best
}

/// `writeStereoWAV`: a two-channel IEEE float-32 WAV for FFmpeg's `headphone` filter (stereo `hrir`), written through a temp
/// file so a failed write never leaves a truncated WAV that the stamp check would later accept.
pub fn write_stereo_wav(path: &Path, left: &[f64], right: &[f64], sr: i64) -> Result<()> {
    let n = left.len();
    if right.len() != n {
        bail!("left and right responses differ in length ({n}, {})", right.len());
    }
    let data_len = n * 2 * 4;
    let mut b: Vec<u8> = Vec::with_capacity(46 + data_len);
    let put16 = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_le_bytes());
    let put32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    b.extend_from_slice(b"RIFF");
    put32(&mut b, (4 + (8 + 18) + (8 + data_len)) as u32); // file size - 8
    b.extend_from_slice(b"WAVE");
    b.extend_from_slice(b"fmt ");
    put32(&mut b, 18); // fmt chunk size (with the 2-byte extension)
    put16(&mut b, 3); // IEEE float
    put16(&mut b, 2); // stereo
    put32(&mut b, sr as u32);
    put32(&mut b, (sr * 2 * 4) as u32); // byte rate
    put16(&mut b, 2 * 4); // block align
    put16(&mut b, 32); // bits per sample
    put16(&mut b, 0); // extension size
    b.extend_from_slice(b"data");
    put32(&mut b, data_len as u32);
    for i in 0..n {
        b.extend_from_slice(&(left[i] as f32).to_le_bytes());
        b.extend_from_slice(&(right[i] as f32).to_le_bytes());
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    {
        let mut o = std::fs::OpenOptions::new();
        o.create(true).write(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(&tmp)?.write_all(&b)?;
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}
