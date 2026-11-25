//! Stability and performance on the app side: the error log hooks, the
//! frame meter and statistics overlay, automatic view resolution, the
//! low-memory reaction and the «Report a bug» window.
//!
//! The logic itself (log file, memory readings, reports, auto resolution)
//! lives in `atlas_core` with tests; this file connects it to the window.

use crate::app::App;
use crate::tr;
use atlas_core::perf::{self, AutoRes, Profile};
use atlas_core::report::{self, DeviceInfo, Report};
use atlas_core::stability::{self, LowMemoryWatch};
use atlas_core::stats::{self, FrameMeter};
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

// ------------------------------------------------------------------ startup

/// Where the error log lives (the app's data folder).
pub fn log_path() -> Option<PathBuf> {
    // Self-check runs must not touch the user's files.
    if std::env::var_os("ATLAS_SHOT").is_some() {
        return Some(std::env::temp_dir().join("atlas3d-selftest-errors.txt"));
    }
    crate::platform::storage_dir().map(|d| d.join("error_log.txt"))
}

/// Folder for saved bug reports and their screenshots.
pub fn reports_dir() -> Option<PathBuf> {
    if std::env::var_os("ATLAS_SHOT").is_some() {
        return Some(std::env::temp_dir().join("atlas3d-selftest-reports"));
    }
    crate::platform::user_files_dir().map(|d| d.join("reports"))
}

struct ErrorLogger;

impl log::Log for ErrorLogger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Error
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            let place = match (r.file(), r.line()) {
                (Some(f), Some(l)) => format!("{f}:{l}"),
                _ => r.target().to_string(),
            };
            stability::error("error", &r.args().to_string(), &place);
            eprintln!("[error] {}", r.args());
        }
    }
    fn flush(&self) {}
}

/// Opens the log, catches panics and records `log::error!` messages. Call
/// once, before the window opens.
pub fn install() {
    stability::init(log_path());
    stability::install_panic_hook();
    // On Android a logger is already installed (by `android.rs`); this is
    // then a harmless no-op and panics are still recorded.
    let _ = log::set_logger(&ErrorLogger);
    log::set_max_level(log::LevelFilter::Error);
}

/// Hides the user's home folder in text that may leave the device.
fn scrub(text: &str) -> String {
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok();
    report::scrub_paths(text, home.as_deref())
}

// ------------------------------------------------------------------ state

/// What the last frame drew (set by the viewport).
#[derive(Default, Clone, Copy)]
pub struct Drawn {
    pub items: usize,
    pub triangles: usize,
    pub particles: usize,
}

enum Stage {
    Closed,
    /// A screenshot was asked for; the form opens when it arrives.
    Capturing(f64),
    Open,
}

type Shot = Arc<Mutex<Option<(u32, u32, Vec<u8>)>>>;

/// The «Report a bug» form.
pub struct BugForm {
    stage: Stage,
    summary: String,
    details: String,
    tags: Vec<bool>,
    with_shot: bool,
    shot: Shot,
    have_shot: Option<(u32, u32)>,
    /// The link, shown after pressing the button in case the browser did not open.
    sent_url: Option<String>,
    saved_to: Option<PathBuf>,
}

impl Default for BugForm {
    fn default() -> Self {
        Self {
            stage: Stage::Closed,
            summary: String::new(),
            details: String::new(),
            tags: vec![false; report::TAGS.len()],
            with_shot: true,
            shot: Arc::new(Mutex::new(None)),
            have_shot: None,
            sent_url: None,
            saved_to: None,
        }
    }
}

pub struct Health {
    meter: FrameMeter,
    auto: AutoRes,
    watch: LowMemoryWatch,
    frame_started: Option<Instant>,
    work: f32,
    pub drawn: Drawn,
    /// The renderer frees its unused GPU memory on its next paint.
    pub trim_gpu: Arc<std::sync::atomic::AtomicBool>,
    pub gpu: Arc<Mutex<String>>,
    render_started: Option<Instant>,
    last_render_secs: Option<f32>,
    mem_read_at: f64,
    mem: Option<stability::MemInfo>,
    rss_kb: Option<u64>,
    pub bug: BugForm,
}

impl Default for Health {
    fn default() -> Self {
        Self {
            meter: FrameMeter::new(),
            auto: AutoRes::new(),
            watch: LowMemoryWatch::new(),
            frame_started: None,
            work: 0.0,
            drawn: Drawn::default(),
            trim_gpu: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            gpu: Arc::new(Mutex::new(String::new())),
            render_started: None,
            last_render_secs: None,
            mem_read_at: f64::NEG_INFINITY,
            mem: None,
            rss_kb: None,
            bug: BugForm::default(),
        }
    }
}

