//! Project workflows shared by actions, dialogs and incoming files.
use crate::{
    app::{App, Confirm},
    tr,
};
use atlas_core::{incoming, projects, scene::Scene};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

impl App {
    pub fn project_dir(&self) -> Option<PathBuf> {
        let parent = self.file.as_ref()?.parent()?;
        (parent.parent()? == crate::platform::projects_dir()).then(|| parent.to_path_buf())
    }

    pub fn project_name(&self) -> Option<String> {
        self.project_dir()?.file_name()?.to_str().map(str::to_owned)
    }

    pub fn active_scene_file(&self) -> String {
        if let Some(bundle) = &self.project_bundle {
            return bundle.active().file.clone();
        }
        self.file
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("scene.atlas")
            .to_string()
    }

    pub fn active_scene_title(&self) -> String {
        let proj = self.project_name();
        if let Some(bundle) = &self.project_bundle {
            let scene_name = &bundle.active().name;
            if bundle.scenes.len() > 1 {
                if let Some(p) = proj {
                    return format!("{p} / {scene_name}");
                }
            }
        }
        proj.unwrap_or_else(|| tr("Scene").to_string())
    }

    pub fn open_project(&mut self, name: &str) {
        if self.is_dirty() {
            self.ui_state.confirm = Some(Confirm::Project(name.to_owned()));
            self.ui_state.home_open = false;
            self.ui_state.welcome = false;
            return;
        }
        let root = crate::platform::projects_dir();
        let dir = root.join(projects::clean_project_name(name));
        let (result, active_file, bundle) = if dir.exists() {
            let bundle = projects::load_project_bundle(&dir);
            let scene_file = bundle.active().file.clone();
            let res = projects::load_bundle_scene_bytes(&dir, &scene_file).map(
                |(mut scene, recovered)| {
                    scene.relink_textures_in_dir(&dir);
                    if recovered.is_some() {
                        if let Ok(bytes) = scene.to_bytes_v2() {
                            let _ = projects::save_bundle_scene_bytes(&dir, &scene_file, &bytes);
                        }
                        self.toast(tr("Project recovered from backup"));
                    }
                    scene
                },
            );
            (res, scene_file, Some(bundle))
        } else {
            let res = projects::create_project(&root, name).and_then(|dir| {
                let mut scene = Self::initial_scene();
                scene.saved_by_version = crate::app::VERSION.to_string();
                let bytes = scene.to_bytes_v2()?;
                projects::save_project_bytes(&dir, &bytes)?;
                Ok(scene)
            });
            let bundle = projects::ProjectBundle::default();
            let file = bundle.active().file.clone();
            (res, file, Some(bundle))
        };
        match result {
            Ok(scene) => {
                self.reset_to(scene, Some(dir.join(&active_file)));
                self.project_bundle = bundle;
                self.last_version_at = self.time;
                self.ui_state.home_open = false;
                self.ui_state.welcome = false;
                self.projects_cache.invalidate();
                self.frame_all();
                self.save_project_thumbnail();
            }
            Err(e) => self.toast(format!("{}: {e}", tr("Could not open the file"))),
        }
    }

    /// Switches to scene `index` inside the open project's `ProjectBundle`,
    /// saving the current scene first if it has unsaved edits.
    pub fn switch_bundle_scene(&mut self, index: usize) {
        let Some(dir) = self.project_dir() else {
            return;
        };
        let mut bundle = self
            .project_bundle
            .clone()
            .unwrap_or_else(|| projects::load_project_bundle(&dir));
        if index >= bundle.scenes.len() || index == bundle.active_scene {
            return;
        }
        if self.is_dirty() {
            let cur_file = bundle.active().file.clone();
            if !self.save_to(dir.join(cur_file)) {
                return;
            }
        }
        bundle.active_scene = index;
        let target_file = bundle.active().file.clone();
        let target_name = bundle.active().name.clone();
        if let Err(e) = projects::save_project_bundle(&dir, &bundle) {
            self.toast(format!("{}: {e}", tr("Could not save")));
            return;
        }
        match projects::load_bundle_scene_bytes(&dir, &target_file) {
            Ok((mut scene, _)) => {
                scene.relink_textures_in_dir(&dir);
                self.reset_to(scene, Some(dir.join(&target_file)));
                self.project_bundle = Some(bundle);
                self.frame_all();
                self.toast(format!("{}: {target_name}", tr("Scene")));
            }
            Err(e) => self.toast(format!("{}: {e}", tr("Could not open the file"))),
        }
    }

