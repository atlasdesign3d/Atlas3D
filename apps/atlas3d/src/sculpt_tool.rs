//! Sculpt mode: viewport strokes, brush ring overlay and toolbar.
//! Strokes edit the base mesh (modifiers stay unevaluated, like Blender).

use crate::actions::Act;
use crate::app::App;
use crate::camera::Eye;
use crate::tr;
use atlas_core::glam::{Vec2, Vec3};
use atlas_core::scene::ObjId;
use atlas_core::sculpt::{Brush, Dab};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke};

#[derive(Clone, Debug)]
pub struct SculptState {
    pub brush: Brush,
    /// World units.
    pub radius: f32,
    pub strength: f32,
    pub mirror_x: bool,
    pub show_mask: bool,
}

impl Default for SculptState {
    fn default() -> Self {
        Self { brush: Brush::Draw, radius: 0.5, strength: 0.5, mirror_x: false, show_mask: true }
    }
}

/// An in-progress stroke (pointer still down).
#[derive(Clone, Debug)]
pub struct SculptStroke {
    pub id: ObjId,
    pub last_world: Vec3,
    pub last_screen: Vec2,
    pub normal_world: Vec3,
}

fn v2(p: Pos2) -> Vec2 {
    Vec2::new(p.x, p.y)
}

/// Raycast the active object's base mesh: (object, hit point, face normal).
fn raycast_active(app: &App, eye: &Eye, m: Vec2) -> Option<(ObjId, Vec3, Vec3)> {
    let id = app.active()?;
    let mesh = app.scene.get(id)?.mesh()?;
    let w = app.scene.world_matrix(id);
    let inv = w.inverse();
    let (ro, rd) = eye.ray(m);
    let (t, fi) = mesh.raycast(inv.transform_point3(ro), inv.transform_vector3(rd))?;
    let f = mesh.faces.get(fi)?.clone();
    let hit = w.transform_point3(inv.transform_point3(ro) + inv.transform_vector3(rd) * t);
    let n = w.transform_vector3(mesh.face_normal(&f)).normalize_or(Vec3::Z);
    Some((id, hit, n))
}

fn dab_at(app: &mut App, id: ObjId, hit_world: Vec3, n_world: Vec3, delta_world: Vec3, invert: bool) {
    let w = app.scene.world_matrix(id);
    let inv = w.inverse();
    let s = w.to_scale_rotation_translation().2;
    let scale = ((s.x.abs() + s.y.abs() + s.z.abs()) / 3.0).max(1e-6);
    let dab = Dab {
        center: inv.transform_point3(hit_world),
        normal: inv.transform_vector3(n_world).normalize_or(Vec3::Z),
        radius: app.sculpt.radius / scale,
        strength: app.sculpt.strength,
        delta: inv.transform_vector3(delta_world),
        invert,
    };
    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
        m.sculpt_dab(app.sculpt.brush, &dab, app.sculpt.mirror_x);
    }
}

/// Navigation shared by the brush modes: middle/right drag, Alt+drag,
/// wheel and pinch. `stroke_active` stops Alt+drag from orbiting mid-stroke.
pub fn navigate(app: &mut App, ctx: &egui::Context, resp: &egui::Response, size: Vec2, stroke_active: bool) {
    let mods = ctx.input(|i| i.modifiers);
    let hovered = resp.hovered() || resp.dragged();
    let drag = resp.drag_delta();
    if resp.dragged() && drag != egui::Vec2::ZERO {
        let d = Vec2::new(drag.x, drag.y);
        if resp.dragged_by(egui::PointerButton::Middle) {
            if mods.shift {
                app.view.pan(d, size.y);
            } else if mods.ctrl || mods.command {
                app.view.zoom(1.0 + d.y * 0.01);
            } else {
                app.view.orbit(d);
            }
        } else if resp.dragged_by(egui::PointerButton::Secondary) {
            app.view.pan(d, size.y);
        } else if resp.dragged_by(egui::PointerButton::Primary) && mods.alt && !stroke_active {
            app.view.orbit(d);
        }
    }
    if hovered {
        let (scroll, zoom) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        if scroll != 0.0 {
            app.view.zoom((1.0 - scroll * 0.0015).clamp(0.5, 1.5));
        }
        if zoom != 1.0 {
            app.view.zoom(1.0 / zoom);
        }
    }
}

