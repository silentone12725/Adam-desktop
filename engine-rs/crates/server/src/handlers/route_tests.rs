//! Ports of the Go `route_wiring_test.go` and `routes_test.go`: every documented route reaches its own pattern, only with its
//! own method, behind the guard, and nothing is registered outside `register_all`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::app::{App, test_request};
use crate::engine::Engine;
use crate::router::Match;

/// The documented API routes: (method, concrete path, pattern), from the checked-in inventory.
fn wired_routes() -> Vec<(String, String, String)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../verification/routes/routes.json");
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).expect("inventory")).expect("json");
    v.as_array()
        .expect("array")
        .iter()
        .map(|r| {
            let (m, p) = (r["method"].as_str().expect("method"), r["path"].as_str().expect("path"));
            let concrete = p.replace("{id}", "abc").replace("{n}", "3").replace("{key}", "abc");
            (m.to_owned(), concrete, format!("{m} {p}"))
        })
        .collect()
}

fn app() -> App {
    let e = Arc::new(Engine::bare(20025));
    let mut a = App::new(e.port);
    crate::handlers::register_all(&e, &mut a.mux, Some(PathBuf::from("fonts")));
    a
}

#[test]
fn every_documented_route_is_registered_with_its_method() {
    let a = app();
    let routes = wired_routes();
    assert_eq!(routes.len(), 95);
    for (method, path, pattern) in routes {
        match a.mux.lookup(&method, &path) {
            Match::Found { pattern: got, .. } => assert_eq!(got, pattern, "{method} {path}"),
            _ => panic!("{method} {path} did not route to {pattern:?}"),
        }
    }
}

#[test]
fn routes_reject_the_wrong_method() {
    let a = app();
    for (_, path, _) in wired_routes() {
        assert!(
            matches!(a.mux.lookup("PATCH", &path), Match::MethodNotAllowed(_)),
            "PATCH {path} matched; only the documented methods may"
        );
    }
}

#[test]
fn every_registered_pattern_is_reached_by_a_sample_request() {
    let a = app();
    let patterns: BTreeSet<String> = a.mux.patterns().map(str::to_owned).collect();
    for p in &patterns {
        let (method, path) = p.split_once(' ').unwrap_or(("GET", p.as_str()));
        let mut path = path.replace("{id}", "abc").replace("{n}", "3").replace("{key}", "abc");
        if path == "/fonts/" {
            path = "/fonts/x.woff2".into();
        }
        match a.mux.lookup(method, &path) {
            Match::Found { pattern, .. } => assert_eq!(pattern, p, "sample request for {p:?}"),
            _ => panic!("sample request for {p:?} was not routed"),
        }
    }
}

#[test]
fn unknown_routes_are_not_found_behind_the_guard() {
    let a = app();
    let r = a.handle(test_request("GET", "/api/v1/nope", "127.0.0.1:20025"));
    assert_eq!(r.status, 404);
    assert_eq!(
        r.get("X-Content-Type-Options"),
        Some("nosniff"),
        "nosniff on every response"
    );
}

#[test]
fn the_guard_wraps_every_route() {
    let a = app();
    for (method, path, _) in wired_routes() {
        let r = a.handle(test_request(&method, &path, "rebind.attacker.example"));
        assert_eq!(r.status, 403, "{method} {path} with a foreign Host");
    }
}

/// Every route goes through `register_all`: no production file outside `handlers/` and the router itself registers one.
#[test]
fn no_route_is_registered_outside_the_handlers() {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).expect("dir").flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&src, &mut files);
    for f in files {
        let rel = f
            .strip_prefix(&src)
            .expect("under src")
            .to_string_lossy()
            .replace('\\', "/");
        if rel.starts_with("handlers/") || rel == "router.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&f).expect("read");
        // Only production code counts: stop at the first test module.
        let production = text.split("#[cfg(test)]").next().unwrap_or("");
        for (n, line) in production.lines().enumerate() {
            assert!(
                !line.contains("mux.handle("),
                "{rel}:{}: registers a route outside the handlers",
                n + 1
            );
        }
    }
}
