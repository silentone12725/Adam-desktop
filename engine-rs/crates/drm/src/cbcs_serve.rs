//! Port of `engine/core/drm/cbcs_serve.go`: the FairPlay sample protocol the wrapper's former `handle()` spoke over the
//! in-process pipe, with key opening and sample decryption injected so the protocol is testable without the library.
//!
//! ```text
//! repeat:  [u8 len][adamID] [u8 len][keyURI]                  select a key
//!          ([u32 LE size][sample] -> [decrypted sample])*     decrypt samples
//!          [u32 LE 0]                                         end of this key
//! ```
//!
//! A zero size ends the current key, not the connection. The connection ends when the client closes it at a record
//! boundary (EOF where a header or size would start; EOF inside a record is an error), or when a header is empty or its
//! key cannot be opened.

use std::io::{self, Read};

use anyhow::{Result, anyhow};
use bad_apple_core::cbcs::Conn;
use bad_apple_core::context::Context;

/// One sample is far under a megabyte in practice; the size comes off the wire as a `u32` that would otherwise allocate
/// up to 4 GiB.
pub const MAX_CBCS_SAMPLE: u32 = 64 << 20;

/// Decrypts one sample in place.
pub type Decrypt = Box<dyn FnMut(&mut [u8]) -> Result<()> + Send>;

/// Why a fixed-size read stopped: `Eof` means no bytes at all (a clean place to end), anything else is a failure.
enum ReadStop {
    Eof,
    Err(io::Error),
}

fn read_full(r: &mut dyn Read, buf: &mut [u8]) -> Result<(), ReadStop> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) if n == 0 => return Err(ReadStop::Eof),
            Ok(0) => return Err(ReadStop::Err(io::ErrorKind::UnexpectedEof.into())),
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(ReadStop::Err(e)),
        }
    }
    Ok(())
}

/// A `[u8 len][bytes]` field. `Ok(None)` is a clean EOF before the length byte.
fn read_short_bytes(r: &mut dyn Read) -> Result<Option<Vec<u8>>, ReadStop> {
    let mut n = [0u8; 1];
    read_full(r, &mut n)?;
    if n[0] == 0 {
        return Ok(Some(Vec::new()));
    }
    let mut buf = vec![0u8; n[0] as usize];
    match read_full(r, &mut buf) {
        Ok(()) => Ok(Some(buf)),
        // Go turns an EOF inside the field into ErrUnexpectedEOF.
        Err(ReadStop::Eof) => Err(ReadStop::Err(io::ErrorKind::UnexpectedEof.into())),
        Err(e) => Err(e),
    }
}

/// `serveCBCS`. `Ok(())` for every clean end; an error for a truncated record, an oversized sample, a key that would not
/// open, a decrypt failure, a write failure or a finished context.
pub fn serve_cbcs(
    ctx: &Context,
    conn: &mut dyn Conn,
    open_key: &mut dyn FnMut(&str, &str) -> Result<Decrypt>,
) -> Result<()> {
    loop {
        let adam_id = match read_short_bytes(conn) {
            Ok(Some(b)) => b,
            Err(ReadStop::Eof) => return Ok(()), // the client finished
            Err(ReadStop::Err(e)) => return Err(anyhow!("short string: {e}")),
            Ok(None) => return Ok(()),
        };
        if adam_id.is_empty() {
            return Ok(()); // matches handle(): adamSize <= 0 ends the session
        }
        let uri = match read_short_bytes(conn) {
            Ok(Some(b)) => b,
            // EOF where the URI should start is a truncated record, unlike EOF before the adam ID.
            Err(ReadStop::Eof) => return Err(anyhow!("short string: EOF")),
            Err(ReadStop::Err(e)) => return Err(anyhow!("short string: {e}")),
            Ok(None) => return Ok(()),
        };
        ctx.check()?;
        let mut decrypt = open_key(&String::from_utf8_lossy(&adam_id), &String::from_utf8_lossy(&uri))?;
        loop {
            ctx.check()?;
            let mut size_buf = [0u8; 4];
            match read_full(conn, &mut size_buf) {
                Ok(()) => {}
                Err(ReadStop::Eof) => return Ok(()), // the client closed after its last sample
                Err(ReadStop::Err(e)) => return Err(e.into()),
            }
            let size = u32::from_le_bytes(size_buf);
            if size == 0 {
                break; // key switch: the next header selects a new key
            }
            if size > MAX_CBCS_SAMPLE {
                return Err(anyhow!(
                    "CBCS sample of {size} bytes exceeds the {MAX_CBCS_SAMPLE} byte limit"
                ));
            }
            let mut sample = vec![0u8; size as usize];
            match read_full(conn, &mut sample) {
                Ok(()) => {}
                Err(ReadStop::Eof) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
                Err(ReadStop::Err(e)) => return Err(e.into()),
            }
            decrypt(&mut sample).map_err(|e| bad_apple_core::wrap("decrypt CBCS sample", e))?;
            io::Write::write_all(conn, &sample)?;
        }
    }
}
