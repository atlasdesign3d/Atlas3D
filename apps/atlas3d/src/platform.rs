//! Small platform differences between desktop and Android.
use std::path::PathBuf;

/// Folder for autosaves and recovery files.
///
/// `eframe::storage_dir` returns `None` on Android, so there we use the
/// app-private files directory captured at startup (see `android.rs`).
pub fn storage_dir() -> Option<PathBuf> {
    if std::env::var_os("ATLAS_SHOT").is_some() {
        return Some(std::env::temp_dir().join("atlas3d-projects-selftest"));
    }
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

/// Directory where user projects are stored.
pub fn projects_dir() -> PathBuf {
    let d = storage_dir().unwrap_or_else(|| PathBuf::from(".")).join("Proyectos");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Directory for user models library ("Mis modelos").
pub fn library_dir() -> PathBuf {
    let d = storage_dir().unwrap_or_else(|| PathBuf::from(".")).join("MisModelos");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Directory for downloaded model files.
pub fn downloads_dir() -> PathBuf {
    let d = storage_dir().unwrap_or_else(|| PathBuf::from(".")).join("Descargas");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Directory where files shared from other apps are dropped.
pub fn incoming_dir() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        let d = crate::android::internal_data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("incoming");
        let _ = std::fs::create_dir_all(&d);
        d
    }
    #[cfg(not(target_os = "android"))]
    {
        let d = storage_dir().unwrap_or_else(|| PathBuf::from(".")).join("incoming");
        let _ = std::fs::create_dir_all(&d);
        d
    }
}

/// The folder the web browser saves downloads to (desktop only).
pub fn browser_downloads_dir() -> Option<PathBuf> {
    if is_mobile() {
        return None;
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)?;
    // Linux: honour `XDG_DOWNLOAD_DIR` from user-dirs.dirs.
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    if let Ok(text) = std::fs::read_to_string(config.join("user-dirs.dirs")) {
        for line in text.lines() {
            if let Some(v) = line.trim().strip_prefix("XDG_DOWNLOAD_DIR=") {
                let v = v.trim().trim_matches('"').replace("$HOME", &home.to_string_lossy());
                if !v.is_empty() {
                    return Some(PathBuf::from(v));
                }
            }
        }
    }
    let dir = home.join("Downloads");
    dir.is_dir().then_some(dir)
}
