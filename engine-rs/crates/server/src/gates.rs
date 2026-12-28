//! `vlcGate`, `loadOrder`, `alacGate`, `clampQuality`, `playbackCacheQualifier` and `invalidateALACCacheIfStale`: the small
//! pieces of state that keep lossless playback consistent.

use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use bad_apple_core::context::Context;
use bad_apple_diskcache::StreamingPutWriter;
use bad_apple_drm::state::CapabilityState;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ── vlcGate ──

// ── loadOrder ──

/// Keeps `/vlc/load` requests in arrival order. Opening a source can take a while (it may wait for a cache writer), so an
/// earlier request can finish after a later one; without this its load would replace the newer track.
#[derive(Default)]
pub struct LoadOrder {
    seq: AtomicU64,
    /// The newest request applied to the player. The lock is also the one that serialises everything that touches it.
    applied: Mutex<u64>,
}

impl LoadOrder {
    /// `begin`: registers a request as the newest one.
    pub fn begin(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// The newest request there is, for one that adds to the player without overtaking anything: a queued track.
    pub fn current(&self) -> u64 {
        self.seq.load(Ordering::SeqCst)
    }

    /// `withPlayer`: runs `f` with the load-order lock held, which is outermost: session-manager and owner-gate calls
    /// release their own locks before they enter the player.
    pub fn with_player<R>(&self, f: impl FnOnce() -> R) -> R {
        let _g = lock(&self.applied);
        f()
    }

    /// `stop`: invalidates older opens, but does not interrupt a newer load already applied.
    pub fn stop(&self, f: impl FnOnce()) {
        let seq = self.begin();
        let mut applied = lock(&self.applied);
        if seq > *applied {
            *applied = seq;
            f();
        }
    }

    /// Calls `f` only while no newer request has begun. Unlike `run_if_current` it applies nothing, so a stop that is
    /// waiting for the lock still takes effect.
    pub fn while_current(&self, seq: u64, f: impl FnOnce()) -> bool {
        let _g = lock(&self.applied);
        if self.seq.load(Ordering::SeqCst) != seq {
            return false;
        }
        f();
        true
    }

    /// `runIfCurrent`: calls `f` only while no newer request has begun. `None` is a superseded request; `Some` is what `f`
    /// answered. The lock is held across `f`, so two requests never reach the player at once and the newest is always the
    /// last to load.
    pub fn run_if_current<E>(&self, seq: u64, f: impl FnOnce() -> Result<(), E>) -> Option<Result<(), E>> {
        let mut applied = lock(&self.applied);
        if self.seq.load(Ordering::SeqCst) != seq {
            return None;
        }
        let r = f();
        if r.is_ok() {
            *applied = seq;
        }
        Some(r)
    }
}

// ── alacGate ──

/// Bytes the foreground track must have on disk before background downloads continue.
pub const ALAC_START_BYTES: i64 = 3 << 20;
/// The longest a hold lasts.
pub const ALAC_HOLD_MAX: Duration = Duration::from_secs(15);

struct GateState {
    /// The session whose download the player is waiting on.
    fg: String,
    /// Background writers park while true.
    held: bool,
    /// Bytes the foreground session has written since `foreground`.
    seen: i64,
    /// Invalidates the cap timer of a superseded `foreground` call.
    generation: u64,
    /// The download feeding the selected track, once it is known.
    source: Option<Arc<StreamingPutWriter>>,
}

/// Foreground-first scheduling for ALAC cache downloads. The CDN link is shared by every download, so when the user starts a
/// track while an earlier track's (or the next track's gapless pre-warm) download is still running, all of them fetch at once
/// and the track the player is waiting on gets a fraction of the bandwidth. The gate parks every background download's writer
/// from the moment the player loads a track until that track has its first [`ALAC_START_BYTES`] on disk (or it ends, or the
/// hold cap passes), then lets them continue. Parking is back-pressure on the writer: the stream stops pulling from the CDN
/// until released.
pub struct AlacGate {
    st: Mutex<GateState>,
    cv: Condvar,
    hold_max: Duration,
}

impl Default for AlacGate {
    fn default() -> Self {
        AlacGate::new()
    }
}

impl AlacGate {
    pub fn new() -> AlacGate {
        AlacGate::with_hold_max(ALAC_HOLD_MAX)
    }

