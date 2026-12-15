//! Port of `engine/core/eqplay`: plays a committed lossless file through the exact parametric EQ. libvlc's own equalizer has ten
//! fixed bands, so a parametric curve is only approximated there; instead FFmpeg decodes the file, applies the biquad chain at
//! full precision and hands libvlc float32 PCM as a WAV whose header carries the exact length, so seeking works. The chain can
//! change while the track plays ([`Shared::set_chain`] restarts FFmpeg at the current position); libvlc's own equalizer stays
//! flat for such a track, so the EQ is never applied twice.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

const HEADER_LEN: i64 = 44;
const BYTES_PER_SAMPLE: i64 = 4; // float32
/// A forward seek this short is cheaper to read through than to restart FFmpeg for.
const SKIP_AHEAD: i64 = 256 << 10;

/// What the file says about itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Info {
    pub rate: i64,
    pub channels: i64,
    pub frames: i64,
}

fn finish(rate: i64, channels: i64, dur: f64) -> Result<Info, String> {
    if rate <= 0 || dur <= 0.0 {
        return Err("eqplay: unknown length or rate".into());
    }
    if !(1..=2).contains(&channels) {
        return Err("eqplay: only mono and stereo files are supported".into());
    }
    Ok(Info {
        rate,
        channels,
        frames: (dur * rate as f64).round() as i64,
    })
}

