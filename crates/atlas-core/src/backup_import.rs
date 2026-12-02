//! Safe import of project backups (ZIP), with versioned manifest and batch restore.
//!
//! Rules (see tests):
//! * every entry path is validated with `Path::components` (only normal names;
//!   no absolute paths, `..`, drive prefixes like `C:`, NUL or control characters);
//! * limits against zip bombs (entry count, size per entry, total size, ratio);
//! * the whole archive is read and verified (CRC, manifest) in memory BEFORE
//!   anything is written; each project is then extracted into a hidden
//!   `.Name.importando` folder next to the final one and renamed at the end,
//!   so a failure never leaves half a project nor touches existing projects;
//! * an existing project is never overwritten: the copy gets a new name and
//!   the final name is reported;
//! * backups made before the manifest existed still import, with a warning.

use crate::projects::{clean_project_name, unique_project_name};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const MANIFEST_NAME: &str = "manifest.json";
/// Manifest format written by this version. Newer formats are refused.
pub const MANIFEST_FORMAT: u32 = 1;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_entries: usize,
    pub max_entry_bytes: usize,
    pub max_total_bytes: usize,
    /// Declared total size / archive size above which a big archive is refused.
    pub max_ratio: usize,
    /// The ratio only applies above this total size (small files compress a lot legitimately).
    pub ratio_floor: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_entries: 50_000,
            max_entry_bytes: 128 * 1024 * 1024,
            max_total_bytes: 512 * 1024 * 1024,
            max_ratio: 1_000,
            ratio_floor: 64 * 1024 * 1024,
        }
    }
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// Validates an entry name and returns its normal components, or `None` if unsafe.
pub fn safe_components(name: &str) -> Option<Vec<String>> {
    if name.is_empty() || name.contains('\0') || name.chars().any(|c| c.is_control()) {
        return None;
    }
    let name: Cow<'_, str> = if name.contains('\\') { Cow::Owned(name.replace('\\', "/")) } else { Cow::Borrowed(name) };
    let mut out = Vec::new();
    for c in Path::new(name.as_ref()).components() {
        match c {
            // `:` also catches `C:` on every OS, not only where `Prefix` exists.
            Component::Normal(s) => {
                let s = s.to_str()?;
                if s.contains(':') || s.ends_with(' ') || s.ends_with('.') {
                    return None;
                }
                out.push(s.to_string());
            }
            _ => return None,
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Fast path validation when only checking safety (no `Vec<String>` allocation).
fn is_safe_path(name: &str) -> bool {
    if name.is_empty() || name.contains('\0') || name.chars().any(|c| c.is_control()) {
        return false;
    }
    let name: Cow<'_, str> = if name.contains('\\') { Cow::Owned(name.replace('\\', "/")) } else { Cow::Borrowed(name) };
    let mut any = false;
    for c in Path::new(name.as_ref()).components() {
        match c {
            Component::Normal(s) => {
                let Some(s) = s.to_str() else { return false };
                if s.contains(':') || s.ends_with(' ') || s.ends_with('.') {
                    return false;
                }
                any = true;
            }
            _ => return false,
        }
    }
    any
}

// ---------------------------------------------------------------------------
// ZIP reading
// ---------------------------------------------------------------------------

/// Walks and verifies every entry in a ZIP archive, passing each `(normalized_name, bytes)`
/// to `on_entry` after size and CRC32 checks.
fn walk_zip(
    data: &[u8],
    lim: &Limits,
    mut on_entry: impl FnMut(String, Vec<u8>),
) -> Result<(), String> {
    if data.len() < 22 {
        return Err("corrupt ZIP: too short".into());
    }
    let scan = data.len().saturating_sub(65536 + 22);
    let eocd = (scan..=data.len() - 22).rev().find(|&o| &data[o..o + 4] == b"PK\x05\x06");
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
    if count > lim.max_entries {
        return Err("ZIP has too many files".into());
    }

    let mut names = HashSet::with_capacity(count.min(4096));
    let mut total = 0usize;
    let mut p = cd_off;
    for _ in 0..count {
        if p > data.len().saturating_sub(46) || &data[p..p + 4] != b"PK\x01\x02" {
            return Err("corrupt ZIP directory".into());
        }
        let flags = u16_at(p + 8);
        let method = u16_at(p + 10);
        let expected_crc = u32_at(p + 16);
        if flags & 1 != 0 {
            return Err("encrypted ZIP is unsupported".into());
        }
        let comp = u32_at(p + 20) as usize;
        let uncomp = u32_at(p + 24) as usize;
        if uncomp > lim.max_entry_bytes {
            return Err("a file inside the ZIP is too large".into());
        }
        total = total.saturating_add(uncomp);
        if total > lim.max_total_bytes {
            return Err("ZIP exceeds the size limit".into());
        }
        if total > lim.ratio_floor && total / data.len().max(1) > lim.max_ratio {
            return Err("ZIP compression ratio is suspicious (possible zip bomb)".into());
        }
        let (nl, el, cl) = (u16_at(p + 28), u16_at(p + 30), u16_at(p + 32));
        let local = u32_at(p + 42) as usize;
        p += 46;
        if p + nl + el + cl > data.len() {
            return Err("corrupt ZIP filename".into());
        }
        let raw_name = String::from_utf8_lossy(&data[p..p + nl]);
        p += nl + el + cl;

        let is_dir = raw_name.ends_with('/') || raw_name.ends_with('\\');
        if !is_safe_path(&raw_name) {
            return Err(format!("unsafe path inside the ZIP: {raw_name:?}"));
        }
        if is_dir {
            continue;
        }
        let norm = if raw_name.contains('\\') { raw_name.replace('\\', "/") } else { raw_name.into_owned() };
        if !names.insert(norm.clone()) {
            return Err(format!("the ZIP lists {norm:?} twice"));
        }
        if local > data.len().saturating_sub(30) || &data[local..local + 4] != b"PK\x03\x04" {
            return Err("corrupt ZIP local header".into());
        }
        let data_at = local + 30 + u16_at(local + 26) + u16_at(local + 28);
        if data_at > data.len() || comp > data.len() - data_at {
            return Err("corrupt ZIP payload (truncated file?)".into());
        }
        let bytes = match method {
            0 => data[data_at..data_at + comp].to_vec(),
            // The limit is the declared size: a lying header cannot inflate more.
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(&data[data_at..data_at + comp], uncomp)
                .map_err(|e| format!("decompress error: {e:?}"))?,
            _ => return Err("unsupported ZIP compression".into()),
        };
        if bytes.len() != uncomp || crc32(&bytes) != expected_crc {
            return Err("corrupt ZIP checksum or size".into());
        }
        on_entry(norm, bytes);
    }
    Ok(())
}

/// Reads and verifies every entry. Directory entries are skipped. Any unsafe
/// path or exceeded limit refuses the whole archive.
pub fn read_zip(data: &[u8], lim: &Limits) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    walk_zip(data, lim, |name, bytes| out.push((name, bytes)))?;
    Ok(out)
}

/// Verifies every entry's path, limits, decompressed size, and CRC32 without
/// retaining all decompressed file bodies in memory simultaneously.
pub(crate) fn verify_zip_entries(data: &[u8], lim: &Limits) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    walk_zip(data, lim, |name, _bytes| names.push(name))?;
    Ok(names)
}

const CRC32_TABLES: [[u32; 256]; 8] = {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut b = 0;
        while b < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            b += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut k = 1usize;
    while k < 8 {
        let mut i = 0usize;
        while i < 256 {
            let prev = t[k - 1][i];
            t[k][i] = (prev >> 8) ^ t[0][(prev & 0xFF) as usize];
            i += 1;
        }
        k += 1;
    }
    t
};

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    let (chunks, rem) = data.as_chunks::<8>();
    for c in chunks {
        let lo = crc ^ u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        let hi = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
        crc = CRC32_TABLES[7][(lo & 0xFF) as usize]
            ^ CRC32_TABLES[6][((lo >> 8) & 0xFF) as usize]
            ^ CRC32_TABLES[5][((lo >> 16) & 0xFF) as usize]
            ^ CRC32_TABLES[4][((lo >> 24) & 0xFF) as usize]
            ^ CRC32_TABLES[3][(hi & 0xFF) as usize]
            ^ CRC32_TABLES[2][((hi >> 8) & 0xFF) as usize]
            ^ CRC32_TABLES[1][((hi >> 16) & 0xFF) as usize]
            ^ CRC32_TABLES[0][((hi >> 24) & 0xFF) as usize];
    }
    for &b in rem {
        crc = CRC32_TABLES[0][((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

// ---------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestFile {
    #[serde(rename = "ruta")]
    pub path: String,
    #[serde(rename = "tamano")]
    pub size: u64,
    /// CRC32 in 8 lowercase hex digits.
    pub crc32: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(rename = "formato")]
    pub format: u32,
    /// Version of ATLAS 3D that wrote the backup.
    #[serde(rename = "atlas")]
    pub atlas_version: String,
    #[serde(rename = "proyecto")]
    pub project: String,
    #[serde(rename = "creado", default)]
    pub created: u64,
    #[serde(rename = "archivos")]
    pub files: Vec<ManifestFile>,
}

/// Manifest bytes for a project whose files are `(path relative to the project, bytes)`.
pub fn manifest_json(project: &str, files: &[(String, &[u8])]) -> Vec<u8> {
    let m = Manifest {
        format: MANIFEST_FORMAT,
        atlas_version: env!("CARGO_PKG_VERSION").to_string(),
        project: project.to_string(),
        created: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        files: files
            .iter()
            .map(|(p, b)| ManifestFile { path: p.clone(), size: b.len() as u64, crc32: format!("{:08x}", crc32(b)) })
            .collect(),
    };
    serde_json::to_vec_pretty(&m).unwrap_or_default()
}

/// Checks `files` (relative path → bytes) against the manifest. Returns warnings
/// (files present but not listed). Missing files, wrong sizes or hashes are errors.
fn check_manifest(m: &Manifest, files: &[(String, &[u8])]) -> Result<Vec<String>, String> {
    if m.format == 0 || m.format > MANIFEST_FORMAT {
        return Err(format!(
            "backup made by a newer ATLAS 3D (manifest format {}, atlas {}): update the app",
            m.format, m.atlas_version
        ));
    }
    let by_path: HashMap<&str, &[u8]> = files.iter().map(|(p, b)| (p.as_str(), *b)).collect();
    let mut seen = HashSet::with_capacity(m.files.len());
    for f in &m.files {
        if !is_safe_path(&f.path) {
            return Err(format!("manifest lists an unsafe path: {:?}", f.path));
        }
        if !seen.insert(f.path.as_str()) {
            return Err(format!("manifest lists {} twice", f.path));
        }
        let Some(&bytes) = by_path.get(f.path.as_str()) else {
            return Err(format!("backup is incomplete: {} is missing", f.path));
        };
        if bytes.len() as u64 != f.size {
            return Err(format!("{} has a different size than the manifest says", f.path));
        }
        let expected_crc = (f.crc32.len() == 8 && f.crc32.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(&f.crc32, 16).ok())
            .flatten();
        if expected_crc != Some(crc32(bytes)) {
            return Err(format!("{} does not match its checksum (modified or corrupt)", f.path));
        }
    }
    Ok(files
        .iter()
        .filter(|(p, _)| !seen.contains(p.as_str()))
        .map(|(p, _)| format!("{p} is not in the manifest"))
        .collect())
}

// ---------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Integrity {
    /// Every file matched the manifest.
    Verified,
    /// Old backup without manifest: only the ZIP's own CRCs were checked.
    NoManifest,
}

#[derive(Clone, Debug)]
pub struct Imported {
    /// Folder name inside the ZIP (empty if the project was at the root).
    pub original: String,
    /// Name the project has now.
    pub name: String,
    /// True when `name` differs from the wanted name because it already existed.
    pub renamed: bool,
    pub files: usize,
    pub bytes: u64,
    pub integrity: Integrity,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ZipImport {
    pub projects: Vec<Imported>,
    /// `(project, reason)`; the rest of the ZIP is still imported.
    pub failures: Vec<(String, String)>,
}

struct Group {
    prefix: String, // "" or "Name/" (may be deeper)
    files: Vec<(String, Vec<u8>)>, // relative path, bytes
}

fn find_groups(entries: Vec<(String, Vec<u8>)>) -> Vec<Group> {
    let is_scene = |n: &str| n.ends_with("scene.atlas") || n.ends_with("scene.json");
    let mut prefixes: Vec<String> = Vec::new();
    for (n, _) in &entries {
        let depth = n.matches('/').count();
        let file = n.rsplit('/').next().unwrap_or(n);
        if depth <= 2 && (file == "scene.atlas" || file == "scene.json") && is_scene(n) {
            prefixes.push(n[..n.len() - file.len()].to_string());
        }
    }
    prefixes.sort_by_key(|p| p.len());
    prefixes.dedup();
    // A scene file inside a project (e.g. `Name/sub/scene.atlas`) is not another project.
    let mut chosen: Vec<String> = Vec::new();
    for p in prefixes {
        if !chosen.iter().any(|c| p.starts_with(c.as_str())) || p.is_empty() {
            chosen.push(p);
        }
    }
    if chosen.iter().any(|c| c.is_empty()) {
        chosen.retain(|c| c.is_empty());
    }
    let mut groups: Vec<Group> = chosen.into_iter().map(|prefix| Group { prefix, files: Vec::new() }).collect();
    for (n, b) in entries {
        if let Some(g) = groups.iter_mut().find(|g| n.starts_with(&g.prefix)) {
            let rel = n[g.prefix.len()..].to_string();
            g.files.push((rel, b));
        }
    }
    groups
}

fn extract(root: &Path, wanted: &str, files: &[(String, &[u8])]) -> Result<String, String> {
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let mut name = unique_project_name(root, wanted);
    for _ in 0..50 {
        let tmp = root.join(format!(".{name}.importando"));
        let _ = std::fs::remove_dir_all(&tmp);
        let written = (|| -> Result<(), String> {
            std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
            let mut created_dirs: HashSet<PathBuf> = HashSet::new();
            created_dirs.insert(tmp.clone());
            for (rel, bytes) in files {
                let parts = safe_components(rel).ok_or("unsafe path")?;
                let mut out = tmp.clone();
                for c in &parts {
                    out.push(c);
                }
                if let Some(parent) = out.parent() {
                    if !created_dirs.contains(parent) {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                        created_dirs.insert(parent.to_path_buf());
                    }
                }
                std::fs::write(&out, bytes).map_err(|e| format!("{rel}: {e}"))?;
            }
            Ok(())
        })();
        if let Err(e) = written {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
        let dest = root.join(&name);
        if dest.exists() {
            // Someone created it meanwhile: pick another name, never replace.
            let _ = std::fs::remove_dir_all(&tmp);
            name = unique_project_name(root, &format!("{name} 2"));
            continue;
        }
        return match std::fs::rename(&tmp, &dest) {
            Ok(()) => Ok(name),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&tmp);
                Err(e.to_string())
            }
        };
    }
    Err("could not find a free project name".into())
}

/// Removes `.*.importando` leftovers of an interrupted import (older than an hour).
pub fn clean_stale(root: &Path) {
    let Ok(rd) = std::fs::read_dir(root) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with('.') && n.ends_with(".importando") {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|d| d.as_secs() > 3600);
            if old {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// Imports every project of a ZIP into `root`. `Err` means the archive itself
/// is unusable (nothing was written). Per-project problems go to `failures`.
pub fn import_zip(data: &[u8], root: &Path) -> Result<ZipImport, String> {
    import_zip_with(data, root, &Limits::default())
}

pub fn import_zip_with(data: &[u8], root: &Path, lim: &Limits) -> Result<ZipImport, String> {
    let entries = read_zip(data, lim)?;
    if entries.is_empty() {
        return Err("empty or invalid ZIP archive".into());
    }
    let groups = find_groups(entries);
    if groups.is_empty() {
        return Err("this file is not an ATLAS 3D project backup (missing scene file)".into());
    }
    clean_stale(root);
    let mut result = ZipImport::default();
    for g in groups {
        let folder = g.prefix.trim_matches('/').rsplit('/').next().unwrap_or("").to_string();
        let manifest_entry = g.files.iter().find(|(p, _)| p == MANIFEST_NAME);
        let files: Vec<(String, &[u8])> = g
            .files
            .iter()
            .filter(|(p, _)| p != MANIFEST_NAME)
            .map(|(p, b)| (p.clone(), b.as_slice()))
            .collect();
        let label = if folder.is_empty() { "(root)".to_string() } else { folder.clone() };
        let (integrity, mut warnings, manifest_name) = match manifest_entry {
            Some((_, bytes)) => {
                let checked = serde_json::from_slice::<Manifest>(bytes)
                    .map_err(|e| format!("manifest is corrupt: {e}"))
                    .and_then(|m| check_manifest(&m, &files).map(|w| (m.project, w)));
                match checked {
                    Ok((proj, w)) => (Integrity::Verified, w, Some(proj)),
                    Err(e) => {
                        result.failures.push((label, e));
                        continue;
                    }
                }
            }
            None => (Integrity::NoManifest, Vec::new(), None),
        };
        let wanted = if !folder.is_empty() {
            folder.clone()
        } else {
            manifest_name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "Proyecto_Recuperado".into())
        };
        let wanted = clean_project_name(&wanted);
        match extract(root, &wanted, &files) {
            Ok(name) => {
                if integrity == Integrity::NoManifest {
                    warnings.push("old backup without manifest: integrity checked only by ZIP checksums".into());
                }
                result.projects.push(Imported {
                    renamed: name != wanted,
                    original: folder,
                    name,
                    files: files.len(),
                    bytes: files.iter().map(|(_, b)| b.len() as u64).sum(),
                    integrity,
                    warnings,
                });
            }
            Err(e) => result.failures.push((label, e)),
        }
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// Batch restore
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum ImportStatus {
    Done(ZipImport),
    Failed(String),
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct ImportItem {
    pub file: PathBuf,
    pub status: ImportStatus,
    pub millis: u128,
}

#[derive(Clone, Debug, Default)]
pub struct ImportReport {
    pub items: Vec<ImportItem>,
}

impl ImportReport {
    pub fn projects(&self) -> usize {
        self.items
            .iter()
            .map(|i| match &i.status {
                ImportStatus::Done(z) => z.projects.len(),
                _ => 0,
            })
            .sum()
    }
    pub fn failed(&self) -> usize {
        self.items
            .iter()
            .map(|i| match &i.status {
                ImportStatus::Failed(_) => 1,
                ImportStatus::Done(z) => z.failures.len(),
                _ => 0,
            })
            .sum()
    }
    pub fn cancelled(&self) -> usize {
        self.items.iter().filter(|i| matches!(i.status, ImportStatus::Cancelled)).count()
    }
}

/// `.zip` files directly inside `dir`, sorted by name.
pub fn list_zips(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")))
        .collect();
    v.sort();
    v
}

/// Restores each ZIP in order. A bad ZIP never stops the others; `cancel`
/// stops before the next one. `progress(done, total, current file)`.
pub fn import_batch(
    root: &Path,
    zips: &[PathBuf],
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize, &str),
) -> ImportReport {
    let mut report = ImportReport::default();
    for (i, f) in zips.iter().enumerate() {
        let label = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let t = std::time::Instant::now();
        let status = if cancel.load(Ordering::Relaxed) {
            ImportStatus::Cancelled
        } else {
            progress(i, zips.len(), &label);
            match std::fs::read(f).map_err(|e| e.to_string()).and_then(|b| import_zip(&b, root)) {
                Ok(z) => ImportStatus::Done(z),
                Err(e) => ImportStatus::Failed(e),
            }
        };
        report.items.push(ImportItem { file: f.clone(), status, millis: t.elapsed().as_millis() });
    }
    progress(zips.len(), zips.len(), "");
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::{self, build_zip};

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("atlas_imp_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        build_zip(&files.iter().map(|(n, b)| (n.to_string(), b.to_vec())).collect::<Vec<_>>())
    }
    /// ZIP of one project with a valid manifest.
    fn good(name: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
        let rel: Vec<(String, &[u8])> = files.iter().map(|(n, b)| (n.to_string(), *b)).collect();
        let m = manifest_json(name, &rel);
        let mut all: Vec<(String, Vec<u8>)> = files.iter().map(|(n, b)| (format!("{name}/{n}"), b.to_vec())).collect();
        all.push((format!("{name}/{MANIFEST_NAME}"), m));
        build_zip(&all)
    }
    fn entries(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn path_validation() {
        for bad in ["../x", "a/../x", "/etc/passwd", "C:/x", "C:\\x", "a\\..\\x", "a\0b", "a/b:c", "./x", "a/\u{7}b", "", "a/"] {
            assert!(safe_components(bad).is_none() || bad == "a/", "{bad:?}");
        }
        assert_eq!(safe_components("Casa/sub/scene.atlas").unwrap(), ["Casa", "sub", "scene.atlas"]);
        assert_eq!(safe_components("Casa\\scene.atlas").unwrap(), ["Casa", "scene.atlas"]);
        assert_eq!(safe_components("Café 3/ñ.png").unwrap().len(), 2);
    }

    #[test]
    fn zip_slip_and_absolute_paths_are_refused_and_write_nothing() {
        for evil in ["P/../../evil.txt", "/abs/evil.txt", "C:/evil.txt", "C:\\evil.txt", "P\\..\\..\\evil.txt"] {
            let t = tmp("slip");
            let root = t.join("root");
            std::fs::create_dir_all(&root).unwrap();
            let z = zip(&[("P/scene.atlas", b"{}"), (evil, b"x")]);
            assert!(import_zip(&z, &root).is_err(), "{evil}");
            assert!(entries(&root).is_empty(), "{evil}");
            assert_eq!(entries(&t), ["root"], "{evil}");
            let _ = std::fs::remove_dir_all(&t);
        }
    }

    #[test]
    fn roundtrip_with_manifest_is_verified_and_manifest_is_not_a_project_file() {
        let t = tmp("rt");
        let (src, dst) = (t.join("src"), t.join("dst"));
        let d = projects::create_project(&src, "Casa").unwrap();
        std::fs::write(d.join("scene.atlas"), b"{\"a\":1}").unwrap();
        std::fs::write(d.join("textures").join("t.png"), vec![7u8; 3000]).unwrap();
        let z = projects::create_projects_zip(&src, Some("Casa")).unwrap();
        assert!(read_zip(&z, &Limits::default()).unwrap().iter().any(|(n, _)| n == "Casa/manifest.json"));
        let r = import_zip(&z, &dst).unwrap();
        assert!(r.failures.is_empty());
        assert_eq!(r.projects[0].integrity, Integrity::Verified);
        assert!(r.projects[0].warnings.is_empty());
        assert_eq!(std::fs::read(dst.join("Casa/textures/t.png")).unwrap(), vec![7u8; 3000]);
        assert!(!dst.join("Casa").join(MANIFEST_NAME).exists());
        // Re-backing up the restored project must not carry a stale manifest.
        let z2 = projects::create_projects_zip(&dst, Some("Casa")).unwrap();
        let n = read_zip(&z2, &Limits::default()).unwrap().iter().filter(|(n, _)| n.ends_with("manifest.json")).count();
        assert_eq!(n, 1);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn corrupt_manifest_is_refused() {
        let t = tmp("mc");
        let z = zip(&[("P/scene.atlas", b"{}"), ("P/manifest.json", b"{not json")]);
        let r = import_zip(&z, &t).unwrap();
        assert!(r.projects.is_empty());
        assert!(r.failures[0].1.contains("manifest"));
        assert!(entries(&t).is_empty());
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn wrong_hash_missing_file_and_newer_format_are_refused() {
        let t = tmp("mh");
        // Manifest made for other content: same size, different bytes.
        let m = manifest_json("P", &[("scene.atlas".into(), b"{\"a\":1}".as_slice())]);
        let z = zip(&[("P/scene.atlas", b"{\"a\":2}"), ("P/manifest.json", &m)]);
        let r = import_zip(&z, &t).unwrap();
        assert!(r.failures[0].1.contains("checksum"), "{:?}", r.failures);
        // Listed file absent.
        let m = manifest_json("P", &[("scene.atlas".into(), b"{}".as_slice()), ("models/x.glb".into(), b"abc".as_slice())]);
        let z = zip(&[("P/scene.atlas", b"{}"), ("P/manifest.json", &m)]);
        assert!(import_zip(&z, &t).unwrap().failures[0].1.contains("missing"));
        // Newer format.
        let mut mm: Manifest = serde_json::from_slice(&manifest_json("P", &[("scene.atlas".into(), b"{}".as_slice())])).unwrap();
        mm.format = MANIFEST_FORMAT + 1;
        let z = zip(&[("P/scene.atlas", b"{}"), ("P/manifest.json", &serde_json::to_vec(&mm).unwrap())]);
        assert!(import_zip(&z, &t).unwrap().failures[0].1.contains("newer"));
        // Extra unlisted file is a warning, not a failure.
        let m = manifest_json("P", &[("scene.atlas".into(), b"{}".as_slice())]);
        let z = zip(&[("P/scene.atlas", b"{}"), ("P/extra.txt", b"x"), ("P/manifest.json", &m)]);
        let r = import_zip(&z, &t).unwrap();
        assert_eq!(r.projects.len(), 1);
        assert!(r.projects[0].warnings[0].contains("extra.txt"));
        assert_eq!(entries(&t), ["P"]); // only the last one was imported
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn truncated_zip_is_refused_without_traces() {
        let t = tmp("tr");
        let z = good("P", &[("scene.atlas", b"{}"), ("big.bin", &vec![1u8; 5000])]);
        for cut in [5, 22, z.len() / 2, z.len() - 1] {
            assert!(import_zip(&z[..cut], &t).is_err(), "cut {cut}");
        }
        assert!(entries(&t).is_empty());
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn failure_while_writing_cleans_up_and_leaves_existing_projects_alone() {
        let t = tmp("int");
        let d = projects::create_project(&t, "Q").unwrap();
        std::fs::write(d.join("scene.atlas"), b"keep me").unwrap();
        // `a` is a file and also a folder: the write fails halfway through.
        let z = zip(&[("P/scene.atlas", b"{}"), ("P/a", b"1"), ("P/a/b", b"2")]);
        let r = import_zip(&z, &t).unwrap();
        assert!(r.projects.is_empty() && r.failures.len() == 1);
        assert_eq!(entries(&t), ["Q"]);
        assert_eq!(std::fs::read(d.join("scene.atlas")).unwrap(), b"keep me");
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn name_collisions_never_overwrite() {
        let t = tmp("col");
        let z1 = good("Casa", &[("scene.atlas", b"first")]);
        let z2 = good("Casa", &[("scene.atlas", b"second")]);
        let a = import_zip(&z1, &t).unwrap();
        assert!(!a.projects[0].renamed);
        let b = import_zip(&z2, &t).unwrap();
        assert!(b.projects[0].renamed);
        assert_eq!(b.projects[0].name, "Casa 2");
        let c = import_zip(&z2, &t).unwrap();
        assert_eq!(c.projects[0].name, "Casa 3");
        assert_eq!(std::fs::read(t.join("Casa/scene.atlas")).unwrap(), b"first");
        assert_eq!(std::fs::read(t.join("Casa 2/scene.atlas")).unwrap(), b"second");
        // Two projects with the same name inside one archive.
        let two = zip(&[("X/scene.atlas", b"1"), ("Y/scene.atlas", b"2")]);
        assert_eq!(import_zip(&two, &t).unwrap().projects.len(), 2);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn old_backup_without_manifest_still_imports_with_a_warning() {
        let t = tmp("old");
        let z = zip(&[("Viejo/scene.atlas", b"{}"), ("Viejo/textures/a.png", b"png")]);
        let r = import_zip(&z, &t).unwrap();
        assert_eq!(r.projects[0].integrity, Integrity::NoManifest);
        assert!(r.projects[0].warnings[0].contains("manifest"));
        assert!(t.join("Viejo/textures/a.png").exists());
        // Legacy entry point keeps working.
        assert_eq!(projects::restore_projects_from_zip(&z, &t).unwrap(), (1, "Viejo 2".to_string()));
        // Scene at the ZIP root.
        let root_zip = zip(&[("scene.json", b"{}")]);
        assert_eq!(import_zip(&root_zip, &t).unwrap().projects[0].name, "Proyecto_Recuperado");
        // Not a backup at all.
        assert!(import_zip(&zip(&[("readme.txt", b"x")]), &t).is_err());
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn zip_bomb_limits() {
        let t = tmp("bomb");
        let lim = Limits { max_entries: 3, max_entry_bytes: 50_000, max_total_bytes: 80_000, max_ratio: 50, ratio_floor: 1_000 };
        let many = zip(&[("P/scene.atlas", b"{}"), ("P/a", b"1"), ("P/b", b"1"), ("P/c", b"1")]);
        assert!(read_zip(&many, &lim).unwrap_err().contains("too many"));
        let big = zip(&[("P/scene.atlas", &vec![0u8; 60_000])]);
        assert!(read_zip(&big, &lim).unwrap_err().contains("too large"));
        let total = zip(&[("P/scene.atlas", &vec![0u8; 40_000]), ("P/b", &vec![0u8; 45_000])]);
        assert!(read_zip(&total, &Limits { max_ratio: usize::MAX, ..lim }).unwrap_err().contains("size limit"));
        let ratio = zip(&[("P/scene.atlas", &vec![0u8; 30_000])]);
        assert!(read_zip(&ratio, &lim).unwrap_err().contains("ratio"));
        // A header that lies about the size cannot make the reader inflate more.
        let mut lie = zip(&[("P/scene.atlas", &vec![0u8; 10_000])]);
        let cd = lie.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        lie[cd + 24..cd + 28].copy_from_slice(&100u32.to_le_bytes());
        assert!(read_zip(&lie, &Limits::default()).is_err());
        assert!(entries(&t).is_empty());
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn batch_import_reports_each_zip_and_cancels() {
        let t = tmp("batch");
        let (zips, root) = (t.join("zips"), t.join("root"));
        std::fs::create_dir_all(&zips).unwrap();
        std::fs::write(zips.join("a.zip"), good("A", &[("scene.atlas", b"{}")])).unwrap();
        std::fs::write(zips.join("b.zip"), b"garbage garbage garbage garbage").unwrap();
        std::fs::write(zips.join("c.ZIP"), good("C", &[("scene.atlas", b"{}")])).unwrap();
        std::fs::write(zips.join("notes.txt"), b"x").unwrap();
        let list = list_zips(&zips);
        assert_eq!(list.len(), 3);
        let rep = import_batch(&root, &list, &AtomicBool::new(false), |_, _, _| {});
        assert_eq!((rep.projects(), rep.failed(), rep.cancelled()), (2, 1, 0));
        assert_eq!(entries(&root), ["A", "C"]);
        let cancel = AtomicBool::new(false);
        let rep = import_batch(&t.join("r2"), &list, &cancel, |done, _, _| {
            if done == 0 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!((rep.projects(), rep.cancelled()), (1, 2));
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn stale_import_folders_are_cleaned_only_when_old() {
        let t = tmp("stale");
        std::fs::create_dir_all(t.join(".X.importando")).unwrap();
        clean_stale(&t);
        assert!(t.join(".X.importando").exists()); // fresh: might be a running import
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn slicing_by_8_crc32_matches_bit_by_bit_reference() {
        fn ref_crc32(data: &[u8]) -> u32 {
            let mut c = 0xFFFF_FFFFu32;
            for &b in data {
                c ^= b as u32;
                for _ in 0..8 {
                    c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
                }
            }
            !c
        }
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let mut buf = Vec::with_capacity(4096);
        let mut x = 0x1234_5678u32;
        for _ in 0..4096 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            buf.push((x >> 24) as u8);
        }
        for len in 0..=128 {
            assert_eq!(crc32(&buf[..len]), ref_crc32(&buf[..len]), "len={len}");
        }
        assert_eq!(crc32(&buf[3..]), ref_crc32(&buf[3..]));
    }
}
