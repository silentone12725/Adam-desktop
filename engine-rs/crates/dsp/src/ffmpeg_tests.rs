//! `ffmpeg_pipeline_test.go` and `sofa_blob_test.go`.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_core::pipeline::Source;

use crate::autoeq::{AutoEq, Band, Settings};
use crate::ffmpeg::*;

struct Bytes {
    data: Vec<u8>,
    err: Option<&'static str>,
}

impl Source for Bytes {
    fn stream(&self, _: &Context, w: &mut dyn Write) -> Result<()> {
        w.write_all(&self.data)?;
        match self.err {
            Some(e) => Err(anyhow!("{e}")),
            None => Ok(()),
        }
    }
}

fn bytes(d: &[u8]) -> Arc<dyn Source> {
    Arc::new(Bytes {
        data: d.to_vec(),
        err: None,
    })
}

fn bg() -> Context {
    Context::background()
}

/// A throw-away config and cache tree with a user-supplied HRTF WAV in place (a custom WAV wins over the system SOFA file,
/// which keeps these tests independent of the machine they run on).
struct World {
    root: tempfile::TempDir,
    env: Env,
    config: PathBuf,
}

fn world() -> World {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config/adam");
    fs::create_dir_all(&config).unwrap();
    let mut hdr = vec![0u8; 44];
    hdr[..4].copy_from_slice(b"RIFF");
    hdr[24..28].copy_from_slice(&44100u32.to_le_bytes());
    fs::write(config.join("hrtf.wav"), hdr).unwrap();
    let cache = root.path().join("cache/adam");
    let env = Env {
        search_path: None,
        autoeq: Arc::new(AutoEq::with(
            Arc::new(bad_apple_http::Client::new(Duration::from_secs(1))),
            config.clone(),
            cache.join("autoeq"),
        )),
        hrtf: HrtfCache::with(config.clone(), cache.join("hrtf"), root.path().join("no-such.sofa")),
    };
    World { root, env, config }
}

impl World {
    fn write_eq(&self, s: &Settings) {
        self.env.autoeq.save_settings(s).unwrap();
    }

    /// `fakeFFmpeg`: a script named ffmpeg that records its arguments and stdin, writes "FAKE-MP4" to stdout and exits with
    /// `code` (printing `stderr` first when it fails). It is the only thing on this world's search path.
    fn fake_ffmpeg(&mut self, code: i32, stderr: &str) -> (PathBuf, PathBuf) {
        let dir = tempfile::tempdir_in(self.root.path()).unwrap().keep();
        let (args, stdin) = (dir.join("args"), dir.join("stdin"));
        let script = format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\ncat > '{}'\nif [ {code} -ne 0 ]; then echo '{stderr}' >&2; exit {code}; fi\nprintf FAKE-MP4\n",
            args.display(),
            stdin.display()
        );
        let p = dir.join("ffmpeg");
        write_exec(&p, &script);
        self.env.search_path = Some(dir.into_os_string());
        (args, stdin)
    }
}

/// Writes an executable test script. A script just written can fail to start with "Text file busy" when another test thread
/// forks while the write handle is open, so the script answers a warm-up run (`ADAM_WARMUP`) and this waits until it starts.
fn write_exec(p: &Path, text: &str) {
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    fs::write(p, format!("{first}\n[ -n \"$ADAM_WARMUP\" ] && exit 0\n{rest}")).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
    for _ in 0..200 {
        match std::process::Command::new(p).env("ADAM_WARMUP", "1").output() {
            Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(10)),
            _ => break,
        }
    }
}

fn lines(p: &Path) -> Vec<String> {
    fs::read_to_string(p)
        .unwrap()
        .trim_end_matches('\n')
        .split('\n')
        .map(str::to_owned)
        .collect()
}

fn arg_after(args: &[String], flag: &str) -> String {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_default()
}

fn pk(freq: f64, gain: f64, q: f64) -> Band {
    Band {
        kind: "PK".into(),
        freq,
        gain,
        q,
        enabled: true,
    }
}

