//! A growing buffer between a live render (the Atmos binaural stages write into it as they produce) and the direct player
//! (which reads and seeks in it): reads block until bytes arrive, an abort unblocks them, and the bytes already made can
//! be read again, so a seek back works. Seeking ahead of what has arrived is allowed and waits for the render to get there
//! (a render runs faster than playback); past the end of a finished render it reads nothing. The bytes live in an
//! anonymous temporary file, so a long lossless render does not sit in memory.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Condvar, Mutex};

#[cfg(unix)]
fn write_at(f: &File, buf: &[u8], at: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::write_at(f, buf, at)
}
#[cfg(unix)]
fn read_at(f: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(f, buf, at)
}
#[cfg(windows)]
fn write_at(f: &File, buf: &[u8], at: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_write(f, buf, at)
}
#[cfg(windows)]
fn read_at(f: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(f, buf, at)
}

#[derive(Default)]
struct State {
    len: u64,
    done: bool,
    err: Option<String>,
    aborted: bool,
}

struct Shared {
    st: Mutex<State>,
    cv: Condvar,
    file: File,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The producer's end. Dropping it without [`finish`](LiveWriter::finish) ends the stream cleanly.
pub struct LiveWriter {
    sh: Arc<Shared>,
}

/// The consumer's end: `Read + Seek`.
pub struct LiveReader {
    sh: Arc<Shared>,
    pos: u64,
}

/// Aborts the stream from any thread: blocked reads return an error and the writer's next write fails.
#[derive(Clone)]
pub struct LiveHandle {
    sh: Arc<Shared>,
}

pub fn live() -> io::Result<(LiveWriter, LiveReader, LiveHandle)> {
    let sh = Arc::new(Shared {
        st: Mutex::new(State::default()),
        cv: Condvar::new(),
        file: tempfile::tempfile()?,
    });
    Ok((
        LiveWriter { sh: sh.clone() },
        LiveReader { sh: sh.clone(), pos: 0 },
        LiveHandle { sh },
    ))
}

impl LiveHandle {
    pub fn abort(&self) {
        self.sh.lock().aborted = true;
        self.sh.cv.notify_all();
    }

    /// Bytes written so far.
    pub fn written(&self) -> u64 {
        self.sh.lock().len
    }
}

impl LiveWriter {
    /// Ends the stream: `Err` is what the reader sees once it has read everything that was written.
    pub fn finish(self, result: Result<(), String>) {
        let mut st = self.sh.lock();
        st.done = true;
        st.err = result.err();
        drop(st);
        self.sh.cv.notify_all();
    }
}

impl Drop for LiveWriter {
    fn drop(&mut self) {
        let mut st = self.sh.lock();
        st.done = true;
        drop(st);
        self.sh.cv.notify_all();
    }
}

impl Write for LiveWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let at = {
            let st = self.sh.lock();
            if st.aborted {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "the render was aborted",
                ));
            }
            st.len
        };
        let n = write_at(&self.sh.file, buf, at)?;
        self.sh.lock().len = at + n as u64;
        self.sh.cv.notify_all();
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for LiveReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut st = self.sh.lock();
        loop {
            if st.aborted {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "the render was aborted",
                ));
            }
            if self.pos < st.len {
                let n = buf.len().min((st.len - self.pos) as usize);
                drop(st);
                let n = read_at(&self.sh.file, &mut buf[..n], self.pos)?;
                self.pos += n as u64;
                return Ok(n);
            }
            if st.done {
                return match &st.err {
                    Some(m) => Err(io::Error::other(m.clone())),
                    None => Ok(0),
                };
            }
            st = self.sh.cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Seek for LiveReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let p = match to {
            SeekFrom::Start(p) => p,
            SeekFrom::Current(d) => self.pos.checked_add_signed(d).ok_or_else(bad)?,
            SeekFrom::End(d) => {
                let st = self.sh.lock();
                if !st.done {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "the length of a live render is not known until it ends",
                    ));
                }
                st.len.checked_add_signed(d).ok_or_else(bad)?
            }
        };
        self.pos = p;
        Ok(p)
    }
}

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "seek before the start")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_read_waits_for_bytes_and_sees_the_end() {
        let (mut w, mut r, _h) = live().unwrap();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            w.write_all(b"hello").unwrap();
            std::thread::sleep(Duration::from_millis(20));
            w.write_all(b" world").unwrap();
            w.finish(Ok(()));
        });
        let mut s = String::new();
        r.read_to_string(&mut s).unwrap();
        assert_eq!(s, "hello world");
        t.join().unwrap();
    }

    #[test]
    fn an_abort_unblocks_a_waiting_read_and_stops_the_writer() {
        let (mut w, mut r, h) = live().unwrap();
        let t = std::thread::spawn(move || r.read(&mut [0u8; 4]));
        std::thread::sleep(Duration::from_millis(30));
        h.abort();
        let e = t.join().unwrap().unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::ConnectionAborted);
        assert!(w.write_all(b"x").is_err(), "the render stops writing");
    }

    #[test]
    fn a_seek_back_rereads_and_a_seek_ahead_waits_for_the_render() {
        let (mut w, mut r, _h) = live().unwrap();
        w.write_all(b"0123456789").unwrap();
        let mut b = [0u8; 4];
        r.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"0123");
        r.seek(SeekFrom::Start(2)).unwrap();
        r.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"2345");
        // ahead of what has arrived: the read waits for it
        r.seek(SeekFrom::Start(12)).unwrap();
        let t = std::thread::spawn(move || {
            let mut b = [0u8; 2];
            r.read_exact(&mut b).map(|_| b)
        });
        std::thread::sleep(Duration::from_millis(30));
        w.write_all(b"abcdef").unwrap();
        assert_eq!(&t.join().unwrap().unwrap(), b"cd");
    }

    #[test]
    fn a_seek_past_the_end_of_a_finished_render_reads_nothing() {
        let (mut w, mut r, _h) = live().unwrap();
        w.write_all(b"abc").unwrap();
        w.finish(Ok(()));
        r.seek(SeekFrom::Start(10)).unwrap();
        assert_eq!(r.read(&mut [0u8; 4]).unwrap(), 0);
        assert_eq!(r.seek(SeekFrom::End(-1)).unwrap(), 2);
    }

    #[test]
    fn the_end_of_an_unfinished_render_has_no_length() {
        let (_w, mut r, _h) = live().unwrap();
        assert_eq!(r.seek(SeekFrom::End(0)).unwrap_err().kind(), io::ErrorKind::Unsupported);
    }

    #[test]
    fn a_writer_error_reaches_the_reader_after_the_bytes() {
        let (mut w, mut r, _h) = live().unwrap();
        w.write_all(b"ab").unwrap();
        w.finish(Err("ffmpeg exited with status 1".into()));
        let mut b = [0u8; 2];
        r.read_exact(&mut b).unwrap();
        let e = r.read(&mut b).unwrap_err();
        assert!(e.to_string().contains("ffmpeg exited"), "{e}");
    }

    #[test]
    fn a_dropped_writer_ends_the_stream() {
        let (w, mut r, _h) = live().unwrap();
        drop(w);
        assert_eq!(r.read(&mut [0u8; 1]).unwrap(), 0);
    }
}