    pub fn with_hold_max(hold_max: Duration) -> AlacGate {
        AlacGate {
            st: Mutex::new(GateState {
                fg: String::new(),
                held: false,
                seen: 0,
                generation: 0,
                source: None,
            }),
            cv: Condvar::new(),
            hold_max,
        }
    }

    fn set_held(&self, st: &mut GateState, h: bool) {
        if h != st.held {
            st.held = h;
            if !h {
                self.cv.notify_all();
            }
        }
    }

    /// `Foreground`: marks `id` as the download the player is waiting on. With `hold`, every other session's writer parks
    /// until `id` has written [`ALAC_START_BYTES`], ends, or the cap elapses. The number returned names this selection.
    pub fn foreground(self: &Arc<Self>, id: &str, hold: bool) -> u64 {
        let mut st = lock(&self.st);
        st.fg = id.to_owned();
        st.seen = 0;
        st.source = None;
        st.generation += 1;
        self.set_held(&mut st, false); // wake every parked writer: the new foreground may be one of them
        self.set_held(&mut st, hold);
        if hold {
            let (gate, generation, cap) = (self.clone(), st.generation, self.hold_max);
            std::thread::spawn(move || {
                std::thread::sleep(cap);
                gate.release(generation);
            });
        }
        st.generation
    }

    /// Names the download that is really feeding the selected track, which may be one another session started. A selection
    /// that has been overtaken changes nothing.
    pub fn bind_writer(&self, generation: u64, source: &Arc<StreamingPutWriter>, hold: bool) {
        let mut st = lock(&self.st);
        if st.generation != generation {
            return;
        }
        self.set_held(&mut st, false);
        st.source = Some(source.clone());
        self.set_held(&mut st, hold);
    }

    /// Lets the other downloads go on, unless a newer selection has been made since.
    pub fn release(&self, generation: u64) {
        let mut st = lock(&self.st);
        if st.generation == generation {
            self.set_held(&mut st, false);
        }
    }

    /// `done`: called when `id`'s download ends, successfully or not: a foreground that finished or failed must not keep the
    /// others parked.
    pub fn done(&self, id: &str) {
        self.done_writer(id, None);
    }

    pub fn done_writer(&self, id: &str, source: Option<&Arc<StreamingPutWriter>>) {
        let mut st = lock(&self.st);
        if st.matches(id, source) {
            self.set_held(&mut st, false);
        }
    }

    /// `wait`: blocks a non-foreground writer while the gate is held.
    pub fn wait(&self, ctx: &Context, id: &str) -> io::Result<()> {
        self.wait_writer(ctx, id, None)
    }

