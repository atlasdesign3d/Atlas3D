//! "Batch Backup" window: pick several projects and save each one as its own
//! verified ZIP in a backup folder. The work runs on a worker thread; this
//! file only holds the window state and drawing (logic: `atlas_core::batch_backup`).

use crate::app::App;
use crate::ui::tokens;
use crate::tr;
use atlas_core::backup_import::{self as bi, ImportReport, ImportStatus, Integrity};
use atlas_core::batch_backup::{self as bb, Report, Status};
use eframe::egui::{self, RichText};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

pub struct Row {
    pub name: String,
    pub files: usize,
    pub bytes: u64,
    pub selected: bool,
}

enum Msg {
    Progress(bb::Progress),
    Done(Report),
}

enum ImpMsg {
    Progress(bb::Progress),
    Done(ImportReport),
}

pub struct ImportRow {
    path: PathBuf,
    bytes: u64,
    selected: bool,
}

#[derive(Default)]
pub struct BatchBackupUi {
    pub open: bool,
    /// false = back up, true = restore.
    restore: bool,
    imp_rows: Vec<ImportRow>,
    imp_run: Option<(mpsc::Receiver<ImpMsg>, Arc<AtomicBool>)>,
    imp_progress: Option<bb::Progress>,
    imp_report: Option<ImportReport>,
    rows: Vec<Row>,
    run: Option<(mpsc::Receiver<Msg>, Arc<AtomicBool>)>,
    progress: Option<bb::Progress>,
    report: Option<Report>,
}