#[test]
fn the_eq_chain_is_appended_when_one_is_saved() {
    let w = world();
    w.write_eq(&Settings::default());
    assert_eq!(w.env.eq_filter_chain(), "", "no EQ configured");
    assert_eq!(
        w.env.append_eq("aresample=48000"),
        "aresample=48000",
        "append_eq without EQ must leave the base alone"
    );
    w.write_eq(&Settings {
        preamp: 0.0,
        bands: vec![pk(1000.0, 2.0, 1.0)],
    });
    let want = "equalizer=f=1000:t=q:w=1.0000:g=2.00";
    assert_eq!(w.env.eq_filter_chain(), want);
    assert_eq!(w.env.append_eq("aresample=48000"), format!("aresample=48000,{want}"));
    fs::write(w.config.join("eq.json"), "{broken").unwrap();
    assert_eq!(
        w.env.append_eq("x"),
        "x",
        "an unreadable eq.json must not break the stream"
    );
}

#[test]
fn the_crossfeed_filter_arguments() {
    let mut w = world();
    w.write_eq(&Settings::default());
    let (args_file, stdin_file) = w.fake_ffmpeg(0, "");
    let mut out = Vec::new();
    BinauralSource::with_env(bytes(b"alac-bytes"), true, w.env.clone())
        .stream(&bg(), &mut out)
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out), "FAKE-MP4");
    assert_eq!(fs::read(&stdin_file).unwrap(), b"alac-bytes", "ffmpeg stdin");
    let args = lines(&args_file);
    assert!(
        arg_after(&args, "-af") == STEREO_FILTER
            && arg_after(&args, "-b:a") == "256k"
            && arg_after(&args, "-f") == "mp4"
            && args.last().unwrap() == "pipe:1",
        "args = {args:?}"
    );
    assert_eq!(
        arg_after(&args, "-movflags"),
        "frag_keyframe+empty_moov+default_base_moof",
        "fragmented MP4 flags missing: {args:?}"
    );
}

#[test]
fn multichannel_uses_the_custom_hrtf() {
    let mut w = world();
    w.write_eq(&Settings {
        preamp: 0.0,
        bands: vec![Band {
            kind: "LSC".into(),
            freq: 100.0,
            gain: 1.0,
            q: 0.7,
            enabled: true,
        }],
    });
    let (args_file, _) = w.fake_ffmpeg(0, "");
    let hrtf = w.env.hrtf.get().unwrap().expect("a set");
    assert!(
        hrtf.mode == "multich" && hrtf.preset_name == "custom" && hrtf.sample_rate == 44100,
        "GetHRTFSet = {hrtf:?}"
    );
    assert!(
        Arc::ptr_eq(&hrtf, &w.env.hrtf.get().unwrap().unwrap()),
        "get must return the cached set"
    );
    let mut out = Vec::new();
    BinauralSource::with_env(bytes(b"ec3"), false, w.env.clone())
        .stream(&bg(), &mut out)
        .unwrap();
    let args = lines(&args_file);
    let fc = arg_after(&args, "-filter_complex");
    for want in [
        "[0:a][1:a]headphone=map='FL|FC|FR|BL|BR|SL|SR':hrir=multich",
        "loudnorm",
        "aresample=48000",
        "lowshelf=f=100",
    ] {
        assert!(fc.contains(want), "filter graph {fc:?} lacks {want:?}");
    }
    assert!(
        arg_after(&args, "-i") == "pipe:0" && args.join(" ").contains(&hrtf.multich_wav),
        "inputs wrong: {args:?}"
    );
}

