//! `handlers_playback.go`: session creation, audio streaming, precache and context signalling.

use std::io::{Read, Write};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use bad_apple_core::context::{Context, CtxError};
use bad_apple_core::pipeline::{self, StreamKind};
use bad_apple_diskcache::StreamingPutWriter;
use bad_apple_playback::OpenRequest;
use bad_apple_prefetch::job::ContextPayload;
use regex::Regex;
use serde::Deserialize;
use serde_json::json;

use super::lang;
use crate::app::{Body, Handler, Request, Response};
use crate::engine::Engine;
use crate::gates::{clamp_quality, gated_writer, playback_cache_qualifier};
use crate::router::Mux;
use crate::servecontent::serve_content;
use crate::stream::stream_media;

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

/// `registerPlaybackRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    let (a, b, c, d, f, g) = (e.clone(), e.clone(), e.clone(), e.clone(), e.clone(), e.clone());
    mux.handle("POST /api/v1/playback", handler(move |r| create(&a, &r)));
    mux.handle("GET /api/v1/playback/{id}/audio", handler(move |r| audio(&b, &r)));
    mux.handle(
        "POST /api/v1/playback/{id}/precache",
        handler(move |r| precache(&c, &r)),
    );
    mux.handle("POST /api/v1/playback/{id}/touch", handler(move |r| touch(&d, &r)));
    mux.handle("DELETE /api/v1/playback/{id}", handler(move |r| delete(&f, &r)));
    // Playback context: the renderer signals user intent; the scheduler decides what to warm.
    mux.handle("PUT /api/v1/playback/context", handler(move |r| context(&g, &r)));
}

/// `parseRangeStart`: the start offset of a `Range` value (`bytes=X-` or `bytes=X-Y`); 0 for anything else.
pub fn parse_range_start(h: &str) -> i64 {
    let Some(s) = h.strip_prefix("bytes=") else { return 0 };
    let s = s.split('-').next().unwrap_or("");
    s.parse().unwrap_or(0)
}

// Status codes must match as whole numbers: open errors carry catalog IDs (e.g. 1502443) that contain "502" or "404".
static SERVER_ERR_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b50[0-4]\b").expect("static regex"));
static NOT_FOUND_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b404\b").expect("static regex"));

/// `isNotFoundFailure`: a per-track content failure (the asset does not exist, or is not available in this storefront). It is
/// addressed to one track and must not be reported as a server outage.
pub fn is_not_found_failure(err: &str) -> bool {
    let s = err.to_lowercase();
    // Transport markers first: "503 Service Unavailable" is an outage, not a missing track.
    if SERVER_ERR_RE.is_match(&s) || s.contains("timeout") || s.contains("connection") {
        return false;
    }
    if NOT_FOUND_RE.is_match(&s) {
        return true;
    }
    ["not found", "no playable", "no video variant", "no audio alternative"]
        .iter()
        .any(|n| s.contains(n))
}

/// The I/O error kinds a network path produces.
fn is_network_kind(k: std::io::ErrorKind) -> bool {
    use std::io::ErrorKind::*;
    matches!(
        k,
        ConnectionRefused
            | ConnectionReset
            | ConnectionAborted
            | NotConnected
            | TimedOut
            | BrokenPipe
            | UnexpectedEof
            | AddrNotAvailable
            | HostUnreachable
            | NetworkUnreachable
            | NetworkDown
    )
}

