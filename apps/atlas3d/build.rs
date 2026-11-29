//! Embeds the application icon and version info into `atlas3d.exe`.
//! Runs only for Windows targets (also when cross-compiling with `cargo xwin`;
//! `embed-resource` finds `llvm-rc`/`rc.exe`/`windres`).
fn main() {
    println!("cargo:rerun-if-changed=assets/atlas3d.rc");
    println!("cargo:rerun-if-changed=assets/atlas3d.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/atlas3d.rc", embed_resource::NONE).manifest_required().unwrap();
    }
}
