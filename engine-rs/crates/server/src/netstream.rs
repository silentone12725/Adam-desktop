//! An outside broadcaster's stream as a player source. FFmpeg opens the address (Icecast AAC or MP3, HE-AAC, HLS) and
//! writes plain PCM, which is read here behind a streaming WAV header. A broadcaster's playlist plays in its order: when one
//! address ends or cannot be opened, the next one follows.

use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};

const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;

#[derive(Default)]
struct Running {
    child: Option<Child>,
    stopped: bool,
}

impl Running {
    fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn lock(m: &Mutex<Running>) -> MutexGuard<'_, Running> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct NetStream {
    ffmpeg: PathBuf,
    urls: VecDeque<String>,
    running: Arc<Mutex<Running>>,
    out: Option<ChildStdout>,
    /// Bytes read ahead of the reader: the header, then the first audio.
    pending: VecDeque<u8>,
    pos: u64,
}

fn wav_header() -> Vec<u8> {
    let block = CHANNELS * 2;
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF\xff\xff\xff\xffWAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&CHANNELS.to_le_bytes());
    h.extend_from_slice(&RATE.to_le_bytes());
    h.extend_from_slice(&(RATE * u32::from(block)).to_le_bytes());
    h.extend_from_slice(&block.to_le_bytes());
    h.extend_from_slice(&16u16.to_le_bytes());
    h.extend_from_slice(b"data\xff\xff\xff\xff");
    h
}

impl NetStream {
    /// Opens the first address that yields audio. `urls` must be web addresses.
    pub fn open(ffmpeg: &Path, urls: Vec<String>) -> Result<NetStream, String> {
        let mut s = NetStream {
            ffmpeg: ffmpeg.to_owned(),
            urls: urls.into(),
            running: Arc::default(),
            out: None,
            pending: VecDeque::new(),
            pos: 0,
        };
        let mut first = vec![0u8; 8 << 10];
        let n = s.audio(&mut first).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("the station could not be played".into());
        }
        s.pending.extend(wav_header());
        s.pending.extend(&first[..n]);
        Ok(s)
    }

    /// Ends the stream, also while a read is waiting on it.
    pub fn stopper(&self) -> Arc<dyn Fn() + Send + Sync> {
        let running = self.running.clone();
        Arc::new(move || {
            let mut g = lock(&running);
            g.stopped = true;
            g.kill();
        })
    }

    fn start(&mut self, url: &str) -> io::Result<()> {
        let mut g = lock(&self.running);
        if g.stopped {
            return Err(io::Error::other("stopped"));
        }
        let mut child = bad_apple_appdir::command(&self.ffmpeg)
            .args(["-nostdin", "-v", "error"])
            // The address comes from a server: it may name web resources only, never a local file or device.
            .args(["-protocol_whitelist", "http,https,tcp,tls,crypto"])
            .args([
                "-rw_timeout",
                "15000000",
                "-reconnect",
                "1",
                "-reconnect_delay_max",
                "5",
            ])
            .args(["-i", url, "-vn", "-f", "s16le", "-ar"])
            .arg(RATE.to_string())
            .arg("-ac")
            .arg(CHANNELS.to_string())
            .arg("pipe:1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        self.out = child.stdout.take();
        g.child = Some(child);
        Ok(())
    }

    /// The next audio bytes, moving down the list as addresses run out; 0 when none is left.
    fn audio(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if let Some(out) = &mut self.out {
                match out.read(buf) {
                    Ok(0) => {
                        self.out = None;
                        lock(&self.running).kill();
                    }
                    r => return r,
                }
            }
            if lock(&self.running).stopped {
                return Ok(0);
            }
            let Some(url) = self.urls.pop_front() else { return Ok(0) };
            self.start(&url)?;
        }
    }
}

impl Read for NetStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = if self.pending.is_empty() {
            self.audio(buf)?
        } else {
            self.pending.read(buf)?
        };
        self.pos += n as u64;
        Ok(n)
    }
}

/// A live stream only moves forward: seeking ahead reads and drops, seeking back is refused.
impl Seek for NetStream {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(o) => Some(o),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(_) => None,
        }
        .filter(|t| *t >= self.pos)
        .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "a live stream cannot go back"))?;
        let mut drop = [0u8; 4096];
        while self.pos < target {
            let want = (target - self.pos).min(drop.len() as u64) as usize;
            if self.read(&mut drop[..want])? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        Ok(self.pos)
    }
}

impl Drop for NetStream {
    fn drop(&mut self) {
        lock(&self.running).kill();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// An "ffmpeg" that writes the address it was given, or nothing for an address with "dead" in it.
    fn fake(dir: &Path) -> PathBuf {
        let p = dir.join("ffmpeg");
        std::fs::write(
            &p,
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do [ \"$1\" = -i ] && url=$2; shift; done\ncase $url in *dead*) exit 1;; esac\nprintf '%s;' \"$url\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn the_list_plays_in_order_past_a_dead_address() {
        let d = tempfile::tempdir().unwrap();
        let urls = ["http://dead", "http://jingle", "http://dead2", "http://live"].map(String::from);
        let mut s = NetStream::open(&fake(d.path()), urls.to_vec()).unwrap();
        s.seek(SeekFrom::Start(0)).unwrap();
        let mut all = Vec::new();
        s.read_to_end(&mut all).unwrap();
        assert_eq!(&all[..44], wav_header().as_slice());
        assert_eq!(&all[44..], b"http://jingle;http://live;");
        assert!(s.seek(SeekFrom::Start(0)).is_err());
    }

    #[test]
    fn no_address_that_plays_is_an_error_and_a_stop_ends_the_list() {
        let d = tempfile::tempdir().unwrap();
        let ff = fake(d.path());
        assert!(NetStream::open(&ff, vec!["http://dead".into()]).is_err());
        let mut s = NetStream::open(&ff, vec!["http://a".into(), "http://b".into()]).unwrap();
        (s.stopper())();
        let mut all = Vec::new();
        s.read_to_end(&mut all).unwrap();
        assert!(!all.windows(8).any(|w| w == b"http://b"));
    }
}