#[test]
fn stereo_hrtf_has_one_input_per_speaker() {
    let mut w = world();
    w.write_eq(&Settings::default());
    let (args_file, _) = w.fake_ffmpeg(0, "");
    let mut set = HrtfSet {
        mode: "stereo".into(),
        ..Default::default()
    };
    for ch in ["FL", "FR", "FC", "BL", "BR", "SL", "SR", "LFE"] {
        set.ir_paths.insert(ch.into(), format!("/ir/{ch}.wav"));
    }
    let mut out = Vec::new();
    BinauralSource::with_env(bytes(b"x"), false, w.env.clone())
        .stream_hrtf(&bg(), &mut out, &set)
        .unwrap();
    let args = lines(&args_file);
    let inputs: Vec<&String> = args
        .iter()
        .enumerate()
        .filter(|(_, a)| *a == "-i")
        .map(|(i, _)| &args[i + 1])
        .collect();
    let want = [
        "pipe:0",
        "/ir/FL.wav",
        "/ir/FR.wav",
        "/ir/FC.wav",
        "/ir/BL.wav",
        "/ir/BR.wav",
        "/ir/SL.wav",
        "/ir/SR.wav",
        "/ir/LFE.wav",
    ];
    assert_eq!(inputs, want);
    let fc = arg_after(&args, "-filter_complex");
    assert!(
        fc.starts_with("[0:a][1:a][2:a][3:a][4:a][5:a][6:a][7:a][8:a]headphone=map='FL|FR|FC|BL|BR|SL|SR|LFE':hrir=stereo,loudnorm,aresample=48000"),
        "filter graph = {fc}"
    );
}

#[test]
fn ffmpeg_failures_are_reported() {
    let mut w = world();
    w.write_eq(&Settings::default());
    w.fake_ffmpeg(1, "Unrecognized option");
    let e = BinauralSource::with_env(bytes(b"x"), true, w.env.clone())
        .stream(&bg(), &mut io::sink())
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("Unrecognized option") && e.contains("binaural: ffmpeg"),
        "ffmpeg's stderr must reach the caller, got {e}"
    );
    assert!(e.contains("exit status 1"), "{e}");
    w.fake_ffmpeg(0, "");
    let src = Arc::new(Bytes {
        data: b"x".to_vec(),
        err: Some("upstream broke"),
    });
    let e = BinauralSource::with_env(src, true, w.env.clone())
        .stream(&bg(), &mut io::sink())
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("upstream broke"),
        "an inner-source failure must be reported, got {e}"
    );
}

#[test]
fn a_stream_without_ffmpeg_on_the_path_is_not_found() {
    let mut w = world();
    w.env.search_path = Some(tempfile::tempdir_in(w.root.path()).unwrap().keep().into_os_string());
    let e = BinauralSource::with_env(bytes(b""), false, w.env.clone())
        .stream(&bg(), &mut io::sink())
        .unwrap_err()
        .to_string();
    assert!(e.contains("ffmpeg not found"), "got {e}");
}

#[test]
fn a_cancelled_context_stops_ffmpeg() {
    let mut w = world();
    let dir = tempfile::tempdir_in(w.root.path()).unwrap().keep();
    let p = dir.join("ffmpeg");
    write_exec(&p, "#!/bin/sh\nexec sleep 30\n");
    w.env.search_path = Some(dir.into_os_string());
    w.write_eq(&Settings::default());
    let (ctx, _c) = bg().with_timeout(Duration::from_millis(150));
    let env = w.env.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(
            BinauralSource::with_env(bytes(b"x"), true, env)
                .stream(&ctx, &mut io::sink())
                .is_err(),
        );
    });
    let t = Instant::now();
    assert!(
        rx.recv_timeout(Duration::from_secs(5))
            .expect("stream did not return after the context was cancelled"),
        "a cancelled stream must report an error"
    );
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[test]
fn the_nearest_measurement() {
    let pos = [[0.0, 0.0], [30.0, 0.0], [330.0, 0.0], [90.0, 40.0], [359.0, 0.0]];
    for (az, el, want) in [
        (0.0, 0.0, 0),
        (28.0, 3.0, 1),
        (330.0, 0.0, 2),
        (100.0, 30.0, 3),
        (358.0, 0.0, 4),
    ] {
        // 358° is one degree from 359° and not 358° away from 0°
        assert_eq!(nearest_sofa_measurement(&pos, az, el), want, "nearest({az},{el})");
    }
    assert_eq!(
        nearest_sofa_measurement(&[], 10.0, 0.0),
        0,
        "no measurements must give index 0"
    );
}

