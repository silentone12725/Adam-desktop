//! The direct-output player behind the `vlc/*` routes (custom-player-spec.md section 8).
//!
//! An opt-in second backend for lossless audio: the engine decodes the ALAC itself ([`adam_alac`]) and plays it to the device
//! through a sink ([`adam_sink`]: ALSA on Linux, exclusive WASAPI on Windows) instead of handing the file to libvlc. It is off
//! until the app switches it on (`PUT /api/v1/audio/output`), and with it off the libvlc path is exactly what it was: each
//! route asks [`Direct`] first, and an idle `Direct` answers `None`.
//!
//! Anything that keeps the direct path from playing a track falls back to libvlc for that track, with the reason reported by
//! `GET /api/v1/audio/output`: a DSP-processed session, no cache file to read, a device that refuses the exact format, a device
//! that went away (`Failed`). Nothing falls back silently.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use adam_alac::{PcmStream, SymphoniaDecoder};
use adam_playback::Session;
use adam_player::{AbortFn, Player, PlayerConfig, PlayerEvent, PlayerState, Track};
use adam_sink::{AudioOutputSink, status_label};
use adam_vlc::Source;
use serde_json::{Value, json};

use crate::app::{Request, Response};
use crate::engine::Engine;
use crate::gates::playback_cache_qualifier;

/// Makes the output device of this platform. Chosen once at assembly; tests give it a fake.
pub trait SinkFactory: Send + Sync {
    /// The backend's name for the status route (`alsa`, `wasapi`).
    fn name(&self) -> &'static str;
    /// Available playback endpoints as (stable ID, display name).
    fn devices(&self) -> Vec<(String, String)>;
    /// A fresh sink. `pipewire` allows freeing a busy card for this session.
    fn make(&self, pipewire: bool, device_id: Option<&str>) -> Result<Box<dyn AudioOutputSink>, String>;
}

