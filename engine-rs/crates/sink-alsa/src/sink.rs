//! `AlsaSink`: the ALSA implementation of [`AudioOutputSink`].

use std::sync::mpsc::{Receiver, Sender, channel};

use bad_apple_sink::{AudioOutputSink, DeviceEvent, Negotiated, SinkError, StreamFormat};

use crate::libasound::{AlsaOpener, LibAsound};
use crate::pcm::{
    EBUSY, EINVAL, ENODEV, EPIPE, ESTRPIPE, Granted, HwRequest, Pcm, PcmOpener, buffer_plan, candidate_formats,
    map_open_errno, pack,
};
use crate::pipewire::{NoRelease, PipeWireRelease, Release};

/// The label of spec section 1.2, verbatim.
pub const BACKEND: &str = "direct hw, integer, native rate";
/// The label of the shared-output sink (lossy audio).
pub const SHARED_BACKEND: &str = "shared output";

#[derive(Debug, Clone, Default)]
pub struct AlsaConfig {
    /// A `hw:` device (`hw:2,0`, `hw:CARD=USB,DEV=0`); `None` takes [`default_device`].
    pub device: Option<String>,
}

/// The cards in `/proc/asound/cards`: (number, id).
pub fn list_cards() -> Vec<(u32, String)> {
    std::fs::read_to_string("/proc/asound/cards")
        .map(|t| parse_cards(&t))
        .unwrap_or_default()
}

/// ` 2 [DAC            ]: USB-Audio - USB DAC` lines: the number and the bracketed id.
pub fn parse_cards(text: &str) -> Vec<(u32, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let (num, rest) = l.split_once(' ')?;
            let num: u32 = num.parse().ok()?;
            let id = rest
                .trim_start()
                .strip_prefix('[')?
                .split(']')
                .next()?
                .trim()
                .to_owned();
            Some((num, id))
        })
        .collect()
}

/// `ADAM_ALSA_DEVICE`, else the first card with a playback device 0, else the first card, else `hw:0,0`.
pub fn default_device() -> String {
    if let Ok(d) = std::env::var("ADAM_ALSA_DEVICE")
        && !d.is_empty()
    {
        return d;
    }
    // A graphics card's HDMI outputs often come first and start at device 3: `hw:0,0` would not open.
    std::fs::read_to_string("/proc/asound/pcm")
        .ok()
        .and_then(|t| first_playback_card(&t))
        .or_else(|| list_cards().first().map(|(n, _)| *n))
        .map_or_else(|| "hw:0,0".to_owned(), |n| format!("hw:{n},0"))
}

/// The lowest card in `/proc/asound/pcm` (`01-00: HDA Analog (*) :  : playback 1 : capture 1`) that plays on device 0.
fn first_playback_card(pcm: &str) -> Option<u32> {
    pcm.lines()
        .filter_map(|l| {
            let (id, rest) = l.split_once(':')?;
            let (card, device) = id.trim().split_once('-')?;
            (device.parse() == Ok(0u32) && rest.contains(": playback ")).then(|| card.parse().ok())?
        })
        .min()
}

/// Every hardware playback device, as (`hw:CARD=..,DEV=..`, name). The name of the card, not its number: numbers move when a
/// USB device is plugged in, and the choice is saved.
pub fn playback_devices() -> Vec<(String, String)> {
    let pcm = std::fs::read_to_string("/proc/asound/pcm").unwrap_or_default();
    devices_in(&list_cards(), &pcm)
}

fn devices_in(cards: &[(u32, String)], pcm: &str) -> Vec<(String, String)> {
    pcm.lines()
        .filter_map(|line| {
            let (address, rest) = line.split_once(':')?;
            let (card, device) = address.trim().split_once('-')?;
            let (card, device): (u32, u32) = (card.parse().ok()?, device.parse().ok()?);
            if !rest.contains(": playback ") {
                return None;
            }
            let (_, id) = cards.iter().find(|(n, _)| *n == card)?;
            let name = rest.split(':').next()?.trim();
            Some((
                format!("hw:CARD={id},DEV={device}"),
                format!("{id} \u{b7} {name} ({device})"),
            ))
        })
        .collect()
}

/// A `hw:2,0` name (as earlier builds listed and saved devices) in the form [`playback_devices`] lists now; `None` for any
/// other name, or a card that is not there.
pub fn stable_name(device: &str, cards: &[(u32, String)]) -> Option<String> {
    let (card, dev) = device.strip_prefix("hw:")?.split_once(',')?;
    let (card, dev): (u32, u32) = (card.parse().ok()?, dev.parse().ok()?);
    let (_, id) = cards.iter().find(|(n, _)| *n == card)?;
    Some(format!("hw:CARD={id},DEV={dev}"))
}