#[test]
fn a_stereo_wav_has_the_header_and_the_data() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("ir.wav");
    write_stereo_wav(&path, &[0.5, -0.25], &[1.0, 0.0], 48000).unwrap();
    let b = fs::read(&path).unwrap();
    let u16_at = |o: usize| u16::from_le_bytes(b[o..o + 2].try_into().unwrap());
    let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    assert!(
        &b[0..4] == b"RIFF" && &b[8..12] == b"WAVE" && &b[12..16] == b"fmt " && &b[38..42] == b"data",
        "bad chunk ids"
    );
    assert!(
        u16_at(20) == 3 && u16_at(22) == 2 && u32_at(24) == 48000 && u16_at(34) == 32,
        "fmt"
    );
    assert!(
        u32_at(4) as usize == b.len() - 8 && u32_at(42) == 16,
        "sizes: riff={} (file {}) data={}",
        u32_at(4),
        b.len(),
        u32_at(42)
    );
    let got: Vec<f32> = b[46..]
        .chunks(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
        .collect();
    assert_eq!(got, [0.5, 1.0, -0.25, 0.0], "interleaved L,R,L,R");
    assert!(
        !Path::new(&format!("{}.tmp", path.display())).exists(),
        "the temp file must not be left behind"
    );
    assert!(
        write_stereo_wav(&d.path().join("x.wav"), &[1.0], &[1.0, 2.0], 48000).is_err(),
        "channels of different length"
    );
    assert!(
        write_stereo_wav(&d.path().join("no/such/dir.wav"), &[1.0], &[1.0], 48000).is_err(),
        "an unwritable path"
    );
}

#[test]
fn a_wav_sample_rate() {
    let d = tempfile::tempdir().unwrap();
    let mk = |name: &str, sr: u32, n: usize| {
        let mut b = vec![0u8; n];
        if n >= 28 {
            b[24..28].copy_from_slice(&sr.to_le_bytes());
        }
        let p = d.path().join(name);
        fs::write(&p, b).unwrap();
        p
    };
    assert_eq!(wav_sample_rate(&mk("ok.wav", 96000, 44)).unwrap(), 96000);
    assert!(wav_sample_rate(&mk("zero.wav", 0, 44)).is_err(), "a zero sample rate");
    assert!(wav_sample_rate(&mk("short.wav", 0, 10)).is_err(), "a truncated header");
    assert!(
        wav_sample_rate(&d.path().join("missing.wav")).is_err(),
        "a missing file"
    );
}

#[test]
fn all_eight_channels_make_a_set() {
    let d = tempfile::tempdir().unwrap();
    assert!(
        collect_wav_paths(d.path()).is_none(),
        "an empty directory is not a complete set"
    );
    for (name, _, _) in HRTF_7_1 {
        fs::write(d.path().join(format!("{name}.wav")), "x").unwrap();
    }
    let paths = collect_wav_paths(d.path()).unwrap();
    assert!(
        paths.len() == 8 && paths["LFE"] == d.path().join("LFE.wav").to_string_lossy(),
        "paths = {paths:?}"
    );
    fs::remove_file(d.path().join("SR.wav")).unwrap();
    assert!(
        collect_wav_paths(d.path()).is_none(),
        "a missing channel must make the set incomplete"
    );
}

#[test]
fn a_matching_stamp_skips_the_extraction() {
    let w = world();
    let cache = w.root.path().join("cache/adam/hrtf");
    fs::create_dir_all(&cache).unwrap();
    let sofa = w.root.path().join("fake.sofa");
    fs::write(&sofa, "not a real sofa").unwrap();
    let md = fs::metadata(&sofa).unwrap();
    for (name, _, _) in HRTF_7_1 {
        fs::write(cache.join(format!("{name}.wav")), "x").unwrap();
    }
    let rec = StampRecord {
        sofa_path: sofa.to_string_lossy().into_owned(),
        mod_ns: md
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i64,
        sr: 44100,
    };
    fs::write(cache.join("stamp.json"), serde_json::to_vec(&rec).unwrap()).unwrap();
    let set = w.env.hrtf.extract(&sofa).unwrap();
    assert!(
        set.mode == "stereo" && set.sample_rate == 44100 && set.ir_paths.len() == 8,
        "a valid stamp must short-circuit the Python extraction: {set:?}"
    );
    assert!(
        w.env.hrtf.extract(&w.root.path().join("absent.sofa")).is_err(),
        "a missing SOFA file"
    );
}

