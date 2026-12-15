//! The route gate checks the shared Go/Rust route contract and the Rust-only direct output routes.
//! The differential harness (`scripts/diff_engines.py`) exercises the shared contract against both engines.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::engine::Engine;
use crate::handlers::{RUST_ONLY, register_all};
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

fn mux(fonts: bool) -> Mux<crate::app::Handler> {
    let e = Arc::new(Engine::bare(20025));
    let mut m = Mux::new();
    register_all(&e, &mut m, fonts.then(|| std::path::PathBuf::from("fonts")));
    m
}

#[test]
fn the_registered_routes_are_the_contract_exactly() {
    let rows = contract("routes.json");
    let mut want: BTreeSet<String> = rows
        .iter()
        .map(|r| r["pattern"].as_str().expect("pattern").to_owned())
        .collect();
    assert_eq!(want.len(), rows.len(), "a pattern appears twice in routes.json");
    assert_eq!(rows.iter().filter(|r| r["class"] == "api").count(), 69);
    assert_eq!(rows.iter().filter(|r| r["class"] == "static").count(), 1);
    for (method, path) in RUST_ONLY {
        assert!(
            want.insert(format!("{method} {path}")),
            "Rust-only route overlaps the shared contract"
        );
    }
    let got: BTreeSet<String> = mux(true).patterns().map(str::to_owned).collect();
    assert_eq!(got, want);
    // without a fonts folder the static route is not registered
    assert!(want.remove("/fonts/"));
    assert_eq!(mux(false).patterns().map(str::to_owned).collect::<BTreeSet<_>>(), want);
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
fn the_direct_output_routes_reach_their_own_patterns() {
    let m = mux(true);
    for (method, path) in RUST_ONLY {
        match m.lookup(method, path) {
            Match::Found { pattern, .. } => assert_eq!(pattern, format!("{method} {path}")),
            _ => panic!("{method} {path} does not reach its handler"),
        }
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
