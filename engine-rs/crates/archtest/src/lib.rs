//! `engine/core/archtest`: the engine's import-boundary invariants, checked on the crate graph. Go reads them with
//! `go list`; here they come from `cargo metadata`, normal dependencies only (a dev-dependency is not an import of the
//! shipped code, just as `go list -deps` leaves test imports out).

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;
    use std::process::Command;

    /// crate name to its direct normal dependencies, for the workspace's own crates.
    fn graph() -> BTreeMap<String, BTreeSet<String>> {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let out = Command::new(cargo)
            .args(["metadata", "--format-version", "1", "--no-deps", "--offline"])
            .current_dir(root())
            .output()
            .expect("cargo metadata runs");
        assert!(
            out.status.success(),
            "cargo metadata failed (possible dependency cycle):\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let mut g = BTreeMap::new();
        for p in v["packages"].as_array().unwrap() {
            let deps = p["dependencies"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| d["kind"].is_null()) // normal dependencies only
                .map(|d| d["name"].as_str().unwrap().to_owned())
                .collect();
            g.insert(p["name"].as_str().unwrap().to_owned(), deps);
        }
        g
    }

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// `deps`: everything a crate depends on, transitively (workspace crates only).
    fn deps(g: &BTreeMap<String, BTreeSet<String>>, c: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut todo = vec![c.to_owned()];
        while let Some(n) = todo.pop() {
            for d in g.get(&n).into_iter().flatten() {
                if g.contains_key(d) && seen.insert(d.clone()) {
                    todo.push(d.clone());
                }
            }
        }
        seen
    }

    fn direct<'a>(g: &'a BTreeMap<String, BTreeSet<String>>, c: &str) -> &'a BTreeSet<String> {
        g.get(c).unwrap_or_else(|| panic!("no crate {c}"))
    }

    /// Crates other than `c` itself that import `target` directly.
    fn importers(g: &BTreeMap<String, BTreeSet<String>>, target: &str) -> Vec<String> {
        g.iter()
            .filter(|(_, d)| d.contains(target))
            .map(|(n, _)| n.clone())
            .collect()
    }

    #[test]
    fn only_fairplay_imports_streams() {
        let g = graph();
        // The server crate composes the engine, as `package main` does in Go (it is not among `engine/core/...`).
        let bad: Vec<_> = importers(&g, "bad-apple-streams")
            .into_iter()
            .filter(|c| c != "bad-apple-fairplay" && c != "bad-apple-server")
            .collect();
        assert!(
            bad.is_empty(),
            "{bad:?} directly import bad-apple-streams; only bad-apple-fairplay may"
        );
        assert!(
            direct(&g, "bad-apple-fairplay").contains("bad-apple-streams"),
            "bad-apple-fairplay no longer imports bad-apple-streams"
        );
    }

    #[test]
    fn playback_apple_and_hls_do_not_import_streams() {
        let g = graph();
        for c in ["bad-apple-playback", "bad-apple-apple", "bad-apple-hls"] {
            assert!(
                !direct(&g, c).contains("bad-apple-streams"),
                "{c} must not directly import bad-apple-streams"
            );
        }
    }

    #[test]
    fn media_has_no_apple_specific_dependencies() {
        let g = graph();
        // `core/media` is the provider-agnostic abstraction; here it lives in bad-apple-core.
        for dep in deps(&g, "bad-apple-core") {
            for bad in ["apple", "ampapi", "streams", "fairplay"] {
                assert!(
                    !dep.contains(bad),
                    "bad-apple-core depends on {dep:?} (contains {bad:?})"
                );
            }
        }
    }

    #[test]
    fn the_crate_graph_has_no_cycles() {
        // `cargo metadata` has already refused a cycle; this is the same check on the graph itself (Kahn's algorithm).
        let g = graph();
        let mut incoming: BTreeMap<&str, usize> = g.keys().map(|k| (k.as_str(), 0)).collect();
        for (c, d) in &g {
            incoming.insert(c.as_str(), d.iter().filter(|x| g.contains_key(*x)).count());
        }
        let mut ready: Vec<&str> = incoming.iter().filter(|(_, n)| **n == 0).map(|(c, _)| *c).collect();
        let mut done = 0;
        while let Some(c) = ready.pop() {
            done += 1;
            for (o, d) in &g {
                if d.contains(c) {
                    let n = incoming.get_mut(o.as_str()).unwrap();
                    *n -= 1;
                    if *n == 0 {
                        ready.push(o.as_str());
                    }
                }
            }
        }
        assert_eq!(done, g.len(), "the workspace crates form a cycle");
    }

    #[test]
    fn no_engine_crate_imports_the_server() {
        // A frontend depends on the engine, never the reverse.
        let g = graph();
        let bad = importers(&g, "bad-apple-server");
        assert!(
            bad.is_empty(),
            "{bad:?} depend on bad-apple-server (the binary must not be imported by the engine)"
        );
    }

    #[test]
    fn drm_does_not_import_fairplay() {
        let g = graph();
        assert!(
            !deps(&g, "bad-apple-drm").contains("bad-apple-fairplay"),
            "bad-apple-drm must not depend on bad-apple-fairplay"
        );
    }

    #[test]
    fn fairplay_does_not_import_drm() {
        let g = graph();
        assert!(
            !deps(&g, "bad-apple-fairplay").contains("bad-apple-drm"),
            "bad-apple-fairplay must not depend on bad-apple-drm"
        );
    }

    #[test]
    fn no_engine_crate_uses_a_tui_dependency() {
        let g = graph();
        let tui = [
            "dialoguer",
            "inquire",
            "comfy-table",
            "prettytable",
            "colored",
            "owo-colors",
            "crossterm",
            "ratatui",
            "indicatif",
        ];
        for (c, d) in &g {
            for bad in tui {
                assert!(!d.contains(bad), "{c} depends on {bad:?} (a TUI-only dependency)");
            }
        }
    }

    #[test]
    fn the_cli_config_is_not_imported_by_engine_crates() {
        // `utils/config` is the CLI's ConfigSet. Here it is `bad_apple_core::config`: only the server may use it.
        let crates = root().join("crates");
        for e in std::fs::read_dir(crates).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if matches!(name.as_str(), "core" | "server" | "archtest") {
                continue;
            }
            let mut stack = vec![e.path().join("src")];
            while let Some(d) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else { continue };
                for f in rd.flatten() {
                    let p = f.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().is_some_and(|x| x == "rs") {
                        let text = std::fs::read_to_string(&p).unwrap();
                        assert!(
                            !text.contains("bad_apple_core::config"),
                            "{} directly imports bad_apple_core::config (CLI config must not be an engine dependency)",
                            p.display()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn only_fairplay_imports_alacstream() {
        let g = graph();
        let bad: Vec<_> = importers(&g, "bad-apple-alacstream")
            .into_iter()
            .filter(|c| c != "bad-apple-fairplay" && c != "bad-apple-server")
            .collect();
        assert!(
            bad.is_empty(),
            "{bad:?} directly import bad-apple-alacstream; only bad-apple-fairplay may"
        );
    }

    #[test]
    fn export_does_not_import_engine_internals() {
        let g = graph();
        let imports = direct(&g, "bad-apple-export");
        for bad in ["bad-apple-apple", "bad-apple-hls", "bad-apple-fairplay"] {
            assert!(
                !imports.contains(bad),
                "bad-apple-export directly imports {bad:?}; use bad-apple-playback's API instead"
            );
        }
    }
}