pub fn default_dir() -> PathBuf {
    let d = crate::platform::storage_dir().unwrap_or_else(|| PathBuf::from(".")).join("Copias");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn dest(app: &App) -> PathBuf {
    let p = app.prefs.backup_dir.trim();
    if p.is_empty() { default_dir() } else { PathBuf::from(p) }
}

pub fn human(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 { format!("{:.1} GB", b / 1e9) } else if b >= 1e6 { format!("{:.1} MB", b / 1e6) } else if b >= 1e3 { format!("{:.0} KB", b / 1e3) } else { format!("{bytes} B") }
}

fn refresh(app: &mut App) {
    let root = crate::platform::projects_dir();
    let old: std::collections::HashSet<String> =
        app.batch_backup.rows.iter().filter(|r| r.selected).map(|r| r.name.clone()).collect();
    let first = app.batch_backup.rows.is_empty();
    app.batch_backup.rows = atlas_core::projects::list_projects(&root)
        .into_iter()
        .map(|p| {
            let (files, bytes) = bb::measure(&p.dir);
            Row { selected: first || old.contains(&p.name), name: p.name, files, bytes }
        })
        .collect();
    app.batch_backup.rows.sort_by_key(|r| r.name.to_lowercase());
}

/// Opens the window (the `Act::BatchBackup` command).
pub fn open(app: &mut App) {
    app.batch_backup.open = true;
    app.batch_backup.report = None;
    refresh(app);
}

fn start(app: &mut App) {
    // Save the open project first so its copy has the latest work.
    if app.project_dir().is_some() && app.is_dirty() {
        app.save(false);
    }
    let names: Vec<String> =
        app.batch_backup.rows.iter().filter(|r| r.selected).map(|r| r.name.clone()).collect();
    if names.is_empty() {
        return;
    }
    let root = crate::platform::projects_dir();
    let out = dest(app);
    let opts = bb::Options { verify: true, keep_last: app.prefs.backup_keep as usize };
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    app.batch_backup.run = Some((rx, cancel));
    app.batch_backup.report = None;
    app.batch_backup.progress = Some(bb::Progress { done: 0, total: names.len(), current: String::new() });
    std::thread::spawn(move || {
        let progress_tx = tx.clone();
        let report = bb::run(&root, &names, &out, opts, &flag, |p| {
            let _ = progress_tx.send(Msg::Progress(p));
        });
        let _ = tx.send(Msg::Done(report));
    });
}

fn poll(app: &mut App, ctx: &egui::Context) {
    let mut finished = None;
    if let Some((rx, _)) = &app.batch_backup.run {
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Progress(p) => app.batch_backup.progress = Some(p),
                Msg::Done(r) => finished = Some(r),
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    if let Some(r) = finished {
        app.batch_backup.run = None;
        app.batch_backup.progress = None;
        let msg = format!("{}: {} · {}: {}", tr("Backups done"), r.ok_count(), tr("Failed"), r.failed_count());
        app.batch_backup.report = Some(r);
        app.toast(msg);
    }
}

fn set_candidates(app: &mut App, files: Vec<PathBuf>) {
    app.batch_backup.imp_report = None;
    app.batch_backup.imp_rows = files
        .into_iter()
        .map(|path| ImportRow { bytes: std::fs::metadata(&path).map_or(0, |m| m.len()), path, selected: true })
        .collect();
}

fn start_import(app: &mut App) {
    let files: Vec<PathBuf> =
        app.batch_backup.imp_rows.iter().filter(|r| r.selected).map(|r| r.path.clone()).collect();
    if files.is_empty() {
        return;
    }
    let root = crate::platform::projects_dir();
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    app.batch_backup.imp_run = Some((rx, cancel));
    app.batch_backup.imp_report = None;
    app.batch_backup.imp_progress = Some(bb::Progress { done: 0, total: files.len(), current: String::new() });
    std::thread::spawn(move || {
        let ptx = tx.clone();
        let report = bi::import_batch(&root, &files, &flag, |done, total, current| {
            let _ = ptx.send(ImpMsg::Progress(bb::Progress { done, total, current: current.to_string() }));
        });
        let _ = tx.send(ImpMsg::Done(report));
    });
}

fn poll_import(app: &mut App, ctx: &egui::Context) {
    let mut finished = None;
    if let Some((rx, _)) = &app.batch_backup.imp_run {
        while let Ok(m) = rx.try_recv() {
            match m {
                ImpMsg::Progress(p) => app.batch_backup.imp_progress = Some(p),
                ImpMsg::Done(r) => finished = Some(r),
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    if let Some(r) = finished {
        app.batch_backup.imp_run = None;
        app.batch_backup.imp_progress = None;
        app.project_thumbnails.clear();
        app.projects_cache.invalidate();
        let msg = format!("{}: {} · {}: {}", tr("Projects restored"), r.projects(), tr("Failed"), r.failed());
        app.batch_backup.imp_report = Some(r);
        app.toast(msg);
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    if !app.batch_backup.open {
        return;
    }
    poll(app, ctx);
    poll_import(app, ctx);
    let running = app.batch_backup.run.is_some() || app.batch_backup.imp_run.is_some();
    let touch = app.prefs.touch || crate::platform::is_mobile();
    let row_h = if touch { 44.0 } else { 26.0 };
    let screen = crate::ui::shell::safe_rect(ctx);
    let width = (screen.width() - 32.0).clamp(240.0, 560.0);
    let mut open = true;
    let mut switch = None;
    let win = egui::Window::new(tr("Batch Backup"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .fixed_size([width, 0.0]);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
            ui.add_enabled_ui(!running, |ui| {
                ui.horizontal(|ui| {
                    let restore = app.batch_backup.restore;
                    if ui.add_sized([ui.available_width() / 2.0 - 4.0, row_h], egui::Button::selectable(!restore, tr("Back up"))).clicked() {
                        switch = Some(false);
                    }
                    if ui.add_sized([ui.available_width(), row_h], egui::Button::selectable(restore, tr("Restore"))).clicked() {
                        switch = Some(true);
                    }
                });
            });
            ui.add_space(4.0);
            if app.batch_backup.restore {
                restore_tab(app, ui, screen, row_h, running);
            } else {
                backup_tab(app, ui, screen, row_h, running);
            }
        });
    if let Some(r) = switch {
        app.batch_backup.restore = r;
        if r {
            if app.batch_backup.imp_rows.is_empty() {
                set_candidates(app, bi::list_zips(&dest(app)));
            }
        } else {
            refresh(app);
        }
    }
    if !open && !running {
        app.batch_backup.open = false;
    }
}

fn restore_tab(app: &mut App, ui: &mut egui::Ui, screen: egui::Rect, row_h: f32, running: bool) {
    ui.label(RichText::new(tr("Restore backup ZIPs as new projects. Nothing is ever overwritten.")).weak());
    ui.add_space(4.0);
    let folder = dest(app);
    let mut picked: Option<Vec<PathBuf>> = None;
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!running, |ui| {
            if ui.add_sized([0.0, row_h], egui::Button::new(tr("Backup folder"))).clicked() {
                picked = Some(bi::list_zips(&folder));
            }
            #[cfg(not(target_os = "android"))]
            {
                if ui.add_sized([0.0, row_h], egui::Button::new(tr("Choose ZIP files…"))).clicked() {
                    picked = rfd::FileDialog::new().add_filter("ZIP", &["zip"]).set_directory(&folder).pick_files();
                }
                if ui.add_sized([0.0, row_h], egui::Button::new(tr("Choose folder…"))).clicked() {
                    picked = rfd::FileDialog::new().set_directory(&folder).pick_folder().map(|d| bi::list_zips(&d));
                }
            }
        });
    });
    if let Some(files) = picked {
        set_candidates(app, files);
    }
    ui.add_space(4.0);
    ui.add_enabled_ui(!running, |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("Select all")).clicked() {
                app.batch_backup.imp_rows.iter_mut().for_each(|r| r.selected = true);
            }
            if ui.button(tr("Select none")).clicked() {
                app.batch_backup.imp_rows.iter_mut().for_each(|r| r.selected = false);
            }
        });
    });
    let max_h = (screen.height() - 360.0).clamp(80.0, 260.0);
    egui::ScrollArea::vertical().id_salt("bi_list").max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
        if app.batch_backup.imp_rows.is_empty() {
            ui.label(RichText::new(tr("No backup ZIP files found here.")).weak());
        }
        for r in &mut app.batch_backup.imp_rows {
            let name = r.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.add_enabled_ui(!running, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(row_h);
                    ui.checkbox(&mut r.selected, format!("{name}  ·  {}", human(r.bytes)));
                });
            });
        }
    });
    ui.separator();
    if let Some(p) = app.batch_backup.imp_progress.clone().filter(|_| running) {
        let frac = if p.total == 0 { 0.0 } else { p.done as f32 / p.total as f32 };
        ui.add(egui::ProgressBar::new(frac).show_percentage().text(format!("{}/{}  {}", p.done, p.total, p.current)));
        if ui.add_sized([ui.available_width(), row_h], egui::Button::new(tr("Cancel"))).clicked() {
            if let Some((_, c)) = &app.batch_backup.imp_run {
                c.store(true, Ordering::Relaxed);
            }
        }
    } else {
        let n = app.batch_backup.imp_rows.iter().filter(|r| r.selected).count();
        let text = RichText::new(format!("📥 {} ({n})", tr("Restore selected"))).strong().color(tokens::of(ui).accent);
        if ui.add_enabled(n > 0, egui::Button::new(text).min_size(egui::vec2(ui.available_width(), row_h))).clicked() {
            start_import(app);
        }
    }
    if let Some(rep) = &app.batch_backup.imp_report {
        ui.add_space(8.0);
        ui.label(RichText::new(format!(
            "{}: {} · {}: {} · {}: {}",
            tr("Projects restored"), rep.projects(), tr("Failed"), rep.failed(), tr("Cancelled"), rep.cancelled()
        )).strong());
        let red = egui::Color32::from_rgb(230, 90, 90);
        egui::ScrollArea::vertical().id_salt("bi_report").max_height(140.0).show(ui, |ui| {
            for i in &rep.items {
                let file = i.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match &i.status {
                    ImportStatus::Done(z) => {
                        for p in &z.projects {
                            let mut t = format!("✔ {file} → {}", p.name);
                            if p.renamed {
                                t += &format!(" ({})", tr("renamed, already existed"));
                            }
                            if p.integrity == Integrity::NoManifest {
                                t += &format!(" ⚠ {}", tr("no manifest"));
                            }
                            ui.label(t);
                        }
                        for (p, e) in &z.failures {
                            ui.colored_label(red, format!("✖ {file} / {p} — {e}"));
                        }
                    }
                    ImportStatus::Failed(e) => {
                        ui.colored_label(red, format!("✖ {file} — {e}"));
                    }
                    ImportStatus::Cancelled => {
                        ui.label(RichText::new(format!("— {file} ({})", tr("Cancelled"))).weak());
                    }
                }
            }
        });
    }
}