/// Fraction of the view's pixels to draw this frame.
pub fn view_scale(app: &App) -> f32 {
    let auto = if app.prefs.auto_res { app.health.auto.scale() } else { 1.0 };
    perf::view_scale(app.prefs.view_res, auto)
}

// ------------------------------------------------------------------ per frame

/// Start of every frame: measure, adapt, watch memory.
pub fn frame_begin(app: &mut App, ctx: &egui::Context) {
    let dt = ctx.input(|i| i.unstable_dt);
    let now = app.time;
    app.health.frame_started = Some(Instant::now());
    let work = app.health.work;
    app.health.meter.push(dt, work, now);
    if app.prefs.auto_res {
        app.health.auto.feed(dt);
    } else {
        app.health.auto.reset();
    }
    // How long the last render took.
    match (app.render_job.is_some(), app.health.render_started) {
        (true, None) => app.health.render_started = Some(Instant::now()),
        (false, Some(t)) => {
            app.health.last_render_secs = Some(t.elapsed().as_secs_f32());
            app.health.render_started = None;
        }
        _ => {}
    }
    low_memory_check(app, ctx, now);
    poll_screenshot(app, ctx, now);
}

/// End of every frame.
pub fn frame_end(app: &mut App, ctx: &egui::Context) {
    if let Some(t) = app.health.frame_started.take() {
        app.health.work = t.elapsed().as_secs_f32();
    }
    // The numbers on screen stay fresh even when nothing else changes.
    if app.prefs.show_stats {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
}

fn low_memory_check(app: &mut App, ctx: &egui::Context, now: f64) {
    if !app.health.watch.due(now) {
        return;
    }
    let Some(m) = stability::system_memory() else { return };
    if app.health.watch.should_react(now, &m) {
        stability::error("warning", "the system is low on memory", "");
        free_memory(app, ctx);
        app.toast(tr("Low memory on this device: your work was auto-saved. Close other apps or lower the quality in Preferences if it gets slow"));
    }
}

/// Saves a recovery copy and frees what can be rebuilt later: decoded
/// images, evaluated meshes, GPU buffers that are not in use.
pub fn free_memory(app: &mut App, ctx: &egui::Context) {
    if app.is_dirty() {
        app.autosave();
    }
    app.tex_cache.clear();
    app.video_cache.clear();
    app.eval.clear();
    app.fx_cache.clear();
    app.tex_handles.clear();
    app.uv_tex = None;
    if !app.ui_state.render_view {
        app.render_tex = None;
        app.render_image = None;
    }
    ctx.forget_all_images();
    app.health.trim_gpu.store(true, std::sync::atomic::Ordering::Relaxed);
    stability::flush();
    ctx.request_repaint();
}

// ------------------------------------------------------------------ errors

impl App {
    /// Shows an error to the user (a short message) and writes it to the
    /// error log.
    pub fn fail(&mut self, what: &str, err: impl std::fmt::Display) {
        stability::error("error", &format!("{what}: {err}"), "");
        self.toast(format!("{}: {err}", tr(what)));
    }
}

// ------------------------------------------------------------------ stats

/// The statistics box, drawn over the view (top-left, under the view name).
pub fn stats_overlay(app: &mut App, painter: &egui::Painter, rect: egui::Rect, view_px: [f32; 2]) {
    if !app.prefs.show_stats {
        return;
    }
    let now = app.time;
    if now - app.health.mem_read_at > 1.0 {
        app.health.mem_read_at = now;
        app.health.mem = stability::system_memory();
        app.health.rss_kb = stability::process_memory_kb();
    }
    let mut l: Vec<String> = Vec::new();
    match app.health.meter.report(now) {
        Some((r, true)) => l.push(format!("{} {:.0} · {} {:.1} ms ({} {:.0} ms)", tr("FPS"), r.fps, tr("frame"), r.frame_ms, tr("worst"), r.worst_ms)),
        Some((r, false)) => l.push(format!("{} ({} {:.0})", tr("Resting: it only redraws when something changes"), tr("last FPS"), r.fps)),
        None => l.push(tr("Measuring…").to_string()),
    }
    if let Some((r, _)) = app.health.meter.report(now) {
        l.push(format!("{}: {:.1} ms", tr("App work per frame"), r.work_ms));
    }
    l.push(tr("GPU time and draw calls: not measured").to_string());
    l.push(match app.health.rss_kb {
        Some(kb) => format!("{}: {}", tr("Memory used by ATLAS"), stats::kb_text(kb)),
        None => format!("{}: {}", tr("Memory used by ATLAS"), tr("not available on this system")),
    });
    l.push(match app.health.mem {
        Some(m) => format!("{}: {} / {}", tr("Free memory"), stats::kb_text(m.available_kb), stats::kb_text(m.total_kb)),
        None => format!("{}: {}", tr("Free memory"), tr("not available on this system")),
    });
    let lights = app.scene.objects.iter().filter(|o| matches!(o.kind, atlas_core::scene::ObjKind::Light(_))).count();
    l.push(format!("{} {} · {} {}", tr("Objects"), app.scene.objects.len(), tr("lights"), lights));
    l.push(format!("{} {} · {} {}", tr("Triangles drawn"), stats::thousands(app.health.drawn.triangles as u64), tr("meshes"), app.health.drawn.items));
    l.push(format!("{} {}", tr("Particles"), stats::thousands(app.health.drawn.particles as u64)));
    let s = view_scale(app);
    l.push(format!("{} {}×{} ({:.0}%)", tr("View resolution"), (view_px[0] * s) as u32, (view_px[1] * s) as u32, s * 100.0));
    if let Some(t) = app.health.last_render_secs {
        l.push(format!("{}: {:.1} s", tr("Last render"), t));
    }
    let galley = painter.layout(l.join("\n"), egui::FontId::monospace(12.0), Color32::WHITE, (rect.width() - 20.0).max(80.0));
    let pos = rect.min + egui::vec2(10.0, 50.0);
    painter.rect_filled(egui::Rect::from_min_size(pos - egui::vec2(6.0, 4.0), galley.size() + egui::vec2(12.0, 8.0)), 6.0, Color32::from_black_alpha(165));
    painter.galley(pos, galley, Color32::WHITE);
}

// ------------------------------------------------------------------ preferences

/// Applies a quality profile: sets the performance options together.
pub fn apply_profile(app: &mut App, p: Profile) {
    let s = p.settings();
    app.prefs.quality = Some(p);
    app.prefs.view_res = s.view_res;
    app.prefs.view_effects = s.view_effects;
    app.prefs.auto_res = s.auto_res && crate::platform::is_mobile();
    app.prefs.save_battery = s.save_battery;
    app.health.auto.reset();
}

/// First run on this device (or old preferences without a profile): pick
/// one that suits it.
pub fn choose_first_profile(app: &mut App) {
    if app.prefs.quality.is_some() {
        return;
    }
    let ram_mb = stability::system_memory().map(|m| m.total_kb / 1024);
    let p = Profile::detect(crate::platform::is_mobile(), ram_mb);
    // Old preferences keep their own values on desktop; only phones with
    // little memory are moved to a lighter profile.
    if p == Profile::Balanced {
        app.prefs.quality = Some(p);
    } else {
        apply_profile(app, p);
    }
}

/// The «Performance» part of the preferences window.
pub fn prefs_ui(app: &mut App, ui: &mut egui::Ui) {
    ui.separator();
    ui.label(RichText::new(tr("Performance")).strong());
    let touch_h = if app.prefs.touch { app.prefs.touch_button_size } else { 0.0 };
    ui.label(tr("Quality profile"));
    ui.horizontal_wrapped(|ui| {
        for p in Profile::ALL {
            let on = app.prefs.quality == Some(p);
            if ui.add(egui::Button::selectable(on, tr(p.name())).min_size(egui::vec2(0.0, touch_h))).clicked() {
                apply_profile(app, p);
            }
        }
    });
    ui.label(RichText::new(tr("Toaster: very simple phones (small view, no effects). Lightweight: smaller view. Balanced: everything. Advanced: no automatic limits. Renders always come out at full quality.")).weak().size(12.0));
    egui::Grid::new("perf_prefs").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label(tr("View resolution"));
        ui.add(egui::Slider::new(&mut app.prefs.view_res, 0.5..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|s| s.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)));
        ui.end_row();
        ui.label(tr("Automatic resolution"));
        ui.checkbox(&mut app.prefs.auto_res, tr("Smaller view if it runs under 24 FPS"));
        ui.end_row();
        ui.label(tr("Save battery"));
        ui.checkbox(&mut app.prefs.save_battery, tr("Redraw only as often as the animation needs"));
        ui.end_row();
        ui.label(tr("Effects in the view"));
        ui.checkbox(&mut app.prefs.view_effects, tr("Show particles while editing (renders always show them)"));
        ui.end_row();
        ui.label(tr("Statistics"));
        ui.checkbox(&mut app.prefs.show_stats, tr("Show FPS, memory and triangles over the view"));
        ui.end_row();
    });
    let ram = stability::system_memory().map(|m| stats::kb_text(m.total_kb)).unwrap_or_else(|| tr("not available on this system").to_string());
    ui.label(RichText::new(format!("{}: {} {} · {} {} · {}: {}", tr("Device"), std::env::consts::OS, std::env::consts::ARCH, tr("cores"), std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1), tr("RAM"), ram)).weak().size(12.0));
    if let Some(p) = stability::with_log(|l| l.path().map(|p| p.display().to_string())).flatten() {
        ui.label(RichText::new(format!("{}: {p}", tr("Error log"))).weak().size(12.0));
    }
}

