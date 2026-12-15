//! `handlers_vlc.go`: the libvlc-backed playback control endpoints.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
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
    if let Some(resp) = crate::direct::try_load(e, r, &req.session_id, &sess, req.start_ms) {
        return resp;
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
        let res = player.load_source(s);
        res.map_err(LoadErr::Player)?;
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
    Response::json(
        200,
        &json!({
            "posMs": pos_ms, "lengthMs": length_ms, "state": state,
            "volume": volume, "muted": muted,
            // eof: the source ended cleanly, so an "ended" state is the real end of the data, not a failed read.
            "eof": p.source_ended(),
        }),
    )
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
            return Ok(Some(Box::new(FileSource {
                file: Mutex::new(f),
                size,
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

/// A committed cache file as a [`Source`]. Reads never block, so `abort` is a no-op.
struct FileSource {
    file: Mutex<File>,
    size: i64,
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
        };
        let mut b = [0u8; 4];
        assert_eq!(s.read(&mut b).expect("read"), 4);
        s.seek(8).expect("seek");
        assert_eq!(s.read(&mut b).expect("read"), 2);
        assert_eq!(&b[..2], b"89");
        assert_eq!(s.size(), 10);
    }
}
