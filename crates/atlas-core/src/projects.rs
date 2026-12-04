//! Projects, auto-versions, backup ZIP export/import, and object library.
//!
//! Pure logic without GUI. Coordinates project storage, safe atomic saves,
//! previous versions rotation, ZIP backups using miniz_oxide, and "Mis modelos"
//! asset library.

use crate::scene::Object;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Project management
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub name: String,
    pub dir: PathBuf,
    pub modified: u64,
    pub thumbnail: Option<PathBuf>,
}

/// Cleans invalid characters from project names, trims, and bounds length.
pub fn clean_project_name(s: &str) -> String {
    let mut clean: String = s
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
            c => c,
        })
        .collect();
    clean = clean.trim().trim_matches('.').to_string();
    if clean.len() > 40 {
        let boundary = clean
            .char_indices()
            .map(|(i, _)| i)
            .take_while(|&i| i <= 40)
            .last()
            .unwrap_or(0);
        clean.truncate(boundary);
        clean = clean.trim().to_string();
    }
    if clean.is_empty() {
        "Proyecto".to_string()
    } else {
        clean
    }
}

/// Generates a unique project name in `root` (e.g. "Proyecto", "Proyecto 2").
pub fn unique_project_name(root: &Path, base: &str) -> String {
    let clean = clean_project_name(base);
    let direct = root.join(&clean);
    if !direct.exists() && !clean.starts_with("Proyecto") {
        return clean;
    }
    for i in 1..10000 {
        let candidate = if i == 1 && clean != "Proyecto" {
            clean.clone()
        } else {
            format!("{clean} {i}")
        };
        if !root.join(&candidate).exists() {
            return candidate;
        }
    }
    format!(
        "{clean}_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() % 10000)
            .unwrap_or(0)
    )
}

/// Lists all projects in `root`, sorted newest first.
pub fn list_projects(root: &Path) -> Vec<ProjectInfo> {
    let mut list = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return list;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let is_dir = match entry.file_type() {
            Ok(ft) if ft.is_dir() => true,
            Ok(ft) if ft.is_symlink() => path.is_dir(),
            Ok(_) => false,
            Err(_) => path.is_dir(),
        };
        if !is_dir {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if name.starts_with('.') || name.is_empty() {
            continue;
        }

        let thumb_path = path.join("thumb.png");
        let thumbnail = if thumb_path.exists() {
            Some(thumb_path)
        } else {
            None
        };

        let modified = std::fs::metadata(path.join("scene.atlas"))
            .or_else(|_| std::fs::metadata(path.join("escena.atlas")))
            .or_else(|_| std::fs::metadata(path.join("scene.json")))
            .or_else(|_| std::fs::metadata(&path))
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);

        list.push(ProjectInfo {
            name,
            dir: path,
            modified,
            thumbnail,
        });
    }

    list.sort_by_key(|a| std::cmp::Reverse(a.modified));
    list
}

/// Returns the primary scene file in a project folder (`scene.atlas`, `escena.atlas`, or legacy `scene.json`).
pub fn project_scene_file(project_dir: &Path) -> Option<PathBuf> {
    let atlas = project_dir.join("scene.atlas");
    if atlas.exists() {
        return Some(atlas);
    }
    let es_atlas = project_dir.join("escena.atlas");
    if es_atlas.exists() {
        return Some(es_atlas);
    }
    let json = project_dir.join("scene.json");
    if json.exists() {
        return Some(json);
    }
    None
}

