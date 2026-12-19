//! FFI to libvlc, loaded at run time. Not being able to load it is the equivalent of Go's `!cgo` build: [`Lib::load`]
//! fails, the engine has no player and AAC and music videos, which play in the browser, are unaffected.
//!
//! This crate (with `drm-sys`) is where `unsafe` is allowed. Every raw pointer is owned by one of the handle types below,
//! and a handle is released exactly once by its `Drop`.

use std::ffi::{CString, c_char, c_int, c_void};
use std::sync::Arc;

type Handle = *mut c_void;

/// `libvlc_media_stats_t`, the field order of libvlc 3.
#[repr(C)]
#[derive(Default)]
struct MediaStats {
    read_bytes: c_int,
    input_bitrate: f32,
    demux_read_bytes: c_int,
    demux_bitrate: f32,
    demux_corrupted: c_int,
    demux_discontinuity: c_int,
    decoded_video: c_int,
    decoded_audio: c_int,
    displayed_pictures: c_int,
    lost_pictures: c_int,
    played_abuffers: c_int,
    lost_abuffers: c_int,
    sent_packets: c_int,
    sent_bytes: c_int,
    send_bitrate: f32,
}

/// What libvlc counts about the audio of the loaded media.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioStats {
    /// Audio blocks the decoder produced.
    pub decoded: i64,
    /// Audio blocks the output played. Flat while `decoded` rises means the sound is being thrown away.
    pub played: i64,
    pub lost: i64,
}

type OpenCb = unsafe extern "C" fn(*mut c_void, *mut *mut c_void, *mut u64) -> c_int;
type ReadCb = unsafe extern "C" fn(*mut c_void, *mut u8, usize) -> isize;
type SeekCb = unsafe extern "C" fn(*mut c_void, u64) -> c_int;
type CloseCb = unsafe extern "C" fn(*mut c_void);

/// The libvlc entry points the engine uses.
struct Symbols {
    new: unsafe extern "C" fn(c_int, *const *const c_char) -> Handle,
    release: unsafe extern "C" fn(Handle),
    set_user_agent: unsafe extern "C" fn(Handle, *const c_char, *const c_char),
    set_app_id: unsafe extern "C" fn(Handle, *const c_char, *const c_char, *const c_char),
    media_new_location: unsafe extern "C" fn(Handle, *const c_char) -> Handle,
    media_new_callbacks: unsafe extern "C" fn(Handle, OpenCb, ReadCb, SeekCb, CloseCb, *mut c_void) -> Handle,
    media_release: unsafe extern "C" fn(Handle),
    mp_new: unsafe extern "C" fn(Handle) -> Handle,
    mp_release: unsafe extern "C" fn(Handle),
    mp_set_media: unsafe extern "C" fn(Handle, Handle),
    mp_play: unsafe extern "C" fn(Handle) -> c_int,
    mp_stop: unsafe extern "C" fn(Handle),
    mp_set_pause: unsafe extern "C" fn(Handle, c_int),
    mp_get_state: unsafe extern "C" fn(Handle) -> c_int,
    mp_get_time: unsafe extern "C" fn(Handle) -> i64,
    mp_get_media: unsafe extern "C" fn(Handle) -> Handle,
    media_get_stats: unsafe extern "C" fn(Handle, *mut MediaStats) -> c_int,
    mp_set_time: unsafe extern "C" fn(Handle, i64),
    mp_get_length: unsafe extern "C" fn(Handle) -> i64,
    audio_get_volume: unsafe extern "C" fn(Handle) -> c_int,
    audio_set_volume: unsafe extern "C" fn(Handle, c_int) -> c_int,
    audio_get_mute: unsafe extern "C" fn(Handle) -> c_int,
    audio_set_mute: unsafe extern "C" fn(Handle, c_int),
    eq_new: unsafe extern "C" fn() -> Handle,
    eq_release: unsafe extern "C" fn(Handle),
    eq_set_preamp: unsafe extern "C" fn(Handle, f32) -> c_int,
    eq_set_amp_at_index: unsafe extern "C" fn(Handle, f32, u32) -> c_int,
    mp_set_equalizer: unsafe extern "C" fn(Handle, Handle) -> c_int,
}

