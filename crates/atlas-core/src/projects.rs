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
        if !path.is_dir() {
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

        let scene_path = project_scene_file(&path);
        let thumb_path = path.join("thumb.png");
        let thumbnail = if thumb_path.exists() {
            Some(thumb_path)
        } else {
            None
        };

        let modified = scene_path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .or_else(|| std::fs::metadata(&path).ok())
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

/// Returns the primary scene file in a project folder (`scene.atlas` or legacy `scene.json`).
pub fn project_scene_file(project_dir: &Path) -> Option<PathBuf> {
    let atlas = project_dir.join("scene.atlas");
    if atlas.exists() {
        return Some(atlas);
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
        if entry.file_type().map_err(|e| e.to_string())?.is_symlink() {
            continue;
        }
        let p = entry.path();
        let fname = match p.file_name() {
            Some(n) => n,
            None => continue,
        };
        let target = to.join(fname);
        if p.is_dir() {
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

fn isolate_damaged_scene(project_dir: &Path) {
    let target = project_dir.join("scene.atlas");
    if target.exists() {
        let now = chrono_stamp();
        let damaged = project_dir.join(format!("scene_dañado_{now}.atlas"));
        let _ = std::fs::rename(target, damaged);
    }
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

    // Prune older versions
    let mut all = list_versions(project_dir);
    let keep_count = keep.max(1);
    if all.len() > keep_count {
        for old in all.drain(keep_count..) {
            let _ = std::fs::remove_file(old.path);
        }
    }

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
        let path = entry.path();
        if path.is_dir() {
            continue;
        }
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

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

/// Backs up a standalone scene with the same layout as a managed project.
pub fn create_scene_zip(name: &str, scene: &crate::scene::Scene) -> Vec<u8> {
    build_zip(&[(
        format!("{}/scene.atlas", clean_project_name(name)),
        scene.to_json().into_bytes(),
    )])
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
        pack_dir_files(&dir, pname, &mut files_to_pack)?;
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
        if entry.file_type().map_err(|e| e.to_string())?.is_symlink() {
            continue;
        }
        let p = entry.path();
        let fname = match p.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };
        let rel_name = format!("{prefix}/{fname}");
        if p.is_dir() {
            pack_dir_files(&p, &rel_name, out)?;
        } else {
            let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
            out.push((rel_name, bytes));
        }
    }
    Ok(())
}

fn build_zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for (name, data) in files {
        let local_offset = out.len();
        let comp = miniz_oxide::deflate::compress_to_vec(data, 6);
        let crc = crc32(data);

        // Local file header (PK\x03\x04)
        out.extend(b"PK\x03\x04");
        out.extend(20u16.to_le_bytes()); // version needed
        out.extend(0x800u16.to_le_bytes()); // UTF-8 names
        out.extend(8u16.to_le_bytes()); // deflate
        out.extend(0u16.to_le_bytes()); // mod time
        out.extend(0u16.to_le_bytes()); // mod date
        out.extend(crc.to_le_bytes());
        out.extend((comp.len() as u32).to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out.extend((name.len() as u16).to_le_bytes());
        out.extend(0u16.to_le_bytes()); // extra len
        out.extend(name.as_bytes());
        out.extend(&comp);

        // Central directory entry (PK\x01\x02)
        central.extend(b"PK\x01\x02");
        central.extend(20u16.to_le_bytes()); // version made by
        central.extend(20u16.to_le_bytes()); // version needed
        central.extend(0x800u16.to_le_bytes()); // UTF-8 names
        central.extend(8u16.to_le_bytes()); // deflate
        central.extend(0u16.to_le_bytes()); // mod time
        central.extend(0u16.to_le_bytes()); // mod date
        central.extend(crc.to_le_bytes());
        central.extend((comp.len() as u32).to_le_bytes());
        central.extend((data.len() as u32).to_le_bytes());
        central.extend((name.len() as u16).to_le_bytes());
        central.extend(0u16.to_le_bytes()); // extra len
        central.extend(0u16.to_le_bytes()); // comment len
        central.extend(0u16.to_le_bytes()); // disk start
        central.extend(0u16.to_le_bytes()); // internal attr
        central.extend(0u32.to_le_bytes()); // external attr
        central.extend((local_offset as u32).to_le_bytes());
        central.extend(name.as_bytes());
    }

    let cd_offset = out.len();
    out.extend(&central);

    // End of central directory (PK\x05\x06)
    out.extend(b"PK\x05\x06");
    out.extend(0u16.to_le_bytes()); // disk number
    out.extend(0u16.to_le_bytes()); // start disk
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend((cd_offset as u32).to_le_bytes());
    out.extend(0u16.to_le_bytes()); // comment len

    out
}

/// Unpacks every project found inside a backup ZIP buffer into `root`.
/// Returns (number of restored projects, first project name).
pub fn restore_projects_from_zip(zip_data: &[u8], root: &Path) -> Result<(usize, String), String> {
    let files = unpack_zip(zip_data)?;
    if files.is_empty() {
        return Err("empty or invalid ZIP archive".into());
    }

    // Find all prefixes that contain a scene file (e.g. "MyProject/scene.atlas")
    let mut prefixes = Vec::new();
    for (name, _) in &files {
        let clean = name.replace('\\', "/");
        if clean.ends_with("/scene.atlas") {
            let pre = &clean[..clean.len() - "scene.atlas".len()];
            if !prefixes.contains(&pre.to_string()) {
                prefixes.push(pre.to_string());
            }
        } else if clean.ends_with("/scene.json") {
            let pre = &clean[..clean.len() - "scene.json".len()];
            if !prefixes.contains(&pre.to_string()) {
                prefixes.push(pre.to_string());
            }
        }
    }

    if prefixes.is_empty() {
        // Maybe files are at the root of the ZIP
        let has_scene = files
            .iter()
            .any(|(n, _)| n == "scene.atlas" || n == "scene.json");
        if has_scene {
            prefixes.push("".to_string());
        } else {
            return Err("this file is not an ATLAS 3D project backup (missing scene file)".into());
        }
    }

    let mut restored_count = 0;
    let mut first_name = String::new();

    for pre in prefixes {
        let raw_name = pre.trim_matches('/');
        let base_name = if raw_name.is_empty() {
            "Proyecto_Recuperado"
        } else {
            raw_name.split('/').next_back().unwrap_or(raw_name)
        };
        let unique = unique_project_name(root, base_name);
        let dest = root.join(&unique);
        std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;

        for (name, content) in &files {
            let norm = name.replace('\\', "/");
            if !norm.starts_with(&pre) {
                continue;
            }
            let rel = &norm[pre.len()..];
            let rel_clean = rel.trim_start_matches('/');
            if rel_clean.is_empty() || rel_clean.contains("..") {
                continue;
            }
            let out_file = dest.join(rel_clean);
            if let Some(parent) = out_file.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&out_file, content).map_err(|e| e.to_string())?;
        }

        if restored_count == 0 {
            first_name = unique;
        }
        restored_count += 1;
    }

    Ok((restored_count, first_name))
}

/// Entry names of a ZIP after checking every entry's CRC and size.
pub fn zip_entry_names(data: &[u8]) -> Result<Vec<String>, String> {
    Ok(unpack_zip(data)?.into_iter().map(|(n, _)| n).collect())
}

fn unpack_zip(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    if data.len() < 22 {
        return Err("corrupt ZIP: too short".into());
    }
    let scan = data.len().saturating_sub(65536 + 22);
    let mut eocd = None;
    for o in (scan..=data.len() - 22).rev() {
        if &data[o..o + 4] == b"PK\x05\x06" {
            eocd = Some(o);
            break;
        }
    }
    let Some(eocd) = eocd else {
        return Err("corrupt ZIP: missing end of central directory".into());
    };

    let u16_at = |o: usize| u16::from_le_bytes([data[o], data[o + 1]]) as usize;
    let u32_at = |o: usize| u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);

    let count = u16_at(eocd + 10);
    let cd_off = u32_at(eocd + 16) as usize;
    if count == 0xFFFF || cd_off == 0xFFFF_FFFF {
        return Err("zip64 is not supported".into());
    }

    let mut out = Vec::new();
    let mut total_size = 0usize;
    let mut p = cd_off;
    for _ in 0..count {
        if p > data.len().saturating_sub(46) || &data[p..p + 4] != b"PK\x01\x02" {
            return Err("corrupt ZIP directory".into());
        }
        let method = u16_at(p + 10);
        let expected_crc = u32_at(p + 16);
        if u16_at(p + 8) & 1 != 0 {
            return Err("encrypted ZIP is unsupported".into());
        }
        let comp = u32_at(p + 20) as usize;
        let uncomp = u32_at(p + 24) as usize;
        total_size = total_size.saturating_add(uncomp);
        if total_size > 512 * 1024 * 1024 {
            return Err("ZIP exceeds 512 MB".into());
        }
        let nl = u16_at(p + 28);
        let el = u16_at(p + 30);
        let cl = u16_at(p + 32);
        let local = u32_at(p + 42) as usize;
        p += 46;
        if p + nl + el + cl > data.len() {
            return Err("corrupt ZIP filename".into());
        }
        let name = String::from_utf8_lossy(&data[p..p + nl]).replace('\\', "/");
        p += nl + el + cl;

        if local > data.len().saturating_sub(30) || &data[local..local + 4] != b"PK\x03\x04" {
            return Err("corrupt ZIP local header".into());
        }
        let data_at = local + 30 + u16_at(local + 26) + u16_at(local + 28);
        if data_at > data.len() || comp > data.len() - data_at {
            return Err("corrupt ZIP payload".into());
        }
        if name.starts_with('/') || name.contains(':') || name.split('/').any(|c| c == "..") {
            return Err("unsafe ZIP path".into());
        }
        if name.ends_with('/') || name.contains("..") {
            continue;
        }

        let bytes = match method {
            0 => data[data_at..data_at + comp].to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(
                &data[data_at..data_at + comp],
                128 * 1024 * 1024,
            )
            .map_err(|e| format!("decompress error: {e:?}"))?,
            _ => return Err("unsupported ZIP compression".into()),
        };
        if bytes.len() != uncomp || crc32(&bytes) != expected_crc {
            return Err("corrupt ZIP checksum or size".into());
        }
        out.push((name, bytes));
    }

    Ok(out)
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
        if !path.is_dir() {
            continue;
        }
        let obj_json = path.join("objeto.json");
        if !obj_json.exists() {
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

        let meta = std::fs::metadata(&obj_json).ok();
        let modified = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let size_bytes = meta.map(|m| m.len()).unwrap_or(0);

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
}