/// The card number a `hw:` name points at: `hw:2,0` directly, `hw:CARD=DAC,DEV=0` through the card list. `None` for any name
/// that is not a `hw:` device.
pub fn card_number(device: &str, cards: &[(u32, String)]) -> Option<u32> {
    let spec = device.strip_prefix("hw:")?;
    let first = spec.split(',').next()?;
    if let Ok(n) = first.parse::<u32>() {
        return Some(n);
    }
    let name = first.strip_prefix("CARD=").unwrap_or(first);
    cards.iter().find(|(_, id)| id == name).map(|(n, _)| *n)
}

struct Open {
    pcm: Box<dyn Pcm>,
    granted: Granted,
    channels: usize,
    buf: Vec<u8>,
    /// The last bytes written, so that what a pause had to drop can be written again (devices without hardware pause).
    sent: std::collections::VecDeque<u8>,
    /// What was dropped by the pause in progress.
    replay: Vec<u8>,
}

pub struct AlsaSink {
    opener: Box<dyn PcmOpener>,
    release: Box<dyn Release>,
    device: String,
    /// A shared device (`default`, PipeWire or PulseAudio through ALSA) for audio that needs no bit-perfect path.
    shared: bool,
    /// Lossy mode: try the exclusive device first, and this shared device when the exclusive one cannot take the stream.
    lossy_fallback: Option<String>,
    primary: String,
    open: Option<Open>,
    events_tx: Sender<DeviceEvent>,
    events_rx: Option<Receiver<DeviceEvent>>,
    paused: bool,
    /// The device cannot pause in hardware: a pause drops the queue instead and a resume prepares it again.
    soft_pause: bool,
}

impl AlsaSink {
    /// A sink over the given device layer, for tests and for a caller that has its own.
    pub fn with_parts(cfg: AlsaConfig, opener: Box<dyn PcmOpener>, release: Box<dyn Release>) -> AlsaSink {
        let (events_tx, events_rx) = channel();
        let device = cfg.device.unwrap_or_else(default_device);
        AlsaSink {
            opener,
            release,
            primary: device.clone(),
            device,
            shared: false,
            lossy_fallback: None,
            open: None,
            events_tx,
            events_rx: Some(events_rx),
            paused: false,
            soft_pause: false,
        }
    }

    /// A sink over the real libasound. `release_pipewire` lets it ask PipeWire to free a card it holds, for this process only.
    pub fn system(cfg: AlsaConfig, release_pipewire: bool) -> Result<AlsaSink, String> {
        let lib = LibAsound::load()?;
        let release: Box<dyn Release> = if release_pipewire {
            Box::new(PipeWireRelease::default())
        } else {
            Box::new(NoRelease)
        };
        Ok(AlsaSink::with_parts(cfg, Box::new(AlsaOpener::new(lib)), release))
    }

