//! The direct-output player behind the `vlc/*` routes (custom-player-spec.md section 8).
//!
//! An opt-in second backend for lossless audio: the engine decodes the ALAC itself ([`bad_apple_alac`]) and plays it to the device
//! through a sink ([`bad_apple_sink`]: ALSA on Linux, exclusive WASAPI on Windows) instead of handing the file to libvlc. It is off
//! until the app switches it on (`PUT /api/v1/audio/output`), and with it off the libvlc path is exactly what it was: each
//! route asks [`Direct`] first, and an idle `Direct` answers `None`.
//!
//! Anything that keeps the direct path from playing a track fails that load, with the reason reported by
//! `GET /api/v1/audio/output`: a DSP-processed session, no cache file to read, a device that refuses the exact format, a device
//! that went away (`Failed`). Nothing falls back silently.

use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::handlers::vlc::{AwaitErr, VLC_SOURCE_WAIT, await_vlc_source};
use crate::source::Source;
use bad_apple_alac::{PcmStream, SymphoniaDecoder};
use bad_apple_playback::Session;
use bad_apple_player::{AbortFn, DspConfig, Player, PlayerConfig, PlayerEvent, PlayerState, Track};
use bad_apple_sink::{AudioOutputSink, status_label};
use serde_json::{Value, json};

use crate::app::{Request, Response};
use crate::engine::Engine;
use crate::gates::playback_cache_qualifier;

/// Makes the output device of this platform. Chosen once at assembly; tests give it a fake.
pub trait SinkFactory: Send + Sync {
    /// The backend's name for the status route (`alsa`, `wasapi`).
    fn name(&self) -> &'static str;
    /// A fresh sink. `pipewire`: the user allowed the sink to ask PipeWire to free a busy card for this session.
    fn make(&self, pipewire: bool) -> Result<Box<dyn AudioOutputSink>, String>;
    /// A sink for lossy audio (AAC, radio, video sound, Atmos renders): the exclusive device when it takes the stream, else the
    /// shared output, which mixes with other programs and needs no bit-perfect path. A layer with no such mode gives its
    /// ordinary sink.
    fn make_shared(&self) -> Result<Box<dyn AudioOutputSink>, String> {
        self.make(false)
    }
    /// Where the next sinks play and how: `device` is one of [`devices`](Self::devices) (`None` is the system's default),
    /// `exclusive` asks lossless for the bit-perfect device (off: the system mixer). Sinks already open keep what they had.
    fn configure(&self, _device: Option<String>, _exclusive: bool) {}
    /// The output devices the user may choose: (id, name). The default device is not listed.
    fn devices(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}

/// The user's choice of output, shared by a factory's sinks.
#[derive(Debug, Clone)]
pub struct OutputChoice {
    pub device: Option<String>,
    pub exclusive: bool,
}

impl Default for OutputChoice {
    fn default() -> Self {
        OutputChoice {
            device: None,
            exclusive: true,
        }
    }
}

/// A saved output device id in the form the devices are listed with now.
pub fn current_device_id(id: String) -> String {
    #[cfg(target_os = "linux")]
    if let Some(new) = bad_apple_sink_alsa::stable_name(&id, &bad_apple_sink_alsa::list_cards()) {
        return new;
    }
    id
}

/// The real device layer of this platform, `None` where there is none.
pub fn platform_factory() -> Option<Arc<dyn SinkFactory>> {
    #[cfg(target_os = "linux")]
    {
        Some(Arc::new(AlsaFactory::default()))
    }
    #[cfg(windows)]
    {
        Some(Arc::new(WasapiFactory::default()))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        None
    }
}

/// How a device id that names an output of the desktop's mixer starts.
#[cfg(target_os = "linux")]
const PIPEWIRE_DEVICE: &str = "pipewire:NODE=";

/// `pactl -f json list sinks` as (device id, name).
#[cfg(target_os = "linux")]
fn mixer_outputs(json: &[u8]) -> Vec<(String, String)> {
    let v: Value = serde_json::from_slice(json).unwrap_or_default();
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let node = s["name"].as_str().filter(|n| !n.contains(['"', '\\']))?;
            let name = s["description"].as_str().unwrap_or(node);
            Some((format!("{PIPEWIRE_DEVICE}\"{node}\""), name.to_owned()))
        })
        .collect()
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct AlsaFactory {
    choice: Mutex<OutputChoice>,
}

#[cfg(target_os = "linux")]
impl SinkFactory for AlsaFactory {
    fn name(&self) -> &'static str {
        "alsa"
    }

    fn make(&self, pipewire: bool) -> Result<Box<dyn AudioOutputSink>, String> {
        let c = self.choice.lock().unwrap_or_else(|e| e.into_inner()).clone();
        // An output of the desktop's mixer (Bluetooth, HDMI, speakers): shared, on the one chosen.
        if let Some(node) = c.device.as_ref().filter(|d| d.starts_with(PIPEWIRE_DEVICE)) {
            return bad_apple_sink_alsa::AlsaSink::shared_on(node.clone())
                .map(|s| Box::new(s) as Box<dyn AudioOutputSink>);
        }
        // Direct output off: lossless goes through the system's shared output like any other program's sound.
        if !c.exclusive {
            return bad_apple_sink_alsa::AlsaSink::system_shared().map(|s| Box::new(s) as Box<dyn AudioOutputSink>);
        }
        let cfg = bad_apple_sink_alsa::AlsaConfig { device: c.device };
        bad_apple_sink_alsa::AlsaSink::system(cfg, pipewire)
            .and_then(bad_apple_sink_alsa::AlsaSink::or_shared)
            .map(|s| Box::new(s) as Box<dyn AudioOutputSink>)
    }

    fn make_shared(&self) -> Result<Box<dyn AudioOutputSink>, String> {
        let device = self.choice.lock().unwrap_or_else(|e| e.into_inner()).device.clone();
        if let Some(node) = device.as_ref().filter(|d| d.starts_with(PIPEWIRE_DEVICE)) {
            return bad_apple_sink_alsa::AlsaSink::shared_on(node.clone())
                .map(|s| Box::new(s) as Box<dyn AudioOutputSink>);
        }
        bad_apple_sink_alsa::AlsaSink::system_lossy(bad_apple_sink_alsa::AlsaConfig { device }, false)
            .map(|s| Box::new(s) as Box<dyn AudioOutputSink>)
    }

    fn configure(&self, device: Option<String>, exclusive: bool) {
        *self.choice.lock().unwrap_or_else(|e| e.into_inner()) = OutputChoice { device, exclusive };
    }

    fn devices(&self) -> Vec<(String, String)> {
        let cards = bad_apple_sink_alsa::playback_devices()
            .into_iter()
            .map(|(id, name)| (id, format!("{name}, bit-perfect")));
        // The mixer's outputs by name; none where `pactl` is missing.
        let sinks = std::process::Command::new("pactl")
            .args(["-f", "json", "list", "sinks"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| mixer_outputs(&o.stdout))
            .unwrap_or_default();
        sinks.into_iter().chain(cards).collect()
    }
}

#[cfg(windows)]
#[derive(Default)]
struct WasapiFactory {
    choice: Mutex<OutputChoice>,
}

#[cfg(windows)]
impl SinkFactory for WasapiFactory {
    fn name(&self) -> &'static str {
        "wasapi"
    }

    fn make(&self, _pipewire: bool) -> Result<Box<dyn AudioOutputSink>, String> {
        // Test switch for machines whose only audio device cannot do exclusive mode (a virtual machine's remote audio):
        // lossless then goes through the system mixer, which is no longer bit-perfect. Never set it for listening.
        let c = self.choice.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let shared = !c.exclusive || std::env::var("ADAM_WASAPI_SHARED").is_ok_and(|v| v == "1");
        Ok(Box::new(bad_apple_sink_wasapi::WasapiSink::new(
            bad_apple_sink_wasapi::WasapiConfig {
                device_id: c.device,
                shared,
            },
        )))
    }

    /// Lossy audio goes through the system mixer: it converts any rate or layout and does not silence other applications.
    fn make_shared(&self) -> Result<Box<dyn AudioOutputSink>, String> {
        let device_id = self.choice.lock().unwrap_or_else(|e| e.into_inner()).device.clone();
        Ok(Box::new(bad_apple_sink_wasapi::WasapiSink::new(
            bad_apple_sink_wasapi::WasapiConfig {
                device_id,
                shared: true,
            },
        )))
    }

    fn configure(&self, device: Option<String>, exclusive: bool) {
        *self.choice.lock().unwrap_or_else(|e| e.into_inner()) = OutputChoice { device, exclusive };
    }

    fn devices(&self) -> Vec<(String, String)> {
        bad_apple_sink_wasapi::list_devices().unwrap_or_default()
    }
}

/// Why a session does or does not go to the direct player.
#[derive(Debug, PartialEq, Eq)]
pub enum Wants {
    /// Not applicable and not worth reporting: switched off, no device layer, not a lossless track.
    No,
    /// Applicable, but kept off the direct path for this reason (reported by the status route).
    Bypass(String),
    Yes,
}

/// The renders the engine makes of an Atmos track: AAC fMP4 (`binaural`) or a streaming WAV (`binaural-lossless`, `speakers-*`).
pub fn is_spatial_render(mode: &str) -> bool {
    matches!(mode, "binaural" | "binaural-lossless" | "binaural-player") || mode.starts_with("speakers-")
}

/// What the status route and the fallbacks need to remember.
#[derive(Default)]
struct Inner {
    /// The player that holds the track (the exclusive one or the shared one; see [`Direct::player`]).
    player: Option<Arc<Player>>,
    exclusive: Option<Arc<Player>>,
    shared: Option<Arc<Player>>,
    /// The session whose track the player holds, from a successful start until a stop, a failure or a load elsewhere.
    owner: Option<String>,
    rate: u32,
    length_ms: i64,
    /// The track played to its end.
    ended: bool,
    fallback_reason: Option<String>,
    dsp_bypassed: bool,
    /// The track is lossless (the exclusive path); false for AAC, radio and video sound.
    lossless: bool,
    /// Tracks queued behind the one playing, in order: the player says when each starts.
    pending: VecDeque<Pending>,
    /// The output choice the cached players were made under.
    out_ver: u64,
}

/// A track handed to the player after the current one.
struct Pending {
    ordinal: u64,
    session: String,
    length_ms: i64,
    lossless: bool,
}

/// The audio processing the user chose: the equalizer, loudness normalisation.
struct AudioState {
    /// The equalizer from the EQ settings (flat when none is set).
    eq: DspConfig,
    eq_on: bool,
    normalise: bool,
}

impl Default for AudioState {
    fn default() -> Self {
        AudioState {
            eq: DspConfig::default(),
            eq_on: true,
            normalise: false,
        }
    }
}

/// The player's equalizer for AutoEQ / EqualizerAPO settings: the enabled bands of a known kind, with the preamp. The EQ is
/// Off (flat) without an enabled band, as everywhere else in the engine.
pub fn dsp_from_settings(s: &bad_apple_dsp::autoeq::Settings) -> DspConfig {
    use bad_apple_player::{BandKind, EqBand, EqConfig};
    let s = s.effective();
    DspConfig {
        eq: EqConfig {
            preamp_db: s.preamp,
            bands: s
                .bands
                .iter()
                .filter(|b| b.enabled)
                .filter_map(|b| {
                    Some(EqBand {
                        kind: BandKind::from_code(&b.kind)?,
                        freq: b.freq,
                        gain_db: b.gain,
                        q: b.q,
                    })
                })
                .collect(),
        },
    }
}

