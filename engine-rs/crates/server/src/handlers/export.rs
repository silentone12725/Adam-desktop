//! `handlers_export.go`: the track/album/playlist export API.

use std::sync::Arc;

use bad_apple_drm::state::CapabilityState;
use bad_apple_export::{ExportCapabilities, ExportRequest, PrioritizeError};
use serde::Deserialize;

use super::lang;
use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::gates::clamp_quality;
use crate::router::Mux;

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

/// `registerExportRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    let (a, b, c, d, f, g) = (e.clone(), e.clone(), e.clone(), e.clone(), e.clone(), e.clone());
    mux.handle("POST /api/v1/export", handler(move |r| create(&a, &r)));
    mux.handle("GET /api/v1/export", handler(move |_| list(&b)));
    mux.handle("GET /api/v1/export/{id}", handler(move |r| get(&c, &r)));
    mux.handle("DELETE /api/v1/export/{id}", handler(move |r| cancel(&d, &r)));
    mux.handle("POST /api/v1/export/{id}/retry", handler(move |r| retry(&f, &r)));
    mux.handle("POST /api/v1/export/{id}/priority", handler(move |r| priority(&g, &r)));
}

/// `downgradeExportCapabilities`: drops the content variants an export cannot decrypt right now. Lossless and Atmos come
/// through FairPlay, which only a ready DRM session provides; without one the song is still downloadable as AAC. Hi-res is a
/// tier of lossless. Reports whether anything was dropped.
pub fn downgrade_export_capabilities(mut c: ExportCapabilities, have: &CapabilityState) -> (ExportCapabilities, bool) {
    let (l, h, a, dropped) = clamp_quality(c.lossless, c.hi_res, c.atmos, have);
    (c.lossless, c.hi_res, c.atmos) = (l, h, a);
    (c, dropped)
}

fn no_manager() -> Response {
    Response::error(503, "export unavailable")
}

fn decode<T: for<'de> Deserialize<'de>>(r: &Request, limit: usize) -> Option<T> {
    if r.body.len() > limit {
        return None;
    }
    crate::jsonin::from_slice(&r.body).ok()
}

fn media_user_token(e: &Engine) -> String {
    e.media_user_token()
}

fn create(e: &Engine, r: &Request) -> Response {
    let Some(mut req) = decode::<ExportRequest>(r, 64 << 10) else {
        return Response::error(400, "invalid request body");
    };
    // Prefer request-level tokens (from the browser renderer) over the cached session.
    if req.token.is_empty() {
        req.token = e.token();
    }
    if req.mut_.is_empty() {
        req.mut_ = media_user_token(e);
    }
    if req.token.is_empty() || req.mut_.is_empty() {
        return Response::error(
            401,
            "not authenticated — provide token+mediaUserToken in request body or start playback first",
        );
    }
    e.set_token(&req.token);
    if req.storefront.is_empty() {
        req.storefront = e.storefront();
    }
    if req.language.is_empty() {
        req.language = lang(r);
    }
    let have = e.dm.as_ref().map(|dm| dm.status().capabilities).unwrap_or_default();
    let (c, dropped) = downgrade_export_capabilities(req.capabilities.clone(), &have);
    if dropped {
        eprintln!(
            "[export] {}: DRM not ready (lossless={} atmos={}), exporting as AAC",
            req.asset_id, have.alac, have.atmos
        );
        req.capabilities = c;
    }
    // The export pipeline has no EC-3 output: an Atmos request would be saved as a stereo render under an Atmos name.
    if req.capabilities.atmos {
        return Response::error(400, "Dolby Atmos export is not supported");
    }
    let Some(em) = &e.export else { return no_manager() };
    match em.enqueue(req) {
        Ok(job) => Response::json(202, &job),
        Err(err) => Response::error(400, &err.to_string()),
    }
}

fn list(e: &Engine) -> Response {
    let Some(em) = &e.export else { return no_manager() };
    Response::json(200, &em.list())
}

fn get(e: &Engine, r: &Request) -> Response {
    let Some(em) = &e.export else { return no_manager() };
    match em.get(r.param("id")) {
        Some(j) => Response::json(200, &j),
        None => Response::error(404, "job not found"),
    }
}

fn cancel(e: &Engine, r: &Request) -> Response {
    let Some(em) = &e.export else { return no_manager() };
    if em.cancel(r.param("id")) {
        Response::new(204)
    } else {
        Response::error(404, "job not found")
    }
}

fn retry(e: &Engine, r: &Request) -> Response {
    let id = r.param("id");
    let (token, mut_) = (e.token(), media_user_token(e));
    if token.is_empty() || mut_.is_empty() {
        return Response::error(
            401,
            "not authenticated — start playback first so the engine has current tokens",
        );
    }
    let Some(em) = &e.export else { return no_manager() };
    match em.retry_checked(id, &token, &mut_) {
        Ok(Some(j)) => Response::json(202, &j),
        Ok(None) if em.get(id).is_none() => Response::error(404, "job not found"),
        Ok(None) => Response::error(400, "job is not in a retryable state (must be failed or cancelled)"),
        Err(e) => Response::error(400, &e.to_string()),
    }
}

