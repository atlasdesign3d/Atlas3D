//! File dialogs: native (rfd) on desktop, an in-app browser on Android.
//!
//! rfd has no Android backend, so there each `request_*` function opens a
//! [`FileBrowser`] window over the app's own storage instead of returning a
//! path, and the action completes when [`poll_browser`] reports the pick.
//! Everything stays inside app-specific directories, so no storage
//! permission is needed.

use crate::app::App;
#[cfg(target_os = "android")]
use std::path::PathBuf;

// ------------------------------------------------------------ desktop

/// Open dialog → load the picked `.atlas` scene.
#[cfg(not(target_os = "android"))]
pub fn request_open_scene(app: &mut App) {
    if let Some(p) = rfd::FileDialog::new().add_filter("ATLAS 3D", &["atlas"]).pick_file() {
        app.load_path(p);
    }
}

/// Save dialog → [`App::save_to`].
#[cfg(not(target_os = "android"))]
pub fn request_save_scene(app: &mut App) {
    let suggested = app.suggested_scene_name();
    if let Some(p) = rfd::FileDialog::new().add_filter("ATLAS 3D", &["atlas"]).set_file_name(suggested).save_file() {
        app.save_to(if p.extension().is_none() { p.with_extension("atlas") } else { p });
    }
}

/// Import dialog → [`App::import_path`].
#[cfg(not(target_os = "android"))]
pub fn request_import(app: &mut App) {
    use crate::tr;
    let Some(p) = rfd::FileDialog::new().add_filter(tr("3D models"), &atlas_core::io::IMPORT_EXTS).pick_file() else {
        return;
    };
    app.import_path(&p);
}

/// Export dialog → [`App::export_to`].
#[cfg(not(target_os = "android"))]
pub fn request_export(app: &mut App, ext: &str) {
    let suggested = format!("{}.{ext}", app.export_stem());
    if let Some(p) = rfd::FileDialog::new().add_filter(ext.to_uppercase(), &[ext]).set_file_name(suggested).save_file() {
        app.export_to(ext, p);
    }
}

/// Render dialog: folder pick for animations, then [`App::begin_render`].
#[cfg(not(target_os = "android"))]
pub fn request_begin_render(app: &mut App, anim: bool) {
    use crate::tr;
    let dir = if anim {
        match rfd::FileDialog::new().set_title(tr("Choose a folder for the frames")).pick_folder() {
            Some(d) => Some(d),
            None => return,
        }
    } else {
        None
    };
    app.begin_render(anim, dir);
}

/// Save-render dialog → [`App::save_render_to`].
#[cfg(not(target_os = "android"))]
pub fn request_save_render(app: &mut App) {
    let Some(p) = rfd::FileDialog::new().add_filter("PNG", &["png"]).set_file_name("render.png").save_file() else {
        return;
    };
    app.save_render_to(p);
}

/// Save-bake dialog → [`crate::ui_bake::save_to`].
#[cfg(not(target_os = "android"))]
pub fn request_save_bake(app: &mut App) {
    let Some(p) = rfd::FileDialog::new().add_filter("PNG", &["png"]).set_file_name("bake.png").save_file() else {
        return;
    };
    crate::ui_bake::save_to(app, p);
}

// ------------------------------------------------------------ Android

#[cfg(target_os = "android")]
#[derive(Clone, Copy)]
pub enum MediaFile {
    Sound,
    Video,
    Gif,
    Mp4,
}

