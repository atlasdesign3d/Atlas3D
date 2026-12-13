//! Physics and particle effects: the commands behind the menus, the
//! properties panels, the particle simulation cache and the drawing of
//! emitters (viewport marker plus camera-facing quads, also in renders).

use crate::actions::Act;
use crate::app::App;
use crate::camera::Eye;
use crate::render::{Batch, ParticleDraw};
use crate::tr;
use atlas_core::glam::{Mat4, Vec3};
use atlas_core::particles::{self, Emitter, EmitterParams, EmitterSystem, FxPreset, ParticleTex, ParticleView, SysState, PRESET_CUSTOM, PRESET_PCF};
use atlas_core::physics::BodyKind;
use atlas_core::scene::{ObjId, ObjKind, Object};
use eframe::egui;
use std::collections::HashMap;

// ---------------------------------------------------------- simulation cache

pub struct FxEntry {
    emitter: Emitter,
    matrix: Mat4,
    fps: u32,
    t: f32,
    systems: Vec<(EmitterParams, SysState)>,
    /// Force fields it was simulated with.
    fields: String,
}

pub type FxCache = HashMap<ObjId, FxEntry>;

/// A seed that differs every time (stored in the file, so the result stays
/// deterministic afterwards).
fn fresh_seed() -> u32 {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(1);
    (n % 99998 + 1) as u32
}

// ------------------------------------------------------------------ commands

impl App {
    pub fn add_effect(&mut self, preset: FxPreset) {
        self.set_object_mode();
        let mut o = Object::new(0, preset.name(), ObjKind::Emitter(Box::new(Emitter::with_preset(preset.id(), fresh_seed(), self.frame.round() as i32))));
        o.location = self.scene.cursor;
        let id = self.scene.add(o);
        self.select_only(id);
        self.label("Add Effect");
        self.toast(tr("Effect added: move it like any object"));
    }

    /// One-click animation on every selected object, starting on this frame.
    pub fn quick_animate(&mut self, anim: atlas_core::quick_anim::QuickAnim) {
        let frame = self.frame.round();
        let mut end = frame;
        for id in self.selection.clone() {
            if let Some(o) = self.scene.get_mut(id) {
                end = end.max(atlas_core::quick_anim::apply(o, anim, frame));
            }
        }
        self.scene.frame_end = self.scene.frame_end.max(end.ceil() as i32);
        self.scene.apply_animation(self.frame);
        self.label(anim.name());
        self.toast(tr("Animation added: edit the keys in the timeline"));
    }

    /// Makes the selected objects active bodies with a ready-made material.
    pub fn physics_preset(&mut self, preset: atlas_core::quick_anim::PhysicsPreset) {
        for id in self.selection.clone() {
            if let Some(o) = self.scene.get_mut(id) {
                if o.has_surface() {
                    preset.apply(o);
                }
            }
        }
        self.label(preset.name());
        self.toast(tr("Physics set: bake it from the Animation menu"));
    }

    /// Simulate every active body from the current frame to the end and
    /// store the motion as keyframes (undoable, like everything else).
    pub fn bake_physics(&mut self) {
        self.set_object_mode();
        let start = self.frame.round() as i32;
        let end = self.scene.frame_end.max(start);
        match atlas_core::sim::bake_all(&mut self.scene, start, end) {
            Ok(b) => {
                let n = b.total();
                // Baking leaves objects at the end pose: show this frame again.
                self.scene.apply_animation(self.frame);
                self.label("Bake Physics");
                self.toast(format!("{} {n} {}", tr("Baked"), tr("objects")));
            }
            Err(e) if e.contains("too many") => self.toast(e),
            Err(_) => self.toast(tr("Nothing to bake: give an object physics Active, or make it a soft body or fluid")),
        }
    }

    #[cfg(not(target_os = "android"))]
    pub fn import_pcf_dialog(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter(tr("SFM particles"), &["pcf"]).pick_file() else {
            return;
        };
        self.import_pcf(&p);
    }

