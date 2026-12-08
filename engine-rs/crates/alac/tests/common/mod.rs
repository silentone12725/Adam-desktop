#![allow(dead_code)]

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use bad_apple_alac::fixture::{PacketSet, ffmpeg_available, pcm_bytes};
use bad_apple_alac::{PcmStream, SymphoniaDecoder};
use sha2::{Digest, Sha256};

pub fn testdata(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join(name)
}

pub fn source(name: &str) -> PacketSet {
    PacketSet::from_progressive_m4a(&std::fs::read(testdata(name)).expect("fixture")).expect("parse fixture")
}

pub fn sha_hex(pcm: &[i32]) -> String {
    Sha256::digest(pcm_bytes(pcm))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn decode_all(file: Vec<u8>) -> Vec<i32> {
    let mut s = PcmStream::open(Cursor::new(file), SymphoniaDecoder::new()).expect("open");
    let mut out = Vec::new();
    while s.read_block(&mut out).expect("read_block").is_some() {}
    out
}

/// A scratch directory under the build's own tmp dir, so tests never write outside `target/`.
pub fn tmp(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("adam-alac");
    std::fs::create_dir_all(&d).expect("tmp dir");
    d.join(name)
}

/// Whether to run the live FFmpeg comparisons. Without FFmpeg they are skipped with a message, unless
/// `ADAM_REQUIRE_FFMPEG=1` (CI), where a missing FFmpeg fails the test.
pub fn have_ffmpeg() -> bool {
    if ffmpeg_available() {
        return true;
    }
    assert!(
        std::env::var_os("ADAM_REQUIRE_FFMPEG").is_none(),
        "ADAM_REQUIRE_FFMPEG is set but ffmpeg does not run"
    );
    eprintln!("ffmpeg not found: skipping the live comparison (the pinned SHA-256 checks still run)");
    false
}

/// A source whose bytes arrive over time, like the engine's in-progress cache download: a read past what has arrived
/// blocks until more does, `finish` makes the end real, `abort` turns every blocked and later read into an error.
#[derive(Clone)]
pub struct Growing {
    shared: Arc<(Mutex<State>, Condvar)>,
    pos: u64,
}

struct State {
    data: Vec<u8>,
    done: bool,
    aborted: bool,
}

impl Growing {
    pub fn new() -> Growing {
        Growing {
            shared: Arc::new((
                Mutex::new(State {
                    data: Vec::new(),
                    done: false,
                    aborted: false,
                }),
                Condvar::new(),
            )),
            pos: 0,
        }
    }

    pub fn push(&self, bytes: &[u8]) {
        self.shared.0.lock().unwrap().data.extend(bytes);
        self.shared.1.notify_all();
    }

    pub fn finish(&self) {
        self.shared.0.lock().unwrap().done = true;
        self.shared.1.notify_all();
    }

    pub fn abort(&self) {
        self.shared.0.lock().unwrap().aborted = true;
        self.shared.1.notify_all();
    }
}

impl Read for Growing {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let (m, cv) = &*self.shared;
        let mut g = m.lock().unwrap();
        loop {
            if g.aborted {
                return Err(io::Error::other("aborted"));
            }
            let len = g.data.len() as u64;
            if self.pos < len {
                let n = buf.len().min((len - self.pos) as usize);
                buf[..n].copy_from_slice(&g.data[self.pos as usize..self.pos as usize + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            if g.done {
                return Ok(0);
            }
            g = cv.wait(g).unwrap();
        }
    }
}

impl Seek for Growing {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match to {
            SeekFrom::Start(p) => self.pos = p,
            SeekFrom::Current(d) => self.pos = self.pos.saturating_add_signed(d),
            SeekFrom::End(_) => return Err(io::Error::other("length not known yet")),
        }
        Ok(self.pos)
    }
}