    /// Adds a fresh scene to the open project's `ProjectBundle` and switches to it.
    pub fn new_bundle_scene(&mut self) {
        let Some(dir) = self.project_dir() else {
            self.toast(tr("Open a project to add more scenes"));
            return;
        };
        let mut bundle = self
            .project_bundle
            .clone()
            .unwrap_or_else(|| projects::load_project_bundle(&dir));
        if self.is_dirty() {
            let cur_file = bundle.active().file.clone();
            if !self.save_to(dir.join(cur_file)) {
                return;
            }
        }
        let mut fresh = Self::initial_scene();
        fresh.saved_by_version = crate::app::VERSION.to_string();
        let name = format!("{} {}", tr("Scene"), bundle.scenes.len() + 1);
        match fresh
            .to_bytes_v2()
            .and_then(|bytes| projects::add_bundle_scene(&dir, &mut bundle, &name, &bytes))
        {
            Ok(_) => {
                let target_file = bundle.active().file.clone();
                self.reset_to(fresh, Some(dir.join(target_file)));
                self.project_bundle = Some(bundle);
                self.frame_all();
                self.toast(tr("New scene"));
            }
            Err(e) => self.toast(format!("{}: {e}", tr("Could not save"))),
        }
    }

    /// Duplicates scene `index` inside the active project bundle and switches to the copy.
    pub fn duplicate_bundle_scene_at(&mut self, index: usize) {
        let Some(dir) = self.project_dir() else {
            return;
        };
        let mut bundle = self
            .project_bundle
            .clone()
            .unwrap_or_else(|| projects::load_project_bundle(&dir));
        if self.is_dirty() {
            let cur_file = bundle.active().file.clone();
            if !self.save_to(dir.join(cur_file)) {
                return;
            }
        }
        match projects::duplicate_bundle_scene(&dir, &mut bundle, index) {
            Ok(_) => {
                let target_file = bundle.active().file.clone();
                if let Ok((scene, _)) = projects::load_bundle_scene_bytes(&dir, &target_file) {
                    self.reset_to(scene, Some(dir.join(target_file)));
                    self.project_bundle = Some(bundle);
                    self.frame_all();
                    self.toast(tr("Scene duplicated"));
                }
            }
            Err(e) => self.toast(format!("{}: {e}", tr("Could not duplicate"))),
        }
    }

    /// Renames scene `index` inside the active project bundle.
    pub fn rename_bundle_scene_at(&mut self, index: usize, new_name: &str) {
        let Some(dir) = self.project_dir() else {
            return;
        };
        let mut bundle = self
            .project_bundle
            .clone()
            .unwrap_or_else(|| projects::load_project_bundle(&dir));
        match projects::rename_bundle_scene(&dir, &mut bundle, index, new_name) {
            Ok(()) => {
                self.project_bundle = Some(bundle);
                self.toast(tr("Scene renamed"));
            }
            Err(e) => self.toast(format!("{}: {e}", tr("Could not rename"))),
        }
    }

    /// Deletes scene `index` from the active project bundle (if more than one exists).
    pub fn delete_bundle_scene_at(&mut self, index: usize) {
        let Some(dir) = self.project_dir() else {
            return;
        };
        let mut bundle = self
            .project_bundle
            .clone()
            .unwrap_or_else(|| projects::load_project_bundle(&dir));
        let was_active = index == bundle.active_scene;
        match projects::delete_bundle_scene(&dir, &mut bundle, index) {
            Ok(()) => {
                if was_active {
                    let target_file = bundle.active().file.clone();
                    if let Ok((scene, _)) = projects::load_bundle_scene_bytes(&dir, &target_file) {
                        self.reset_to(scene, Some(dir.join(target_file)));
                    }
                }
                self.project_bundle = Some(bundle);
                self.toast(tr("Scene deleted"));
            }
            Err(e) => self.toast(e),
        }
    }