pub struct Direct {
    /// Serialises making and replacing players: stopping the old one and opening a device can take seconds, and must not
    /// happen under `inner`, which `/vlc/time` and every other route take.
    build: Mutex<()>,
    /// The output last chosen, as given to the factory.
    choice: Mutex<OutputChoice>,
    factory: Option<Arc<dyn SinkFactory>>,
    /// Set by [`shutdown`](Self::shutdown): no player is made after it.
    closed: AtomicBool,
    enabled: AtomicBool,
    /// Pause was the last thing asked for: a load still opening its track starts it paused.
    held: AtomicBool,
    pipewire: AtomicBool,
    /// The last volume the app set (percent), -1 before any: a player made later starts at it.
    volume: std::sync::atomic::AtomicI32,
    /// Counts the changes of output device and mode, so cached players made under an older choice are replaced.
    out_ver: AtomicU64,
    audio: Mutex<AudioState>,
    inner: Arc<Mutex<Inner>>,
}

/// The frame a position in milliseconds is at, for a given rate. The position comes from the request, so a huge one
/// saturates (the source clamps it to the track) instead of overflowing.
fn frames_at(pos_ms: i64, rate: u32) -> u64 {
    (pos_ms.max(0) as u64).saturating_mul(u64::from(rate)) / 1000
}

/// Moves the track `player` has just started to `start_ms`. `Err` when it cannot: the player failed or stopped since.
fn start_at(player: &Player, start_ms: i64) -> Result<(), String> {
    let rate = player.heard_position().map_or(0, |p| p.rate);
    player.seek(frames_at(start_ms, rate)).map_err(|e| {
        let why = match player.state() {
            PlayerState::Failed(reason) => reason,
            _ => e.to_string(),
        };
        format!("could not start at {start_ms} ms: {why}")
    })
}

/// A readable, seekable source with a name the player threads can own.
pub trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

/// The libvlc-style callback source (a cache file, or an in-progress download) as a `Read + Seek`.
pub struct SourceReader {
    src: Arc<dyn Source>,
    pos: u64,
}

impl SourceReader {
    pub fn new(src: Arc<dyn Source>) -> SourceReader {
        SourceReader { src, pos: 0 }
    }
}

impl Read for SourceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.src.read(buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SourceReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(o) => Some(o),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => match self.src.size() {
                s if s >= 0 => (s as u64).checked_add_signed(d),
                // The download has not finished: its length is not known yet, so "from the end" has no meaning.
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "the length is not known yet",
                    ));
                }
            },
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        self.src.seek(target)?;
        self.pos = target;
        Ok(target)
    }
}

impl Direct {
    pub fn new(factory: Option<Arc<dyn SinkFactory>>) -> Direct {
        Direct {
            build: Mutex::new(()),
            choice: Mutex::default(),
            factory,
            closed: AtomicBool::new(false),
            enabled: AtomicBool::new(false),
            held: AtomicBool::new(false),
            pipewire: AtomicBool::new(false),
            volume: std::sync::atomic::AtomicI32::new(-1),
            out_ver: AtomicU64::new(0),
            audio: Mutex::new(AudioState::default()),
            inner: Arc::default(),
        }
    }

    /// No device layer: the engine answers `supported: false`.
    pub fn unsupported() -> Direct {
        Direct::new(None)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn supported(&self) -> bool {
        self.factory.is_some()
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::SeqCst);
    }

