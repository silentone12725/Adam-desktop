//! Turns a handler that pushes bytes into a writer (`pm.Stream(ctx, id, kind, w)`) into a response body that is read,
//! with `firstByteWriter`'s rule: an error before the first byte is a 502, not an empty 200.

use std::io::{self, Read, Write};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use bad_apple_core::context::Context;

use crate::app::{Body, Response};

enum Msg {
    Data(Vec<u8>),
    Done(Result<(), String>),
}

/// The producer's end. A write fails once the client has gone, which ends the stream.
pub struct PipeWriter {
    tx: SyncSender<Msg>,
}

impl Write for PipeWriter {
    fn write(&mut self, p: &[u8]) -> io::Result<usize> {
        if p.is_empty() {
            return Ok(0);
        }
        self.tx
            .send(Msg::Data(p.to_vec()))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "client went away"))?;
        Ok(p.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct PipeReader {
    rx: Receiver<Msg>,
    buf: Vec<u8>,
    pos: usize,
    done: bool,
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.pos < self.buf.len() {
                let n = out.len().min(self.buf.len() - self.pos);
                out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            if self.done {
                return Ok(0);
            }
            match self.rx.recv() {
                Ok(Msg::Data(d)) => {
                    self.buf = d;
                    self.pos = 0;
                }
                Ok(Msg::Done(Ok(()))) | Err(_) => self.done = true,
                // The producer failed after headers went out: the client sees a truncated stream.
                Ok(Msg::Done(Err(e))) => {
                    self.done = true;
                    return Err(io::Error::other(e));
                }
            }
        }
    }
}

/// A body filled by `produce` on its own thread, with no wait for the first byte: the caller has set the headers already. An
/// error from `produce` ends the body with a read error, which the server turns into a dropped connection (Go's
/// `http.ErrAbortHandler`), so the client sees a failed fetch instead of a short body that looks complete.
pub fn pipe_body<F>(produce: F) -> Body
where
    F: FnOnce(&mut dyn Write) -> Result<(), String> + Send + 'static,
{
    let (tx, rx) = sync_channel::<Msg>(8);
    let done_tx = tx.clone();
    std::thread::spawn(move || {
        let mut w = PipeWriter { tx };
        let r = produce(&mut w);
        let _ = done_tx.send(Msg::Done(r));
    });
    Body::Stream(Box::new(PipeReader {
        rx,
        buf: Vec::new(),
        pos: 0,
        done: false,
    }))
}

/// `streamMedia`: runs `produce` on its own thread, writing into the response. `content_type` is set with the first byte.
pub fn stream_media<F>(ctx: &Context, content_type: &str, produce: F) -> Response
where
    F: FnOnce(&mut dyn Write) -> Result<(), String> + Send + 'static,
{
    let (tx, rx) = sync_channel::<Msg>(8);
    let done_tx = tx.clone();
    std::thread::spawn(move || {
        let mut w = PipeWriter { tx };
        let r = produce(&mut w);
        let _ = done_tx.send(Msg::Done(r));
    });
    match rx.recv() {
        Ok(Msg::Data(first)) => {
            let reader = PipeReader {
                rx,
                buf: first,
                pos: 0,
                done: false,
            };
            Response::new(200)
                .header("Content-Type", content_type)
                .header("Accept-Ranges", "none")
                .body(Body::Stream(Box::new(reader)))
        }
        // The client went away: nothing to report.
        Ok(Msg::Done(Err(_))) if ctx.err().is_some() => Response::new(200),
        Ok(Msg::Done(Err(e))) => Response::json(502, &serde_json::json!({"error": e})),
        Ok(Msg::Done(Ok(()))) | Err(_) => Response::new(200),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(r: Response) -> Vec<u8> {
        let mut out = Vec::new();
        if let Body::Stream(mut s) = r.body {
            let _ = s.read_to_end(&mut out);
        }
        out
    }

    #[test]
    fn bytes_flow_with_the_headers_of_the_first_one() {
        let r = stream_media(&Context::background(), "audio/mp4", |w| {
            w.write_all(b"ab").map_err(|e| e.to_string())?;
            w.write_all(b"cd").map_err(|e| e.to_string())
        });
        assert_eq!(
            (r.status, r.get("Content-Type"), r.get("Accept-Ranges")),
            (200, Some("audio/mp4"), Some("none"))
        );
        assert_eq!(read_all(r), b"abcd");
    }

    #[test]
    fn an_error_before_the_first_byte_is_a_502() {
        let r = stream_media(&Context::background(), "audio/mp4", |_| Err("boom".into()));
        assert_eq!(r.status, 502);
        assert_eq!(r.bytes(), b"{\"error\":\"boom\"}\n");
    }

    #[test]
    fn an_error_after_the_first_byte_truncates() {
        let r = stream_media(&Context::background(), "audio/mp4", |w| {
            w.write_all(b"ab").map_err(|e| e.to_string())?;
            Err("late".into())
        });
        assert_eq!(r.status, 200);
        assert_eq!(read_all(r), b"ab");
    }
}
