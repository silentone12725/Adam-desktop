//! `handlers_vlc.go`: the libvlc-backed playback control endpoints.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bad_apple_diskcache::{AbortHandle, StreamingReader};
use bad_apple_vlc::Source;
use serde::Deserialize;
use serde_json::json;

use super::playback::start_cache_download;
use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::gates::{ALAC_START_BYTES, playback_cache_qualifier};
use crate::router::Mux;

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

/// `registerVLCRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    type Route = fn(&Arc<Engine>, &Request) -> Response;
    let routes: [(&str, Route); 7] = [
        ("POST /api/v1/vlc/load", load),
        ("POST /api/v1/vlc/pause", pause),
        ("POST /api/v1/vlc/resume", resume),
        ("POST /api/v1/vlc/stop", stop),
        ("GET /api/v1/vlc/time", time),
        ("POST /api/v1/vlc/seek", seek),
        ("POST /api/v1/vlc/volume", volume),
    ];
    for (pattern, f) in routes {
        let e = e.clone();
        mux.handle(pattern, handler(move |r| f(&e, &r)));
    }
}

fn no_vlc() -> Response {
    Response::error(503, "libvlc not available")
}

fn decode<T: for<'de> Deserialize<'de>>(r: &Request) -> Result<T, Response> {
    if r.body.len() > 4 << 10 {
        return Err(Response::error(400, "invalid JSON: http: request body too large"));
    }
    crate::jsonin::from_slice(&r.body).map_err(|e| Response::error(400, &format!("invalid JSON: {e}")))
}

/// Why a load did not reach the player.
enum LoadErr {
    /// The request was cancelled before it reached the player.
    Abandoned,
    /// The playback session was released during the load.
    Released,
    Player(String),
}