    #[cfg(target_os = "android")]
    pub fn import_pcf_dialog(&mut self) {
        crate::file_dialog::request_import_pcf(self);
    }

    pub fn import_pcf(&mut self, path: &std::path::Path) {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("pcf").to_string();
        match atlas_core::io::pcf::load_path(path) {
            Ok((list, groups)) => {
                self.set_object_mode();
                self.selection.clear();
                let mut first = None;
                let mut n = 0;
                let mut off = 0.0;
                for g in &groups {
                    let systems: Vec<EmitterSystem> =
                        g.indices.iter().map(|&i| EmitterSystem { name: list[i].name.clone(), params: list[i].to_params() }).collect();
                    if systems.is_empty() {
                        continue;
                    }
                    let mut name = if g.name.trim().trim_matches('_').is_empty() { stem.clone() } else { g.name.trim().trim_matches('_').to_string() };
                    if name.len() > 40 {
                        name.truncate(40);
                    }
                    let mut e = Emitter::with_preset(PRESET_PCF, fresh_seed(), self.frame.round() as i32);
                    e.systems = systems;
                    let mut o = Object::new(0, name, ObjKind::Emitter(Box::new(e)));
                    o.location = self.scene.cursor + Vec3::new(off, 0.0, 1.0);
                    let id = self.scene.add(o);
                    self.selection.push(id);
                    if first.is_none() {
                        first = Some(id);
                    }
                    n += self.scene.get(id).map(|o| match &o.kind {
                        ObjKind::Emitter(e) => e.systems.len(),
                        _ => 0,
                    }).unwrap_or(0);
                    off += 1.5;
                }
                if first.is_none() {
                    self.toast(tr("This .pcf emits no particles"));
                    return;
                }
                self.select_only(first.unwrap());
                self.label("Import");
                self.frame_selected();
                self.toast(format!("{}: {} ({} {})", tr("SFM particles imported"), groups.len(), n, tr("systems")));
            }
            Err(e) => self.toast(format!("{}: {e}", tr("Could not import"))),
        }
    }

    /// Simulate (or continue, when the cache matches) every system of an
    /// emitter up to the current frame, and evaluate the live particles.
    /// Moving the emitter re-simulates from scratch with the new transform,
    /// so scrubbing always shows the same particles.
    pub fn fx_views(&mut self, id: ObjId) -> Vec<(EmitterParams, Vec<ParticleView>)> {
        self.fx_cache.retain(|cid, _| self.scene.get(*cid).is_some());
        let fps = self.scene.fps.max(1);
        let t = self.frame / fps as f32;
        let Some(o) = self.scene.get(id).cloned() else { return Vec::new() };
        let ObjKind::Emitter(e) = &o.kind else { return Vec::new() };
        let matrix = self.scene.world_matrix(id);
        let size_k = particles::uniform_scale(matrix);
        let systems = particles::resolve_systems(e);
        let fields = atlas_core::forces::sources(&self.scene);
        let fkey = if fields.is_empty() { String::new() } else { format!("{fields:?}") };
        let entry = self.fx_cache.entry(id).or_insert_with(|| FxEntry { emitter: Emitter::default(), matrix: Mat4::ZERO, fps: 0, t: -1.0, systems: Vec::new(), fields: String::new() });
        let cached = entry.emitter == **e && entry.matrix == matrix && entry.fps == fps && entry.systems.len() == systems.len() && entry.fields == fkey;
        if !(cached && entry.t <= t && t - entry.t < 10.0) {
            entry.emitter = (**e).clone();
            entry.matrix = matrix;
            entry.fps = fps;
            entry.fields = fkey;
            entry.systems = systems
                .iter()
                .map(|(_, p)| {
                    let lt = e.local_time(t, fps as f32, p.one_shot);
                    (p.clone(), particles::state_at_fields(p, e.seed, matrix, size_k, lt, &fields))
                })
                .collect();
            entry.t = t;
        } else if t > entry.t {
            for ((_, p), (_, s)) in systems.iter().zip(entry.systems.iter_mut()) {
                let lt = e.local_time(t, fps as f32, p.one_shot);
                if lt > e.local_time(entry.t, fps as f32, p.one_shot) {
                    particles::step_to_fields(s, p, e.seed, matrix, size_k, lt, &fields);
                }
            }
            entry.t = t;
        }
        entry.systems.iter().map(|(p, s)| (p.clone(), s.live.iter().map(|l| particles::view(l, p, matrix, size_k)).collect())).collect()
    }
}

