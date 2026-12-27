//! libasound, loaded at run time. The only unsafe code of this crate.
//!
//! Every function used is declared here with its C signature (`alsa/pcm.h`); the library is opened with `dlopen` so the
//! engine starts, and the rest of the crate builds, on a machine without ALSA.

use std::ffi::{CString, c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::sync::Arc;

use crate::pcm::{AlsaFormat, Granted, HwRequest, Pcm, PcmOpener};

const SND_PCM_STREAM_PLAYBACK: c_int = 0;
const SND_PCM_ACCESS_RW_INTERLEAVED: c_int = 3;

type Handle = *mut c_void;

struct Fns {
    open: unsafe extern "C" fn(*mut Handle, *const c_char, c_int, c_int) -> c_int,
    close: unsafe extern "C" fn(Handle) -> c_int,
    hw_malloc: unsafe extern "C" fn(*mut Handle) -> c_int,
    hw_free: unsafe extern "C" fn(Handle),
    hw_any: unsafe extern "C" fn(Handle, Handle) -> c_int,
    set_resample: unsafe extern "C" fn(Handle, Handle, c_uint) -> c_int,
    set_access: unsafe extern "C" fn(Handle, Handle, c_int) -> c_int,
    set_format: unsafe extern "C" fn(Handle, Handle, c_int) -> c_int,
    set_channels: unsafe extern "C" fn(Handle, Handle, c_uint) -> c_int,
    set_rate: unsafe extern "C" fn(Handle, Handle, c_uint, c_int) -> c_int,
    set_buffer_time_near: unsafe extern "C" fn(Handle, Handle, *mut c_uint, *mut c_int) -> c_int,
    set_period_time_near: unsafe extern "C" fn(Handle, Handle, *mut c_uint, *mut c_int) -> c_int,
    hw_params: unsafe extern "C" fn(Handle, Handle) -> c_int,
    get_sbits: unsafe extern "C" fn(Handle) -> c_int,
    get_rate: unsafe extern "C" fn(Handle, *mut c_uint, *mut c_int) -> c_int,
    get_format: unsafe extern "C" fn(Handle, *mut c_int) -> c_int,
    get_channels: unsafe extern "C" fn(Handle, *mut c_uint) -> c_int,
    get_buffer_size: unsafe extern "C" fn(Handle, *mut c_ulong) -> c_int,
    get_period_size: unsafe extern "C" fn(Handle, *mut c_ulong, *mut c_int) -> c_int,
    writei: unsafe extern "C" fn(Handle, *const c_void, c_ulong) -> c_long,
    delay: unsafe extern "C" fn(Handle, *mut c_long) -> c_int,
    pause: unsafe extern "C" fn(Handle, c_int) -> c_int,
    drop_: unsafe extern "C" fn(Handle) -> c_int,
    drain: unsafe extern "C" fn(Handle) -> c_int,
    prepare: unsafe extern "C" fn(Handle) -> c_int,
    recover: unsafe extern "C" fn(Handle, c_int, c_int) -> c_int,
}

/// libasound, loaded. Kept loaded for the life of the process.
pub struct LibAsound {
    f: Fns,
    _lib: std::mem::ManuallyDrop<libloading::Library>,
}

// The entry points are plain C functions; each PCM handle is used by one thread at a time (see `RealPcm`).
unsafe impl Send for LibAsound {}
unsafe impl Sync for LibAsound {}

impl LibAsound {
    /// Loads `libasound.so.2`.
    pub fn load() -> Result<Arc<LibAsound>, String> {
        // SAFETY: loading a shared library runs its initialisers; libasound's are the ones every audio program accepts.
        let lib = unsafe { libloading::Library::new("libasound.so.2") }
            .map_err(|e| format!("alsa: libasound.so.2 not found: {e}"))?;
        macro_rules! sym {
            ($name:literal) => {{
                // SAFETY: the declared type is the C signature in alsa/pcm.h.
                *unsafe { lib.get($name) }.map_err(|e| format!("alsa: {}: {e}", String::from_utf8_lossy($name)))?
            }};
        }
        let f = Fns {
            open: sym!(b"snd_pcm_open\0"),
            close: sym!(b"snd_pcm_close\0"),
            hw_malloc: sym!(b"snd_pcm_hw_params_malloc\0"),
            hw_free: sym!(b"snd_pcm_hw_params_free\0"),
            hw_any: sym!(b"snd_pcm_hw_params_any\0"),
            set_resample: sym!(b"snd_pcm_hw_params_set_rate_resample\0"),
            set_access: sym!(b"snd_pcm_hw_params_set_access\0"),
            set_format: sym!(b"snd_pcm_hw_params_set_format\0"),
            set_channels: sym!(b"snd_pcm_hw_params_set_channels\0"),
            set_rate: sym!(b"snd_pcm_hw_params_set_rate\0"),
            set_buffer_time_near: sym!(b"snd_pcm_hw_params_set_buffer_time_near\0"),
            set_period_time_near: sym!(b"snd_pcm_hw_params_set_period_time_near\0"),
            hw_params: sym!(b"snd_pcm_hw_params\0"),
            get_sbits: sym!(b"snd_pcm_hw_params_get_sbits\0"),
            get_rate: sym!(b"snd_pcm_hw_params_get_rate\0"),
            get_format: sym!(b"snd_pcm_hw_params_get_format\0"),
            get_channels: sym!(b"snd_pcm_hw_params_get_channels\0"),
            get_buffer_size: sym!(b"snd_pcm_hw_params_get_buffer_size\0"),
            get_period_size: sym!(b"snd_pcm_hw_params_get_period_size\0"),
            writei: sym!(b"snd_pcm_writei\0"),
            delay: sym!(b"snd_pcm_delay\0"),
            pause: sym!(b"snd_pcm_pause\0"),
            drop_: sym!(b"snd_pcm_drop\0"),
            drain: sym!(b"snd_pcm_drain\0"),
            prepare: sym!(b"snd_pcm_prepare\0"),
            recover: sym!(b"snd_pcm_recover\0"),
        };
        Ok(Arc::new(LibAsound {
            f,
            _lib: std::mem::ManuallyDrop::new(lib),
        }))
    }
}

/// `Err(-errno)` for a negative return.
fn check(rc: c_int) -> Result<(), i32> {
    if rc < 0 { Err(rc) } else { Ok(()) }
}

/// Opens real devices.
pub struct AlsaOpener {
    lib: Arc<LibAsound>,
}

impl AlsaOpener {
    pub fn new(lib: Arc<LibAsound>) -> Self {
        AlsaOpener { lib }
    }

    /// The hardware parameters of `req`, read back after they were applied.
    // `c_ulong` is 64 bits here and 32 on other targets: the conversions are for those.
    #[allow(clippy::useless_conversion)]
    fn setup(&self, pcm: Handle, req: &HwRequest) -> Result<Granted, i32> {
        let f = &self.lib.f;
        let mut hw: Handle = std::ptr::null_mut();
        // SAFETY: an out pointer for the allocation.
        check(unsafe { (f.hw_malloc)(&mut hw) })?;
        let result = (|| {
            // SAFETY (the whole block): `pcm` is an open device and `hw` a parameter block from `hw_malloc`, both alive
            // until the end of this closure; every out pointer is a local of the right type.
            unsafe {
                check((f.hw_any)(pcm, hw))?;
                // The device's own rate or nothing: no resampling in the library.
                check((f.set_resample)(pcm, hw, c_uint::from(req.resample)))?;
                check((f.set_access)(pcm, hw, SND_PCM_ACCESS_RW_INTERLEAVED))?;
                check((f.set_format)(pcm, hw, req.format.code()))?;
                check((f.set_channels)(pcm, hw, c_uint::from(req.channels)))?;
                check((f.set_rate)(pcm, hw, req.rate, 0))?; // exact: dir 0
                let (mut buffer_us, mut period_us, mut dir) = (req.buffer_us, req.period_us, 0);
                check((f.set_buffer_time_near)(pcm, hw, &mut buffer_us, &mut dir))?;
                check((f.set_period_time_near)(pcm, hw, &mut period_us, &mut dir))?;
                check((f.hw_params)(pcm, hw))?;
                let (mut rate, mut channels, mut format) = (0, 0, 0);
                let (mut buffer, mut period) = (0, 0);
                check((f.get_rate)(hw, &mut rate, &mut dir))?;
                check((f.get_channels)(hw, &mut channels))?;
                check((f.get_format)(hw, &mut format))?;
                check((f.get_buffer_size)(hw, &mut buffer))?;
                check((f.get_period_size)(hw, &mut period, &mut dir))?;
                Ok(Granted {
                    rate,
                    significant_bits: u8::try_from((f.get_sbits)(hw)).ok().filter(|&bits| bits > 0),
                    channels: u16::try_from(channels).unwrap_or(u16::MAX),
                    // A format outside the four asked for cannot be the one granted: say so as unsupported.
                    format: AlsaFormat::from_code(format).ok_or(-crate::pcm::EINVAL)?,
                    buffer_frames: u64::from(buffer),
                    period_frames: u64::from(period),
                })
            }
        })();
        // SAFETY: `hw` came from `hw_malloc` and is freed once.
        unsafe { (f.hw_free)(hw) };
        result
    }
}

impl PcmOpener for AlsaOpener {
    fn open(&mut self, device: &str, req: &HwRequest) -> Result<(Box<dyn Pcm>, Granted), i32> {
        let name = CString::new(device).map_err(|_| -crate::pcm::EINVAL)?;
        let mut pcm: Handle = std::ptr::null_mut();
        // SAFETY: `name` is NUL terminated and outlives the call; `pcm` receives the handle.
        check(unsafe { (self.lib.f.open)(&mut pcm, name.as_ptr(), SND_PCM_STREAM_PLAYBACK, 0) })?;
        let real = RealPcm {
            lib: self.lib.clone(),
            pcm,
        };
        // On failure `real` is dropped here, which closes the device.
        let granted = self.setup(pcm, req)?;
        Ok((Box::new(real), granted))
    }
}

/// An open device. Closed on drop.
struct RealPcm {
    lib: Arc<LibAsound>,
    pcm: Handle,
}

// A handle is used by the one thread that owns the sink (the trait is `Send`, not `Sync`).
unsafe impl Send for RealPcm {}

impl Drop for RealPcm {
    fn drop(&mut self) {
        // SAFETY: the handle came from `snd_pcm_open` and is closed once.
        unsafe { (self.lib.f.close)(self.pcm) };
    }
}

impl Pcm for RealPcm {
    fn writei(&mut self, bytes: &[u8], frames: usize) -> Result<usize, i32> {
        // SAFETY: `bytes` holds at least `frames` frames of the negotiated format (the caller packs them), and the
        // device is open.
        let n = unsafe { (self.lib.f.writei)(self.pcm, bytes.as_ptr().cast(), frames as c_ulong) };
        #[allow(clippy::unnecessary_cast)] // c_long is 64 bits on Linux and 32 on Windows
        if n < 0 { Err(n as i32) } else { Ok(n as usize) }
    }

    fn delay(&self) -> Result<i64, i32> {
        let mut d: c_long = 0;
        // SAFETY: an out pointer for the delay.
        check(unsafe { (self.lib.f.delay)(self.pcm, &mut d) })?;
        Ok(d as i64)
    }

    fn pause(&mut self, on: bool) -> Result<(), i32> {
        // SAFETY: the device is open.
        check(unsafe { (self.lib.f.pause)(self.pcm, c_int::from(on)) })
    }

    fn drop_queued(&mut self) -> Result<(), i32> {
        // SAFETY: the device is open.
        check(unsafe { (self.lib.f.drop_)(self.pcm) })
    }

    fn prepare(&mut self) -> Result<(), i32> {
        // SAFETY: the device is open.
        check(unsafe { (self.lib.f.prepare)(self.pcm) })
    }

    fn drain(&mut self) -> Result<(), i32> {
        // SAFETY: the device is open.
        check(unsafe { (self.lib.f.drain)(self.pcm) })
    }

    fn recover(&mut self, err: i32) -> Result<(), i32> {
        // SAFETY: the device is open; `silent` 1 keeps libasound from printing.
        check(unsafe { (self.lib.f.recover)(self.pcm, err, 1) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real library loads and every function this crate calls is in it. Skipped where libasound is not installed.
    #[test]
    fn the_real_library_resolves_every_symbol() {
        match LibAsound::load() {
            Ok(_) => {}
            Err(e) if e.contains("not found") => eprintln!("skipped: {e}"),
            Err(e) => panic!("{e}"),
        }
    }

    /// Opening a device that does not exist is an error from libasound, mapped, not a crash.
    #[test]
    fn opening_a_missing_card_is_an_errno() {
        let Ok(lib) = LibAsound::load() else { return };
        let mut o = AlsaOpener::new(lib);
        let req = HwRequest {
            rate: 44_100,
            channels: 2,
            format: AlsaFormat::S32Le,
            buffer_us: 100_000,
            period_us: 25_000,
            resample: false,
        };
        let Err(e) = o.open("hw:99,0", &req) else {
            panic!("card 99 cannot exist")
        };
        assert!(e < 0, "{e}");
    }

    /// ALSA's "null" PCM is a plugin that swallows what it is given: no card is opened and nothing is heard.
    #[test]
    fn every_call_on_an_open_pcm_goes_through_libasound() {
        let Ok(lib) = LibAsound::load() else { return };
        let mut o = AlsaOpener::new(lib);
        let mut req = HwRequest {
            rate: 48_000,
            channels: 2,
            format: AlsaFormat::S32Le,
            buffer_us: 100_000,
            period_us: 25_000,
            resample: false,
        };
        let Ok((mut pcm, got)) = o.open("null", &req) else {
            eprintln!("skipped: this ALSA has no null device");
            return;
        };
        assert_eq!((got.rate, got.channels, got.format), (48_000, 2, AlsaFormat::S32Le));
        assert!(got.buffer_frames >= got.period_frames && got.period_frames > 0);
        pcm.prepare().unwrap();
        assert_eq!(pcm.writei(&[0; 80], 10), Ok(10));
        assert!(pcm.delay().unwrap_or(0) >= 0);
        let _ = pcm.pause(true); // the plugin may not offer pause
        let _ = pcm.pause(false);
        pcm.drop_queued().unwrap();
        pcm.prepare().unwrap();
        pcm.drain().unwrap();
        // An underrun is recoverable; a bad argument is handed back.
        pcm.recover(-32).unwrap();
        assert!(pcm.recover(-22).is_err());
        req.channels = 0;
        assert!(
            o.open("null", &req).is_err_and(|e| e < 0),
            "setup fails and the device is closed again"
        );
        assert!(o.open("a\0b", &req).is_err());
    }
}