/// The loaded library. Keep it alive for as long as any handle made from it.
pub struct Lib {
    sym: Symbols,
    /// Never unloaded: libvlc starts threads and registers exit handlers that must not outlive the code they point to (the
    /// DRM library is kept loaded for the same reason).
    _lib: std::mem::ManuallyDrop<libloading::Library>,
}

// The function pointers are plain `extern "C"` entry points; libvlc is thread-safe for what the engine does with it.
unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

/// `libvlc_state_t`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    NothingSpecial,
    Opening,
    Buffering,
    Playing,
    Paused,
    Stopped,
    Ended,
    Error,
    Unknown,
}

impl State {
    pub fn from_raw(v: i32) -> State {
        match v {
            0 => State::NothingSpecial,
            1 => State::Opening,
            2 => State::Buffering,
            3 => State::Playing,
            4 => State::Paused,
            5 => State::Stopped,
            6 => State::Ended,
            7 => State::Error,
            _ => State::Unknown,
        }
    }

    /// `vlcStateName`.
    pub fn name(self) -> &'static str {
        match self {
            State::NothingSpecial | State::Stopped => "stopped",
            State::Opening => "opening",
            State::Buffering => "buffering",
            State::Playing => "playing",
            State::Paused => "paused",
            State::Ended => "ended",
            State::Error => "error",
            State::Unknown => "unknown",
        }
    }
}

/// What libvlc calls back into for a media made with [`Instance::media_new_callbacks`].
pub trait MediaCallbacks: Send + Sync {
    /// Repositions to `offset`; 0 on success, -1 on failure.
    fn seek_to(&self, offset: i64) -> i32;
    /// The total size, or -1 when not yet known.
    fn size(&self) -> i64;
    /// Fills `buf`: the byte count, 0 at the end of the data, -1 on a read error.
    fn read(&self, buf: &mut [u8]) -> isize;
}

/// The opaque pointer libvlc hands back to the callbacks: a boxed `Arc<dyn MediaCallbacks>`. It is freed by [`Opaque::release`],
/// which must only be called after libvlc has stopped using the media.
pub struct Opaque(*mut Arc<dyn MediaCallbacks>);

unsafe impl Send for Opaque {}
unsafe impl Sync for Opaque {}

impl Opaque {
    pub fn new(cb: Arc<dyn MediaCallbacks>) -> Opaque {
        Opaque(Box::into_raw(Box::new(cb)))
    }

    /// Frees the box.
    pub fn release(self) {
        // SAFETY: made by Box::into_raw in `new`, and consumed here, so freed once.
        drop(unsafe { Box::from_raw(self.0) });
    }

    /// The same entry points libvlc is given, called directly (tests drive a source through them without a player).
    pub fn open(&self) -> (i32, u64) {
        let (mut data, mut size) = (std::ptr::null_mut(), 0u64);
        // SAFETY: self.0 is a live box; data and size are valid for writing.
        let r = unsafe { open_cb(self.0.cast(), &mut data, &mut size) };
        (r, size)
    }

    pub fn read(&self, buf: &mut [u8]) -> isize {
        // SAFETY: self.0 is a live box; buf is valid for buf.len() bytes.
        unsafe { read_cb(self.0.cast(), buf.as_mut_ptr(), buf.len()) }
    }

    pub fn seek(&self, offset: u64) -> i32 {
        // SAFETY: self.0 is a live box.
        unsafe { seek_cb(self.0.cast(), offset) }
    }

    pub fn close(&self) {
        // SAFETY: self.0 is a live box.
        unsafe { close_cb(self.0.cast()) }
    }
}

fn callbacks<'a>(opaque: *mut c_void) -> &'a dyn MediaCallbacks {
    // SAFETY: libvlc passes back the pointer given to media_new_callbacks, which is a live Box<Arc<dyn MediaCallbacks>>
    // until Opaque::release, and the player releases it only after libvlc is done with the media.
    unsafe { &**(opaque as *const Arc<dyn MediaCallbacks>) }
}

