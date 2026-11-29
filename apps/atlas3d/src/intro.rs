//! Start-up animation: the real ATLAS 3D logo, as vectors (`docs/logo.svg`
//! turned into triangle meshes by `scripts/gen-logo-mesh.py`): the ring and
//! the shapes inside pop in one by one over a violet face, the name slides in
//! and the editor fades in underneath. Painted with egui's painter (no video); the timeline is `atlas_core::intro`, a pure function of
//! the time. The editor is already built and drawn under it, so the intro
//! delays nothing. Click, tap or any key skips it.
//!
//! Self-check: with `ATLAS_SHOT` the intro is off unless `ATLAS_INTRO_T=<seconds>`
//! is set, which freezes it at that instant (`ATLAS_INTRO_MODE=short` for the
//! short version). `ATLAS_INTRO_STATS=1` prints the painting cost.

use crate::app::{App, Prefs};
use atlas_core::intro::{self, Intro, Mode, Pose};
use crate::logo_mesh::{INDICES, PIECES, VERTS};
use eframe::egui::{self, Color32, FontId, Pos2, Shape};

const BACKDROP: [u8; 3] = [13, 7, 19];
const INK: Color32 = Color32::from_rgb(8, 4, 14);
const GLOW: Color32 = Color32::from_rgb(170, 70, 255);
const FACE_TOP: Color32 = Color32::from_rgb(214, 110, 255);
const FACE_BOTTOM: Color32 = Color32::from_rgb(150, 62, 240);
const NAME: Color32 = Color32::from_rgb(236, 220, 252);

/// Where the animation is: planned, running, or done.
pub struct Runner {
    plan: Option<Mode>,
    run: Option<Intro>,
    /// Frozen instant for self-checks.
    frozen: Option<f32>,
    slow_frames: u8,
    frames: u32,
    paint_secs: f64,
    worst_secs: f64,
}

impl Runner {
    pub fn new(prefs: &Prefs) -> Self {
        let toaster = prefs.quality == Some(atlas_core::perf::Profile::Toaster);
        let mut r = Runner { plan: intro::plan(prefs.show_intro, toaster), run: None, frozen: None, slow_frames: 0, frames: 0, paint_secs: 0.0, worst_secs: 0.0 };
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
        paint(ui.painter(), rect, &pose);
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

/// One piece of the logo mesh, scaled about its centroid, as an egui mesh.
fn piece(k: usize, scale: f32, center: Pos2, half: f32, color: impl Fn(Pos2) -> Color32) -> Shape {
    let (first, count, mx, my) = PIECES[k];
    let at = |v: [f32; 2]| Pos2::new(center.x + (mx + (v[0] - mx) * scale) * half, center.y + (my + (v[1] - my) * scale) * half);
    let mut mesh = egui::Mesh::default();
    for &i in &INDICES[first as usize..(first + count) as usize] {
        let p = at(VERTS[i as usize]);
        mesh.colored_vertex(p, color(p));
    }
    // Vertices are repeated per triangle corner; indices are just 0, 1, 2…
    mesh.indices = (0..mesh.vertices.len() as u32).collect();
    Shape::mesh(mesh)
}

fn paint(p: &egui::Painter, rect: egui::Rect, pose: &Pose) {
    let alpha = |c: Color32, a: f32| c.gamma_multiply(a.clamp(0.0, 1.0));
    let [br, bg, bb] = BACKDROP;
    p.rect_filled(rect, 0.0, Color32::from_rgb(br, bg, bb).gamma_multiply(pose.backdrop));

    let size = rect.width().min(rect.height());
    let r0 = (size * 0.2).clamp(36.0, 150.0);
    let a = pose.content;
    let half = r0 * pose.scale; // half the hexagon's height
    let center = Pos2::new(rect.center().x, rect.center().y - 0.45 * r0 * pose.lift);

    // Soft violet glow: a disc that fades to nothing at its edge.
    if pose.fill > 0.0 {
        let mut glow = egui::Mesh::default();
        let n = 48;
        glow.colored_vertex(center, alpha(GLOW, 0.55 * pose.fill * a));
        for i in 0..=n {
            let t = i as f32 / n as f32 * std::f32::consts::TAU;
            glow.colored_vertex(center + egui::vec2(t.cos(), t.sin()) * half * 1.7, Color32::TRANSPARENT);
        }
        for i in 1..=n {
            glow.add_triangle(0, i, i + 1);
        }
        p.add(Shape::mesh(glow));
        // The black base of the logo (the gaps between the violet shapes).
        p.add(piece(0, 0.9 + 0.1 * pose.fill, center, half, |_| alpha(INK, pose.fill * a)));
    }
    // The violet ring, then the shapes inside popping in one after another;
    // all share a vertical gradient (lighter on top), as in the logo.
    let (top, bottom) = (center.y - half, center.y + half);
    let violet = |k: f32| move |q: Pos2| alpha(mix(FACE_TOP, FACE_BOTTOM, (q.y - top) / (bottom - top)), k);
    if pose.ring > 0.0 {
        p.add(piece(1, 0.94 + 0.06 * pose.ring, center, half, violet(pose.ring * a)));
    }
    for (k, &part) in pose.parts.iter().enumerate() {
        if part > 0.0 {
            p.add(piece(2 + k, 0.6 + 0.4 * part, center, half, violet(part * a)));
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

fn mix(a: Color32, b: Color32, k: f32) -> Color32 {
    let k = k.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * k).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}