/// What the in-app browser was opened for; decides the filter, the
/// confirm button and which [`App`] continuation runs on a pick.
#[cfg(target_os = "android")]
#[derive(Clone)]
pub enum BrowserKind {
    Backup { export: bool },
    OpenScene,
    Panorama,
    HomeBackground,
    Unity,
    Texture { object: atlas_core::scene::ObjId, tag: &'static str },
    SaveScene { suggested: String },
    Import,
    ImportPcf,
    Media { file: MediaFile, suggested: Option<String> },
    Export { ext: String, suggested: String },
    FramesDir,
    SavePng { suggested: String },
    SaveBake { suggested: String },
    UvTemplate { suggested: String },
}

#[cfg(target_os = "android")]
impl BrowserKind {
    fn title(&self) -> String {
        use crate::tr;
        match self {
            BrowserKind::Backup { export } => if *export { tr("Export Project Backup…") } else { tr("Import Project Backup…") }.into(),
            BrowserKind::Unity => tr("Import Unity Project…").into(),
            BrowserKind::OpenScene => tr("Open scene").into(),
            BrowserKind::Media { file, .. } => match file {
                MediaFile::Sound => tr("Audio"),
                MediaFile::Video => tr("Videos and images"),
                MediaFile::Gif => tr("Render Animation as GIF…"),
                MediaFile::Mp4 => tr("Render Animation as MP4…"),
            }.into(),
            BrowserKind::Panorama | BrowserKind::HomeBackground | BrowserKind::Texture { .. } => tr("Choose image…").into(),
            BrowserKind::SaveScene { .. } => tr("Save scene").into(),
            BrowserKind::Import => tr("Import model").into(),
            BrowserKind::ImportPcf => tr("SFM particles").into(),
            BrowserKind::Export { .. } => tr("Export model").into(),
            BrowserKind::FramesDir => tr("Choose a folder for the frames").into(),
            BrowserKind::UvTemplate { .. } | BrowserKind::SavePng { .. } | BrowserKind::SaveBake { .. } => tr("Save Image…").into(),
        }
    }

    /// Suggested file name for the save modes.
    fn suggested(&self) -> Option<&str> {
        match self {
            BrowserKind::Backup { export: true } => Some("ATLAS3D.zip"),
            BrowserKind::Media { suggested, .. } => suggested.as_deref(),
            BrowserKind::UvTemplate { suggested } | BrowserKind::SaveScene { suggested } | BrowserKind::Export { suggested, .. } | BrowserKind::SavePng { suggested } | BrowserKind::SaveBake { suggested } => Some(suggested),
            _ => None,
        }
    }

    /// Pics a folder (render frames) instead of a file.
    fn wants_dir(&self) -> bool {
        matches!(self, BrowserKind::FramesDir)
    }