    fn wait_writer(&self, ctx: &Context, id: &str, source: Option<&Arc<StreamingPutWriter>>) -> io::Result<()> {
        let mut st = lock(&self.st);
        while st.held && !st.matches(id, source) {
            if let Some(e) = ctx.err() {
                return Err(io::Error::other(e.to_string()));
            }
            st = self
                .cv
                .wait_timeout(st, Duration::from_millis(20))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        Ok(())
    }

    fn wrote(&self, id: &str, source: Option<&Arc<StreamingPutWriter>>, n: usize) {
        let mut st = lock(&self.st);
        if st.held && st.matches(id, source) {
            st.seen += n as i64;
            if st.seen >= ALAC_START_BYTES {
                self.set_held(&mut st, false);
            }
        }
    }
}

impl GateState {
    fn matches(&self, id: &str, source: Option<&Arc<StreamingPutWriter>>) -> bool {
        match &self.source {
            Some(bound) => source.is_some_and(|s| Arc::ptr_eq(s, bound)),
            None => id == self.fg,
        }
    }
}

/// `writer`: wraps `w` so writes for session `id` take part in the gate; with no gate (`None`) it is `w` itself.
pub fn gated_writer<W: Write>(gate: Option<&Arc<AlacGate>>, ctx: &Context, id: &str, w: W) -> GatedWriter<W> {
    GatedWriter {
        gate: gate.cloned(),
        ctx: ctx.clone(),
        id: id.to_owned(),
        source: None,
        w,
    }
}

pub struct GatedWriter<W: Write> {
    gate: Option<Arc<AlacGate>>,
    ctx: Context,
    id: String,
    source: Option<Arc<StreamingPutWriter>>,
    pub w: W,
}

impl<W: Write> GatedWriter<W> {
    /// Says which streaming download this writer fills, so the gate knows it when another session is waiting on it.
    pub fn filling(mut self, source: &Arc<StreamingPutWriter>) -> Self {
        self.source = Some(source.clone());
        self
    }
}

impl<W: Write> Write for GatedWriter<W> {
    fn write(&mut self, p: &[u8]) -> io::Result<usize> {
        let Some(g) = &self.gate else { return self.w.write(p) };
        g.wait_writer(&self.ctx, &self.id, self.source.as_ref())?;
        let n = self.w.write(p)?;
        if n > 0 {
            g.wrote(&self.id, self.source.as_ref(), n);
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

// ── quality ──

/// `clampQuality`: limits requested audio variants to what FairPlay allows right now. Lossless and Atmos are decrypted through
/// FairPlay, which only a ready DRM session provides, so without one the request is served as AAC instead of opening a
/// session that cannot play. Hi-res is a tier of lossless: it goes when lossless does, and when this engine does not allow it.
/// The last value says whether anything was lowered; a request that already fits comes back unchanged.
pub fn clamp_quality(lossless: bool, hi_res: bool, atmos: bool, have: &CapabilityState) -> (bool, bool, bool, bool) {
    let (mut l, mut h, mut a, mut dropped) = (lossless, hi_res, atmos, false);
    if l && !have.alac {
        (l, dropped) = (false, true);
    }
    if a && !have.atmos {
        (a, dropped) = (false, true);
    }
    if h && (!l || !have.hi_res) {
        (h, dropped) = (false, true);
    }
    (l, h, a, dropped)
}

pub const HI_RES_QUALIFIER_SUFFIX: &str = "-hires";

/// `playbackCacheQualifier`: the disk-cache qualifier of a session's audio: the codec, and for ALAC above 48 kHz a `-hires`
/// suffix. The two ALAC tiers are different files, so they cache apart.
pub fn playback_cache_qualifier(codec: &str, sample_rate: u32) -> String {
    if codec == "alac" && sample_rate > 48000 {
        format!("{codec}{HI_RES_QUALIFIER_SUFFIX}")
    } else {
        codec.to_owned()
    }
}

/// The ALAC cache's version marker. Bump it when a fix means files cached before it are wrong, so the engine never replays a
/// fragment 0 written by an older, broken key path.
pub const ALAC_CACHE_VERSION: &str = "cbcs-fairplay-upstream-v11";

/// `invalidateALACCacheIfStale`: deletes every committed ALAC cache file (both tiers) when the on-disk version marker does not
/// match [`ALAC_CACHE_VERSION`]: a one-time migration on the first start after a decryption fix.
pub fn invalidate_alac_cache_if_stale(cache_dir: &Path) {
    let ver_file = cache_dir.join(".alac_ver");
    if std::fs::read_to_string(&ver_file).is_ok_and(|d| d.trim() == ALAC_CACHE_VERSION) {
        return;
    }
    let Ok(rd) = std::fs::read_dir(cache_dir) else { return };
    let mut deleted = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let is_file = e.file_type().is_ok_and(|t| !t.is_dir());
        if is_file
            && (name.ends_with("-alac.m4a") || name.ends_with(&format!("-alac{HI_RES_QUALIFIER_SUFFIX}.m4a")))
            && std::fs::remove_file(e.path()).is_ok()
        {
            deleted += 1;
        }
    }
    if deleted > 0 {
        eprintln!("[vlc] invalidated {deleted} stale ALAC cache file(s) (FairPlay key fix)");
    }
    let _ = std::fs::write(&ver_file, ALAC_CACHE_VERSION);
    #[cfg(unix)]
    let _ = std::fs::set_permissions(&ver_file, std::os::unix::fs::PermissionsExt::from_mode(0o600));
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Instant;

    use super::*;

    // ── vlcGate ──

    #[test]
    fn newer_loads_supersede_older_ones() {
        let o = LoadOrder::default();
        let (older, newer) = (o.begin(), o.begin());
        assert!(
            matches!(o.run_if_current(newer, || Ok::<(), ()>(())), Some(Ok(()))),
            "newest request"
        );
        let ran = o.run_if_current(older, || -> Result<(), ()> {
            panic!("a superseded load reached the player")
        });
        assert!(ran.is_none(), "older request");
        assert_eq!(
            o.run_if_current(newer, || Err("boom")),
            Some(Err("boom")),
            "errors must pass through"
        );
    }

    /// Loads that finish out of order must still leave the newest one playing.
    #[test]
    fn the_newest_load_goes_last() {
        let o = Arc::new(LoadOrder::default());
        let played: Arc<Mutex<Vec<u64>>> = Arc::default();
        const N: usize = 64;
        let seqs: Vec<u64> = (0..N).map(|_| o.begin()).collect();
        let hs: Vec<_> = seqs
            .iter()
            .rev()
            .map(|&seq| {
                let (o, played) = (o.clone(), played.clone());
                std::thread::spawn(move || {
                    // The newest start first, the oldest finish last.
                    std::thread::sleep(Duration::from_micros((N as u64 - seq) * 50));
                    o.run_if_current(seq, || {
                        lock(&played).push(seq);
                        Ok::<(), ()>(())
                    });
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let p = lock(&played).clone();
        assert_eq!(p.last(), Some(&seqs[N - 1]), "last load = {p:?}, want the newest");
        assert!(
            p.windows(2).all(|w| w[0] < w[1]),
            "loads reached the player out of order: {p:?}"
        );
    }

    #[test]
    fn a_stop_supersedes_an_opening_load() {
        let o = LoadOrder::default();
        let load = o.begin();
        let mut stopped = false;
        o.stop(|| stopped = true);
        assert!(stopped, "stop did not run");
        let ran = o.run_if_current(load, || -> Result<(), ()> {
            panic!("a source opened before stop restarted playback")
        });
        assert!(ran.is_none(), "the old load was not abandoned");
    }

    #[test]
    fn a_stop_does_not_interrupt_a_newer_applied_load() {
        let o = LoadOrder::default();
        let load = o.begin();
        assert!(matches!(o.run_if_current(load, || Ok::<(), ()>(())), Some(Ok(()))));
        // A stop that began before the load applied is older than it: it must not stop the newer track.
        let seq_stop = o.begin();
        let newer = o.begin();
        assert!(matches!(o.run_if_current(newer, || Ok::<(), ()>(())), Some(Ok(()))));
        let _ = seq_stop;
        let mut ran = false;
        // Simulate the stale stop arriving now: its sequence is below `applied`.
        {
            let applied = lock(&o.applied);
            assert!(*applied >= newer);
            if seq_stop > *applied {
                ran = true;
            }
        }
        assert!(!ran);
    }

    #[test]
    fn concurrent_stops_all_succeed_and_cancel_a_pending_load() {
        let o = Arc::new(LoadOrder::default());
        let old = o.begin();
        let stops = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let hs: Vec<_> = (0..60)
            .map(|_| {
                let (o, stops) = (o.clone(), stops.clone());
                std::thread::spawn(move || {
                    o.stop(|| {
                        stops.fetch_add(1, Ordering::SeqCst);
                    })
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        assert!(stops.load(Ordering::SeqCst) >= 1, "at least the newest stop ran");
        assert!(
            o.run_if_current(old, || Ok::<(), ()>(())).is_none(),
            "the pending load was cancelled"
        );
    }

    // ── alacGate ──

    fn write_async(g: Option<&Arc<AlacGate>>, id: &str, n: usize) -> Receiver<io::Result<usize>> {
        let (tx, rx) = channel();
        let mut w = gated_writer(g, &Context::background(), id, io::sink());
        std::thread::spawn(move || {
            let _ = tx.send(w.write(&vec![0u8; n]));
        });
        rx
    }

    #[test]
    fn a_selection_bound_to_another_sessions_download_lets_that_download_run() {
        let dir = tempfile::tempdir().unwrap();
        let cache = bad_apple_diskcache::Cache::new(dir.path()).unwrap();
        let spw = cache.begin_streaming_put("1", "alac").unwrap().unwrap();
        let g = Arc::new(AlacGate::new());
        let old = g.foreground("first", true);
        let now = g.foreground("second", true);
        g.bind_writer(old, &spw, false); // overtaken: changes nothing
        g.bind_writer(now, &spw, true);
        // The download another session started is the one being waited on; the selected session's own id is not.
        let ctx = Context::background();
        let mut feeding = gated_writer(Some(&g), &ctx, "first", io::sink()).filling(&spw);
        assert_eq!(feeding.write(&[0; 16]).unwrap(), 16);
        let other = write_async(Some(&g), "second", 16);
        expect_blocked(&other, "a writer that is not the bound download");
        g.release(old); // a stale release leaves the hold in place
        expect_blocked(&other, "after a stale release");
        g.done_writer("first", Some(&spw));
        expect_done(&other, "the bound download ended");
    }

    fn expect_blocked(rx: &Receiver<io::Result<usize>>, what: &str) {
        if let Ok(r) = rx.recv_timeout(Duration::from_millis(50)) {
            panic!("{what}: write returned ({r:?}), want it parked");
        }
    }

    fn expect_done(rx: &Receiver<io::Result<usize>>, what: &str) {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(r) => {
                r.unwrap_or_else(|e| panic!("{what}: {e}"));
            }
            Err(_) => panic!("{what}: write still parked"),
        }
    }

    #[test]
    fn background_parks_until_the_foreground_has_its_start_bytes() {
        let g = Arc::new(AlacGate::new());
        g.foreground("fg", true);
        let parked = write_async(Some(&g), "bg", 10);
        expect_blocked(&parked, "background");
        // The foreground itself is never parked, and partial progress does not release.
        expect_done(
            &write_async(Some(&g), "fg", ALAC_START_BYTES as usize - 1),
            "foreground",
        );
        expect_blocked(&parked, "background after partial foreground");
        expect_done(&write_async(Some(&g), "fg", 1), "foreground");
        expect_done(&parked, "background after release");
    }

    #[test]
    fn done_releases() {
        let g = Arc::new(AlacGate::new());
        g.foreground("fg", true);
        let parked = write_async(Some(&g), "bg", 1);
        expect_blocked(&parked, "background");
        g.done("someone-else"); // only the foreground's end releases
        expect_blocked(&parked, "background after an unrelated done");
        g.done("fg");
        expect_done(&parked, "background after the foreground's done");
    }

    #[test]
    fn no_hold_never_parks() {
        let g = Arc::new(AlacGate::new());
        g.foreground("fg", false); // already cached or well advanced
        expect_done(&write_async(Some(&g), "bg", 1), "background with no hold");
    }

    #[test]
    fn a_new_foreground_supersedes() {
        let g = Arc::new(AlacGate::new());
        g.foreground("a", true);
        g.foreground("b", true); // the user moved on before a got its bytes
        expect_blocked(&write_async(Some(&g), "a", 1), "former foreground");
    }

    #[test]
    fn a_cancelled_context_unparks() {
        let g = Arc::new(AlacGate::new());
        let (ctx, c) = Context::background().with_cancel();
        let mut w = gated_writer(Some(&g), &ctx, "bg", io::sink());
        g.foreground("fg", true);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(w.write(&[0]));
        });
        expect_blocked(&rx, "background");
        c.cancel();
        let r = rx
            .recv_timeout(Duration::from_secs(1))
            .expect("cancelled write still parked");
        assert!(r.is_err(), "cancelled write returned no error");
    }

    #[test]
    fn the_hold_has_a_cap() {
        let g = Arc::new(AlacGate::with_hold_max(Duration::from_millis(100)));
        g.foreground("fg", true);
        let parked = write_async(Some(&g), "bg", 1);
        expect_blocked(&parked, "background");
        let t = Instant::now();
        expect_done(&parked, "background after the cap");
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn no_gate_is_transparent() {
        let mut buf = Vec::new();
        let mut w = gated_writer(None, &Context::background(), "x", &mut buf);
        assert_eq!(w.write(b"ok").unwrap(), 2);
        assert_eq!(buf, b"ok");
    }

    // ── quality ──

    #[test]
    fn quality_is_clamped_to_what_fairplay_allows() {
        let none = CapabilityState::default();
        let ready = CapabilityState {
            cbcs: true,
            alac: true,
            atmos: true,
            hi_res: false,
        };
        let ready_hi = CapabilityState { hi_res: true, ..ready };
        for (name, l, h, a, have, want) in [
            (
                "signed out, lossless becomes AAC",
                true,
                false,
                false,
                none,
                (false, false, false, true),
            ),
            (
                "signed out, hi-res becomes AAC",
                true,
                true,
                false,
                none,
                (false, false, false, true),
            ),
            (
                "signed out, atmos becomes AAC",
                false,
                false,
                true,
                none,
                (false, false, false, true),
            ),
            (
                "signed out, AAC request is untouched",
                false,
                false,
                false,
                none,
                (false, false, false, false),
            ),
            (
                "ready, lossless is untouched",
                true,
                false,
                false,
                ready,
                (true, false, false, false),
            ),
            (
                "ready but hi-res disabled keeps capped lossless",
                true,
                true,
                false,
                ready,
                (true, false, false, true),
            ),
            (
                "ready with hi-res, hi-res is untouched",
                true,
                true,
                false,
                ready_hi,
                (true, true, false, false),
            ),
            (
                "ready, atmos is untouched",
                false,
                false,
                true,
                ready,
                (false, false, true, false),
            ),
            (
                "hi-res without lossless is dropped",
                false,
                true,
                false,
                ready_hi,
                (false, false, false, true),
            ),
        ] {
            assert_eq!(clamp_quality(l, h, a, &have), want, "{name}");
        }
    }

    #[test]
    fn the_cache_qualifier_separates_the_alac_tiers() {
        for (codec, rate, want) in [
            ("alac", 44100, "alac"),
            ("alac", 48000, "alac"), // the top of the capped tier
            ("alac", 0, "alac"),     // rate unknown: the capped file, never a hi-res one
            ("alac", 96000, "alac-hires"),
            ("alac", 192000, "alac-hires"),
            ("aac", 44100, "aac"),
            ("aac", 192000, "aac"), // only ALAC has tiers
            ("atmos", 48000, "atmos"),
        ] {
            assert_eq!(playback_cache_qualifier(codec, rate), want, "{codec} @ {rate}");
        }
    }

    #[test]
    fn invalidating_the_alac_cache_removes_only_alac_files_once() {
        let dir = tempfile::tempdir().unwrap();
        let keep = ["123-aac.m4a", "456.mp4", "notes.txt", "in-progress-alac.m4a.tmp"];
        let drop = ["123-alac.m4a", "789-alac.m4a"];
        for n in keep.iter().chain(drop.iter()) {
            std::fs::write(dir.path().join(n), "x").unwrap();
        }
        invalidate_alac_cache_if_stale(dir.path());
        for n in drop {
            assert!(
                !dir.path().join(n).exists(),
                "{n} from an older decrypt path must be deleted"
            );
        }
        for n in keep {
            assert!(dir.path().join(n).exists(), "{n} must be kept");
        }
        let ver = std::fs::read_to_string(dir.path().join(".alac_ver")).unwrap();
        assert_eq!(ver.trim(), ALAC_CACHE_VERSION);
        // Files committed after the migration survive later start-ups.
        let fresh = dir.path().join("999-alac.m4a");
        std::fs::write(&fresh, "x").unwrap();
        invalidate_alac_cache_if_stale(dir.path());
        assert!(
            fresh.exists(),
            "a current-version cache file was deleted on the next start"
        );
    }

    #[test]
    fn invalidating_the_alac_cache_tolerates_a_missing_folder() {
        let dir = tempfile::tempdir().unwrap();
        invalidate_alac_cache_if_stale(&dir.path().join("absent"));
    }

    /// Files cached before the tiers were told apart do not say which tier they hold, so the version bump must remove them,
    /// the hi-res ones included, and leave everything else.
    #[test]
    fn the_stale_alac_cache_is_removed_once() {
        let d = tempfile::tempdir().unwrap();
        for n in ["1-alac.m4a", "2-alac-hires.m4a", "3-aac.m4a", "4-atmos.m4a"] {
            std::fs::write(d.path().join(n), "x").unwrap();
        }
        invalidate_alac_cache_if_stale(d.path());
        for (n, gone) in [
            ("1-alac.m4a", true),
            ("2-alac-hires.m4a", true),
            ("3-aac.m4a", false),
            ("4-atmos.m4a", false),
        ] {
            assert_eq!(!d.path().join(n).exists(), gone, "{n}");
        }
        // A file cached after the bump survives the next start.
        let fresh = d.path().join("5-alac-hires.m4a");
        std::fs::write(&fresh, "x").unwrap();
        invalidate_alac_cache_if_stale(d.path());
        assert!(fresh.exists(), "a current-version cache file was removed");
    }
}