// ------------------------------------------------------------------ bug report

impl App {
    /// Opens the bug report form (after taking a screenshot of the screen as
    /// it is now, before the form covers it).
    pub fn open_bug_report(&mut self, ctx: &egui::Context) {
        if !matches!(self.health.bug.stage, Stage::Closed) {
            return;
        }
        let slot = self.health.bug.shot.clone();
        *slot.lock().unwrap() = None;
        let c = ctx.clone();
        ctx.request_screenshot(move |img| {
            let [w, h] = img.size;
            let px: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            *slot.lock().unwrap() = Some((w as u32, h as u32, px));
            c.request_repaint();
        });
        self.health.bug.have_shot = None;
        self.health.bug.sent_url = None;
        self.health.bug.saved_to = None;
        self.health.bug.stage = Stage::Capturing(self.time);
        ctx.request_repaint();
    }
}

fn poll_screenshot(app: &mut App, ctx: &egui::Context, now: f64) {
    let Stage::Capturing(since) = app.health.bug.stage else { return };
    let got = app.health.bug.shot.lock().unwrap().as_ref().map(|(w, h, _)| (*w, *h));
    if got.is_some() || now - since > 2.0 {
        app.health.bug.have_shot = got;
        app.health.bug.with_shot = got.is_some();
        app.health.bug.stage = Stage::Open;
    } else {
        ctx.request_repaint();
    }
}

