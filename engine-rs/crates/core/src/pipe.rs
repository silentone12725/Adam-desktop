//! An in-memory synchronous pipe (Go's `io.Pipe`): a write blocks until the reader has consumed
//! it, and either end can close with an error that the other end then sees.

use std::io::{self, Read, Write};
use std::sync::{Arc, Condvar, Mutex};

/// An error shared between the two ends of a pipe (and so cloneable), carrying the original error.
#[derive(Clone)]
pub struct PipeError(pub Arc<anyhow::Error>);

impl std::fmt::Debug for PipeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&*self.0, f)
    }
}

impl std::fmt::Display for PipeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&*self.0, f)
    }
}

impl std::error::Error for PipeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref().as_ref())
    }
}

/// `io::ErrorKind::BrokenPipe` with this message is Go's `io.ErrClosedPipe`.
pub fn err_closed_pipe() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "io: read/write on closed pipe")
}

#[derive(Default)]
struct State {
    /// The chunk the writer is handing over, and how much of it the reader has taken.
    buf: Vec<u8>,
    pos: usize,
    writing: bool,
    /// Set when the reader closed: `Some(None)` is a plain closed pipe, `Some(Some(e))` a close with `e`.
    rerr: Option<Option<PipeError>>,
    /// Set when the writer closed: reads fail with this once the data is drained (`Some(None)` = EOF).
    werr: Option<Option<PipeError>>,
}

struct Shared {
    st: Mutex<State>,
    cv: Condvar,
}

pub struct PipeReader(Arc<Shared>);
pub struct PipeWriter(Arc<Shared>);

/// Makes a connected reader and writer.
pub fn pipe() -> (PipeReader, PipeWriter) {
    let s = Arc::new(Shared {
        st: Mutex::new(State::default()),
        cv: Condvar::new(),
    });
    (PipeReader(s.clone()), PipeWriter(s))
}

fn lock(s: &Shared) -> std::sync::MutexGuard<'_, State> {
    s.st.lock().unwrap_or_else(|e| e.into_inner())
}

impl PipeReader {
    /// Closes the read side; a blocked or later write fails with `err` (Go's `CloseWithError`).
    /// `err_closed_pipe()` gives the plain closed-pipe error.
    pub fn close_with_error(&self, err: io::Error) {
        let mut st = lock(&self.0);
        if st.rerr.is_none() {
            st.rerr = Some(
                if err.kind() == io::ErrorKind::BrokenPipe && err.get_ref().is_none_or(|e| !e.is::<PipeError>()) {
                    None
                } else {
                    Some(PipeError(Arc::new(anyhow::Error::new(err))))
                },
            );
        }
        self.0.cv.notify_all();
    }
}

impl Drop for PipeReader {
    fn drop(&mut self) {
        self.close_with_error(err_closed_pipe());
    }
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut st = lock(&self.0);
        loop {
            if st.rerr.is_some() {
                return Err(err_closed_pipe());
            }
            if st.pos < st.buf.len() {
                let n = out.len().min(st.buf.len() - st.pos);
                out[..n].copy_from_slice(&st.buf[st.pos..st.pos + n]);
                st.pos += n;
                self.0.cv.notify_all();
                return Ok(n);
            }
            match &st.werr {
                Some(None) => return Ok(0),
                Some(Some(e)) => return Err(io::Error::other(e.clone())),
                None => {}
            }
            if out.is_empty() {
                return Ok(0);
            }
            st = self.0.cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl PipeWriter {
    /// Closes the write side cleanly: the reader gets EOF once it has read everything written.
    pub fn close(&self) {
        let mut st = lock(&self.0);
        if st.werr.is_none() {
            st.werr = Some(None);
        }
        self.0.cv.notify_all();
    }

    /// Closes the write side with an error that the reader gets after it has read everything written.
    pub fn close_with_error(&self, err: anyhow::Error) {
        let mut st = lock(&self.0);
        if st.werr.is_none() {
            st.werr = Some(Some(PipeError(Arc::new(err))));
        }
        self.0.cv.notify_all();
    }
}

impl Drop for PipeWriter {
    fn drop(&mut self) {
        self.close();
    }
}

fn closed_by_reader(e: &Option<PipeError>) -> io::Error {
    match e {
        Some(e) => io::Error::other(e.clone()),
        None => err_closed_pipe(),
    }
}

impl Write for PipeWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut st = lock(&self.0);
        // One writer at a time, as in Go.
        while st.writing && st.rerr.is_none() && st.werr.is_none() {
            st = self.0.cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
        if st.werr.is_some() {
            return Err(err_closed_pipe());
        }
        if let Some(e) = &st.rerr {
            return Err(closed_by_reader(e));
        }
        if data.is_empty() {
            return Ok(0);
        }
        st.writing = true;
        st.buf = data.to_vec();
        st.pos = 0;
        self.0.cv.notify_all();
        while st.pos < st.buf.len() && st.rerr.is_none() {
            st = self.0.cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
        let taken = st.pos;
        let rerr = st.rerr.clone();
        st.buf.clear();
        st.pos = 0;
        st.writing = false;
        self.0.cv.notify_all();
        match rerr {
            Some(e) if taken < data.len() => {
                if taken > 0 {
                    Ok(taken)
                } else {
                    Err(closed_by_reader(&e))
                }
            }
            _ => Ok(data.len()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_flows_and_eof_follows_close() {
        let (mut r, mut w) = pipe();
        let h = std::thread::spawn(move || {
            w.write_all(b"hello ").unwrap();
            w.write_all(b"world").unwrap();
            w.close();
        });
        let mut s = String::new();
        r.read_to_string(&mut s).unwrap();
        h.join().unwrap();
        assert_eq!(s, "hello world");
    }

    #[test]
    fn writer_error_reaches_the_reader_after_the_data() {
        let (mut r, mut w) = pipe();
        let h = std::thread::spawn(move || {
            w.write_all(b"abc").unwrap();
            w.close_with_error(anyhow::anyhow!("boom"));
        });
        let mut got = Vec::new();
        let err = r.read_to_end(&mut got).unwrap_err();
        h.join().unwrap();
        assert_eq!(got, b"abc");
        assert!(err.to_string().contains("boom"), "{err}");
    }

    #[test]
    fn closing_the_reader_unblocks_a_blocked_writer() {
        let (r, mut w) = pipe();
        let h = std::thread::spawn(move || {
            let big = vec![0u8; 1 << 16];
            loop {
                if w.write_all(&big).is_err() {
                    return;
                }
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(30));
        r.close_with_error(err_closed_pipe());
        h.join().unwrap();
    }

    #[test]
    fn dropping_the_reader_fails_later_writes() {
        let (r, mut w) = pipe();
        drop(r);
        let e = w.write(b"x").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn small_reads_drain_one_large_write() {
        let (mut r, mut w) = pipe();
        let h = std::thread::spawn(move || {
            w.write_all(&[7u8; 1000]).unwrap();
        });
        let mut total = 0;
        let mut buf = [0u8; 10];
        loop {
            let n = r.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            assert!(buf[..n].iter().all(|b| *b == 7));
            total += n;
        }
        h.join().unwrap();
        assert_eq!(total, 1000);
    }
}
