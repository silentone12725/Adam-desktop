//! `handlers_system.go`, `handlers_diagnostics.go` and `handlers_jobs.go`: health, capabilities, the event stream, metrics,
//! diagnostics and cache-warm jobs.

use std::collections::{BTreeMap, VecDeque};
use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bad_apple_core::context::Context;
use bad_apple_export::ffmpeg::{FFmpegInfo, probe_ffmpeg};
use serde::Serialize;
use serde_json::{Value, json};

use crate::app::{Body, Handler, Request, Response};
use crate::engine::Engine;
use crate::events::{EpochReason, SseEvent};
use crate::router::Mux;

pub const DIAGNOSTICS_SCHEMA_VERSION: i64 = 1;

/// A heartbeat keeps proxies from closing an idle stream and gives clients a watchdog signal.
const HEARTBEAT: Duration = Duration::from_secs(30);

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

/// `registerSystemRoutes` and `registerJobsRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    let (a, b, c, d, f, g, h) = (
        e.clone(),
        e.clone(),
        e.clone(),
        e.clone(),
        e.clone(),
        e.clone(),
        e.clone(),
    );
    mux.handle(
        "GET /api/v1/status",
        handler(|_| Response::json(200, &json!({"status": "ok"}))),
    );
    mux.handle("GET /api/v1/tools", handler(move |r| tools(&a, &r)));
    mux.handle("GET /api/v1/capabilities", handler(move |_| capabilities(&b)));
    mux.handle("GET /api/v1/events", handler(move |r| events(&c, r)));
    mux.handle("GET /api/v1/metrics", handler(move |_| metrics(&d)));
    mux.handle("GET /api/v1/diagnostics", handler(move |r| diagnostics(&f, &r)));
    mux.handle("GET /api/v1/debug/runtime", handler(move |_| runtime_stats(&g)));
    let i = h.clone();
    mux.handle("GET /api/v1/jobs/{id}", handler(move |r| job_status(&h, &r)));
    mux.handle("DELETE /api/v1/jobs/{id}", handler(move |r| job_cancel(&i, &r)));
}

/// `handleMetrics`: session-open latency stats and circuit-breaker state. The ring holds the last 100 opens (ms each).
fn metrics(e: &Engine) -> Response {
    // An empty window is a nil slice in Go, and marshals as null.
    let snap = e.open_latency.snapshot();
    let samples = snap.clone().unwrap_or_default();
    let (mut avg, mut p95) = (0.0, 0.0);
    if !samples.is_empty() {
        let mut sorted = samples.clone();
        sorted.sort_unstable();
        avg = sorted.iter().sum::<i64>() as f64 / sorted.len() as f64;
        let idx = ((sorted.len() as f64 * 0.95) as i64 - 1).max(0) as usize;
        p95 = sorted[idx] as f64;
    }
    Response::json(
        200,
        &json!({
            "sessionOpen": {"count": samples.len(), "avgMs": super::go_num(avg), "p95Ms": super::go_num(p95), "samples": snap},
            "circuitBreaker": {"state": e.open_cb.state()},
        }),
    )
}

/// `handleTools`: whether ffmpeg can really be used: resolved like exports resolve it (the optional `?ffmpegPath=` is the
/// user's custom path, validated the same way) and run, not just looked up.
fn tools(_: &Engine, r: &Request) -> Response {
    let info = probe_ffmpeg(&r.ctx, &r.query("ffmpegPath"));
    // Serialize the probe directly to retain the Go handler's field order.
    Response::json(200, &BTreeMap::from([("ffmpeg", info)]))
}

/// `handleRuntimeStats`: scalar process metrics for the benchmark harness. There is no Go runtime to ask, so the keys the
/// harness reads carry what the process has: threads for goroutines, resident and virtual size for the heap.
fn runtime_stats(e: &Engine) -> Response {
    let (threads, rss, vm) = proc_status();
    let mut m = json!({
        "goroutines": threads,
        "heapAllocBytes": rss,
        "heapSysBytes": vm,
        "stackSysBytes": 0,
        "totalAllocBytes": 0,
        "numGC": 0,
        "gcPauseTotalNs": 0,
        "nextGCBytes": 0,
    });
    if let Some(s) = &e.scheduler {
        m["prefetch"] = serde_json::to_value(s.stats()).unwrap_or(Value::Null);
    }
    Response::json(200, &m)
}