/// Reads the sample rate, channel count and exact length with ffprobe, or with ffmpeg when ffprobe is missing.
pub fn probe(ffmpeg: &Path, path: &Path) -> Result<Info, String> {
    let probe = ffmpeg.with_file_name(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" });
    if probe.exists()
        && let Ok(out) = Command::new(&probe)
            .args(["-v", "error", "-select_streams", "a:0", "-show_entries"])
            .arg("stream=sample_rate,channels,duration:format=duration")
            .args(["-of", "json"])
            .arg(path)
            .output()
        && out.status.success()
    {
        return parse_probe_json(&out.stdout);
    }
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(path)
        .output()
        .map_err(|e| e.to_string())?; // exits 1: no output file was asked for
    parse_ffmpeg_banner(&String::from_utf8_lossy(&out.stderr))
}

fn parse_probe_json(raw: &[u8]) -> Result<Info, String> {
    let v: serde_json::Value = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
    let s = v["streams"].get(0).ok_or("eqplay: no audio stream")?;
    let num = |x: &serde_json::Value| x.as_str().and_then(|t| t.parse::<f64>().ok());
    let rate = num(&s["sample_rate"]).unwrap_or(0.0) as i64;
    let dur = num(&s["duration"])
        .filter(|d| *d > 0.0)
        .or_else(|| num(&v["format"]["duration"]))
        .unwrap_or(0.0);
    finish(rate, s["channels"].as_i64().unwrap_or(0), dur)
}

fn parse_ffmpeg_banner(s: &str) -> Result<Info, String> {
    let bad = || "eqplay: could not read the file's format".to_owned();
    let d = s.split("Duration: ").nth(1).ok_or_else(bad)?;
    let t: Vec<&str> = d.split(',').next().unwrap_or("").trim().split(':').collect();
    if t.len() != 3 {
        return Err(bad());
    }
    let (h, m, sec) = (
        t[0].parse::<f64>().map_err(|_| bad())?,
        t[1].parse::<f64>().map_err(|_| bad())?,
        t[2].parse::<f64>().map_err(|_| bad())?,
    );
    let a = s.split("Audio: ").nth(1).ok_or_else(bad)?;
    let line = a.lines().next().unwrap_or("");
    let parts: Vec<&str> = line.split(", ").collect();
    let rate = parts
        .iter()
        .find_map(|p| p.strip_suffix(" Hz").and_then(|n| n.trim().parse::<i64>().ok()))
        .ok_or_else(bad)?;
    let layout = parts
        .iter()
        .skip_while(|p| !p.ends_with(" Hz"))
        .nth(1)
        .copied()
        .unwrap_or("");
    let channels = match layout {
        "mono" => 1,
        "stereo" => 2,
        _ => 0,
    };
    finish(rate, channels, h * 3600.0 + m * 60.0 + sec)
}

/// A canonical 44-byte header for float32 PCM with a known data size.
fn wav_header(i: Info) -> Vec<u8> {
    let data = (i.frames * i.channels * BYTES_PER_SAMPLE) as u32;
    let mut b = Vec::with_capacity(HEADER_LEN as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    b.extend_from_slice(&(i.channels as u16).to_le_bytes());
    b.extend_from_slice(&(i.rate as u32).to_le_bytes());
    b.extend_from_slice(&((i.rate * i.channels * BYTES_PER_SAMPLE) as u32).to_le_bytes());
    b.extend_from_slice(&((i.channels * BYTES_PER_SAMPLE) as u16).to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    b
}

struct Inner {
    chain: String,
    cur: i64, // offset in the virtual WAV the next read returns
    child: Option<Child>,
    out: Option<Arc<Mutex<ChildStdout>>>,
    out_at: i64, // offset the process's next byte corresponds to
    generation: u64,
    aborted: bool,
    closed: bool,
    on_close: Option<Box<dyn FnOnce() + Send>>,
}

/// The filtered file as a seekable WAV. Cheap to clone: [`Shared`] is what the engine keeps to change the chain.
pub struct Shared {
    ffmpeg: PathBuf,
    path: PathBuf,
    info: Info,
    header: Vec<u8>,
    size: i64,
    inner: Mutex<Inner>,
}

impl Shared {
    /// Opens `path` for playback through `chain` (an FFmpeg `-af` fragment; "" is flat). `on_close` runs once from `close`.
    pub fn new(
        ffmpeg: &Path,
        path: &Path,
        chain: &str,
        on_close: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<Arc<Shared>, String> {
        let info = probe(ffmpeg, path)?;
        Ok(Arc::new(Shared {
            ffmpeg: ffmpeg.to_owned(),
            path: path.to_owned(),
            info,
            header: wav_header(info),
            size: HEADER_LEN + info.frames * info.channels * BYTES_PER_SAMPLE,
            inner: Mutex::new(Inner {
                chain: chain.to_owned(),
                cur: 0,
                child: None,
                out: None,
                out_at: 0,
                generation: 0,
                aborted: false,
                closed: false,
                on_close,
            }),
        }))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn frame_bytes(&self) -> i64 {
        self.info.channels * BYTES_PER_SAMPLE
    }

    /// Changes the EQ while playing: FFmpeg restarts at the current position with the new chain (libvlc's read-ahead buffer
    /// plays out first, so the change is heard within about a second).
    pub fn set_chain(&self, chain: &str) {
        let mut g = self.lock();
        if g.chain == chain {
            return;
        }
        g.chain = chain.to_owned();
        stop_locked(&mut g);
    }

    fn start_locked(&self, g: &mut Inner) -> io::Result<()> {
        let at = g.cur - HEADER_LEN;
        let frame = at / self.frame_bytes();
        let skip = at - frame * self.frame_bytes();
        let af = if g.chain.is_empty() { "anull" } else { g.chain.as_str() };
        let mut child = Command::new(&self.ffmpeg)
            .args(["-nostdin", "-v", "error", "-ss"])
            .arg(format!("{:.6}", frame as f64 / self.info.rate as f64))
            .arg("-i")
            .arg(&self.path)
            .args([
                "-vn",
                "-map",
                "0:a:0",
                "-af",
                af,
                "-f",
                "f32le",
                "-acodec",
                "pcm_f32le",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let out = child.stdout.take().ok_or_else(|| io::Error::other("no stdout"))?;
        let out = Arc::new(Mutex::new(out));
        g.child = Some(child);
        g.out = Some(out.clone());
        g.out_at = g.cur - skip; // the pipe starts on a frame boundary, at most `skip` bytes before `cur`
        if skip > 0 {
            if let Err(e) = discard(&out, skip) {
                stop_locked(g);
                return Err(e);
            }
            g.out_at = g.cur;
        }
        Ok(())
    }

    fn read(&self, p: &mut [u8]) -> io::Result<usize> {
        if p.is_empty() {
            return Ok(0);
        }
        let mut g = self.lock();
        if g.aborted || g.closed {
            return Err(io::Error::other("eqplay: aborted"));
        }
        if g.cur >= self.size {
            return Ok(0);
        }
        if g.cur < HEADER_LEN {
            let at = g.cur as usize;
            let n = p.len().min(self.header.len() - at);
            p[..n].copy_from_slice(&self.header[at..at + n]);
            g.cur += n as i64;
            return Ok(n);
        }
        let remain = (self.size - g.cur) as usize;
        let take = remain.min(p.len());
        let p = &mut p[..take];
        if let Some(out) = g.out.clone()
            && g.out_at != g.cur
        {
            let d = g.cur - g.out_at;
            if d > 0 && d <= SKIP_AHEAD {
                // a short forward seek: read through
                if discard(&out, d).is_err() {
                    stop_locked(&mut g);
                } else {
                    g.out_at = g.cur;
                }
            } else {
                stop_locked(&mut g);
            }
        }
        if g.out.is_none() {
            self.start_locked(&mut g)?;
        }
        let (out, generation) = (g.out.clone().expect("started"), g.generation);
        drop(g); // the read blocks: abort and set_chain must be able to run

        let res = out.lock().unwrap_or_else(|e| e.into_inner()).read(p);

        let mut g = self.lock();
        if g.aborted || g.closed {
            return Err(io::Error::other("eqplay: aborted"));
        }
        if generation != g.generation {
            // the chain changed or a seek moved the process: these bytes belong to a position we left
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let n = res?;
        g.cur += n as i64;
        g.out_at = g.cur;
        if n == 0 && g.cur < self.size {
            let second = self.info.rate * self.frame_bytes();
            if self.size - g.cur > second {
                // More than a second missing is not a rounding difference: FFmpeg failed (a chain it rejects, a damaged
                // file). Silence for the rest of the track would hide that, so the read fails.
                return Err(io::Error::other(format!(
                    "eqplay: ffmpeg ended {} s early",
                    (self.size - g.cur) / second
                )));
            }
            // FFmpeg ended: the file was a little shorter than its header says. Pad with silence to the declared end so
            // the length libvlc was told is honoured.
            let pad = p.len().min((self.size - g.cur) as usize);
            p[..pad].fill(0);
            g.cur += pad as i64;
            g.out_at = g.cur;
            return Ok(pad);
        }
        Ok(n)
    }

    fn seek(&self, offset: u64) -> io::Result<()> {
        // Read decides whether the running FFmpeg can serve it or must restart.
        self.lock().cur = (offset as i64).min(self.size);
        Ok(())
    }

    /// Unblocks a read in progress and makes later ones fail.
    pub fn abort(&self) {
        let mut g = self.lock();
        g.aborted = true;
        stop_locked(&mut g);
    }

    pub fn close(&self) {
        let cb = {
            let mut g = self.lock();
            if g.closed {
                return;
            }
            g.closed = true;
            stop_locked(&mut g);
            g.on_close.take()
        };
        if let Some(cb) = cb {
            cb();
        }
    }
}

fn stop_locked(g: &mut Inner) {
    if let Some(mut c) = g.child.take() {
        let _ = c.kill();
        std::thread::spawn(move || {
            let _ = c.wait();
        });
    }
    g.out = None;
    g.generation += 1;
}

fn discard(out: &Arc<Mutex<ChildStdout>>, mut n: i64) -> io::Result<()> {
    let mut buf = [0u8; 8192];
    let mut o = out.lock().unwrap_or_else(|e| e.into_inner());
    while n > 0 {
        let want = (n as usize).min(buf.len());
        let got = o.read(&mut buf[..want])?;
        if got == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        n -= got as i64;
    }
    Ok(())
}

/// What libvlc holds: a handle on the same [`Shared`] the engine keeps.
pub struct ExactSource(pub Arc<Shared>);

impl bad_apple_vlc::Source for ExactSource {
    fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.0.read(buf) {
                // a chain change or a seek moved the process under a blocked read: ask again at the new position
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                r => return r,
            }
        }
    }
    fn seek(&self, offset: u64) -> io::Result<()> {
        self.0.seek(offset)
    }
    fn size(&self) -> i64 {
        self.0.size
    }
    fn abort(&self) {
        self.0.abort();
    }
    fn close(&self) {
        self.0.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ffmpeg() -> Option<PathBuf> {
        let p = std::env::var_os("PATH")?;
        std::env::split_paths(&p).map(|d| d.join("ffmpeg")).find(|c| c.exists())
    }

    /// A two-second stereo 1 kHz sine as ALAC, the format the lossless path caches.
    fn sine(ff: &Path, dir: &Path) -> PathBuf {
        let p = dir.join("sine.m4a");
        let st = Command::new(ff)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=1000:sample_rate=44100:duration=2",
            ])
            .args(["-ac", "2", "-c:a", "alac"])
            .arg(&p)
            .status()
            .unwrap();
        assert!(st.success());
        p
    }

    fn rms_db(b: &[u8]) -> f64 {
        let n = b.len() / 4;
        let sum: f64 = (0..n)
            .map(|i| f64::from(f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())).powi(2))
            .sum();
        10.0 * (sum / n as f64).log10()
    }

    fn read_all(s: &ExactSource) -> Vec<u8> {
        use bad_apple_vlc::Source;
        let mut out = Vec::new();
        let mut buf = vec![0u8; 16384];
        loop {
            match s.read(&mut buf).unwrap() {
                0 => return out,
                n => out.extend_from_slice(&buf[..n]),
            }
        }
    }

    #[test]
    fn parsing() {
        let i = parse_ffmpeg_banner(
            "  Duration: 00:03:45.50, start: 0.0\n    Stream #0:0: Audio: alac (alac / 0x63616C61), 96000 Hz, stereo, s32p, 2304 kb/s",
        )
        .unwrap();
        assert_eq!((i.rate, i.channels, i.frames), (96000, 2, (225.5 * 96000.0) as i64));
        assert!(parse_ffmpeg_banner("Duration: 00:00:01.00\n Audio: eac3, 48000 Hz, 5.1(side), fltp").is_err());
        let j = parse_probe_json(
            br#"{"streams":[{"sample_rate":"44100","channels":2,"duration":"2.000000"}],"format":{"duration":"2.01"}}"#,
        )
        .unwrap();
        assert_eq!(j.frames, 88200);
        let h = wav_header(Info {
            rate: 44100,
            channels: 2,
            frames: 10,
        });
        assert_eq!(u32::from_le_bytes(h[40..44].try_into().unwrap()), 80);
        assert_eq!(u16::from_le_bytes(h[20..22].try_into().unwrap()), 3);
    }

    #[test]
    fn a_peak_on_the_tones_frequency_gives_its_gain_and_the_length_is_exact() {
        let Some(ff) = ffmpeg() else { return };
        let d = tempfile::tempdir().unwrap();
        let f = sine(&ff, d.path());
        let flat = ExactSource(Shared::new(&ff, &f, "", None).unwrap());
        let all = read_all(&flat);
        assert_eq!(all.len() as i64, flat.0.size);
        assert_eq!(&all[..4], b"RIFF");
        let boosted = ExactSource(Shared::new(&ff, &f, "equalizer=f=1000:t=q:w=1.0000:g=6", None).unwrap());
        let got = read_all(&boosted);
        let mid = |b: &[u8]| b[(44 + 44100 * 4)..(44 + 44100 * 4 + 44100 * 4)].to_vec();
        let diff = rms_db(&mid(&got)) - rms_db(&mid(&all));
        assert!((diff - 6.0).abs() < 0.3, "{diff}");
    }

    #[test]
    fn seeks_are_sample_exact_forward_and_backward() {
        use bad_apple_vlc::Source;
        let Some(ff) = ffmpeg() else { return };
        let d = tempfile::tempdir().unwrap();
        let f = sine(&ff, d.path());
        let s = ExactSource(Shared::new(&ff, &f, "", None).unwrap());
        let all = read_all(&s);
        let off = 44 + 44100 * 8 / 2 + 3; // off a frame boundary
        s.seek(off as u64).unwrap();
        let mut buf = vec![0u8; 4096];
        let mut got = 0;
        while got < buf.len() {
            got += s.read(&mut buf[got..]).unwrap();
        }
        assert_eq!(&buf[..], &all[off..off + 4096]);
        s.seek(44 + 8).unwrap(); // backward restarts
        let mut b2 = [0u8; 64];
        let mut got = 0;
        while got < 64 {
            got += s.read(&mut b2[got..]).unwrap();
        }
        assert_eq!(&b2[..], &all[52..116]);
    }

    #[test]
    fn a_rejected_chain_fails_the_read_instead_of_playing_silence() {
        use bad_apple_vlc::Source;
        let Some(ff) = ffmpeg() else { return };
        let d = tempfile::tempdir().unwrap();
        let f = sine(&ff, d.path());
        let s = ExactSource(Shared::new(&ff, &f, "nosuchfilter=x=1", None).unwrap());
        let mut buf = vec![0u8; 16384];
        let mut failed = false;
        for _ in 0..100 {
            match s.read(&mut buf) {
                Err(_) => {
                    failed = true;
                    break;
                }
                Ok(0) => break,
                Ok(_) => {}
            }
        }
        assert!(failed, "a failed FFmpeg must surface as a read error");
    }

    #[test]
    fn fragmented_mp4_the_cache_format_is_read_exactly_or_refused() {
        let Some(ff) = ffmpeg() else { return };
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("frag.m4a");
        let st = Command::new(&ff)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=1000:sample_rate=44100:duration=2",
            ])
            .args([
                "-ac",
                "2",
                "-c:a",
                "alac",
                "-movflags",
                "frag_keyframe+empty_moov+default_base_moof",
            ])
            .arg(&p)
            .status()
            .unwrap();
        assert!(st.success());
        if let Ok(x) = Shared::new(&ff, &p, "volume=-6dB", None) {
            let s = ExactSource(x);
            assert_eq!(read_all(&s).len() as i64, s.0.size);
        }
    }

    #[test]
    fn a_chain_change_takes_effect_from_the_position_on_and_close_runs_once() {
        use bad_apple_vlc::Source;
        let Some(ff) = ffmpeg() else { return };
        let d = tempfile::tempdir().unwrap();
        let f = sine(&ff, d.path());
        let closed = Arc::new(Mutex::new(0));
        let c2 = closed.clone();
        let s = ExactSource(Shared::new(&ff, &f, "", Some(Box::new(move || *c2.lock().unwrap() += 1))).unwrap());
        let mut head = vec![0u8; 44 + 44100 * 4];
        let mut got = 0;
        while got < head.len() {
            got += s.read(&mut head[got..]).unwrap();
        }
        s.0.set_chain("volume=-12dB");
        let rest = read_all(&s);
        assert_eq!((head.len() + rest.len()) as i64, s.0.size);
        let before = rms_db(&head[44 + 44100 * 2..44 + 44100 * 2 + 44100 * 2]);
        let after = rms_db(&rest[44100..44100 + 44100 * 2]);
        assert!((11.0..13.0).contains(&(before - after)), "{}", before - after);
        s.abort();
        let mut b = [0u8; 8];
        assert!(s.read(&mut b).is_err());
        s.close();
        s.close();
        assert_eq!(*closed.lock().unwrap(), 1);
    }
}