    /// Whether a file is shown (and pickable) in this mode.
    fn accepts(&self, path: &std::path::Path) -> bool {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        match self {
            BrowserKind::Backup { .. } => ext.eq_ignore_ascii_case("zip"),
            BrowserKind::Unity => path.file_name().is_some_and(|s| s == "scene.json"),
            BrowserKind::OpenScene => ext.eq_ignore_ascii_case("atlas"),
            BrowserKind::HomeBackground => ["png", "jpg", "jpeg", "gif"].iter().any(|e| ext.eq_ignore_ascii_case(e)),
            BrowserKind::Panorama | BrowserKind::Texture { .. } => ["png", "jpg", "jpeg", "hdr"].iter().any(|e| ext.eq_ignore_ascii_case(e)),
            BrowserKind::ImportPcf => ext.eq_ignore_ascii_case("pcf"),
            BrowserKind::Media { file, .. } => {
                let extensions: &[&str] = match file {
                    MediaFile::Sound => &atlas_core::audio::AUDIO_EXTS,
                    MediaFile::Video => &["png", "jpg", "jpeg", "gif", "mp4", "mov", "webm", "mkv", "avi"],
                    MediaFile::Gif => &["gif"],
                    MediaFile::Mp4 => &["mp4"],
                };
                extensions.iter().any(|candidate| ext.eq_ignore_ascii_case(candidate))
            }
            BrowserKind::Import => atlas_core::io::IMPORT_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e)),
            _ => true,
        }
    }

    /// Makes sure a saved file keeps its extension, then runs the action.
    fn apply(&self, app: &mut App, mut path: std::path::PathBuf) {
        let want = match self {
            BrowserKind::Backup { export: true } => Some("zip"),
            BrowserKind::SaveScene { .. } => Some("atlas"),
            BrowserKind::Export { ext, .. } => Some(ext.as_str()),
            BrowserKind::UvTemplate { .. } | BrowserKind::SavePng { .. } | BrowserKind::SaveBake { .. } => Some("png"),
            _ => None,
        };
        if let Some(ext) = want {
            if path.extension().is_none() {
                path.set_extension(ext);
            }
        }
        match self {
            BrowserKind::Backup { export } => if *export { app.export_backup(&path); } else { app.import_backup(&path); },
            BrowserKind::Unity => { if let Some(dir) = path.parent() { app.import_unity(dir); } },
            BrowserKind::OpenScene => app.load_path(path),
            BrowserKind::HomeBackground => app.set_home_background(&path),
            BrowserKind::Panorama => {
                if crate::textures::TextureCache::load_slot(&mut app.scene.look.panorama,&path).is_some() { app.label("Look"); }
            }
            BrowserKind::Texture { object, tag } => {
                if let Some(object) = app.scene.get_mut(*object) {
                    let slot = match *tag {
                        "base" => &mut object.material.base_tex,
                        "normal" => &mut object.material.normal_tex,
                        "rough" => &mut object.material.rough_tex,
                        "metal" => &mut object.material.metal_tex,
                        "ao" => &mut object.material.ao_tex,
                        "height" => &mut object.material.height_tex,
                        _ => &mut object.material.emit_tex,
                    };
                    if crate::textures::TextureCache::load_slot(slot, &path).is_some() {
                        app.label("Material");
                    }
                }
            }
            BrowserKind::SaveScene { .. } => {
                app.save_to(path);
            }
            BrowserKind::Import => app.import_path(&path),
            BrowserKind::ImportPcf => app.import_pcf(&path),
            BrowserKind::Media { file, .. } => match file {
                MediaFile::Sound => app.add_sound_from_path(path),
                MediaFile::Video => app.add_video_from_path(path),
                MediaFile::Gif => app.render_gif_to(path),
                MediaFile::Mp4 => app.render_mp4_to(path),
            },
            BrowserKind::Export { ext, .. } => app.export_to(ext, path),
            BrowserKind::FramesDir => app.begin_render(true, Some(path)),
            BrowserKind::SavePng { .. } => app.save_render_to(path),
            BrowserKind::SaveBake { .. } => crate::ui_bake::save_to(app, path),
            BrowserKind::UvTemplate { .. } => crate::ui_uv::request_template_save(app, path),
        }
    }
}

/// Outcome of one [`FileBrowser::show`] call.
#[cfg(target_os = "android")]
pub enum BrowserDone {
    Picked(BrowserKind, std::path::PathBuf),
    /// Use the Android system picker (SAF) for this kind instead.
    System(BrowserKind),
    Cancelled,
}

/// What the system picker was opened for (one at a time).
#[cfg(target_os = "android")]
enum SafPending {
    Open(BrowserKind),
    Save,
}

#[cfg(target_os = "android")]
static SAF_PENDING: std::sync::Mutex<Option<SafPending>> = std::sync::Mutex::new(None);

#[cfg(target_os = "android")]
impl BrowserKind {
    /// Save modes whose file is written synchronously, so it can be
    /// handed to the system "save as" picker right after.
    fn system_save(&self) -> bool {
        matches!(self, BrowserKind::Export { .. } | BrowserKind::SavePng { .. } | BrowserKind::SaveBake { .. } | BrowserKind::UvTemplate { .. } | BrowserKind::Backup { export: true })
    }

    /// Open modes that can use the system picker.
    fn system_open(&self) -> bool {
        self.suggested().is_none() && !self.wants_dir() && !matches!(self, BrowserKind::Unity)
    }
}