/// Threads, resident bytes and virtual bytes of this process.
#[cfg(windows)]
fn proc_status() -> (u64, u64, u64) {
    bad_apple_drm_sys::winstats::process_stats()
}

/// Threads, resident bytes and virtual bytes of this process (zeros where `/proc` is not there).
#[cfg(not(windows))]
fn proc_status() -> (u64, u64, u64) {
    let Ok(s) = std::fs::read_to_string("/proc/self/status") else {
        return (0, 0, 0);
    };
    let kb = |key: &str| {
        s.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
    };
    (kb("Threads:"), kb("VmRSS:") * 1024, kb("VmSize:") * 1024)
}

/// `handleCapabilities`: reflects the DRM manager's state.
fn capabilities(e: &Engine) -> Response {
    let snap = e.dm.as_ref().map(|d| d.status());
    let (cap, state) = match &snap {
        Some(s) => (s.capabilities, Some(s.state)),
        None => (Default::default(), None),
    };
    let st = state.unwrap_or_default();
    Response::json(
        200,
        &json!({
            "lossless": cap.alac,
            "hiRes": cap.hi_res,
            "atmos": cap.atmos,
            "musicVideo": true,
            "downloads": true,
            "lyrics": true,
            // DRM status detail for frontends that want to show granular state.
            "drm": {
                "process": st.process.as_str(),
                "fairplay": st.fairplay.as_str(),
                "session": st.session.as_str(),
                "cbcs": cap.cbcs,
                // False when this build has no DRM layer at all: lossless can never become ready.
                "available": e.dm.is_some(),
            },
        }),
    )
}

/// `handleDiagnostics`: backs the in-app bug reporter. Read-only and parameterless: nothing in the request reaches the
/// filesystem or a subprocess. The body holds only versions, booleans, state names and sizes, no paths or account state.
fn diagnostics(e: &Engine, r: &Request) -> Response {
    Response::json(200, &build_diagnostics(e, &probe_ffmpeg(&r.ctx, "")))
}

pub fn build_diagnostics(e: &Engine, ff: &FFmpegInfo) -> Value {
    let go_arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        a => a,
    };
    let go_os = if std::env::consts::OS == "macos" {
        "darwin"
    } else {
        std::env::consts::OS
    };
    let mut out = json!({
        "schemaVersion": DIAGNOSTICS_SCHEMA_VERSION,
        "runtime": {"goVersion": format!("rust {}", env!("CARGO_PKG_RUST_VERSION")), "os": go_os, "arch": go_arch},
        "capabilities": {
            "musicVideo": true,
            "downloads": true,
            "lyrics": true,
            "drm": e.dm.is_some(),
            "vlc": e.direct.supported() && e.direct.enabled(),
        },
    });
    // Display adapters read from the OS (vendor and kind only); left out when nothing could be read.
    let gpus = crate::hwinfo::detect();
    if !gpus.is_empty() {
        out["hardware"] = json!({"gpus": gpus});
    }
    if let Some(dm) = &e.dm {
        let snap = dm.status();
        out["drm"] = json!({
            "process": snap.state.process.as_str(),
            "fairplay": snap.state.fairplay.as_str(),
            "session": snap.state.session.as_str(),
        });
        out["capabilities"]["lossless"] = json!(snap.capabilities.alac);
        out["capabilities"]["hiRes"] = json!(snap.capabilities.hi_res);
        out["capabilities"]["atmos"] = json!(snap.capabilities.atmos);
    }
    if let Some(c) = &e.disk_cache {
        let (bytes, count) = c.stats();
        let (limit, ttl) = c.limits();
        out["cache"] = json!({"bytes": bytes, "count": count, "limitBytes": limit, "ttlDays": ttl});
    }
    if ff.available && !ff.version.is_empty() {
        out["ffmpeg"] = json!({"version": ff.version, "encoders": ff.encoders});
    }
    out
}

// ── jobs ──

/// `handleJobStatus`: a snapshot of a cache-warming job (for debugging and progress UI; not for polling).
fn job_status(e: &Engine, r: &Request) -> Response {
    match e.scheduler.as_ref().and_then(|s| s.status(r.param("id"))) {
        Some(j) => Response::json(200, &j),
        None => Response::error(404, "job not found"),
    }
}