// ------------------------------------------------------------------ drawing

/// Where one emitter draws: the viewport marker lines plus the particle
/// quads (the marker is viewport-only; the quads go to renders too).
pub struct EmitterDraw<'a> {
    pub w: &'a Mat4,
    pub eye: &'a Eye,
    pub for_render: bool,
    pub selected: u8,
    pub extras: &'a mut Batch,
    pub particles: &'a mut Vec<ParticleDraw>,
}

/// Viewport marker plus particle quads for one emitter.
pub fn draw_emitter(app: &mut App, id: ObjId, d: EmitterDraw) {
    if !d.for_render {
        let c = d.w.w_axis.truncate();
        let col = if d.selected > 0 { [1.0, 0.55, 0.1, 1.0] } else { [1.0, 0.75, 0.3, 1.0] };
        for a in Vec3::AXES {
            d.extras.line(c - a * 0.35, c + a * 0.35, col);
        }
    }
    let opacity = app.scene.get(id).map_or(1.0, |o| o.opacity.clamp(0.0, 1.0));
    let mut views = app.fx_views(id);
    for (_, list) in &mut views { for v in list { v.color[3] *= opacity; } }
    if views.is_empty() {
        return;
    }
    let (right, up, fwd) = (d.eye.right(), d.eye.up(), d.eye.forward());
    let mut alpha: Vec<(f32, ParticleView)> = Vec::new();
    let mut add: Vec<ParticleView> = Vec::new();
    for (_, list) in &views {
        for v in list {
            if v.size <= 0.0 || v.color[3] <= 0.004 {
                continue;
            }
            if v.additive {
                add.push(v.clone());
            } else {
                alpha.push(((v.pos - d.eye.pos).dot(fwd), v.clone()));
            }
        }
    }
    // Far first, so transparent particles blend in order.
    alpha.sort_by(|a, b| b.0.total_cmp(&a.0));
    if !alpha.is_empty() {
        let list: Vec<ParticleView> = alpha.into_iter().map(|(_, v)| v).collect();
        d.particles.push(ParticleDraw { data: quads(&list, right, up, fwd), additive: false, keep: false });
    }
    if !add.is_empty() {
        d.particles.push(ParticleDraw { data: quads(&add, right, up, fwd), additive: true, keep: false });
    }
}

/// Expand particles into camera-facing quads (two triangles each). Streaks
/// align with the velocity; the rest face the camera, spun by `rot`.
fn quads(list: &[ParticleView], right: Vec3, up: Vec3, fwd: Vec3) -> Vec<f32> {
    let mut data = Vec::with_capacity(list.len() * 60);
    for v in list {
        let h = v.size * 0.5;
        let (r_axis, u_axis, hw, hl) = if v.stretch > 0.0 && v.vel.length() > 0.3 {
            let vd = v.vel.normalize();
            let side = vd.cross(fwd).normalize_or(right);
            (side, vd, h * 0.35, h * (1.0 + v.stretch))
        } else {
            let (s, c) = v.rot.sin_cos();
            (right * c + up * s, up * c - right * s, h, h)
        };
        let tex = v.tex.shader_id();
        let c = v.color;
        let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        let uvs = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        let quad: Vec<Vec3> = corners.iter().map(|(a, b)| v.pos + r_axis * (a * hw) + u_axis * (b * hl)).collect();
        for i in [0, 1, 2, 0, 2, 3] {
            data.extend_from_slice(&[quad[i].x, quad[i].y, quad[i].z, c[0], c[1], c[2], c[3], uvs[i].0, uvs[i].1, tex]);
        }
    }
    data
}

