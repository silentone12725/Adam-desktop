//! The connection the FairPlay CBCS stream decrypts through (`fairplay.CBCSDialer` in Go): the DRM backend opens one per
//! stream attempt, and the Apple provider and the FairPlay sources only dial it.

use std::io::{Read, Write};

use anyhow::Result;

use crate::context::Context;

/// A connection to the in-process DRM backend's CBCS service (`net.Conn`).
pub trait Conn: Read + Write + Send {}

/// `fairplay.CBCSDialer`: opens a FairPlay decryption connection for each stream attempt.
pub trait CbcsDialer: Send + Sync {
    fn dial_cbcs(&self, ctx: &Context) -> Result<Box<dyn Conn>>;
    /// `inProcessDialer`: whether the connections are in-process pipes rather than sockets to another process. An
    /// in-process pipe cannot go stale from idleness, so the decrypt loop never reconnects it for that.
    fn in_process(&self) -> bool {
        false
    }
}

/// One end of [`net_pipe`]: Go's `net.Pipe` end. Writes block until the other end has read them. Dropping an end closes
/// it: the other end reads EOF after the data already written, and its writes fail with a closed-pipe error.
pub struct PipeConn {
    r: crate::pipe::PipeReader,
    w: crate::pipe::PipeWriter,
}

impl Read for PipeConn {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.r.read(b)
    }
}

impl Write for PipeConn {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.w.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Conn for PipeConn {}

/// `net.Pipe()`: two connected in-memory ends.
pub fn net_pipe() -> (PipeConn, PipeConn) {
    let (r1, w1) = crate::pipe::pipe();
    let (r2, w2) = crate::pipe::pipe();
    (PipeConn { r: r1, w: w2 }, PipeConn { r: r2, w: w1 })
}