fn build_report(app: &App, ctx: &egui::Context) -> Report {
    let b = &app.health.bug;
    let px = ctx.content_rect().size() * ctx.pixels_per_point();
    let screen = b.have_shot.unwrap_or((px.x as u32, px.y as u32));
    Report {
        summary: b.summary.clone(),
        details: b.details.clone(),
        tags: report::TAGS.iter().zip(&b.tags).filter(|(_, on)| **on).map(|(t, _)| t.to_string()).collect(),
        device: DeviceInfo {
            version: crate::app::VERSION.to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            mobile: crate::platform::is_mobile(),
            ram_total_kb: stability::system_memory().map(|m| m.total_kb),
            gpu: app.health.gpu.lock().map(|g| g.clone()).unwrap_or_default(),
            screen,
            objects: app.scene.objects.len(),
            triangles: app.health.drawn.triangles,
        },
        errors: stability::with_log(|l| scrub(&l.latest(12, 600))).unwrap_or_default(),
    }
}

fn stamp() -> String {
    stability::utc_stamp(stability::unix_now()).chars().filter(|c| c.is_ascii_digit()).collect()
}

/// Saves the screenshot next to the reports (on this device only).
fn save_shot(app: &App) -> Result<PathBuf, String> {
    let dir = reports_dir().ok_or_else(|| tr("No folder to save to").to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let (w, h, px) = app.health.bug.shot.lock().unwrap().clone().ok_or_else(|| tr("No screenshot").to_string())?;
    let path = dir.join(format!("screenshot-{}.png", stamp()));
    image::save_buffer(&path, &px, w, h, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())?;
    Ok(path)
}

pub fn save_report_file(app: &mut App, ctx: &egui::Context) {
    let rep = build_report(app, ctx);
    let result = (|| -> Result<PathBuf, String> {
        let dir = reports_dir().ok_or_else(|| tr("No folder to save to").to_string())?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("report-{}.md", stamp()));
        std::fs::write(&path, rep.text()).map_err(|e| e.to_string())?;
        if app.health.bug.with_shot && app.health.bug.have_shot.is_some() {
            save_shot(app)?;
        }
        Ok(path)
    })();
    match result {
        Ok(p) => {
            app.toast(format!("{} {}", tr("Report saved to"), p.display()));
            app.health.bug.saved_to = Some(p);
        }
        Err(e) => app.fail("Could not save the report", e),
    }
}