    /// A sink on the system's shared output (`ADAM_ALSA_SHARED_DEVICE`, else `default`, which is PipeWire or PulseAudio on a
    /// desktop): it mixes with other programs and may resample. For lossy audio, where bit-perfect output has no meaning.
    pub fn system_shared() -> Result<AlsaSink, String> {
        let device = std::env::var("ADAM_ALSA_SHARED_DEVICE")
            .ok()
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "default".to_owned());
        Self::shared_on(device)
    }

    /// A shared sink on one named output of the system's mixer (`pipewire:NODE="…"`).
    pub fn shared_on(device: String) -> Result<AlsaSink, String> {
        let lib = LibAsound::load()?;
        let mut s = AlsaSink::with_parts(
            AlsaConfig { device: Some(device) },
            Box::new(AlsaOpener::new(lib)),
            Box::new(NoRelease),
        );
        s.shared = true;
        Ok(s)
    }

    /// A sink for lossy audio (AAC, radio, video sound): it opens the exclusive device like lossless does when the device
    /// takes the stream as it is, and falls back to the shared output (see [`system_shared`](Self::system_shared)) when the
    /// card is busy or refuses the rate or channels. The exclusive attempt happens only for a device the user named
    /// (`ADAM_ALSA_DEVICE` or the config); `ADAM_AAC_EXCLUSIVE=0` skips it even then.
    pub fn system_lossy(cfg: AlsaConfig, release_pipewire: bool) -> Result<AlsaSink, String> {
        let shared = Self::system_shared()?;
        let named = cfg.device.is_some() || std::env::var("ADAM_ALSA_DEVICE").is_ok_and(|d| !d.is_empty());
        // Without a device the user chose, "the first card" is only a guess (on many machines it is an HDMI output with
        // nothing connected, which opens fine and plays to nobody): lossy audio then goes to the shared output.
        if !named || std::env::var("ADAM_AAC_EXCLUSIVE").is_ok_and(|v| v == "0") {
            return Ok(shared);
        }
        let mut s = Self::system(cfg, release_pipewire)?;
        s.lossy_fallback = Some(shared.device.clone());
        Ok(s)
    }

    /// Lets an exclusive sink play on the shared output when the card cannot take a stream (busy, or a rate or layout it
    /// refuses). What was negotiated says which of the two is playing.
    pub fn or_shared(mut self) -> Result<AlsaSink, String> {
        self.lossy_fallback = Some(Self::system_shared()?.device.clone());
        Ok(self)
    }

    /// Gives back anything PipeWire was asked to release: the engine calls this on the way out (and `close` does too).
    pub fn restore_pipewire(&mut self) {
        self.release.restore();
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    fn try_format(&mut self, want: StreamFormat, fmt: crate::pcm::AlsaFormat) -> Result<(Box<dyn Pcm>, Granted), i32> {
        let (buffer_us, period_us) = buffer_plan();
        let req = HwRequest {
            rate: want.rate,
            channels: want.channels,
            format: fmt,
            buffer_us,
            period_us,
            resample: self.shared,
        };
        let r = self.opener.open(&self.device, &req);
        match r {
            Err(e) if e.abs() == EBUSY => {
                // One request to PipeWire to let go of the card; if it cannot, the card is busy and that is the answer.
                let cards = list_cards();
                let freed = card_number(&self.device, &cards).is_some_and(|n| self.release.release(n).is_ok());
                if freed {
                    self.opener.open(&self.device, &req)
                } else {
                    Err(e)
                }
            }
            other => other,
        }
    }

    /// Writes one packed block, recovering from an underrun or a suspend once per call.
    fn write_block(&mut self, frames: usize) -> Result<usize, SinkError> {
        let o = self.open.as_mut().ok_or(SinkError::Invalidated)?;
        let bps = o.granted.format.bytes_per_sample() * o.channels;
        let mut done = 0;
        let mut recovered = false;
        while done < frames {
            match o.pcm.writei(&o.buf[done * bps..], frames - done) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(e) if matches!(e.abs(), EPIPE | ESTRPIPE) && !recovered => {
                    // An underrun or a system suspend: the device is told to start again, and the write is repeated.
                    recovered = true;
                    o.pcm
                        .recover(e)
                        .map_err(|e| SinkError::Io(std::io::Error::from_raw_os_error(e.abs())))?;
                }
                Err(e) if e.abs() == ENODEV => {
                    let _ = self.events_tx.send(DeviceEvent::Invalidated);
                    return Err(SinkError::Invalidated);
                }
                Err(e) => return Err(SinkError::Io(std::io::Error::from_raw_os_error(e.abs()))),
            }
        }
        // Two seconds is more than any device buffer.
        o.sent.extend(&o.buf[..done * bps]);
        let extra = o.sent.len().saturating_sub(2 * o.granted.rate as usize * bps);
        o.sent.drain(..extra);
        Ok(done)
    }
}

impl AlsaSink {
    /// Opens the configured device (exclusive or shared) for `want`.
    fn open_device(&mut self, want: StreamFormat) -> Result<Negotiated, SinkError> {
        if !self.shared && !self.device.starts_with("hw:") {
            // `plughw`, `default`, `pulse`, `dmix` can resample, convert or mix: exactly what this backend exists to avoid.
            return Err(SinkError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{} is not a hw: device", self.device),
            )));
        }
        self.close();
        let mut last = -EINVAL;
        for fmt in candidate_formats(want.bits) {
            match self.try_format(want, fmt) {
                Ok((pcm, granted)) => {
                    // What the device granted is what plays: any difference from what was asked is a refusal.
                    if granted.rate != want.rate || granted.channels != want.channels || granted.format != fmt {
                        drop(pcm);
                        return Err(SinkError::Unsupported);
                    }
                    // Exclusive output must know the hardware keeps every bit of the source. A shared device converts anyway.
                    let valid_bits = if self.shared {
                        want.bits.min(fmt.sample_bits())
                    } else {
                        let Some(bits) = granted
                            .significant_bits
                            .filter(|&bits| bits >= want.bits && bits <= fmt.sample_bits())
                        else {
                            // This format would truncate the source, or its effective resolution is unknown.
                            // Dropping the handle allows the next native format to be tried.
                            drop(pcm);
                            continue;
                        };
                        bits
                    };
                    let negotiated = Negotiated {
                        rate: granted.rate,
                        channels: granted.channels,
                        container: fmt.container(),
                        valid_bits,
                        exclusive: !self.shared,
                        backend: if self.shared { SHARED_BACKEND } else { BACKEND },
                        device: self.device.clone(),
                    };
                    self.open = Some(Open {
                        pcm,
                        channels: usize::from(granted.channels),
                        granted,
                        buf: Vec::new(),
                        sent: std::collections::VecDeque::new(),
                        replay: Vec::new(),
                    });
                    self.paused = false;
                    self.soft_pause = false;
                    return Ok(negotiated);
                }
                // This format is not for this device: try the next one.
                Err(e) if e.abs() == EINVAL => last = e,
                Err(e) => return Err(map_open_errno(e)),
            }
        }
        Err(map_open_errno(last))
    }
}

