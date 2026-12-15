//! `core/cavern`: CavernPipeServer for lossless Dolby Atmos JOC binaural rendering.
//!
//! CavernPipeServer (<https://github.com/VoidXH/Cavern>) reconstructs the JOC objects of an EC-3 stream and outputs lossless
//! float32 stereo PCM through its HeadphoneVirtualizer. The protocol runs over a Unix socket, `$TMPDIR/CoreFxPipe_CavernPipe`:
//!
//! ```text
//! client to server: 8-byte header, length-prefixed EC-3 chunks, an end marker (-1)
//! server to client: length-prefixed float32 PCM chunks, an end marker (-1)
//! ```
//!
//! The 44-byte streaming WAV header is written here, before the PCM, so the endpoint emits a stream VLC can play.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use bad_apple_core::context::Context;
use bad_apple_core::pipeline::Source;

/// .NET puts a named pipe at `$TMPDIR/CoreFxPipe_<name>`.
pub const PIPE_NAME: &str = "CoreFxPipe_CavernPipe";
const SAVE_DAT_DIR: &str = ".config/Cavern";
const SAVE_DAT_FILE: &str = "Save.dat";
/// Bounds one PCM chunk; the length comes off the socket.
pub const MAX_CHUNK: i32 = 64 << 20;

/// The minimal valid Cavern `Save.dat` that enables the HeadphoneVirtualizer with a stereo layout. Each field is on its own
/// line: the Cavern deserializer is newline-delimited.
pub const MINIMAL_SAVE_DAT: &str = "2\n0\n-30\nFalse\n0\n30\nFalse\n0\n10\n7\n10\nTrue\n";

/// `IsAvailable`: whether CavernPipeServer can be found (`$ADAM_CAVERN`, then `PATH`).
pub fn is_available() -> bool {
    cavern_binary().is_some()
}

/// `cavernBinary`.
pub fn cavern_binary() -> Option<String> {
    cavern_binary_in(
        std::env::var("ADAM_CAVERN").ok().as_deref(),
        std::env::var_os("PATH").as_deref(),
    )
}

/// [`cavern_binary`] with the environment given. Windows has none: the bridge is a Unix socket, and Windows binaural uses
/// the FFmpeg path.
pub fn cavern_binary_in(adam_cavern: Option<&str>, path: Option<&std::ffi::OsStr>) -> Option<String> {
    if cfg!(windows) {
        return None;
    }
    if let Some(e) = adam_cavern.filter(|e| !e.is_empty()) {
        return Some(e.to_owned());
    }
    crate::proc::look_path_in("CavernPipeServer", path).map(|p| p.to_string_lossy().into_owned())
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// `EnsureHRTF`: writes the minimal `Save.dat` when it is absent or its HeadphoneVirtualizer is not on.
pub fn ensure_hrtf() -> Result<()> {
    let home = home_dir().ok_or_else(|| anyhow!("cavern: home dir: $HOME is not defined"))?;
    ensure_hrtf_in(&home)
}

/// [`ensure_hrtf`] for a given home directory.
pub fn ensure_hrtf_in(home: &Path) -> Result<()> {
    let dir = home.join(SAVE_DAT_DIR);
    let path = dir.join(SAVE_DAT_FILE);
    if let Ok(raw) = std::fs::read(&path) {
        // The last non-empty line must be "True".
        let text = String::from_utf8_lossy(&raw);
        if text.trim().rsplit('\n').next().is_some_and(|l| l.trim() == "True") {
            return Ok(()); // already correct
        }
    }
    std::fs::create_dir_all(&dir).map_err(|e| anyhow!("cavern: mkdir Save.dat dir: {e}"))?;
    std::fs::write(&path, MINIMAL_SAVE_DAT).map_err(|e| anyhow!("cavern: write Save.dat: {e}"))?;
    eprintln!("[cavern] HeadphoneVirtualizer enabled via {}", path.display());
    Ok(())
}

/// `CavernSource`: wraps an EC-3 source, spawns CavernPipeServer, streams the EC-3 through the socket and writes the float32
/// PCM as a streaming WAV to the writer.
pub struct CavernSource {
    inner: Arc<dyn Source>,
    /// Test seams: where `Save.dat` lives, the server binary, and what it is started with.
    pub(crate) home: Option<PathBuf>,
    pub(crate) binary: Option<String>,
    pub(crate) server_args: Vec<String>,
    pub(crate) server_env: Vec<(String, String)>,
}

impl CavernSource {
    /// `NewCavernSource`.
    pub fn new(inner: Arc<dyn Source>) -> CavernSource {
        CavernSource {
            inner,
            home: None,
            binary: None,
            server_args: Vec::new(),
            server_env: Vec::new(),
        }
    }
}

impl Source for CavernSource {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        let setup = match &self.home {
            Some(h) => ensure_hrtf_in(h),
            None => ensure_hrtf(),
        };
        if let Err(e) = setup {
            eprintln!("[cavern] Save.dat setup failed: {e} — continuing anyway");
        }
        let Some(bin) = self.binary.clone().or_else(cavern_binary) else {
            bail!("cavern: CavernPipeServer not found");
        };
        self.run(ctx, &bin, w)
    }
}

