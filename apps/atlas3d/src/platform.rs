//! Small platform differences between desktop and Android.
use std::path::PathBuf;

/// Folder for autosaves and recovery files.
///
/// `eframe::storage_dir` returns `None` on Android, so there we use the
/// app-private files directory captured at startup (see `android.rs`).
pub fn storage_dir() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        crate::android::internal_data_dir()
    }
    #[cfg(not(target_os = "android"))]
    {
        eframe::storage_dir(crate::app::APP_NAME)
    }
}

/// Touch mode is on by default on phones/tablets.
pub fn default_touch() -> bool {
    cfg!(target_os = "android")
}

/// Viewport effects quality: Medium on phones/tablets, High on desktop.
pub fn default_quality() -> atlas_core::look::Quality {
    if cfg!(target_os = "android") {
        atlas_core::look::Quality::Medium
    } else {
        atlas_core::look::Quality::High
    }
}

/// Use the device's native scale so compact layouts have room for the viewport.
pub fn default_ui_scale() -> f32 {
    1.0
}
