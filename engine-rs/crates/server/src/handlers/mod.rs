//! The route handlers, one module per Go `handlers_*.go`.

pub mod audio_output;
pub mod audioanalysis;
pub mod cache;
pub mod catalog;
#[cfg(test)]
mod data_tests;
pub mod debug;
pub mod drm;
pub mod eq;
pub mod export;
pub mod fonts;
pub mod identity;
#[cfg(test)]
mod identity_tests;
pub mod library;
pub mod local_audio;
pub mod metadata;
#[cfg(test)]
mod misc_tests;
pub mod mvprefs;
pub mod pages;
pub mod playback;
pub mod radio;
#[cfg(test)]
mod route_tests;
#[cfg(test)]
mod session_tests;
pub mod system;
pub mod vlc;
pub mod vseg;
#[cfg(test)]
mod vseg_tests;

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

/// Routes only the Rust engine has: the Go contract (`verification/routes`) does not list them and the differential harness
/// never sends them to the Go engine. The direct audio output and the pages for a native client.
#[cfg(test)]
pub(crate) const RUST_ONLY_ROUTES: [&str; 16] = [
    "POST /api/v1/vlc/unqueue",
    "GET /api/v1/library/search",
    "GET /api/v1/audio/output",
    "PUT /api/v1/audio/output",
    "POST /api/v1/audio/local",
    "GET /api/v1/pages/home",
    "GET /api/v1/pages/recommendation/{id}",
    "GET /api/v1/pages/new",
    "GET /api/v1/pages/charts",
    "GET /api/v1/pages/genres",
    "GET /api/v1/pages/search/landing",
    "GET /api/v1/pages/search/suggestions",
    "GET /api/v1/pages/search",
    "GET /api/v1/pages/library",
    "GET /api/v1/pages/library/{kind}",
    "GET /api/v1/pages/history",
];

/// Routes the differential-harness contract (`contract/routes.json`) has no sample request for yet (both engines serve them).
#[cfg(test)]
pub(crate) const NOT_IN_CONTRACT: [&str; 26] = [
    "POST /api/v1/radio/play",
    "GET /api/v1/eq",
    "PUT /api/v1/eq",
    "DELETE /api/v1/eq",
    "GET /api/v1/eq/models",
    "GET /api/v1/eq/targets",
    "GET /api/v1/eq/cache",
    "GET /api/v1/eq/bands",
    "GET /api/v1/eq/response",
    "POST /api/v1/eq/apply",
    "GET /api/v1/eq/export",
    "POST /api/v1/eq/import",
    "GET /api/v1/eq/devices",
    "GET /api/v1/eq/devices/{key}",
    "PUT /api/v1/eq/devices/{key}",
    "DELETE /api/v1/eq/devices/{key}",
    "PUT /api/v1/eq/devices/{key}/alias",
    "PUT /api/v1/eq/output-settings",
    "PUT /api/v1/eq/output",
    "GET /api/v1/eq/backup",
    "PUT /api/v1/eq/backup",
    "PUT /api/v1/eq/active",
    "GET /api/v1/spatial",
    "PUT /api/v1/spatial",
    "GET /api/v1/cavern",
    "POST /api/v1/cavern/install",
];

/// `registerRoutes`: every route, in production order. A fonts folder adds the bundled-fonts file server.
pub fn register_all(
    e: &std::sync::Arc<Engine>,
    mux: &mut crate::router::Mux<crate::app::Handler>,
    fonts_dir: Option<std::path::PathBuf>,
) {
    if let Some(dir) = fonts_dir {
        fonts::register(dir, mux);
    }
    system::register(e, mux);
    playback::register(e, mux);
    vseg::register(e, mux);
    cache::register(e, mux);
    metadata::register(e, mux);
    audioanalysis::register(e, mux);
    export::register(e, mux);
    drm::register(e, mux);
    library::register(e, mux);
    catalog::register(e, mux);
    vlc::register(e, mux);
    radio::register(e, mux);
    audio_output::register(e, mux);
    local_audio::register(e, mux);
    pages::register(e, mux);
    eq::register(e, mux);
    debug::register(mux);
}

#[cfg(test)]
mod inventory_tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The checked-in route inventory of the Go engine (`verification/routes`).
    fn inventory(file: &str) -> BTreeSet<(String, String)> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../verification/routes")
            .join(file);
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).expect("inventory file")).expect("json");
        v.as_array()
            .expect("array")
            .iter()
            .map(|r| {
                (
                    r["method"].as_str().expect("method").to_owned(),
                    r["path"].as_str().expect("path").to_owned(),
                )
            })
            .collect()
    }

    fn registered(fonts: bool) -> BTreeSet<(String, String)> {
        let e = std::sync::Arc::new(Engine::bare(20025));
        let mut mux = crate::router::Mux::new();
        register_all(&e, &mut mux, fonts.then(|| std::path::PathBuf::from("fonts")));
        mux.patterns()
            .filter(|p| !RUST_ONLY_ROUTES.contains(p))
            .map(|p| match p.split_once(' ') {
                Some((m, path)) => (m.to_owned(), path.to_owned()),
                None => ("ANY".to_owned(), p.to_owned()),
            })
            .collect()
    }

    /// The Rust server registers the 95 API routes of the Go engine plus `/fonts/`, and besides them only [`RUST_ONLY_ROUTES`].
    #[test]
    fn the_routes_are_the_go_inventory_exactly() {
        // The Rust-only routes are registered, and are exactly the ones set aside.
        let e = std::sync::Arc::new(Engine::bare(20025));
        let mut mux = crate::router::Mux::new();
        register_all(&e, &mut mux, None);
        for p in RUST_ONLY_ROUTES {
            assert!(mux.patterns().any(|q| q == p), "{p} is not registered");
        }
        let api = inventory("routes.json");
        assert_eq!(api.len(), 95);
        let mut with_fonts = api.clone();
        with_fonts.extend(inventory("static-routes.json"));
        assert_eq!(registered(true), with_fonts);
        assert_eq!(registered(false), api);
    }
}