    /// Recovers the pending A/B dripfeed session found at startup.
    pub fn recover_pending_session(&mut self) {
        let Some((meta, slot_path)) = self.pending_recovery.take() else {
            return;
        };
        match std::fs::read(&slot_path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| Scene::from_bytes(&bytes))
        {
            Ok(mut scene) => {
                if let Some(ref pdir) = meta.project_dir {
                    scene.relink_textures_in_dir(pdir);
                }
                let disk_scene = meta.project_dir.as_ref().and_then(|d| {
                    let b = projects::load_project_bundle(d);
                    projects::load_bundle_scene_bytes(d, &b.active().file)
                        .ok()
                        .map(|(s, _)| s)
                });
                let file = meta.project_dir.as_ref().map(|d| {
                    let b = projects::load_project_bundle(d);
                    d.join(b.active().file.clone())
                });
                self.reset_to(scene, file);
                // Keep the recovered scene dirty and leave recovery active on
                // disk until the user actually saves or explicitly dismisses.
                self.saved_scene = match disk_scene {
                    Some(ds) if ds != self.scene => ds,
                    _ => {
                        let mut marker = Scene::default();
                        if marker == self.scene {
                            marker.frame_end = self.scene.frame_end.wrapping_add(1);
                        }
                        marker
                    }
                };
                self.edit_generation = self
                    .edit_generation
                    .max(meta.edit_generation)
                    .saturating_add(1);
                self.ui_state.welcome = false;
                self.ui_state.home_open = false;
                self.frame_all();
                self.toast(tr("Session recovered"));
            }
            Err(e) => self.toast(format!("{}: {e}", tr("Could not open the file"))),
        }
    }

    /// Dismisses the startup recovery banner without deleting existing slots.
    pub fn dismiss_pending_recovery(&mut self) {
        self.pending_recovery = None;
        if let Some(rec_dir) = Self::recovery_root() {
            projects::mark_recovery_clean_exit(&rec_dir);
        }
    }

    /// Opens the last saved version of the project referenced by `pending_recovery`.
    pub fn open_last_saved_from_recovery(&mut self) {
        let proj_name = self
            .pending_recovery
            .as_ref()
            .map(|(m, _)| m.project_name.clone())
            .unwrap_or_default();
        self.dismiss_pending_recovery();
        if !proj_name.is_empty() {
            self.open_project(&proj_name);
        }
    }

    pub fn keep_version_now(&mut self) {
        let Some(dir) = self.project_dir() else {
            self.toast(tr("Open a project to save a version"));
            return;
        };
        self.commit();
        self.embed_small_textures();
        self.scene.saved_by_version = crate::app::VERSION.to_string();
        let scene_file = self.active_scene_file();
        self.save_worker.clear_project_error();
        self.save_worker.submit(crate::save_worker::SaveJob::ProjectSave {
            scene: self.scene.clone(),
            project_dir: dir,
            scene_file,
            version_label: Some(String::new()),
            version_keep: self.prefs.version_keep,
        });
        let flushed = self
            .save_worker
            .flush_blocking(std::time::Duration::from_secs(5));
        let st = self.save_worker.poll_status();
        if !flushed {
            self.toast(format!("{}: {}", tr("Could not save"), tr("Save timed out")));
        } else if let Some(e) = st.last_project_error {
            self.toast(format!("{}: {e}", tr("Could not save")));
        } else {
            self.saved_marker();
            self.accept_scene_state();
            if let Some(rec_dir) = Self::recovery_root() {
                projects::mark_recovery_clean_exit(&rec_dir);
            }
            self.toast(tr("Version saved"));
        }
    }

