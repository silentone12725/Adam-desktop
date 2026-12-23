//! Port of `engine/core/vlc`: libvlc wrapped to play one track at a time. It is used for lossless (ALAC) tracks the browser's
//! MSE cannot handle, and plays them straight from the engine's own bytes through libvlc's read and seek callbacks, with no
//! loopback HTTP in between.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bad_apple_vlc_sys::{Instance, Lib, MediaCallbacks, MediaPlayer, Opaque, State};

/// What libvlc plays from: engine memory or disk instead of a URL. `read` may block until data is available; `abort` must
/// unblock it so stopping the player can join libvlc's input thread. All methods take `&self` because `abort` runs while a
/// `read` is blocked on another thread.
pub trait Source: Send + Sync {
    /// Fills `buf`: the byte count, `Ok(0)` at the end of the data.
    fn read(&self, buf: &mut [u8]) -> io::Result<usize>;
    /// Repositions to `offset` from the start.
    fn seek(&self, offset: u64) -> io::Result<()>;
    /// The total size, or -1 when not yet known.
    fn size(&self) -> i64;
    fn abort(&self);
    fn close(&self);
    /// The committed file this source reads, when it is one (the exact EQ re-reads the file through FFmpeg).
    fn file_path(&self) -> Option<&std::path::Path> {
        None
    }
}

/// `callbackMedia`: owns a [`Source`] for the lifetime of one libvlc media.
pub struct CallbackMedia {
    src: Box<dyn Source>,
    /// Set when the source reported a clean end of data (all bytes delivered, no error) and cleared when libvlc seeks. A read
    /// that failed or was aborted never sets it, so it tells the real end of the data from a failure.
    eof: AtomicBool,
}

impl CallbackMedia {
    pub fn new(src: Box<dyn Source>) -> CallbackMedia {
        CallbackMedia {
            src,
            eof: AtomicBool::new(false),
        }
    }

    /// `read`: fills `p` for libvlc: the byte count, 0 at the end of the data, -1 on a read error.
    pub fn read(&self, p: &mut [u8]) -> isize {
        loop {
            match self.src.read(p) {
                Ok(0) if p.is_empty() => return 0,
                Ok(0) => {
                    self.eof.store(true, Ordering::SeqCst);
                    return 0;
                }
                Ok(n) => return n as isize,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return -1,
            }
        }
    }

    /// `seekTo`: repositions the source; 0 on success, -1 on failure. Any seek means libvlc is not at the end any more.
    pub fn seek_to(&self, offset: i64) -> i32 {
        self.eof.store(false, Ordering::SeqCst);
        match u64::try_from(offset).ok().map(|o| self.src.seek(o)) {
            Some(Ok(())) => 0,
            _ => -1,
        }
    }

    pub fn ended(&self) -> bool {
        self.eof.load(Ordering::SeqCst)
    }
}

impl MediaCallbacks for CallbackMedia {
    fn seek_to(&self, offset: i64) -> i32 {
        CallbackMedia::seek_to(self, offset)
    }

    fn size(&self) -> i64 {
        self.src.size()
    }

    fn read(&self, buf: &mut [u8]) -> isize {
        CallbackMedia::read(self, buf)
    }
}

/// The source libvlc is attached to, with the opaque pointer libvlc holds.
struct Attached {
    media: Arc<CallbackMedia>,
    opaque: Opaque,
}

impl Attached {
    fn new(src: Box<dyn Source>) -> Attached {
        let media = Arc::new(CallbackMedia::new(src));
        Attached {
            opaque: Opaque::new(media.clone()),
            media,
        }
    }

    /// `release`: only after libvlc has stopped using the media.
    fn release(self) {
        self.media.src.close();
        self.opaque.release();
    }
}

struct Inner {
    // The media player is declared first so it is released before the instance, as Go's Close does.
    mp: Option<MediaPlayer>,
    inst: Option<Instance>,
    volume: i32, // 0 to 200; default 100
    /// Incremented on each load; delayed seeks compare it to see that they went stale.
    load_gen: u64,
    /// Non-empty while a `load_source` media is attached.
    cur: Option<Attached>,
    /// What [`Player::load_list`] still has to play after the loaded one.
    next: std::collections::VecDeque<String>,
}

/// `Player`: a single-track libvlc player. Only one track plays at a time; a load replaces the current media. Safe for
/// concurrent use.
pub struct Player {
    inner: Arc<Mutex<Inner>>,
}

impl Player {
    /// `New`: a libvlc instance and media player. An error if libvlc cannot be initialised (a missing shared library).
    pub fn new() -> Result<Player, String> {
        Player::with_identity("Adam", "io.github.silentone12725.Adam")
    }

