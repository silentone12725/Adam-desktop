//! `handlers_drm.go`: the DRM lifecycle, sign-in and session management routes.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bad_apple_drm::backend::Credentials;
use bad_apple_drm::manager::SignInRunning;
use bad_apple_drm::signin::SignInPausedError;
use bad_apple_drm::state::DrmSnapshot;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::lifecycle::{DRM_REFRESH_LEAD_TIME, DRM_SESSION_TTL};
use crate::router::Mux;

/// `registerDRMRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    type Route = fn(&Arc<Engine>, &Request) -> Response;
    let routes: [(&str, Route); 7] = [
        ("GET /api/v1/drm/status", status),
        ("POST /api/v1/drm/authenticate", authenticate),
        ("POST /api/v1/drm/challenge", challenge),
        ("POST /api/v1/drm/authenticate/cancel", cancel_sign_in),
        ("POST /api/v1/drm/logout", logout),
        ("DELETE /api/v1/drm/session", clear_session),
        ("POST /api/v1/drm/forget-device", forget_device),
    ];
    for (pattern, f) in routes {
        let e = e.clone();
        mux.handle(pattern, Arc::new(move |r| f(&e, &r)));
    }
    super::identity::register(e, mux);
}

fn unavailable() -> Response {
    Response::error(503, "DRM backend not available")
}

fn decode<T: for<'de> Deserialize<'de>>(r: &Request, limit: usize) -> Option<T> {
    if r.body.len() > limit {
        return None;
    }
    crate::jsonin::from_slice(&r.body).ok()
}

#[derive(Serialize)]
struct BackendStatus {
    selected: String,
    #[serde(rename = "fallbackReason", skip_serializing_if = "String::is_empty")]
    fallback_reason: String,
}

/// `drmStatusResponse`: the DRM snapshot plus backend-selection info and session-age metadata for proactive refresh.
#[derive(Serialize)]
struct StatusResponse {
    #[serde(flatten)]
    snapshot: DrmSnapshot,
    /// False when this build has no DRM layer: the session can never become ready, which the other fields cannot tell apart
    /// from "not ready yet".
    available: bool,
    backend: BackendStatus,
    #[serde(rename = "readySinceMs", skip_serializing_if = "is_zero")]
    ready_since_ms: i64,
    #[serde(rename = "sessionAgeMs", skip_serializing_if = "is_zero")]
    session_age_ms: i64,
    #[serde(rename = "sessionTTLMs", skip_serializing_if = "is_zero")]
    session_ttl_ms: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

fn unix_ms(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn status(e: &Arc<Engine>, _: &Request) -> Response {
    let snapshot = e.dm.as_ref().map(|dm| dm.status()).unwrap_or_default();
    let mut resp = StatusResponse {
        snapshot,
        available: e.dm.is_some(),
        backend: BackendStatus {
            selected: e.backend_name.clone(),
            fallback_reason: String::new(),
        },
        ready_since_ms: 0,
        session_age_ms: 0,
        session_ttl_ms: 0,
    };
    if let Some(since) = e.lifecycle.drm_ready_since() {
        resp.ready_since_ms = unix_ms(since);
        resp.session_age_ms = SystemTime::now()
            .duration_since(since)
            .map_or(0, |d| d.as_millis() as i64);
        resp.session_ttl_ms = DRM_SESSION_TTL.as_millis() as i64;
    }
    Response::json(200, &resp)
}

/// The `drm.refresh_due` payload fired shortly before the expected FairPlay expiry.
pub fn refresh_due_payload(since: SystemTime) -> serde_json::Value {
    serde_json::json!({
        "readySinceMs": unix_ms(since),
        "refreshAtMs": unix_ms(since + DRM_SESSION_TTL - DRM_REFRESH_LEAD_TIME),
    })
}

fn authenticate(e: &Arc<Engine>, r: &Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Req {
        email: String,
        password: String,
        // Saved details tried at launch: a verification-code or recovery prompt is not shown; the sign-in ends as cancelled.
        unattended: bool,
    }
    let Some(req) = decode::<Req>(r, 4 << 10) else {
        return Response::error(400, "invalid request body");
    };
    if req.email.is_empty() || req.password.is_empty() {
        return Response::error(400, "email and password required");
    }
    let Some(dm) = e.dm.clone() else {
        return Response::error(503, "DRM backend not available — drm binary not found at startup");
    };
    let d = dm.sign_in_paused_for();
    if !d.is_zero() {
        let now = OffsetDateTime::now_utc();
        let msg = SignInPausedError { until: now + d }.message_at(now);
        return Response::error(429, &msg).header("Retry-After", &(d.as_secs() + 1).to_string());
    }
    if dm.sign_in_running() {
        return Response::error(409, &SignInRunning.to_string());
    }
    // Not the request's context: it ends the moment the 202 is written, which would abort the login mid-flight. The
    // server's shutdown context still ends it on exit. Progress arrives over SSE.
    let ctx = e.shutdown_ctx.clone();
    let creds = Credentials {
        email: req.email,
        password: req.password,
        unattended: req.unattended,
    };
    let dm2 = dm.clone();
    std::thread::spawn(move || {
        if let Err(err) = dm2.authenticate(&ctx, creds) {
            eprintln!("drm login error: {err}");
        }
    });
    // Return immediately; completion arrives over SSE.
    Response::json(202, &dm.status())
}

/// Abandons the sign-in in progress. Unlike logout it leaves the signed-in account (and its saved files) alone.
fn cancel_sign_in(e: &Arc<Engine>, _: &Request) -> Response {
    let Some(dm) = &e.dm else { return unavailable() };
    dm.cancel_sign_in();
    Response::json(200, &dm.status())
}

fn challenge(e: &Arc<Engine>, r: &Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Req {
        reply: String,
    }
    let Some(req) = decode::<Req>(r, 4 << 10) else {
        return Response::error(400, "invalid request body");
    };
    if req.reply.is_empty() {
        return Response::error(400, "reply required");
    }
    let Some(dm) = &e.dm else { return unavailable() };
    match dm.submit_challenge(&req.reply) {
        Ok(()) => Response::json(200, &dm.status()),
        Err(err) => Response::error(409, &err.to_string()),
    }
}

#[derive(Serialize)]
struct SignOutResponse {
    #[serde(flatten)]
    snapshot: DrmSnapshot,
    #[serde(rename = "serverSignOut")]
    server_sign_out: String,
}

/// How a sign-out that needs a fresh process gets one, for an engine that runs inside another program (the native client,
/// which restarts itself). Unset, the engine exits and whatever started it brings it back.
pub static ON_RESTART: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// `writeSignOut`: runs a sign-out and answers. When the sign-out must finish in the next process, the answer goes out first
/// and then the engine exits; the Electron lifecycle restarts it and the new process completes the recorded sign-out.
fn write_sign_out(
    e: &Arc<Engine>,
    run: impl FnOnce(&bad_apple_drm::manager::DrmManager) -> (bad_apple_drm::manager::SignOutResult, anyhow::Result<()>),
) -> Response {
    let Some(dm) = &e.dm else { return unavailable() };
    let (res, err) = run(dm);
    let status = if err.is_err() { 500 } else { 200 };
    let resp = Response::json(
        status,
        &SignOutResponse {
            snapshot: dm.status(),
            server_sign_out: res.server_sign_out,
        },
    );
    if res.restart {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            match ON_RESTART.get() {
                Some(f) => f(),
                None => std::process::exit(3),
            }
        });
    }
    resp
}

