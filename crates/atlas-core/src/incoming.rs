//! Files that arrive from outside the app: "Open with" / "Share" on Android
//! and models the web browser downloads on desktop.
//!
//! The platform layer leaves every arrival in its own batch folder
//! (`incoming/b_<time>/`). This module only deals with files and folders —
//! no GUI — so it is unit-tested:
//!
//! * [`list_batches`] / [`take_batch`]: queue of arrivals, each handled once.
//! * [`group_batch`]: which file is the model and which ones are its
//!   auxiliary files (textures, `.mtl`, `.bin`…).
//! * [`repair_aux`]: shared files lose their folders, so `textures/a.png`
//!   arrives as `a.png`; this puts each missing reference back by name.
//! * [`DownloadWatcher`]: catches finished model downloads in a folder.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Textures and companions that never open on their own.
pub const AUX_EXTS: [&str; 14] = [
    "png", "jpg", "jpeg", "tga", "bmp", "webp", "tif", "tiff", "dds", "hdr", "mtl", "bin", "vtf", "vmt",
];

#[inline]
fn ext_str(path: &Path) -> Option<&str> {
    path.extension().and_then(|e| e.to_str())
}

#[inline]
fn ext_eq(path: &Path, want: &str) -> bool {
    ext_str(path).is_some_and(|e| e.eq_ignore_ascii_case(want))
}

#[inline]
fn ext_in(path: &Path, list: &[&str]) -> bool {
    ext_str(path).is_some_and(|e| list.iter().any(|&w| e.eq_ignore_ascii_case(w)))
}

/// Whether a file is an auxiliary file of some model.
pub fn is_aux(path: &Path) -> bool {
    ext_in(path, &AUX_EXTS)
}

/// Whether a file is something ATLAS opens by itself (model, scene, backup).
pub fn is_main(path: &Path) -> bool {
    ext_str(path).is_some_and(|e| {
        e.eq_ignore_ascii_case("atlas")
            || e.eq_ignore_ascii_case("zip")
            || crate::io::IMPORT_EXTS.iter().any(|&w| e.eq_ignore_ascii_case(w))
    })
}

/// One thing to open plus the files that belong to it.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub main: PathBuf,
    pub aux: Vec<PathBuf>,
}

/// Batch folders waiting in `root`, oldest first.
pub fn list_batches(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let s = name.to_str()?;
            if !s.starts_with("b_") || s.ends_with(".part") {
                return None;
            }
            let p = e.path();
            let is_dir = match e.file_type() {
                Ok(ft) if ft.is_dir() => true,
                Ok(ft) if ft.is_symlink() => p.is_dir(),
                Ok(_) => false,
                Err(_) => p.is_dir(),
            };
            is_dir.then_some(p)
        })
        .collect();
    v.sort();
    v
}

/// Takes a batch out of the queue (renames `b_x` to `t_x`) so it is handled
/// exactly once even if the app is closed halfway. Returns the new folder.
pub fn take_batch(batch: &Path) -> Option<PathBuf> {
    let name = batch.file_name()?.to_str()?;
    let taken = batch.with_file_name(format!("t{name}"));
    std::fs::rename(batch, &taken).ok()?;
    Some(taken)
}

/// Every file inside a folder (recursive), sorted.
pub fn files_in(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
        if depth > 6 {
            return;
        }
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            let is_dir = match e.file_type() {
                Ok(ft) if ft.is_dir() => true,
                Ok(ft) if ft.is_symlink() => p.is_dir(),
                Ok(_) => false,
                Err(_) => p.is_dir(),
            };
            if is_dir {
                walk(&p, out, depth + 1);
            } else {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out, 0);
    out.sort();
    out
}