fn load(e: &Arc<Engine>, r: &Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Req {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "assetId")]
        _asset_id: String,
        #[serde(rename = "startMs")]
        start_ms: i64,
        /// Queue this track behind the one playing (gapless; a crossfade when `crossfadeMs` is set) instead of replacing it.
        #[serde(rename = "queueNext")]
        queue_next: bool,
        #[serde(rename = "crossfadeMs")]
        crossfade_ms: u32,
    }
    let player = e.vlc.clone();
    if player.is_none() && !e.direct.enabled() {
        return no_vlc();
    }
    let req: Req = match decode(r) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if req.session_id.is_empty() {
        return Response::error(400, "sessionId required");
    }
    let Some(pm) = e.pm.clone() else {
        return Response::error(503, "playback unavailable");
    };
    let Some(sess) = pm.get_session(&req.session_id) else {
        return Response::error(404, "session not found or expired");
    };
    if req.start_ms < 0 || (sess.duration_ms > 0 && req.start_ms > sess.duration_ms) {
        return Response::error(400, "startMs outside track duration");
    }
    // The opt-in direct player gets the first look at a lossless track; anything it cannot or may not play comes back here.
    let queue = req.queue_next.then_some(req.crossfade_ms);
    if let Some(resp) = crate::direct::try_load(e, r, &req.session_id, &sess, req.start_ms, queue) {
        return resp;
    }
    if queue.is_some() {
        // Only the direct player can take a track behind the one playing; the caller loads it the ordinary way at the end.
        return Response::error(409, "the track cannot be queued: it plays on libvlc");
    }
    let Some(player) = player else { return no_vlc() };
    e.direct.stop_for_vlc();
    let load_seq = e.vlc_loads.begin();
    let qualifier = playback_cache_qualifier(&sess.codec, sess.sample_rate);
    // The player is about to wait on this session's bytes: let its download go first. Nothing to protect when the file is
    // cached or the download is already well ahead.
    let mut hold = true;
    if let Some(dc) = &e.disk_cache {
        let cached = dc.path(&sess.asset_id, &qualifier).is_some();
        let ahead = dc
            .get_streaming(&sess.asset_id, &qualifier)
            .is_some_and(|spw| spw.written() >= ALAC_START_BYTES);
        hold = !(cached || ahead);
    }
    e.alac.foreground(&req.session_id, hold);
    let mut src: Option<Box<dyn Source>> =
        match await_vlc_source(e, &r.ctx, &req.session_id, &sess.asset_id, &qualifier, VLC_SOURCE_WAIT) {
            Ok(s) => Some(s),
            Err(err) => {
                e.alac.done(&req.session_id);
                let code = match err {
                    AwaitErr::NoDiskCache => 503,
                    AwaitErr::Timeout => 504,
                    AwaitErr::Canceled => 408,
                    AwaitErr::Io(_) => 500,
                };
                return Response::error(code, &err.to_string());
            }
        };
    // A newer load, or a caller that has gone away, makes this one stale: it must not replace what is playing. The source it
    // opened is only released.
    let loaded = e.vlc_loads.run_if_current(load_seq, || {
        if r.ctx.err().is_some() {
            return Err(LoadErr::Abandoned);
        }
        if pm.get_session(&req.session_id).is_none() {
            return Err(LoadErr::Released);
        }
        let s = src.take().expect("a load has a source");
        bad_apple_core::vlog!(
            "[vlc] load in-process session={} startMs={}",
            req.session_id,
            req.start_ms
        );
        let (play, exact) = exact_eq_source(e, s);
        if exact.is_some() {
            player.set_equalizer(None); // the exact chain does the EQ: libvlc's own must stay flat
        } else {
            // a track after an exact one goes back to the ten-band approximation
            player.set_equalizer(super::eq::active_now(e).vlc_equalizer());
        }
        let res = player.load_source(play);
        if res.is_err()
            && let Some(x) = &exact
        {
            x.close(); // the player did not take it
        }
        res.map_err(LoadErr::Player)?;
        *e.vlc_exact.lock().unwrap_or_else(|p| p.into_inner()) = exact;
        e.vlc_gate.set(&req.session_id);
        if req.start_ms > 0 {
            player.set_time(req.start_ms);
        }
        Ok(())
    });
    let release_src = |src: &mut Option<Box<dyn Source>>| {
        if let Some(s) = src.take() {
            s.abort();
            s.close();
        }
    };
    match loaded {
        None => {
            release_src(&mut src);
            eprintln!("[vlc] load session={} superseded by a newer load", req.session_id);
            Response::error(409, "superseded by a newer load")
        }
        Some(Err(LoadErr::Abandoned)) => {
            release_src(&mut src);
            Response::new(200)
        }
        Some(Err(LoadErr::Released)) => {
            release_src(&mut src);
            Response::error(404, "playback session released during load")
        }
        // The player never took the track: do not keep the other downloads parked for it.
        Some(Err(LoadErr::Player(msg))) => {
            e.alac.done(&req.session_id);
            Response::error(500, &msg)
        }
        Some(Ok(())) => Response::new(200),
    }
}

/// Wraps a committed lossless file so FFmpeg applies the parametric EQ at full precision instead of libvlc's ten fixed
/// bands. Used only when an EQ is active, the track is a finished cache file, FFmpeg is installed and the file is mono or
/// stereo; anything else keeps the plain source and the approximation. `ADAM_EXACT_EQ=0` turns it off.
fn exact_eq_source(e: &Arc<Engine>, src: Box<dyn Source>) -> (Box<dyn Source>, Option<Arc<crate::eqplay::Shared>>) {
    use crate::eqplay::{ExactSource, Shared};
    if std::env::var("ADAM_EXACT_EQ").as_deref() == Ok("0") {
        return (src, None);
    }
    let Some(path) = src.file_path().map(std::path::Path::to_owned) else {
        return (src, None);
    };
    let chain = super::eq::active_now(e).ffmpeg_chain();
    if chain.is_empty() {
        return (src, None);
    }
    let Some(ff) = bad_apple_dsp::ffmpeg::Env::system().ffmpeg_path() else {
        return (src, None);
    };
    let weak = Arc::downgrade(e);
    let slot: Arc<Mutex<Option<std::sync::Weak<crate::eqplay::Shared>>>> = Arc::new(Mutex::new(None));
    let slot2 = slot.clone();
    let on_close = Box::new(move || {
        // forget this track as the playing one, unless a newer one already replaced it
        if let Some(e) = weak.upgrade()
            && let Some(me) = slot2
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
                .and_then(|w| w.upgrade())
        {
            let mut g = e.vlc_exact.lock().unwrap_or_else(|p| p.into_inner());
            if g.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &me)) {
                *g = None;
            }
        }
    });
    match Shared::new(&ff, &path, &chain, Some(on_close)) {
        Ok(x) => {
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::downgrade(&x));
            src.close(); // the file is re-read through FFmpeg
            (Box::new(ExactSource(x.clone())), Some(x))
        }
        Err(err) => {
            eprintln!("[vlc] exact EQ unavailable for this track, using the ten-band approximation: {err}");
            (src, None)
        }
    }
}