/// Starts the system picker for `kind`; reports problems as a toast.
#[cfg(target_os = "android")]
fn start_system_picker(app: &mut App, kind: BrowserKind) {
    use crate::tr;
    if kind.system_open() {
        match crate::android_saf::pick(matches!(kind, BrowserKind::Import), &[]) {
            Ok(()) => *SAF_PENDING.lock().unwrap() = Some(SafPending::Open(kind)),
            Err(e) => app.toast(format!("{}: {e}", tr("System picker is not available"))),
        }
    } else if let Some(name) = kind.suggested().map(str::to_string) {
        let Some(dir) = crate::android::internal_data_dir().map(|d| d.join("saf").join("out")) else { return };
        let _ = std::fs::remove_dir_all(&dir);
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let tmp = dir.join(&name);
        kind.apply(app, tmp.clone());
        if !tmp.exists() {
            return; // `apply` already told the user why
        }
        let mime = match tmp.extension().and_then(|e| e.to_str()).unwrap_or("") {
            "png" => "image/png",
            "zip" => "application/zip",
            "glb" => "model/gltf-binary",
            _ => "application/octet-stream",
        };
        match crate::android_saf::save(&name, mime, &tmp) {
            Ok(()) => *SAF_PENDING.lock().unwrap() = Some(SafPending::Save),
            Err(e) => app.toast(format!("{}: {e}", tr("System picker is not available"))),
        }
    }
}

/// Runs the result of the system picker once it arrives.
#[cfg(target_os = "android")]
fn poll_system_picker(app: &mut App) {
    use crate::tr;
    use atlas_core::incoming::SafEvent;
    if SAF_PENDING.lock().unwrap().is_none() {
        return;
    }
    let Some(event) = crate::android_saf::poll() else { return };
    let pending = SAF_PENDING.lock().unwrap().take();
    match (event, pending) {
        (SafEvent::Picked(dir), Some(SafPending::Open(kind))) => {
            if matches!(kind, BrowserKind::Import) {
                // Same pipeline as shared files: model + textures together.
                let batch = crate::platform::incoming_dir().join(format!("b_{}", dir.file_name().and_then(|n| n.to_str()).unwrap_or("p")));
                let _ = std::fs::create_dir_all(crate::platform::incoming_dir());
                if std::fs::rename(&dir, &batch).is_err() {
                    app.toast(tr("Could not read the chosen files"));
                }
            } else if let Some(file) = atlas_core::incoming::files_in(&dir).into_iter().next() {
                kind.apply(app, file);
            }
        }
        (SafEvent::Saved(name), _) => app.toast(format!("{} {name}", tr("Saved"))),
        (SafEvent::Failed(e), _) => app.toast(format!("{}: {e}", tr("System picker is not available"))),
        _ => {}
    }
}

#[cfg(target_os = "android")]
struct Entry {
    name: String,
    path: std::path::PathBuf,
    is_dir: bool,
}

/// Touch-friendly file browser over the app's own storage.
#[cfg(target_os = "android")]
pub struct FileBrowser {
    kind: BrowserKind,
    roots: Vec<(String, std::path::PathBuf)>,
    root_idx: usize,
    dir: std::path::PathBuf,
    file_name: String,
    selected: Option<std::path::PathBuf>,
    entries: Vec<Entry>,
    error: Option<String>,
}

#[cfg(target_os = "android")]
impl FileBrowser {
    fn new(kind: BrowserKind) -> Self {
        use crate::tr;
        let mut roots = Vec::new();
        if let Some(dir) = crate::android::internal_data_dir() {
            roots.push((tr("App files").to_string(), dir));
        }
        if let Some(dir) = crate::android::external_data_dir() {
            roots.push((tr("Shared files").to_string(), dir));
        }
        if roots.is_empty() {
            roots.push((tr("App files").to_string(), std::path::PathBuf::from(".")));
        }
        // Canonicalize once so the containment check in `go_to` compares
        // like with like (`/data/user/0` vs `/data/data`, symlinks, …).
        for (_, dir) in &mut roots {
            if let Ok(c) = std::fs::canonicalize(&dir) {
                *dir = c;
            }
        }
        let dir = roots[0].1.clone();
        let file_name = kind.suggested().unwrap_or("").to_string();
        let mut b = Self { kind, roots, root_idx: 0, dir, file_name, selected: None, entries: Vec::new(), error: None };
        b.refresh();
        b
    }