/// `handleJobCancel`: cancels the remaining work of a job (the renderer calls it on navigating away).
fn job_cancel(e: &Engine, r: &Request) -> Response {
    if e.scheduler.as_ref().is_some_and(|s| s.cancel(r.param("id"))) {
        Response::new(204)
    } else {
        Response::error(404, "job not found")
    }
}

// ── the event stream ──

#[derive(Serialize)]
struct Meta<'a> {
    id: i64,
    generation: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a EpochReason>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    snapshot: bool,
}

/// One frame: `id: N\nevent: T\ndata: {"meta":..,"payload":..}\n\n`.
fn frame(id: i64, typ: &str, payload_json: &str, generation: u64, snapshot: Option<&EpochReason>) -> Vec<u8> {
    let meta = serde_json::to_string(&Meta {
        id,
        generation,
        reason: snapshot,
        snapshot: snapshot.is_some(),
    })
    .unwrap_or_default();
    format!("id: {id}\nevent: {typ}\ndata: {{\"meta\":{meta},\"payload\":{payload_json}}}\n\n").into_bytes()
}

/// The stream body: the connect-time frames, then live events, with a heartbeat.
struct SseStream {
    e: Arc<Engine>,
    ctx: Context,
    sub_id: String,
    rx: std::sync::mpsc::Receiver<SseEvent>,
    pending: VecDeque<u8>,
    next_ping: Instant,
    done: bool,
}

impl SseStream {
    fn push(&mut self, f: Vec<u8>) {
        self.pending.extend(f);
    }
}

impl Drop for SseStream {
    fn drop(&mut self) {
        self.e.events.unsubscribe(&self.sub_id);
    }
}

impl Read for SseStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if !self.pending.is_empty() {
                let n = buf.len().min(self.pending.len());
                for (i, b) in self.pending.drain(..n).enumerate() {
                    buf[i] = b;
                }
                return Ok(n);
            }
            if self.done || self.ctx.err().is_some() || self.e.shutdown_ctx.err().is_some() {
                return Ok(0); // the client left, or the server is shutting down
            }
            let wait = self
                .next_ping
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(200));
            match self.rx.recv_timeout(wait) {
                Ok(ev) => {
                    let f = frame(ev.id, &ev.kind, &ev.data, ev.generation, None);
                    self.push(f);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if Instant::now() >= self.next_ping {
                        self.next_ping = Instant::now() + HEARTBEAT;
                        let ts = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
                        // Generation is read fresh: this loop can run for hours.
                        let f = frame(
                            self.e.events.next_id(),
                            "ping",
                            &format!("{{\"ts\":{ts}}}"),
                            self.e.epoch.current().generation,
                            None,
                        );
                        self.push(f);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    // The bus closed this subscription because the client fell behind (it is never closed for any other
                    // reason while the request is live).
                    if self.ctx.err().is_none() {
                        let f = frame(
                            self.e.events.next_id(),
                            "stream.lagged",
                            "{\"action\":\"reconnect with Last-Event-ID\",\"reason\":\"slow_consumer\"}",
                            self.e.epoch.current().generation,
                            None,
                        );
                        self.push(f);
                    }
                    self.done = true;
                }
            }
        }
    }
}