// ------------------------------------------------------------ emitter panel

/// Data tab for emitter objects: preset, amount, seed, custom parameters.
pub fn emitter_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use crate::ui::icons::Icon;
    use crate::ui::primitives::secondary_button;
    use crate::ui::scrub::elastic_scrub;
    use crate::ui::tokens::{self, space};
    let t = tokens::of(ui);
    let Some(o) = app.scene.get(id).cloned() else { return };
    let ObjKind::Emitter(e) = &o.kind else { return };
    let mut fx = (**e).clone();
    ui.label(egui::RichText::new(tr("Effect")).font(tokens::font_semibold(tokens::type_scale::TITLE)).color(t.ink_primary));
    ui.label(egui::RichText::new(tr(particles::preset_name(&fx.preset))).color(t.ink_muted).small());
    ui.add_space(space::XS);
    ui.label(egui::RichText::new(tr("Style")).color(t.ink_secondary));
    ui.horizontal_wrapped(|ui| {
        for p in FxPreset::MENU {
            if ui.selectable_label(fx.preset == p.id(), tr(p.name())).clicked() {
                fx.preset = p.id().to_string();
            }
        }
        if ui.selectable_label(fx.preset == PRESET_CUSTOM, tr("Custom")).on_hover_text(tr("Your own settings below")).clicked() {
            // Custom starts from what you see now.
            if let Some((_, params)) = particles::resolve_systems(&fx).into_iter().next() {
                fx.custom = params;
            }
            fx.preset = PRESET_CUSTOM.to_string();
        }
        if !fx.systems.is_empty() && ui.selectable_label(fx.preset == PRESET_PCF, tr("SFM (.pcf)")).clicked() {
            fx.preset = PRESET_PCF.to_string();
        }
    });
    ui.add_space(space::XS);
    elastic_scrub(ui, ("fx_amount", id), tr("Amount"), &mut fx.amount, 0.05, 4.0, 0.05, "", false);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr("Seed")).color(t.ink_secondary));
        ui.add(egui::DragValue::new(&mut fx.seed).update_while_editing(false).range(1..=99999));
        if secondary_button(ui, Some(Icon::Reset), tr("New variation"), egui::Vec2::ZERO)
            .on_hover_text(tr("Another random look"))
            .clicked()
        {
            fx.seed = fresh_seed();
        }
    });
    let one_shot = fx.preset == "explosion"
        || (fx.preset == PRESET_CUSTOM && fx.custom.one_shot)
        || (fx.preset == PRESET_PCF && fx.systems.iter().any(|s| s.params.one_shot));
    if one_shot {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(tr("Start frame")).color(t.ink_secondary));
            ui.add(egui::DragValue::new(&mut fx.start_frame).update_while_editing(false));
            if secondary_button(ui, Some(Icon::Diamond), tr("Start here"), egui::Vec2::ZERO)
                .on_hover_text(tr("Start on the current frame"))
                .clicked()
            {
                fx.start_frame = app.frame.round() as i32;
            }
        });
    }
    if fx.preset == PRESET_PCF {
        ui.add_space(space::XS);
        ui.label(egui::RichText::new(tr("SFM systems")).color(t.ink_secondary));
        ui.label(egui::RichText::new(fx.systems.iter().map(|s| s.name.clone()).collect::<Vec<_>>().join(", ")).color(t.ink_muted).small());
    }
    if fx.preset == PRESET_CUSTOM {
        ui.add_space(space::XS);
        custom_params(ui, id, &mut fx.custom);
        if secondary_button(ui, Some(Icon::Reset), tr("Reset"), egui::Vec2::ZERO).clicked() {
            fx.custom = EmitterParams::default();
        }
    }
    ui.add_space(space::XS);
    ui.label(egui::RichText::new(tr("Move, rotate and scale it like any object; what you see scrubbing is what renders.")).color(t.ink_muted).small());
    if fx != **e {
        if let Some(t_obj) = app.scene.get_mut(id) {
            t_obj.kind = ObjKind::Emitter(Box::new(fx));
        }
        app.label("Effect");
    }
}