/// Creates a new project directory with required subdirectories.
pub fn create_project(root: &Path, name: &str) -> Result<PathBuf, String> {
    let clean = clean_project_name(name);
    let dir = root.join(&clean);
    if dir.exists() {
        return Err(format!("project '{clean}' already exists"));
    }
    std::fs::create_dir_all(dir.join("models")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir.join("textures")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir.join("versiones")).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// Renames a project folder.
pub fn rename_project(root: &Path, old_name: &str, new_name: &str) -> Result<String, String> {
    let clean = clean_project_name(new_name);
    if clean == old_name {
        return Ok(clean);
    }
    let old_dir = root.join(old_name);
    let new_dir = root.join(&clean);
    if !old_dir.exists() {
        return Err("project not found".into());
    }
    if new_dir.exists() {
        return Err(format!("a project named '{clean}' already exists"));
    }
    std::fs::rename(old_dir, new_dir).map_err(|e| e.to_string())?;
    Ok(clean)
}

/// Duplicates a project folder recursively.
pub fn duplicate_project(root: &Path, name: &str) -> Result<String, String> {
    let src = root.join(name);
    if !src.exists() {
        return Err("source project not found".into());
    }
    let copy_name = unique_project_name(root, &format!("{name} (copia)"));
    let dst = root.join(&copy_name);
    copy_dir_recursive(&src, &dst)?;
    Ok(copy_name)
}

/// Deletes a project folder.
pub fn delete_project(root: &Path, name: &str) -> Result<(), String> {
    let dir = root.join(name);
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn copy_dir_recursive(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    let entries = std::fs::read_dir(from).map_err(|e| e.to_string())?;
    for entry in entries.flatten() {
        let ft = entry.file_type().map_err(|e| e.to_string())?;
        if ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        let fname = match p.file_name() {
            Some(n) => n,
            None => continue,
        };
        let target = to.join(fname);
        if ft.is_dir() {
            copy_dir_recursive(&p, &target)?;
        } else {
            std::fs::copy(&p, &target).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Safe atomic save & recovery
// ---------------------------------------------------------------------------

/// Safely writes `scene.atlas` atomically via a temporary file and keeps a backup.
pub fn save_project_scene(project_dir: &Path, scene_json: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(project_dir).map_err(|e| e.to_string())?;
    let target = project_dir.join("scene.atlas");
    let tmp = project_dir.join("scene.atlas.tmp");
    let bak = project_dir.join("scene.atlas.bak");

    {
        let mut f = File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(scene_json.as_bytes())
            .map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }

    if target.exists() {
        let _ = std::fs::remove_file(&bak);
        std::fs::rename(&target, &bak).map_err(|e| e.to_string())?;
    }
    std::fs::rename(tmp, &target).map_err(|e| e.to_string())?;
    Ok(target)
}

/// Reads the project scene, with recovery fallback to `.tmp`, `.bak`, or `versiones/`.
pub fn load_project_scene(project_dir: &Path) -> Result<(String, Option<String>), String> {
    let scene_path = project_dir.join("scene.atlas");
    let json_path = project_dir.join("scene.json");

    if let Ok(content) = std::fs::read_to_string(&scene_path) {
        if crate::scene::Scene::from_json(&content).is_ok() {
            return Ok((content, None));
        }
    }
    if let Ok(content) = std::fs::read_to_string(&json_path) {
        if crate::scene::Scene::from_json(&content).is_ok() {
            return Ok((content, None));
        }
    }

    // Try fallback recoveries
    let candidates = [
        (
            project_dir.join("scene.atlas.tmp"),
            "el último guardado temporal",
        ),
        (
            project_dir.join("scene.atlas.bak"),
            "la copia de seguridad previa",
        ),
    ];
    for (path, label) in candidates {
        if let Ok(content) = std::fs::read_to_string(&path) {
            if crate::scene::Scene::from_json(&content).is_ok() {
                isolate_damaged_scene(project_dir);
                return Ok((content, Some(label.to_string())));
            }
        }
    }

    // Check versions folder
    let versions = list_versions(project_dir);
    for first in &versions {
        if let Ok(content) = std::fs::read_to_string(&first.path) {
            if crate::scene::Scene::from_json(&content).is_ok() {
                isolate_damaged_scene(project_dir);
                return Ok((content, Some(format!("la versión {}", first.filename))));
            }
        }
    }

    Err("no se pudo leer el archivo de escena del proyecto".into())
}

fn isolate_damaged_file(project_dir: &Path, target: &Path) {
    if target.exists() {
        let now = chrono_stamp();
        let stem = target
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("scene");
        let damaged = project_dir.join(format!("{stem}_dañado_{now}.atlas"));
        let _ = std::fs::rename(target, damaged);
    }
}

fn isolate_damaged_scene(project_dir: &Path) {
    isolate_damaged_file(project_dir, &project_dir.join("scene.atlas"));
}

fn write_bytes_atomic_sync(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    {
        let mut f = File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn sanitize_version_tag(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.trim().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    out.trim_matches(|c| c == '.' || c == '_').to_string()
}

/// Pre-upgrade backup (`B_T32`): when overwriting an existing scene saved by a
/// different ATLAS version, preserve an immutable copy under
/// `versiones/pre_v<old>.atlas` (exempt from `version_keep` pruning).
fn maybe_backup_pre_upgrade(project_dir: &Path, target: &Path, current_version: &str) {
    if current_version.is_empty() || !target.exists() {
        return;
    }
    let Ok(existing_bytes) = std::fs::read(target) else {
        return;
    };
    let Ok(existing_scene) = crate::scene::Scene::from_bytes(&existing_bytes) else {
        return;
    };
    let old_ver = existing_scene.saved_by_version.trim();
    if old_ver.is_empty() || old_ver == current_version {
        return;
    }
    let tag = sanitize_version_tag(old_ver);
    if tag.is_empty() {
        return;
    }
    let versions_dir = project_dir.join("versiones");
    let backup_path = versions_dir.join(format!("pre_v{tag}.atlas"));
    if backup_path.exists() {
        return;
    }
    let _ = write_bytes_atomic_sync(&backup_path, &existing_bytes);
}

/// Atomically writes binary `.atlas` v2 (or JSON v1) bytes to `scene.atlas`
/// with `sync_all()`, automatic pre-upgrade backup (`B_T32`), and `.bak` rotation.
pub fn save_project_bytes(project_dir: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    save_bundle_scene_bytes_with_version(
        project_dir,
        "scene.atlas",
        bytes,
        env!("CARGO_PKG_VERSION"),
    )
}

/// Same as [`save_project_bytes`] with an explicit app version tag for testing
/// pre-upgrade backups (`B_T32`).
pub fn save_project_bytes_with_version(
    project_dir: &Path,
    bytes: &[u8],
    current_version: &str,
) -> Result<PathBuf, String> {
    save_bundle_scene_bytes_with_version(project_dir, "scene.atlas", bytes, current_version)
}

/// Transparently reads a project scene from either `.atlas` v2 binary bytes or
/// legacy JSON v1 bytes, verifying CRC-32 and falling back to `.tmp`, `.bak`,
/// or `versiones/` if the primary file is corrupt.
pub fn load_project_scene_bytes(
    project_dir: &Path,
) -> Result<(crate::scene::Scene, Option<String>), String> {
    load_bundle_scene_bytes(project_dir, "scene.atlas")
}

/// Saves a named binary/JSON milestone snapshot into `versiones/` atomically
/// and prunes older snapshots while keeping all `pre_v*` pre-upgrade backups.
pub fn save_named_version_bytes(
    project_dir: &Path,
    bytes: &[u8],
    label: Option<&str>,
    keep: usize,
) -> Result<PathBuf, String> {
    let versions_dir = project_dir.join("versiones");
    std::fs::create_dir_all(&versions_dir).map_err(|e| e.to_string())?;
    let stamp = chrono_stamp();
    let suffix = label
        .map(sanitize_version_tag)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let truncated: String = s.chars().take(28).collect();
            format!("_{truncated}")
        })
        .unwrap_or_default();
    let out_path = versions_dir.join(format!("{stamp}{suffix}.atlas"));
    write_bytes_atomic_sync(&out_path, bytes)?;
    prune_versions(project_dir, keep);
    Ok(out_path)
}

fn prune_versions(project_dir: &Path, keep: usize) {
    let all = list_versions(project_dir);
    let keep_count = keep.max(1);
    let mut non_upgrade: Vec<VersionInfo> = all
        .into_iter()
        .filter(|v| !v.filename.starts_with("pre_v"))
        .collect();
    if non_upgrade.len() > keep_count {
        for old in non_upgrade.drain(keep_count..) {
            let _ = std::fs::remove_file(old.path);
        }
    }
}

// ---------------------------------------------------------------------------
// Dual-slot atomic dripfeed recovery ring + B_T18 anti-overwrite guard
// ---------------------------------------------------------------------------

/// Metadata persisted atomically alongside `slot_a.atlas` / `slot_b.atlas`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecoveryMeta {
    pub active_slot: u8,
    pub project_dir: Option<PathBuf>,
    pub project_name: String,
    pub saved_unix: u64,
    pub edit_generation: u64,
    pub app_version: String,
    pub clean_exit: bool,
}

impl Default for RecoveryMeta {
    fn default() -> Self {
        Self {
            active_slot: 0,
            project_dir: None,
            project_name: String::new(),
            saved_unix: 0,
            edit_generation: 0,
            app_version: String::new(),
            clean_exit: true,
        }
    }
}

const RECOVERY_META_FILE: &str = "recovery_meta.json";

fn recovery_slot_path(root: &Path, slot: u8) -> PathBuf {
    if (slot & 1) == 0 {
        root.join("slot_a.atlas")
    } else {
        root.join("slot_b.atlas")
    }
}

/// Atomically writes a scene snapshot into the inactive slot of the A/B
/// recovery ring, then flips `recovery_meta.json`.
///
/// **CRITICAL `B_T18` GUARD**: refuses to touch disk if `meta.edit_generation == 0`
/// so opening and closing without edits can never clobber a prior crash snapshot.
pub fn write_recovery_slot(
    root: &Path,
    meta: &mut RecoveryMeta,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    if meta.edit_generation == 0 {
        return Err("B_T18 guard: refusing to write recovery slot with edit_generation == 0".into());
    }
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let meta_path = root.join(RECOVERY_META_FILE);
    let next_slot = match std::fs::read_to_string(&meta_path)
        .ok()
        .and_then(|s| serde_json::from_str::<RecoveryMeta>(&s).ok())
    {
        Some(prev) => (prev.active_slot & 1) ^ 1,
        None => 0,
    };

    let slot_path = recovery_slot_path(root, next_slot);
    write_bytes_atomic_sync(&slot_path, bytes)?;

    meta.active_slot = next_slot;
    meta.clean_exit = false;
    let meta_json = serde_json::to_string_pretty(meta).map_err(|e| e.to_string())?;
    write_bytes_atomic_sync(&meta_path, meta_json.as_bytes())?;
    Ok(slot_path)
}

/// Checks for an unrecovered crash snapshot in `root`.
/// Returns `Some((meta, slot_path))` only when `clean_exit == false && edit_generation > 0`
/// and either the active slot or the alternate slot validates cleanly via [`Scene::from_bytes`].
pub fn check_pending_recovery(root: &Path) -> Option<(RecoveryMeta, PathBuf)> {
    let meta_path = root.join(RECOVERY_META_FILE);
    let text = std::fs::read_to_string(&meta_path).ok()?;
    let meta: RecoveryMeta = serde_json::from_str(&text).ok()?;
    if meta.clean_exit || meta.edit_generation == 0 {
        return None;
    }
    let primary = meta.active_slot & 1;
    let alternate = primary ^ 1;
    for slot in [primary, alternate] {
        let p = recovery_slot_path(root, slot);
        if let Ok(bytes) = std::fs::read(&p) {
            if crate::scene::Scene::from_bytes(&bytes).is_ok() {
                return Some((meta, p));
            }
        }
    }
    None
}

/// Marks the recovery ring as cleanly exited by updating ONLY `clean_exit = true`
/// without deleting slot files prematurely or overwriting when `edit_generation == 0`.
pub fn mark_recovery_clean_exit(root: &Path) {
    let meta_path = root.join(RECOVERY_META_FILE);
    let Ok(text) = std::fs::read_to_string(&meta_path) else {
        return;
    };
    let Ok(mut meta) = serde_json::from_str::<RecoveryMeta>(&text) else {
        return;
    };
    if meta.edit_generation == 0 || meta.clean_exit {
        return;
    }
    meta.clean_exit = true;
    if let Ok(json) = serde_json::to_string_pretty(&meta) {
        let _ = write_bytes_atomic_sync(&meta_path, json.as_bytes());
    }
}

// ---------------------------------------------------------------------------
// Multi-Scene ProjectBundle (bundle.json)
// ---------------------------------------------------------------------------

/// One scene inside a multi-scene [`ProjectBundle`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneEntry {
    pub id: String,
    pub name: String,
    pub file: String,
}

impl Default for SceneEntry {
    fn default() -> Self {
        Self {
            id: "main".to_string(),
            name: "Main".to_string(),
            file: "scene.atlas".to_string(),
        }
    }
}

/// Manifest of all scenes inside a project folder (`bundle.json`).
/// Legacy single-scene projects without `bundle.json` load automatically as a
/// 1-scene bundle for 100% backward compatibility.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectBundle {
    pub format_version: u32,
    pub active_scene: usize,
    pub scenes: Vec<SceneEntry>,
}

impl Default for ProjectBundle {
    fn default() -> Self {
        Self {
            format_version: 1,
            active_scene: 0,
            scenes: vec![SceneEntry::default()],
        }
    }
}

impl ProjectBundle {
    pub fn active(&self) -> &SceneEntry {
        let idx = self.active_scene.min(self.scenes.len().saturating_sub(1));
        &self.scenes[idx]
    }
}

const BUNDLE_FILE: &str = "bundle.json";

fn validate_bundle_filename(file: &str) -> Result<&str, String> {
    if file.is_empty()
        || file.contains('/')
        || file.contains('\\')
        || file.contains("..")
        || file.starts_with('.')
    {
        return Err("invalid scene filename".into());
    }
    Ok(file)
}

/// Loads `bundle.json` from `project_dir`, or synthesizes a 1-scene bundle for
/// legacy single-scene projects without `bundle.json`.
pub fn load_project_bundle(project_dir: &Path) -> ProjectBundle {
    let path = project_dir.join(BUNDLE_FILE);
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(mut b) = serde_json::from_str::<ProjectBundle>(&text) {
            b.scenes.retain(|e| validate_bundle_filename(&e.file).is_ok());
            if !b.scenes.is_empty() {
                b.active_scene = b.active_scene.min(b.scenes.len() - 1);
                return b;
            }
        }
    }
    let file = if project_dir.join("scene.atlas").exists() {
        "scene.atlas"
    } else if project_dir.join("escena.atlas").exists() || project_dir.join("scene.json").exists() {
        // Legacy scene.json projects migrate saves into escena.atlas so binary
        // ATLS\x02 bytes are never written into a .json filename.
        "escena.atlas"
    } else {
        "scene.atlas"
    };
    ProjectBundle {
        format_version: 1,
        active_scene: 0,
        scenes: vec![SceneEntry {
            id: "main".to_string(),
            name: "Main".to_string(),
            file: file.to_string(),
        }],
    }
}

/// Atomically persists `bundle.json` inside `project_dir`.
pub fn save_project_bundle(project_dir: &Path, bundle: &ProjectBundle) -> Result<PathBuf, String> {
    let path = project_dir.join(BUNDLE_FILE);
    let json = serde_json::to_string_pretty(bundle).map_err(|e| e.to_string())?;
    write_bytes_atomic_sync(&path, json.as_bytes())?;
    Ok(path)
}

fn next_bundle_scene_id_and_file(project_dir: &Path, bundle: &ProjectBundle) -> (String, String) {
    for n in 2..100_000usize {
        let id = format!("scene_{n}");
        let file = format!("scene_{n}.atlas");
        let used = bundle.scenes.iter().any(|s| s.id == id || s.file == file);
        if !used && !project_dir.join(&file).exists() {
            return (id, file);
        }
    }
    let stamp = chrono_stamp();
    (format!("scene_{stamp}"), format!("scene_{stamp}.atlas"))
}

/// Adds a new scene to `bundle`, writes `initial_bytes` atomically, switches
/// `active_scene` to the new entry, and persists `bundle.json`.
pub fn add_bundle_scene(
    project_dir: &Path,
    bundle: &mut ProjectBundle,
    name: &str,
    initial_bytes: &[u8],
) -> Result<usize, String> {
    let (id, file) = next_bundle_scene_id_and_file(project_dir, bundle);
    let trimmed = name.trim();
    let display = if trimmed.is_empty() {
        format!("Scene {}", bundle.scenes.len() + 1)
    } else {
        trimmed.chars().take(48).collect()
    };
    save_bundle_scene_bytes(project_dir, &file, initial_bytes)?;
    bundle.scenes.push(SceneEntry { id, name: display, file });
    let idx = bundle.scenes.len() - 1;
    bundle.active_scene = idx;
    save_project_bundle(project_dir, bundle)?;
    Ok(idx)
}

/// Duplicates the scene at `index` into a new entry in `bundle`.
pub fn duplicate_bundle_scene(
    project_dir: &Path,
    bundle: &mut ProjectBundle,
    index: usize,
) -> Result<usize, String> {
    let entry = bundle
        .scenes
        .get(index)
        .ok_or_else(|| "scene index out of range".to_string())?
        .clone();
    let src_path = {
        let primary = project_dir.join(&entry.file);
        if primary.exists() {
            primary
        } else if (entry.file == "escena.atlas" || entry.file == "scene.atlas")
            && project_dir.join("scene.json").exists()
        {
            project_dir.join("scene.json")
        } else {
            primary
        }
    };
    let bytes = std::fs::read(&src_path).map_err(|e| e.to_string())?;
    let copy_name = format!("{} Copy", entry.name);
    add_bundle_scene(project_dir, bundle, &copy_name, &bytes)
}

/// Renames the scene at `index` in `bundle` and persists `bundle.json`.
pub fn rename_bundle_scene(
    project_dir: &Path,
    bundle: &mut ProjectBundle,
    index: usize,
    new_name: &str,
) -> Result<(), String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("scene name cannot be empty".into());
    }
    let entry = bundle
        .scenes
        .get_mut(index)
        .ok_or_else(|| "scene index out of range".to_string())?;
    entry.name = trimmed.chars().take(48).collect();
    save_project_bundle(project_dir, bundle)?;
    Ok(())
}