/// Input for sculpt mode: navigation plus strokes (the primary button sculpts,
/// even in touch mode — orbit with Alt+drag, the middle button or the gizmo).
pub fn viewport_input(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, rect: Rect, resp: &egui::Response, eye: &Eye, size: Vec2) {
    let (mods, pointer) = ctx.input(|i| (i.modifiers, i.pointer.latest_pos()));
    navigate(app, ctx, resp, size, app.sculpt_stroke.is_some());
    // --- strokes (not on the navigation gizmo, top-right)
    let nav_zone = Rect::from_min_max(Pos2::new(rect.max.x - 150.0, rect.min.y), Pos2::new(rect.max.x, rect.min.y + 340.0));
    if resp.drag_started_by(egui::PointerButton::Primary) && !mods.alt {
        if let Some(p) = ctx.input(|i| i.pointer.press_origin()) {
            if !nav_zone.contains(p) {
                if let Some((id, hit, n)) = raycast_active(app, eye, v2(p)) {
                    app.sculpt_stroke = Some(SculptStroke { id, last_world: hit, last_screen: v2(p), normal_world: n });
                    dab_at(app, id, hit, n, Vec3::ZERO, mods.shift);
                    app.label("Sculpt");
                    ctx.request_repaint();
                }
            }
        }
    }
    let mut finished = false;
    if let Some(st) = app.sculpt_stroke.clone() {
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(p) = pointer {
                let m = v2(p);
                if app.sculpt.brush == Brush::Grab {
                    let delta = eye.screen_delta_to_world(st.last_world, m - st.last_screen);
                    dab_at(app, st.id, st.last_world, st.normal_world, delta, mods.shift);
                    if let Some(s) = app.sculpt_stroke.as_mut() {
                        s.last_world += delta;
                        s.last_screen = m;
                    }
                } else if let Some((_, hit, n)) = raycast_active(app, eye, m) {
                    dab_at(app, st.id, hit, n, Vec3::ZERO, mods.shift);
                    if let Some(s) = app.sculpt_stroke.as_mut() {
                        s.last_world = hit;
                        s.last_screen = m;
                        s.normal_world = n;
                    }
                }
            }
            ctx.request_repaint();
        }
        if !ctx.input(|i| i.pointer.primary_down()) {
            finished = true;
        }
    }
    if finished {
        app.sculpt_stroke = None; // commit() runs on the next idle frame
    }
    if resp.secondary_clicked() {
        app.ui_state.ctx_menu_at = pointer;
    }
    // Brush ring follows the pointer (drawn after the GL pass, see overlay).
    app.sculpt_ring = pointer.map(|p| {
        let anchor = app.sculpt_stroke.as_ref().map(|s| s.last_world).unwrap_or(app.view.target);
        (p, app.sculpt.radius / eye.units_per_px(anchor).max(1e-6))
    });
    let _ = ui;
}

/// Brush ring cursor, drawn on top of the 3D view.
pub fn overlay(app: &App, painter: &egui::Painter) {
    if let Some((p, r)) = app.sculpt_ring {
        let col = if app.sculpt.brush == Brush::Mask { Color32::from_rgb(180, 120, 120) } else { Color32::from_rgb(255, 180, 80) };
        painter.circle_stroke(p, r.clamp(4.0, 400.0), Stroke::new(1.5, col));
        painter.circle_filled(p, 2.0, col);
    }
}

/// Toolbar contents in sculpt mode (brushes, settings, mask tools).
pub fn toolbar(app: &mut App, ui: &mut egui::Ui) {
    let labels = app.prefs.toolbar_labels;
    let big = egui::vec2(ui.available_width(), if app.prefs.touch { 40.0 } else { 30.0 });
    if labels {
        ui.label(egui::RichText::new(tr("Sculpt")).weak());
    }
    for b in Brush::ALL {
        let text = if labels { format!("✎  {}", tr(b.name())) } else { "✎".to_string() };
        if ui.add_sized(big, egui::Button::selectable(app.sculpt.brush == b, text)).on_hover_text(tr(b.tip())).clicked() {
            app.sculpt.brush = b;
        }
    }
    ui.separator();
    ui.add(egui::Slider::new(&mut app.sculpt.radius, 0.05..=5.0).logarithmic(true).text(tr("Radius")));
    ui.add(egui::Slider::new(&mut app.sculpt.strength, 0.0..=1.0).text(tr("Strength")));
    ui.checkbox(&mut app.sculpt.mirror_x, tr("Mirror X")).on_hover_text(tr("Mirror every stroke on the local X axis"));
    ui.checkbox(&mut app.sculpt.show_mask, tr("Show mask"));
    ui.separator();
    for a in [Act::MaskClear, Act::MaskInvert] {
        let en = a.enabled(app);
        let text = if labels { format!("{}  {}", a.icon(), tr(a.label())) } else { a.icon().to_string() };
        if ui.add_enabled(en, egui::Button::new(text).min_size(big)).on_hover_text(tr(a.label())).clicked() {
            a.run(app, ui.ctx());
        }
    }
    ui.add_space(6.0);
    ui.label(egui::RichText::new(tr("Sculpting needs a dense mesh: subdivide in Edit Mode first.")).weak().small());
    ui.add_space(8.0);
    let t = if labels { "«" } else { "»" };
    if ui.small_button(t).on_hover_text(tr("Show or hide button names")).clicked() {
        app.prefs.toolbar_labels = !labels;
    }
}