/// The particle creator: every parameter of a custom emitter.
fn custom_params(ui: &mut egui::Ui, id: ObjId, p: &mut EmitterParams) {
    use crate::ui::primitives::toggle_row;
    use crate::ui::scrub::{elastic_scrub, elastic_scrub_u32};
    use crate::ui::tokens;
    let t = tokens::of(ui);
    ui.label(egui::RichText::new(tr("Custom emitter")).color(t.ink_primary));
    elastic_scrub(ui, ("fx_rate", id), tr("Rate (per second)"), &mut p.rate, 0.0, 500.0, 1.0, "", false);
    elastic_scrub_u32(ui, ("fx_maxp", id), tr("Max particles"), &mut p.max_particles, 50, 8000, "");
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr("Lifetime")).color(t.ink_secondary));
        ui.add(egui::DragValue::new(&mut p.life_min).update_while_editing(false).speed(0.05).range(0.05..=30.0).suffix(" s"));
        ui.label("-");
        ui.add(egui::DragValue::new(&mut p.life_max).update_while_editing(false).speed(0.05).range(0.05..=30.0).suffix(" s"));
    });
    p.life_min = p.life_min.min(p.life_max);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr("Speed")).color(t.ink_secondary));
        ui.add(egui::DragValue::new(&mut p.speed_min).update_while_editing(false).speed(0.05).range(0.0..=60.0).suffix(" m/s"));
        ui.label("-");
        ui.add(egui::DragValue::new(&mut p.speed_max).update_while_editing(false).speed(0.05).range(0.0..=60.0).suffix(" m/s"));
    });
    p.speed_min = p.speed_min.min(p.speed_max);
    elastic_scrub(ui, ("fx_spread", id), tr("Spread"), &mut p.spread_deg, 0.0, 180.0, 1.0, " deg", false);
    elastic_scrub(ui, ("fx_grav", id), tr("Gravity"), &mut p.gravity.z, -30.0, 30.0, 0.1, "", false);
    elastic_scrub(ui, ("fx_drag", id), tr("Drag"), &mut p.drag, 0.0, 5.0, 0.05, "", false);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr("Size")).color(t.ink_secondary));
        ui.add(egui::DragValue::new(&mut p.size_min).update_while_editing(false).speed(0.005).range(0.005..=5.0).suffix(" m"));
        ui.label("-");
        ui.add(egui::DragValue::new(&mut p.size_max).update_while_editing(false).speed(0.005).range(0.005..=5.0).suffix(" m"));
    });
    p.size_min = p.size_min.min(p.size_max);
    elastic_scrub(ui, ("fx_grow", id), tr("Grow (end size x)"), &mut p.size_end, 0.0, 4.0, 0.05, "", false);
    let mut colors_touched = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr("Start color")).color(t.ink_secondary));
        colors_touched |= ui.color_edit_button_rgba_unmultiplied(&mut p.color1).changed();
    });
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr("End color")).color(t.ink_secondary));
        colors_touched |= ui.color_edit_button_rgba_unmultiplied(&mut p.color2).changed();
    });
    if colors_touched {
        // Custom colors drift over life (start -> end).
        p.has_color_fade = true;
        p.color_fade = p.color2;
        p.fade_start = 0.0;
        p.fade_end = 1.0;
    }
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr("Fade in/out")).color(t.ink_secondary));
        ui.add(egui::DragValue::new(&mut p.fade_in).update_while_editing(false).speed(0.01).range(0.0..=1.0));
        ui.add(egui::DragValue::new(&mut p.fade_out).update_while_editing(false).speed(0.01).range(0.0..=1.0));
    });
    if p.fade_in + p.fade_out > 1.0 {
        let k = 1.0 / (p.fade_in + p.fade_out);
        p.fade_in *= k;
        p.fade_out *= k;
    }
    let mut radius = match p.shape {
        particles::EmitShape::Sphere { max_r, .. } => max_r,
        _ => 0.0,
    };
    if elastic_scrub(ui, ("fx_spawn_r", id), tr("Spawn radius"), &mut radius, 0.0, 3.0, 0.05, " m", false).changed() {
        p.shape = if radius > 0.001 {
            particles::EmitShape::Sphere { min_r: 0.0, max_r: radius }
        } else {
            particles::EmitShape::Point
        };
    }
    elastic_scrub(ui, ("fx_stretch", id), tr("Stretch along motion"), &mut p.stretch, 0.0, 6.0, 0.1, "", false);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr("Burst")).color(t.ink_secondary));
        ui.add(egui::DragValue::new(&mut p.burst).update_while_editing(false).range(0..=2000));
        ui.checkbox(&mut p.one_shot, tr("One shot"));
    });
    ui.label(egui::RichText::new(tr("Sprite")).color(t.ink_secondary));
    ui.horizontal_wrapped(|ui| {
        for tx in ParticleTex::ALL {
            ui.selectable_value(&mut p.tex, tx, tr(tx.name()));
        }
    });
    toggle_row(ui, tr("Glow (additive)"), &mut p.additive);
}

