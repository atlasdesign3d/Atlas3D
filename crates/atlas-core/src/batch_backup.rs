//! Batch backup: one verified ZIP per project, with progress, cancel and
//! retention. Pure logic (no GUI) so it can run on a worker thread.
//!
//! Builds on `projects::create_projects_zip` (ZIP writer already used by the
//! single-project backup). Each project is packed, written to `*.part`,
//! read back and verified (CRC of every entry and presence of the scene
//! file) and only then renamed to its final name, so a crash or a full disk
//! never leaves a half-written ZIP that looks valid.

use crate::projects;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The ZIP writer stores entry counts in 16 bits and offsets in 32 bits
/// (no ZIP64). Larger projects are refused instead of producing a corrupt file.
pub const MAX_FILES: usize = 65_000;
pub const MAX_BYTES: u64 = 3_500_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Read the ZIP back and check it before accepting it.
    pub verify: bool,
    /// Keep only the newest N copies of each project in the destination (0 = keep all).
    pub keep_last: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options { verify: true, keep_last: 0 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Failed(String),
    /// The user cancelled before this project started.
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct ItemReport {
    pub name: String,
    pub status: Status,
    pub files: usize,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub millis: u128,
    pub path: Option<PathBuf>,
    /// Older copies removed by `keep_last`.
    pub pruned: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub items: Vec<ItemReport>,
}

impl Report {
    pub fn ok_count(&self) -> usize {
        self.items.iter().filter(|i| i.status == Status::Ok).count()
    }
    pub fn failed_count(&self) -> usize {
        self.items.iter().filter(|i| matches!(i.status, Status::Failed(_))).count()
    }
    pub fn cancelled_count(&self) -> usize {
        self.items.iter().filter(|i| i.status == Status::Cancelled).count()
    }
    pub fn bytes_out(&self) -> u64 {
        self.items.iter().map(|i| i.bytes_out).sum()
    }
}

/// Progress sent after each step: `done` of `total` projects finished,
/// `current` is the project being packed (empty when finished).
#[derive(Clone, Debug)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub current: String,
}

/// Files and bytes a project would add to a backup (symlinks skipped, like the packer).
pub fn measure(dir: &Path) -> (usize, u64) {
    let (mut files, mut bytes) = (0usize, 0u64);
    let Ok(entries) = std::fs::read_dir(dir) else { return (0, 0) };
    for e in entries.flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_symlink() {
            continue;
        }
        if t.is_dir() {
            let (f, b) = measure(&e.path());
            files += f;
            bytes += b;
        } else {
            files += 1;
            bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    (files, bytes)
}

/// `y-m-d h:m:s` (UTC) for a Unix time, without a date crate.
pub fn utc_parts(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = (secs % 86_400) as u32;
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, rem / 3600, rem % 3600 / 60, rem % 60)
}

const STAMP_LEN: usize = 17; // "YYYY-MM-DD HHMMSS"

/// `Project 2026-11-29 142501.zip`
pub fn backup_file_name(project: &str, secs: u64) -> String {
    let (y, mo, d, h, mi, s) = utc_parts(secs);
    format!("{project} {y:04}-{mo:02}-{d:02} {h:02}{mi:02}{s:02}.zip")
}

/// Project name of a file made by `backup_file_name` (also with a ` (2)` collision suffix).
fn parse_backup_name(file: &str) -> Option<(&str, &str)> {
    let stem = file.strip_suffix(".zip")?;
    let stem = match stem.rfind(" (") {
        Some(i) if stem.ends_with(')') && stem[i + 2..stem.len() - 1].chars().all(|c| c.is_ascii_digit()) => &stem[..i],
        _ => stem,
    };
    let split = stem.len().checked_sub(STAMP_LEN + 1)?;
    if !stem.is_char_boundary(split) || stem.as_bytes()[split] != b' ' {
        return None;
    }
    let stamp = &stem[split + 1..];
    let b = stamp.as_bytes();
    let shape = b.len() == STAMP_LEN
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b' '
        && b.iter().enumerate().all(|(i, c)| matches!(i, 4 | 7 | 10) || c.is_ascii_digit());
    shape.then(|| (&stem[..split], stamp))
}

/// Copies of `project` in `dest`, newest first.
pub fn list_copies(dest: &Path, project: &str) -> Vec<PathBuf> {
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(dest)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().to_string_lossy().into_owned();
            let (name, stamp) = parse_backup_name(&file)?;
            (name == project).then(|| (format!("{stamp}{file}"), e.path()))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, p)| p).collect()
}

/// Deletes the oldest copies of `project` so that `keep` remain. Returns how many were removed.
pub fn prune(dest: &Path, project: &str, keep: usize) -> usize {
    if keep == 0 {
        return 0;
    }
    list_copies(dest, project)
        .into_iter()
        .skip(keep)
        .filter(|p| std::fs::remove_file(p).is_ok())
        .count()
}