fn backup_tab(app: &mut App, ui: &mut egui::Ui, screen: egui::Rect, row_h: f32, running: bool) {
    let mut do_refresh = false;
    {
        {
            ui.label(RichText::new(tr("Save each selected project as its own ZIP, checked after writing.")).weak());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!running, |ui| {
                    if ui.button(tr("Select all")).clicked() {
                        app.batch_backup.rows.iter_mut().for_each(|r| r.selected = true);
                    }
                    if ui.button(tr("Select none")).clicked() {
                        app.batch_backup.rows.iter_mut().for_each(|r| r.selected = false);
                    }
                    if ui.button(tr("Refresh")).clicked() {
                        do_refresh = true;
                    }
                });
            });
            ui.add_space(4.0);
            let max_h = (screen.height() - 330.0).clamp(90.0, 300.0);
            egui::ScrollArea::vertical().max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                if app.batch_backup.rows.is_empty() {
                    ui.label(RichText::new(tr("No projects yet. Create a new one to start.")).weak());
                }
                for r in &mut app.batch_backup.rows {
                    ui.add_enabled_ui(!running, |ui| {
                        let label = format!("{}   ·  {} {}  ·  {}", r.name, r.files, tr("files"), human(r.bytes));
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), egui::Sense::click());
                        if resp.clicked() {
                            r.selected = !r.selected;
                        }
                        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
                        inner.checkbox(&mut r.selected, label);
                    });
                }
            });
            ui.separator();
            let folder = dest(app);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Save to:")).strong());
                ui.label(RichText::new(folder.display().to_string()).monospace().small());
            });
            ui.horizontal_wrapped(|ui| {
                #[cfg(not(target_os = "android"))]
                ui.add_enabled_ui(!running, |ui| {
                    if ui.button(tr("Change folder…")).clicked() {
                        if let Some(p) = rfd::FileDialog::new().set_directory(&folder).pick_folder() {
                            app.prefs.backup_dir = p.display().to_string();
                        }
                    }
                });
                ui.add_enabled_ui(!running, |ui| {
                    ui.label(tr("Keep newest copies per project (0 = all):"));
                    ui.add(egui::DragValue::new(&mut app.prefs.backup_keep).update_while_editing(false).range(0..=99));
                });
            });
            ui.add_space(6.0);
            if let Some(p) = app.batch_backup.progress.clone().filter(|_| running) {
                let frac = if p.total == 0 { 0.0 } else { p.done as f32 / p.total as f32 };
                ui.add(egui::ProgressBar::new(frac).show_percentage().text(format!("{}/{}  {}", p.done, p.total, p.current)));
                if ui.add_sized([ui.available_width(), row_h], egui::Button::new(tr("Cancel"))).clicked() {
                    if let Some((_, c)) = &app.batch_backup.run {
                        c.store(true, Ordering::Relaxed);
                    }
                }
            } else {
                let n = app.batch_backup.rows.iter().filter(|r| r.selected).count();
                let total: u64 = app.batch_backup.rows.iter().filter(|r| r.selected).map(|r| r.bytes).sum();
                let text = RichText::new(format!("💾 {} ({n} · {})", tr("Back up selected"), human(total))).strong().color(tokens::of(ui).accent);
                if ui.add_enabled(n > 0, egui::Button::new(text).min_size(egui::vec2(ui.available_width(), row_h))).clicked() {
                    start(app);
                }
            }
            if let Some(rep) = &app.batch_backup.report {
                ui.add_space(8.0);
                ui.label(RichText::new(format!(
                    "{}: {} · {}: {} · {}: {} · {}",
                    tr("Backups done"), rep.ok_count(), tr("Failed"), rep.failed_count(), tr("Cancelled"), rep.cancelled_count(), human(rep.bytes_out())
                )).strong());
                egui::ScrollArea::vertical().id_salt("bb_report").max_height(120.0).show(ui, |ui| {
                    for i in &rep.items {
                        match &i.status {
                            Status::Ok => ui.label(format!("✔ {} — {} → {} ({} ms)", i.name, human(i.bytes_in), human(i.bytes_out), i.millis)),
                            Status::Failed(e) => ui.colored_label(egui::Color32::from_rgb(230, 90, 90), format!("✖ {} — {e}", i.name)),
                            Status::Cancelled => ui.label(RichText::new(format!("— {} ({})", i.name, tr("Cancelled"))).weak()),
                        };
                    }
                });
                #[cfg(not(target_os = "android"))]
                if ui.button(tr("Open backup folder")).clicked() {
                    open_folder(&folder);
                }
            }
        }
    }
    if do_refresh {
        refresh(app);
    }
}