/// Splits received files into openable things and their auxiliary files.
/// A single model keeps all auxiliary files; with several models each one
/// keeps the auxiliary files it references (all of them if it references
/// none). Auxiliary files with no model are dropped from the result.
pub fn group_batch(files: &[PathBuf]) -> Vec<Group> {
    let mains: Vec<&PathBuf> = files.iter().filter(|f| is_main(f)).collect();
    let aux: Vec<&PathBuf> = files.iter().filter(|f| !is_main(f) && is_aux(f)).collect();
    let mut groups = Vec::new();
    for main in &mains {
        let mine: Vec<PathBuf> = if mains.len() == 1 {
            aux.iter().map(|p| (*p).clone()).collect()
        } else {
            let wanted: HashSet<String> = referenced_files(main).iter().filter_map(|r| base_name_lower(r)).collect();
            aux.iter()
                .filter(|a| base_name_lower(&a.to_string_lossy()).is_some_and(|n| wanted.contains(&n)))
                .map(|p| (*p).clone())
                .collect()
        };
        groups.push(Group { main: (*main).clone(), aux: mine });
    }
    // Scenes and backups first, then models (they do not need other files).
    groups.sort_by_key(|g| {
        if ext_eq(&g.main, "atlas") || ext_eq(&g.main, "zip") {
            0
        } else {
            1
        }
    });
    groups
}

fn base_name_lower(s: &str) -> Option<String> {
    s.rsplit(['/', '\\']).next().filter(|n| !n.is_empty()).map(|n| n.to_lowercase())
}

/// Relative file names a model refers to (textures, `.mtl`, `.bin`).
/// Only OBJ (+ its MTL), glTF and ASCII-free formats we can read cheaply.
pub fn referenced_files(main: &Path) -> Vec<String> {
    let mut out = direct_refs(main);
    if ext_eq(main, "obj") {
        let mtls: Vec<String> = out
            .iter()
            .filter(|r| r.len() >= 4 && r.as_bytes()[r.len() - 4..].eq_ignore_ascii_case(b".mtl"))
            .cloned()
            .collect();
        for m in mtls {
            if let Some(d) = main.parent() {
                out.extend(mtl_textures(&d.join(m)));
            }
        }
    }
    out
}

/// Files a model names that are not next to it (after [`repair_aux`]).
/// Remote and absolute references are ignored.
pub fn missing_aux(main: &Path) -> Vec<String> {
    let Some(dir) = main.parent() else { return Vec::new() };
    direct_refs(main)
        .into_iter()
        .filter(|r| {
            let rel = r.replace('\\', "/");
            !rel.contains("://") && !rel.starts_with('/') && !dir.join(&rel).exists()
        })
        .collect()
}

/// Only what this very file names (an OBJ names its MTL, not the MTL's textures).
fn direct_refs(main: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Some(ext) = ext_str(main) else { return out };
    if ext.eq_ignore_ascii_case("obj") {
        // Stream line-by-line so large OBJ meshes are not loaded into RAM just to scan mtllib.
        let Ok(file) = File::open(main) else { return out };
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            if let Some(rest) = line.trim().strip_prefix("mtllib ") {
                let name = rest.trim();
                if !name.is_empty() {
                    out.push(name.to_string());
                }
            }
            line.clear();
        }
    } else if ext.eq_ignore_ascii_case("gltf") {
        let Ok(file) = File::open(main) else { return out };
        let Ok(json) = serde_json::from_reader::<_, serde_json::Value>(BufReader::new(file)) else { return out };
        for key in ["buffers", "images"] {
            for item in json.get(key).and_then(|v| v.as_array()).into_iter().flatten() {
                if let Some(uri) = item.get("uri").and_then(|u| u.as_str()) {
                    if !uri.starts_with("data:") {
                        out.push(percent_decode(uri));
                    }
                }
            }
        }
    } else if ext.eq_ignore_ascii_case("mtl") {
        out.extend(mtl_textures(main));
    }
    out
}