/// Removes the scene at `index` from `bundle` and deletes its scene file.
/// Refuses to remove the last remaining scene in a project.
pub fn delete_bundle_scene(
    project_dir: &Path,
    bundle: &mut ProjectBundle,
    index: usize,
) -> Result<(), String> {
    if bundle.scenes.len() <= 1 {
        return Err("cannot delete the last remaining scene".into());
    }
    if index >= bundle.scenes.len() {
        return Err("scene index out of range".into());
    }
    let removed = bundle.scenes.remove(index);
    if validate_bundle_filename(&removed.file).is_ok() {
        let p = project_dir.join(&removed.file);
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(PathBuf::from(format!("{}.bak", p.display())));
        let _ = std::fs::remove_file(PathBuf::from(format!("{}.tmp", p.display())));
    }
    if bundle.active_scene >= bundle.scenes.len() {
        bundle.active_scene = bundle.scenes.len() - 1;
    } else if index < bundle.active_scene {
        bundle.active_scene = bundle.active_scene.saturating_sub(1);
    }
    save_project_bundle(project_dir, bundle)?;
    Ok(())
}

/// Atomically writes scene bytes for a named bundle scene file (`.tmp` +
/// `sync_all()` + `B_T32` pre-upgrade backup + `.bak` rotation + rename).
pub fn save_bundle_scene_bytes(
    project_dir: &Path,
    file: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    save_bundle_scene_bytes_with_version(project_dir, file, bytes, env!("CARGO_PKG_VERSION"))
}