    pub fn with_identity(application_name: &str, application_id: &str) -> Result<Player, String> {
        let lib = Lib::load()?;
        let inst = lib
            .instance()
            .ok_or("vlc: libvlc_new failed — is libvlc.so.5 in LD_LIBRARY_PATH?")?;
        let mp = inst.media_player().ok_or("vlc: libvlc_media_player_new failed")?;
        // A stable audio identity lets the desktop mixer keep its per-app settings.
        inst.set_identity(application_name, "Adam/1.4.1", application_id, "1.4.1", "adam");
        Ok(Player::from_parts(Some(inst), Some(mp), 100))
    }

    fn from_parts(inst: Option<Instance>, mp: Option<MediaPlayer>, volume: i32) -> Player {
        Player {
            inner: Arc::new(Mutex::new(Inner {
                inst,
                mp,
                volume,
                load_gen: 0,
                cur: None,
                next: Default::default(),
            })),
        }
    }

    /// A player with no libvlc behind it, as `Close` leaves one (and as Go's tests build `&Player{}`).
    pub fn closed(volume: i32) -> Player {
        Player::from_parts(None, None, volume)
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `Load`: stops any current playback and starts playing `url` from the beginning.
    pub fn load(&self, url: &str) -> Result<(), String> {
        let mut g = self.lock();
        let (Some(inst), Some(_)) = (&g.inst, &g.mp) else {
            return Err("vlc: player closed".into());
        };
        let media = inst
            .media_new_location(url)
            .ok_or_else(|| format!("vlc: libvlc_media_new_location failed for {url}"))?;
        g.detach();
        g.mp.as_ref().expect("checked").set_media(Some(&media));
        g.play()
    }

    /// Plays `urls` one after another (a broadcaster's playlist: jingle, announcements, then the stream and its
    /// backups), moving on when one ends or cannot be played. Another load or a stop ends the list.
    pub fn load_list(&self, urls: Vec<String>) -> Result<(), String> {
        let mut urls = std::collections::VecDeque::from(urls);
        let first = urls.pop_front().ok_or("vlc: nothing to play")?;
        self.load(&first)?;
        let my_gen = {
            let mut g = self.lock();
            g.next = urls;
            g.load_gen
        };
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(100));
                let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                if g.load_gen != my_gen || g.next.is_empty() {
                    return;
                }
                if !g.mp.as_ref().is_some_and(|mp| matches!(mp.state().name(), "ended" | "error")) {
                    continue;
                }
                let url = g.next.pop_front().expect("not empty");
                eprintln!("[vlc] playlist: next entry ({} after it)", g.next.len());
                if let (Some(inst), Some(mp)) = (&g.inst, &g.mp)
                    && let Some(media) = inst.media_new_location(&url)
                {
                    mp.set_media(Some(&media));
                    mp.play();
                }
            }
        });
        Ok(())
    }

    /// `LoadSource`: stops any current playback and plays `src` through libvlc's read and seek callbacks. The player takes
    /// ownership of `src` and closes it when the media is replaced, stopped or the player is closed.
    pub fn load_source(&self, src: Box<dyn Source>) -> Result<(), String> {
        let mut g = self.lock();
        if g.mp.is_none() {
            src.abort();
            src.close();
            return Err("vlc: player closed".into());
        }
        g.detach();
        let att = Attached::new(src);
        let Some(media) = g.inst.as_ref().and_then(|i| i.media_new_callbacks(&att.opaque)) else {
            att.release();
            return Err("vlc: libvlc_media_new_callbacks failed".into());
        };
        g.mp.as_ref().expect("checked").set_media(Some(&media));
        drop(media); // libvlc holds its own reference
        g.cur = Some(att);
        g.play()
    }

    /// `Volume`: the live mixer state rather than the last slider request, and whether it is muted.
    pub fn volume(&self) -> (i32, bool) {
        let g = self.lock();
        let Some(mp) = &g.mp else { return (g.volume, false) };
        let v = mp.volume();
        (if v < 0 { g.volume } else { v }, mp.muted())
    }

    /// `SetTime`: seeks within the loaded media to `pos_ms`. While libvlc is playing or paused the seek is applied now; while
    /// it is still opening (right after a load) it is applied once it gets there, within 10 s, unless the track changed.
    pub fn set_time(&self, pos_ms: i64) {
        if pos_ms < 0 {
            return;
        }
        let my_gen = {
            let g = self.lock();
            let Some(mp) = &g.mp else { return };
            if matches!(mp.state(), State::Playing | State::Paused) {
                mp.set_time(pos_ms);
                return;
            }
            g.load_gen
        };
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            // 10 s: throttled CPUs take longer to open the stream.
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
                let g = inner.lock().unwrap_or_else(|e| e.into_inner());
                if g.load_gen != my_gen {
                    return; // the track changed or the player closed: drop the seek
                }
                let Some(mp) = &g.mp else { return };
                if matches!(mp.state(), State::Playing | State::Paused) {
                    mp.set_time(pos_ms);
                    return;
                }
            }
        });
    }

    /// `Time`: the position and length in milliseconds and a short state name.
    pub fn time(&self) -> (i64, i64, &'static str) {
        let g = self.lock();
        match &g.mp {
            None => (0, 0, "stopped"),
            Some(mp) => {
                let state = mp.state().name();
                // Between two entries of a list it has not ended.
                let between = !g.next.is_empty() && matches!(state, "ended" | "error");
                (mp.time(), mp.length(), if between { "opening" } else { state })
            }
        }
    }

    /// `AudioStats`: the decoded, played and lost audio blocks libvlc counted for the loaded media. The played count
    /// stands still while the clock runs when the decoder is fed noise, which is how silent playback is told from
    /// real playback. `None` with nothing loaded.
    pub fn audio_stats(&self) -> Option<(i64, i64, i64)> {
        let g = self.lock();
        g.mp.as_ref()?.audio_stats().map(|s| (s.decoded, s.played, s.lost))
    }

    /// `SourceEnded`: whether the attached source delivered all its data and ended cleanly, as opposed to failing or being
    /// aborted. libvlc reaching its end while this is false means the read failed, not that the track ended.
    pub fn source_ended(&self) -> bool {
        self.lock().cur.as_ref().is_some_and(|a| a.media.ended())
    }

    pub fn pause(&self) {
        if let Some(mp) = &self.lock().mp {
            mp.set_pause(true);
        }
    }

    pub fn resume(&self) {
        if let Some(mp) = &self.lock().mp {
            mp.set_pause(false);
        }
    }

    /// `SetVolume`: 0 to 200 (100 is 100%), clamped, and remembered without a player.
    pub fn set_volume(&self, vol: i32) {
        let vol = vol.clamp(0, 200);
        let mut g = self.lock();
        g.volume = vol;
        if let Some(mp) = &g.mp {
            mp.set_muted(false);
            mp.set_volume(vol);
        }
    }

    /// Sets libvlc's equalizer (see `MediaPlayer::set_equalizer`); `None` removes it. It stays on the player across loads.
    pub fn set_equalizer(&self, eq: Option<(f32, [f32; 10])>) {
        if let Some(mp) = &self.lock().mp {
            mp.set_equalizer(eq);
        }
    }

    /// `Stop`: halts playback at once without releasing the player, which stays usable for another load.
    pub fn stop(&self) {
        let mut g = self.lock();
        if g.mp.is_some() {
            g.detach();
            g.mp.as_ref().expect("checked").stop();
            g.next.clear();
            g.load_gen += 1; // cancels delayed seeks even if no new track follows
        }
    }

    /// `Close`: releases all libvlc resources. Closing twice is harmless.
    pub fn close(&self) {
        let mut g = self.lock();
        g.load_gen += 1; // delayed seeks see a stale generation and never touch the released player
        if g.mp.is_some() {
            g.detach();
            g.mp.as_ref().expect("checked").stop();
            g.mp = None; // released
        }
        g.inst = None;
    }

    /// Attaches a source without a player (tests of `source_ended`).
    #[doc(hidden)]
    pub fn attach_for_test(&self, media: &Arc<CallbackMedia>) {
        let mut g = self.lock();
        g.cur = Some(Attached {
            media: media.clone(),
            opaque: Opaque::new(media.clone()),
        });
    }

    /// Detaches what `attach_for_test` attached, without closing the source.
    #[doc(hidden)]
    pub fn detach_for_test(&self) {
        if let Some(a) = self.lock().cur.take() {
            a.opaque.release();
        }
    }
}

impl Inner {
    /// `detachLocked`: stops playback and frees the current callback source. `abort` runs first so a read blocked on an
    /// in-progress download returns and stopping can join libvlc's input thread; the media is detached so nothing can call
    /// back into a released source.
    fn detach(&mut self) {
        let Some(att) = self.cur.take() else { return };
        att.media.src.abort();
        if let Some(mp) = &self.mp {
            mp.stop();
            mp.set_media(None);
        }
        att.release();
    }

    fn play(&mut self) -> Result<(), String> {
        self.load_gen += 1;
        self.next.clear();
        let ret = self.mp.as_ref().expect("checked").play();
        if ret != 0 {
            return Err(format!("vlc: play failed (ret {ret})"));
        }
        // Volume and mute belong to the existing player and the desktop mixer: re-applying them on every track overwrote
        // external mixer changes.
        Ok(())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests;