#[inline]
fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.is_char_boundary(prefix.len()) && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn mtl_textures(mtl: &Path) -> Vec<String> {
    let Ok(file) = File::open(mtl) else { return Vec::new() };
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let mut out = Vec::new();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        let trimmed = line.trim();
        if starts_with_ignore_ascii_case(trimmed, "map_")
            || starts_with_ignore_ascii_case(trimmed, "bump")
            || starts_with_ignore_ascii_case(trimmed, "norm")
            || starts_with_ignore_ascii_case(trimmed, "disp")
        {
            // File name is the last token; options come before it.
            if let Some(name) = trimmed.split_whitespace().last() {
                if name.contains('.') {
                    out.push(name.to_string());
                }
            }
        }
        line.clear();
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Puts every referenced-but-missing file back where the model expects it,
/// copying it from the same folder tree by (case-insensitive) file name.
/// MTL files are repaired too, so their textures resolve. Returns how many
/// files were restored. Never writes outside the model's folder.
pub fn repair_aux(main: &Path) -> usize {
    let Some(dir) = main.parent() else { return 0 };
    let pool = files_in(dir);
    let mut by_name: HashMap<String, PathBuf> = HashMap::new();
    for p in &pool {
        if let Some(n) = base_name_lower(&p.to_string_lossy()) {
            by_name.entry(n).or_insert_with(|| p.clone());
        }
    }
    let mut targets = vec![main.to_path_buf()];
    // MTL files named by an OBJ also need their own references fixed.
    for r in direct_refs(main) {
        if r.to_ascii_lowercase().ends_with(".mtl") {
            targets.push(dir.join(&r));
        }
    }
    let mut restored = 0;
    for t in targets {
        let base = t.parent().unwrap_or(dir).to_path_buf();
        for r in direct_refs(&t) {
            let rel = r.replace('\\', "/");
            let dest = base.join(&rel);
            // Refuse `..` and absolute paths: stay inside the folder.
            if rel.starts_with('/') || rel.split('/').any(|c| c == "..") || dest.exists() {
                continue;
            }
            let Some(src) = base_name_lower(&rel).and_then(|n| by_name.get(&n)) else { continue };
            if src == &dest {
                continue;
            }
            if let Some(parent) = dest.parent() {
                if std::fs::create_dir_all(parent).is_err() {
                    continue;
                }
            }
            if std::fs::copy(src, &dest).is_ok() {
                restored += 1;
            }
        }
    }
    restored
}

/// Partial-download marks used by browsers.
const PARTIAL: [&str; 6] = ["crdownload", "part", "tmp", "download", "opdownload", "partial"];

/// Catches models the web browser finishes downloading in a folder.
///
/// Call [`DownloadWatcher::scan`] now and then. The first call only
/// remembers what is already there (old downloads are not imported). A file
/// is reported once, when it has the same size in two consecutive scans.
#[derive(Default)]
pub struct DownloadWatcher {
    primed: bool,
    seen: HashMap<PathBuf, u64>,
    done: HashSet<PathBuf>,
}

impl DownloadWatcher {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// New, finished model files in `dir`.
    pub fn scan(&mut self, dir: &Path) -> Vec<PathBuf> {
        self.scan_at(dir, SystemTime::now())
    }

    fn scan_at(&mut self, dir: &Path, now: SystemTime) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut present = HashSet::new();
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = e.path();
            if ext_in(&path, &PARTIAL) || !is_main(&path) {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            present.insert(path.clone());
            if !self.primed {
                self.done.insert(path);
                continue;
            }
            if self.done.contains(&path) {
                continue;
            }
            // Only recent files: a file older than a day is not a fresh download.
            let recent = meta.modified().ok().is_some_and(|m| now.duration_since(m).unwrap_or(Duration::ZERO) < Duration::from_secs(86_400));
            if !recent || meta.len() == 0 {
                continue;
            }
            if self.seen.get(&path) == Some(&meta.len()) {
                self.done.insert(path.clone());
                found.push(path);
            } else {
                self.seen.insert(path, meta.len());
            }
        }
        self.done.retain(|p| present.contains(p));
        self.seen.retain(|p, _| present.contains(p));
        self.primed = true;
        found.sort();
        found
    }
}