    /// Whether the sink may ask PipeWire to free a busy card for this session.
    pub fn set_pipewire(&self, on: bool) {
        // A sink is made with or without it, so a change needs new players.
        if self.pipewire.swap(on, Ordering::SeqCst) != on {
            self.out_ver.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Chooses the output device (`None`: the system's default) and whether lossless takes it exclusively (bit-perfect) or
    /// goes through the system mixer. The track playing is not interrupted; the next one opens the new choice.
    pub fn set_output(&self, device: Option<String>, exclusive: bool) {
        let changed = {
            let mut c = self.choice.lock().unwrap_or_else(|e| e.into_inner());
            let changed = c.device != device || c.exclusive != exclusive;
            *c = OutputChoice {
                device: device.clone(),
                exclusive,
            };
            changed
        };
        if let Some(f) = &self.factory {
            f.configure(device, exclusive);
        }
        // Every audio setting passes through here: only another output moves the sound.
        if changed {
            self.out_ver.fetch_add(1, Ordering::SeqCst);
            self.move_playing();
        }
    }

    /// Takes the track playing to the output now chosen. A live stream cannot be read again from a position: it, and
    /// anything that could not be moved, changes with the next load.
    fn move_playing(&self) {
        let _building = self.build.lock().unwrap_or_else(|e| e.into_inner());
        let Some(factory) = self.factory.as_ref() else { return };
        let (player, shared) = {
            let g = self.lock();
            let Some(p) = g
                .player
                .clone()
                .filter(|_| g.owner.is_some() && !g.ended && g.length_ms > 0)
            else {
                return;
            };
            let shared = g.shared.as_ref().is_some_and(|s| Arc::ptr_eq(s, &p));
            (p, shared)
        };
        let sink = if shared {
            factory.make_shared()
        } else {
            factory.make(self.pipewire.load(Ordering::SeqCst))
        };
        match sink {
            Ok(sink) => {
                if player.set_sink(sink).is_err() {
                    return;
                }
                let other = {
                    let mut g = self.lock();
                    g.out_ver = self.out_ver.load(Ordering::SeqCst);
                    g.rate = player.position().map_or(g.rate, |p| p.rate);
                    if shared { g.exclusive.take() } else { g.shared.take() }
                };
                if let Some(p) = other {
                    p.stop();
                }
            }
            Err(reason) => self.lock().fallback_reason = Some(reason),
        }
    }

    /// The chosen output device, `None` for the system's default.
    pub fn device(&self) -> Option<String> {
        self.choice.lock().unwrap_or_else(|e| e.into_inner()).device.clone()
    }

    /// [`set_output`](Self::set_output) for the device alone; the same device again changes nothing.
    pub fn set_device(&self, device: Option<String>) {
        let exclusive = {
            let c = self.choice.lock().unwrap_or_else(|e| e.into_inner());
            if c.device == device {
                return;
            }
            c.exclusive
        };
        self.set_output(device, exclusive);
    }

    /// The devices the user can pick from: (id, name).
    pub fn output_devices(&self) -> Vec<(String, String)> {
        self.factory.as_ref().map(|f| f.devices()).unwrap_or_default()
    }

    fn audio(&self) -> std::sync::MutexGuard<'_, AudioState> {
        self.audio.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The processing the players apply now, and gives it to every player there is.
    fn push_audio(&self) {
        let (dsp, normalise) = {
            let a = self.audio();
            (if a.eq_on { a.eq.clone() } else { DspConfig::default() }, a.normalise)
        };
        let g = self.lock();
        for p in [&g.exclusive, &g.shared].into_iter().flatten() {
            p.set_dsp(dsp.clone());
            p.set_normalise(normalise);
        }
    }

    /// The equalizer settings that play (the manual EQ or the output's preset). The track playing follows within a block.
    pub fn set_eq(&self, s: &bad_apple_dsp::autoeq::Settings) {
        self.audio().eq = dsp_from_settings(s);
        self.push_audio();
    }

    /// Turns the equalizer on or off without forgetting its settings.
    pub fn set_eq_enabled(&self, on: bool) {
        self.audio().eq_on = on;
        self.push_audio();
    }

    /// Loudness normalisation (Sound Check): tracks that start from now on are measured and levelled.
    pub fn set_normalise(&self, on: bool) {
        self.audio().normalise = on;
        self.push_audio();
    }

    /// Whether the direct player holds a track (playing, paused, or played to its end and not yet replaced).
    pub fn is_active(&self) -> bool {
        self.lock().owner.is_some()
    }

    /// The playback session whose track the direct player holds.
    pub fn owner(&self) -> Option<String> {
        self.lock().owner.clone()
    }

    /// Does this session go to the direct player?
    pub fn wants(&self, codec: &str, kind: &str, spatial_audio: &str) -> Wants {
        if !self.supported() || !self.enabled() || kind != "song" {
            return Wants::No;
        }
        if spatial_audio.is_empty() {
            if !matches!(codec, "alac" | "aac") {
                return Wants::No;
            }
        } else if !is_spatial_render(spatial_audio) {
            // EQ, Atmos and binaural all process the audio, and a render this player does not know how to read cannot be played.
            return Wants::Bypass(format!(
                "{spatial_audio} spatial audio is not a render the direct player reads"
            ));
        }
        Wants::Yes
    }

    pub fn note_bypass(&self, reason: &str) {
        let mut g = self.lock();
        g.dsp_bypassed = true;
        g.fallback_reason = Some(reason.to_owned());
    }

    pub fn note_fallback(&self, reason: &str) {
        self.lock().fallback_reason = Some(reason.to_owned());
    }

    /// Reads the stream's headers (blocking on an in-progress download until they arrive) and returns the track to play.
    pub fn prepare(&self, codec: &str, reader: Box<dyn ReadSeek>, abort: AbortFn) -> Result<Track, String> {
        if codec == "aac" {
            let stream = bad_apple_aac::AacStream::open(reader).map_err(|e| format!("reading the stream: {e}"))?;
            // A stream that goes through ffmpeg can be stuck waiting on it: the abort stops that too.
            let ext = stream.abort_handle();
            let both: AbortFn = Arc::new(move || {
                abort();
                ext();
            });
            return Ok(Track::new(stream).with_abort(both));
        }
        let stream =
            PcmStream::open(reader, SymphoniaDecoder::new()).map_err(|e| format!("reading the stream: {e}"))?;
        Ok(Track::new(stream).with_abort(abort))
    }

    /// The track for a live Atmos render: the FFmpeg binaural render is AAC fMP4, every other render a streaming WAV.
    pub fn prepare_spatial(&self, mode: &str, reader: Box<dyn ReadSeek>, abort: AbortFn) -> Result<Track, String> {
        if mode == "binaural" {
            return self.prepare("aac", reader, abort);
        }
        let stream = crate::wavstream::WavStream::open(reader).map_err(|e| format!("reading the render: {e}"))?;
        if mode == "binaural-player" {
            return Ok(
                match bad_apple_player::Binaural::new(stream, &crate::hrirs::for_rate(48_000)) {
                    Ok(bed) => Track::new(bed).with_abort(abort),
                    // Neither 5.1 nor 7.1: played as it is.
                    Err(stream) => Track::new(stream).with_abort(abort),
                },
            );
        }
        Ok(Track::new(stream).with_abort(abort))
    }

    /// Opens a regular `.m4a` file for the direct player: the track, and its length in milliseconds when the file says.
    /// `Err` carries the reason and whether the file is simply not ALAC (`true`) rather than unreadable.
    pub fn prepare_file(&self, file: std::fs::File) -> Result<(Track, i64), (String, bool)> {
        let stream = PcmStream::open(file, SymphoniaDecoder::new()).map_err(|e| {
            let not_alac = !matches!(&e, bad_apple_alac::StreamError::Read(bad_apple_alac::ReadError::Io(_)));
            (format!("reading the file: {e}"), not_alac)
        })?;
        let rate = u64::from(stream.info().sample_rate.max(1));
        let frames = stream.total_frames().or_else(|| {
            stream
                .reader()
                .index()
                .last()
                .map(|l| (l.start + l.frames).saturating_sub(stream.info().trim.start))
        });
        let length_ms = frames.map_or(0, |f| (f * 1000 / rate) as i64);
        Ok((Track::new(stream), length_ms))
    }

    /// The player for the next track: the exclusive one (lossless, bit-perfect) or the shared one (lossy). Only one holds the
    /// device at a time: the other lets go of it first.
    fn player(&self, shared: bool) -> Result<Arc<Player>, String> {
        // Stopping a player and opening a device can each take seconds (a hung device, `pw-dump`): neither runs under `inner`,
        // so `/vlc/time` and the other routes keep answering meanwhile.
        let _building = self.build.lock().unwrap_or_else(|e| e.into_inner());
        // A load still on its way in must not open the device again, with nothing left to close it.
        if self.closed.load(Ordering::SeqCst) {
            return Err("the engine is shutting down".to_owned());
        }
        let (stale, have) = {
            let mut g = self.lock();
            let mut stale = Vec::new();
            // The output choice changed since these players were made: they are let go, the new ones open the new device.
            let want = self.out_ver.load(Ordering::SeqCst);
            if g.out_ver != want {
                g.out_ver = want;
                stale.extend([g.exclusive.take(), g.shared.take()].into_iter().flatten());
            }
            stale.extend(if shared { g.exclusive.clone() } else { g.shared.clone() });
            // The player holding the track is about to stop: the track is no longer ours.
            if let Some(current) = &g.player
                && stale.iter().any(|p| Arc::ptr_eq(p, current))
            {
                g.player = None;
                g.owner = None;
                g.pending.clear();
            }
            (stale, if shared { g.shared.clone() } else { g.exclusive.clone() })
        };
        for p in stale {
            p.stop();
        }
        // A player whose device thread never answered is dropped, not reused: the next one opens the device afresh.
        let (hung, have) = {
            let mut g = self.lock();
            let g = &mut *g;
            let mut hung = Vec::new();
            for slot in [&mut g.exclusive, &mut g.shared] {
                if slot.as_ref().is_some_and(|p| p.is_stuck()) {
                    hung.extend(slot.take());
                }
            }
            // The current one too: else its last owner is dropped further down, under the lock.
            if g.player.as_ref().is_some_and(|p| p.is_stuck()) {
                hung.extend(g.player.take());
                g.owner = None;
                g.pending.clear();
            }
            let have = have.filter(|p| !p.is_stuck());
            (hung, have)
        };
        drop(hung); // waits a limited time for its threads, so outside the lock
        if let Some(p) = have {
            self.lock().player = Some(p.clone());
            return Ok(p);
        }
        let factory = self.factory.as_ref().ok_or("no audio output on this platform")?;
        let sink = if shared {
            factory.make_shared()?
        } else {
            factory.make(self.pipewire.load(Ordering::SeqCst))?
        };
        let player = Arc::new(Player::new(sink, PlayerConfig::default()));
        if let Some(events) = player.events() {
            let inner = self.inner.clone();
            let this = Arc::downgrade(&player);
            std::thread::Builder::new()
                .name("adam-direct-events".into())
                .spawn(move || {
                    for ev in events {
                        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                        // Another player holds the track now: this one's events are not about it.
                        let mine = match (&g.player, this.upgrade()) {
                            (Some(a), Some(b)) => Arc::ptr_eq(a, &b),
                            _ => false,
                        };
                        if !mine {
                            continue;
                        }
                        match ev {
                            PlayerEvent::Finished => g.ended = true,
                            // A queued track began (gapless or crossfaded): it owns the player from here.
                            PlayerEvent::TrackStarted(o) => {
                                if let Some(i) = g.pending.iter().position(|q| q.ordinal == o) {
                                    g.pending.drain(..i);
                                    if let Some(q) = g.pending.pop_front() {
                                        g.owner = Some(q.session);
                                        g.length_ms = q.length_ms;
                                        g.lossless = q.lossless;
                                        g.ended = false;
                                        if let Some(p) = this.upgrade().and_then(|p| p.position()) {
                                            g.rate = p.rate;
                                        }
                                    }
                                }
                            }
                            PlayerEvent::StateChanged(PlayerState::Failed(reason)) => {
                                // The device went away or refused a write: the track is no longer ours.
                                g.fallback_reason = Some(reason);
                                g.owner = None;
                            }
                            _ => {}
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        let mut g = self.lock();
        if shared {
            g.shared = Some(player.clone());
        } else {
            g.exclusive = Some(player.clone());
        }
        g.player = Some(player.clone());
        Ok(player)
    }

    /// Plays `track` for `session_id`, opening the device. `Err` is the reason it could not (device busy, format refused...):
    /// the load fails with it.
    pub fn begin(&self, session_id: &str, track: Track, start_ms: i64, length_ms: i64) -> Result<(), String> {
        self.begin_on(false, session_id, track, start_ms, length_ms)
    }

    /// [`begin`](Self::begin) on the shared output (lossy audio: AAC, radio, the sound of a music video).
    pub fn begin_shared(&self, session_id: &str, track: Track, start_ms: i64, length_ms: i64) -> Result<(), String> {
        self.begin_on(true, session_id, track, start_ms, length_ms)
    }

    fn begin_on(
        &self,
        shared: bool,
        session_id: &str,
        track: Track,
        start_ms: i64,
        length_ms: i64,
    ) -> Result<(), String> {
        let player = self.player(shared)?;
        self.push_audio();
        if let Ok(v) = u8::try_from(self.volume.load(Ordering::SeqCst)) {
            player.set_volume(v);
        }
        // A load elsewhere replaced the track, or this is the first: the previous one is not ours to finish.
        {
            let mut g = self.lock();
            g.owner = None;
            g.ended = false;
            g.pending.clear();
        }
        if let Err(e) = player.play(track) {
            let reason = e.to_string();
            let mut g = self.lock();
            g.fallback_reason = Some(reason.clone());
            return Err(reason);
        }
        let rate = player.position().map_or(0, |p| p.rate);
        {
            let mut g = self.lock();
            g.owner = Some(session_id.to_owned());
            // Again: the previous track's `Finished` can arrive between the reset above and `play`.
            g.ended = false;
            g.lossless = !shared;
            g.rate = rate;
            g.length_ms = length_ms;
            g.fallback_reason = None;
            g.dsp_bypassed = false;
        }
        // A very short track can be over already, and the reset has just forgotten that it ended: the player still knows.
        if player.state() == PlayerState::Stopped && player.heard_position().is_some() {
            self.lock().ended = true;
        }
        if start_ms > 0
            && let Err(reason) = start_at(&player, start_ms)
        {
            // A seek is only refused by a player that no longer holds the track: the load failed.
            player.stop();
            let mut g = self.lock();
            g.owner = None;
            g.pending.clear();
            g.fallback_reason = Some(reason.clone());
            return Err(reason);
        }
        Ok(())
    }

    /// Queues `track` behind the one playing, for gapless playback (or a crossfade of `crossfade_ms`): the player takes it at
    /// the end of the current track without a gap. Only on the same output as the track playing; `Err` says why not and the
    /// caller loads it the ordinary way when the current one ends.
    pub fn queue_next(
        &self,
        session_id: &str,
        track: Track,
        length_ms: i64,
        shared: bool,
        crossfade_ms: u32,
    ) -> Result<(), String> {
        let p = {
            let g = self.lock();
            g.owner.as_ref().ok_or("nothing is playing")?;
            let want = if shared { g.shared.clone() } else { g.exclusive.clone() };
            let want = want.ok_or("the track playing is on the other output")?;
            if !g.player.as_ref().is_some_and(|c| Arc::ptr_eq(c, &want)) {
                return Err("the track playing is on the other output".into());
            }
            want
        };
        let ordinal = if crossfade_ms > 0 {
            p.queue_next_crossfade(track, crossfade_ms)
        } else {
            p.queue_next(track)
        }
        .map_err(|e| e.to_string())?;
        self.lock().pending.push_back(Pending {
            ordinal,
            session: session_id.to_owned(),
            length_ms,
            lossless: !shared,
        });
        Ok(())
    }

    /// Takes back the track queued behind the one playing, unless it can already be heard.
    pub fn unqueue(&self) -> bool {
        let Some(p) = self.active_player() else { return false };
        let done = p.unqueue();
        if done {
            self.lock().pending.clear();
        }
        done
    }

    fn active_player(&self) -> Option<Arc<Player>> {
        let g = self.lock();
        g.owner.as_ref()?;
        g.player.clone()
    }

    /// Remembers whether the load on its way should start paused (`pause`), or not (`resume`, `stop`, a new load).
    pub(crate) fn hold(&self, on: bool) {
        self.held.store(on, Ordering::SeqCst);
    }

    pub fn pause(&self) -> bool {
        self.active_player().is_some_and(|p| {
            // `NotPlaying` (already paused or stopped) is not an error to the caller: the route answers 200 as libvlc does.
            let _ = p.pause();
            true
        })
    }

    pub fn resume(&self) -> bool {
        self.active_player().is_some_and(|p| {
            let _ = p.resume();
            true
        })
    }

    /// Stops the track (the device is closed) and forgets who owned it.
    pub fn stop(&self) -> bool {
        let Some(p) = self.active_player() else { return false };
        p.stop();
        let mut g = self.lock();
        g.owner = None;
        g.pending.clear();
        true
    }

    pub fn owns(&self, session_id: &str) -> bool {
        self.lock().owner.as_deref() == Some(session_id)
    }

    /// Seeks the owning session's track to `pos_ms`.
    pub fn seek(&self, pos_ms: i64) -> Result<(), String> {
        let (p, rate) = {
            let g = self.lock();
            (g.player.clone().ok_or("no player")?, g.rate)
        };
        p.seek(frames_at(pos_ms, rate)).map_err(|e| e.to_string())?;
        // A seek after the end starts the track again: it has not ended any more.
        self.lock().ended = false;
        Ok(())
    }

    pub fn set_volume(&self, percent: i32) {
        self.volume.store(percent.clamp(0, 100), Ordering::SeqCst);
        if let Some(p) = self.lock().player.clone() {
            p.set_volume(percent.clamp(0, 100) as u8);
        }
    }

    /// The body of `GET /vlc/time` while the direct player holds the track.
    pub fn time(&self) -> Option<Value> {
        let g = self.lock();
        let session = g.owner.clone()?;
        let p = g.player.clone()?;
        let (ended, length_ms) = (g.ended, g.length_ms);
        drop(g);
        // The last position heard stays once the track has played out: 0 is only for one that never started.
        let pos_ms = p.heard_position().map_or(0, |p| p.millis());
        let state = match (p.state(), ended) {
            (_, true) => "ended",
            (PlayerState::Playing | PlayerState::Draining, _) => "playing",
            (PlayerState::Paused, _) => "paused",
            (PlayerState::Opening, _) => "opening",
            (PlayerState::Stopped, _) => "stopped",
            (PlayerState::Failed(_), _) => "error",
        };
        Some(json!({
            "posMs": pos_ms, "lengthMs": length_ms, "state": state, "sessionId": session,
            "volume": p.volume(), "muted": false, "eof": ended,
            // Reading or decoding the source failed: an end is then never the real end of the track.
            "failed": matches!(p.state(), PlayerState::Failed(_)),
        }))
    }

    /// The body of `GET /api/v1/audio/output`.
    pub fn status(&self) -> Value {
        let g = self.lock();
        let (active, reason, dsp, lossless) =
            (g.owner.is_some(), g.fallback_reason.clone(), g.dsp_bypassed, g.lossless);
        let player = g.player.clone();
        drop(g);
        let st = player.as_ref().map(|p| p.status());
        let negotiated = st.as_ref().and_then(|s| s.negotiated.clone());
        json!({
            "supported": self.supported(),
            "enabled": self.enabled(),
            "active": active,
            "lossless": active && lossless,
            "backend": self.factory.as_ref().map(|f| f.name()),
            "negotiated": negotiated.as_ref().map(|n| json!({
                "rate": n.rate, "channels": n.channels, "bits": n.valid_bits, "container": format!("{:?}", n.container),
                "exclusive": n.exclusive, "backend": n.backend, "device": n.device,
            })),
            "label": st.as_ref().and_then(|s| s.label.clone()).or_else(|| negotiated.map(|n| status_label(&n, false, 100))),
            "volume": st.as_ref().map_or(100, |s| s.volume_percent),
            "dsp_bypassed": dsp,
            "fallback_reason": reason,
        })
    }

    /// Engine shutdown: the player stops and the device is released.
    pub fn shutdown(&self) {
        // Waits for a player being made, so it is not left holding the device.
        let _building = self.build.lock().unwrap_or_else(|e| e.into_inner());
        self.closed.store(true, Ordering::SeqCst);
        let players = {
            let mut g = self.lock();
            g.owner = None;
            g.player = None;
            [g.exclusive.take(), g.shared.take()]
        };
        for p in players.into_iter().flatten() {
            p.stop();
        }
    }
}

// ── the seam in the vlc routes ──────────────────────────────────────────────────────────────────────────────────────────

pub(crate) fn pause(e: &Engine) -> Option<Response> {
    // Before looking for a player: a load that has none yet reads this once it has started its track.
    e.direct.hold(true);
    e.direct.is_active().then(|| {
        e.direct.pause();
        Response::new(200)
    })
}

pub(crate) fn resume(e: &Engine) -> Option<Response> {
    e.direct.hold(false);
    e.direct.is_active().then(|| {
        e.direct.resume();
        Response::new(200)
    })
}

pub(crate) fn stop(e: &Engine) -> Option<Response> {
    // Ordered with the loads even when nothing is playing yet: a load still opening its track must not start it after this.
    e.direct.hold(false);
    let mut stopped = false;
    e.vlc_loads.stop(|| stopped = e.direct.stop());
    stopped.then(|| Response::new(200))
}

pub(crate) fn time(e: &Engine) -> Option<Response> {
    e.direct.time().map(|v| Response::json(200, &v))
}

pub(crate) fn volume(e: &Engine, percent: i32) -> Option<Response> {
    e.direct.is_active().then(|| {
        e.direct.set_volume(percent);
        Response::new(200)
    })
}

pub(crate) fn seek(e: &Engine, session_id: &str, pos_ms: i64) -> Option<Response> {
    e.direct.is_active().then(|| {
        if !e.direct.owns(session_id) {
            return Response::error(409, "session does not own the player");
        }
        match e.direct.seek(pos_ms) {
            Ok(()) => Response::json(200, &json!({"actualStartMs": pos_ms})),
            Err(m) => Response::error(500, &m),
        }
    })
}

/// A `vlc/load` for a track the direct player may take. `Some` is the answer to send; `None` means it did not (switch off,
/// or a track it cannot read, with the reason on the status route).
pub(crate) fn try_load(
    e: &Arc<Engine>,
    r: &Request,
    session_id: &str,
    sess: &Session,
    start_ms: i64,
    queue: Option<u32>,
) -> Option<Response> {
    match e.direct.wants(&sess.codec, &sess.kind, &sess.spatial_audio) {
        Wants::No => return None,
        Wants::Bypass(reason) => {
            e.direct.note_bypass(&reason);
            return None;
        }
        Wants::Yes => {}
    }
    let pm = e.pm.clone()?;
    // The EQ that plays now (the manual one or the output's preset), read fresh so a change made elsewhere is not missed.
    if let Some(eq) = &e.autoeq {
        e.direct.set_eq(&eq.active_now());
    }
    if !sess.spatial_audio.is_empty() {
        if queue.is_some() {
            return Some(Response::error(409, "a spatial render cannot be queued"));
        }
        return try_load_spatial(e, r, &pm, session_id, sess, start_ms);
    }
    // A queued track replaces nothing: it must not cancel a load still on its way, only give way to one.
    let load_seq = match queue {
        Some(_) => e.vlc_loads.current(),
        None => {
            e.direct.hold(false);
            e.vlc_loads.begin()
        }
    };
    let qualifier = playback_cache_qualifier(&sess.codec, sess.sample_rate);
    // This session's download goes first (nothing to hold back when it is already well
    // ahead or finished).
    let mut hold = true;
    if let Some(dc) = &e.disk_cache {
        let cached = dc.path(&sess.asset_id, &qualifier).is_some();
        let ahead = dc
            .get_streaming(&sess.asset_id, &qualifier)
            .is_some_and(|spw| spw.written() >= crate::gates::ALAC_START_BYTES);
        hold = !(cached || ahead);
    }
    // A track queued behind the one playing must not hold the playing track's own download back.
    let hold = hold && queue.is_none();
    // Taking the foreground is ordered with the loads: a request already overtaken must not take it from the newer one.
    let mut gate = 0;
    if !e.vlc_loads.while_current(load_seq, || {
        if r.ctx.err().is_none() {
            gate = e.alac.foreground(session_id, hold);
        }
    }) {
        return Some(Response::error(409, "superseded by a newer load"));
    }
    // Waits out a pre-warm download that holds the track.
    let src = match await_vlc_source(e, &r.ctx, session_id, &sess.asset_id, &qualifier, VLC_SOURCE_WAIT) {
        Ok(s) => s,
        Err(err) => {
            e.alac.release(gate);
            // Only a fixed message goes out: the error can hold file paths and addresses.
            let (code, why) = match &err {
                AwaitErr::NoDiskCache => (503, err.to_string()),
                AwaitErr::Timeout => (504, err.to_string()),
                AwaitErr::Canceled => (408, err.to_string()),
                AwaitErr::Io(io) => {
                    eprintln!("[direct] load failed: stage=open cause={:?}", io.kind());
                    (500, "audio source unavailable".to_owned())
                }
            };
            return Some(Response::error(code, &format!("opening the track: {why}")));
        }
    };
    let src: Arc<dyn Source> = Arc::from(src);
    // The gate holds other downloads until the one feeding this track is far enough ahead; a cached file needs no hold.
    match e
        .disk_cache
        .as_ref()
        .and_then(|dc| dc.get_streaming(&sess.asset_id, &qualifier))
    {
        Some(spw) => {
            e.alac.bind_writer(gate, &spw, hold);
            // Looked at after binding: a download that ends now releases the selection itself, or shows here.
            if spw.written() >= crate::gates::ALAC_START_BYTES || spw.ended() {
                e.alac.release(gate);
            }
        }
        None => e.alac.release(gate),
    }
    let release = |src: &Arc<dyn Source>| {
        src.abort();
        src.close();
    };
    let abort: AbortFn = {
        let s = src.clone();
        Arc::new(move || s.abort())
    };
    let track = match e
        .direct
        .prepare(&sess.codec, Box::new(SourceReader::new(src.clone())), abort)
    {
        Ok(t) => t,
        Err(reason) => {
            release(&src);
            e.alac.release(gate);
            e.direct.note_fallback(&reason);
            return None;
        }
    };
    apply_track(
        e,
        r,
        &pm,
        session_id,
        sess,
        start_ms,
        load_seq,
        track,
        false,
        &|| {
            release(&src);
            e.alac.release(gate);
        },
        queue,
    )
}

/// Starts `track` on the direct player, unless the load was superseded, abandoned or its session released. `release` lets go of
/// the track's source; `shared` plays on the shared output (lossy audio, renders). `None` means libvlc loads it instead.
#[allow(clippy::too_many_arguments)]
fn apply_track(
    e: &Arc<Engine>,
    r: &Request,
    pm: &Arc<bad_apple_playback::Manager>,
    session_id: &str,
    sess: &Session,
    start_ms: i64,
    load_seq: u64,
    track: Track,
    spatial: bool,
    release: &dyn Fn(),
    queue: Option<u32>,
) -> Option<Response> {
    enum Skip {
        Abandoned,
        Released,
        Failed(String),
    }
    let mut track = Some(track);
    let applied = e.vlc_loads.run_if_current(load_seq, || {
        if r.ctx.err().is_some() {
            return Err(Skip::Abandoned);
        }
        if pm.get_session(session_id).is_none() {
            return Err(Skip::Released);
        }
        let t = track.take().expect("applied once");
        let shared = spatial || sess.codec == "aac";
        if let Some(xfade) = queue {
            // Behind the track playing: no device call.
            return e
                .direct
                .queue_next(session_id, t, sess.duration_ms, shared, xfade)
                .map_err(Skip::Failed);
        }
        let r = if shared {
            e.direct.begin_shared(session_id, t, start_ms, sess.duration_ms)
        } else {
            e.direct.begin(session_id, t, start_ms, sess.duration_ms)
        };
        r.map_err(Skip::Failed)?;
        if e.direct.held.load(Ordering::SeqCst) {
            e.direct.pause();
        }
        Ok(())
    });
    match applied {
        None => {
            release();
            Some(Response::error(409, "superseded by a newer load"))
        }
        Some(Err(Skip::Abandoned)) => {
            release();
            Some(Response::new(200))
        }
        Some(Err(Skip::Released)) => {
            release();
            Some(Response::error(404, "playback session released during load"))
        }
        // The player could not take it.
        Some(Err(Skip::Failed(reason))) => {
            release();
            if queue.is_some() {
                eprintln!("[direct] could not queue session={session_id}: {reason}");
                return Some(Response::error(409, &format!("cannot queue: {reason}")));
            }
            eprintln!("[direct] could not play session={session_id}: {reason}");
            Some(Response::error(500, &reason))
        }
        Some(Ok(())) => Some(Response::new(200)),
    }
}

/// A `vlc/load` for an Atmos render: the render runs on a thread of its own into a growing buffer, which the direct player
/// reads on the shared output (AAC fMP4 for `binaural`, a streaming WAV for the rest). A render cannot be seeked from the
/// source's side, but the buffer keeps what was made, so a seek back works and a seek ahead waits for the render.
fn try_load_spatial(
    e: &Arc<Engine>,
    r: &Request,
    pm: &Arc<bad_apple_playback::Manager>,
    session_id: &str,
    sess: &Session,
    start_ms: i64,
) -> Option<Response> {
    e.direct.hold(false);
    let load_seq = e.vlc_loads.begin();
    let (mut writer, reader, handle) = match crate::livebuf::live() {
        Ok(t) => t,
        Err(err) => {
            e.direct.note_fallback(&format!("buffer for the render: {err}"));
            return None;
        }
    };
    let (ctx, cancel) = bad_apple_core::context::Context::background().with_cancel();
    {
        let (pm, id, ctx) = (pm.clone(), session_id.to_owned(), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name("adam-atmos-render".into())
            .spawn(move || {
                let res = pm
                    .stream(&ctx, &id, bad_apple_core::pipeline::StreamKind::Audio, &mut writer)
                    .map_err(|e| e.to_string());
                writer.finish(res);
            });
        if let Err(err) = spawned {
            e.direct.note_fallback(&format!("starting the render: {err}"));
            return None;
        }
    }
    let stop: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        handle.abort();
        cancel.cancel();
    });
    let release = {
        let stop = stop.clone();
        move || stop()
    };
    let abort: AbortFn = stop;
    let track = match e.direct.prepare_spatial(&sess.spatial_audio, Box::new(reader), abort) {
        Ok(t) => t,
        Err(reason) => {
            release();
            e.direct.note_fallback(&reason);
            return Some(Response::error(502, &format!("the Atmos render failed: {reason}")));
        }
    };
    apply_track(
        e, r, pm, session_id, sess, start_ms, load_seq, track, true, &release, None,
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_huge_position_saturates_instead_of_overflowing() {
        assert_eq!(super::frames_at(-5, 48_000), 0);
        assert_eq!(super::frames_at(1000, 44_100), 44_100);
        assert_eq!(super::frames_at(i64::MAX, 192_000), u64::MAX / 1000);
    }

    #[test]
    fn no_track_starts_after_shutdown() {
        let sink = FakeSink::new();
        let d = direct_with(&sink);
        d.shutdown();
        let t = track(&d, stream(48_000, 8192));
        assert!(d.begin("late", t, 0, 0).is_err());
        assert!(sink.opens().is_empty(), "the device was opened after shutdown");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_mixers_outputs_are_listed_with_their_names() {
        let json = br#"[{"name":"bluez_output.AA_BB.1","description":"Buds"},{"name":"a\"b"}]"#;
        let want = ("pipewire:NODE=\"bluez_output.AA_BB.1\"".to_owned(), "Buds".to_owned());
        assert_eq!(super::mixer_outputs(json), [want]);
    }

    use super::*;
    use bad_apple_alac::fixture::{BuildOpts, PacketSet, build_fmp4};
    use bad_apple_sink::{FakeSink, SinkError};
    use std::io::{Cursor, Write};
    use std::time::{Duration, Instant};

    struct FakeFactory(FakeSink);

    impl SinkFactory for FakeFactory {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn make(&self, _pipewire: bool) -> Result<Box<dyn AudioOutputSink>, String> {
            Ok(Box::new(self.0.clone()))
        }
    }

    fn direct_with(sink: &FakeSink) -> Direct {
        let d = Direct::new(Some(Arc::new(FakeFactory(sink.clone()))));
        d.set_enabled(true);
        d
    }

    /// A 24-bit stereo ALAC stream of `frames` frames in the measured fragment shape.
    fn stream(rate: u32, frames: u64) -> Vec<u8> {
        let set = PacketSet::escape(rate, 2, 24, 4096, frames, |f, c| {
            ((f as i32 % 2000) - 1000) * 1000 + i32::from(c)
        });
        build_fmp4(&set, &BuildOpts::real(set.packets.len(), 16))
    }

    fn track(d: &Direct, bytes: Vec<u8>) -> Track {
        d.prepare("alac", Box::new(Cursor::new(bytes)), Arc::new(|| {}))
            .expect("the stream opens")
    }

    fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !ok() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn eq_settings_become_the_players_equalizer_with_the_same_response() {
        use bad_apple_dsp::autoeq::{Band, Settings, band_response_db};
        let band = |kind: &str, freq, gain, enabled| Band {
            kind: kind.into(),
            freq,
            gain,
            q: 1.0,
            enabled,
        };
        let peak = band("PK", 1000.0, 6.0, true);
        let s = Settings {
            preamp: -3.0,
            bands: vec![peak.clone(), band("PK", 100.0, 9.0, false), band("??", 50.0, 3.0, true)],
        };
        let cfg = dsp_from_settings(&s);
        assert_eq!(
            cfg.eq.bands.len(),
            1,
            "a disabled band and an unknown kind are left out"
        );
        assert_eq!(cfg.eq.preamp_db, -3.0);
        // A 1 kHz tone comes out at the level the AutoEQ response says (plus the preamp).
        let rate = 48_000u32;
        let mut p = bad_apple_player::Processor::new(&cfg, rate, 1);
        let amp = 0.25 * f64::from(i32::MAX);
        let mut x: Vec<i32> = (0..rate)
            .map(|n| (amp * (2.0 * std::f64::consts::PI * 1000.0 * f64::from(n) / f64::from(rate)).sin()) as i32)
            .collect();
        p.process(&mut x, 1.0);
        let rms = |v: &[i32]| (v.iter().map(|s| (f64::from(*s)).powi(2)).sum::<f64>() / v.len() as f64).sqrt();
        let got_db = 20.0 * (rms(&x[24_000..]) / (amp / 2f64.sqrt())).log10();
        let want_db = band_response_db(&peak, 1000.0) - 3.0;
        assert!((got_db - want_db).abs() < 0.15, "{got_db} dB, expected {want_db} dB");
        // Without an enabled band the equalizer is off, whatever the preamp says.
        let off = Settings {
            preamp: -3.0,
            bands: vec![band("PK", 1000.0, 6.0, false)],
        };
        assert!(dsp_from_settings(&off).eq.is_flat());
    }

    #[test]
    fn a_track_queued_behind_the_playing_one_takes_over_without_a_gap() {
        // The device only plays when told to, so the first track cannot end before the second is queued.
        let sink = FakeSink::new().manual_clock(4_800);
        let d = direct_with(&sink);
        d.begin("s1", track(&d, stream(48_000, 30_000)), 0, 625).expect("plays");
        wait_until("playing", || d.time().is_some_and(|t| t["state"] == json!("playing")));
        d.queue_next("s2", track(&d, stream(48_000, 20_000)), 417, false, 0)
            .expect("queued behind the first");
        wait_until("the second track to take over", || {
            sink.advance(2_400);
            d.owns("s2")
        });
        wait_until("the end", || {
            sink.advance(2_400);
            d.time().is_some_and(|t| t["eof"] == json!(true))
        });
        let t = d.time().unwrap();
        assert_eq!(t["lengthMs"].as_i64(), Some(417));
        assert_eq!(t["sessionId"].as_str(), Some("s2"));
        // Both tracks reached the device whole, one after the other.
        sink.advance_all();
        assert_eq!(sink.heard_frames(), 50_000);
    }

    #[test]
    fn queueing_needs_a_track_playing_on_the_same_output() {
        let sink = FakeSink::new();
        let d = direct_with(&sink);
        let t = track(&d, stream(48_000, 1000));
        assert!(d.queue_next("s2", t, 21, false, 0).is_err(), "nothing plays yet");
        d.begin("s1", track(&d, stream(48_000, 480_000)), 0, 10_000)
            .expect("plays");
        let t = track(&d, stream(48_000, 1000));
        assert!(
            d.queue_next("s2", t, 21, true, 0).is_err(),
            "the playing track is on the other output"
        );
        assert!(d.owns("s1"));
        d.stop();
    }

    /// A device that takes its time to open (and counts the openings).
    struct SlowFactory {
        sink: FakeSink,
        held: Arc<(Mutex<bool>, std::sync::Condvar)>,
        made: Arc<AtomicU64>,
    }

    impl SinkFactory for SlowFactory {
        fn name(&self) -> &'static str {
            "slow"
        }

        fn make(&self, _: bool) -> Result<Box<dyn AudioOutputSink>, String> {
            self.made.fetch_add(1, Ordering::SeqCst);
            let mut held = self.held.0.lock().unwrap();
            while *held {
                held = self.held.1.wait(held).unwrap();
            }
            Ok(Box::new(self.sink.clone()))
        }
    }

    #[test]
    fn the_routes_answer_while_a_device_is_opening() {
        let held = Arc::new((Mutex::new(true), std::sync::Condvar::new()));
        let made = Arc::new(AtomicU64::new(0));
        let d = Direct::new(Some(Arc::new(SlowFactory {
            sink: FakeSink::new(),
            held: held.clone(),
            made: made.clone(),
        })));
        d.set_enabled(true);
        std::thread::scope(|scope| {
            let t = track(&d, stream(48_000, 480_000));
            let load = scope.spawn(|| d.begin("s1", t, 0, 10_000));
            wait_until("the device to be opening", || made.load(Ordering::SeqCst) == 1);
            let (tx, rx) = std::sync::mpsc::channel();
            let d = &d;
            scope.spawn(move || {
                let _ = tx.send((d.time(), d.status()["active"].clone()));
            });
            let answered = rx.recv_timeout(Duration::from_secs(5));
            *held.0.lock().unwrap() = false;
            held.1.notify_all();
            assert_eq!(answered.expect("answered during the open"), (None, json!(false)));
            load.join().unwrap().expect("plays");
        });
        d.stop();
    }

    #[test]
    fn a_change_of_the_pipewire_setting_makes_a_new_player() {
        let made = Arc::new(AtomicU64::new(0));
        let d = Direct::new(Some(Arc::new(SlowFactory {
            sink: FakeSink::new(),
            held: Arc::default(),
            made: made.clone(),
        })));
        d.set_enabled(true);
        let load = |session: &str| {
            d.begin(session, track(&d, stream(48_000, 1000)), 0, 21).expect("plays");
            made.load(Ordering::SeqCst)
        };
        assert_eq!(load("s1"), 1);
        d.set_pipewire(false);
        assert_eq!(load("s2"), 1, "nothing changed");
        d.set_pipewire(true);
        assert_eq!(load("s3"), 2);
        d.set_device(None);
        assert_eq!(load("s4"), 2, "the same device again");
        d.set_device(Some("dac".into()));
        assert_eq!(load("s5"), 3);
    }

    /// Hands out one fake sink per device chosen: what is heard where.
    struct PickedFactory {
        first: FakeSink,
        dac: FakeSink,
        picked: Mutex<Option<String>>,
    }

    impl SinkFactory for PickedFactory {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn make(&self, _: bool) -> Result<Box<dyn AudioOutputSink>, String> {
            let dac = self.picked.lock().unwrap().is_some();
            Ok(Box::new(if dac { self.dac.clone() } else { self.first.clone() }))
        }

        fn configure(&self, device: Option<String>, _: bool) {
            *self.picked.lock().unwrap() = device;
        }
    }

    #[test]
    fn choosing_another_output_moves_the_track_playing() {
        // A device that takes a little and plays nothing by itself, so the track is still going when the choice changes.
        let (first, dac) = (FakeSink::new().manual_clock(4_800), FakeSink::new().manual_clock(4_800));
        let d = Direct::new(Some(Arc::new(PickedFactory {
            first: first.clone(),
            dac: dac.clone(),
            picked: Mutex::default(),
        })));
        d.set_enabled(true);
        d.begin("s1", track(&d, stream(48_000, 480_000)), 2_000, 10_000)
            .expect("plays");
        wait_until("sound on the first output", || first.frames_accepted() > 0);
        d.set_device(Some("dac".into()));
        wait_until("sound on the chosen output", || dac.frames_accepted() > 0);
        let heard = first.frames_accepted();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(first.frames_accepted(), heard, "the old output is let go");
        assert_eq!(d.owner().as_deref(), Some("s1"), "the same track");
        assert!(
            d.active_player()
                .and_then(|p| p.position())
                .is_some_and(|p| p.millis() >= 2_000),
            "from where it was"
        );
    }

    #[test]
    fn a_player_whose_device_hung_is_replaced_not_reused() {
        let made = Arc::new(AtomicU64::new(0));
        let sink = FakeSink::new();
        let d = Direct::new(Some(Arc::new(SlowFactory {
            sink: sink.clone(),
            held: Arc::default(),
            made: made.clone(),
        })));
        d.set_enabled(true);
        sink.hold_drain();
        d.begin("s1", track(&d, stream(48_000, 1000)), 0, 21).expect("plays");
        wait_until("the device to be draining", || sink.is_draining());
        // The shared player is asked for, so the hung exclusive one is stopped and gives up.
        let shared = d.player(true).expect("another player");
        sink.release_drain();
        assert_eq!(made.load(Ordering::SeqCst), 2);
        let again = d.player(false).expect("a new exclusive player");
        assert_eq!(made.load(Ordering::SeqCst), 3, "not the hung one");
        assert!(!again.is_stuck() && !Arc::ptr_eq(&shared, &again));
    }

    #[test]
    fn replacing_a_hung_current_player_does_not_hold_up_the_routes() {
        let sink = FakeSink::new();
        let d = Arc::new(Direct::new(Some(Arc::new(SlowFactory {
            sink: sink.clone(),
            held: Arc::default(),
            made: Arc::default(),
        }))));
        d.set_enabled(true);
        sink.hold_drain();
        d.begin("s1", track(&d, stream(48_000, 1000)), 0, 21).expect("plays");
        wait_until("the device to be draining", || sink.is_draining());
        d.stop(); // gives up: the player is stuck and still the current one
        let other = d.clone();
        let next = std::thread::spawn(move || other.player(false).map(drop));
        let mut worst = Duration::ZERO;
        while !next.is_finished() {
            let asked = std::time::Instant::now();
            let _ = d.owns("s1");
            worst = worst.max(asked.elapsed());
            std::thread::sleep(Duration::from_millis(1));
        }
        next.join().unwrap().expect("a new player");
        sink.release_drain();
        assert!(worst < Duration::from_secs(2), "the lock was held for {worst:?}");
    }

    /// Turning the switch off while a track plays leaves that track to the direct player (time, pause and seek keep working);
    /// the next load lets it go and is refused, as any load is with the switch off.
    #[test]
    fn switching_off_mid_track_keeps_the_track_until_the_next_load() {
        let sink = FakeSink::new().manual_clock(4_800);
        let mut e = crate::engine::Engine::bare(20025);
        e.direct = Arc::new(direct_with(&sink));
        let e = Arc::new(e);
        let d = &e.direct;
        d.begin("s1", track(d, stream(48_000, 480_000)), 0, 10_000)
            .expect("plays");
        wait_until("playing", || d.time().is_some_and(|t| t["state"] == json!("playing")));
        let mut app = crate::app::App::new(e.port);
        crate::handlers::audio_output::register(&e, &mut app.mux);
        crate::handlers::vlc::register(&e, &mut app.mux);
        let call = |method: &str, path: &str, body: &str| {
            let mut r = crate::app::test_request(method, path, "127.0.0.1:20025");
            r.body = body.as_bytes().to_vec();
            app.handle(r).status
        };
        assert_eq!(call("PUT", "/api/v1/audio/output", r#"{"enabled":false}"#), 200);
        assert!(d.is_active(), "the held track stays");
        assert!(d.time().is_some());
        assert!(d.pause());
        d.seek(2_000).expect("seek still works");
        assert_eq!(d.wants("alac", "song", ""), Wants::No);
        // The page reloading the held track (recovery from a stall) moves it instead of stopping it.
        assert_eq!(
            call("POST", "/api/v1/vlc/load", r#"{"sessionId":"s1","startMs":3000}"#),
            200
        );
        assert!(d.owns("s1"));
        wait_until("the reload position", || {
            d.time()
                .is_some_and(|t| (t["posMs"].as_i64().unwrap() - 3_000).abs() < 400)
        });
        assert_eq!(call("POST", "/api/v1/vlc/load", r#"{"sessionId":"s2"}"#), 503);
        assert!(!d.is_active(), "the held track does not play on under the next one");
    }

    #[test]
    fn a_track_plays_to_its_end_and_time_says_so() {
        let sink = FakeSink::new();
        let d = direct_with(&sink);
        let t = track(&d, stream(48_000, 20_000));
        d.begin("s1", t, 0, 417).expect("plays");
        assert!(d.is_active() && d.owns("s1"));
        wait_until("the end of the track", || {
            d.time().is_some_and(|t| t["eof"] == json!(true))
        });
        let time = d.time().unwrap();
        assert_eq!(
            (time["state"].as_str(), time["lengthMs"].as_i64()),
            (Some("ended"), Some(417))
        );
        assert_eq!(sink.heard_frames(), 20_000, "every frame reached the device");
        let status = d.status();
        assert_eq!(status["supported"], json!(true));
        assert_eq!(status["backend"], json!("fake"));
        assert_eq!(
            status["negotiated"],
            Value::Null,
            "the device is released at the end of the queue"
        );
        assert_eq!(status["fallback_reason"], Value::Null);
    }

    /// A seek asked for through the route lands at that position, not at the start: before and after a pause, backwards
    /// and forwards, and a start position given at load.
    #[test]
    fn seek_lands_where_it_is_asked() {
        let sink = FakeSink::new().manual_clock(4_800);
        let d = direct_with(&sink);
        let t = track(&d, stream(48_000, 480_000)); // ten seconds
        d.begin("s1", t, 0, 10_000).expect("plays");
        wait_until("playing", || d.time().is_some_and(|t| t["state"] == json!("playing")));
        let pos = |d: &Direct| d.time().unwrap()["posMs"].as_i64().unwrap();
        d.seek(6_000).expect("seek forward");
        wait_until("the position near 6 s", || (pos(&d) - 6_000).abs() < 400);
        d.seek(1_000).expect("seek back");
        wait_until("the position near 1 s", || (pos(&d) - 1_000).abs() < 400);
        assert!(d.pause());
        d.seek(8_000).expect("seek while paused");
        wait_until("the position near 8 s while paused", || (pos(&d) - 8_000).abs() < 400);
        assert_eq!(d.time().unwrap()["state"], json!("paused"));
        assert!(d.resume());
        wait_until("playing again", || {
            d.time().is_some_and(|t| t["state"] == json!("playing"))
        });
        assert!(pos(&d) >= 7_600, "resuming after a seek continues from it: {}", pos(&d));
    }

    #[test]
    fn a_start_position_given_at_load_is_honoured() {
        let sink = FakeSink::new().manual_clock(4_800);
        let d = direct_with(&sink);
        let t = track(&d, stream(48_000, 480_000));
        d.begin("s1", t, 4_000, 10_000).expect("plays");
        wait_until("playing", || d.time().is_some_and(|t| t["state"] == json!("playing")));
        let p = d.time().unwrap()["posMs"].as_i64().unwrap();
        assert!((p - 4_000).abs() < 600, "started at {p} ms, wanted about 4000");
    }

    #[test]
    fn the_last_position_heard_stays_after_the_track_ends_and_a_new_track_starts_over() {
        let sink = FakeSink::new();
        let d = direct_with(&sink);
        d.begin("s1", track(&d, stream(48_000, 24_000)), 0, 500).expect("plays");
        wait_until("the end", || d.time().is_some_and(|t| t["eof"] == json!(true)));
        let t = d.time().unwrap();
        assert_eq!((t["state"].as_str(), t["posMs"].as_i64()), (Some("ended"), Some(500)));
        // The next track does not inherit it.
        let sink = FakeSink::new().manual_clock(4_800);
        let d = direct_with(&sink);
        d.begin("s1", track(&d, stream(48_000, 2_400)), 0, 50).expect("plays");
        wait_until("the end", || {
            sink.advance(480);
            d.time().is_some_and(|t| t["eof"] == json!(true))
        });
        assert_eq!(d.time().unwrap()["posMs"].as_i64(), Some(50));
        d.begin("s2", track(&d, stream(48_000, 480_000)), 0, 10_000)
            .expect("plays");
        assert_eq!(d.time().unwrap()["posMs"].as_i64(), Some(0));
        d.stop();
    }

    #[test]
    fn a_start_position_the_player_cannot_take_is_an_error() {
        let sink = FakeSink::new().manual_clock(4_800);
        let player = Player::new(sink.clone(), PlayerConfig::default());
        let d = direct_with(&sink);
        player.play(track(&d, stream(48_000, 480_000))).expect("plays");
        start_at(&player, 1_000).expect("a playing track moves");
        player.stop();
        let e = start_at(&player, 4_000).expect_err("nothing to move");
        assert!(e.starts_with("could not start at 4000 ms: "), "{e}");
    }

    #[test]
    fn pause_resume_stop_and_volume_reach_the_player() {
        let sink = FakeSink::new().manual_clock(4_800);
        std::thread::scope(|scope| {
            let (_clock, rx) = std::sync::mpsc::channel::<()>();
            // A full fake device needs clock ticks before its pending write can return.
            let clock_sink = &sink;
            scope.spawn(move || {
                while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_millis(2)) {
                    clock_sink.advance(32);
                }
            });
            let d = direct_with(&sink);
            let t = track(&d, stream(48_000, 96_000));
            d.begin("s1", t, 0, 2000).expect("plays");
            wait_until("playing", || d.time().is_some_and(|t| t["state"] == json!("playing")));
            let status = d.status();
            assert_eq!(status["active"], json!(true));
            assert_eq!(
                status["lossless"],
                json!(true),
                "the exclusive path is the lossless one"
            );
            assert_eq!(
                (
                    status["negotiated"]["rate"].as_u64(),
                    status["negotiated"]["bits"].as_u64()
                ),
                (Some(48_000), Some(24))
            );
            assert_eq!(status["negotiated"]["exclusive"], json!(true));
            assert!(
                status["label"].as_str().is_some_and(|l| l.contains("native rate")),
                "{status}"
            );
            assert!(d.pause());
            wait_until("paused", || d.time().is_some_and(|t| t["state"] == json!("paused")));
            assert!(d.resume());
            wait_until("playing again", || {
                d.time().is_some_and(|t| t["state"] == json!("playing"))
            });
            d.set_volume(40);
            assert_eq!(d.time().unwrap()["volume"], json!(40));
            d.set_volume(250);
            assert_eq!(d.time().unwrap()["volume"], json!(100), "clamped");
            assert!(d.stop());
            assert!(!d.is_active() && d.time().is_none());
            assert!(!d.stop(), "nothing left to stop");
        });
    }

    /// An AAC track plays to its end through the same player and sink as a lossless one (skipped without FFmpeg).
    #[test]
    fn an_aac_track_plays_to_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.m4a");
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=44100:duration=3",
            ])
            .args([
                "-ac",
                "2",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-movflags",
                "frag_keyframe+empty_moov+default_base_moof",
                "-y",
            ])
            .arg(&path)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            eprintln!("skipped: no ffmpeg");
            return;
        }
        let sink = FakeSink::new();
        let d = direct_with(&sink);
        let t = d
            .prepare(
                "aac",
                Box::new(Cursor::new(std::fs::read(&path).unwrap())),
                Arc::new(|| {}),
            )
            .expect("the stream opens");
        d.begin("a1", t, 0, 3_000).expect("plays");
        wait_until("playing", || d.time().is_some_and(|t| t["state"] == json!("playing")));
        wait_until("the end of the track", || {
            d.time().is_some_and(|t| t["eof"] == json!(true))
        });
        assert_eq!(d.status()["negotiated"]["bits"], Value::Null, "released at the end");
        assert!(
            (125_000..=135_500).contains(&sink.heard_frames()),
            "the whole track reached the device: {}",
            sink.heard_frames()
        );
    }

    #[test]
    fn a_device_that_refuses_the_format_is_a_fallback_with_a_reason() {
        let sink = FakeSink::new();
        sink.fail_next_open(SinkError::Unsupported);
        let d = direct_with(&sink);
        let t = track(&d, stream(48_000, 8_000));
        let reason = d.begin("s9", t, 0, 100).expect_err("the device refuses");
        assert!(!reason.is_empty());
        assert!(!d.is_active());
        assert_eq!(d.status()["fallback_reason"], json!(reason));
        // It may be asked for again (the device may be back), as may another.
        assert_eq!(d.wants("alac", "song", ""), Wants::Yes);
        assert_eq!(d.wants("alac", "song", ""), Wants::Yes);
    }

    #[test]
    fn only_lossless_songs_with_the_switch_on_and_no_dsp_go_to_the_direct_player() {
        let sink = FakeSink::new();
        let d = Direct::new(Some(Arc::new(FakeFactory(sink.clone()))));
        assert_eq!(d.wants("alac", "song", ""), Wants::No, "off by default");
        d.set_enabled(true);
        assert_eq!(d.wants("alac", "song", ""), Wants::Yes);
        assert_eq!(
            d.wants("aac", "song", ""),
            Wants::Yes,
            "AAC is decoded by the player too"
        );
        assert_eq!(d.wants("ec3", "song", ""), Wants::No, "Atmos is not decoded here");
        assert_eq!(d.wants("alac", "mv", ""), Wants::No);
        for mode in [
            "binaural",
            "binaural-lossless",
            "binaural-player",
            "speakers-51",
            "speakers-71",
        ] {
            assert_eq!(d.wants("aac", "song", mode), Wants::Yes, "{mode} renders play natively");
            assert_eq!(
                d.wants("atmos", "song", mode),
                Wants::Yes,
                "{mode} renders play natively"
            );
        }
        assert!(
            matches!(d.wants("alac", "song", "hologram"), Wants::Bypass(_)),
            "a render this player does not know cannot be played"
        );
        assert_eq!(d.wants("atmos", "mv", "binaural"), Wants::No);
        assert_eq!(Direct::unsupported().wants("alac", "song", ""), Wants::No);
        assert_eq!(Direct::unsupported().status()["supported"], json!(false));
    }

    /// An in-memory source with the libvlc callback source's shape.
    struct MemSource {
        data: Vec<u8>,
        at: Mutex<usize>,
        known: bool,
    }

    impl Source for MemSource {
        fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
            let mut at = self.at.lock().unwrap();
            let n = buf.len().min(self.data.len() - *at);
            buf[..n].copy_from_slice(&self.data[*at..*at + n]);
            *at += n;
            Ok(n)
        }
        fn seek(&self, offset: u64) -> io::Result<()> {
            *self.at.lock().unwrap() = offset as usize;
            Ok(())
        }
        fn size(&self) -> i64 {
            if self.known { self.data.len() as i64 } else { -1 }
        }
        fn abort(&self) {}
        fn close(&self) {}
    }

    #[test]
    fn the_source_reader_reads_and_seeks_like_a_file_and_refuses_from_the_end_of_an_unfinished_download() {
        let mk = |known| {
            SourceReader::new(Arc::new(MemSource {
                data: (0..100u8).collect(),
                at: Mutex::new(0),
                known,
            }))
        };
        let mut r = mk(true);
        let mut b = [0u8; 4];
        r.read_exact(&mut b).unwrap();
        assert_eq!(b, [0, 1, 2, 3]);
        assert_eq!(r.seek(SeekFrom::Start(50)).unwrap(), 50);
        r.read_exact(&mut b).unwrap();
        assert_eq!(b, [50, 51, 52, 53]);
        assert_eq!(r.seek(SeekFrom::Current(-4)).unwrap(), 50);
        assert_eq!(r.seek(SeekFrom::End(-10)).unwrap(), 90);
        r.read_exact(&mut b).unwrap();
        assert_eq!(b, [90, 91, 92, 93]);
        assert!(r.seek(SeekFrom::Current(-1000)).is_err());
        assert!(
            mk(false).seek(SeekFrom::End(0)).is_err(),
            "the length of an unfinished download is not known"
        );
    }

    /// Runs ffmpeg with `args`, returns its stdout (None without ffmpeg or on failure).
    fn ffmpeg_out(args: &[&str]) -> Option<Vec<u8>> {
        let o = std::process::Command::new("ffmpeg")
            .args(["-v", "error"])
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        o.status.success().then_some(o.stdout)
    }

    /// Feeds `bytes` to a live buffer in chunks from a thread, like a render, and returns the reader and handle.
    fn rendered(bytes: Vec<u8>) -> (crate::livebuf::LiveReader, crate::livebuf::LiveHandle) {
        let (mut w, r, h) = crate::livebuf::live().unwrap();
        std::thread::spawn(move || {
            for c in bytes.chunks(4096) {
                if w.write_all(c).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            w.finish(Ok(()));
        });
        (r, h)
    }

    fn spatial_direct(sink: &FakeSink) -> Direct {
        direct_with(sink)
    }

    /// The bed as FFmpeg decodes it (a float WAV of six channels) comes out of the player's renderer as stereo.
    #[test]
    fn a_decoded_bed_is_rendered_to_stereo_by_the_player() {
        let Some(wav) = ffmpeg_out(&[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=330:sample_rate=48000:duration=1",
            "-ac",
            "6",
            "-c:a",
            "pcm_f32le",
            "-f",
            "wav",
            "-",
        ]) else {
            eprintln!("skipped: no ffmpeg");
            return;
        };
        let d = spatial_direct(&FakeSink::new());
        let abort: AbortFn = Arc::new(|| {});
        let mut track = d
            .prepare_spatial("binaural-player", Box::new(Cursor::new(wav)), abort)
            .unwrap();
        assert_eq!(track.source.format().channels, 2);
        let mut out = Vec::new();
        while track.source.read_block(&mut out).unwrap().is_some() {}
        assert_eq!(out.len(), 48_000 * 2);
        assert!(out.iter().any(|s| s.unsigned_abs() > 1 << 24), "it is heard");
    }

    /// The FFmpeg binaural render is AAC fMP4: a 5.1 E-AC-3 bed folded to stereo here the way the stage does (skipped without
    /// ffmpeg), played through the live buffer to its end on the shared path.
    #[test]
    fn a_binaural_render_plays_through_the_live_buffer_on_the_shared_path() {
        let Some(ec3) = ffmpeg_out(&[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=330:sample_rate=48000:duration=3",
            "-ac",
            "6",
            "-c:a",
            "eac3",
            "-f",
            "eac3",
            "-",
        ]) else {
            eprintln!("skipped: no ffmpeg or no eac3 encoder");
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("in.ec3");
        std::fs::write(&src, &ec3).unwrap();
        let Some(mp4) = ffmpeg_out(&[
            "-i",
            src.to_str().unwrap(),
            "-ac",
            "2",
            "-c:a",
            "aac",
            "-b:a",
            "256k",
            "-movflags",
            "frag_keyframe+empty_moov+default_base_moof",
            "-f",
            "mp4",
            "-",
        ]) else {
            eprintln!("skipped: ffmpeg could not make the render");
            return;
        };
        let sink = FakeSink::new();
        let d = spatial_direct(&sink);
        let (reader, handle) = rendered(mp4);
        let abort: AbortFn = Arc::new(move || handle.abort());
        let t = d
            .prepare_spatial("binaural", Box::new(reader), abort)
            .expect("the render opens");
        d.begin_shared("sp1", t, 0, 3_000).expect("plays");
        wait_until("playing", || d.time().is_some_and(|t| t["state"] == json!("playing")));
        assert_eq!(d.status()["lossless"], json!(false), "a render is not lossless");
        wait_until("the end", || d.time().is_some_and(|t| t["eof"] == json!(true)));
    }

    /// The Cavern render is a streaming WAV of float32 (a fake of its output here): it plays to the end, on the shared path.
    #[test]
    fn a_lossless_render_plays_as_a_streaming_wav_and_is_not_labelled_lossless() {
        let frames = 48_000usize * 2;
        let mut wav = b"RIFF".to_vec();
        wav.extend(0xFFFF_FFFFu32.to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(3u16.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(48_000u32.to_le_bytes());
        wav.extend((48_000u32 * 8).to_le_bytes());
        wav.extend(8u16.to_le_bytes());
        wav.extend(32u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(0xFFFF_FFFFu32.to_le_bytes());
        for i in 0..frames {
            let v = ((i as f32) * 0.05).sin() * 0.5;
            wav.extend(v.to_le_bytes());
            wav.extend(v.to_le_bytes());
        }
        let sink = FakeSink::new();
        let d = spatial_direct(&sink);
        let (reader, handle) = rendered(wav);
        let abort: AbortFn = Arc::new(move || handle.abort());
        let t = d
            .prepare_spatial("binaural-lossless", Box::new(reader), abort)
            .expect("the render opens");
        d.begin_shared("sp2", t, 0, 2_000).expect("plays");
        wait_until("playing", || d.time().is_some_and(|t| t["state"] == json!("playing")));
        assert_eq!(d.status()["lossless"], json!(false));
        wait_until("the end", || d.time().is_some_and(|t| t["eof"] == json!(true)));
    }

    #[test]
    fn a_render_that_fails_before_its_first_byte_reports_why() {
        let (w, r, h) = crate::livebuf::live().unwrap();
        w.finish(Err("ffmpeg exited with status 1".into()));
        let d = spatial_direct(&FakeSink::new());
        let abort: AbortFn = Arc::new(move || h.abort());
        let e = d.prepare_spatial("binaural", Box::new(r), abort).err().expect("fails");
        assert!(e.contains("ffmpeg exited"), "{e}");
        let (w, r, h) = crate::livebuf::live().unwrap();
        w.finish(Err("cavern pipe closed".into()));
        let abort: AbortFn = Arc::new(move || h.abort());
        let e = d
            .prepare_spatial("binaural-lossless", Box::new(r), abort)
            .err()
            .expect("fails");
        assert!(e.contains("cavern pipe closed"), "{e}");
    }

    #[test]
    fn the_known_renders_are_named() {
        for m in ["binaural", "binaural-lossless", "speakers-51"] {
            assert!(is_spatial_render(m), "{m}");
        }
        assert!(!is_spatial_render(""));
        assert!(!is_spatial_render("binaural2"));
    }

    /// A fixed byte string as a pipeline source.
    struct Fixed(Vec<u8>);

    impl bad_apple_core::pipeline::Source for Fixed {
        fn stream(&self, _: &bad_apple_core::context::Context, w: &mut dyn Write) -> anyhow::Result<()> {
            w.write_all(&self.0)?;
            Ok(())
        }
    }

    /// The real Cavern render, end to end: a synthetic 5.1 E-AC-3 goes through `CavernSource` (the real CavernPipeServer, found
    /// through `ADAM_CAVERN`, which needs .NET), and the streaming WAV it makes plays through the wav source and the direct
    /// player to the end. Run with the binary and a throwaway profile:
    /// `HOME=$(mktemp -d) XDG_CONFIG_HOME=$HOME/.config ADAM_CAVERN=/path/CavernPipeServer cargo test -p bad-apple-server
    /// a_real_cavern_render -- --ignored`.
    #[test]
    #[ignore = "needs CavernPipeServer (ADAM_CAVERN) and .NET"]
    fn a_real_cavern_render_plays_to_the_end() {
        let Some(ec3) = ffmpeg_out(&[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=3",
            "-ac",
            "6",
            "-c:a",
            "eac3",
            "-f",
            "eac3",
            "-",
        ]) else {
            panic!("ffmpeg cannot make a 5.1 E-AC-3 here");
        };
        let src: Arc<dyn bad_apple_core::pipeline::Source> = Arc::new(Fixed(ec3));
        let cavern = bad_apple_dsp::cavern::CavernSource::new(src);
        let mut wav = Vec::new();
        bad_apple_core::pipeline::Source::stream(&cavern, &bad_apple_core::context::Context::background(), &mut wav)
            .unwrap_or_else(|e| panic!("the Cavern render failed: {e}"));
        // What it made: stereo float at 48 kHz, about three seconds, not silence.
        let mut s = crate::wavstream::WavStream::open(Cursor::new(wav.clone())).expect("a WAV");
        let f = bad_apple_player::PcmSource::format(&s);
        assert_eq!((f.rate, f.channels), (48_000, 2));
        let (mut frames, mut peak) = (0u64, 0i64);
        let mut v = Vec::new();
        while let Some((_, n)) = bad_apple_player::PcmSource::read_block(&mut s, &mut v).unwrap() {
            frames += n as u64;
        }
        for x in &v {
            peak = peak.max(i64::from(*x >> 8).abs());
        }
        eprintln!("[cavern] {frames} frames, peak {peak} of {}", 1 << 23);
        assert!(
            (frames as i64 - 144_000).abs() < 48_000,
            "about 3 s of audio, got {frames} frames"
        );
        assert!(peak > 1000, "the render is not silent (peak {peak})");
        // And it plays to its end through the direct player on the shared path.
        let sink = FakeSink::new();
        let d = spatial_direct(&sink);
        let (reader, handle) = rendered(wav);
        let abort: AbortFn = Arc::new(move || handle.abort());
        let t = d
            .prepare_spatial("binaural-lossless", Box::new(reader), abort)
            .expect("the render opens");
        d.begin_shared("cav", t, 0, 3_000).expect("plays");
        wait_until("playing", || d.time().is_some_and(|t| t["state"] == json!("playing")));
        wait_until("the end", || d.time().is_some_and(|t| t["eof"] == json!(true)));
    }

    /// A 48 kHz stereo float streaming WAV (data size unknown) header.
    fn float_wav_header() -> Vec<u8> {
        let mut wav = b"RIFF".to_vec();
        wav.extend(0xFFFF_FFFFu32.to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(3u16.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(48_000u32.to_le_bytes());
        wav.extend((48_000u32 * 8).to_le_bytes());
        wav.extend(8u16.to_le_bytes());
        wav.extend(32u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(0xFFFF_FFFFu32.to_le_bytes());
        wav
    }

    fn float_frames(n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for i in 0..n {
            let v = ((i as f32) * 0.05).sin() * 0.5;
            out.extend(v.to_le_bytes());
            out.extend(v.to_le_bytes());
        }
        out
    }

    /// An Atmos-rendering provider: one "song" track labelled `mode`, whose render `produce`s the bytes.
    struct AtmosProvider {
        mode: &'static str,
        produce: crate::testutil::Producer,
    }

    impl bad_apple_core::media::Provider for AtmosProvider {
        fn open(
            &self,
            _: &bad_apple_core::context::Context,
            _: &bad_apple_core::media::OpenRequest,
        ) -> anyhow::Result<bad_apple_core::media::Session> {
            use bad_apple_core::pipeline::{Codec, Stream, StreamKind};
            struct Src(crate::testutil::Producer);
            impl bad_apple_core::pipeline::Source for Src {
                fn stream(&self, _: &bad_apple_core::context::Context, w: &mut dyn Write) -> anyhow::Result<()> {
                    (self.0)(w)
                }
            }
            let src: Arc<dyn bad_apple_core::pipeline::Source> = Arc::new(Src(self.produce.clone()));
            Ok(bad_apple_core::media::Session {
                kind: "song".into(),
                tracks: vec![bad_apple_core::media::Track {
                    kind: StreamKind::Audio,
                    codec: Codec::Atmos,
                    codec_string: String::new(),
                    sample_rate: 48_000,
                    bit_depth: 32,
                    bit_rate: 0,
                    channel_count: 2,
                    codec_mime_type: String::new(),
                    spatial_audio: self.mode.into(),
                    open: Arc::new(move |_| {
                        Ok(Stream {
                            kind: StreamKind::Audio,
                            codec: Codec::Atmos,
                            ..Stream::new(src.clone())
                        })
                    }),
                }],
                ..Default::default()
            })
        }
    }

    /// An engine with the direct player on a fake sink (and no libvlc) over `provider`.
    fn atmos_rig(provider: AtmosProvider, sink: &FakeSink) -> crate::testutil::Rig {
        let mut r = crate::testutil::rig(provider);
        let mut e = crate::engine::Engine::bare(20025);
        e.pm = r.e.pm.clone();
        e.disk_cache = r.e.disk_cache.clone();
        e.direct = Arc::new(direct_with(sink));
        let e = Arc::new(e);
        let mut app = crate::app::App::new(e.port);
        crate::handlers::register_all(&e, &mut app.mux, None);
        r.e = e;
        r.app = app;
        r
    }

    fn json_of(r: crate::app::Response) -> (u16, Value) {
        let status = r.status;
        let body = crate::testutil::body_of(r);
        let text = String::from_utf8_lossy(&body).into_owned();
        (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    #[test]
    fn a_spatial_session_loads_on_the_shared_player_and_a_seek_follows_the_buffered_part() {
        // Half a second arrives at once; the rest only when the test lets it, like a render still running.
        let gate = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let g = gate.clone();
        let produce: crate::testutil::Producer = Arc::new(move |w| {
            w.write_all(&float_wav_header())?;
            w.write_all(&float_frames(24_000))?;
            while !g.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            w.write_all(&float_frames(72_000))?;
            Ok(())
        });
        let sink = FakeSink::new();
        let rig = atmos_rig(
            AtmosProvider {
                mode: "binaural-lossless",
                produce,
            },
            &sink,
        );
        let id = rig.open("a1").id.clone();
        let (code, _) = json_of(rig.call(
            "POST",
            "/api/v1/vlc/load",
            &format!(r#"{{"sessionId":"{id}","startMs":0}}"#),
        ));
        assert_eq!(code, 200, "a render plays natively with no libvlc");
        let d = rig.e.direct.clone();
        assert!(d.owns(&id));
        wait_until("playing", || d.time().is_some_and(|t| t["state"] == json!("playing")));
        let st = d.status();
        assert_eq!(
            (st["active"].clone(), st["lossless"].clone()),
            (json!(true), json!(false))
        );
        // a seek into the part that has arrived works
        let (code, body) = json_of(rig.call(
            "POST",
            "/api/v1/vlc/seek",
            &format!(r#"{{"sessionId":"{id}","posMs":200}}"#),
        ));
        assert_eq!((code, body["actualStartMs"].clone()), (200, json!(200)));
        // a seek ahead of the render waits for it, and the render then finishes
        let (code, _) = json_of(rig.call(
            "POST",
            "/api/v1/vlc/seek",
            &format!(r#"{{"sessionId":"{id}","posMs":1500}}"#),
        ));
        assert_eq!(code, 200);
        gate.store(true, std::sync::atomic::Ordering::SeqCst);
        wait_until("the end", || d.time().is_some_and(|t| t["eof"] == json!(true)));
        // once the track has ended a seek starts it again from there, like for any other track
        let (code, body) = json_of(rig.call(
            "POST",
            "/api/v1/vlc/seek",
            &format!(r#"{{"sessionId":"{id}","posMs":200}}"#),
        ));
        assert_eq!(code, 200, "{body}");
        wait_until("the end again", || d.time().is_some_and(|t| t["eof"] == json!(true)));
        let (code, _) = json_of(rig.call("POST", "/api/v1/vlc/stop", ""));
        assert_eq!(code, 200);
    }

    #[test]
    fn a_spatial_render_that_fails_before_its_first_byte_answers_502_with_the_reason() {
        let produce: crate::testutil::Producer =
            Arc::new(|_| Err(anyhow::anyhow!("cavern: CavernPipeServer not found")));
        let sink = FakeSink::new();
        let rig = atmos_rig(
            AtmosProvider {
                mode: "binaural-lossless",
                produce,
            },
            &sink,
        );
        let id = rig.open("a2").id.clone();
        let (code, body) = json_of(rig.call("POST", "/api/v1/vlc/load", &format!(r#"{{"sessionId":"{id}"}}"#)));
        assert_eq!(code, 502);
        let msg = body.to_string();
        assert!(
            msg.contains("the Atmos render failed") && msg.contains("CavernPipeServer not found"),
            "{msg}"
        );
        assert!(!rig.e.direct.is_active());
        assert!(
            rig.e.direct.status()["fallback_reason"]
                .as_str()
                .is_some_and(|r| r.contains("CavernPipeServer"))
        );
    }

    #[test]
    fn a_seek_past_the_end_of_a_finished_render_reads_nothing() {
        let mut wav = float_wav_header();
        wav.extend(float_frames(24_000));
        let (reader, handle) = rendered(wav);
        let d = spatial_direct(&FakeSink::new());
        let h2 = handle.clone();
        let abort: AbortFn = Arc::new(move || h2.abort());
        let mut t = d
            .prepare_spatial("binaural-lossless", Box::new(reader), abort)
            .expect("opens");
        // let the render finish (the feeder thread ends it), then seek far past what it made
        std::thread::sleep(Duration::from_millis(300));
        t.source.seek(10_000_000).expect("a seek ahead is accepted");
        let mut out = Vec::new();
        assert!(
            t.source.read_block(&mut out).expect("no error").is_none(),
            "nothing past the end"
        );
        // and back into what there is
        t.source.seek(100).unwrap();
        let (start, n) = t.source.read_block(&mut out).unwrap().expect("data again");
        assert_eq!(start, 100);
        assert!(n > 0);
    }

    /// Only builds sinks: a device is opened by `open`, which this never calls.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_platform_factory_builds_a_sink_for_each_choice_of_output() {
        let f = platform_factory().expect("linux has ALSA");
        assert_eq!(f.name(), "alsa");
        let d = Direct::new(Some(f.clone()));
        if f.make(false).is_err() {
            eprintln!("skipped: no libasound");
            return;
        }
        let _ = d.output_devices();
        for (device, exclusive) in [
            (Some("null"), true),
            (Some("null"), false),
            (Some("pipewire:NODE=\"x\""), true),
            (None, false),
        ] {
            d.set_output(device.map(str::to_owned), exclusive);
            assert!(f.make(false).is_ok(), "{device:?} {exclusive}");
            assert!(f.make_shared().is_ok(), "{device:?} {exclusive}");
        }
    }

    #[test]
    fn switches_reach_the_player_and_reasons_are_reported() {
        let sink = FakeSink::new();
        let d = direct_with(&sink);
        d.set_pipewire(true);
        d.begin("s", track(&d, stream(48_000, 48_000)), 0, 0).expect("plays");
        d.set_eq(&bad_apple_dsp::autoeq::Settings::default());
        d.set_eq_enabled(false);
        d.set_normalise(true);
        assert!(d.is_active());
        assert_eq!(d.owner().as_deref(), Some("s"));
        d.note_bypass("an equalizer");
        d.note_fallback("no buffer");
        d.stop();
        assert!(Direct::new(None).output_devices().is_empty());
    }
}