#[cfg(not(target_os = "android"))]
fn open_folder(dir: &std::path::Path) {
    let cmd = if cfg!(target_os = "windows") { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = std::process::Command::new(cmd).arg(dir).spawn();
}

impl App {
    /// Self-test helper: runs a real batch (blocking) and shows its report.
    pub fn batch_backup_selftest_run(&mut self) {
        let names: Vec<String> = self.batch_backup.rows.iter().map(|r| r.name.clone()).collect();
        let report = bb::run(&crate::platform::projects_dir(), &names, &dest(self), bb::Options::default(), &AtomicBool::new(false), |_| {});
        eprintln!("SELFTEST batch backup: {} ok, {} failed, {} bytes", report.ok_count(), report.failed_count(), report.bytes_out());
        assert_eq!(report.failed_count(), 0);
        self.batch_backup.report = Some(report);
    }
}

impl App {
    /// Self-test helper: backs up everything, then restores those ZIPs (blocking) and opens the Restore tab.
    pub fn batch_restore_selftest(&mut self, run: bool) {
        self.batch_backup_selftest_run();
        self.batch_backup.restore = true;
        let zips = bi::list_zips(&dest(self));
        assert!(!zips.is_empty());
        set_candidates(self, zips.clone());
        if run {
            let report = bi::import_batch(&crate::platform::projects_dir(), &zips, &AtomicBool::new(false), |_, _, _| {});
            eprintln!("SELFTEST batch restore: {} projects, {} failed", report.projects(), report.failed());
            assert_eq!(report.failed(), 0);
            assert_eq!(report.projects(), zips.len());
            self.batch_backup.imp_report = Some(report);
        }
    }
}