/// Same as [`save_bundle_scene_bytes`] with an explicit version string.
pub fn save_bundle_scene_bytes_with_version(
    project_dir: &Path,
    file: &str,
    bytes: &[u8],
    current_version: &str,
) -> Result<PathBuf, String> {
    let file = validate_bundle_filename(file)?;
    let migrated_name: String;
    let file = if file.ends_with(".json") && crate::atlas_v2::is_v2_bytes(bytes) {
        if file == "scene.json" {
            "escena.atlas"
        } else {
            migrated_name = format!("{}.atlas", file.trim_end_matches(".json"));
            &migrated_name
        }
    } else {
        file
    };
    std::fs::create_dir_all(project_dir).map_err(|e| e.to_string())?;
    let target = project_dir.join(file);
    let tmp = PathBuf::from(format!("{}.tmp", target.display()));
    let bak = PathBuf::from(format!("{}.bak", target.display()));

    maybe_backup_pre_upgrade(project_dir, &target, current_version);

    {
        let mut f = File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }

    if target.exists() {
        let _ = std::fs::remove_file(&bak);
        std::fs::rename(&target, &bak).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
    Ok(target)
}

/// Transparently loads a bundle scene file (binary `.atlas` v2 or JSON v1)
/// with automatic fallback to `.tmp`, `.bak`, and `versiones/` on corruption.
pub fn load_bundle_scene_bytes(
    project_dir: &Path,
    file: &str,
) -> Result<(crate::scene::Scene, Option<String>), String> {
    let file = validate_bundle_filename(file)?;
    let target = project_dir.join(file);
    if let Ok(bytes) = std::fs::read(&target) {
        if let Ok(scene) = crate::scene::Scene::from_bytes(&bytes) {
            return Ok((scene, None));
        }
    }
    if file == "scene.atlas" || file == "escena.atlas" {
        for legacy in ["scene.atlas", "escena.atlas", "scene.json"] {
            if legacy == file {
                continue;
            }
            let p = project_dir.join(legacy);
            if let Ok(bytes) = std::fs::read(&p) {
                if let Ok(scene) = crate::scene::Scene::from_bytes(&bytes) {
                    return Ok((scene, None));
                }
            }
        }
    }

    let candidates = [
        (
            PathBuf::from(format!("{}.tmp", target.display())),
            "el ultimo guardado temporal",
        ),
        (
            PathBuf::from(format!("{}.bak", target.display())),
            "la copia de seguridad previa",
        ),
    ];
    for (path, label) in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(scene) = crate::scene::Scene::from_bytes(&bytes) {
                isolate_damaged_file(project_dir, &target);
                return Ok((scene, Some(label.to_string())));
            }
        }
    }

    if file == "scene.atlas" || file == "escena.atlas" {
        let versions = list_versions(project_dir);
        for v in &versions {
            if let Ok(bytes) = std::fs::read(&v.path) {
                if let Ok(scene) = crate::scene::Scene::from_bytes(&bytes) {
                    isolate_damaged_file(project_dir, &target);
                    return Ok((scene, Some(format!("la version {}", v.filename))));
                }
            }
        }
    }

    Err("could not read the project scene file".into())
}