#[cfg(not(unix))]
impl CavernSource {
    fn run(&self, _: &Context, _: &str, _: &mut dyn Write) -> Result<()> {
        bail!("cavern: CavernPipeServer not found")
    }
}

#[cfg(unix)]
impl CavernSource {
    fn run(&self, ctx: &Context, bin: &str, w: &mut dyn Write) -> Result<()> {
        use std::os::unix::net::UnixStream;
        use std::process::{Command, Stdio};
        use std::sync::Mutex;

        // The server's socket goes in a directory of our own: in the shared temp directory another user could bind the name
        // first and receive the stream, or feed us audio of their own.
        let root = bad_apple_appdir::private_temp().map_err(|e| anyhow!("cavern: private directory: {e}"))?;
        let run_dir = tempfile::Builder::new()
            .prefix("cavern-")
            .tempdir_in(root)
            .map_err(|e| anyhow!("cavern: private directory: {e}"))?;
        let socket_path = run_dir.path().join(PIPE_NAME);
        // A Unix socket path holds at most 107 bytes (`sun_path`): past that .NET cannot create the pipe and the connect
        // below would only time out.
        if socket_path.as_os_str().len() > 107 {
            bail!(
                "cavern: the socket path {} is longer than a Unix socket allows; set TMPDIR to a shorter folder",
                socket_path.display()
            );
        }

        // Leaving early (the player went away, a socket error) must also stop the server and the inner source: the server
        // only exits on its own when the stream ends, so waiting for it with a live context would hang.
        let (ctx, cancel) = ctx.with_cancel();
        let mut cmd = Command::new(bin);
        cmd.args(&self.server_args)
            .env("TMPDIR", run_dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (k, v) in &self.server_env {
            cmd.env(k, v);
        }
        let child = cmd
            .spawn()
            .map_err(|e| anyhow!("cavern: start CavernPipeServer: {e}"))?;
        let child = Arc::new(Mutex::new(child));
        let watch = crate::proc::Watch::new(&ctx, child.clone());
        let _reap = Reap {
            child: child.clone(),
            cancel: &cancel,
            watch: Some(watch),
        };

        // Poll for the socket to appear (CavernPipeServer opens it asynchronously).
        let mut conn: Option<UnixStream> = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(c) = UnixStream::connect(&socket_path) {
                conn = Some(c);
                break;
            }
            ctx.sleep(Duration::from_millis(100)).map_err(|e| anyhow!("{e}"))?;
        }
        let Some(conn) = conn else {
            bail!("cavern: socket {} did not appear within 5s", socket_path.display());
        };

        // The 8-byte handshake: BitDepth=32, mandatoryFrames=1, OutputChannels=2 (LE u16), UpdateRate=1024 (LE i32).
        let mut hdr = [0u8; 8];
        hdr[0] = 32;
        hdr[1] = 1;
        hdr[2..4].copy_from_slice(&2u16.to_le_bytes());
        hdr[4..8].copy_from_slice(&1024u32.to_le_bytes());
        (&conn)
            .write_all(&hdr)
            .map_err(|e| anyhow!("cavern: send header: {e}"))?;

        write_streaming_wav_header(w).map_err(|e| anyhow!("cavern: write WAV header: {e}"))?;

        // The inner EC-3 source feeds the socket on its own thread.
        let feed_conn = conn.try_clone()?;
        let (inner, fctx) = (self.inner.clone(), ctx.clone());
        let ended = Arc::new(AtomicBool::new(false));
        let fended = ended.clone();
        let feeder = std::thread::spawn(move || feed_socket_marking(&fctx, feed_conn, inner.as_ref(), &fended));

        // Read the PCM chunks off the socket and write them out.
        read_socket_ending(&ctx, &conn, w, &ended)?;
        feeder.join().map_err(|_| anyhow!("cavern: feeder panicked"))?
    }
}

