//! The route handlers, one module per Go `handlers_*.go`.

pub mod audioanalysis;
pub mod cache;
pub mod catalog;
pub mod drm;
pub mod export;
pub mod identity;
pub mod library;
pub mod metadata;
pub mod mvprefs;
pub mod playback;
pub mod system;
pub mod vlc;
pub mod vseg;

use crate::app::{Request, Response};
use crate::engine::Engine;

/// `lang`: the first tag of `Accept-Language`, else `en-US`.
pub fn lang(r: &Request) -> String {
    if let Some(al) = r.header("accept-language").filter(|v| !v.is_empty()) {
        let tag = al.split(',').next().unwrap_or("");
        let tag = tag.split(';').next().unwrap_or("").trim();
        if !tag.is_empty() {
            return tag.to_owned();
        }
    }
    "en-US".to_owned()
}

/// `catalogParams`: the storefront (query, then session, then `us`) and the `{id}`, both validated. They are interpolated
/// into amp-api URL paths, so anything else is refused.
#[allow(clippy::result_large_err)]
pub fn catalog_params(e: &Engine, r: &Request) -> Result<(String, String), Response> {
    let id = r.param("id").to_owned();
    let mut sf = r.query("sf");
    if sf.is_empty() {
        sf = e.storefront();
    }
    if sf.is_empty() {
        sf = "us".to_owned();
    }
    if !library::CATALOG_ID_RE.is_match(&id) || !library::CATALOG_ID_RE.is_match(&sf) {
        return Err(Response::error(400, "invalid id or storefront"));
    }
    Ok((sf, id))
}

/// A number as Go's `encoding/json` writes a float64: a whole number has no fraction.
pub fn go_num(v: f64) -> serde_json::Value {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        serde_json::json!(v as i64)
    } else {
        serde_json::json!(v)
    }
}
