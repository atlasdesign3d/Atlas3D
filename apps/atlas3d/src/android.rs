//! Android entry point (`android_main`) and app-storage paths.
//!
//! The app runs as a `NativeActivity` (see `[package.metadata.android]` in
//! Cargo.toml); eframe receives the `AndroidApp` through
//! `NativeOptions::android_app`. Files live in app-specific directories, so
//! no storage permission is needed.

use std::path::PathBuf;
use std::sync::OnceLock;

static INTERNAL_DIR: OnceLock<PathBuf> = OnceLock::new();
static EXTERNAL_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

/// App-private files directory. Set during startup, before the UI runs.
pub fn internal_data_dir() -> Option<PathBuf> {
    INTERNAL_DIR.get().cloned()
}

/// App-specific directory on shared storage, if the device has one mounted.
pub fn external_data_dir() -> Option<PathBuf> {
    EXTERNAL_DIR.get().cloned().flatten()
}

/// Called by `NativeActivity` on startup (`android-activity` wires the
/// `ANativeActivity_onCreate` glue for us).
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info));
    std::panic::set_hook(Box::new(|info| {
        log::error!("panic: {info}");
    }));

    // Practically infallible on a real device; if it ever fails, say so
    // loudly instead of silently writing into a read-only directory.
    let internal = app.internal_data_path().unwrap_or_else(|| {
        log::error!("internal_data_path() is missing; falling back to the current directory");
        PathBuf::from(".")
    });
    let _ = std::fs::create_dir_all(&internal);
    let _ = INTERNAL_DIR.set(internal.clone());
    let external = app.external_data_path();
    if let Some(dir) = &external {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = EXTERNAL_DIR.set(external);
    // Error log file + panic capture (chains to the hook above).
    crate::stability::install();
    log::info!("ATLAS 3D starting, files at {}", internal.display());

    let mut options = crate::native_options();
    // eframe has no default storage dir on Android, so point its file
    // storage (used for preferences) at the app-private directory.
    options.persistence_path = Some(internal.join("prefs.ron"));
    options.android_app = Some(app);
    let run = || eframe::run_native(crate::app::APP_NAME, options, Box::new(|cc| Ok(Box::new(crate::app::App::new(cc)))));
    if let Err(e) = run() {
        log::error!("eframe exited with an error: {e:?}");
    }
}