fn pause(e: &Arc<Engine>, _: &Request) -> Response {
    if let Some(resp) = crate::direct::pause(e) {
        return resp;
    }
    let Some(p) = &e.vlc else { return no_vlc() };
    p.pause();
    Response::new(200)
}

fn resume(e: &Arc<Engine>, _: &Request) -> Response {
    if let Some(resp) = crate::direct::resume(e) {
        return resp;
    }
    let Some(p) = &e.vlc else { return no_vlc() };
    p.resume();
    Response::new(200)
}

fn time(e: &Arc<Engine>, _: &Request) -> Response {
    if let Some(resp) = crate::direct::time(e) {
        return resp;
    }
    let Some(p) = &e.vlc else { return no_vlc() };
    let (pos_ms, length_ms, state) = p.time();
    let (volume, muted) = p.volume();
    let mut resp = json!({
        "posMs": pos_ms, "lengthMs": length_ms, "state": state,
        "volume": volume, "muted": muted,
        // eof: the source ended cleanly, so an "ended" state is the real end of the data, not a failed read.
        "eof": p.source_ended(),
    });
    // audioPlayed: audio blocks libvlc's output has played. It stands still while posMs advances when the stream decodes
    // to noise, so the page can tell a silent track from a playing one.
    if let Some((_, played, _)) = p.audio_stats() {
        resp["audioPlayed"] = json!(played);
    }
    Response::json(200, &resp)
}

fn seek(e: &Arc<Engine>, r: &Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Req {
        #[serde(rename = "posMs")]
        pos_ms: i64,
        #[serde(rename = "sessionId")]
        session_id: String,
    }
    if e.vlc.is_none() && !e.direct.is_active() {
        return no_vlc();
    }
    let req: Req = match decode(r) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if let Some(resp) = crate::direct::seek(e, &req.session_id, req.pos_ms) {
        return resp;
    }
    let Some(p) = &e.vlc else { return no_vlc() };
    eprintln!("[vlc seek] API recv posMs={} sessionId={}", req.pos_ms, req.session_id);
    let owned = e.vlc_loads.with_player(|| {
        let owned = e.vlc_gate.owns(&req.session_id);
        if owned {
            p.set_time(req.pos_ms);
        }
        owned
    });
    if !owned {
        return Response::error(409, "session does not own the player");
    }
    Response::json(200, &json!({"actualStartMs": req.pos_ms}))
}

fn stop(e: &Arc<Engine>, _: &Request) -> Response {
    if let Some(resp) = crate::direct::stop(e) {
        return resp;
    }
    let Some(p) = &e.vlc else { return no_vlc() };
    e.vlc_loads.stop(|| {
        e.vlc_gate.clear();
        p.stop();
    });
    Response::new(200)
}

fn volume(e: &Arc<Engine>, r: &Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Req {
        volume: i32,
    }
    if e.vlc.is_none() && !e.direct.is_active() {
        return no_vlc();
    }
    let req: Req = match decode(r) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if let Some(resp) = crate::direct::volume(e, req.volume) {
        return resp;
    }
    let Some(p) = &e.vlc else { return no_vlc() };
    p.set_volume(req.volume);
    Response::new(200)
}