/// `isTransportFailure`: Apple's servers (or the network path to them) are unreachable, as opposed to a per-track content
/// problem. Only these may trip the session-open circuit breaker.
pub fn is_transport_failure(err: &anyhow::Error) -> bool {
    let s = err.to_string();
    if is_not_found_failure(&s) {
        return false;
    }
    // The client went away (user skipped): not an outage.
    if err
        .chain()
        .any(|c| c.downcast_ref::<CtxError>() == Some(&CtxError::Canceled))
    {
        return false;
    }
    // Go counts only `net.Error`: an I/O error from the disk cache (permission denied, disk full) is not an outage, and
    // three of them in a row would otherwise open the breaker and refuse every track as "Apple servers unreachable".
    if err.chain().any(|c| {
        c.downcast_ref::<CtxError>() == Some(&CtxError::DeadlineExceeded)
            || c.downcast_ref::<std::io::Error>()
                .is_some_and(|e| is_network_kind(e.kind()))
    }) {
        return true;
    }
    let s = s.to_lowercase();
    if s.contains("context canceled") {
        return false;
    }
    [
        "connection refused",
        "connection reset",
        "no such host",
        "network is unreachable",
        "i/o timeout",
        "timeout",
        "eof",
        "tls",
        "dial tcp",
        "broken pipe",
        "deadline exceeded",
    ]
    .iter()
    .any(|n| s.contains(n))
        || SERVER_ERR_RE.is_match(&s)
    // Unclassified: content-level, so an unknown per-track error can never lock out the whole app.
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PlaybackCaps {
    lossless: bool,
    #[serde(rename = "hiRes")]
    hi_res: bool,
    video: bool,
    atmos: bool,
}

/// `PlaybackRequest`: the `POST /api/v1/playback` body.
#[derive(Deserialize, Default)]
#[serde(default)]
struct PlaybackRequest {
    #[serde(rename = "assetId")]
    asset_id: String,
    storefront: String,
    token: String,
    #[serde(rename = "mediaUserToken")]
    mut_: String,
    capabilities: PlaybackCaps,
    #[serde(rename = "mvMaxHeight")]
    mv_max_height: i32,
}

fn decode<T: for<'de> Deserialize<'de>>(r: &Request, limit: usize) -> Option<T> {
    if r.body.len() > limit {
        return None;
    }
    crate::jsonin::from_slice(&r.body).ok()
}

fn no_pm() -> Response {
    Response::error(503, "playback unavailable")
}

fn create(e: &Engine, r: &Request) -> Response {
    let Some(mut req) = decode::<PlaybackRequest>(r, 64 << 10) else {
        return Response::error(400, "invalid request body");
    };
    if req.asset_id.is_empty() {
        return Response::error(400, "assetId is required");
    }
    // Prefer request-level tokens (from MusicKit in the renderer) over the cached ones.
    let token = if req.token.is_empty() {
        e.token()
    } else {
        req.token.clone()
    };
    let mut_ = if req.mut_.is_empty() {
        e.music_user_token()
    } else {
        req.mut_.clone()
    };
    if token.is_empty() || mut_.is_empty() {
        return Response::error(
            401,
            "not authenticated — provide token+mediaUserToken in request body or configure them",
        );
    }
    e.set_token(&token);
    // The media-user-token cookie of the web session is the Music-User-Token paired with the web developer JWT above.
    e.set_music_user_token(&mut_);
    let sf = if req.storefront.is_empty() {
        e.storefront()
    } else {
        req.storefront.clone()
    };

    // The renderer's idea of what is available can be stale (FairPlay not up yet, or lost since): serve AAC rather than open
    // a lossless session that cannot decrypt.
    // At launch the DRM layer takes a few seconds to come up; wait for it rather than fall back to AAC.
    if req.capabilities.lossless || req.capabilities.hi_res || req.capabilities.atmos {
        e.wait_drm_ready(std::time::Duration::from_secs(30), std::time::Duration::from_secs(90));
    }
    let caps = &mut req.capabilities;
    let (l, h, a, dropped) = clamp_quality(caps.lossless, caps.hi_res, caps.atmos, &e.drm_capabilities());
    if dropped {
        eprintln!(
            "[playback] {}: DRM not ready (lossless {}->{} hiRes {}->{} atmos {}->{}), opening as AAC",
            req.asset_id, caps.lossless, l, caps.hi_res, h, caps.atmos, a
        );
        (caps.lossless, caps.hi_res, caps.atmos) = (l, h, a);
    }
    let Some(pm) = &e.pm else { return no_pm() };
    let caps = &req.capabilities;

    // A session the scheduler already opened at the matching quality skips the webplayback round trip.
    let mut sess = None;
    if !caps.atmos
        && !caps.video
        && let Some(sched) = &e.scheduler
        && let Some(id) = sched.take_pre_warmed(&req.asset_id, caps.lossless, caps.hi_res)
    {
        sess = pm.get_session(&id);
    }
    let sess = match sess {
        Some(s) => s,
        None => {
            // Circuit breaker: fast-fail when Apple servers are repeatedly unreachable.
            if !e.open_cb.allow() {
                return Response::error(
                    503,
                    "playback resolution failed: Apple servers appear unreachable (circuit open)",
                );
            }
            let t0 = Instant::now();
            let opened = pm.open(
                &r.ctx,
                &OpenRequest {
                    asset_id: req.asset_id.clone(),
                    storefront: sf,
                    token,
                    mut_,
                    lossless: caps.lossless,
                    hi_res: caps.hi_res,
                    video: caps.video,
                    atmos: caps.atmos,
                    player_renders: e.direct.supported() && e.direct.enabled(),
                    language: lang(r),
                    mv_max_height: req.mv_max_height,
                    ..Default::default()
                },
            );
            let lat_ms = t0.elapsed().as_millis() as i64;
            match opened {
                Err(err) => {
                    // Only transport-level failures may trip the breaker: a per-track failure says nothing about Apple's
                    // reachability, and counting those let three bad tracks in a row fail every later open.
                    if is_transport_failure(&err) {
                        e.open_cb.record_failure();
                    } else {
                        e.open_cb.record_success(); // a content failure proves the round trip worked
                    }
                    let status = if is_not_found_failure(&err.to_string()) {
                        404
                    } else {
                        500
                    };
                    return Response::error(status, &format!("playback resolution failed: {err}"));
                }
                Ok(s) => {
                    e.open_cb.record_success();
                    e.open_latency.record(lat_ms);
                    s
                }
            }
        }
    };
    e.events.emit(
        "playback.created",
        &json!({"sessionId": sess.id, "assetId": sess.asset_id, "codec": sess.codec}),
    );
    Response::json(201, &*sess)
}

/// `startCacheDownload`: fills `spw` from the session's audio stream in the background. The context is detached from any
/// client, so the cache still commits when the listener disconnects mid-track (skip).
pub fn start_cache_download(e: &Arc<Engine>, id: &str, spw: Arc<StreamingPutWriter>) {
    let Some(pm) = e.pm.clone() else {
        spw.discard();
        return;
    };
    let (ctx, cancel) = e.shutdown_ctx.with_timeout(Duration::from_secs(15 * 60));
    let (e, id) = (e.clone(), id.to_owned());
    std::thread::spawn(move || {
        let w = SpwWriter(spw.clone());
        let mut gw = gated_writer(Some(&e.alac), &ctx, &id, w);
        let from = spw.resume_state().and_then(|s| decode_point(&s));
        let resumable = pm.can_resume(&id, StreamKind::Audio);
        let res = if resumable {
            let sp = spw.clone();
            let mut progress = move |p: &bad_apple_core::pipeline::ResumePoint| {
                // Only a point that matches what the file holds is worth keeping.
                if p.out_bytes as i64 == sp.written() {
                    let _ = sp.checkpoint(&encode_point(p));
                }
            };
            pm.stream_resumable(&ctx, &id, StreamKind::Audio, &mut gw, from.as_ref(), &mut progress)
        } else if from.is_some() {
            // The file holds the start of a download this stream cannot carry on: nothing to build on.
            Err(anyhow::anyhow!(
                "a partial download exists but this stream cannot resume"
            ))
        } else {
            pm.stream(&ctx, &id, StreamKind::Audio, &mut gw)
        };
        e.alac.done(&id);
        match res {
            Err(err) => {
                eprintln!("[cache] startCacheDownload pm.Stream ERROR: session={id} err={err}");
                if err.downcast_ref::<bad_apple_core::pipeline::ResumeRefused>().is_some()
                    || from.is_some() && !resumable
                {
                    spw.discard(); // the next play starts from nothing
                } else {
                    spw.keep_partial(); // a checkpoint made it resumable; with none this is a discard
                }
            }
            Ok(()) => {
                let _ = spw.commit();
            }
        }
        drop(cancel);
    });
}

fn encode_point(p: &bad_apple_core::pipeline::ResumePoint) -> String {
    format!(
        "v1 {} {} {} {} {} {} {}",
        p.fragments, p.out_bytes, p.source_offset, p.init_end, p.accumulated_tfdt, p.source_len, p.fingerprint
    )
}

fn decode_point(s: &str) -> Option<bad_apple_core::pipeline::ResumePoint> {
    let mut it = s.split(' ');
    (it.next()? == "v1").then_some(())?;
    let mut n = || it.next()?.parse::<u64>().ok();
    let (fragments, out_bytes, source_offset, init_end, accumulated_tfdt, source_len) =
        (n()?, n()?, n()?, n()?, n()?, n()?);
    let fingerprint = it.next()?.to_owned();
    it.next().is_none().then_some(bad_apple_core::pipeline::ResumePoint {
        fragments,
        out_bytes,
        source_offset,
        init_end,
        accumulated_tfdt,
        source_len,
        fingerprint,
    })
}

/// `countingWriter`: counts the bytes the inner writer actually accepted, which can be fewer than offered.
pub struct CountingWriter<'a> {
    pub w: &'a mut dyn Write,
    pub n: i64,
}