impl AudioOutputSink for AlsaSink {
    fn open(&mut self, want: StreamFormat) -> Result<Negotiated, SinkError> {
        let Some(fallback) = self.lossy_fallback.clone() else {
            return self.open_device(want);
        };
        // Lossy mode: the exclusive device first, the shared output when it cannot take the stream.
        self.shared = false;
        self.device = self.primary.clone();
        match self.open_device(want) {
            Ok(n) => Ok(n),
            Err(_) => {
                self.shared = true;
                self.device = fallback;
                self.open_device(want)
            }
        }
    }

    fn write(&mut self, frames: &[i32]) -> Result<usize, SinkError> {
        let Some(o) = self.open.as_mut() else {
            return Err(SinkError::Invalidated);
        };
        let channels = o.channels.max(1);
        let whole = frames.len() / channels * channels;
        pack(o.granted.format, &frames[..whole], &mut o.buf);
        self.write_block(whole / channels)
    }

    fn delay_frames(&self) -> u64 {
        let Some(o) = self.open.as_ref() else { return 0 };
        if self.paused && self.soft_pause {
            return (o.replay.len() / (o.granted.format.bytes_per_sample() * o.channels).max(1)) as u64;
        }
        o.pcm.delay().map_or(0, |d| d.max(0) as u64)
    }

    fn pause(&mut self) {
        let Some(o) = self.open.as_mut() else { return };
        if self.paused {
            return;
        }
        self.paused = true;
        if !self.soft_pause && o.pcm.pause(true).is_err() {
            // No hardware pause on this device: drop what is queued and start over on resume.
            self.soft_pause = true;
        }
        if self.soft_pause {
            let bps = o.granted.format.bytes_per_sample() * o.channels;
            let queued = o.pcm.delay().map_or(0, |d| d.max(0) as usize) * bps;
            let from = o.sent.len().saturating_sub(queued);
            o.replay = o.sent.drain(from..).collect();
            o.sent.clear();
            let _ = o.pcm.drop_queued();
        }
    }

    fn resume(&mut self) {
        let Some(o) = self.open.as_mut() else { return };
        if !self.paused {
            return;
        }
        self.paused = false;
        if self.soft_pause {
            let _ = o.pcm.prepare();
            let bps = (o.granted.format.bytes_per_sample() * o.channels).max(1);
            o.buf = std::mem::take(&mut o.replay);
            let frames = o.buf.len() / bps;
            if frames > 0 {
                // A device that fails here fails again on the next write, which reports it.
                let _ = self.write_block(frames);
            }
        } else {
            let _ = o.pcm.pause(false);
        }
    }

    fn flush(&mut self) {
        let Some(o) = self.open.as_mut() else { return };
        // A paused device has to be running before it can drop, on some drivers.
        if self.paused && !self.soft_pause {
            let _ = o.pcm.pause(false);
            self.paused = false;
        }
        o.sent.clear();
        o.replay.clear();
        let _ = o.pcm.drop_queued();
        let _ = o.pcm.prepare();
    }

    fn drain(&mut self) {
        if let Some(o) = self.open.as_mut() {
            let _ = o.pcm.drain();
        }
    }

    fn close(&mut self) {
        // Dropping the device closes it. PipeWire is not given the card back here: between two tracks it could take it again
        // before the next `open`. `restore_pipewire` (and the drop of the sink) do that.
        self.open = None;
        self.paused = false;
    }

    fn events(&mut self) -> Option<Receiver<DeviceEvent>> {
        self.events_rx.take()
    }
}

