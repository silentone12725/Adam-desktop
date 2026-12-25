//! The program's icon, on Windows: what Explorer, the taskbar and the window show.
fn main() {
    println!("cargo:rerun-if-changed=assets/adam.rc");
    println!("cargo:rerun-if-env-changed=ADAM_VERSION");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_resource::compile("assets/adam.rc", embed_resource::NONE).manifest_optional().expect("the icon");
    }
}
