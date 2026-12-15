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

/// What CavernPipeServer renders to. `Binaural` is the Go engine's mode (the HeadphoneVirtualizer, stereo); the others place the
/// JOC objects on a speaker layout, one output channel per speaker, in the order of the WAV channel mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    #[default]
    Binaural,
    S51,
    S71,
    S712,
    S714,
}

/// A speaker for `Save.dat`: elevation (`X`, negative above), azimuth (`Y`) and whether it carries only LFE.
type Speaker = (i32, i32, bool);

const FL: Speaker = (0, -30, false);
const FR: Speaker = (0, 30, false);
const FC: Speaker = (0, 0, false);
const LFE: Speaker = (0, 0, true);
const RL: Speaker = (0, -150, false);
const RR: Speaker = (0, 150, false);
const SL: Speaker = (0, -110, false);
const SR: Speaker = (0, 110, false);
const TFL: Speaker = (-45, -70, false);
const TFR: Speaker = (-45, 70, false);
const TRL: Speaker = (-45, -150, false);
const TRR: Speaker = (-45, 150, false);

impl Layout {
    pub const ALL: [Layout; 5] = [Layout::Binaural, Layout::S51, Layout::S71, Layout::S712, Layout::S714];

    pub fn name(self) -> &'static str {
        match self {
            Layout::Binaural => "binaural",
            Layout::S51 => "5.1",
            Layout::S71 => "7.1",
            Layout::S712 => "7.1.2",
            Layout::S714 => "7.1.4",
        }
    }

    pub fn parse(s: &str) -> Option<Layout> {
        Layout::ALL.into_iter().find(|l| l.name() == s)
    }

    /// Cavern's own standard layouts (`ChannelPrototype.HomeStandardMatrix` for 6, 8, 10 and 12 channels), in its order.
    fn speakers(self) -> &'static [Speaker] {
        match self {
            Layout::Binaural => &[(0, -30, false), (0, 30, false)],
            Layout::S51 => &[FL, FR, FC, LFE, SL, SR],
            Layout::S71 => &[FL, FR, FC, LFE, RL, RR, SL, SR],
            Layout::S712 => &[FL, FR, FC, LFE, RL, RR, SL, SR, TFL, TFR],
            Layout::S714 => &[FL, FR, FC, LFE, RL, RR, SL, SR, TFL, TFR, TRL, TRR],
        }
    }

    /// Output channels, which is what the pipe header must say and what the WAV carries.
    pub fn channels(self) -> u16 {
        self.speakers().len() as u16
    }

    /// The WAV channel mask. Cavern's channel order is the ascending order of these bits for every layout above.
    pub fn wav_mask(self) -> u32 {
        const M: [(Speaker, u32); 12] = [
            (FL, 0x1),
            (FR, 0x2),
            (FC, 0x4),
            (LFE, 0x8),
            (RL, 0x10),
            (RR, 0x20),
            (SL, 0x200),
            (SR, 0x400),
            (TFL, 0x1000),
            (TFR, 0x4000),
            (TRL, 0x8000),
            (TRR, 0x20000),
        ];
        self.speakers()
            .iter()
            .map(|sp| M.iter().find(|(m, _)| m == sp).map_or(0, |(_, bit)| *bit))
            .fold(0, |a, b| a | b)
    }

    /// The `Save.dat` that sets this layout: the channel count, each channel's elevation, azimuth and LFE flag, the
    /// environment (type, size), and the HeadphoneVirtualizer flag.
    pub fn save_dat(self) -> String {
        if self == Layout::Binaural {
            return MINIMAL_SAVE_DAT.to_owned();
        }
        let mut s = format!("{}\n", self.speakers().len());
        for (x, y, lfe) in self.speakers() {
            s.push_str(&format!("{x}\n{y}\n{}\n", if *lfe { "True" } else { "False" }));
        }
        s.push_str("0\n10\n7\n10\nFalse\n");
        s
    }

    /// The handshake the layout is rendered with. Cavern's documentation recommends 24 mandatory frames at an update rate of
    /// 64 for E-AC-3 with JOC; the binaural mode keeps the Go engine's 1 and 1024.
    fn handshake(self) -> (u8, u32) {
        if self == Layout::Binaural { (1, 1024) } else { (24, 64) }
    }
}

/// `IsAvailable`: whether CavernPipeServer can be found (`$ADAM_CAVERN`, then `PATH`).
pub fn is_available() -> bool {
    cavern_binary().is_some()
}