    fn refresh(&mut self) {
        use crate::tr;
        self.selected = None;
        self.error = None;
        let mut entries = Vec::new();
        match std::fs::read_dir(&self.dir) {
            Ok(rd) => {
                for e in rd.flatten() {
                    let path = e.path();
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') {
                        continue;
                    }
                    let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
                    if !is_dir && (self.kind.wants_dir() || !self.kind.accepts(&path)) {
                        continue;
                    }
                    entries.push(Entry { name, path, is_dir });
                }
                entries.sort_by_key(|a| (!a.is_dir, a.name.to_lowercase()));
            }
            Err(_) => self.error = Some(tr("Cannot read this folder").into()),
        }
        self.entries = entries;
    }

    fn go_to(&mut self, dir: std::path::PathBuf) {
        // Stay inside app storage even if a directory is a symlink
        // pointing elsewhere.
        let canonical = std::fs::canonicalize(&dir).unwrap_or(dir);
        let inside = self.roots.iter().any(|(_, r)| canonical.starts_with(r));
        if inside {
            self.dir = canonical;
            self.refresh();
        }
    }

    /// Draws the window; returns a result once the user picks or cancels.
    pub fn show(&mut self, ctx: &eframe::egui::Context) -> Option<BrowserDone> {
        use crate::tr;
        use eframe::egui;
        let mut open = true;
        let mut done = None;
        let title = self.kind.title();
        let win = egui::Window::new(title).collapsible(false).resizable(true).default_size([430.0, 500.0]).open(&mut open);
        crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
            // Storage roots.
            if self.roots.len() > 1 {
                ui.horizontal(|ui| {
                    for (i, (label, _)) in self.roots.clone().iter().enumerate() {
                        if ui.selectable_label(self.root_idx == i, label).clicked() {
                            self.root_idx = i;
                            self.go_to(self.roots[i].1.clone());
                        }
                    }
                });
                ui.separator();
            }
            // Current folder + up.
            ui.horizontal(|ui| {
                let at_root = Some(&self.dir) == self.roots.get(self.root_idx).map(|(_, d)| d);
                if ui.add_enabled(!at_root, egui::Button::new(format!("↑ {}", tr("Up")))).clicked() {
                    if let Some(parent) = self.dir.parent() {
                        self.go_to(parent.to_path_buf());
                    }
                }
                ui.label(egui::RichText::new(self.dir.display().to_string()).weak().small());
            });
            ui.separator();
            if let Some(err) = &self.error {
                ui.label(egui::RichText::new(err).color(ui.visuals().error_fg_color));
            } else if self.entries.is_empty() {
                ui.label(egui::RichText::new(tr("This folder is empty")).weak());
            }
            let rows: Vec<(String, PathBuf, bool, bool)> = self
                .entries
                .iter()
                .map(|e| (format!("{} {}", if e.is_dir { "🗀" } else { "🗎" }, e.name), e.path.clone(), e.is_dir, self.selected.as_ref() == Some(&e.path)))
                .collect();
            let mut nav_to = None;
            egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                for (label, path, is_dir, sel) in rows {
                    let r = ui.add_sized([ui.available_width(), 40.0], egui::Button::selectable(sel, label));
                    if r.clicked() {
                        if is_dir {
                            nav_to = Some(path);
                            break;
                        } else if sel {
                            // Second tap on the selected file picks it.
                            done = Some(BrowserDone::Picked(self.kind.clone(), path));
                            break;
                        } else if self.kind.suggested().is_some() {
                            // Save modes: tapping a file fills its name (overwrite).
                            self.file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
                            self.selected = Some(path);
                        } else {
                            self.selected = Some(path);
                        }
                    }
                }
            });
            if let Some(dir) = nav_to {
                self.go_to(dir);
            }
            ui.separator();
            // Name field for the save modes.
            if self.kind.suggested().is_some() {
                ui.horizontal(|ui| {
                    ui.label(tr("File name"));
                    ui.text_edit_singleline(&mut self.file_name);
                });
            }
            // Confirm + cancel.
            ui.horizontal(|ui| {
                let confirm = if self.kind.wants_dir() {
                    tr("Use this folder").to_string()
                } else if self.kind.suggested().is_some() {
                    tr("Save here").to_string()
                } else {
                    tr("Open").to_string()
                };
                let can_confirm = if self.kind.wants_dir() {
                    true
                } else if self.kind.suggested().is_some() {
                    !self.file_name.trim().is_empty()
                } else {
                    self.selected.is_some()
                };
                if ui.add_enabled(can_confirm, egui::Button::new(confirm)).clicked() {
                    let path = if self.kind.wants_dir() {
                        self.dir.clone()
                    } else if self.kind.suggested().is_some() {
                        self.dir.join(self.file_name.trim())
                    } else if let Some(p) = self.selected.clone() {
                        p
                    } else {
                        return;
                    };
                    done = Some(BrowserDone::Picked(self.kind.clone(), path));
                }
                if ui.button(tr("Cancel")).clicked() {
                    done = Some(BrowserDone::Cancelled);
                }
            });
            // The system picker reaches Drive, Downloads, SD cards…; the
            // in-app browser above stays as the alternative.
            let system_label = if self.kind.system_save() {
                Some(tr("Save with the system picker"))
            } else if self.kind.system_open() {
                Some(tr("Pick with the system picker"))
            } else {
                None
            };
            if let Some(label) = system_label {
                if ui.add_sized([ui.available_width(), 40.0], egui::Button::new(label)).clicked() {
                    done = Some(BrowserDone::System(self.kind.clone()));
                }
            }
        });
        if !open && done.is_none() {
            done = Some(BrowserDone::Cancelled);
        }
        done
    }
}