fn send_to_github(app: &mut App, ctx: &egui::Context) {
    let rep = build_report(app, ctx);
    let url = rep.issue_url();
    let mut msg = tr("GitHub opens with the report already written: press «Submit new issue»").to_string();
    if app.health.bug.with_shot && app.health.bug.have_shot.is_some() {
        match save_shot(app) {
            Ok(p) => msg = format!("{msg}. {} {}", tr("Screenshot saved at"), p.display()),
            Err(e) => stability::error("error", &format!("screenshot: {e}"), ""),
        }
    }
    ctx.open_url(egui::OpenUrl::new_tab(url.clone()));
    app.health.bug.sent_url = Some(url);
    app.toast(msg);
}

/// The «Report a bug» window.
pub fn bug_window(app: &mut App, ctx: &egui::Context) {
    if !matches!(app.health.bug.stage, Stage::Open) {
        return;
    }
    let avail = ctx.content_rect();
    let width = (avail.width() - 16.0).clamp(220.0, 520.0);
    let max_h = (avail.height() - 16.0).max(120.0);
    let touch_h = if app.prefs.touch || cfg!(target_os = "android") { app.prefs.touch_button_size } else { 30.0 };
    let mut open = true;
    let mut send = false;
    let mut save = false;
    egui::Window::new(format!("🐞 {}", tr("Report a bug")))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_pos(egui::pos2(avail.center().x - width / 2.0, avail.min.y + 8.0))
        .default_width(width)
        .show(ctx, |ui| {
            ui.set_width(width - 20.0);
            egui::ScrollArea::vertical().max_height(max_h - 44.0).min_scrolled_height((max_h - 44.0).min(430.0)).show(ui, |ui| {
                ui.label(RichText::new(tr("Tell it in your own words. The ATLAS version, your device's data and the latest errors are added by themselves. Your models and files are never attached.")).weak().size(12.0));
                ui.add_space(4.0);
                ui.label(RichText::new(tr("What fails (in a few words)")).strong());
                let b = &mut app.health.bug;
                ui.add(egui::TextEdit::singleline(&mut b.summary).desired_width(f32::INFINITY).char_limit(120));
                ui.label(RichText::new(tr("Details: what you did, what you expected and what happened")).strong());
                ui.add(egui::TextEdit::multiline(&mut b.details).desired_width(f32::INFINITY).desired_rows(4).char_limit(3000));
                ui.label(RichText::new(tr("Tags")).strong());
                ui.horizontal_wrapped(|ui| {
                    for (i, t) in report::TAGS.iter().enumerate() {
                        if ui.add(egui::Button::selectable(b.tags[i], tr(t)).min_size(egui::vec2(0.0, touch_h * 0.8))).clicked() {
                            b.tags[i] = !b.tags[i];
                        }
                    }
                });
                if b.have_shot.is_some() {
                    ui.checkbox(&mut b.with_shot, tr("Save a screenshot of the screen (stays on this device)"));
                }
                ui.add_space(4.0);
                if ui.add_sized([ui.available_width(), touch_h], egui::Button::new(RichText::new(format!("🌐  {}", tr("Report on GitHub"))).strong())).clicked() {
                    send = true;
                }
                if ui.add_sized([ui.available_width(), touch_h], egui::Button::new(format!("💾  {}", tr("Save as a file")))).clicked() {
                    save = true;
                }
                if let Some(url) = app.health.bug.sent_url.clone() {
                    ui.label(RichText::new(tr("If GitHub did not open, copy this link into your browser:")).size(12.0));
                    let mut u = url;
                    ui.add(egui::TextEdit::singleline(&mut u).desired_width(f32::INFINITY).font(egui::TextStyle::Small));
                }
                if let Some(p) = &app.health.bug.saved_to {
                    ui.label(RichText::new(format!("{} {}", tr("Report saved to"), p.display())).size(12.0));
                }
            });
        });
    if send {
        send_to_github(app, ctx);
    }
    if save {
        save_report_file(app, ctx);
    }
    if !open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !ctx.egui_wants_keyboard_input() {
        app.health.bug.stage = Stage::Closed;
        *app.health.bug.shot.lock().unwrap() = None;
        app.health.bug.have_shot = None;
    }
}

/// Windows owned by this module (called with the other windows).
pub fn windows(app: &mut App, ctx: &egui::Context) {
    bug_window(app, ctx);
}

/// Called when the app exits: writes the repeat counts of the log.
pub fn on_exit() {
    stability::flush();
}