/// Why [`await_vlc_source`] has no source to give.
#[derive(Debug)]
pub(crate) enum AwaitErr {
    NoDiskCache,
    Timeout,
    Canceled,
    Io(io::Error),
}

impl std::fmt::Display for AwaitErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AwaitErr::NoDiskCache => f.write_str("disk cache unavailable: nothing to play from"),
            AwaitErr::Timeout => f.write_str("context deadline exceeded"),
            AwaitErr::Canceled => f.write_str("context canceled"),
            AwaitErr::Io(e) => e.fmt(f),
        }
    }
}

/// `vlcSourceWait`: how long a load waits for a pre-warm download that holds the cache key to finish.
pub(crate) const VLC_SOURCE_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// `awaitVLCSource`: [`open_vlc_source`] for a caller that must end up with a source. The one case that has none to give at
/// once is a pre-warm download holding the cache key without letting anyone read it: the load waits for it to commit (then
/// the committed file is opened) or to give the key up (then a download of its own starts). The engine's port only speaks
/// TLS, so there is no loopback URL to hand libvlc instead.
pub(crate) fn await_vlc_source(
    e: &Arc<Engine>,
    ctx: &bad_apple_core::context::Context,
    id: &str,
    asset_id: &str,
    codec: &str,
    wait: std::time::Duration,
) -> Result<Box<dyn Source>, AwaitErr> {
    if e.disk_cache.is_none() {
        return Err(AwaitErr::NoDiskCache);
    }
    let (ctx, _cancel) = ctx.with_timeout(wait);
    loop {
        match open_vlc_source(e, id, asset_id, codec) {
            Err(err) => return Err(AwaitErr::Io(err)),
            Ok(Some(src)) => return Ok(src),
            Ok(None) => {}
        }
        if let Err(c) = ctx.sleep(std::time::Duration::from_millis(100)) {
            return Err(match c {
                bad_apple_core::context::CtxError::DeadlineExceeded => AwaitErr::Timeout,
                bad_apple_core::context::CtxError::Canceled => AwaitErr::Canceled,
            });
        }
    }
}

/// `openVLCSource`: a libvlc callback source for the session's audio: the committed cache file, a reader on the in-progress
/// download, or a freshly started download. `None` when no cache reader can be had (no disk cache, or a pre-warm download
/// holds the key); see [`await_vlc_source`].
pub(crate) fn open_vlc_source(
    e: &Arc<Engine>,
    id: &str,
    asset_id: &str,
    codec: &str,
) -> io::Result<Option<Box<dyn Source>>> {
    let Some(dc) = &e.disk_cache else { return Ok(None) };
    // A download can commit between the checks below; retry once to pick up the committed file.
    for _ in 0..2 {
        if let Some(f) = dc.get(asset_id, codec) {
            let size = f.metadata()?.len() as i64;
            let path = dc.path(asset_id, codec);
            if !cached_alac_playable(&f, path.as_deref(), asset_id, codec) {
                // Noise decrypts "fine" and plays as silence; drop it so the next pass downloads it again.
                drop(f);
                dc.remove(asset_id, codec);
                continue;
            }
            return Ok(Some(Box::new(FileSource {
                file: Mutex::new(f),
                size,
                path,
            })));
        }
        if let Some(spw) = dc.get_streaming(asset_id, codec) {
            if let Some(r) = spw.new_reader_if_active() {
                return Ok(Some(Box::new(StreamSource::new(r))));
            }
            continue;
        }
        if let Some(spw) = dc.begin_streaming_put(asset_id, codec)? {
            let r = spw.new_reader();
            start_cache_download(e, id, spw);
            return Ok(Some(Box::new(StreamSource::new(r))));
        }
    }
    // A non-streaming precache holds the key; the HTTP endpoint streams uncached.
    Ok(None)
}

