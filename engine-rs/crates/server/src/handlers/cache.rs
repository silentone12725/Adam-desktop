//! `handlers_cache.go`: disk-cache config and stats, and the MV cache endpoints.

use std::sync::Arc;

use bad_apple_prefetch::scheduler::CacheConfig;
use bad_apple_streams::aacstream::cache::{clear_segment_cache, segment_cache, set_segment_cache_max_mb};
use serde::Deserialize;
use serde_json::{Value, json};

use super::mvprefs;
use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;

/// `MaxBytesReader(4<<10)`.
const BODY_LIMIT: usize = 4 << 10;

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

/// `registerCacheRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    let (a, b, c) = (e.clone(), e.clone(), e.clone());
    mux.handle("PUT /api/v1/cache/config", handler(move |r| config(&a, &r)));
    mux.handle("GET /api/v1/cache/stats", handler(move |_| stats(&b)));
    mux.handle(
        "DELETE /api/v1/cache/playback",
        handler(move |r| playback_delete(&c, &r)),
    );
    mux.handle("GET /api/v1/cache/mv", handler(|_| mv_info()));
    mux.handle("PUT /api/v1/cache/mv", handler(|r| mv_put(&r)));
    mux.handle("DELETE /api/v1/cache/mv", handler(|_| mv_clear()));
}

/// `json.NewDecoder(r.Body).Decode`: the first value only, trailing bytes ignored, over-long bodies refused.
fn decode<T: for<'de> Deserialize<'de>>(r: &Request) -> Option<T> {
    if r.body.len() > BODY_LIMIT {
        return None;
    }
    crate::jsonin::from_slice(&r.body).ok()
}

fn no_scheduler() -> Response {
    Response::error(503, "scheduler unavailable")
}

fn merged(current: &CacheConfig, patch: Value) -> Option<CacheConfig> {
    let mut out = serde_json::to_value(current).ok()?;
    match patch {
        Value::Object(fields) => out.as_object_mut()?.extend(fields),
        Value::Null => {}
        _ => return None,
    }
    serde_json::from_value(out).ok()
}

fn config(e: &Engine, r: &Request) -> Response {
    // Laid over the current config, so a request naming one limit does not reset the others.
    let current = e.scheduler.as_ref().map(|s| s.get_cache_config()).unwrap_or_default();
    let Some(cfg) = decode::<Value>(r).and_then(|v| merged(&current, v)) else {
        return Response::error(400, "invalid request body");
    };
    if let Err(err) = cfg.validate() {
        return Response::error(400, &format!("invalid cache config: {err}"));
    }
    let Some(s) = &e.scheduler else { return no_scheduler() };
    s.set_cache_config(cfg);
    set_segment_cache_max_mb(cfg.prewarm_limit_mb);
    if let Some(dc) = &e.disk_cache {
        dc.set_config(cfg.persist_limit_mb, cfg.persist_ttl_days);
    }
    Response::json(200, &s.get_cache_config())
}

fn stats(e: &Engine) -> Response {
    let Some(s) = &e.scheduler else { return no_scheduler() };
    let cfg = s.get_cache_config();
    let mut persist = json!({"available": false});
    if let Some(dc) = &e.disk_cache {
        let (size, count) = dc.stats();
        let mut limit = cfg.persist_limit_mb * 1024 * 1024;
        if limit == 0 {
            limit = 500 * 1024 * 1024; // 500 MB default shown in the UI
        }
        persist = json!({
            "available": true, "sizeBytes": size, "limitBytes": limit,
            "ttlDays": cfg.persist_ttl_days, "count": count,
        });
    }
    Response::json(
        200,
        &json!({
            "persistent": persist,
            "prewarm": {
                "entries": s.prewarm_count(),
                "sizeBytes": segment_cache().total_bytes(),
                "limitBytes": segment_cache().max_bytes(),
            },
        }),
    )
}

fn mv_value() -> Value {
    let (enabled, max, size, quality) = mvprefs::get_info();
    let mut v = json!({"enabled": enabled, "maxBytes": max, "sizeBytes": size, "quality": quality});
    // Only this engine has a time limit on videos; unset, the answer is the Go engine's.
    if mvprefs::ttl_days() > 0 {
        v["ttlDays"] = mvprefs::ttl_days().into();
    }
    v
}

fn mv_info() -> Response {
    Response::json(200, &mv_value())
}

fn mv_clear() -> Response {
    match mvprefs::clear() {
        Ok(()) => Response::new(204),
        Err(err) => Response::error(500, &err.to_string()),
    }
}