#[cfg(unix)]
struct Reap<'a> {
    child: Arc<std::sync::Mutex<std::process::Child>>,
    cancel: &'a bad_apple_core::context::Canceller,
    watch: Option<crate::proc::Watch>,
}

#[cfg(unix)]
impl Drop for Reap<'_> {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(w) = self.watch.take() {
            w.finish();
        }
        let mut c = self.child.lock().unwrap_or_else(|e| e.into_inner());
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// `writeStreamingWAVHeader`: a 44-byte RIFF header with an open-ended data chunk (size 0xFFFFFFFF), so the stream is
/// treated as unbounded.
pub fn write_streaming_wav_header(w: &mut dyn Write) -> io::Result<()> {
    const SAMPLE_RATE: u32 = 48000;
    const NUM_CH: u32 = 2;
    const BITS: u32 = 32; // float32
    const AUDIO_FMT: u16 = 3; // IEEE float
    let byte_rate = SAMPLE_RATE * NUM_CH * BITS / 8;
    let block_align = (NUM_CH * BITS / 8) as u16;
    let mut b = Vec::with_capacity(44);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // file size placeholder
    b.extend_from_slice(b"WAVE");
    b.extend_from_slice(b"fmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&AUDIO_FMT.to_le_bytes());
    b.extend_from_slice(&(NUM_CH as u16).to_le_bytes());
    b.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    b.extend_from_slice(&byte_rate.to_le_bytes());
    b.extend_from_slice(&block_align.to_le_bytes());
    b.extend_from_slice(&(BITS as u16).to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // data size placeholder
    w.write_all(&b)
}

/// Sends what the inner source writes as `[u32 length][bytes]` chunks of at most 4096 bytes.
struct ChunkWriter<W: Write> {
    conn: W,
    failed: bool,
}

impl<W: Write> Write for ChunkWriter<W> {
    fn write(&mut self, p: &[u8]) -> io::Result<usize> {
        for chunk in p.chunks(4096) {
            let r = self
                .conn
                .write_all(&(chunk.len() as u32).to_le_bytes())
                .and_then(|()| self.conn.write_all(chunk));
            if let Err(e) = r {
                self.failed = true;
                return Err(e);
            }
        }
        Ok(p.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `feedSocket`: forwards the inner source to the Cavern socket as length-prefixed chunks, ending with -1.
pub fn feed_socket<W: Write>(ctx: &Context, conn: W, inner: &dyn Source) -> Result<()> {
    feed_socket_marking(ctx, conn, inner, &AtomicBool::new(false))
}

/// [`feed_socket`], setting `ended` once the end marker is on the socket: the reader then knows that a server that closes
/// the connection has finished and not died.
pub fn feed_socket_marking<W: Write>(ctx: &Context, conn: W, inner: &dyn Source, ended: &AtomicBool) -> Result<()> {
    let mut cw = ChunkWriter { conn, failed: false };
    let r = inner.stream(ctx, &mut cw);
    if cw.failed {
        // A socket error: that is what ends the feed, and no end marker follows.
        return r.and(Err(anyhow!("cavern: socket write failed")));
    }
    // The end-of-input sentinel.
    if cw.conn.write_all(&0xFFFF_FFFFu32.to_le_bytes()).is_ok() {
        ended.store(true, Ordering::SeqCst);
    }
    match r {
        Err(e) if !is_eof(&e) => Err(e),
        _ => Ok(()),
    }
}

fn is_eof(e: &anyhow::Error) -> bool {
    e.chain()
        .filter_map(|c| c.downcast_ref::<io::Error>())
        .any(|io| io.kind() == io::ErrorKind::UnexpectedEof)
}

/// Reads exactly `buf.len()` bytes, checking the context while a read waits. `Ok(false)` is a connection that closed before
/// the first byte; one that closes after it is an error.
fn read_full_or_eof<R: Read>(ctx: &Context, conn: &mut R, buf: &mut [u8]) -> io::Result<bool> {
    let mut got = 0;
    while got < buf.len() {
        match conn.read(&mut buf[got..]) {
            Ok(0) if got == 0 => return Ok(false),
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "unexpected EOF")),
            Ok(n) => got += n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                ) =>
            {
                if let Some(c) = ctx.err() {
                    return Err(io::Error::other(c.to_string()));
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

/// [`read_full_or_eof`] where any EOF is an error.
fn read_full<R: Read>(ctx: &Context, conn: &mut R, buf: &mut [u8]) -> io::Result<()> {
    if read_full_or_eof(ctx, conn, buf)? {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::UnexpectedEof, "EOF"))
    }
}

/// `readSocket`: copies the length-prefixed PCM chunks from the socket to `w` until the end marker (-1).
pub fn read_socket<R>(ctx: &Context, conn: R, w: &mut dyn Write) -> Result<()>
where
    R: Read + ReadTimeout,
{
    read_socket_ending(ctx, conn, w, &AtomicBool::new(false))
}

/// [`read_socket`] for the real CavernPipeServer, which never sends an end marker: after it reads ours it stops and closes the
/// connection. A close at a chunk boundary is therefore the end of the stream once `input_ended` says the end marker went
/// out; before that, or in the middle of a chunk, it is a server that died and stays an error.
pub fn read_socket_ending<R>(ctx: &Context, conn: R, w: &mut dyn Write, input_ended: &AtomicBool) -> Result<()>
where
    R: Read + ReadTimeout,
{
    let mut conn = conn;
    // A read that waits must come back now and then to see whether the context ended.
    let _ = conn.set_poll(Duration::from_millis(100));
    let mut lenbuf = [0u8; 4];
    loop {
        if let Some(e) = ctx.err() {
            return Err(anyhow!("{e}"));
        }
        match read_full_or_eof(ctx, &mut conn, &mut lenbuf) {
            Ok(true) => {}
            Ok(false) if input_ended.load(Ordering::SeqCst) => return Ok(()),
            Ok(false) => bail!("cavern: read chunk length: EOF"),
            Err(e) => bail!("cavern: read chunk length: {e}"),
        }
        let length = i32::from_le_bytes(lenbuf);
        if length < 0 {
            return Ok(()); // end of stream
        }
        if length > MAX_CHUNK {
            bail!("cavern: chunk of {length} bytes exceeds the {MAX_CHUNK} byte limit");
        }
        let mut data = vec![0u8; length as usize];
        read_full(ctx, &mut conn, &mut data).map_err(|e| anyhow!("cavern: read chunk data: {e}"))?;
        w.write_all(&data)?;
    }
}

/// A reader whose blocking reads can be made to time out.
pub trait ReadTimeout {
    fn set_poll(&mut self, d: Duration) -> io::Result<()>;
}

#[cfg(unix)]
impl ReadTimeout for &std::os::unix::net::UnixStream {
    fn set_poll(&mut self, d: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(d))
    }
}

#[cfg(unix)]
impl ReadTimeout for std::os::unix::net::UnixStream {
    fn set_poll(&mut self, d: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(d))
    }
}