fn logout(e: &Arc<Engine>, _: &Request) -> Response {
    if e.dm.is_none() {
        return unavailable();
    }
    let ctx = e.shutdown_ctx.clone();
    write_sign_out(e, |dm| dm.logout(&ctx))
}

/// The same full sign-out as logout: clearing the files while the backend runs would leave the account signed in inside the
/// Android libraries.
fn clear_session(e: &Arc<Engine>, r: &Request) -> Response {
    logout(e, r)
}

fn forget_device(e: &Arc<Engine>, _: &Request) -> Response {
    if e.dm.is_none() {
        return unavailable();
    }
    let ctx = e.shutdown_ctx.clone();
    write_sign_out(e, |dm| dm.forget_device(&ctx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, test_request};
    use crate::testutil::drm_manager;

    fn call(e: Engine, method: &str, path: &str, body: &str) -> Response {
        let e = Arc::new(e);
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        let mut r = test_request(method, path, "127.0.0.1:20025");
        r.body = body.as_bytes().to_vec();
        a.handle(r)
    }

    fn with_drm() -> (Engine, tempfile::TempDir) {
        let d = tempfile::tempdir().expect("tempdir");
        let mut e = Engine::bare(20025);
        e.dm = Some(drm_manager(d.path()));
        e.backend_name = "adamplay".into();
        (e, d)
    }

    #[test]
    fn status_says_when_there_is_no_drm_layer() {
        let r = call(Engine::bare(20025), "GET", "/api/v1/drm/status", "");
        assert_eq!(r.status, 200);
        let v: serde_json::Value = serde_json::from_slice(r.bytes()).expect("json");
        assert_eq!(v["available"], false);
        assert_eq!(v["backend"]["selected"], "");
        assert!(v.get("readySinceMs").is_none());
    }

    #[test]
    fn status_names_the_backend_and_flattens_the_snapshot() {
        let (e, _d) = with_drm();
        let r = call(e, "GET", "/api/v1/drm/status", "");
        let v: serde_json::Value = serde_json::from_slice(r.bytes()).expect("json");
        assert_eq!(
            (v["available"].clone(), v["backend"]["selected"].clone()),
            (true.into(), "adamplay".into())
        );
        assert!(v.get("state").is_some(), "{v}");
    }

    #[test]
    fn routes_without_a_layer_are_503() {
        for (m, p) in [
            ("POST", "/api/v1/drm/authenticate/cancel"),
            ("POST", "/api/v1/drm/logout"),
            ("DELETE", "/api/v1/drm/session"),
            ("POST", "/api/v1/drm/forget-device"),
        ] {
            let r = call(Engine::bare(20025), m, p, "");
            assert_eq!((r.status, r.bytes()), (503, &b"DRM backend not available\n"[..]), "{p}");
        }
        let r = call(
            Engine::bare(20025),
            "POST",
            "/api/v1/drm/challenge",
            r#"{"reply":"123456"}"#,
        );
        assert_eq!(r.status, 503);
    }

    #[test]
    fn sign_in_and_challenge_validate_before_anything_else() {
        let (e, _d) = with_drm();
        let r = call(e, "POST", "/api/v1/drm/authenticate", "x");
        assert_eq!((r.status, r.bytes()), (400, &b"invalid request body\n"[..]));
        let (e, _d) = with_drm();
        let r = call(e, "POST", "/api/v1/drm/authenticate", r#"{"email":"a@b"}"#);
        assert_eq!((r.status, r.bytes()), (400, &b"email and password required\n"[..]));
        let (e, _d) = with_drm();
        let r = call(e, "POST", "/api/v1/drm/challenge", "{}");
        assert_eq!((r.status, r.bytes()), (400, &b"reply required\n"[..]));
        let r = call(
            Engine::bare(20025),
            "POST",
            "/api/v1/drm/authenticate",
            r#"{"email":"a@b","password":"p"}"#,
        );
        assert_eq!(r.status, 503);
    }
}