// ---------------------------------------------------------------------------
// Previous versions
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionInfo {
    pub path: PathBuf,
    pub filename: String,
    pub timestamp_label: String,
    pub size_bytes: u64,
}

fn chrono_stamp() -> String {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = d.as_secs();
    // Simple civil time formatting (UTC)
    let days = secs / 86400;
    let time_of_day = secs % 86400;
    let hours = time_of_day / 3600;
    let minutes = (time_of_day % 3600) / 60;
    let seconds = time_of_day % 60;

    // Approximate year/month/day
    let mut year = 1970;
    let mut d_count = days;
    loop {
        let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
        let ydays = if leap { 366 } else { 365 };
        if d_count < ydays {
            break;
        }
        d_count -= ydays;
        year += 1;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let mdays = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1;
    for &m in &mdays {
        if d_count < m {
            break;
        }
        d_count -= m;
        month += 1;
    }
    let day = d_count + 1;

    format!(
        "{:04}{:02}{:02}_{:02}{:02}{:02}_{:09}",
        year,
        month,
        day,
        hours,
        minutes,
        seconds,
        d.subsec_nanos()
    )
}

/// Saves a snapshot of current `scene.atlas` to `versiones/`, keeping the latest `keep`.
pub fn keep_version(project_dir: &Path, keep: usize) -> Result<PathBuf, String> {
    let scene_path = project_scene_file(project_dir).ok_or("no scene file to version")?;
    let versions_dir = project_dir.join("versiones");
    std::fs::create_dir_all(&versions_dir).map_err(|e| e.to_string())?;

    let stamp = chrono_stamp();
    let out_path = versions_dir.join(format!("{stamp}.atlas"));
    std::fs::copy(&scene_path, &out_path).map_err(|e| e.to_string())?;

    // Prune older versions (exempting pre-upgrade `pre_v*` backups)
    prune_versions(project_dir, keep);

    Ok(out_path)
}

/// Lists earlier versions in `versiones/`, sorted newest first.
pub fn list_versions(project_dir: &Path) -> Vec<VersionInfo> {
    let versions_dir = project_dir.join("versiones");
    let Ok(entries) = std::fs::read_dir(versions_dir) else {
        return Vec::new();
    };

    let mut list = Vec::new();
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let path = entry.path();
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if !fname.ends_with(".atlas") && !fname.ends_with(".json") {
            continue;
        }

        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(&fname);
        let timestamp_label = if stem.len() >= 15 && stem.is_ascii() && stem.as_bytes()[8] == b'_' {
            // YYYYMMDD_HHMMSS -> DD/MM HH:MM:SS
            let d = &stem[6..8];
            let m = &stem[4..6];
            let h = &stem[9..11];
            let min = &stem[11..13];
            let s = &stem[13..15];
            format!("{d}/{m}  {h}:{min}:{s}")
        } else {
            stem.to_string()
        };

        let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        list.push(VersionInfo {
            path,
            filename: fname,
            timestamp_label,
            size_bytes,
        });
    }

    // Sort newest first by filename (YYYYMMDD_HHMMSS is lexicographically chronological)
    list.sort_by(|a, b| b.filename.cmp(&a.filename));
    list
}

// ---------------------------------------------------------------------------
// Backup ZIP export & import (using miniz_oxide)
// ---------------------------------------------------------------------------

use crate::backup_import::{crc32, manifest_json, MANIFEST_NAME};

/// Backs up a standalone scene with the same layout as a managed project.
pub fn create_scene_zip(name: &str, scene: &crate::scene::Scene) -> Vec<u8> {
    let name = clean_project_name(name);
    let json = scene.to_json().into_bytes();
    let manifest = manifest_json(&name, &[("scene.atlas".to_string(), json.as_slice())]);
    build_zip(&[
        (format!("{name}/scene.atlas"), json),
        (format!("{name}/{MANIFEST_NAME}"), manifest),
    ])
}

/// Packs one project (or all projects in `root`) into a ZIP buffer.
pub fn create_projects_zip(root: &Path, project_name: Option<&str>) -> Result<Vec<u8>, String> {
    let mut files_to_pack: Vec<(String, Vec<u8>)> = Vec::new();

    let dirs: Vec<PathBuf> = match project_name {
        Some(name) => vec![root.join(name)],
        None => {
            let mut list = Vec::new();
            if let Ok(entries) = std::fs::read_dir(root) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        list.push(p);
                    }
                }
            }
            list
        }
    };

    for dir in dirs {
        let pname = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Proyecto");
        let mut mine = Vec::new();
        pack_dir_files(&dir, pname, &mut mine)?;
        // A manifest left by an older restore is replaced by a fresh one.
        let own = format!("{pname}/{MANIFEST_NAME}");
        mine.retain(|(n, _)| *n != own);
        if !mine.is_empty() {
            let rel: Vec<(String, &[u8])> = mine
                .iter()
                .map(|(n, b)| (n[pname.len() + 1..].to_string(), b.as_slice()))
                .collect();
            let manifest = manifest_json(pname, &rel);
            mine.push((own, manifest));
        }
        files_to_pack.extend(mine);
    }

    if files_to_pack.is_empty() {
        return Err("no files found to include in backup ZIP".into());
    }

    Ok(build_zip(&files_to_pack))
}

fn pack_dir_files(
    dir: &Path,
    prefix: &str,
    out: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), String> {
    if !dir.exists() {
        return Ok(());
    }
    let entries = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    for entry in entries.flatten() {
        let ft = entry.file_type().map_err(|e| e.to_string())?;
        if ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        let fname = match p.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };
        let rel_name = format!("{prefix}/{fname}");
        if ft.is_dir() {
            pack_dir_files(&p, &rel_name, out)?;
        } else {
            let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
            out.push((rel_name, bytes));
        }
    }
    Ok(())
}