/// The real device layer of this platform, `None` where there is none.
pub fn platform_factory() -> Option<Arc<dyn SinkFactory>> {
    #[cfg(target_os = "linux")]
    {
        Some(Arc::new(AlsaFactory))
    }
    #[cfg(windows)]
    {
        Some(Arc::new(WasapiFactory))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
struct AlsaFactory;

#[cfg(target_os = "linux")]
impl SinkFactory for AlsaFactory {
    fn name(&self) -> &'static str {
        "alsa"
    }

    fn devices(&self) -> Vec<(String, String)> {
        adam_sink_alsa::list_devices()
    }

    fn make(&self, pipewire: bool, device_id: Option<&str>) -> Result<Box<dyn AudioOutputSink>, String> {
        if let Some(id) = device_id
            && !self.devices().iter().any(|(device, _)| device == id)
        {
            return Err("the selected ALSA playback device is unavailable".into());
        }
        let cfg = adam_sink_alsa::AlsaConfig {
            device: device_id.map(str::to_owned),
        };
        adam_sink_alsa::AlsaSink::system(cfg, pipewire).map(|s| Box::new(s) as Box<dyn AudioOutputSink>)
    }
}

#[cfg(windows)]
struct WasapiFactory;

#[cfg(windows)]
impl SinkFactory for WasapiFactory {
    fn name(&self) -> &'static str {
        "wasapi"
    }

    fn devices(&self) -> Vec<(String, String)> {
        adam_sink_wasapi::list_devices().unwrap_or_default()
    }

    fn make(&self, _pipewire: bool, device_id: Option<&str>) -> Result<Box<dyn AudioOutputSink>, String> {
        Ok(Box::new(adam_sink_wasapi::WasapiSink::new(
            adam_sink_wasapi::WasapiConfig {
                device_id: device_id.map(str::to_owned),
            },
        )))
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

/// What the status route and the fallbacks need to remember.
#[derive(Default)]
struct Inner {
    player: Option<Arc<Player>>,
    device_id: Option<String>,
    player_device_id: Option<String>,
    /// Whether the cached player's sink was made allowed to ask PipeWire to free a busy card.
    player_pipewire: bool,
    volume: Option<u8>,
    /// The session whose track the player holds, from a successful start until a stop, a failure or a load elsewhere.
    owner: Option<String>,
    rate: u32,
    length_ms: i64,
    /// The track played to its end.
    ended: bool,
    fallback_reason: Option<String>,
    dsp_bypassed: bool,
    /// A session the direct path failed on: its next load goes to libvlc.
    bypass_session: Option<String>,
}

pub struct Direct {
    /// Serialises making a player: stopping the old one and opening a device can take seconds, and must not happen under
    /// `inner`, which `/vlc/time` and every other route take.
    build: Mutex<()>,
    factory: Option<Arc<dyn SinkFactory>>,
    enabled: AtomicBool,
    pipewire: AtomicBool,
    inner: Arc<Mutex<Inner>>,
}

/// The frame a position in milliseconds is at, for a given rate. The position comes from the request, so a huge one
/// saturates (the source clamps it to the track) instead of overflowing.
fn frames_at(pos_ms: i64, rate: u32) -> u64 {
    (pos_ms.max(0) as u64).saturating_mul(u64::from(rate)) / 1000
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
            factory,
            enabled: AtomicBool::new(false),
            pipewire: AtomicBool::new(false),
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
        self.pipewire.store(on, Ordering::SeqCst);
    }

    /// Applies to the next load; an already playing track keeps its device.
    pub fn set_device(&self, id: Option<String>) {
        self.lock().device_id = id;
    }

    /// Whether the direct player holds a track (playing, paused, or played to its end and not yet replaced).
    pub fn is_active(&self) -> bool {
        self.lock().owner.is_some()
    }

    /// Does this session go to the direct player?
    pub fn wants(&self, session_id: &str, codec: &str, kind: &str, spatial_audio: &str) -> Wants {
        if !self.supported() || !self.enabled() || codec != "alac" || kind != "song" {
            return Wants::No;
        }
        // EQ, Atmos and binaural all process the audio: the direct path never touches a sample, so those stay on libvlc.
        if !spatial_audio.is_empty() {
            return Wants::Bypass(format!("{spatial_audio} spatial audio processes the stream"));
        }
        if self.lock().bypass_session.as_deref() == Some(session_id) {
            return Wants::Bypass("the direct player failed on this track".into());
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
    pub fn prepare(&self, reader: Box<dyn ReadSeek>, abort: AbortFn) -> Result<Track, String> {
        let stream =
            PcmStream::open(reader, SymphoniaDecoder::new()).map_err(|e| format!("reading the stream: {e}"))?;
        Ok(Track::new(stream).with_abort(abort))
    }

    /// Opens a regular `.m4a` file for the direct player: the track, and its length in milliseconds when the file says.
    /// `Err` carries the reason and whether the file is simply not ALAC (`true`) rather than unreadable.
    pub fn prepare_file(&self, file: std::fs::File) -> Result<(Track, i64), (String, bool)> {
        let stream = PcmStream::open(file, SymphoniaDecoder::new()).map_err(|e| {
            let not_alac = !matches!(&e, adam_alac::StreamError::Read(adam_alac::ReadError::Io(_)));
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

    fn player(&self) -> Result<Arc<Player>, String> {
        let pipewire = self.pipewire.load(Ordering::SeqCst);
        let cached = |g: &Inner| match &g.player {
            Some(p) if g.player_device_id == g.device_id && g.player_pipewire == pipewire => Some(p.clone()),
            _ => None,
        };
        if let Some(p) = cached(&self.lock()) {
            return Ok(p);
        }
        // Stopping the old player and opening the new device can each take seconds (a hung device, `pw-dump`): neither runs
        // under `inner`, so `/vlc/time` and the other routes keep answering meanwhile.
        let _building = self.build.lock().unwrap_or_else(|e| e.into_inner());
        let (previous, device_id, volume) = {
            let mut g = self.lock();
            if let Some(p) = cached(&g) {
                return Ok(p); // another load made it while this one waited
            }
            let previous = g.player.take();
            if previous.is_some() {
                g.owner = None;
            }
            (previous, g.device_id.clone(), g.volume)
        };
        if let Some(previous) = previous {
            previous.stop();
        }
        let factory = self.factory.as_ref().ok_or("no audio output on this platform")?;
        let sink = factory.make(pipewire, device_id.as_deref())?;
        let player = Arc::new(Player::new(sink, PlayerConfig::default()));
        player.set_volume(volume.unwrap_or(100));
        {
            let mut g = self.lock();
            g.player_device_id = device_id;
            g.player_pipewire = pipewire;
            g.player = Some(player.clone());
        }
        if let Some(events) = player.events() {
            let inner = self.inner.clone();
            let source = Arc::downgrade(&player);
            std::thread::Builder::new()
                .name("adam-direct-events".into())
                .spawn(move || {
                    for ev in events {
                        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                        if g.player.as_ref().is_none_or(|p| Arc::as_ptr(p) != source.as_ptr()) {
                            break;
                        }
                        match ev {
                            PlayerEvent::Finished => g.ended = true,
                            PlayerEvent::StateChanged(PlayerState::Failed(reason)) => {
                                // The device went away or refused a write: this session's next load goes to libvlc.
                                g.fallback_reason = Some(reason);
                                // Only when a track was owned: a failure at load time has already marked its session, and
                                // this event, arriving after, must not clear that.
                                if let Some(owner) = g.owner.take() {
                                    g.bypass_session = Some(owner);
                                }
                            }
                            _ => {}
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(player)
    }

    /// Plays `track` for `session_id`, opening the device. `Err` is the reason it could not (device busy, format refused...):
    /// the caller falls back to libvlc.
    pub fn begin(&self, session_id: &str, track: Track, start_ms: i64, length_ms: i64) -> Result<(), String> {
        let player = self.player().inspect_err(|reason| self.note_fallback(reason))?;
        // A load elsewhere replaced the track, or this is the first: the previous one is not ours to finish.
        {
            let mut g = self.lock();
            g.owner = None;
            g.ended = false;
        }
        if let Err(e) = player.play(track) {
            let reason = e.to_string();
            let mut g = self.lock();
            g.fallback_reason = Some(reason.clone());
            g.bypass_session = Some(session_id.to_owned());
            return Err(reason);
        }
        let rate = player.position().map_or(0, |p| p.rate);
        {
            let mut g = self.lock();
            g.owner = Some(session_id.to_owned());
            g.rate = rate;
            g.length_ms = length_ms;
            g.fallback_reason = None;
            g.dsp_bypassed = false;
            g.bypass_session = None;
        }
        if start_ms > 0 && rate > 0 {
            let _ = player.seek(frames_at(start_ms, rate));
        }
        Ok(())
    }

    fn active_player(&self) -> Option<Arc<Player>> {
        let g = self.lock();
        g.owner.as_ref()?;
        g.player.clone()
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
        true
    }

    /// Before a libvlc load: if the direct player holds a track, it lets go of it (and of the device).
    pub fn stop_for_vlc(&self) {
        self.stop();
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
        let frame = frames_at(pos_ms, rate);
        p.seek(frame).map_err(|e| e.to_string())?;
        // A seek after the end starts the track again: it has not ended any more.
        self.lock().ended = false;
        Ok(())
    }

    pub fn set_volume(&self, percent: i32) {
        let mut g = self.lock();
        let percent = percent.clamp(0, 100) as u8;
        g.volume = Some(percent);
        if let Some(p) = &g.player {
            p.set_volume(percent);
        }
    }

    /// The body of `GET /vlc/time` while the direct player holds the track.
    pub fn time(&self) -> Option<Value> {
        let g = self.lock();
        g.owner.as_ref()?;
        let p = g.player.clone()?;
        let (ended, length_ms) = (g.ended, g.length_ms);
        drop(g);
        let pos_ms = p.position().map_or(0, |p| p.millis());
        let state = match (p.state(), ended) {
            (_, true) => "ended",
            (PlayerState::Playing | PlayerState::Draining, _) => "playing",
            (PlayerState::Paused, _) => "paused",
            (PlayerState::Opening, _) => "opening",
            (PlayerState::Stopped, _) => "stopped",
            (PlayerState::Failed(_), _) => "error",
        };
        Some(json!({
            "posMs": pos_ms, "lengthMs": length_ms, "state": state,
            "volume": p.volume(), "muted": false, "eof": ended,
        }))
    }

    /// The body of `GET /api/v1/audio/output`.
    pub fn status(&self) -> Value {
        let g = self.lock();
        let (active, reason, dsp) = (g.owner.is_some(), g.fallback_reason.clone(), g.dsp_bypassed);
        let player = g.player.clone();
        let device_id = g.device_id.clone();
        let volume = g.volume.unwrap_or(100);
        drop(g);
        let devices = self.factory.as_ref().map_or_else(Vec::new, |f| f.devices());
        let st = player.as_ref().map(|p| p.status());
        let negotiated = st.as_ref().and_then(|s| s.negotiated.clone());
        json!({
            "supported": self.supported(),
            "enabled": self.enabled(),
            "active": active,
            "backend": self.factory.as_ref().map(|f| f.name()),
            "device_id": device_id,
            "devices": devices.into_iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>(),
            "negotiated": negotiated.as_ref().map(|n| json!({
                "rate": n.rate, "channels": n.channels, "bits": n.valid_bits, "container": format!("{:?}", n.container),
                "exclusive": n.exclusive, "backend": n.backend, "device": n.device,
            })),
            "label": st.as_ref().and_then(|s| s.label.clone()).or_else(|| negotiated.map(|n| status_label(&n, false, 100))),
            "volume": volume,
            "dsp_bypassed": dsp,
            "fallback_reason": reason,
        })
    }

    /// Engine shutdown: the player stops and the device is released.
    pub fn shutdown(&self) {
        let player = {
            let mut g = self.lock();
            g.owner = None;
            g.player.take()
        };
        if let Some(p) = player {
            p.stop();
        }
    }
}

// ── the seam in the vlc routes ──────────────────────────────────────────────────────────────────────────────────────────

pub(crate) fn pause(e: &Engine) -> Option<Response> {
    e.direct.is_active().then(|| {
        e.direct.pause();
        Response::new(200)
    })
}

pub(crate) fn resume(e: &Engine) -> Option<Response> {
    e.direct.is_active().then(|| {
        e.direct.resume();
        Response::new(200)
    })
}

pub(crate) fn stop(e: &Engine) -> Option<Response> {
    e.direct.is_active().then(|| {
        e.vlc_loads.stop(|| {
            e.direct.stop();
        });
        Response::new(200)
    })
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

/// A `vlc/load` for a track the direct player may take. `Some` is the answer to send; `None` means libvlc loads it (switch off,
/// not a lossless track, or the direct path could not play it, in which case the reason is on the status route).
pub(crate) fn try_load(
    e: &Arc<Engine>,
    r: &Request,
    session_id: &str,
    sess: &Session,
    start_ms: i64,
) -> Option<Response> {
    match e.direct.wants(session_id, &sess.codec, &sess.kind, &sess.spatial_audio) {
        Wants::No => return None,
        Wants::Bypass(reason) => {
            e.direct.note_bypass(&reason);
            return None;
        }
        Wants::Yes => {}
    }
    let pm = e.pm.clone()?;
    let load_seq = e.vlc_loads.begin();
    let qualifier = playback_cache_qualifier(&sess.codec, sess.sample_rate);
    // The same priority as libvlc's load: this session's download goes first (nothing to hold back when it is already well
    // ahead or finished).
    let mut hold = true;
    if let Some(dc) = &e.disk_cache {
        let cached = dc.path(&sess.asset_id, &qualifier).is_some();
        let ahead = dc
            .get_streaming(&sess.asset_id, &qualifier)
            .is_some_and(|spw| spw.written() >= crate::gates::ALAC_START_BYTES);
        hold = !(cached || ahead);
    }
    e.alac.foreground(session_id, hold);
    let src = match crate::handlers::vlc::open_vlc_source(e, session_id, &sess.asset_id, &qualifier) {
        Ok(Some(s)) => s,
        Ok(None) => {
            e.alac.done(session_id);
            e.direct.note_fallback("no cache file to read the track from");
            return None;
        }
        Err(err) => {
            e.alac.done(session_id);
            e.direct.note_fallback(&format!("opening the track: {err}"));
            return None;
        }
    };
    let src: Arc<dyn Source> = Arc::from(src);
    let release = |src: &Arc<dyn Source>| {
        src.abort();
        src.close();
    };
    let abort: AbortFn = {
        let s = src.clone();
        Arc::new(move || s.abort())
    };
    let track = match e.direct.prepare(Box::new(SourceReader::new(src.clone())), abort) {
        Ok(t) => t,
        Err(reason) => {
            release(&src);
            e.alac.done(session_id);
            e.direct.note_fallback(&reason);
            return None;
        }
    };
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
        // One player at a time: libvlc lets go before the device is opened for the direct one.
        if let Some(v) = &e.vlc {
            e.vlc_gate.clear();
            v.stop();
        }
        let t = track.take().expect("applied once");
        e.direct
            .begin(session_id, t, start_ms, sess.duration_ms)
            .map_err(Skip::Failed)
    });
    match applied {
        None => {
            release(&src);
            Some(Response::error(409, "superseded by a newer load"))
        }
        Some(Err(Skip::Abandoned)) => {
            release(&src);
            Some(Response::new(200))
        }
        Some(Err(Skip::Released)) => {
            release(&src);
            Some(Response::error(404, "playback session released during load"))
        }
        // The direct path could not play it: libvlc will, from a source of its own.
        Some(Err(Skip::Failed(reason))) => {
            release(&src);
            e.alac.done(session_id);
            eprintln!("[direct] falling back to libvlc for session={session_id}: {reason}");
            None
        }
        Some(Ok(())) => Some(Response::new(200)),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_huge_position_saturates_instead_of_overflowing() {
        assert_eq!(frames_at(-5, 48_000), 0);
        assert_eq!(frames_at(1000, 44_100), 44_100);
        assert_eq!(
            frames_at(i64::MAX, 192_000),
            u64::MAX / 1000,
            "saturates, then the source clamps to the track"
        );
    }

    use super::*;
    use adam_alac::fixture::{BuildOpts, PacketSet, build_fmp4};
    use adam_sink::{FakeSink, SinkError};
    use std::io::Cursor;
    use std::time::{Duration, Instant};

    struct FakeFactory(FakeSink);

    impl SinkFactory for FakeFactory {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn devices(&self) -> Vec<(String, String)> {
            vec![("dac".into(), "USB DAC".into())]
        }

        fn make(&self, _pipewire: bool, device_id: Option<&str>) -> Result<Box<dyn AudioOutputSink>, String> {
            if device_id.is_some_and(|id| id != "dac") {
                return Err("device is unavailable".into());
            }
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
        d.prepare(Box::new(Cursor::new(bytes)), Arc::new(|| {}))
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
    /// Turning the switch off while a track plays leaves that track to the direct player: the page keeps its time, pause and
    /// seek, and only the next load goes to libvlc.
    #[test]
    fn switching_off_mid_track_keeps_the_track_and_sends_the_next_load_to_libvlc() {
        let sink = FakeSink::new().manual_clock(4_800);
        let d = direct_with(&sink);
        let t = track(&d, stream(48_000, 480_000));
        d.begin("s1", t, 0, 10_000).expect("plays");
        wait_until("playing", || d.time().is_some_and(|t| t["state"] == json!("playing")));
        d.set_enabled(false);
        assert!(d.is_active(), "the held track stays");
        assert!(d.time().is_some());
        assert!(d.pause());
        d.seek(2_000).expect("seek still works");
        assert_eq!(
            d.wants("s2", "alac", "song", ""),
            Wants::No,
            "the next load is libvlc's"
        );
    }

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

    #[test]
    fn changing_devices_keeps_the_current_track_and_volume() {
        let sink = FakeSink::new();
        let d = direct_with(&sink);
        let next = || track(&d, stream(48_000, 96_000));
        d.begin("first", next(), 0, 2000).unwrap();
        d.set_volume(40);
        let original = d.active_player().unwrap();
        d.set_device(Some("dac".into()));
        assert!(d.owns("first"));
        assert!(Arc::ptr_eq(&original, &d.active_player().unwrap()));

        d.begin("second", next(), 0, 2000).unwrap();
        assert!(d.owns("second"));
        assert!(!Arc::ptr_eq(&original, &d.active_player().unwrap()));
        assert_eq!(d.time().unwrap()["volume"], 40);

        d.set_device(Some("unplugged".into()));
        assert!(d.begin("third", next(), 0, 2000).is_err());
        assert_eq!(d.status()["fallback_reason"], "device is unavailable");
        assert!(!d.is_active());
        d.set_device(None);
        d.begin("fourth", next(), 0, 2000).unwrap();
        assert_eq!(d.time().unwrap()["volume"], 40);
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
        // The same session goes to libvlc from now on; another one is still welcome.
        assert!(matches!(d.wants("s9", "alac", "song", ""), Wants::Bypass(_)));
        assert_eq!(d.wants("s10", "alac", "song", ""), Wants::Yes);
    }

    #[test]
    fn only_lossless_songs_with_the_switch_on_and_no_dsp_go_to_the_direct_player() {
        let sink = FakeSink::new();
        let d = Direct::new(Some(Arc::new(FakeFactory(sink.clone()))));
        assert_eq!(d.wants("s", "alac", "song", ""), Wants::No, "off by default");
        d.set_enabled(true);
        assert_eq!(d.wants("s", "alac", "song", ""), Wants::Yes);
        assert_eq!(
            d.wants("s", "aac", "song", ""),
            Wants::No,
            "AAC never goes through the player"
        );
        assert_eq!(d.wants("s", "alac", "mv", ""), Wants::No);
        assert!(
            matches!(d.wants("s", "alac", "song", "binaural"), Wants::Bypass(_)),
            "DSP stays on libvlc"
        );
        assert_eq!(Direct::unsupported().wants("s", "alac", "song", ""), Wants::No);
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
}