/// Moves a file into `dest_dir` without overwriting (`name 2.ext`…).
/// Falls back to copy + delete across drives. Returns the new path.
pub fn move_into(src: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("model");
    let ext = src.extension().and_then(|s| s.to_str()).unwrap_or("");
    let mut dest = dest_dir.join(src.file_name().ok_or("no file name")?);
    let mut n = 2;
    while dest.exists() {
        dest = dest_dir.join(if ext.is_empty() { format!("{stem} {n}") } else { format!("{stem} {n}.{ext}") });
        n += 1;
    }
    if std::fs::rename(src, &dest).is_err() {
        std::fs::copy(src, &dest).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(src);
    }
    Ok(dest)
}

/// What the Android system file picker reported back.
#[derive(Debug, PartialEq, Eq)]
pub enum SafEvent {
    /// The directory with the copied picks.
    Picked(PathBuf),
    /// The chosen document name after saving.
    Saved(String),
    Cancelled,
    Failed(String),
}

/// Parses the picker helper's status line (`pick:ok:<dir>`,
/// `save:ok:<name>`, `pick:cancel`, `save:err:<message>`…).
pub fn parse_saf_status(line: &str) -> Option<SafEvent> {
    let mut parts = line.trim().splitn(3, ':');
    let kind = parts.next()?;
    let state = parts.next()?;
    let rest = parts.next().unwrap_or("");
    if kind != "pick" && kind != "save" {
        return None;
    }
    match state {
        "ok" if kind == "pick" => Some(SafEvent::Picked(PathBuf::from(rest))),
        "ok" => Some(SafEvent::Saved(rest.to_string())),
        "cancel" => Some(SafEvent::Cancelled),
        "err" => Some(SafEvent::Failed(rest.to_string())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("atlas-incoming-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn batches_are_taken_once_and_in_order() {
        let root = tmp("batches");
        std::fs::create_dir_all(root.join("b_2")).unwrap();
        std::fs::create_dir_all(root.join("b_1")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        // Still being copied by the platform layer: not ready.
        std::fs::create_dir_all(root.join("b_3.part")).unwrap();
        let list = list_batches(&root);
        assert_eq!(list.len(), 2);
        assert!(list[0].ends_with("b_1"));
        let taken = take_batch(&list[0]).unwrap();
        assert!(taken.ends_with("tb_1") && taken.is_dir());
        // A taken batch no longer shows up: one import per arrival.
        assert_eq!(list_batches(&root).len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn single_model_keeps_all_aux_files() {
        let files: Vec<PathBuf> = ["a/model.obj", "a/model.mtl", "a/skin.png", "a/notes.txt"].iter().map(PathBuf::from).collect();
        let g = group_batch(&files);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].main, PathBuf::from("a/model.obj"));
        assert_eq!(g[0].aux.len(), 2);
    }

    #[test]
    fn several_models_split_by_references() {
        let d = tmp("split");
        std::fs::write(d.join("a.obj"), "mtllib a.mtl\n").unwrap();
        std::fs::write(d.join("a.mtl"), "newmtl m\nmap_Kd a.png\n").unwrap();
        std::fs::write(d.join("b.obj"), "mtllib b.mtl\n").unwrap();
        std::fs::write(d.join("b.mtl"), "newmtl m\nmap_Kd -s 1 1 1 B.PNG\n").unwrap();
        for n in ["a.png", "b.png"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let files = files_in(&d);
        let g = group_batch(&files);
        assert_eq!(g.len(), 2);
        let a = g.iter().find(|g| g.main.ends_with("a.obj")).unwrap();
        assert!(a.aux.iter().any(|p| p.ends_with("a.png")) && !a.aux.iter().any(|p| p.ends_with("b.png")));
        let b = g.iter().find(|g| g.main.ends_with("b.obj")).unwrap();
        // Case-insensitive match of `B.PNG`.
        assert!(b.aux.iter().any(|p| p.ends_with("b.png")) && b.aux.iter().any(|p| p.ends_with("b.mtl")));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn repair_restores_flattened_textures_and_stays_inside() {
        let d = tmp("repair");
        std::fs::write(d.join("m.obj"), "mtllib mats/m.mtl\n").unwrap();
        std::fs::write(d.join("m.mtl"), "newmtl m\nmap_Kd textures\\Skin.PNG\nmap_Ks ../../etc/evil.png\n").unwrap();
        std::fs::write(d.join("skin.png"), b"png").unwrap();
        std::fs::write(d.join("evil.png"), b"x").unwrap();
        let n = repair_aux(&d.join("m.obj"));
        assert!(n >= 2, "restored {n}");
        assert!(d.join("mats/m.mtl").exists());
        // Textures of the restored MTL resolve next to it.
        assert!(d.join("mats/textures/Skin.PNG").exists());
        assert!(!d.parent().unwrap().parent().unwrap().join("etc/evil.png").exists());
        // Running again changes nothing.
        assert_eq!(repair_aux(&d.join("m.obj")), 0);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn gltf_references_are_decoded() {
        let d = tmp("gltf");
        let json = r#"{"buffers":[{"uri":"my%20data.bin"},{"uri":"data:application/octet-stream;base64,AAAA"}],"images":[{"uri":"tex/a.png"}]}"#;
        std::fs::write(d.join("m.gltf"), json).unwrap();
        let r = referenced_files(&d.join("m.gltf"));
        assert_eq!(r, vec!["my data.bin".to_string(), "tex/a.png".to_string()]);
        std::fs::write(d.join("my data.bin"), b"b").unwrap();
        std::fs::write(d.join("a.png"), b"p").unwrap();
        assert_eq!(repair_aux(&d.join("m.gltf")), 1);
        assert!(d.join("tex/a.png").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn watcher_ignores_old_and_partial_and_reports_once() {
        let d = tmp("watch");
        std::fs::write(d.join("old.glb"), b"old").unwrap();
        let mut w = DownloadWatcher::default();
        assert!(w.scan(&d).is_empty()); // primes
        std::fs::write(d.join("new.glb"), b"12345").unwrap();
        std::fs::write(d.join("half.glb.crdownload"), b"1").unwrap();
        std::fs::write(d.join("notes.txt"), b"1").unwrap();
        assert!(w.scan(&d).is_empty()); // size seen once
        std::fs::write(d.join("new.glb"), b"123456").unwrap(); // still growing
        assert!(w.scan(&d).is_empty());
        let got = w.scan(&d); // stable
        assert_eq!(got.len(), 1);
        assert!(got[0].ends_with("new.glb"));
        assert!(w.scan(&d).is_empty()); // once
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn move_into_never_overwrites() {
        let d = tmp("move");
        let dest = d.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("a.glb"), b"keep").unwrap();
        std::fs::write(d.join("a.glb"), b"new").unwrap();
        let p = move_into(&d.join("a.glb"), &dest).unwrap();
        assert!(p.ends_with("a 2.glb"));
        assert_eq!(std::fs::read(dest.join("a.glb")).unwrap(), b"keep");
        assert!(!d.join("a.glb").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn parses_saf_status_lines() {
        assert_eq!(parse_saf_status("pick:ok:/a/b"), Some(SafEvent::Picked("/a/b".into())));
        assert_eq!(parse_saf_status("save:ok:car.glb"), Some(SafEvent::Saved("car.glb".into())));
        assert_eq!(parse_saf_status("pick:cancel"), Some(SafEvent::Cancelled));
        assert_eq!(parse_saf_status("save:err:java.io.IOException: x:y"), Some(SafEvent::Failed("java.io.IOException: x:y".into())));
        assert_eq!(parse_saf_status("junk"), None);
        assert_eq!(parse_saf_status("other:ok:x"), None);
    }
}