pub(crate) fn build_zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let raw_total: usize = files.iter().map(|(n, d)| n.len() + d.len()).sum();
    let cd_est: usize = files.iter().map(|(n, _)| 46 + n.len()).sum();
    let mut out = Vec::with_capacity(raw_total / 2 + cd_est + files.len() * 30 + 64);
    let mut central = Vec::with_capacity(cd_est);

    for (name, data) in files {
        let local_offset = out.len();
        let comp = miniz_oxide::deflate::compress_to_vec(data, 6);
        let crc = crc32(data);
        let name_bytes = name.as_bytes();
        let comp_len = (comp.len() as u32).to_le_bytes();
        let raw_len = (data.len() as u32).to_le_bytes();
        let name_len = (name_bytes.len() as u16).to_le_bytes();
        let crc_le = crc.to_le_bytes();

        // Local file header (PK\x03\x04)
        let mut lfh = [0u8; 30];
        lfh[0..4].copy_from_slice(b"PK\x03\x04");
        lfh[4..6].copy_from_slice(&20u16.to_le_bytes()); // version needed
        lfh[6..8].copy_from_slice(&0x800u16.to_le_bytes()); // UTF-8 names
        lfh[8..10].copy_from_slice(&8u16.to_le_bytes()); // deflate
        lfh[14..18].copy_from_slice(&crc_le);
        lfh[18..22].copy_from_slice(&comp_len);
        lfh[22..26].copy_from_slice(&raw_len);
        lfh[26..28].copy_from_slice(&name_len);
        out.extend_from_slice(&lfh);
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&comp);

        // Central directory entry (PK\x01\x02)
        let mut cdh = [0u8; 46];
        cdh[0..4].copy_from_slice(b"PK\x01\x02");
        cdh[4..6].copy_from_slice(&20u16.to_le_bytes()); // version made by
        cdh[6..8].copy_from_slice(&20u16.to_le_bytes()); // version needed
        cdh[8..10].copy_from_slice(&0x800u16.to_le_bytes()); // UTF-8 names
        cdh[10..12].copy_from_slice(&8u16.to_le_bytes()); // deflate
        cdh[16..20].copy_from_slice(&crc_le);
        cdh[20..24].copy_from_slice(&comp_len);
        cdh[24..28].copy_from_slice(&raw_len);
        cdh[28..30].copy_from_slice(&name_len);
        cdh[42..46].copy_from_slice(&(local_offset as u32).to_le_bytes());
        central.extend_from_slice(&cdh);
        central.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len();
    out.extend_from_slice(&central);

    // End of central directory (PK\x05\x06)
    let mut eocd = [0u8; 22];
    eocd[0..4].copy_from_slice(b"PK\x05\x06");
    eocd[8..10].copy_from_slice(&(files.len() as u16).to_le_bytes());
    eocd[10..12].copy_from_slice(&(files.len() as u16).to_le_bytes());
    eocd[12..16].copy_from_slice(&(central.len() as u32).to_le_bytes());
    eocd[16..20].copy_from_slice(&(cd_offset as u32).to_le_bytes());
    out.extend_from_slice(&eocd);

    out
}

/// Unpacks every project found inside a backup ZIP buffer into `root`.
/// Returns (number of restored projects, first project name). Safe, atomic and
/// never overwrites: see `backup_import` (use `backup_import::import_zip` for the full report).
pub fn restore_projects_from_zip(zip_data: &[u8], root: &Path) -> Result<(usize, String), String> {
    let r = crate::backup_import::import_zip(zip_data, root)?;
    match r.projects.first() {
        Some(first) => Ok((r.projects.len(), first.name.clone())),
        None => Err(r.failures.first().map(|(p, e)| format!("{p}: {e}")).unwrap_or_else(|| "nothing to restore".into())),
    }
}

/// Entry names of a ZIP after checking every entry's CRC and size.
pub fn zip_entry_names(data: &[u8]) -> Result<Vec<String>, String> {
    crate::backup_import::verify_zip_entries(data, &crate::backup_import::Limits::default())
}

#[cfg(test)]
fn unpack_zip(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    crate::backup_import::read_zip(data, &crate::backup_import::Limits::default())
}

// ---------------------------------------------------------------------------
// "Mis modelos" / Library
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryItem {
    pub name: String,
    pub dir: PathBuf,
    pub modified: u64,
    pub size_bytes: u64,
}

/// Saves an object to the library folder (`<library_root>/<name>/objeto.json`).
pub fn save_to_library(
    library_root: &Path,
    name: &str,
    object: &Object,
) -> Result<PathBuf, String> {
    let clean = clean_project_name(name);
    let item_dir = library_root.join(&clean);
    if item_dir.exists() {
        let _ = std::fs::remove_dir_all(&item_dir);
    }
    std::fs::create_dir_all(&item_dir).map_err(|e| e.to_string())?;

    let json = serde_json::to_string_pretty(object).map_err(|e| e.to_string())?;
    let out_file = item_dir.join("objeto.json");
    std::fs::write(&out_file, json.as_bytes()).map_err(|e| e.to_string())?;

    Ok(item_dir)
}