impl Write for CountingWriter<'_> {
    fn write(&mut self, p: &[u8]) -> std::io::Result<usize> {
        let n = self.w.write(p)?;
        self.n += n as i64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.w.flush()
    }
}

/// A streaming cache writer as an `io::Write`.
pub struct SpwWriter(pub Arc<StreamingPutWriter>);

impl Write for SpwWriter {
    fn write(&mut self, p: &[u8]) -> std::io::Result<usize> {
        self.0.write(p)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Ends the reader's wait when the request is over (the client left).
fn until_gone(reader: bad_apple_diskcache::StreamingReader, ctx: &Context) -> bad_apple_diskcache::StreamingReader {
    let ctx = ctx.clone();
    reader.stop_when(move || ctx.err().is_some())
}

/// Copies a streaming cache reader to the client as the response body.
fn reader_body(reader: impl Read + Send + 'static) -> Body {
    Body::Stream(Box::new(reader))
}

fn audio(e: &Arc<Engine>, r: &Request) -> Response {
    let id = r.param("id").to_owned();
    eprintln!(
        "[audio] GET id={id} t={:?} Range={:?}",
        r.query("t"),
        r.header("range").unwrap_or("")
    );
    let Some(pm) = e.pm.clone() else { return no_pm() };
    let Some(sess) = pm.get_session(&id) else {
        return Response::error(404, "session not found or expired");
    };
    if !sess.capabilities.audio {
        return Response::error(404, "no audio stream in this session");
    }
    // ?t=<seconds> seeks to an approximate time offset; X-Actual-Start reports the real segment start.
    let seek_sec = r
        .query("t")
        .parse::<f64>()
        .ok()
        .filter(|v| *v > 0.0 && v.is_finite())
        .unwrap_or(0.0);

    if sess.kind == "mv" {
        // MV sessions stream audio straight to MSE: no disk cache, so a song cache entry of the same asset is never hit.
        eprintln!("[INTERCEPT] MV audio stream START id={id} codec={}", sess.codec);
        let ctx = r.ctx.clone();
        return stream_media(&r.ctx, "audio/mp4", move |dst| {
            // The counter sits inside the first-byte writer's reach: writing straight to the response would commit a 200
            // before a pre-first-byte pipeline error could become a 502.
            let mut cw = CountingWriter { w: dst, n: 0 };
            let res = pm.stream(&ctx, &id, StreamKind::Audio, &mut cw);
            eprintln!("[INTERCEPT] MV audio stream END id={id} totalBytes={}", cw.n);
            res.map_err(|e| e.to_string())
        });
    }

    // A binaural render (Cavern or FFmpeg) is made live from the EC-3 stream, with the listener's HRTF and EQ at that moment:
    // it is never put in the disk cache, where it would sit under the key of the plain track, and it cannot be seeked into
    // (a request with `t` starts again from the beginning).
    if !sess.spatial_audio.is_empty() {
        let ctype = if sess.spatial_audio == "binaural-lossless" || sess.spatial_audio.starts_with("speakers-") {
            "audio/wav"
        } else {
            "audio/mp4"
        };
        eprintln!("[audio] binaural render id={id} mode={}", sess.spatial_audio);
        let ctx = r.ctx.clone();
        return stream_media(&r.ctx, ctype, move |dst| {
            pm.stream(&ctx, &id, StreamKind::Audio, dst).map_err(|e| e.to_string())
        });
    }

    if let Some(dc) = &e.disk_cache
        && seek_sec == 0.0
    {
        let qualifier = playback_cache_qualifier(&sess.codec, sess.sample_rate);
        if let Some(f) = dc.get(&sess.asset_id, &qualifier) {
            return serve_content(r, "audio/mp4", f);
        }
        // ALAC cache miss: stream to the client while downloading in the background, which cuts first-play latency from the
        // whole lossless download to the first buffer fill. The download uses a detached context, so the file is always
        // committed even when the client disconnects, and the next play is a cache hit.
        if sess.codec == "alac" {
            if let Some(range) = r.header("range").filter(|h| !h.is_empty())
                && let Some(spw) = dc.get_streaming(&sess.asset_id, &qualifier)
            {
                let offset = parse_range_start(range);
                let written = spw.written();
                eprintln!("[audio] ALAC Range seek id={id} offset={offset} written={written}");
                if offset > written {
                    // Not downloaded yet: unsatisfiable, so the renderer falls back to a reload at the position.
                    return Response::new(416).header("Content-Range", &format!("bytes */{written}"));
                }
                // A ranged response, so the player does not reset its position counter. The true size is unknown while
                // streaming: a 1 GiB sentinel stands in (no ALAC file is that large).
                const SENTINEL: i64 = 1 << 30;
                return Response::new(206)
                    .header("Content-Type", "audio/mp4")
                    .header("Accept-Ranges", "bytes")
                    .header("Content-Range", &format!("bytes {offset}-{}/{SENTINEL}", SENTINEL - 1))
                    .body(reader_body(until_gone(spw.new_reader_at(offset), &r.ctx)));
            }
            if let Ok(Some(spw)) = dc.begin_streaming_put(&sess.asset_id, &qualifier) {
                start_cache_download(e, &id, spw.clone());
                return Response::new(200)
                    .header("Content-Type", "audio/mp4")
                    .header("Accept-Ranges", "bytes")
                    .body(reader_body(until_gone(spw.new_reader(), &r.ctx)));
            }
        }
        // Non-ALAC cache miss (AAC and the rest): stream to the client while caching in the background, so first-play TTFB is
        // the first segment, not the whole track. MSE reads sequentially, so no Range handling is needed.
        if let Ok(Some(spw)) = dc.begin_streaming_put(&sess.asset_id, &qualifier) {
            start_cache_download(e, &id, spw.clone());
            return cached_aac_stream(&r.ctx, until_gone(spw.new_reader(), &r.ctx));
        }
        // Another thread is already caching this key: stream without caching.
        let ctx = r.ctx.clone();
        return stream_media(&r.ctx, "audio/mp4", move |dst| {
            pm.stream(&ctx, &id, StreamKind::Audio, dst).map_err(|e| e.to_string())
        });
    }

    if seek_sec > 0.0 {
        eprintln!("[engine] seek id={id} codec={} seekSec={seek_sec:.3}", sess.codec);
        let mut seek_ctx = r.ctx.clone();
        let mut actual_hdr = None;
        if let Some(actual) = pm.get_seek_start(&id, StreamKind::Audio, seek_sec) {
            actual_hdr = Some(format!("{actual:.3}"));
            eprintln!("[engine] seek actualStart={actual:.3} (requested={seek_sec:.3})");
            seek_ctx = pipeline::context_with_actual_start(&seek_ctx, actual);
            // The exact requested time lets passthrough trim leading fragments within the segment.
            seek_ctx = pipeline::context_with_seek_target(&seek_ctx, seek_sec);
        }
        let mut resp = stream_media(&r.ctx, "audio/mp4", move |dst| {
            pm.stream_from(&seek_ctx, &id, StreamKind::Audio, seek_sec, dst)
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
        if let Some(h) = actual_hdr {
            resp.set("X-Actual-Start", &h);
        }
        return resp;
    }
    let ctx = r.ctx.clone();
    stream_media(&r.ctx, "audio/mp4", move |dst| {
        pm.stream(&ctx, &id, StreamKind::Audio, dst).map_err(|e| e.to_string())
    })
}

/// The AAC miss path: the streaming reader surfaces the download error as a read error. Before any byte reached the client the
/// headers are not committed, so that is a clean 502 instead of an empty 200.
fn cached_aac_stream(ctx: &Context, mut reader: bad_apple_diskcache::StreamingReader) -> Response {
    let mut first = vec![0u8; 64 << 10];
    match reader.read(&mut first) {
        Ok(0) => Response::new(200).header("Content-Type", "audio/mp4"),
        Ok(n) => {
            first.truncate(n);
            Response::new(200)
                .header("Content-Type", "audio/mp4")
                .body(Body::Stream(Box::new(std::io::Cursor::new(first).chain(reader))))
        }
        Err(err) if ctx.err().is_none() => Response::json(502, &json!({"error": err.to_string()})),
        Err(_) => Response::new(200),
    }
}

/// Triggers a background disk-cache download for a session so the player can load it instantly on the next track change.
fn precache(e: &Arc<Engine>, r: &Request) -> Response {
    let id = r.param("id").to_owned();
    let Some(pm) = e.pm.clone() else { return no_pm() };
    let Some(sess) = pm.get_session(&id) else {
        return Response::error(404, "session not found or expired");
    };
    let Some(dc) = e.disk_cache.clone() else {
        return Response::new(204);
    };
    let qualifier = playback_cache_qualifier(&sess.codec, sess.sample_rate);
    if dc.path(&sess.asset_id, &qualifier).is_some() {
        return Response::new(204); // already in cache
    }
    let (ctx, cancel) = e.shutdown_ctx.with_timeout(Duration::from_secs(10 * 60));
    let e = e.clone();
    std::thread::spawn(move || {
        let mut pw = match dc.begin_put(&sess.asset_id, &qualifier) {
            Ok(Some(pw)) => pw,
            // Another writer has this file, which may be the download the player waits on: its gate is not ours to lift.
            _ => return,
        };
        let res = {
            let mut gw = gated_writer(Some(&e.alac), &ctx, &id, &mut pw);
            pm.stream(&ctx, &id, StreamKind::Audio, &mut gw)
        };
        e.alac.done(&id);
        if res.is_err() {
            pw.discard();
            return;
        }
        if pw.commit().is_err() {
            return;
        }
        eprintln!(
            "[precache] disk cache populated assetId={} sessionId={id}",
            sess.asset_id
        );
        drop(cancel);
    });
    Response::new(202)
}

fn delete(e: &Arc<Engine>, r: &Request) -> Response {
    let id = r.param("id");
    // Cancel any active vseg (segmented video) producer for this session.
    super::vseg::stop_session(e, id);
    let Some(pm) = &e.pm else { return no_pm() };
    // If this session's MV faststart file was written under "caching disabled", it existed only to serve this playback.
    if let Some(sess) = pm.get_session(id) {
        let ephemeral = e
            .mv_ephemeral
            .lock()
            .unwrap_or_else(|x| x.into_inner())
            .remove(&sess.asset_id);
        if ephemeral && let Some(dc) = &e.disk_cache {
            dc.remove(&sess.asset_id, "mv-dl");
            eprintln!(
                "[video-dl] ephemeral mv-dl removed assetID={} (caching disabled)",
                sess.asset_id
            );
        }
    }
    // Recheck session liveness in the load critical section before attaching media.
    e.vlc_loads.with_player(|| {
        pm.release(id);
    });
    e.events.emit("playback.deleted", &json!({"sessionId": id}));
    Response::new(204)
}

/// Keeps a session alive while the renderer still has it open: a session's expiry only slides when something looks it up, so a
/// track paused for hours would otherwise be swept. A 404 tells the renderer to reopen the track at its saved position.
fn touch(e: &Engine, r: &Request) -> Response {
    match e.pm.as_ref().and_then(|pm| pm.get_session(r.param("id"))) {
        Some(_) => Response::new(204),
        None => Response::error(404, "session not found or expired"),
    }
}

/// `PUT /api/v1/playback/context`: the renderer says "the user is looking at this content", the scheduler warms the cache.
fn context(e: &Engine, r: &Request) -> Response {
    let Some(mut payload) = decode::<ContextPayload>(r, 512 << 10) else {
        return Response::error(400, "invalid request body");
    };
    // Warm only what playback could open: lossless sessions cannot decrypt without a ready FairPlay session.
    let (l, h, _, _) = clamp_quality(payload.lossless, payload.hi_res, false, &e.drm_capabilities());
    (payload.lossless, payload.hi_res) = (l, h);
    let Some(s) = &e.scheduler else {
        return Response::error(503, "scheduler unavailable");
    };
    Response::json(202, &json!({"jobId": s.submit(&payload)}))
}

#[cfg(test)]
mod tests {
    #[test]
    fn local_io_errors_are_not_outages_but_network_ones_are() {
        use std::io::{Error, ErrorKind};
        for k in [ErrorKind::PermissionDenied, ErrorKind::StorageFull, ErrorKind::NotFound] {
            assert!(!is_transport_failure(&anyhow::Error::new(Error::from(k))), "{k:?}");
        }
        for k in [ErrorKind::ConnectionReset, ErrorKind::TimedOut, ErrorKind::BrokenPipe] {
            assert!(is_transport_failure(&anyhow::Error::new(Error::from(k))), "{k:?}");
        }
    }

    use super::*;
    use crate::app::{App, test_request};

    fn call(method: &str, path: &str, body: &str) -> Response {
        let e = Arc::new(Engine::bare(20025));
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        let mut r = test_request(method, path, "127.0.0.1:20025");
        r.body = body.as_bytes().to_vec();
        a.handle(r)
    }

    #[test]
    fn range_starts_parse_like_go() {
        for (h, want) in [
            ("bytes=100-", 100),
            ("bytes=5-9", 5),
            ("bytes=-5", 0),
            ("items=3-", 0),
            ("bytes=x-", 0),
            ("", 0),
        ] {
            assert_eq!(parse_range_start(h), want, "{h}");
        }
    }

    /// Catalog ids such as 1502443 contain "502" and "404" as substrings: only whole numbers are status codes.
    #[test]
    fn failures_are_classified_by_whole_status_codes() {
        assert!(is_not_found_failure("catalog: HTTP 404"));
        assert!(is_not_found_failure("song 1404443: not found"));
        assert!(!is_not_found_failure("HTTP 503 not found upstream"));
        assert!(!is_not_found_failure("1502443 is fine"));
        assert!(!is_not_found_failure("dial: connection refused: not found"));
        let t = |m: &str| is_transport_failure(&anyhow::anyhow!("{}", m.to_owned()));
        assert!(t("HTTP 502 bad gateway"));
        assert!(t("read tcp: i/o timeout"));
        assert!(!t("asset 1502443 unavailable"));
        assert!(!t("HTTP 404 not found"));
        assert!(!t("context canceled"));
        assert!(is_transport_failure(&anyhow::Error::new(CtxError::DeadlineExceeded)));
        assert!(!is_transport_failure(&anyhow::Error::new(CtxError::Canceled)));
    }

    /// The session-open circuit breaker fails EVERY later open once it trips, so misclassifying a per-track content failure as
    /// a transport failure locks the whole app out after three bad tracks. Guard both directions.
    #[test]
    fn open_failure_classification() {
        use std::io::{Error, ErrorKind};
        let plain = |m: &str| anyhow::anyhow!("{}", m.to_owned());
        // (name, error, not found, transport)
        let cases: Vec<(&str, anyhow::Error, bool, bool)> = vec![
            (
                "id containing 502 with an unrelated content error",
                plain("open 1502443: no playable asset"),
                true,
                false,
            ),
            (
                "id containing 404 with a server error",
                plain("webplayback 1404221: HTTP 503"),
                false,
                true,
            ),
            (
                "mv catalog 404",
                plain("MV catalog lookup us/1440818980: 404 Not Found"),
                true,
                false,
            ),
            ("song not found", plain("catalog: song 123 not found"), true, false),
            (
                "no h264 variant",
                plain("no video variant at or below 1080p"),
                true,
                false,
            ),
            (
                "no audio rendition",
                plain("no audio alternative matching priorities [x]"),
                true,
                false,
            ),
            (
                "connection refused",
                plain("dial tcp 17.0.0.1:443: connect: connection refused"),
                false,
                true,
            ),
            (
                "dns failure is transport, not a missing track",
                plain(
                    "Get \"https://amp-api.music.apple.com\": dial tcp: lookup amp-api.music.apple.com: no such host",
                ),
                false,
                true,
            ),
            (
                "deadline exceeded",
                anyhow::Error::new(CtxError::DeadlineExceeded).context("open"),
                false,
                true,
            ),
            (
                "a network error in the chain",
                anyhow::Error::new(Error::new(ErrorKind::TimedOut, "i/o timeout")).context("fetch"),
                false,
                true,
            ),
            (
                "apple 503 is an outage",
                plain("HTTP 503 Service Unavailable from https://amp-api.music.apple.com"),
                false,
                true,
            ),
            ("apple 500", plain("HTTP 500 Internal Server Error"), false, true),
            (
                "context canceled",
                anyhow::Error::new(CtxError::Canceled).context("stream"),
                false,
                false,
            ),
            (
                "unclassified defaults to non-transport",
                plain("something entirely unexpected happened"),
                false,
                false,
            ),
        ];
        for (name, err, not_found, transport) in cases {
            assert_eq!(is_not_found_failure(&err.to_string()), not_found, "{name}: not found");
            assert_eq!(is_transport_failure(&err), transport, "{name}: transport");
        }
    }

    /// A content failure must actively reset the breaker, since it proves the round trip to Apple worked.
    #[test]
    fn content_failures_do_not_accumulate() {
        let cb = crate::breaker::CircuitBreaker::new(3, Duration::from_secs(60));
        let not_found = anyhow::anyhow!("MV catalog lookup us/999: 404 Not Found");
        for _ in 0..10 {
            if is_transport_failure(&not_found) {
                cb.record_failure();
            } else {
                cb.record_success();
            }
        }
        assert!(cb.allow(), "a run of unavailable tracks must not fail every later open");
        let refused = anyhow::anyhow!("dial tcp 17.0.0.1:443: connect: connection refused");
        for _ in 0..3 {
            if is_transport_failure(&refused) {
                cb.record_failure();
            }
        }
        assert!(!cb.allow(), "genuine outages must still fast-fail");
    }

    #[test]
    fn the_counting_writer_counts_the_bytes_actually_written() {
        struct Short;
        impl Write for Short {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Ok(2)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut inner = Short;
        let mut w = CountingWriter { w: &mut inner, n: 0 };
        assert_eq!(w.write(b"audio").expect("write"), 2);
        assert_eq!(w.n, 2);
    }

    #[test]
    fn create_validates_before_it_opens_anything() {
        assert_eq!(call("POST", "/api/v1/playback", "x").status, 400);
        let r = call("POST", "/api/v1/playback", "{}");
        assert_eq!((r.status, r.bytes()), (400, &b"assetId is required\n"[..]));
        assert_eq!(call("POST", "/api/v1/playback", r#"{"assetId":"1"}"#).status, 401);
    }

    #[test]
    fn unknown_sessions_are_404() {
        assert_eq!(call("POST", "/api/v1/playback/s/touch", "").status, 404);
        assert_eq!(call("PUT", "/api/v1/playback/context", "x").status, 400);
    }

    #[test]
    fn a_resume_point_survives_its_text_form_and_damage_is_refused() {
        let p = bad_apple_core::pipeline::ResumePoint {
            fragments: 3,
            out_bytes: 100,
            source_offset: 200,
            init_end: 40,
            accumulated_tfdt: 5,
            source_len: 900,
            fingerprint: "abc".into(),
        };
        let text = encode_point(&p);
        let back = decode_point(&text).expect("decodes");
        assert_eq!(encode_point(&back), text);
        for bad in [
            "",
            "v2 1 2 3 4 5 6 f",
            "v1 1 2 3",
            "v1 1 2 3 4 5 x f",
            &format!("{text} more"),
        ] {
            assert!(decode_point(bad).is_none(), "{bad}");
        }
    }
}
