//! `handlers_vlc.go`: the playback control endpoints. The routes keep their `vlc` names; the engine's own player
//! answers them.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bad_apple_diskcache::{AbortHandle, StreamingReader};
use serde::Deserialize;
use serde_json::json;

use super::playback::start_cache_download;
use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;
use crate::source::Source;

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

/// `registerVLCRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    type Route = fn(&Arc<Engine>, &Request) -> Response;
    let routes: [(&str, Route); 8] = [
        ("POST /api/v1/vlc/load", load),
        ("POST /api/v1/vlc/pause", pause),
        ("POST /api/v1/vlc/resume", resume),
        ("POST /api/v1/vlc/stop", stop),
        ("POST /api/v1/vlc/unqueue", unqueue),
        ("GET /api/v1/vlc/time", time),
        ("POST /api/v1/vlc/seek", seek),
        ("POST /api/v1/vlc/volume", volume),
    ];
    for (pattern, f) in routes {
        let e = e.clone();
        mux.handle(pattern, handler(move |r| f(&e, &r)));
    }
}

/// Whether there is a player: the platform has an audio output and it has not been switched off.
fn has_player(e: &Engine) -> bool {
    e.direct.supported() && e.direct.enabled()
}

fn no_player() -> Response {
    Response::error(503, "no audio player")
}

fn decode<T: for<'de> Deserialize<'de>>(r: &Request) -> Result<T, Response> {
    if r.body.len() > 4 << 10 {
        return Err(Response::error(400, "invalid JSON: http: request body too large"));
    }
    crate::jsonin::from_slice(&r.body).map_err(|e| Response::error(400, &format!("invalid JSON: {e}")))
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
        /// Choose the crossfade's length from how the playing track ends (`crossfadeMs` when that cannot be read).
        #[serde(rename = "crossfadeAdaptive")]
        crossfade_adaptive: bool,
    }
    if !has_player(e) {
        // Switched off mid-track: the track was left playing until now. A reload of that same track (the page recovering
        // from a stall or a false end) moves it; any other load plays elsewhere, so the track is let go.
        if let Ok(req) = decode::<Req>(r)
            && !req.queue_next
            && e.direct.owns(&req.session_id)
            && let Some(resp) = crate::direct::seek(e, &req.session_id, req.start_ms)
        {
            return resp;
        }
        if e.direct.is_active() {
            e.vlc_loads.stop(|| {
                e.direct.stop();
            });
        }
        return no_player();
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
    let mut queue = req.queue_next.then_some(req.crossfade_ms);
    if queue.is_some_and(|ms| ms > 0) && req.crossfade_adaptive {
        queue = crate::xfade::ending_ms(e).or(queue);
    }
    if let Some(resp) = crate::direct::try_load(e, r, &req.session_id, &sess, req.start_ms, queue) {
        return resp;
    }
    if queue.is_some() {
        // Only a track the player can take behind the one playing; the caller loads it the ordinary way at the end.
        return Response::error(409, "the track cannot be queued");
    }
    let why = e.direct.status()["fallback_reason"].as_str().map(str::to_owned);
    Response::error(500, why.as_deref().unwrap_or("the player cannot play this track"))
}

/// What a route answers when nothing is loaded.
fn idle(e: &Engine, answer: Response) -> Response {
    if has_player(e) { answer } else { no_player() }
}

fn pause(e: &Arc<Engine>, _: &Request) -> Response {
    crate::direct::pause(e).unwrap_or_else(|| idle(e, Response::new(200)))
}

fn resume(e: &Arc<Engine>, _: &Request) -> Response {
    crate::direct::resume(e).unwrap_or_else(|| idle(e, Response::new(200)))
}

fn time(e: &Arc<Engine>, _: &Request) -> Response {
    crate::direct::time(e).unwrap_or_else(|| {
        let none = json!({"posMs": 0, "lengthMs": 0, "state": "stopped", "volume": 100, "muted": false, "eof": false, "failed": false});
        idle(e, Response::json(200, &none))
    })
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
    if !has_player(e) && !e.direct.is_active() {
        return no_player();
    }
    let req: Req = match decode(r) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    crate::direct::seek(e, &req.session_id, req.pos_ms)
        .unwrap_or_else(|| Response::error(409, "session does not own the player"))
}

/// Takes back the track queued behind the one playing: `{"removed": false}` when there is none to take back.
fn unqueue(e: &Arc<Engine>, _: &Request) -> Response {
    Response::json(200, &json!({ "removed": e.direct.unqueue() }))
}

fn stop(e: &Arc<Engine>, _: &Request) -> Response {
    crate::direct::stop(e).unwrap_or_else(|| idle(e, Response::new(200)))
}

fn volume(e: &Arc<Engine>, r: &Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Req {
        volume: i32,
    }
    if !has_player(e) && !e.direct.is_active() {
        return no_player();
    }
    let req: Req = match decode(r) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    // Kept for the next track when nothing is playing.
    crate::direct::volume(e, req.volume).unwrap_or_else(|| {
        e.direct.set_volume(req.volume);
        Response::new(200)
    })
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
/// the committed file is opened) or to give the key up (then a download of its own starts).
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

/// `openVLCSource`: a player source for the session's audio: the committed cache file, a reader on the in-progress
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
    fn without_a_player_every_route_is_unavailable() {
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
            assert_eq!((r.status, r.bytes()), (503, &b"no audio player\n"[..]), "{p}");
        }
    }

    struct Fake;

    impl crate::direct::SinkFactory for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn make(&self, _: bool) -> Result<Box<dyn bad_apple_sink::AudioOutputSink>, String> {
            Ok(Box::new(bad_apple_sink::FakeSink::new()))
        }
    }

    fn with_player() -> Engine {
        let mut e = Engine::bare(20025);
        e.direct = Arc::new(crate::direct::Direct::new(Some(Arc::new(Fake))));
        e.direct.set_enabled(true);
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
    fn an_idle_player_answers_as_stopped() {
        let r = call(with_player(), "GET", "/api/v1/vlc/time", "");
        assert_eq!(r.status, 200);
        let v: serde_json::Value = serde_json::from_slice(r.bytes()).expect("json");
        assert_eq!((v["posMs"].as_i64(), v["state"].as_str()), (Some(0), Some("stopped")));
        for p in ["pause", "resume", "stop"] {
            assert_eq!(
                call(with_player(), "POST", &format!("/api/v1/vlc/{p}"), "").status,
                200,
                "{p}"
            );
        }
    }

    #[test]
    fn a_stop_overtakes_a_load_that_has_not_started_playing() {
        let e = Arc::new(with_player());
        let load = e.vlc_loads.begin();
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        assert_eq!(
            a.handle(test_request("POST", "/api/v1/vlc/stop", "127.0.0.1:20025"))
                .status,
            200
        );
        let applied = e.vlc_loads.run_if_current(load, || Ok::<(), ()>(()));
        assert!(applied.is_none(), "the load would start the track after the stop");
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