/// The cache files (path, size, modification time) that already passed the audio check, so a replay does not read the
/// whole file again.
static CHECKED_ALAC: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);

/// Whether a committed ALAC cache file holds real audio. A file that cannot be read as fragments is kept: only a
/// positive finding of noise condemns it.
fn cached_alac_playable(f: &File, path: Option<&std::path::Path>, asset_id: &str, codec: &str) -> bool {
    if !codec.starts_with("alac") {
        return true;
    }
    let (Some(path), Ok(meta)) = (path, f.metadata()) else {
        return true;
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let key = format!("{}|{}|{mtime}", path.display(), meta.len());
    if CHECKED_ALAC
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|s| s.contains(&key))
    {
        return true;
    }
    // A second handle: the source reads the first from the start and its position must not move.
    let Ok(scan) = File::open(path) else { return true };
    if let Some(why) = bad_apple_fairplay::cached_alac_noise(scan) {
        eprintln!("[vlc] cached ALAC asset {asset_id} failed the audio check ({why}); downloading it again");
        return false;
    }
    CHECKED_ALAC
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Default::default)
        .insert(key);
    true
}

/// A committed cache file as a [`Source`]. Reads never block, so `abort` is a no-op.
struct FileSource {
    file: Mutex<File>,
    size: i64,
    path: Option<PathBuf>,
}

impl Source for FileSource {
    fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.lock().unwrap_or_else(|e| e.into_inner()).read(buf)
    }

    fn seek(&self, offset: u64) -> io::Result<()> {
        self.file
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .seek(SeekFrom::Start(offset))
            .map(|_| ())
    }

    fn size(&self) -> i64 {
        self.size
    }

    fn abort(&self) {}

    fn close(&self) {}

    fn file_path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }
}

/// An in-progress download as a [`Source`]: reads block until the bytes arrive, and `abort` unblocks them.
struct StreamSource {
    reader: Mutex<StreamingReader>,
    abort: AbortHandle,
}

impl StreamSource {
    fn new(r: StreamingReader) -> StreamSource {
        StreamSource {
            abort: r.abort_handle(),
            reader: Mutex::new(r),
        }
    }
}

