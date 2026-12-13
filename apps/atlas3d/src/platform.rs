//! Small platform differences between desktop and Android.
use std::path::PathBuf;

/// Folder for autosaves and recovery files.
///
/// `eframe::storage_dir` returns `None` on Android, so there we use the
/// app-private files directory captured at startup (see `android.rs`).
pub fn storage_dir() -> Option<PathBuf> {
    if std::env::var_os("ATLAS_SHOT").is_some() || std::env::var_os("ATLAS_BENCH").is_some() {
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

/// Samples of the window's anti-aliasing for this run. The window picks them
/// when it opens, so the profile chosen last time (saved in a small file) or,
/// the very first time, a guess from the memory and cores decide. `ATLAS_MSAA`
/// overrides it for tests.
pub fn startup_window_msaa() -> u8 {
    static CHOSEN: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *CHOSEN.get_or_init(|| {
        if let Some(n) = std::env::var("ATLAS_MSAA").ok().and_then(|v| v.trim().parse::<u8>().ok()) {
            return n;
        }
        if cfg!(target_os = "android") {
            return 0;
        }
        let saved = window_msaa_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| t.trim().parse::<u8>().ok());
        saved.unwrap_or_else(|| {
            let ram = atlas_core::stability::system_memory().map(|m| m.total_kb / 1024);
            let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
            atlas_core::perf::Profile::detect_pc(ram, cores, "").settings().window_msaa
        })
    })
}

fn window_msaa_file() -> Option<PathBuf> {
    storage_dir().map(|d| d.join("window-msaa.txt"))
}

/// Remembers the window anti-aliasing for the next start. Returns `true`
/// when it differs from the one this run is using (a restart is needed).
pub fn save_window_msaa(samples: u8) -> bool {
    if let Some(f) = window_msaa_file() {
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(f, samples.to_string());
    }
    samples != startup_window_msaa()
}

/// Phones and tablets.
pub fn is_mobile() -> bool {
    cfg!(target_os = "android")
}

/// Opens a web page in the system browser (Android: an `ACTION_VIEW` intent,
/// since the window toolkit has no browser of its own there).
pub fn open_url(ctx: &eframe::egui::Context, url: &str) {
    #[cfg(target_os = "android")]
    {
        let _ = ctx;
        if let Err(e) = crate::android::open_url(url) {
            log::warn!("cannot open {url}: {e}");
        }
    }
    #[cfg(not(target_os = "android"))]
    ctx.open_url(eframe::egui::OpenUrl::new_tab(url));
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

/// Directory for user-authored `.atlas-fx` packages ("My Effects").
pub fn fx_library_dir() -> PathBuf {
    let d = storage_dir().unwrap_or_else(|| PathBuf::from(".")).join("fx");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Directory for quick-saved renders and 1-click turntables.
pub fn renders_dir() -> PathBuf {
    let d = user_files_dir()
        .or_else(storage_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("renders");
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