fn blob_header(m: i32, n: i32, sr: i32) -> Vec<u8> {
    let mut b = b"SOFA".to_vec();
    for v in [m, n, sr] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

#[test]
fn a_hostile_sofa_blob_is_an_error() {
    for (name, hdr) in [
        ("negative M", blob_header(-1, 4, 48000)),
        ("negative N", blob_header(4, -1, 48000)),
        ("zero M", blob_header(0, 4, 48000)),
        ("huge M and N", blob_header(1 << 30, 1 << 30, 48000)),
        ("overflowing M*N", blob_header(i32::MAX, i32::MAX, 48000)),
        ("bad rate", blob_header(2, 2, 0)),
    ] {
        assert!(parse_sofa_blob(&hdr).is_err(), "{name}: expected an error");
    }
}

#[test]
fn a_well_formed_sofa_blob_parses() {
    let (m, n) = (2usize, 3usize);
    let mut blob = blob_header(m as i32, n as i32, 48000);
    blob.extend(vec![0u8; m * 2 * n * 8 + m * 2 * 8]);
    let (d, sr) = parse_sofa_blob(&blob).unwrap();
    assert!(sr == 48000 && d.ir_left.len() == m && d.ir_right[0].len() == n && d.positions.len() == m);
}

struct Refusing;

impl Write for Refusing {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("the listener left"))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn failures_on_either_side_of_ffmpeg_are_named() {
    let mut w = world();
    w.fake_ffmpeg(0, "");
    let src = BinauralSource::with_env(bytes(b"x"), true, w.env.clone());
    let err = src.stream(&bg(), &mut Refusing).unwrap_err().to_string();
    assert!(err.contains("the listener left"), "{err}");
    let broken = Arc::new(Bytes {
        data: Vec::new(),
        err: Some("the download died"),
    });
    let err = BinauralSource::with_env(broken, true, w.env.clone())
        .stream(&bg(), &mut Vec::new())
        .unwrap_err()
        .to_string();
    assert!(err.contains("inner source: the download died"), "{err}");
}

/// Real ffmpeg, over a tenth of a second of silence.
#[test]
fn the_bed_is_decoded_to_float_wav_and_stereo_is_encoded_to_mp4() {
    if !Env::system().has_ffmpeg() {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let mut wav =
        b"RIFF\x24\x4b\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data\0\x4b\0\0".to_vec();
    wav.resize(44 + 19_200, 0);
    let mut out = Vec::new();
    BedSource::new(bytes(&wav)).stream(&bg(), &mut out).expect("the bed");
    assert_eq!(&out[..4], b"RIFF");
    let mut out = Vec::new();
    BinauralSource::new_stereo(bytes(&wav))
        .stream(&bg(), &mut out)
        .expect("stereo");
    assert_eq!(&out[4..8], b"ftyp");
    assert!(
        BinauralSource::new(bytes(b"not audio"))
            .stream(&bg(), &mut Vec::new())
            .is_err()
    );
}

#[test]
fn an_unreadable_custom_hrtf_falls_back_to_crossfeed() {
    let mut w = world();
    let (args_file, _) = w.fake_ffmpeg(0, "");
    let wav = w.config.join("hrtf.wav");
    fs::remove_file(&wav).unwrap();
    fs::create_dir(&wav).unwrap();
    BinauralSource::with_env(bytes(b"x"), false, w.env.clone())
        .stream(&bg(), &mut Vec::new())
        .unwrap();
    assert!(lines(&args_file).iter().any(|a| a == "-af"));
}
