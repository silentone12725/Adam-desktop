//! What the updater must know about this build, and the program's icon on Windows (what Explorer, the taskbar and the
//! window show).
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/adam.rc");
    println!("cargo:rerun-if-changed=BUILD_NUMBER");
    println!("cargo:rerun-if-changed=update-key.pub");
    for name in ["ADAM_VERSION", "ADAM_CHANNEL", "ADAM_COMMIT", "ADAM_BUILD_DATE", "ADAM_UPDATE_PUBKEY"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let read = |f: &str| std::fs::read_to_string(f).unwrap_or_default().trim().to_owned();
    let set = |name: &str, value: String| println!("cargo:rustc-env={name}={value}");
    set("ADAM_BUILD_NUMBER", read("BUILD_NUMBER"));
    // `stable` only when a release build says so.
    set("ADAM_BUILD_CHANNEL", std::env::var("ADAM_CHANNEL").unwrap_or_else(|_| "nightly".into()));
    // The container build has no git: the script passes the commit in.
    set(
        "ADAM_BUILD_COMMIT",
        std::env::var("ADAM_COMMIT").ok().filter(|c| !c.is_empty()).unwrap_or_else(|| {
            Command::new("git")
                .args(["rev-parse", "--short", "HEAD"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                .unwrap_or_default()
        }),
    );
    set("ADAM_BUILD_DAY", std::env::var("ADAM_BUILD_DATE").unwrap_or_default());
    // The key updates must be signed with. Overridden only to test updating against a local feed.
    set("ADAM_BUILD_PUBKEY", std::env::var("ADAM_UPDATE_PUBKEY").unwrap_or_else(|_| read("update-key.pub")));
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_resource::compile("assets/adam.rc", embed_resource::NONE).manifest_optional().expect("the icon");
    }
}