    pub fn restore_version_file(&mut self, path: &Path, _label: &str) {
        let result = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| Scene::from_bytes(&bytes));
        match result {
            Ok(scene) => {
                if let Some(dir) = self.project_dir() {
                    self.embed_small_textures();
                    let scene_file = self.active_scene_file();
                    let snapshot = self
                        .scene
                        .to_bytes_v2()
                        .and_then(|b| {
                            projects::save_bundle_scene_bytes(&dir, &scene_file, &b)?;
                            projects::save_named_version_bytes(
                                &dir,
                                &b,
                                Some("before_restore"),
                                self.prefs.version_keep,
                            )
                        });
                    if let Err(e) = snapshot {
                        self.toast(e);
                        return;
                    }
                }
                self.commit();
                self.scene = scene;
                self.selection.clear();
                self.eval.clear();
                self.audio.clear();
                self.set_object_mode();
                self.label("Restore version");
                self.commit();
                self.frame_all();
            }
            Err(e) => self.toast(format!("{}: {e}", tr("Could not open the file"))),
        }
    }

    pub fn save_object_to_library(&mut self, id: atlas_core::scene::ObjId, name: &str) {
        let Some(mut object) = self.scene.get(id).cloned() else {
            return;
        };
        object.set_local_matrix(self.scene.world_matrix(id));
        object.parent = None;
        let base = self.file.as_ref().and_then(|p| p.parent());
        for slot in [
            &mut object.material.base_tex,
            &mut object.material.normal_tex,
            &mut object.material.emit_tex,
        ] {
            if slot.empty() || slot.embedded.is_some() {
                continue;
            }
            let path = Path::new(&slot.path);
            let bytes = std::fs::read(path)
                .or_else(|_| std::fs::read(base.unwrap_or(Path::new(".")).join(path)));
            match bytes {
                Ok(bytes) => {
                    slot.embed_force(&bytes, atlas_core::texture::mime_for_path(&slot.path))
                }
                Err(e) => {
                    self.toast(format!("{}: {e}", tr("Could not save")));
                    return;
                }
            }
        }
        let root = crate::platform::library_dir();
        let unique = projects::unique_project_name(&root, name);
        match projects::save_to_library(&root, &unique, &object) {
            Ok(_) => self.toast(tr("Saved to My Models")),
            Err(e) => self.toast(e),
        }
    }

    fn prepare_library_project(&mut self, name: &str) -> Result<(), String> {
        if (self.ui_state.welcome || self.ui_state.home_open) && !self.is_dirty() {
            let root = crate::platform::projects_dir();
            let name = projects::unique_project_name(&root, name);
            let dir = projects::create_project(&root, &name)?;
            let scene = Scene {
                saved_by_version: crate::app::VERSION.to_string(),
                ..Default::default()
            };
            let bytes = scene.to_bytes_v2()?;
            projects::save_project_bytes(&dir, &bytes)?;
            self.reset_to(scene, Some(dir.join("scene.atlas")));
            self.last_version_at = self.time;
        }
        Ok(())
    }

    pub fn add_from_library(&mut self, path: &Path) {
        match projects::load_from_library(path) {
            Ok(mut object) => {
                if let Err(e) = self.prepare_library_project(&object.name) {
                    self.toast(e);
                    return;
                }
                object.parent = None;
                self.add_object(object, "Use library model");
                self.frame_selected();
                self.ui_state.library_open = false;
                self.ui_state.home_open = false;
                self.ui_state.welcome = false;
            }
            Err(e) => self.toast(e),
        }
    }

    pub fn use_downloaded_model(&mut self, path: &Path) {
        if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
        {
            self.open_zip(path);
        } else {
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Model");
            if let Err(e) = self.prepare_library_project(name) {
                self.toast(e);
                return;
            }
            self.import_path(path);
        }
        self.ui_state.welcome = false;
        self.ui_state.home_open = false;
        self.ui_state.library_open = false;
        self.ui_state.downloads_open = false;
    }

    pub fn export_backup(&mut self, path: &Path) {
        // A backup must survive removal of the original texture files, including
        // images above the normal scene embedding limit.
        let base = self.file.as_ref().and_then(|p| p.parent());
        let embedded = (|| -> Result<(), String> {
            for object in &mut self.scene.objects {
                for slot in [
                    &mut object.material.base_tex,
                    &mut object.material.normal_tex,
                    &mut object.material.emit_tex,
                ] {
                    if slot.empty() || slot.embedded.is_some() {
                        continue;
                    }
                    let texture = Path::new(&slot.path);
                    let bytes = std::fs::read(texture)
                        .or_else(|_| std::fs::read(base.unwrap_or(Path::new(".")).join(texture)))
                        .map_err(|e| e.to_string())?;
                    slot.embed_force(&bytes, atlas_core::texture::mime_for_path(&slot.path));
                }
            }
            Ok(())
        })();
        if let Err(e) = embedded {
            self.toast(format!("{}: {e}", tr("Could not save")));
            return;
        }
        if let Some(dir) = self.project_dir() {
            self.embed_small_textures();
            self.scene.saved_by_version = crate::app::VERSION.to_string();
            let scene_file = self.active_scene_file();
            if let Err(e) = self
                .scene
                .to_bytes_v2()
                .and_then(|b| projects::save_bundle_scene_bytes(&dir, &scene_file, &b))
            {
                self.toast(e);
                return;
            }
        }
        let result =
            if self.project_dir().is_none() && !self.ui_state.home_open && !self.ui_state.welcome {
                Ok(projects::create_scene_zip(&self.export_stem(), &self.scene))
            } else {
                projects::create_projects_zip(
                    &crate::platform::projects_dir(),
                    self.project_name().as_deref(),
                )
            }
            .and_then(|bytes| std::fs::write(path, bytes).map_err(|e| e.to_string()));
        match result {
            Ok(()) => self.toast(tr("Backup exported")),
            Err(e) => self.toast(e),
        }
    }

    pub fn import_unity(&mut self, path: &Path) {
        match atlas_core::io::unity::import_project(path, &crate::platform::projects_dir()) {
            Ok((dir, report)) => {
                self.ui_state.home_open = true;
                let warnings = report.iter().skip(1).take(2).cloned().collect::<Vec<_>>().join("\n");
                self.toast(format!("{}: {} — {}: unity-import-report.txt\n{warnings}", tr("Unity copy created"), dir.display(), report.len()));
            }
            Err(e) => self.toast(e),
        }
    }

    /// A `.zip` from outside: a project backup is restored, anything else is
    /// a packed model (GLB, FBX, OBJ + textures…) and is imported.
    pub fn open_zip(&mut self, path: &Path) {
        let backup = std::fs::read(path).is_ok_and(|b| atlas_core::model_zip::is_project_backup(&b));
        if backup {
            self.import_backup(path);
            return;
        }
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Model");
        if let Err(e) = self.prepare_library_project(name) {
            self.toast(e);
            return;
        }
        self.import_zip_model(path);
    }

    /// Unpacks a zipped model into the project folder (so its textures stay
    /// with the project) and imports the main model inside.
    pub fn import_zip_model(&mut self, path: &Path) {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => return self.toast(format!("{}: {e}", tr("Could not import"))),
        };
        if atlas_core::model_zip::is_project_backup(&bytes) {
            self.import_backup(path);
            return;
        }
        let root = match self.project_dir() {
            Some(dir) => dir.join("imports"),
            None => crate::platform::downloads_dir().join("unzipped"),
        };
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("model");
        match atlas_core::model_zip::unpack(&bytes, &root, stem) {
            Ok(main) => self.import_path(&main),
            Err(e) => self.toast(format!("{}: {e}", tr("Could not import"))),
        }
    }

    pub fn import_backup(&mut self, path: &Path) {
        let result = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| atlas_core::backup_import::import_zip(&bytes, &crate::platform::projects_dir()));
        match result {
            Ok(r) => match r.projects.first() {
                Some(first) => {
                    let name = first.name.clone();
                    let mut msg = format!("{}: {name}", tr("Imported as"));
                    if first.renamed {
                        msg += &format!("\n{}", tr("A project with that name already existed; nothing was overwritten"));
                    }
                    if first.integrity == atlas_core::backup_import::Integrity::NoManifest {
                        msg += &format!("\n{}", tr("Old backup without manifest: integrity not fully checked"));
                    }
                    if let Some((p, e)) = r.failures.first() {
                        msg += &format!("\n{}: {p} — {e}", tr("Failed"));
                    }
                    self.open_project(&name);
                    self.toast(msg);
                }
                None => self.toast(r.failures.first().map(|(p, e)| format!("{p}: {e}")).unwrap_or_default()),
            },
            Err(e) => self.toast(e),
        }
    }

    pub fn save_project_thumbnail(&mut self) {
        if let Some(dir) = self.project_dir() {
            let eye = self.view.eye(
                atlas_core::glam::Vec2::ZERO,
                atlas_core::glam::Vec2::new(384.0, 216.0),
            );
            self.thumbnail_request = Some((dir.join("thumb.png"), self.build_desc(&eye, false)));
            self.project_thumbnails.clear();
            self.projects_cache.invalidate();
        }
    }

    pub fn start_direct_download(&mut self) {
        let url = direct_link(self.ui_state.download_url_input.trim());
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            self.toast(tr("Use a direct HTTP or HTTPS link"));
            return;
        }
        if self.download_thread.is_some() {
            return;
        }
        let root = crate::platform::downloads_dir();
        let (tx, rx) = std::sync::mpsc::channel();
        self.download_thread = Some(rx);
        self.ui_state.downloading = true;
        self.ui_state.download_status = Some(tr("Downloading…").into());
        std::thread::spawn(move || {
            let _ = tx.send(download(&url, &root));
        });
    }

    pub fn poll_projects(&mut self, ctx: &eframe::egui::Context) {
        if let Some(rx) = &self.download_thread {
            match rx.try_recv() {
                Ok(result) => {
                    self.download_thread = None;
                    self.ui_state.downloading = false;
                    self.ui_state.download_status = Some(match result {
                        Ok((name, _)) => format!("{}: {name}", tr("Downloaded")),
                        Err(e) => format!("{}: {e}", tr("Download failed")),
                    });
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.download_thread = None;
                    self.ui_state.downloading = false;
                    self.ui_state.download_status = Some(tr("Download failed").into());
                }
                Err(_) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            }
        }
        if self.time - self.last_incoming_check >= 2.0 {
            self.last_incoming_check = self.time;
            self.handle_incoming();
            self.catch_browser_downloads();
        }
    }

    /// Files shared to the app, one arrival (batch folder) at a time.
    fn handle_incoming(&mut self) {
        let root = crate::platform::incoming_dir();
        // Loose files from older versions become one arrival of their own.
        let loose: Vec<PathBuf> = std::fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e != "received" && e != "part"))
            .collect();
        if !loose.is_empty() {
            let dir = root.join(format!("b_{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())));
            if std::fs::create_dir_all(&dir).is_ok() {
                for p in loose {
                    let _ = std::fs::rename(&p, dir.join(p.file_name().unwrap_or_default()));
                }
            }
        }
        let Some(batch) = incoming::list_batches(&root).into_iter().next() else { return };
        // Out of the queue first: an arrival is handled once, even if it fails.
        let Some(taken) = incoming::take_batch(&batch) else { return };
        let groups = incoming::group_batch(&incoming::files_in(&taken));
        if groups.is_empty() {
            let _ = std::fs::remove_dir_all(&taken);
            return;
        }
        let mut opened = 0;
        for group in groups {
            if self.open_incoming_group(&group) {
                opened += 1;
            }
        }
        if opened > 0 {
            self.ui_state.welcome = false;
            self.ui_state.home_open = false;
        }
        // Sources stay in the taken folder: the scene's textures point at them.
    }

    /// Opens one model (or scene/backup) with its auxiliary files beside it.
    fn open_incoming_group(&mut self, group: &incoming::Group) -> bool {
        let path = &group.main;
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
        if ext == "atlas" {
            let root = crate::platform::projects_dir();
            let name = projects::unique_project_name(&root, path.file_stem().and_then(|s| s.to_str()).unwrap_or("Model"));
            match projects::create_project(&root, &name).and_then(|dir| std::fs::copy(path, dir.join("scene.atlas")).map_err(|e| e.to_string())) {
                Ok(_) => self.open_project(&name),
                Err(e) => {
                    self.toast(e);
                    return false;
                }
            }
        } else if ext == "zip" {
            self.open_zip(path);
        } else {
            // Textures, .mtl and .bin sent with the model: put them where it expects them.
            let fixed = incoming::repair_aux(path);
            if fixed > 0 {
                log::info!("restored {fixed} auxiliary file(s) for {}", path.display());
            }
            let missing = incoming::missing_aux(path);
            if missing.iter().any(|m| m.to_ascii_lowercase().ends_with(".bin")) {
                self.toast(format!("{}: {}", tr("Pick the model together with its files"), missing.join(", ")));
                return false;
            }
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Model");
            if let Err(e) = self.prepare_library_project(name) {
                self.toast(e);
                return false;
            }
            self.import_path(path);
        }
        true
    }

    /// Desktop: models the web browser just finished downloading are moved
    /// to the Downloads list of the app (opt-in, see the Downloads window).
    fn catch_browser_downloads(&mut self) {
        if crate::platform::is_mobile() || !self.prefs.catch_downloads {
            return;
        }
        let Some(dir) = crate::platform::browser_downloads_dir() else { return };
        let mut caught = 0;
        for path in self.download_watcher.scan(&dir) {
            match incoming::move_into(&path, &crate::platform::downloads_dir()) {
                Ok(_) => caught += 1,
                Err(e) => log::warn!("cannot take download {}: {e}", path.display()),
            }
        }
        if caught > 0 {
            self.toast(format!("{} ({caught})", tr("Browser download added to Downloads")));
        }
    }
}

