//! The Cavern install, step by step, over stand-ins for `git` and `dotnet`. Nothing is downloaded or built. This file is its
//! test starts itself again with `PATH` pointing at the stand-ins.
#![cfg(unix)]

use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use bad_apple_dsp::cavern_install::{build_and_install_to, tool_version};

fn script(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn each_missing_tool_and_failing_step_is_reported_and_a_good_build_is_installed() {
    let Some(bin) = std::env::var_os("ADAM_TEST_FAKE_TOOLS").map(std::path::PathBuf::from) else {
        let bin = tempfile::tempdir().unwrap();
        let again = std::process::Command::new(std::env::current_exe().unwrap())
            .env("ADAM_TEST_FAKE_TOOLS", bin.path())
            .env("PATH", bin.path())
            .status()
            .unwrap();
        assert!(again.success());
        return;
    };
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("cavern").join("CavernPipeServer");
    let steps = RefCell::new(Vec::<String>::new());
    let note = |m: &str| steps.borrow_mut().push(m.to_owned());
    let failure = || build_and_install_to(&dest, &note).unwrap_err().to_string();

    assert!(failure().contains("git is needed"));
    let git = r#"
case "$1" in
  --version) echo "git version 2" ;;
  init) /bin/mkdir -p "$3" ;;
  fetch) if [ -e "$0.offline" ]; then echo "could not resolve host" >&2; exit 1; fi ;;
esac"#;
    script(&bin, "git", git);
    assert_eq!(tool_version("git").as_deref(), Some("git version 2"));
    assert!(failure().contains("was not found"));
    script(&bin, "dotnet", "echo 7.0.100");
    assert!(failure().contains("8.0 or newer is needed (found 7)"));

    script(&bin, "dotnet", "[ \"$1\" = --version ] && echo 8.0.100; exit 0");
    std::fs::write(bin.join("git.offline"), "").unwrap();
    let err = failure();
    assert!(
        err.starts_with("downloading Cavern failed") && err.contains("could not resolve host"),
        "{err}"
    );
    std::fs::remove_file(bin.join("git.offline")).unwrap();
    assert!(failure().contains("produced no CavernPipeServer"));
    assert!(!dest.exists());

    // `dotnet publish ... --output <dir>` leaves the server there.
    let dotnet = r#"
[ "$1" = --version ] && { echo 8.0.100; exit 0; }
for a; do out="$a"; done
/bin/mkdir -p "$out" && echo server > "$out/CavernPipeServer""#;
    script(&bin, "dotnet", dotnet);
    steps.borrow_mut().clear();
    assert_eq!(build_and_install_to(&dest, &note).unwrap(), dest);
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "server\n");
    assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o755);
    assert_eq!(steps.borrow().last().map(String::as_str), Some("installing"));
}
