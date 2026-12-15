//! The route gate: the routes the real assembly (`register_all`) puts on the mux are exactly the rows of
//! `contract/routes.json` (69 API routes and `/fonts/`), so a route cannot be added or dropped silently. The same file feeds
//! the differential harness (`scripts/diff_engines.py`), which sends each row's sample request to both engines.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::engine::Engine;
use crate::handlers::register_all;
use crate::router::{Match, Mux};

fn contract(file: &str) -> Vec<serde_json::Value> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../contract")
        .join(file);
    serde_json::from_slice::<serde_json::Value>(&std::fs::read(path).expect("contract file"))
        .expect("json")
        .as_array()
        .expect("array")
        .clone()
}

/// Routes only the Rust engine has (the direct audio output): the Go engine never gets them, so they are not in the
/// contract the two engines are compared by.
const RUST_ONLY: [&str; 3] = [
    "GET /api/v1/audio/output",
    "PUT /api/v1/audio/output",
    "POST /api/v1/audio/local",
];

fn mux(fonts: bool) -> Mux<crate::app::Handler> {
    let e = Arc::new(Engine::bare(20025));
    let mut m = Mux::new();
    register_all(&e, &mut m, fonts.then(|| std::path::PathBuf::from("fonts")));
    m
}

#[test]
fn the_registered_routes_are_the_contract_exactly() {
    let rows = contract("routes.json");
    let want: BTreeSet<String> = rows
        .iter()
        .map(|r| r["pattern"].as_str().expect("pattern").to_owned())
        .collect();
    assert_eq!(want.len(), rows.len(), "a pattern appears twice in routes.json");
    assert_eq!(rows.iter().filter(|r| r["class"] == "api").count(), 69);
    assert_eq!(rows.iter().filter(|r| r["class"] == "static").count(), 1);
    let got: BTreeSet<String> = mux(true)
        .patterns()
        .filter(|p| !RUST_ONLY.contains(p))
        .map(str::to_owned)
        .collect();
    assert_eq!(got, want);
    // without a fonts folder the static route is not registered
    let api: BTreeSet<String> = rows
        .iter()
        .filter(|r| r["class"] == "api")
        .map(|r| r["pattern"].as_str().expect("pattern").to_owned())
        .collect();
    let bare: BTreeSet<String> = mux(false)
        .patterns()
        .filter(|p| !RUST_ONLY.contains(p))
        .map(str::to_owned)
        .collect();
    assert_eq!(bare, api);
}

#[test]
fn every_sample_request_reaches_its_own_pattern() {
    let m = mux(true);
    for r in contract("routes.json") {
        let pattern = r["pattern"].as_str().expect("pattern");
        let req = &r["request"];
        let method = req["method"].as_str().expect("method");
        let path = req["path"].as_str().expect("path");
        let path = path.split('?').next().expect("path");
        match m.lookup(method, path) {
            Match::Found { pattern: p, .. } => assert_eq!(p, pattern, "{method} {path}"),
            _ => panic!("{method} {path} does not reach {pattern}"),
        }
        assert_eq!(
            r["mutating"],
            serde_json::json!(method != "GET" && r["class"] == "api"),
            "{pattern}"
        );
    }
}

#[test]
fn the_debug_routes_are_not_ported() {
    let m = mux(true);
    let registered: Vec<&str> = m.patterns().collect();
    for r in contract("debug-routes.json") {
        assert_eq!(r["class"], "debug");
        assert_eq!(r["ported"], false);
        assert!(!registered.contains(&r["pattern"].as_str().expect("pattern")));
    }
}
