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

/// Phones and tablets.
pub fn is_mobile() -> bool {
    cfg!(target_os = "android")
}

/// A folder the user can reach with a file manager (saved reports):
/// the app's folder on shared storage on Android, the data folder elsewhere.
pub fn user_files_dir() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        crate::android::external_data_dir().or_else(crate::android::internal_data_dir)
    }
    #[cfg(not(target_os = "android"))]
    {
        storage_dir()
    }
}

/// Touch mode is on by default on phones/tablets.
pub fn default_touch() -> bool {
    cfg!(target_os = "android")
}

/// Use the device's native scale so compact layouts have room for the viewport.
pub fn default_ui_scale() -> f32 {
    1.0
}