/// Checks that a ZIP is readable, every entry passes its CRC and a scene file is inside.
/// Returns the number of entries.
pub fn verify_zip(bytes: &[u8]) -> Result<usize, String> {
    let n = projects::zip_entry_names(bytes)?;
    if !n.iter().any(|f| f.ends_with("scene.atlas") || f.ends_with("scene.json")) {
        return Err("backup has no scene file".into());
    }
    Ok(n.len())
}

fn unique_path(dest: &Path, file: &str) -> PathBuf {
    let first = dest.join(file);
    if !first.exists() {
        return first;
    }
    let stem = file.strip_suffix(".zip").unwrap_or(file);
    (2..)
        .map(|n| dest.join(format!("{stem} ({n}).zip")))
        .find(|p| !p.exists())
        .unwrap()
}

fn safe_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\']) && !name.starts_with('.')
}

fn backup_one(root: &Path, name: &str, dest: &Path, secs: u64, opts: Options, rep: &mut ItemReport) -> Result<(), String> {
    if !safe_name(name) {
        return Err("invalid project name".into());
    }
    let dir = root.join(name);
    if !dir.is_dir() {
        return Err("project folder not found".into());
    }
    let (files, bytes) = measure(&dir);
    rep.files = files;
    rep.bytes_in = bytes;
    if files > MAX_FILES || bytes > MAX_BYTES {
        return Err("project is too large for a single ZIP (over 65000 files or 3.5 GB)".into());
    }
    let zip = projects::create_projects_zip(root, Some(name))?;
    let zip_len = zip.len() as u64;
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let target = unique_path(dest, &backup_file_name(name, secs));
    let part = target.with_extension("zip.part");
    let written = std::fs::write(&part, &zip).map_err(|e| e.to_string());
    // Release the packed ZIP buffer before reading the written file back for verification.
    drop(zip);
    let checked = written.and_then(|()| {
        if opts.verify {
            let back = std::fs::read(&part).map_err(|e| e.to_string())?;
            verify_zip(&back).map(|_| ())
        } else {
            Ok(())
        }
    });
    if let Err(e) = checked {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &target).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        e.to_string()
    })?;
    rep.bytes_out = zip_len;
    rep.path = Some(target);
    rep.pruned = prune(dest, name, opts.keep_last);
    Ok(())
}