#[cfg(target_os = "android")]
pub fn request_open_scene(app: &mut App) {
    app.file_browser = Some(FileBrowser::new(BrowserKind::OpenScene));
}

#[cfg(target_os = "android")]
pub fn request_save_scene(app: &mut App) {
    let suggested = app.suggested_scene_name();
    app.file_browser = Some(FileBrowser::new(BrowserKind::SaveScene { suggested }));
}

/// Goes straight to the phone's folders (system picker); the in-app
/// browser is only the fallback when the system picker can't start.
#[cfg(target_os = "android")]
fn open_system_first(app: &mut App, kind: BrowserKind) {
    if kind.system_open() && crate::android_saf::pick(matches!(kind, BrowserKind::Import), &[]).is_ok() {
        *SAF_PENDING.lock().unwrap() = Some(SafPending::Open(kind));
        return;
    }
    app.file_browser = Some(FileBrowser::new(kind));
}

#[cfg(target_os = "android")]
pub fn request_import(app: &mut App) {
    open_system_first(app, BrowserKind::Import);
}

#[cfg(target_os = "android")]
pub fn request_export(app: &mut App, ext: &str) {
    let suggested = format!("{}.{ext}", app.export_stem());
    app.file_browser = Some(FileBrowser::new(BrowserKind::Export { ext: ext.to_string(), suggested }));
}

#[cfg(target_os = "android")]
pub fn request_begin_render(app: &mut App, anim: bool) {
    if anim {
        app.file_browser = Some(FileBrowser::new(BrowserKind::FramesDir));
    } else {
        app.begin_render(false, None);
    }
}

#[cfg(target_os = "android")]
pub fn request_save_render(app: &mut App) {
    app.file_browser = Some(FileBrowser::new(BrowserKind::SavePng { suggested: "render.png".into() }));
}

#[cfg(target_os = "android")]
pub fn request_save_bake(app: &mut App) {
    app.file_browser = Some(FileBrowser::new(BrowserKind::SaveBake { suggested: "bake.png".into() }));
}