fn mv_put(r: &Request) -> Response {
    #[derive(Deserialize)]
    struct Body {
        enabled: Option<bool>,
        #[serde(rename = "maxBytes")]
        max_bytes: Option<i64>,
        #[serde(rename = "ttlDays")]
        ttl_days: Option<i64>,
    }
    let Some(b) = decode::<Body>(r) else {
        return Response::error(400, "invalid request body");
    };
    if let Some(n) = b.max_bytes {
        mvprefs::set_max_bytes(n);
    }
    if let Some(on) = b.enabled {
        mvprefs::set_enabled(on);
    }
    if let Some(days) = b.ttl_days {
        mvprefs::set_ttl_days(days);
    }
    Response::json(200, &mv_value())
}

fn playback_delete(e: &Engine, r: &Request) -> Response {
    let what = r.query("what"); // "prewarm", "persistent", "segments", or "" (all)
    if (what.is_empty() || what == "prewarm")
        && let Some(s) = &e.scheduler
    {
        s.clear_pre_warmed();
    }
    if (what.is_empty() || what == "persistent")
        && let Some(dc) = &e.disk_cache
    {
        let _ = dc.clear();
    }
    if what.is_empty() || what == "segments" {
        let _ = clear_segment_cache();
    }
    // What the next open would have skipped looking up goes with the songs it belonged to.
    if (what.is_empty() || what == "persistent")
        && let Some(f) = &e.fast_start
    {
        f.clear();
    }
    Response::new(204)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, test_request};

    fn put(path: &str, body: &str) -> Response {
        let e = Arc::new(Engine::bare(20025));
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        let mut r = test_request("PUT", path, "127.0.0.1:20025");
        r.body = body.as_bytes().to_vec();
        a.handle(r)
    }

    #[test]
    fn clearing_the_songs_clears_what_the_fast_start_cache_remembered_of_them() {
        let fast = Arc::new(bad_apple_apple::FastStart::new(None, bad_apple_apple::DEFAULT_TTL));
        let key = bad_apple_apple::FastStart::key("1", "us", "en-US", true, false, false, "m");
        let mut engine = Engine::bare(20025);
        engine.fast_start = Some(fast.clone());
        let e = Arc::new(engine);
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        let delete = |a: &App, q: &str| {
            let mut r = test_request("DELETE", "/api/v1/cache/playback", "127.0.0.1:20025");
            r.raw_query = q.to_owned();
            a.handle(r).status
        };
        fast.put(&key, bad_apple_apple::FastStartEntry::new("alac", "https://cdn/a.m3u8"));
        assert_eq!(delete(&a, "what=prewarm"), 204);
        assert!(fast.get(&key).is_some(), "the pre-warm queue is not the songs");
        assert_eq!(delete(&a, "what=persistent"), 204);
        assert!(fast.get(&key).is_none());
        fast.put(&key, bad_apple_apple::FastStartEntry::new("alac", "https://cdn/a.m3u8"));
        assert_eq!(delete(&a, ""), 204);
        assert!(fast.get(&key).is_none(), "everything goes");
    }

    #[test]
    fn config_rejects_bad_bodies_and_values() {
        let r = put("/api/v1/cache/config", "not json");
        assert_eq!((r.status, r.bytes()), (400, &b"invalid request body\n"[..]));
        let r = put(
            "/api/v1/cache/config",
            &format!("{{\"junk\":\"{}\"}}", "x".repeat(5000)),
        );
        assert_eq!(r.status, 400);
        let r = put("/api/v1/cache/config", r#"{"persistLimitMB":-1}"#);
        assert_eq!(r.status, 400);
        assert!(
            String::from_utf8_lossy(r.bytes())
                .starts_with("invalid cache config: persistLimitMB must be between 0 and ")
        );
    }

    #[test]
    fn a_valid_config_without_a_scheduler_is_unavailable() {
        assert_eq!(put("/api/v1/cache/config", r#"{"persistLimitMB":10}"#).status, 503);
    }

    /// The body limit is exact: a body of the limit's size is read, one byte more is refused.
    #[test]
    fn the_body_limit_is_exact() {
        let pad = |total: usize| {
            let fixed = r#"{"persistLimitMB":1,"pad":""}"#.len();
            format!(r#"{{"persistLimitMB":1,"pad":"{}"}}"#, "x".repeat(total - fixed))
        };
        assert_eq!(pad(BODY_LIMIT).len(), BODY_LIMIT);
        // Read and valid, so it reaches the missing scheduler.
        assert_eq!(put("/api/v1/cache/config", &pad(BODY_LIMIT)).status, 503);
        assert_eq!(put("/api/v1/cache/config", &pad(BODY_LIMIT + 1)).status, 400);
        assert_eq!(put("/api/v1/cache/config", r#"{"persistLimitMB":1}"#).status, 503);
    }

    #[test]
    fn mv_put_rejects_a_bad_body() {
        assert_eq!(put("/api/v1/cache/mv", "[1]").status, 400);
    }
}
