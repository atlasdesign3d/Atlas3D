//! Start-up animation: the real ATLAS 3D logo (`docs/logo.png`) is revealed
//! with a wipe, scale and fade, the name slides in and the editor fades in
//! underneath. Painted with egui's painter (no video); the timeline is `atlas_core::intro`, a pure function of
//! the time. The editor is already built and drawn under it, so the intro
//! delays nothing. Click, tap or any key skips it.
//!
//! Self-check: with `ATLAS_SHOT` the intro is off unless `ATLAS_INTRO_T=<seconds>`
//! is set, which freezes it at that instant (`ATLAS_INTRO_MODE=short` for the
//! short version). `ATLAS_INTRO_STATS=1` prints the painting cost.

use crate::app::{App, Prefs};
use atlas_core::intro::{self, Intro, Mode, Pose};
use eframe::egui::{self, Color32, FontId, Pos2};

const BACKDROP: [u8; 3] = [13, 7, 19];
const NAME: Color32 = Color32::from_rgb(236, 220, 252);

/// Where the animation is: planned, running, or done.
pub struct Runner {
    plan: Option<Mode>,
    run: Option<Intro>,
    /// Frozen instant for self-checks.
    frozen: Option<f32>,
    slow_frames: u8,
    /// The logo as a texture (decoded the first time it is drawn).
    logo: Option<egui::TextureHandle>,
    frames: u32,
    paint_secs: f64,
    worst_secs: f64,
}

impl Runner {
    pub fn new(prefs: &Prefs) -> Self {
        let toaster = prefs.quality == Some(atlas_core::perf::Profile::Toaster);
        let mut r = Runner { plan: intro::plan(prefs.show_intro, toaster), run: None, frozen: None, logo: None, slow_frames: 0, frames: 0, paint_secs: 0.0, worst_secs: 0.0 };
        if std::env::var_os("ATLAS_SHOT").is_some() || std::env::var_os("ATLAS_BENCH").is_some() {
            // `ATLAS_INTRO_T=<s>` freezes the intro; any other value (`live`) runs it for real.
            let asked = std::env::var("ATLAS_INTRO_T").ok();
            r.frozen = asked.as_deref().and_then(|v| v.parse().ok());
            r.plan = asked.map(|_| if std::env::var("ATLAS_INTRO_MODE").as_deref() == Ok("short") { Mode::Short } else { Mode::Full });
        }
        r
    }

    /// «Play Start-up Animation» (Help menu): plays it again now, whatever the setting.
    pub fn replay(&mut self) {
        self.plan = Some(Mode::Full);
        self.run = None;
        self.slow_frames = 0;
    }

    pub fn active(&self) -> bool {
        self.plan.is_some() || self.run.is_some()
    }
}

/// Draws the intro over everything; call last in the frame.
pub fn show(app: &mut App, ctx: &egui::Context) {
    if !app.intro.active() {
        return;
    }
    let now = app.time;
    if app.intro.run.is_none() {
        if let Some(mode) = app.intro.plan.take() {
            app.intro.run = Some(Intro::new(now, mode));
            app.intro.frames = 0;
        }
    }
    let Some(mut run) = app.intro.run else { return };

    // Click, tap or key: skip. A device that cannot keep up also skips (after
    // the first frames, which include the GPU warming up).
    let (pressed, dt) = ctx.input(|i| (i.pointer.any_pressed() || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. } | egui::Event::Touch { phase: egui::TouchPhase::Start, .. })), i.unstable_dt));
    if app.intro.frozen.is_none() {
        if pressed {
            run.skip(now);
        }
        if app.intro.frames >= 3 && dt > intro::SLOW_FRAME {
            app.intro.slow_frames += 1;
            if app.intro.slow_frames >= 3 {
                run.skip(now);
            }
        } else {
            app.intro.slow_frames = 0;
        }
    }
    app.intro.frames += 1;

    let pose = match app.intro.frozen {
        Some(t) => Some(intro::pose(t, run.mode)),
        None => run.frame(now),
    };
    app.intro.run = pose.map(|_| run);
    let Some(pose) = pose else {
        report(app);
        return;
    };

    let started = std::time::Instant::now();
    let rect = ctx.content_rect();
    // An invisible layer over the editor: while the intro is on, clicks skip it
    // instead of reaching the tools underneath.
    egui::Area::new(egui::Id::unique("atlas_intro")).order(egui::Order::Tooltip).fixed_pos(rect.min).interactable(true).show(ctx, |ui| {
        ui.allocate_rect(rect, egui::Sense::click_and_drag());
        let logo = app_logo(ctx, &mut app.intro.logo);
        paint(ui.painter(), rect, &pose, logo.as_ref());
    });
    if app.intro.frozen.is_none() {
        ctx.request_repaint();
    }
    let secs = started.elapsed().as_secs_f64();
    app.intro.paint_secs += secs;
    app.intro.worst_secs = app.intro.worst_secs.max(secs);
    if app.intro.frames.is_multiple_of(20) {
        report(app);
    }
}

