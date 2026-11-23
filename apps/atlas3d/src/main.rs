//! ATLAS 3D — desktop binary (thin wrapper over the `atlas3d` library,
//! which also builds as the Android `cdylib`).
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    atlas3d::run()
}