// ------------------------------------------------------------ physics panels

/// Per-object physics section, shown inside the Object Physics & Simulation disclosure.
pub fn physics_props(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use crate::ui::scrub::elastic_scrub;
    use crate::ui::tokens;
    let t = tokens::of(ui);
    let Some(o) = app.scene.get(id).cloned() else { return };
    if !o.has_surface() {
        return;
    }
    ui.label(egui::RichText::new(tr("Physics")).color(t.ink_primary));
    let mut kind = o.physics;
    ui.horizontal(|ui| {
        for k in BodyKind::ALL {
            let tip = match k {
                BodyKind::None => tr("The simulation ignores it"),
                BodyKind::Active => tr("Falls and collides; bake it to keyframes"),
                BodyKind::Passive => tr("Stays fixed, but others collide with it"),
            };
            if ui.selectable_label(kind == k, tr(k.name())).on_hover_text(tip).clicked() {
                kind = k;
            }
        }
    });
    let mut mass = o.mass;
    let mut bounce = o.bounciness;
    let mut friction = o.friction;
    if kind == BodyKind::Active {
        elastic_scrub(ui, ("phys_mass", id), tr("Mass"), &mut mass, 0.1, 100.0, 0.1, " kg", false);
    }
    if kind != BodyKind::None {
        elastic_scrub(ui, ("phys_bounce", id), tr("Bounciness"), &mut bounce, 0.0, 1.0, 0.02, "", false);
        elastic_scrub(ui, ("phys_fric", id), tr("Friction"), &mut friction, 0.0, 2.0, 0.05, "", false);
    }
    ui.menu_button(tr("Physics Presets"), |ui| {
        for p in atlas_core::quick_anim::PhysicsPreset::ALL {
            if ui.button(tr(p.name())).clicked() {
                Act::PhysicsPreset(p).run(app, ui.ctx());
                ui.close();
            }
        }
    });
    if kind == BodyKind::Active {
        handoff_ui(app, ui, id, &o);
    }
    ui.label(egui::RichText::new(tr("Gravity lives in the Scene tab; baking is under Animation.")).color(t.ink_muted).small());
    if kind != o.physics || mass != o.mass || bounce != o.bounciness || friction != o.friction {
        if let Some(t_obj) = app.scene.get_mut(id) {
            t_obj.physics = kind;
            t_obj.mass = mass;
            t_obj.bounciness = bounce;
            t_obj.friction = friction;
        }
        app.label("Physics");
    }
}