fn report(app: &mut App) {
    let r = &mut app.intro;
    if r.frames > 0 && r.paint_secs > 0.0 && std::env::var_os("ATLAS_INTRO_STATS").is_some() {
        eprintln!("SELFTEST intro: frame {}: paint {:.1} us mean over the last 20 frames, worst {:.1} us", r.frames, r.paint_secs / 20.0 * 1e6, r.worst_secs * 1e6);
    }
    r.paint_secs = 0.0;
    r.worst_secs = 0.0;
}

/// The real logo, embedded in the binary (it is also the window icon's source).
fn app_logo(ctx: &egui::Context, slot: &mut Option<egui::TextureHandle>) -> Option<egui::TextureHandle> {
    if slot.is_none() {
        let mut img = image::load_from_memory_with_format(include_bytes!("../../../docs/logo.png"), image::ImageFormat::Png).ok()?.to_rgba8();
        // The glow of the PNG is cut square at its borders; fade it out in a
        // circle so no rectangle shows over the backdrop.
        let (w, h) = (img.width() as f32, img.height() as f32);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let d = ((x as f32 + 0.5 - w / 2.0).hypot(y as f32 + 0.5 - h / 2.0)) / w;
            let k = ((0.5 - d) / 0.2).clamp(0.0, 1.0);
            px.0[3] = (f32::from(px.0[3]) * k * k * (3.0 - 2.0 * k)).round() as u8;
        }
        let size = [img.width() as usize, img.height() as usize];
        *slot = Some(ctx.load_texture("atlas_logo", egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), egui::TextureOptions::LINEAR));
    }
    slot.clone()
}

fn paint(p: &egui::Painter, rect: egui::Rect, pose: &Pose, logo: Option<&egui::TextureHandle>) {
    let alpha = |c: Color32, a: f32| c.gamma_multiply(a.clamp(0.0, 1.0));
    let [br, bg, bb] = BACKDROP;
    p.rect_filled(rect, 0.0, Color32::from_rgb(br, bg, bb).gamma_multiply(pose.backdrop));

    let size = rect.width().min(rect.height());
    let r0 = (size * 0.2).clamp(36.0, 100.0);
    let a = pose.content;
    // The logo image has a margin around the hexagon; 2.9 r0 makes the
    // hexagon about 2 r0 tall.
    let side = r0 * 2.9 * pose.scale;
    let center = Pos2::new(rect.center().x, rect.center().y - 0.45 * r0 * pose.lift);
    let full = egui::Rect::from_center_size(center, egui::vec2(side, side));
    if let Some(tex) = logo {
        // Revealed from the top down while it fades in.
        let wipe = pose.outline;
        if wipe > 0.0 {
            let shown = egui::Rect::from_min_max(full.min, Pos2::new(full.max.x, full.min.y + side * wipe));
            let uv = egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, wipe));
            p.image(tex.id(), shown, uv, alpha(Color32::WHITE, pose.edges * a));
        }
    }

    // The name, letter by letter, sliding up a little.
    if pose.text > 0.0 {
        let name = "ATLAS 3D";
        let font = FontId::proportional((r0 * 0.4).clamp(16.0, 64.0));
        let track = r0 * 0.09;
        let letters: Vec<_> = name.chars().map(|ch| p.layout_no_wrap(ch.to_string(), font.clone(), Color32::WHITE)).collect();
        let total: f32 = letters.iter().map(|g| g.size().x).sum::<f32>() + track * (letters.len() as f32 - 1.0);
        let mut x = rect.center().x - total / 2.0;
        let y = rect.center().y + 1.3 * r0;
        for (i, g) in letters.iter().enumerate() {
            let k = intro::letter(pose.text, i, letters.len());
            let slide = (1.0 - k) * r0 * 0.18;
            let col = alpha(NAME, k * a);
            p.galley_with_override_text_color(Pos2::new(x, y - g.size().y / 2.0 + slide), g.clone(), col);
            x += g.size().x + track;
        }
    }
}
