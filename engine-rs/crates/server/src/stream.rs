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
        // A panic in the producer (a slicing slip in a parser, say) must end the stream as a failure: with both senders
        // gone the reader would take it for a clean end, and a cut-off track would look complete.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| produce(&mut w)))
            .unwrap_or_else(|_| Err("the producer panicked".to_owned()));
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
        // A panic in the producer (a slicing slip in a parser, say) must end the stream as a failure: with both senders
        // gone the reader would take it for a clean end, and a cut-off track would look complete.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| produce(&mut w)))
            .unwrap_or_else(|_| Err("the producer panicked".to_owned()));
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
    fn a_panicking_producer_is_a_502_not_an_empty_success() {
        let r = stream_media(&Context::background(), "audio/mp4", |_| panic!("boom"));
        assert_eq!(r.status, 502);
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

    /// The live video path advertises no byte ranges: native `<video>` seeking needs a fragment index, not a header change.
    #[test]
    fn the_transcode_path_advertises_no_ranges() {
        let r = stream_media(&Context::background(), "video/mp4", |w| {
            w.write_all(b"fMP4-first-bytes").map_err(|e| e.to_string())
        });
        assert_eq!(r.get("Accept-Ranges"), Some("none"));
    }

    /// Every write reaches the client as a chunk of its own: nothing is held back waiting for more, which is what keeps a
    /// player from stalling between fragments.
    #[test]
    fn every_write_is_its_own_chunk() {
        let (tx, rx) = sync_channel::<Msg>(64);
        let mut w = PipeWriter { tx };
        for _ in 0..50 {
            w.write_all(b"x").expect("write");
        }
        let chunks = std::iter::from_fn(|| rx.try_recv().ok())
            .filter(|m| matches!(m, Msg::Data(_)))
            .count();
        assert_eq!(chunks, 50, "writes were coalesced");
    }

    /// A coalescing writer is safe only when it flushes at top-level box boundaries, so the player never sees half a moof or
    /// mdat. This builds that candidate and proves the property; nothing wires it in.
    #[test]
    fn coalescing_is_safe_only_at_fragment_boundaries() {
        struct FragmentFlushWriter {
            buf: Vec<u8>,
            out: Vec<u8>,
            per_flush: Vec<usize>,
        }
        impl FragmentFlushWriter {
            fn write(&mut self, p: &[u8]) {
                self.buf.extend_from_slice(p);
                let mut delivered = 0;
                while self.buf.len() >= 8 {
                    let size = u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
                    if size < 8 || self.buf.len() < size {
                        break;
                    }
                    self.out.extend(self.buf.drain(..size));
                    delivered += size;
                }
                if delivered > 0 {
                    self.per_flush.push(delivered);
                }
            }
        }
        fn mp4box(typ: &str, payload: &[u8]) -> Vec<u8> {
            let mut b = ((8 + payload.len()) as u32).to_be_bytes().to_vec();
            b.extend_from_slice(typ.as_bytes());
            b.extend_from_slice(payload);
            b
        }
        let boxes = [
            mp4box("ftyp", b"iso5\x00\x00\x02\x00"),
            mp4box("moof", &[0xAA; 300]),
            mp4box("mdat", &[0xBB; 5000]),
            mp4box("moof", &[0xCC; 300]),
            mp4box("mdat", &[0xDD; 5000]),
        ];
        let stream: Vec<u8> = boxes.concat();
        let mut w = FragmentFlushWriter {
            buf: Vec::new(),
            out: Vec::new(),
            per_flush: Vec::new(),
        };
        // The pathological 7-byte writes FFmpeg's pipe output produces.
        for chunk in stream.chunks(7) {
            w.write(chunk);
        }
        assert_eq!(w.out, stream, "nothing lost or reordered");
        assert!(
            w.per_flush.iter().all(|n| *n >= 8),
            "every flush delivered whole boxes only"
        );
        assert_eq!(w.per_flush.iter().sum::<usize>(), stream.len());
        assert_eq!(w.per_flush.len(), boxes.len(), "one flush per box, not one per write");
    }
}