unsafe extern "C" fn open_cb(opaque: *mut c_void, datap: *mut *mut c_void, sizep: *mut u64) -> c_int {
    std::panic::catch_unwind(|| {
        let cb = callbacks(opaque);
        // SAFETY: libvlc passes valid out pointers.
        unsafe { *datap = opaque };
        if cb.seek_to(0) != 0 {
            return -1;
        }
        let n = cb.size();
        // SAFETY: as above.
        unsafe { *sizep = if n >= 0 { n as u64 } else { u64::MAX } };
        0
    })
    .unwrap_or(-1)
}

unsafe extern "C" fn read_cb(opaque: *mut c_void, buf: *mut u8, len: usize) -> isize {
    if len == 0 {
        return 0;
    }
    std::panic::catch_unwind(|| {
        // SAFETY: libvlc gives a buffer of len bytes.
        let p = unsafe { std::slice::from_raw_parts_mut(buf, len) };
        // A source that claims more than it was given would make libvlc read past its own buffer.
        let n = callbacks(opaque).read(p);
        if n > len as isize { -1 } else { n }
    })
    .unwrap_or(-1)
}

unsafe extern "C" fn seek_cb(opaque: *mut c_void, offset: u64) -> c_int {
    std::panic::catch_unwind(|| callbacks(opaque).seek_to(offset as i64)).unwrap_or(-1)
}

/// libvlc closing its handle does not release the source: the player owns it.
unsafe extern "C" fn close_cb(_: *mut c_void) {}

/// `libvlc_get_version`: "3.0.21 Vetinari" and the like.
fn version_of(lib: &libloading::Library) -> Option<String> {
    // SAFETY: the declared type is the C signature in libvlc's headers; the string is static and NUL-terminated.
    unsafe {
        let f: libloading::Symbol<unsafe extern "C" fn() -> *const std::ffi::c_char> =
            lib.get(b"libvlc_get_version\0").ok()?;
        let p = f();
        (!p.is_null()).then(|| std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned())
    }
}

impl Lib {
    /// Loads libvlc from the system.
    pub fn load() -> Result<Arc<Lib>, String> {
        let names: &[&str] = if cfg!(windows) {
            &["libvlc.dll"]
        } else if cfg!(target_os = "macos") {
            &["libvlc.dylib", "/Applications/VLC.app/Contents/MacOS/lib/libvlc.dylib"]
        } else {
            &["libvlc.so.5"] // VLC 3 only: the unversioned name can be VLC 4, whose calls take other arguments
        };
        let mut last = String::new();
        for n in names {
            // SAFETY: loading a shared library runs its initialisers; libvlc's are the ones every VLC user accepts.
            match unsafe { libloading::Library::new(n) } {
                Ok(lib) => {
                    if let Some(v) = version_of(&lib)
                        && !v.starts_with("3.")
                    {
                        return Err(format!("vlc: {n} is libvlc {v}; this engine drives libvlc 3"));
                    }
                    return Self::bind(lib);
                }
                Err(e) => last = e.to_string(),
            }
        }
        Err(format!("vlc: libvlc not found: {last}"))
    }

    fn bind(lib: libloading::Library) -> Result<Arc<Lib>, String> {
        macro_rules! sym {
            ($name:literal) => {{
                // SAFETY: the declared type is the C signature in libvlc's headers.
                *unsafe { lib.get($name) }.map_err(|e| format!("vlc: {}: {e}", String::from_utf8_lossy($name)))?
            }};
        }
        let sym = Symbols {
            new: sym!(b"libvlc_new"),
            release: sym!(b"libvlc_release"),
            set_user_agent: sym!(b"libvlc_set_user_agent"),
            set_app_id: sym!(b"libvlc_set_app_id"),
            media_new_location: sym!(b"libvlc_media_new_location"),
            media_new_callbacks: sym!(b"libvlc_media_new_callbacks"),
            media_release: sym!(b"libvlc_media_release"),
            mp_new: sym!(b"libvlc_media_player_new"),
            mp_release: sym!(b"libvlc_media_player_release"),
            mp_set_media: sym!(b"libvlc_media_player_set_media"),
            mp_play: sym!(b"libvlc_media_player_play"),
            mp_stop: sym!(b"libvlc_media_player_stop"),
            mp_set_pause: sym!(b"libvlc_media_player_set_pause"),
            mp_get_state: sym!(b"libvlc_media_player_get_state"),
            mp_get_time: sym!(b"libvlc_media_player_get_time"),
            mp_get_media: sym!(b"libvlc_media_player_get_media"),
            media_get_stats: sym!(b"libvlc_media_get_stats"),
            mp_set_time: sym!(b"libvlc_media_player_set_time"),
            mp_get_length: sym!(b"libvlc_media_player_get_length"),
            audio_get_volume: sym!(b"libvlc_audio_get_volume"),
            audio_set_volume: sym!(b"libvlc_audio_set_volume"),
            audio_get_mute: sym!(b"libvlc_audio_get_mute"),
            audio_set_mute: sym!(b"libvlc_audio_set_mute"),
            eq_new: sym!(b"libvlc_audio_equalizer_new"),
            eq_release: sym!(b"libvlc_audio_equalizer_release"),
            eq_set_preamp: sym!(b"libvlc_audio_equalizer_set_preamp"),
            eq_set_amp_at_index: sym!(b"libvlc_audio_equalizer_set_amp_at_index"),
            mp_set_equalizer: sym!(b"libvlc_media_player_set_equalizer"),
        };
        Ok(Arc::new(Lib {
            sym,
            _lib: std::mem::ManuallyDrop::new(lib),
        }))
    }