/// Keys -> physics -> keys: frames where the body's own keys hand over to
/// the simulation and back.
fn handoff_ui(app: &mut App, ui: &mut egui::Ui, id: ObjId, o: &atlas_core::scene::Object) {
    let mut h = o.handoff;
    ui.label(egui::RichText::new(tr("Keys and physics")).color(crate::ui::tokens::of(ui).ink_secondary));
    for (label, tip, value) in [
        (tr("Physics starts at frame"), tr("Before this frame the object follows its keys; then physics takes over and keeps its speed"), &mut h.release),
        (tr("Keys take over at frame"), tr("Physics stops here and the keys after this frame play again"), &mut h.resume),
    ] {
        ui.horizontal_wrapped(|ui| {
            let mut on = value.is_some();
            if ui.checkbox(&mut on, label).on_hover_text(tip).changed() {
                *value = on.then_some(app.frame.round());
            }
            if let Some(f) = value {
                ui.add(egui::DragValue::new(f).update_while_editing(false).speed(0.5));
                if ui.small_button(tr("Now")).clicked() {
                    *f = app.frame.round();
                }
            }
        });
    }
    if h != o.handoff {
        if let Some(t_obj) = app.scene.get_mut(id) {
            t_obj.handoff = h;
        }
        app.label("Physics");
    }
}

/// Scene-level physics: gravity, ground plane and the bake button.
pub fn gravity_props(app: &mut App, ui: &mut egui::Ui) {
    use crate::ui::primitives::{hairline_sep, secondary_button, toggle_row};
    use crate::ui::scrub::elastic_scrub;
    use crate::ui::tokens::{self, space};
    let t = tokens::of(ui);
    hairline_sep(ui);
    ui.label(egui::RichText::new(tr("Physics and gravity")).font(tokens::font_semibold(tokens::type_scale::TITLE)).color(t.ink_primary));
    ui.label(egui::RichText::new(tr("Mark objects Active or Passive in their Physics section, then bake.")).color(t.ink_muted).small());
    let mut g = app.scene.gravity;
    let strength = g.length();
    ui.horizontal_wrapped(|ui| {
        let dirs: [(&str, Vec3); 7] = [
            ("Down", Vec3::NEG_Z),
            ("Up", Vec3::Z),
            ("-X", Vec3::NEG_X),
            ("+X", Vec3::X),
            ("-Y", Vec3::NEG_Y),
            ("+Y", Vec3::Y),
            ("None", Vec3::ZERO),
        ];
        for (name, d) in dirs {
            let on = if d == Vec3::ZERO { strength <= 0.001 } else { strength > 0.001 && g.normalize_or_zero().distance(d) < 0.01 };
            let label = if name == "-X" || name == "+X" || name == "-Y" || name == "+Y" { name.to_string() } else { tr(name).to_string() };
            if ui.selectable_label(on, label).clicked() {
                g = if d == Vec3::ZERO { Vec3::ZERO } else { d * if strength > 0.001 { strength } else { 9.81 } };
            }
        }
    });
    let mut s = strength;
    if elastic_scrub(ui, "scene_grav_str", tr("Gravity strength"), &mut s, 0.0, 30.0, 0.1, "", false).changed() && s > 0.001 {
        g = if strength > 0.001 { g.normalize() * s } else { Vec3::NEG_Z * s };
    }
    let mut ground = app.scene.physics_ground;
    toggle_row(ui, tr("Ground plane (z = 0)"), &mut ground).on_hover_text(tr("Bodies collide with the floor"));
    if g != app.scene.gravity || ground != app.scene.physics_ground {
        app.scene.gravity = g;
        app.scene.physics_ground = ground;
        app.label("Scene Settings");
    }
    ui.add_space(space::XS);
    ui.add_enabled_ui(app.scene.has_bakeable(), |ui| {
        if secondary_button(ui, None, tr("Bake Physics to Keyframes"), egui::Vec2::ZERO)
            .on_hover_text(tr("Simulate from this frame to the end; undo removes it"))
            .clicked()
        {
            app.bake_physics();
        }
    });
    if app.scene.objects.iter().any(|o| o.sim.cache.is_some()) {
        crate::panels::act_button(ui, app, Act::ClearSimCache, false);
    }
}