/// Lists all saved items in the library directory.
pub fn list_library_items(library_root: &Path) -> Vec<LibraryItem> {
    let mut list = Vec::new();
    let Ok(entries) = std::fs::read_dir(library_root) else {
        return list;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let is_dir = match entry.file_type() {
            Ok(ft) if ft.is_dir() => true,
            Ok(ft) if ft.is_symlink() => path.is_dir(),
            Ok(_) => false,
            Err(_) => path.is_dir(),
        };
        if !is_dir {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if name.starts_with('.') || name.is_empty() {
            continue;
        }
        let obj_json = path.join("objeto.json");
        let Ok(meta) = std::fs::metadata(&obj_json) else {
            continue;
        };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let size_bytes = meta.len();

        list.push(LibraryItem {
            name,
            dir: path,
            modified,
            size_bytes,
        });
    }

    list.sort_by_cached_key(|a| a.name.to_lowercase());
    list
}

/// Loads a library object from its item folder (`objeto.json`).
pub fn load_from_library(item_dir: &Path) -> Result<Object, String> {
    let obj_json = item_dir.join("objeto.json");
    let content = std::fs::read_to_string(&obj_json).map_err(|e| e.to_string())?;
    serde_json::from_str(&content).map_err(|e| e.to_string())
}

/// Deletes a model from the library.
pub fn delete_library_item(item_dir: &Path) -> Result<(), String> {
    if item_dir.exists() {
        std::fs::remove_dir_all(item_dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_and_unique_names() {
        assert_eq!(
            clean_project_name("  My:Cool/Project?  "),
            "My Cool Project"
        );
        assert_eq!(clean_project_name("..."), "Proyecto");
        assert_eq!(clean_project_name(""), "Proyecto");
        assert!(!clean_project_name(&"é".repeat(30)).is_empty());

        let tmp = std::env::temp_dir().join("atlas_test_unique_names");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::create_dir_all(&tmp);

        let n1 = unique_project_name(&tmp, "Demo");
        assert_eq!(n1, "Demo");
        let _ = create_project(&tmp, &n1).unwrap();

        let n2 = unique_project_name(&tmp, "Demo");
        assert_eq!(n2, "Demo 2");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn project_crud_and_atomic_save() {
        let tmp = std::env::temp_dir().join("atlas_test_project_crud");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::create_dir_all(&tmp);

        let pdir = create_project(&tmp, "TestProj").expect("create project");
        assert!(pdir.join("models").exists());
        assert!(pdir.join("textures").exists());
        assert!(pdir.join("versiones").exists());

        // Save scene
        let saved = save_project_scene(&pdir, &crate::scene::Scene::startup().to_json())
            .expect("save scene");
        assert!(saved.exists());

        let (loaded, recovered) = load_project_scene(&pdir).expect("load scene");
        assert!(recovered.is_none());
        assert!(crate::scene::Scene::from_json(&loaded).is_ok());

        // Rename
        let renamed = rename_project(&tmp, "TestProj", "TestProjRenamed").expect("rename");
        assert_eq!(renamed, "TestProjRenamed");
        assert!(tmp.join("TestProjRenamed").exists());

        // Duplicate
        let dup = duplicate_project(&tmp, "TestProjRenamed").expect("duplicate");
        assert!(dup.contains("copia"));
        assert!(tmp.join(&dup).join("scene.atlas").exists());

        // Delete
        delete_project(&tmp, &renamed).expect("delete");
        assert!(!tmp.join(&renamed).exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn recovers_valid_scene_without_overwriting_corrupt_source() {
        let root = std::env::temp_dir().join("atlas_test_scene_recovery");
        let _ = std::fs::remove_dir_all(&root);
        let dir = create_project(&root, "Recovery").unwrap();
        let json = crate::scene::Scene::startup().to_json();
        save_project_scene(&dir, &json).unwrap();
        save_project_scene(&dir, &json).unwrap();
        std::fs::write(dir.join("scene.atlas"), "{broken").unwrap();
        let (recovered, source) = load_project_scene(&dir).unwrap();
        assert_eq!(recovered, json);
        assert!(source.is_some());
        assert!(std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("scene_dañado_")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn versions_rotation() {
        let tmp = std::env::temp_dir().join("atlas_test_versions");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::create_dir_all(&tmp);

        let pdir = create_project(&tmp, "VerProj").unwrap();
        save_project_scene(&pdir, &crate::scene::Scene::startup().to_json()).unwrap();

        let v1 = keep_version(&pdir, 2).unwrap();
        assert!(v1.exists());

        let list = list_versions(&pdir);
        assert_eq!(list.len(), 1);
        assert!(!list[0].timestamp_label.is_empty());
        for _ in 0..12 {
            keep_version(&pdir, 10).unwrap();
        }
        assert_eq!(list_versions(&pdir).len(), 10);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn zip_checksum_and_unsafe_paths() {
        assert_eq!(crc32(b"123456789"), 0xcbf43926);
        assert!(unpack_zip(&build_zip(&[("../escape.atlas".into(), b"{}".to_vec())])).is_err());
        assert!(unpack_zip(&build_zip(&[("/escape.atlas".into(), b"{}".to_vec())])).is_err());
        let mut zip = build_zip(&[("demo/scene.atlas".into(), b"{}".to_vec())]);
        let central = zip.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        zip[central + 16] ^= 1;
        assert!(unpack_zip(&zip).is_err());
    }

    #[test]
    fn backup_zip_roundtrip() {
        let tmp = std::env::temp_dir().join("atlas_test_zip_backup");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::create_dir_all(&tmp);

        let pdir = create_project(&tmp, "BackupDemo").unwrap();
        save_project_scene(&pdir, &crate::scene::Scene::startup().to_json()).unwrap();

        let zip_bytes = create_projects_zip(&tmp, Some("BackupDemo")).expect("create zip");
        assert!(!zip_bytes.is_empty());

        // Restore into a different root
        let restore_root = tmp.join("restored");
        let (count, first) =
            restore_projects_from_zip(&zip_bytes, &restore_root).expect("restore zip");
        assert_eq!(count, 1);
        assert_eq!(first, "BackupDemo");
        assert!(restore_root.join("BackupDemo").join("scene.atlas").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn library_save_and_load() {
        let tmp = std::env::temp_dir().join("atlas_test_library");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::create_dir_all(&tmp);

        let mut obj = Object::new(
            1,
            "TestCube",
            crate::scene::ObjKind::Mesh(crate::mesh::MeshRef::new(crate::primitives::cube(2.0))),
        );
        obj.location = glam::Vec3::new(1.0, 2.0, 3.0);
        obj.rotation = glam::Vec3::new(15.0, 30.0, 60.0);
        obj.material.base_color = [0.1, 0.2, 0.3, 1.0];
        obj.material
            .base_tex
            .embed_force(b"library texture bytes", "image/png");
        let item_dir = save_to_library(&tmp, "MiCubo", &obj).expect("save to library");
        assert!(item_dir.join("objeto.json").exists());

        let items = list_library_items(&tmp);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "MiCubo");

        let loaded = load_from_library(&item_dir).expect("load from library");
        assert_eq!(loaded, obj);

        delete_library_item(&item_dir).expect("delete library item");
        assert!(!item_dir.exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn binary_v2_save_load_and_corrupt_fallback() {
        let root = std::env::temp_dir().join(format!("atlas_test_v2_io_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = create_project(&root, "V2Proj").unwrap();

        let mut s1 = crate::scene::Scene::startup();
        s1.objects[0].location.x = 3.5;
        let bytes1 = s1.to_bytes_v2().unwrap();
        save_project_bytes(&dir, &bytes1).unwrap();

        let mut s2 = s1.clone();
        s2.objects[0].location.y = -2.25;
        let bytes2 = s2.to_bytes_v2().unwrap();
        save_project_bytes(&dir, &bytes2).unwrap();

        let (loaded, rec) = load_project_scene_bytes(&dir).unwrap();
        assert!(rec.is_none());
        assert_eq!(loaded, s2);

        // Corrupt primary scene.atlas -> must recover s1 cleanly from .bak
        std::fs::write(dir.join("scene.atlas"), b"ATLS\x02corrupted_crc").unwrap();
        let (fallback, source) = load_project_scene_bytes(&dir).unwrap();
        assert!(source.is_some());
        assert_eq!(fallback, s1);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pre_upgrade_backup_created_and_exempt_from_pruning() {
        let root = std::env::temp_dir().join(format!("atlas_test_pre_upgrade_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = create_project(&root, "UpgradeProj").unwrap();

        let mut old_scene = crate::scene::Scene::startup();
        old_scene.saved_by_version = "0.3.10".into();
        let old_bytes = old_scene.to_bytes_v2().unwrap();
        save_project_bytes_with_version(&dir, &old_bytes, "0.3.10").unwrap();
        assert!(!dir.join("versiones").join("pre_v0.3.10.atlas").exists());

        // Saving under a newer version triggers pre-upgrade backup.
        let mut new_scene = old_scene.clone();
        new_scene.saved_by_version = "0.3.17".into();
        new_scene.objects[0].location.z = 5.0;
        let new_bytes = new_scene.to_bytes_v2().unwrap();
        save_project_bytes_with_version(&dir, &new_bytes, "0.3.17").unwrap();
        let pre = dir.join("versiones").join("pre_v0.3.10.atlas");
        assert!(pre.exists(), "pre-upgrade backup must exist");

        // Even after aggressive pruning (keep=2), pre_v0.3.10.atlas survives.
        for i in 0..5 {
            save_named_version_bytes(&dir, &new_bytes, Some(&format!("snap_{i}")), 2).unwrap();
        }
        assert!(pre.exists(), "pre_v* backups must be exempt from pruning");
        let non_pre = list_versions(&dir)
            .into_iter()
            .filter(|v| !v.filename.starts_with("pre_v"))
            .count();
        assert_eq!(non_pre, 2);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn recovery_ring_ab_flip_bt18_guard_and_corrupt_slot_fallback() {
        let root = std::env::temp_dir().join(format!("atlas_test_recovery_ring_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let mut s1 = crate::scene::Scene::startup();
        s1.objects[0].location.x = 1.0;
        let bytes1 = s1.to_bytes_v2().unwrap();

        // B_T18 guard: edit_generation == 0 must refuse to write!
        let mut meta0 = RecoveryMeta {
            edit_generation: 0,
            project_name: "Demo".into(),
            ..Default::default()
        };
        assert!(write_recovery_slot(&root, &mut meta0, &bytes1).is_err());
        assert!(check_pending_recovery(&root).is_none());

        // Generation 1 writes slot_a (0)
        let mut meta = RecoveryMeta {
            edit_generation: 1,
            project_name: "Demo".into(),
            saved_unix: 1000,
            app_version: "0.3.17".into(),
            ..Default::default()
        };
        let p1 = write_recovery_slot(&root, &mut meta, &bytes1).unwrap();
        assert_eq!(meta.active_slot, 0);
        assert!(p1.ends_with("slot_a.atlas"));

        // Generation 2 flips to slot_b (1)
        let mut s2 = s1.clone();
        s2.objects[0].location.x = 2.0;
        let bytes2 = s2.to_bytes_v2().unwrap();
        meta.edit_generation = 2;
        meta.saved_unix = 1004;
        let p2 = write_recovery_slot(&root, &mut meta, &bytes2).unwrap();
        assert_eq!(meta.active_slot, 1);
        assert!(p2.ends_with("slot_b.atlas"));

        // Pending recovery returns slot_b
        let (found_meta, found_path) = check_pending_recovery(&root).unwrap();
        assert_eq!(found_meta.edit_generation, 2);
        assert_eq!(found_path, p2);

        // Corrupt active slot_b -> check_pending_recovery falls back cleanly to slot_a!
        std::fs::write(&p2, b"ATLS\x02truncated").unwrap();
        let (_, fallback_path) = check_pending_recovery(&root).unwrap();
        assert_eq!(fallback_path, p1);

        // Clean exit flips clean_exit = true without deleting slots
        mark_recovery_clean_exit(&root);
        assert!(check_pending_recovery(&root).is_none());
        assert!(p1.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn project_bundle_legacy_fallback_and_multi_scene_crud() {
        let root = std::env::temp_dir().join(format!("atlas_test_bundle_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = create_project(&root, "MultiScene").unwrap();

        // Legacy single-scene project without bundle.json
        let s1 = crate::scene::Scene::startup();
        save_project_bytes(&dir, &s1.to_bytes_v2().unwrap()).unwrap();
        let mut bundle = load_project_bundle(&dir);
        assert_eq!(bundle.scenes.len(), 1);
        assert_eq!(bundle.scenes[0].name, "Main");
        assert_eq!(bundle.scenes[0].file, "scene.atlas");

        // Add second scene
        let s2 = crate::scene::Scene {
            frame_end: 250,
            ..Default::default()
        };
        let idx2 = add_bundle_scene(&dir, &mut bundle, "Intro", &s2.to_bytes_v2().unwrap()).unwrap();
        assert_eq!(idx2, 1);
        assert_eq!(bundle.scenes.len(), 2);
        assert_eq!(bundle.active_scene, 1);

        // Duplicate second scene
        let idx3 = duplicate_bundle_scene(&dir, &mut bundle, 1).unwrap();
        assert_eq!(idx3, 2);
        assert_eq!(bundle.scenes.len(), 3);
        let (loaded3, _) = load_bundle_scene_bytes(&dir, &bundle.scenes[2].file).unwrap();
        assert_eq!(loaded3.frame_end, 250);

        // Rename third scene
        rename_bundle_scene(&dir, &mut bundle, 2, "Outro").unwrap();
        assert_eq!(load_project_bundle(&dir).scenes[2].name, "Outro");

        // Delete scenes down to 1, then refuse deleting the last one
        delete_bundle_scene(&dir, &mut bundle, 2).unwrap();
        delete_bundle_scene(&dir, &mut bundle, 1).unwrap();
        assert_eq!(bundle.scenes.len(), 1);
        assert!(delete_bundle_scene(&dir, &mut bundle, 0).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_scene_json_never_overwritten_with_binary_v2() {
        let root = std::env::temp_dir().join(format!(
            "atlas_test_legacy_json_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let dir = create_project(&root, "LegacyJson").unwrap();

        let mut legacy = crate::scene::Scene::startup();
        legacy.frame_end = 77;
        let json_bytes = serde_json::to_vec_pretty(&legacy).unwrap();
        std::fs::write(dir.join("scene.json"), &json_bytes).unwrap();

        // Bundle resolution migrates save target away from .json to escena.atlas.
        let bundle = load_project_bundle(&dir);
        assert_eq!(bundle.active().file, "escena.atlas");
        let (loaded, _) = load_bundle_scene_bytes(&dir, &bundle.active().file).unwrap();
        assert_eq!(loaded.frame_end, 77);

        // Even a direct save_bundle_scene_bytes("scene.json", v2) must NEVER
        // write binary ATLS\x02 bytes into scene.json!
        let mut updated = legacy.clone();
        updated.frame_end = 199;
        let v2_bytes = updated.to_bytes_v2().unwrap();
        let written = save_bundle_scene_bytes(&dir, "scene.json", &v2_bytes).unwrap();
        assert_eq!(
            written.file_name().and_then(|n| n.to_str()),
            Some("escena.atlas")
        );

        let raw_json = std::fs::read(dir.join("scene.json")).unwrap();
        assert!(
            !crate::atlas_v2::is_v2_bytes(&raw_json),
            "scene.json must stay valid UTF-8 JSON"
        );
        assert!(std::str::from_utf8(&raw_json).is_ok());

        // Subsequent project load picks up the migrated binary v2 escena.atlas.
        let (reloaded, _) = load_project_scene_bytes(&dir).unwrap();
        assert_eq!(reloaded.frame_end, 199);

        let _ = std::fs::remove_dir_all(&root);
    }
}