    /// `libvlc_new(0, nil)`.
    pub fn instance(self: &Arc<Self>) -> Option<Instance> {
        // SAFETY: no arguments.
        let p = unsafe { (self.sym.new)(0, std::ptr::null()) };
        (!p.is_null()).then(|| Instance {
            lib: self.clone(),
            ptr: p,
        })
    }
}

/// A `libvlc_instance_t`.
pub struct Instance {
    lib: Arc<Lib>,
    ptr: Handle,
}

unsafe impl Send for Instance {}
unsafe impl Sync for Instance {}

fn c(s: &str) -> CString {
    CString::new(s.replace('\0', "")).expect("no NUL left")
}

impl Instance {
    /// `libvlc_set_user_agent` and `libvlc_set_app_id`: a stable audio identity lets the desktop mixer keep its per-app settings.
    pub fn set_identity(&self, name: &str, agent: &str, app_id: &str, version: &str, icon: &str) {
        let (name, agent, app_id, version, icon) = (c(name), c(agent), c(app_id), c(version), c(icon));
        // SAFETY: valid instance and NUL-terminated strings that libvlc copies.
        unsafe {
            (self.lib.sym.set_user_agent)(self.ptr, name.as_ptr(), agent.as_ptr());
            (self.lib.sym.set_app_id)(self.ptr, app_id.as_ptr(), version.as_ptr(), icon.as_ptr());
        }
    }

    pub fn media_player(&self) -> Option<MediaPlayer> {
        // SAFETY: valid instance.
        let p = unsafe { (self.lib.sym.mp_new)(self.ptr) };
        (!p.is_null()).then(|| MediaPlayer {
            lib: self.lib.clone(),
            ptr: p,
        })
    }

    /// `libvlc_media_new_location`.
    pub fn media_new_location(&self, url: &str) -> Option<Media> {
        let u = c(url);
        // SAFETY: valid instance and string.
        let p = unsafe { (self.lib.sym.media_new_location)(self.ptr, u.as_ptr()) };
        (!p.is_null()).then(|| Media {
            lib: self.lib.clone(),
            ptr: p,
        })
    }

    /// `libvlc_media_new_callbacks`: libvlc reads through `opaque`'s callbacks.
    pub fn media_new_callbacks(&self, opaque: &Opaque) -> Option<Media> {
        // SAFETY: opaque outlives the media (the player releases it only after detaching the media).
        let p = unsafe {
            (self.lib.sym.media_new_callbacks)(self.ptr, open_cb, read_cb, seek_cb, close_cb, opaque.0.cast())
        };
        (!p.is_null()).then(|| Media {
            lib: self.lib.clone(),
            ptr: p,
        })
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: released once.
        unsafe { (self.lib.sym.release)(self.ptr) }
    }
}

/// A `libvlc_media_t` reference.
pub struct Media {
    lib: Arc<Lib>,
    ptr: Handle,
}

unsafe impl Send for Media {}

impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: released once.
        unsafe { (self.lib.sym.media_release)(self.ptr) }
    }
}