/// Changes a queued job's priority. Body `{"priority": N}`; higher runs sooner, equal priorities stay FIFO.
fn priority(e: &Engine, r: &Request) -> Response {
    #[derive(Deserialize)]
    struct Body {
        priority: Option<i64>,
    }
    let Some(Body { priority: Some(p) }) = decode::<Body>(r, 1 << 10) else {
        return Response::error(400, r#"invalid request body: want {"priority": N}"#);
    };
    let Some(em) = &e.export else { return no_manager() };
    match em.prioritize(r.param("id"), p) {
        Ok(j) => Response::json(200, &j),
        Err(PrioritizeError::NotFound) => Response::error(404, "job not found"),
        Err(PrioritizeError::NotQueued) => Response::error(409, "job is not queued (already running or finished)"),
    }
}

#[cfg(test)]
mod tests {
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
    fn without_a_session_lossless_and_atmos_fall_back_to_aac() {
        let want = ExportCapabilities {
            lossless: true,
            hi_res: true,
            atmos: true,
            video: true,
            ..Default::default()
        };
        let (c, dropped) = downgrade_export_capabilities(want.clone(), &CapabilityState::default());
        assert!(dropped);
        assert!(!c.lossless && !c.hi_res && !c.atmos && c.video);
        let have = CapabilityState {
            alac: true,
            atmos: true,
            hi_res: true,
            ..Default::default()
        };
        assert_eq!(downgrade_export_capabilities(want.clone(), &have), (want, false));
    }

    #[test]
    fn a_create_needs_a_body_and_tokens() {
        assert_eq!(call("POST", "/api/v1/export", "x").status, 400);
        let r = call("POST", "/api/v1/export", r#"{"assetId":"1"}"#);
        assert_eq!(r.status, 401);
        assert!(String::from_utf8_lossy(r.bytes()).starts_with("not authenticated"));
    }

    #[test]
    fn priority_wants_a_number() {
        for b in ["{}", r#"{"priority":null}"#, r#"{"priority":1.5}"#, "nope"] {
            let r = call("POST", "/api/v1/export/j/priority", b);
            assert_eq!(
                (r.status, r.bytes()),
                (400, &b"invalid request body: want {\"priority\": N}\n"[..]),
                "{b}"
            );
        }
    }

    #[test]
    fn downgrade_export_capabilities_table() {
        let ready = CapabilityState {
            cbcs: true,
            alac: true,
            atmos: true,
            hi_res: false,
        };
        let ready_hi = CapabilityState { hi_res: true, ..ready };
        let none = CapabilityState::default();
        let caps = |l: bool, h: bool, a: bool, v: bool, p: bool, lp: bool| ExportCapabilities {
            lossless: l,
            hi_res: h,
            atmos: a,
            video: v,
            playlist: p,
            library_playlist: lp,
        };
        // (name, in, have, want, dropped)
        let cases = [
            (
                "lossless without DRM becomes AAC",
                caps(true, false, false, false, false, false),
                none,
                caps(false, false, false, false, false, false),
                true,
            ),
            (
                "atmos without DRM becomes AAC",
                caps(false, false, true, false, false, false),
                none,
                caps(false, false, false, false, false, false),
                true,
            ),
            (
                "both without DRM",
                caps(true, false, true, false, false, false),
                none,
                caps(false, false, false, false, false, false),
                true,
            ),
            (
                "lossless with DRM is untouched",
                caps(true, false, false, false, false, false),
                ready,
                caps(true, false, false, false, false, false),
                false,
            ),
            (
                "atmos with DRM is untouched",
                caps(false, false, true, false, false, false),
                ready,
                caps(false, false, true, false, false, false),
                false,
            ),
            (
                "AAC request is untouched",
                caps(false, false, false, false, false, false),
                none,
                caps(false, false, false, false, false, false),
                false,
            ),
            (
                "music video does not need FairPlay",
                caps(true, false, false, true, false, false),
                none,
                caps(false, false, false, true, false, false),
                true,
            ),
            (
                "playlist flags survive",
                caps(true, false, false, false, true, true),
                none,
                caps(false, false, false, false, true, true),
                true,
            ),
            (
                "hi-res with DRM ready is untouched",
                caps(true, true, false, false, false, false),
                ready_hi,
                caps(true, true, false, false, false, false),
                false,
            ),
            (
                "hi-res without DRM becomes AAC",
                caps(true, true, false, false, false, false),
                none,
                caps(false, false, false, false, false, false),
                true,
            ),
            (
                "hi-res the engine disallows keeps lossless",
                caps(true, true, false, false, false, false),
                ready,
                caps(true, false, false, false, false, false),
                true,
            ),
            (
                "hi-res without lossless is dropped",
                caps(false, true, false, false, false, false),
                ready_hi,
                caps(false, false, false, false, false, false),
                true,
            ),
        ];
        for (name, input, have, want, dropped) in cases {
            assert_eq!(downgrade_export_capabilities(input, &have), (want, dropped), "{name}");
        }
    }

    #[test]
    fn retry_without_tokens_is_unauthorised() {
        assert_eq!(call("POST", "/api/v1/export/j/retry", "").status, 401);
    }
}