impl Source for StreamSource {
    fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.lock().unwrap_or_else(|e| e.into_inner()).read(buf)
    }

    fn seek(&self, offset: u64) -> io::Result<()> {
        self.reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .seek(SeekFrom::Start(offset))
            .map(|_| ())
    }

    fn size(&self) -> i64 {
        // The final length is known only once the download committed; never wait on a read in flight for it.
        self.reader.try_lock().map_or(-1, |r| r.size())
    }

    fn abort(&self) {
        self.abort.abort();
    }

    fn close(&self) {
        if let Ok(r) = self.reader.lock() {
            r.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, test_request};

    /// A decrypted fMP4 of 20 samples whose first byte is `first`: 0x20 is a channel pair tag, 0xe0 is not ALAC.
    fn cache_file(dir: &std::path::Path, first: u8) -> (File, PathBuf) {
        use bad_apple_mp4::{AudioSampleEntry, Box, Fragment, InitSegment, Sample};
        let mut init = InitSegment::create_empty();
        init.add_empty_track(44100, "audio", "und");
        init.moov_mut()
            .unwrap()
            .traks_mut()
            .next()
            .unwrap()
            .mdia_mut()
            .unwrap()
            .minf_mut()
            .unwrap()
            .stbl_mut()
            .unwrap()
            .stsd_mut()
            .unwrap()
            .add_child(Box::Audio(AudioSampleEntry::create("alac", 2, 16, 44100, None)));
        let mut bytes = init.encode_to_vec().unwrap();
        let mut frag = Fragment::create(1, 1);
        for _ in 0..20 {
            let mut data = vec![0u8; 64];
            data[0] = first;
            frag.add_full_sample(
                Sample {
                    dur: 4096,
                    size: 64,
                    ..Default::default()
                },
                0,
                &data,
            );
        }
        bytes.extend(frag.encode_to_vec().unwrap());
        let path = dir.join("1-alac.m4a");
        std::fs::write(&path, bytes).unwrap();
        (File::open(&path).unwrap(), path)
    }

    #[test]
    fn a_cached_file_of_noise_is_refused_and_a_good_one_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (good, gp) = cache_file(dir.path(), 0x20);
        assert!(cached_alac_playable(&good, Some(&gp), "1", "alac"));
        let dir2 = tempfile::tempdir().unwrap();
        let (bad, bp) = cache_file(dir2.path(), 0xe0);
        assert!(
            !cached_alac_playable(&bad, Some(&bp), "2", "alac"),
            "noise was accepted"
        );
        assert!(
            !cached_alac_playable(&bad, Some(&bp), "2", "alac"),
            "a refused file was remembered as good"
        );
        // Only lossless entries are judged, and a file with no known path is never condemned.
        assert!(cached_alac_playable(&bad, Some(&bp), "2", "aac"));
        assert!(cached_alac_playable(&bad, None, "2", "alac"));
    }

    fn call(e: Engine, method: &str, path: &str, body: &str) -> Response {
        let e = Arc::new(e);
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        let mut r = test_request(method, path, "127.0.0.1:20025");
        r.body = body.as_bytes().to_vec();
        a.handle(r)
    }

    #[test]
    fn without_libvlc_every_route_is_unavailable() {
        for (m, p) in [
            ("POST", "/api/v1/vlc/load"),
            ("POST", "/api/v1/vlc/pause"),
            ("POST", "/api/v1/vlc/resume"),
            ("POST", "/api/v1/vlc/stop"),
            ("GET", "/api/v1/vlc/time"),
            ("POST", "/api/v1/vlc/seek"),
            ("POST", "/api/v1/vlc/volume"),
        ] {
            let r = call(Engine::bare(20025), m, p, "{}");
            assert_eq!((r.status, r.bytes()), (503, &b"libvlc not available\n"[..]), "{p}");
        }
    }

    fn with_player() -> Engine {
        let mut e = Engine::bare(20025);
        e.vlc = Some(Arc::new(bad_apple_vlc::Player::closed(80)));
        e
    }

    #[test]
    fn load_validates_its_body_and_session() {
        let r = call(with_player(), "POST", "/api/v1/vlc/load", "x");
        assert_eq!(r.status, 400);
        let r = call(with_player(), "POST", "/api/v1/vlc/load", "{}");
        assert_eq!((r.status, r.bytes()), (400, &b"sessionId required\n"[..]));
    }

    #[test]
    fn a_seek_needs_to_own_the_player() {
        let r = call(
            with_player(),
            "POST",
            "/api/v1/vlc/seek",
            r#"{"posMs":5,"sessionId":"s"}"#,
        );
        assert_eq!((r.status, r.bytes()), (409, &b"session does not own the player\n"[..]));
        let r = call(with_player(), "POST", "/api/v1/vlc/seek", "{");
        assert_eq!(r.status, 400);
    }

    #[test]
    fn a_closed_player_reports_its_time() {
        let r = call(with_player(), "GET", "/api/v1/vlc/time", "");
        assert_eq!(r.status, 200);
        let v: serde_json::Value = serde_json::from_slice(r.bytes()).expect("json");
        assert_eq!(v["posMs"], 0);
        assert_eq!(v["eof"], false);
    }

    #[test]
    fn a_file_source_reads_and_seeks() {
        use std::io::Write;
        let mut f = tempfile::tempfile().expect("tempfile");
        f.write_all(b"0123456789").expect("write");
        f.seek(SeekFrom::Start(0)).expect("seek");
        let s = FileSource {
            file: Mutex::new(f),
            size: 10,
            path: None,
        };
        let mut b = [0u8; 4];
        assert_eq!(s.read(&mut b).expect("read"), 4);
        s.seek(8).expect("seek");
        assert_eq!(s.read(&mut b).expect("read"), 2);
        assert_eq!(&b[..2], b"89");
        assert_eq!(s.size(), 10);
    }
}