/// Share links of Google Drive, Dropbox and GitHub turned into links that
/// give the file itself (they give a web page otherwise).
pub fn direct_link(url: &str) -> String {
    let url = url.trim();
    if url.contains("drive.google.com") {
        let id = if let Some(i) = url.find("/d/") {
            url[i + 3..].split(['/', '?']).next().unwrap_or("")
        } else if let Some(i) = url.find("id=") {
            url[i + 3..].split('&').next().unwrap_or("")
        } else {
            ""
        };
        if !id.is_empty() {
            return format!("https://drive.google.com/uc?export=download&confirm=t&id={id}");
        }
    }
    if url.contains("dropbox.com") {
        let u = url.replace("?dl=0", "?dl=1").replace("&dl=0", "&dl=1");
        if u.contains("dl=") {
            return u;
        }
        return format!("{u}{}dl=1", if u.contains('?') { "&" } else { "?" });
    }
    if url.contains("://github.com/") && url.contains("/blob/") {
        return url.replacen("://github.com/", "://raw.githubusercontent.com/", 1).replacen("/blob/", "/", 1);
    }
    url.to_owned()
}

fn download(url: &str, root: &Path) -> Result<(String, PathBuf), String> {
    let response = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .get(url)
        .call()
        .map_err(|e| e.to_string())?;
    let disposition = response
        .header("Content-Disposition")
        .and_then(|s| s.split("filename=").nth(1))
        .map(|s| s.split(';').next().unwrap_or(s).trim_matches('"'));
    let name = disposition
        .or_else(|| url.split('?').next()?.rsplit('/').next())
        .unwrap_or("model.glb")
        .to_owned();
    let name = Path::new(&name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("model.glb")
        .to_owned();
    let ext = Path::new(&name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext != "zip" && ext != "atlas" && !atlas_core::io::IMPORT_EXTS.contains(&ext.as_str()) {
        return Err("unsupported model extension".into());
    }
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(128 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 128 * 1024 * 1024 {
        return Err("download exceeds 128 MB".into());
    }
    if bytes.starts_with(b"<!DOCTYPE") || bytes.starts_with(b"<html") {
        return Err("the link returned a web page".into());
    }
    let base = Path::new(&name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("model");
    let mut path = root.join(format!("{}.{ext}", projects::clean_project_name(base)));
    for i in 2.. {
        if !path.exists() {
            break;
        }
        path = root.join(format!("{} {i}.{ext}", projects::clean_project_name(base)));
    }
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok((
        path.file_name().unwrap().to_string_lossy().into_owned(),
        path,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn share_links_become_file_links() {
        assert_eq!(
            direct_link("https://drive.google.com/file/d/AbC_123/view?usp=sharing"),
            "https://drive.google.com/uc?export=download&confirm=t&id=AbC_123"
        );
        assert_eq!(
            direct_link("https://drive.google.com/open?id=XyZ&usp=x"),
            "https://drive.google.com/uc?export=download&confirm=t&id=XyZ"
        );
        assert_eq!(direct_link("https://www.dropbox.com/s/k/robot.glb?dl=0"), "https://www.dropbox.com/s/k/robot.glb?dl=1");
        assert_eq!(direct_link("https://www.dropbox.com/scl/fi/k/robot.glb?rlkey=z"), "https://www.dropbox.com/scl/fi/k/robot.glb?rlkey=z&dl=1");
        assert_eq!(
            direct_link("https://github.com/a/b/blob/main/m.glb"),
            "https://raw.githubusercontent.com/a/b/main/m.glb"
        );
        assert_eq!(direct_link(" https://x.org/m.glb "), "https://x.org/m.glb");
    }

    #[test]
    fn direct_download_keeps_existing_files_and_rejects_html() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/cube.obj", server.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            for body in ["v 0 0 0\n", "v 1 0 0\n", "<html>sharing page</html>"] {
                let (mut socket, _) = server.accept().unwrap();
                let mut request = [0; 4096];
                let _ = socket.read(&mut request).unwrap();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let root =
            std::env::temp_dir().join(format!("atlas-direct-download-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let first = download(&url, &root).unwrap().1;
        let second = download(&url, &root).unwrap().1;
        assert_ne!(first, second);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "v 0 0 0\n");
        assert!(download(&url, &root).is_err());
        worker.join().unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}