/// Backs up each project in `names` as its own verified ZIP inside `dest`.
/// One failing project never stops the others; `cancel` stops before the next one.
pub fn run(
    root: &Path,
    names: &[String],
    dest: &Path,
    opts: Options,
    cancel: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Report {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut report = Report::default();
    for (i, name) in names.iter().enumerate() {
        let mut item = ItemReport {
            name: name.clone(),
            status: Status::Ok,
            files: 0,
            bytes_in: 0,
            bytes_out: 0,
            millis: 0,
            path: None,
            pruned: 0,
        };
        if cancel.load(Ordering::Relaxed) {
            item.status = Status::Cancelled;
        } else {
            progress(Progress { done: i, total: names.len(), current: name.clone() });
            let t = std::time::Instant::now();
            if let Err(e) = backup_one(root, name, dest, secs, opts, &mut item) {
                item.status = Status::Failed(e);
            }
            item.millis = t.elapsed().as_millis();
        }
        report.items.push(item);
    }
    progress(Progress { done: names.len(), total: names.len(), current: String::new() });
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("atlas_batch_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn make(root: &Path, name: &str, extra: usize) {
        let d = projects::create_project(root, name).unwrap();
        std::fs::write(d.join("scene.atlas"), format!("{{\"name\":\"{name}\"}}")).unwrap();
        std::fs::create_dir_all(d.join("sub")).unwrap();
        for i in 0..extra {
            std::fs::write(d.join("sub").join(format!("f{i}.bin")), vec![i as u8; 5000]).unwrap();
        }
    }

    #[test]
    fn dates_are_correct() {
        assert_eq!(utc_parts(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(utc_parts(951_782_400), (2000, 2, 29, 0, 0, 0)); // leap day
        assert_eq!(utc_parts(1_795_962_301), (2026, 11, 29, 14, 25, 1));
        assert_eq!(backup_file_name("A B", 1_795_962_301), "A B 2026-11-29 142501.zip");
    }

    #[test]
    fn names_roundtrip_and_reject_foreign_files() {
        let f = backup_file_name("Casa 2", 1_795_962_301);
        assert_eq!(parse_backup_name(&f).unwrap().0, "Casa 2");
        assert_eq!(parse_backup_name("Casa 2026-11-29 142501 (2).zip").unwrap().0, "Casa");
        assert!(parse_backup_name("ATLAS3D.zip").is_none());
        assert!(parse_backup_name("x 2026-11-29 14250.zip").is_none());
        assert!(parse_backup_name("ñ.zip").is_none());
    }

    #[test]
    fn backs_up_each_project_and_restores_identically() {
        let t = tmp("roundtrip");
        let (root, dest) = (t.join("p"), t.join("out"));
        make(&root, "Uno", 3);
        make(&root, "Dos", 0);
        let names = vec!["Uno".to_string(), "Dos".to_string()];
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let rep = run(&root, &names, &dest, Options::default(), &cancel, |p| seen.push((p.done, p.total)));
        assert_eq!((rep.ok_count(), rep.failed_count()), (2, 0));
        assert_eq!(seen.first(), Some(&(0, 2)));
        assert_eq!(seen.last(), Some(&(2, 2)));
        assert!(!std::fs::read_dir(&dest).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".part")));
        let uno = rep.items[0].path.clone().unwrap();
        assert_eq!(rep.items[0].files, 4);
        assert!(rep.items[0].bytes_out < rep.items[0].bytes_in); // compressible data shrinks
        // Restore into a fresh root and compare every byte.
        let fresh = t.join("restored");
        std::fs::create_dir_all(&fresh).unwrap();
        let (n, _) = projects::restore_projects_from_zip(&std::fs::read(uno).unwrap(), &fresh).unwrap();
        assert_eq!(n, 1);
        for i in 0..3 {
            let rel = format!("sub/f{i}.bin");
            assert_eq!(std::fs::read(root.join("Uno").join(&rel)).unwrap(), std::fs::read(fresh.join("Uno").join(&rel)).unwrap());
        }
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn failures_are_isolated_and_reported() {
        let t = tmp("fail");
        let (root, dest) = (t.join("p"), t.join("out"));
        make(&root, "Bueno", 1);
        let names = vec!["../escape".to_string(), "Falta".to_string(), "Bueno".to_string()];
        let rep = run(&root, &names, &dest, Options::default(), &AtomicBool::new(false), |_| {});
        assert_eq!((rep.ok_count(), rep.failed_count()), (1, 2));
        assert!(matches!(rep.items[0].status, Status::Failed(_)));
        assert!(rep.items[2].path.as_ref().unwrap().exists());
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn project_without_scene_fails_verification_and_leaves_nothing() {
        let t = tmp("noscene");
        let (root, dest) = (t.join("p"), t.join("out"));
        std::fs::create_dir_all(root.join("Vacio")).unwrap();
        std::fs::write(root.join("Vacio").join("nota.txt"), "x").unwrap();
        let rep = run(&root, &["Vacio".into()], &dest, Options::default(), &AtomicBool::new(false), |_| {});
        assert_eq!(rep.failed_count(), 1);
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn cancel_skips_remaining() {
        let t = tmp("cancel");
        let (root, dest) = (t.join("p"), t.join("out"));
        make(&root, "A", 0);
        make(&root, "B", 0);
        let cancel = AtomicBool::new(false);
        let rep = run(&root, &["A".into(), "B".into()], &dest, Options::default(), &cancel, |p| {
            if p.done == 0 && p.current == "A" {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!((rep.ok_count(), rep.cancelled_count()), (1, 1));
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn same_second_does_not_overwrite_and_retention_keeps_newest() {
        let t = tmp("keep");
        let (root, dest) = (t.join("p"), t.join("out"));
        make(&root, "A", 0);
        let opts = Options { verify: true, keep_last: 0 };
        let c = AtomicBool::new(false);
        for _ in 0..2 {
            run(&root, &["A".into()], &dest, opts, &c, |_| {});
        }
        assert_eq!(list_copies(&dest, "A").len(), 2); // second got " (2)"
        // Old dated copies plus an unrelated file and another project's copy.
        for s in [1_000_000u64, 2_000_000, 3_000_000] {
            std::fs::write(dest.join(backup_file_name("A", s)), b"old").unwrap();
        }
        std::fs::write(dest.join("manual.zip"), b"mine").unwrap();
        std::fs::write(dest.join(backup_file_name("A B", 5)), b"other").unwrap();
        let rep = run(&root, &["A".into()], &dest, Options { verify: true, keep_last: 2 }, &c, |_| {});
        assert_eq!(rep.items[0].pruned, 4);
        assert_eq!(list_copies(&dest, "A").len(), 2);
        assert!(dest.join("manual.zip").exists());
        assert!(dest.join(backup_file_name("A B", 5)).exists());
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn corrupt_zip_is_detected() {
        let t = tmp("corrupt");
        let root = t.join("p");
        make(&root, "A", 0); // a single entry: scene.atlas
        let mut zip = projects::create_projects_zip(&root, Some("A")).unwrap();
        assert!(verify_zip(&zip).is_ok());
        zip[30 + "A/scene.atlas".len() + 2] ^= 0xFF; // inside the compressed payload
        assert!(verify_zip(&zip).is_err());
        assert!(verify_zip(b"nope").is_err());
        let _ = std::fs::remove_dir_all(&t);
    }
}