/// Draws the pending browser (if any) and runs the picked action.
#[cfg(target_os = "android")]
pub fn poll_browser(app: &mut App, ctx: &eframe::egui::Context) {
    poll_system_picker(app);
    let done = app.file_browser.as_mut().and_then(|fb| fb.show(ctx));
    match done {
        None => {}
        Some(BrowserDone::System(kind)) => {
            app.file_browser = None;
            start_system_picker(app, kind);
        }
        Some(BrowserDone::Cancelled) => app.file_browser = None,
        Some(BrowserDone::Picked(kind, path)) => {
            app.file_browser = None;
            kind.apply(app, path);
        }
    }
}

#[cfg(target_os = "android")]
pub fn request_texture(app: &mut App, object: atlas_core::scene::ObjId, tag: &'static str) {
    app.file_browser = Some(FileBrowser::new(BrowserKind::Texture { object, tag }));
}

#[cfg(target_os = "android")]
pub fn request_import_pcf(app: &mut App) {
    open_system_first(app, BrowserKind::ImportPcf);
}

#[cfg(target_os = "android")]
pub fn request_media(app: &mut App, file: MediaFile) {
    let extension = match file {
        MediaFile::Gif => Some("gif"),
        MediaFile::Mp4 => Some("mp4"),
        _ => None,
    };
    let suggested = extension.map(|ext| format!("{}.{ext}", app.export_stem()));
    app.file_browser = Some(FileBrowser::new(BrowserKind::Media { file, suggested }));
}

#[cfg(not(target_os = "android"))]
pub fn request_backup(app: &mut App, export: bool) {
    let dialog = rfd::FileDialog::new().add_filter("ZIP", &["zip"]);
    if export {
        if let Some(path) = dialog.set_file_name("ATLAS3D.zip").save_file() { app.export_backup(&path); }
    } else if let Some(path) = dialog.pick_file() { app.import_backup(&path); }
}
#[cfg(target_os = "android")]
pub fn request_backup(app: &mut App, export: bool) {
    if export {
        app.file_browser = Some(FileBrowser::new(BrowserKind::Backup { export }));
    } else {
        open_system_first(app, BrowserKind::Backup { export });
    }
}

/// Picks the picture shown behind the start screen.
pub fn request_home_background(app: &mut App) {
    #[cfg(not(target_os = "android"))]
    if let Some(p) = rfd::FileDialog::new().add_filter(crate::tr("Images"), &["png", "jpg", "jpeg", "gif"]).pick_file() {
        app.set_home_background(&p);
    }
    #[cfg(target_os = "android")]
    { open_system_first(app, BrowserKind::HomeBackground); }
}

/// Same image loader and platform picker as material textures.
pub fn request_panorama(app: &mut App) {
    #[cfg(not(target_os = "android"))]
    if crate::textures::TextureCache::pick_file(&mut app.scene.look.panorama).is_some() { app.label("Look"); }
    #[cfg(target_os = "android")]
    { app.file_browser = Some(FileBrowser::new(BrowserKind::Panorama)); }
}

/// The native dialog and Android browser both confirm overwrites.
#[cfg(not(target_os = "android"))]
pub fn request_uv_template(app: &mut App) {
    if let Some(path) = rfd::FileDialog::new().add_filter("PNG", &["png"]).set_file_name("uv-template.png").save_file() {
        crate::ui_uv::request_template_save(app, if path.extension().is_none() { path.with_extension("png") } else { path });
    }
}
#[cfg(target_os = "android")]
pub fn request_uv_template(app: &mut App) {
    app.file_browser = Some(FileBrowser::new(BrowserKind::UvTemplate { suggested: "uv-template.png".into() }));
}

/// Pick SceneStore's scene.json; siblings are resolved inside its directory.
pub fn request_unity(app: &mut App) {
    #[cfg(not(target_os = "android"))]
    if let Some(path) = rfd::FileDialog::new().set_title(crate::tr("Import Unity Project…")).add_filter("Unity scene.json", &["json"]).pick_file() {
        if path.file_name().is_some_and(|n| n == "scene.json") {
            if let Some(dir) = path.parent() { app.import_unity(dir); }
        }
    }
    #[cfg(target_os = "android")]
    { app.file_browser = Some(FileBrowser::new(BrowserKind::Unity)); }
}
