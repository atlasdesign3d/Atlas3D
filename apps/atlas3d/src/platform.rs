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

/// …with a larger interface than on desktop (1.5× cropped panels on a
/// 1080p phone, so 1.25× it is).
pub fn default_ui_scale() -> f32 {
    if cfg!(target_os = "android") { 1.25 } else { 1.0 }
}