/// `cavernBinary`.
pub fn cavern_binary() -> Option<String> {
    cavern_binary_or_installed(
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

/// [`cavern_binary_in`], then the server the engine built itself (`cavern_install`).
fn cavern_binary_or_installed(adam_cavern: Option<&str>, path: Option<&std::ffi::OsStr>) -> Option<String> {
    cavern_binary_in(adam_cavern, path).or_else(|| {
        if cfg!(windows) {
            return None;
        }
        crate::cavern_install::installed().map(|p| p.to_string_lossy().into_owned())
    })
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
    layout: Layout,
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
            layout: Layout::Binaural,
        }
    }

    /// Renders to `layout` instead of the headphone virtualizer.
    pub fn with_layout(mut self, layout: Layout) -> CavernSource {
        self.layout = layout;
        self
    }
}

impl Source for CavernSource {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        // The speaker layouts have a `Save.dat` of their own in a private config folder (see `run`), so the user's Cavern
        // configuration is neither read nor changed; the virtualizer mode keeps the Go engine's behaviour of making sure the
        // user's file has it on.
        if self.layout == Layout::Binaural {
            let setup = match &self.home {
                Some(h) => ensure_hrtf_in(h),
                None => ensure_hrtf(),
            };
            if let Err(e) = setup {
                eprintln!("[cavern] Save.dat setup failed: {e} — continuing anyway");
            }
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
        if self.layout != Layout::Binaural {
            // .NET's ApplicationData is `$XDG_CONFIG_HOME`: a folder of our own holds the layout, so nothing of the user's changes.
            let cfg = run_dir.path().join("config");
            let dir = cfg.join("Cavern");
            std::fs::create_dir_all(&dir).map_err(|e| anyhow!("cavern: config folder: {e}"))?;
            std::fs::write(dir.join(SAVE_DAT_FILE), self.layout.save_dat())
                .map_err(|e| anyhow!("cavern: write Save.dat: {e}"))?;
            cmd.env("XDG_CONFIG_HOME", &cfg);
        }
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

        // The 8-byte handshake: BitDepth=32, mandatory frames, OutputChannels (LE u16), UpdateRate (LE i32). The binaural mode
        // sends the Go engine's 2 channels, 1 frame and 1024; a speaker layout its channel count and Cavern's recommended
        // E-AC-3 rendering detail.
        let (frames, rate) = self.layout.handshake();
        let mut hdr = [0u8; 8];
        hdr[0] = 32;
        hdr[1] = frames;
        hdr[2..4].copy_from_slice(&self.layout.channels().to_le_bytes());
        hdr[4..8].copy_from_slice(&rate.to_le_bytes());
        (&conn)
            .write_all(&hdr)
            .map_err(|e| anyhow!("cavern: send header: {e}"))?;

        write_streaming_wav_header_for(w, self.layout).map_err(|e| anyhow!("cavern: write WAV header: {e}"))?;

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

/// [`write_streaming_wav_header`] for a layout: the stereo layout is the same 44-byte header; the speaker layouts carry
/// `WAVE_FORMAT_EXTENSIBLE` (a 68-byte header) with the channel mask, so a player knows where each channel belongs.
pub fn write_streaming_wav_header_for(w: &mut dyn Write, layout: Layout) -> io::Result<()> {
    if layout == Layout::Binaural {
        return write_streaming_wav_header(w);
    }
    const SAMPLE_RATE: u32 = 48000;
    const BITS: u16 = 32;
    let ch = layout.channels();
    let block_align = ch * BITS / 8;
    let mut b = Vec::with_capacity(68);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    b.extend_from_slice(b"WAVE");
    b.extend_from_slice(b"fmt ");
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&0xFFFEu16.to_le_bytes()); // WAVE_FORMAT_EXTENSIBLE
    b.extend_from_slice(&ch.to_le_bytes());
    b.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    b.extend_from_slice(&(SAMPLE_RATE * u32::from(block_align)).to_le_bytes());
    b.extend_from_slice(&block_align.to_le_bytes());
    b.extend_from_slice(&BITS.to_le_bytes());
    b.extend_from_slice(&22u16.to_le_bytes()); // cbSize
    b.extend_from_slice(&BITS.to_le_bytes()); // valid bits
    b.extend_from_slice(&layout.wav_mask().to_le_bytes());
    // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
    b.extend_from_slice(&[
        0x03, 0, 0, 0, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
    ]);
    b.extend_from_slice(b"data");
    b.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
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
    // The stream is a fragmented MP4: Cavern gets its E-AC-3 samples, not the container.
    let mut cw = crate::ec3::Ec3Demux::new(ChunkWriter { conn, failed: false });
    let r = inner.stream(ctx, &mut cw);
    let mut cw = cw.into_inner();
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