impl Drop for AlsaSink {
    fn drop(&mut self) {
        self.close();
        self.release.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pcm::{AlsaFormat, EBUSY, ENODEV, EPIPE};
    use bad_apple_sink::Container;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    #[test]
    fn the_default_card_is_the_first_that_plays_on_device_0() {
        let pcm = "00-03: HDMI 0 : HDMI 0 : playback 1\n\
                   01-00: HDA Analog (*) :  : playback 1 : capture 1\n\
                   01-31: Deep Buffer (*) :  : playback 1\n";
        assert_eq!(first_playback_card(pcm), Some(1));
        assert_eq!(first_playback_card("00-00: Mic :  : capture 1\n"), None);
    }

    type Log = Arc<Mutex<Vec<String>>>;

    /// A scripted device layer: which formats it accepts, what it grants, and what writes do.
    #[derive(Clone, Default)]
    struct Script {
        log: Log,
        /// Formats the device accepts; any other is EINVAL.
        accept: Vec<AlsaFormat>,
        /// The rate it grants when it accepts (None: the one asked for).
        grant_rate: Option<u32>,
        grant_bits: Vec<(AlsaFormat, Option<u8>)>,
        /// Opens that answer EBUSY before the device opens.
        busy_opens: Arc<Mutex<usize>>,
        /// What the next writes return, front first; empty means "take everything".
        writes: Arc<Mutex<VecDeque<Result<usize, i32>>>>,
        no_hw_pause: bool,
        written: Arc<Mutex<Vec<u8>>>,
    }

    struct FakePcm(Script);

    impl Pcm for FakePcm {
        fn writei(&mut self, bytes: &[u8], frames: usize) -> Result<usize, i32> {
            self.0.log.lock().unwrap().push(format!("writei {frames}"));
            match self.0.writes.lock().unwrap().pop_front() {
                Some(Ok(n)) => Ok(n),
                Some(Err(e)) => Err(e),
                None => {
                    self.0.written.lock().unwrap().extend_from_slice(bytes);
                    Ok(frames)
                }
            }
        }
        fn delay(&self) -> Result<i64, i32> {
            Ok(480)
        }
        fn pause(&mut self, on: bool) -> Result<(), i32> {
            self.0.log.lock().unwrap().push(format!("pause {on}"));
            if self.0.no_hw_pause { Err(-38) } else { Ok(()) }
        }
        fn drop_queued(&mut self) -> Result<(), i32> {
            self.0.log.lock().unwrap().push("drop".into());
            Ok(())
        }
        fn prepare(&mut self) -> Result<(), i32> {
            self.0.log.lock().unwrap().push("prepare".into());
            Ok(())
        }
        fn drain(&mut self) -> Result<(), i32> {
            self.0.log.lock().unwrap().push("drain".into());
            Ok(())
        }
        fn recover(&mut self, err: i32) -> Result<(), i32> {
            self.0.log.lock().unwrap().push(format!("recover {err}"));
            Ok(())
        }
    }

    impl PcmOpener for Script {
        fn open(&mut self, device: &str, req: &HwRequest) -> Result<(Box<dyn Pcm>, Granted), i32> {
            self.log
                .lock()
                .unwrap()
                .push(format!("open {device} {:?} {}", req.format, req.rate));
            {
                let mut b = self.busy_opens.lock().unwrap();
                if *b > 0 {
                    *b -= 1;
                    return Err(-EBUSY);
                }
            }
            if !self.accept.contains(&req.format) {
                return Err(-EINVAL);
            }
            let granted = Granted {
                rate: self.grant_rate.unwrap_or(req.rate),
                significant_bits: self
                    .grant_bits
                    .iter()
                    .find(|(format, _)| *format == req.format)
                    .map_or(Some(req.format.sample_bits()), |(_, bits)| *bits),
                channels: req.channels,
                format: req.format,
                buffer_frames: 4800,
                period_frames: 1200,
            };
            Ok((Box::new(FakePcm(self.clone())), granted))
        }
    }

    #[derive(Clone, Default)]
    struct FakeRelease {
        log: Log,
        works: bool,
    }

    impl Release for FakeRelease {
        fn release(&mut self, card: u32) -> Result<(), String> {
            self.log.lock().unwrap().push(format!("release {card}"));
            if self.works { Ok(()) } else { Err("refused".into()) }
        }
        fn restore(&mut self) {
            self.log.lock().unwrap().push("restore".into());
        }
    }

    fn want(rate: u32, ch: u16, bits: u8) -> StreamFormat {
        StreamFormat {
            rate,
            channels: ch,
            bits,
            container: Container::for_bits(bits),
        }
    }

    fn sink(script: &Script, release: &FakeRelease) -> AlsaSink {
        AlsaSink::with_parts(
            AlsaConfig {
                device: Some("hw:2,0".into()),
            },
            Box::new(script.clone()),
            Box::new(release.clone()),
        )
    }

    fn opens(log: &Log) -> Vec<String> {
        log.lock()
            .unwrap()
            .iter()
            .filter(|l| l.starts_with("open"))
            .cloned()
            .collect()
    }

    fn lossy(script: &Script) -> AlsaSink {
        let mut s = sink(script, &FakeRelease::default());
        s.lossy_fallback = Some("default".into());
        s
    }

    #[test]
    fn lossy_audio_takes_the_exclusive_device_when_it_is_free() {
        let s = Script {
            accept: vec![AlsaFormat::S16Le],
            ..Script::default()
        };
        let mut sink = lossy(&s);
        let n = sink.open(want(48_000, 2, 16)).unwrap();
        assert!(n.exclusive);
        assert_eq!(opens(&s.log), ["open hw:2,0 S16Le 48000"]);
    }

    #[test]
    fn lossy_audio_falls_back_to_the_shared_output_when_the_card_is_busy_and_tries_exclusive_again_next_time() {
        let s = Script {
            accept: vec![AlsaFormat::S16Le],
            busy_opens: Arc::new(Mutex::new(1)),
            ..Script::default()
        };
        let mut sink = lossy(&s);
        let n = sink.open(want(48_000, 2, 16)).unwrap();
        assert!(!n.exclusive);
        assert_eq!(n.backend, SHARED_BACKEND);
        assert_eq!(opens(&s.log), ["open hw:2,0 S16Le 48000", "open default S16Le 48000"]);
        // The card is free now: the next open is exclusive again.
        let n = sink.open(want(48_000, 2, 16)).unwrap();
        assert!(n.exclusive);
    }

    #[test]
    fn tries_another_container_when_the_first_would_truncate_source_bits() {
        let s = Script {
            accept: vec![AlsaFormat::S32Le, AlsaFormat::S243Le],
            grant_bits: vec![(AlsaFormat::S32Le, Some(20))],
            ..Script::default()
        };
        let mut sink = sink(&s, &FakeRelease::default());
        let n = sink.open(want(96_000, 2, 24)).unwrap();
        assert_eq!(n.container, Container::I24Packed);
        assert_eq!(n.valid_bits, 24);
    }

    #[test]
    fn refuses_unknown_resolution_and_reports_known_padding() {
        let s = Script {
            accept: vec![AlsaFormat::S32Le],
            grant_bits: vec![(AlsaFormat::S32Le, None)],
            ..Script::default()
        };
        assert!(matches!(
            sink(&s, &FakeRelease::default()).open(want(96_000, 2, 24)),
            Err(SinkError::Unsupported)
        ));

        let s = Script {
            grant_bits: vec![(AlsaFormat::S32Le, Some(24))],
            ..s
        };
        let n = sink(&s, &FakeRelease::default()).open(want(96_000, 2, 24)).unwrap();
        assert_eq!(n.container, Container::I32);
        assert_eq!(n.valid_bits, 24);
    }

    #[test]
    fn a_usb_dac_that_only_has_s24_3le_is_negotiated_down_the_list_and_labelled() {
        let s = Script {
            accept: vec![AlsaFormat::S243Le],
            ..Script::default()
        };
        let mut sink = sink(&s, &FakeRelease::default());
        let n = sink.open(want(96_000, 2, 24)).unwrap();
        assert_eq!(
            opens(&s.log),
            ["open hw:2,0 S32Le 96000", "open hw:2,0 S243Le 96000"],
            "S32_LE first, then S24_3LE"
        );
        assert_eq!(
            (
                n.rate,
                n.channels,
                n.container,
                n.valid_bits,
                n.exclusive,
                n.backend,
                n.device.as_str()
            ),
            (
                96_000,
                2,
                Container::I24Packed,
                24,
                true,
                "direct hw, integer, native rate",
                "hw:2,0"
            )
        );
    }

    #[test]
    fn sixteen_bit_material_takes_s16_first_and_never_a_lossy_path() {
        let s = Script {
            accept: vec![AlsaFormat::S16Le],
            ..Script::default()
        };
        let mut sink = sink(&s, &FakeRelease::default());
        let n = sink.open(want(44_100, 2, 16)).unwrap();
        assert_eq!(n.container, Container::I16);
        // A 24-bit track on a device that only does S16_LE is refused, not truncated.
        let mut sink2 = AlsaSink::with_parts(
            AlsaConfig {
                device: Some("hw:2,0".into()),
            },
            Box::new(s.clone()),
            Box::new(FakeRelease::default()),
        );
        assert!(matches!(sink2.open(want(44_100, 2, 24)), Err(SinkError::Unsupported)));
    }

    #[test]
    fn a_device_that_grants_another_rate_is_a_refusal_not_a_downgrade() {
        let s = Script {
            accept: vec![AlsaFormat::S32Le],
            grant_rate: Some(48_000),
            ..Script::default()
        };
        let mut sink = sink(&s, &FakeRelease::default());
        assert!(matches!(sink.open(want(44_100, 2, 24)), Err(SinkError::Unsupported)));
    }

    #[test]
    fn nothing_accepted_is_unsupported() {
        let mut sink = sink(&Script::default(), &FakeRelease::default());
        assert!(matches!(sink.open(want(192_000, 2, 24)), Err(SinkError::Unsupported)));
    }

    #[test]
    fn only_hw_devices_are_opened() {
        let s = Script {
            accept: vec![AlsaFormat::S32Le],
            ..Script::default()
        };
        for dev in ["default", "plughw:0,0", "pulse", "dmix"] {
            let mut sink = AlsaSink::with_parts(
                AlsaConfig {
                    device: Some(dev.into()),
                },
                Box::new(s.clone()),
                Box::new(FakeRelease::default()),
            );
            assert!(matches!(sink.open(want(44_100, 2, 24)), Err(SinkError::Io(_))), "{dev}");
        }
        assert!(opens(&s.log).is_empty());
    }

    #[test]
    fn a_busy_card_asks_pipewire_once_and_stays_busy_when_it_refuses() {
        let s = Script {
            accept: vec![AlsaFormat::S32Le],
            busy_opens: Arc::new(Mutex::new(9)),
            ..Script::default()
        };
        let r = FakeRelease {
            works: false,
            ..FakeRelease::default()
        };
        let mut sink = sink(&s, &r);
        assert!(matches!(sink.open(want(44_100, 2, 24)), Err(SinkError::Busy)));
        assert_eq!(
            r.log
                .lock()
                .unwrap()
                .iter()
                .filter(|l| l.starts_with("release"))
                .count(),
            1
        );
        assert_eq!(opens(&s.log).len(), 1, "no retry loop");
    }

    #[test]
    fn a_busy_card_pipewire_lets_go_of_opens_on_the_second_try() {
        let s = Script {
            accept: vec![AlsaFormat::S32Le],
            busy_opens: Arc::new(Mutex::new(1)),
            ..Script::default()
        };
        let r = FakeRelease {
            works: true,
            ..FakeRelease::default()
        };
        let mut sink = sink(&s, &r);
        sink.open(want(44_100, 2, 24)).unwrap();
        assert_eq!(opens(&s.log).len(), 2);
        assert!(r.log.lock().unwrap().contains(&"release 2".to_owned()));
        // Closing a track does not hand the card back (PipeWire could take it before the next open); the engine's shutdown
        // path and the drop do.
        sink.close();
        assert!(!r.log.lock().unwrap().contains(&"restore".to_owned()));
        sink.restore_pipewire();
        assert!(r.log.lock().unwrap().contains(&"restore".to_owned()));
    }

    #[test]
    fn samples_are_packed_for_the_negotiated_format_and_an_underrun_is_recovered_once() {
        let s = Script {
            accept: vec![AlsaFormat::S24Le],
            ..Script::default()
        };
        s.writes.lock().unwrap().push_back(Err(-EPIPE));
        let mut sink = sink(&s, &FakeRelease::default());
        sink.open(want(44_100, 2, 24)).unwrap();
        let n = sink.write(&[0x0100_0000, -0x0100_0000, 0x7fff_ff00, 0]).unwrap();
        assert_eq!(n, 2, "two frames of two channels");
        let log = s.log.lock().unwrap().clone();
        assert!(log.contains(&format!("recover {}", -EPIPE)));
        // S24_LE holds the sample in the low three bytes: 0x0100_0000 >> 8 = 0x0001_0000.
        assert_eq!(&s.written.lock().unwrap()[..4], &0x0001_0000_i32.to_le_bytes());
    }

    #[test]
    fn a_partial_write_is_continued_and_a_vanished_device_is_invalidated_with_an_event() {
        let s = Script {
            accept: vec![AlsaFormat::S32Le],
            ..Script::default()
        };
        s.writes.lock().unwrap().extend([Ok(1), Ok(1)]);
        let mut sink = sink(&s, &FakeRelease::default());
        let events = sink.events().unwrap();
        assert!(sink.events().is_none(), "the receiver is handed out once");
        sink.open(want(44_100, 2, 24)).unwrap();
        assert_eq!(sink.write(&[1, 2, 3, 4]).unwrap(), 2);
        s.writes.lock().unwrap().push_back(Err(-ENODEV));
        assert!(matches!(sink.write(&[1, 2]), Err(SinkError::Invalidated)));
        assert_eq!(events.try_recv(), Ok(DeviceEvent::Invalidated));
    }

    #[test]
    fn pause_uses_the_hardware_and_falls_back_to_drop_and_prepare_when_there_is_none() {
        for (no_hw, expect) in [
            (false, vec!["pause true", "pause false"]),
            (true, vec!["pause true", "drop", "prepare"]),
        ] {
            let s = Script {
                accept: vec![AlsaFormat::S32Le],
                no_hw_pause: no_hw,
                ..Script::default()
            };
            let mut sink = sink(&s, &FakeRelease::default());
            sink.open(want(44_100, 2, 24)).unwrap();
            s.log.lock().unwrap().clear();
            sink.pause();
            sink.pause(); // a second one does nothing
            sink.resume();
            assert_eq!(s.log.lock().unwrap().clone(), expect, "no_hw={no_hw}");
        }
    }

    #[test]
    fn the_listed_devices_are_every_playback_one_named_by_card_id() {
        let cards = vec![(3, "DAC".to_owned())];
        let pcm = "03-00: USB Audio : USB Audio : capture 1\n\
                   03-02: S/PDIF : USB Audio #2 : playback 1 : capture 1\n\
                   01-00: Gone : Gone : playback 1\n";
        assert_eq!(
            devices_in(&cards, pcm),
            vec![("hw:CARD=DAC,DEV=2".to_owned(), "DAC \u{b7} S/PDIF (2)".to_owned())]
        );
        assert_eq!(card_number("hw:CARD=DAC,DEV=2", &cards), Some(3));
        assert_eq!(stable_name("hw:3,2", &cards).as_deref(), Some("hw:CARD=DAC,DEV=2"));
        for other in ["hw:1,0", "hw:CARD=DAC,DEV=2", "pipewire:NODE=\"x\""] {
            assert_eq!(stable_name(other, &cards), None, "{other}");
        }
    }

    #[test]
    fn flush_drops_and_prepares_drain_plays_out_and_delay_is_read_from_the_device() {
        let s = Script {
            accept: vec![AlsaFormat::S32Le],
            ..Script::default()
        };
        let mut sink = sink(&s, &FakeRelease::default());
        assert_eq!(sink.delay_frames(), 0, "closed");
        sink.open(want(44_100, 2, 24)).unwrap();
        assert_eq!(sink.delay_frames(), 480);
        s.log.lock().unwrap().clear();
        sink.flush();
        sink.drain();
        assert_eq!(s.log.lock().unwrap().clone(), ["drop", "prepare", "drain"]);
    }

    #[test]
    fn cards_and_device_names_are_read_the_way_proc_asound_writes_them() {
        let text = " 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n                      HDA Intel PCH at 0x1\n 2 [DAC            ]: USB-Audio - USB DAC\n";
        let cards = parse_cards(text);
        assert_eq!(cards, vec![(0, "PCH".to_owned()), (2, "DAC".to_owned())]);
        assert_eq!(card_number("hw:2,0", &cards), Some(2));
        assert_eq!(card_number("hw:CARD=DAC,DEV=0", &cards), Some(2));
        assert_eq!(card_number("hw:DAC", &cards), Some(2));
        assert_eq!(card_number("plughw:2,0", &cards), None);
        assert_eq!(card_number("hw:CARD=Nope,DEV=0", &cards), None);
    }

    #[test]
    fn packing_matches_each_alsa_format() {
        let mut out = Vec::new();
        let samples = [0x1234_5600, -0x0100_0000];
        pack(AlsaFormat::S32Le, &samples, &mut out);
        assert_eq!(out, [0x00, 0x56, 0x34, 0x12, 0x00, 0x00, 0x00, 0xff]);
        pack(AlsaFormat::S243Le, &samples, &mut out);
        assert_eq!(out, [0x56, 0x34, 0x12, 0x00, 0x00, 0xff]);
        pack(AlsaFormat::S16Le, &samples, &mut out);
        assert_eq!(out, [0x34, 0x12, 0x00, 0xff]);
        pack(AlsaFormat::S24Le, &samples, &mut out);
        assert_eq!(out, [0x56, 0x34, 0x12, 0x00, 0x00, 0x00, 0xff, 0xff]);
    }

    /// The public constructors over the real libasound, played only into ALSA's "null" PCM.
    #[test]
    fn a_shared_sink_on_the_null_pcm_plays_and_the_constructors_choose_their_device() {
        if LibAsound::load().is_err() {
            eprintln!("skipped: no libasound");
            return;
        }
        let named = AlsaConfig {
            device: Some("null".into()),
        };
        assert_eq!(AlsaSink::system(named.clone(), false).unwrap().device(), "null");
        assert!(!AlsaSink::system(named.clone(), true).unwrap().device().is_empty());
        let shared = std::env::var("ADAM_ALSA_SHARED_DEVICE").unwrap_or_else(|_| "default".into());
        assert!(!AlsaSink::system_shared().unwrap().device().is_empty());
        let lossy = AlsaSink::system_lossy(named.clone(), false).unwrap();
        assert!(lossy.device() == "null" || lossy.device() == shared);
        if std::env::var_os("ADAM_ALSA_DEVICE").is_none() {
            let unnamed = AlsaSink::system_lossy(AlsaConfig { device: None }, false).unwrap();
            assert_eq!(unnamed.device(), shared, "no chosen card: the shared output");
        }
        let both = AlsaSink::system(named, false).unwrap().or_shared().unwrap();
        assert_eq!(both.device(), "null");
        let _ = (default_device(), playback_devices());

        let mut s = AlsaSink::shared_on("null".into()).unwrap();
        let want = StreamFormat {
            rate: 48_000,
            channels: 2,
            bits: 16,
            container: bad_apple_sink::Container::I16,
        };
        let Ok(_) = s.open(want) else {
            eprintln!("skipped: this ALSA has no null device");
            return;
        };
        assert!(s.write(&[0; 960]).unwrap() > 0);
        s.pause();
        s.resume();
        let _ = s.delay_frames();
        s.flush();
        s.drain();
        s.restore_pipewire();
        s.close();
        assert!(s.write(&[0; 4]).is_err());
    }
}