/// `handleEvents`: the SSE stream. A reconnecting client sends `Last-Event-ID` and is replayed what it missed.
fn events(e: &Arc<Engine>, r: Request) -> Response {
    // -1 = a first-time connect: no replay.
    let replay_after = r
        .header("last-event-id")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| *id >= 0)
        .unwrap_or(-1);

    // Subscribing and taking the replay is one step, so no event can fall between the two sets.
    let sub = e.events.subscribe_and_replay(replay_after);

    // The snapshot's id is taken before its state is read. A client treats every event with an id at or below the snapshot's
    // as already reflected in it, so an id taken after the read would let an event that landed in between be dropped by the
    // client without ever being in the snapshot.
    let snapshot_id = e.events.next_id();
    let epoch = e.epoch.current();

    let mut state = serde_json::Map::new();
    let drm = e.dm.as_ref().map(|d| d.status());
    let cap = drm.as_ref().map(|s| s.capabilities).unwrap_or_default();
    let (drm_state, session) = drm
        .as_ref()
        .map_or((None, "unknown"), |s| (Some(s.state), s.state.session.as_str()));
    state.insert(
        "drm".into(),
        json!({
            "state": drm_state.unwrap_or_default(),
            "session": session,
            "cbcs": cap.cbcs,
            "lossless": cap.alac,
            "hiRes": cap.hi_res,
            "atmos": cap.atmos,
        }),
    );
    state.insert(
        "capabilities".into(),
        json!({"lossless": cap.alac, "hiRes": cap.hi_res, "atmos": cap.atmos, "musicVideo": true}),
    );
    if let Some(s) = &e.scheduler {
        state.insert(
            "prefetch".into(),
            serde_json::to_value(s.stats()).unwrap_or(Value::Null),
        );
    }
    let payload =
        bad_apple_core::gojson::marshal(&json!({"version": 1, "snapshot": Value::Object(state)})).unwrap_or_default();

    let mut first: Vec<u8> = frame(
        snapshot_id,
        "engine.snapshot",
        &String::from_utf8_lossy(&payload),
        epoch.generation,
        Some(&epoch.reason),
    );
    if sub.truncated {
        // The ring evicted events the client missed: signal a resync rather than silently applying an incomplete replay.
        let (oldest, newest) = e.events.ring_bounds();
        let p = format!(
            "{{\"newestAvailable\":{newest},\"oldestAvailable\":{oldest},\"reason\":\"history_evicted\",\"requestedAfter\":{replay_after}}}"
        );
        first.extend(frame(
            e.events.next_id(),
            "replay.truncated",
            &p,
            epoch.generation,
            None,
        ));
    } else {
        // Replayed events carry their original generation so the client can order them against the snapshot.
        for ev in &sub.replay {
            first.extend(frame(ev.id, &ev.kind, &ev.data, ev.generation, None));
        }
    }

    let stream = SseStream {
        e: e.clone(),
        ctx: r.ctx.clone(),
        sub_id: sub.id,
        rx: sub.events,
        pending: first.into(),
        next_ping: Instant::now() + HEARTBEAT,
        done: false,
    };
    Response::new(200)
        .header("Content-Type", "text/event-stream")
        .header("Cache-Control", "no-cache")
        .body(Body::Stream(Box::new(stream)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, test_request};

    fn app_with(e: Engine) -> (App, Arc<Engine>) {
        let e = Arc::new(e);
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        (a, e)
    }

    fn get(a: &App, target: &str) -> Response {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut r = test_request("GET", path, "127.0.0.1:20025");
        r.raw_query = query.to_owned();
        a.handle(r)
    }

    fn json_of(r: &Response) -> Value {
        serde_json::from_slice(r.bytes()).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(r.bytes())))
    }

    #[test]
    fn status_is_ok() {
        let (a, _) = app_with(Engine::bare(20025));
        assert_eq!(get(&a, "/api/v1/status").bytes(), b"{\"status\":\"ok\"}\n");
    }

    /// Without a DRM manager the session can never become ready, which the rest of the status cannot tell apart from "not
    /// ready yet": the page uses the flag to stop offering lossless.
    #[test]
    fn a_build_without_drm_says_so() {
        let (a, _) = app_with(Engine::bare(20025));
        let v = json_of(&get(&a, "/api/v1/capabilities"));
        assert_eq!(v["lossless"], false);
        assert_eq!(v["drm"]["available"], false);
        assert_eq!(v["musicVideo"], true);
    }

    #[test]
    fn the_tools_report_ffmpeg_honestly() {
        let (a, _) = app_with(Engine::bare(20025));
        // A path that cannot name ffmpeg must come back unavailable with a reason, never as a pass.
        let v = json_of(&get(&a, "/api/v1/tools?ffmpegPath=/bin/ls"));
        assert_eq!(v["ffmpeg"]["available"], false);
        assert!(!v["ffmpeg"]["error"].as_str().unwrap_or("").is_empty(), "{v}");
    }

    #[test]
    fn metrics_summarise_the_open_latencies() {
        let e = Engine::bare(20025);
        let (a, e) = app_with(e);
        let v = json_of(&get(&a, "/api/v1/metrics"));
        assert_eq!(
            (v["sessionOpen"]["count"].as_i64(), v["sessionOpen"]["avgMs"].as_f64()),
            (Some(0), Some(0.0))
        );
        assert!(
            v["sessionOpen"]["samples"].is_null(),
            "an empty window is null, as a nil slice is in Go"
        );
        assert_eq!(v["circuitBreaker"]["state"], "closed");
        for ms in [10, 20, 30, 40] {
            e.open_latency.record(ms);
        }
        let v = json_of(&get(&a, "/api/v1/metrics"));
        assert_eq!(v["sessionOpen"]["count"], 4);
        assert_eq!(v["sessionOpen"]["avgMs"], 25.0);
        assert_eq!(
            v["sessionOpen"]["p95Ms"], 30.0,
            "the 95th percentile index is floor(n*0.95)-1"
        );
    }

    // ── diagnostics_test.go ──

    #[test]
    fn diagnostics_survive_missing_runtime_info() {
        let e = Engine::bare(1);
        let m = build_diagnostics(
            &e,
            &FFmpegInfo {
                error: "not found".into(),
                ..Default::default()
            },
        );
        assert_eq!(m["schemaVersion"], DIAGNOSTICS_SCHEMA_VERSION);
        for k in ["drm", "cache", "ffmpeg"] {
            assert!(m.get(k).is_none(), "{k:?} present without its source");
        }
        assert_eq!(
            (&m["capabilities"]["drm"], &m["capabilities"]["vlc"]),
            (&json!(false), &json!(false))
        );
    }

    /// Nothing from the probe except the version and encoder booleans may reach the body, and no path-shaped value.
    #[test]
    fn diagnostics_leak_no_paths_or_probe_errors() {
        let d = tempfile::tempdir().unwrap();
        let c = bad_apple_diskcache::Cache::new(d.path()).unwrap();
        c.set_config(64, 7);
        let mut e = Engine::bare(1);
        e.disk_cache = Some(c);
        let ff = FFmpegInfo {
            available: true,
            path: "/home/someone/bin/ffmpeg".into(),
            version: "7.1".into(),
            encoders: Some([("aac".to_owned(), true)].into()),
            ..Default::default()
        };
        let m = build_diagnostics(&e, &ff);
        let raw = m.to_string();
        assert!(
            !raw.contains("/home/someone") && !raw.contains(d.path().to_str().unwrap()),
            "body leaks a path: {raw}"
        );
        assert_eq!(m["ffmpeg"]["version"], "7.1");
        assert_eq!(
            (&m["cache"]["limitBytes"], &m["cache"]["ttlDays"]),
            (&json!(64 * 1024 * 1024), &json!(7))
        );
        // An ffmpeg that was found but would not run is omitted, not reported.
        let m = build_diagnostics(
            &e,
            &FFmpegInfo {
                path: "/x/ffmpeg".into(),
                error: "found, but it would not run".into(),
                ..Default::default()
            },
        );
        assert!(m.get("ffmpeg").is_none(), "a failed probe was reported");
    }

    #[test]
    fn the_diagnostics_handler_is_a_json_get_that_ignores_the_query() {
        let (a, _) = app_with(Engine::bare(1));
        let r = get(&a, "/api/v1/diagnostics?ffmpegPath=/etc/passwd");
        assert_eq!(r.status, 200);
        assert!(r.get("Content-Type").is_some_and(|c| c.starts_with("application/json")));
        assert!(
            !String::from_utf8_lossy(r.bytes()).contains("passwd"),
            "the query parameter was reflected"
        );
    }

    // ── jobs ──

    #[test]
    fn jobs_without_a_scheduler_are_not_found() {
        let (a, _) = app_with(Engine::bare(1));
        assert_eq!(get(&a, "/api/v1/jobs/x").status, 404);
        let r = a.handle(test_request("DELETE", "/api/v1/jobs/x", "127.0.0.1"));
        assert_eq!((r.status, r.bytes()), (404, &b"job not found\n"[..]));
    }

    // ── the event stream ──

    fn read_frames(r: Response, want: usize) -> String {
        let Body::Stream(mut s) = r.body else {
            panic!("not a stream")
        };
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        while String::from_utf8_lossy(&out).matches("\n\n").count() < want {
            let n = s.read(&mut buf).unwrap();
            assert!(n > 0, "the stream ended early: {}", String::from_utf8_lossy(&out));
            out.extend_from_slice(&buf[..n]);
        }
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn the_stream_opens_with_a_snapshot_then_live_events() {
        let (a, e) = app_with(Engine::bare(1));
        let r = get(&a, "/api/v1/events");
        assert_eq!(r.get("Content-Type"), Some("text/event-stream"));
        assert_eq!(r.get("Cache-Control"), Some("no-cache"));
        let e2 = e.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            e2.events.emit("export", &json!({"jobId": "j"}));
        });
        let text = read_frames(r, 2);
        let mut frames = text.split("\n\n");
        let snap = frames.next().unwrap();
        assert!(snap.starts_with("id: 1\nevent: engine.snapshot\ndata: {\"meta\":{\"id\":1,\"generation\":1,\"reason\":\"engine-start\",\"snapshot\":true},\"payload\":"), "{snap}");
        let live = frames.next().unwrap();
        assert!(
            live.contains("event: export")
                && live.contains("\"payload\":{\"jobId\":\"j\"}")
                && live.contains("\"meta\":{\"id\":2,\"generation\":1}"),
            "{live}"
        );
    }

    #[test]
    fn a_reconnect_replays_and_a_stale_id_resyncs() {
        let (a, e) = app_with(Engine::bare(1));
        for _ in 0..3 {
            e.events.emit("tick", &json!(null));
        }
        let mut q = test_request("GET", "/api/v1/events", "127.0.0.1");
        q.headers.push(("last-event-id".into(), "1".into()));
        let text = read_frames(a.handle(q), 3);
        assert!(
            text.contains("event: tick") && text.matches("event: tick").count() == 2,
            "events after id 1 are replayed: {text}"
        );
        let mut q = test_request("GET", "/api/v1/events", "127.0.0.1");
        q.headers.push(("last-event-id".into(), "900".into()));
        let text = read_frames(a.handle(q), 2);
        assert!(
            text.contains("event: replay.truncated")
                && text.contains("\"reason\":\"history_evicted\"")
                && text.contains("\"requestedAfter\":900"),
            "{text}"
        );
    }

    #[test]
    fn a_malformed_last_event_id_behaves_like_a_first_connect() {
        let (a, e) = app_with(Engine::bare(1));
        e.events.emit("old", &json!(null));
        let mut q = test_request("GET", "/api/v1/events", "127.0.0.1");
        q.headers.push(("last-event-id".into(), "not-a-number".into()));
        let Body::Stream(mut s) = a.handle(q).body else {
            panic!()
        };
        let mut buf = [0u8; 8192];
        let n = s.read(&mut buf).unwrap();
        let first = String::from_utf8_lossy(&buf[..n]).into_owned();
        assert!(
            first.contains("event: engine.snapshot") && !first.contains("event: old"),
            "{first}"
        );
        e.events.emit("fresh", &json!(null));
        let n = s.read(&mut buf).unwrap();
        assert!(
            String::from_utf8_lossy(&buf[..n]).contains("event: fresh"),
            "no replay for a bad id"
        );
    }

    #[test]
    fn the_stream_ends_with_the_client_or_the_server() {
        let (a, e) = app_with(Engine::bare(1));
        let (ctx, c) = Context::background().with_cancel();
        let mut q = test_request("GET", "/api/v1/events", "127.0.0.1");
        q.ctx = ctx;
        let Body::Stream(mut s) = a.handle(q).body else {
            panic!()
        };
        let mut buf = [0u8; 8192];
        assert!(s.read(&mut buf).unwrap() > 0);
        c.cancel();
        assert_eq!(s.read(&mut buf).unwrap(), 0, "the client left");
        let Body::Stream(mut s) = get(&a, "/api/v1/events").body else {
            panic!()
        };
        assert!(s.read(&mut buf).unwrap() > 0);
        e.shutdown_stop();
        assert_eq!(s.read(&mut buf).unwrap(), 0, "the server is shutting down");
    }

    #[test]
    fn a_slow_consumer_is_told_to_reconnect() {
        let (a, e) = app_with(Engine::bare(1));
        let Body::Stream(mut s) = get(&a, "/api/v1/events").body else {
            panic!()
        };
        for _ in 0..200 {
            e.events.emit("tick", &json!(null));
        }
        let mut out = Vec::new();
        let mut buf = [0u8; 65536];
        loop {
            let n = s.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        let text = String::from_utf8_lossy(&out);
        assert!(
            text.contains("event: stream.lagged") && text.contains("\"reason\":\"slow_consumer\""),
            "{text}"
        );
    }
}