/// A `libvlc_media_player_t`.
pub struct MediaPlayer {
    lib: Arc<Lib>,
    ptr: Handle,
}

unsafe impl Send for MediaPlayer {}
unsafe impl Sync for MediaPlayer {}

impl MediaPlayer {
    pub fn set_media(&self, m: Option<&Media>) {
        // SAFETY: valid player; the media is retained by libvlc.
        unsafe { (self.lib.sym.mp_set_media)(self.ptr, m.map_or(std::ptr::null_mut(), |m| m.ptr)) }
    }

    pub fn play(&self) -> i32 {
        // SAFETY: valid player.
        unsafe { (self.lib.sym.mp_play)(self.ptr) }
    }

    pub fn stop(&self) {
        // SAFETY: valid player.
        unsafe { (self.lib.sym.mp_stop)(self.ptr) }
    }

    pub fn set_pause(&self, pause: bool) {
        // SAFETY: valid player.
        unsafe { (self.lib.sym.mp_set_pause)(self.ptr, c_int::from(pause)) }
    }

    pub fn state(&self) -> State {
        // SAFETY: valid player.
        State::from_raw(unsafe { (self.lib.sym.mp_get_state)(self.ptr) })
    }

    pub fn time(&self) -> i64 {
        // SAFETY: valid player.
        unsafe { (self.lib.sym.mp_get_time)(self.ptr) }
    }

    /// The decoded, played and lost audio block counts of the loaded media, or `None` with no media or no stats.
    pub fn audio_stats(&self) -> Option<AudioStats> {
        // SAFETY: valid player; the media is released after use, as `get_media` hands out a reference.
        unsafe {
            let media = (self.lib.sym.mp_get_media)(self.ptr);
            if media.is_null() {
                return None;
            }
            let mut st = MediaStats::default();
            let ok = (self.lib.sym.media_get_stats)(media, &mut st);
            (self.lib.sym.media_release)(media);
            (ok != 0).then_some(AudioStats {
                decoded: i64::from(st.decoded_audio),
                played: i64::from(st.played_abuffers),
                lost: i64::from(st.lost_abuffers),
            })
        }
    }

    pub fn set_time(&self, ms: i64) {
        // SAFETY: valid player.
        unsafe { (self.lib.sym.mp_set_time)(self.ptr, ms) }
    }

    pub fn length(&self) -> i64 {
        // SAFETY: valid player.
        unsafe { (self.lib.sym.mp_get_length)(self.ptr) }
    }

    pub fn volume(&self) -> i32 {
        // SAFETY: valid player.
        unsafe { (self.lib.sym.audio_get_volume)(self.ptr) }
    }

    pub fn set_volume(&self, v: i32) {
        // SAFETY: valid player.
        unsafe { (self.lib.sym.audio_set_volume)(self.ptr, v) };
    }

    /// Sets libvlc's ten-band equalizer (preamp and band gains in dB), or removes it with `None`. libvlc copies the
    /// equalizer into the player, so ours is released at once.
    pub fn set_equalizer(&self, eq: Option<(f32, [f32; 10])>) {
        let s = &self.lib.sym;
        // SAFETY: valid player; the equalizer is made, filled, handed over and released here, on one thread.
        unsafe {
            let Some((pre, amps)) = eq else {
                (s.mp_set_equalizer)(self.ptr, std::ptr::null_mut());
                return;
            };
            let h = (s.eq_new)();
            if h.is_null() {
                return;
            }
            (s.eq_set_preamp)(h, pre);
            for (i, a) in amps.iter().enumerate() {
                (s.eq_set_amp_at_index)(h, *a, i as u32);
            }
            (s.mp_set_equalizer)(self.ptr, h);
            (s.eq_release)(h);
        }
    }

    pub fn muted(&self) -> bool {
        // SAFETY: valid player.
        unsafe { (self.lib.sym.audio_get_mute)(self.ptr) == 1 }
    }

    pub fn set_muted(&self, m: bool) {
        // SAFETY: valid player.
        unsafe { (self.lib.sym.audio_set_mute)(self.ptr, c_int::from(m)) }
    }
}

impl Drop for MediaPlayer {
    fn drop(&mut self) {
        // SAFETY: released once.
        unsafe { (self.lib.sym.mp_release)(self.ptr) }
    }
}
