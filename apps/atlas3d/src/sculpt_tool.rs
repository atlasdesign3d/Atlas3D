//! Sculpt mode: viewport strokes, brush ring overlay and toolbar.
//! Strokes edit the base mesh (modifiers stay unevaluated, like Blender).

use crate::actions::Act;
use crate::app::App;
use crate::camera::Eye;
use crate::tr;
use atlas_core::glam::{Vec2, Vec3};
use atlas_core::scene::ObjId;
use atlas_core::sculpt::{Brush, Dab, Falloff};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke};

#[derive(Clone, Debug)]
pub struct SculptState {
    pub brush: Brush,
    /// World units.
    pub radius: f32,
    pub strength: f32,
    pub mirror_x: bool,
    pub mirror_y: bool,
    pub mirror_z: bool,
    pub falloff: Falloff,
    pub voxel: f32,
    pub dynamic: bool,
    pub adjust: Option<(bool, f32, f32)>,
    pub show_mask: bool,
    /// Tactile carve/invert toggle (combined with Shift via XOR).
    pub invert: bool,
}

impl Default for SculptState {
    fn default() -> Self {
        Self { brush: Brush::Draw, radius: 0.5, strength: 0.5, mirror_x: false, mirror_y: false, mirror_z: false, falloff: Falloff::Smooth, voxel: 0.15, dynamic: false, adjust: None, show_mask: true, invert: false }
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
    let s = w.to_scale_rotation_translation().0;
    let scale = ((s.x.abs() + s.y.abs() + s.z.abs()) / 3.0).max(1e-6);
    let dab = Dab {
        center: inv.transform_point3(hit_world),
        normal: inv.transform_vector3(n_world).normalize_or(Vec3::Z),
        radius: app.sculpt.radius / scale,
        strength: app.sculpt.strength,
        delta: inv.transform_vector3(delta_world),
        invert,
    };
    let dynamic = app.sculpt.dynamic && app.scene.get(id).is_some_and(|o| o.multires.levels.is_empty());
    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
        let axes = [app.sculpt.mirror_x, app.sculpt.mirror_y, app.sculpt.mirror_z];
        if dynamic {
            let centers: Vec<Vec3> = (0..8).filter(|bits| (0..3).all(|a| bits & (1<<a) == 0 || axes[a]))
                .map(|bits| dab.center * Vec3::new(if bits&1 == 0 {1.0} else {-1.0}, if bits&2 == 0 {1.0} else {-1.0}, if bits&4 == 0 {1.0} else {-1.0})).collect();
            m.sculpt_refine(&centers, dab.radius, app.sculpt.voxel);
        }
        m.sculpt_dab_axes(app.sculpt.brush, &dab, axes, app.sculpt.falloff);
    }
}

/// Navigation shared by the brush modes: middle/right drag, Alt+drag,
/// wheel and pinch. `stroke_active` stops Alt+drag from orbiting mid-stroke.
pub fn navigate(app: &mut App, ctx: &egui::Context, resp: &egui::Response, size: Vec2, stroke_active: bool) {
    let mods = ctx.input(|i| i.modifiers);
    let hovered = resp.hovered() || resp.dragged();
    if let Some((strength, start_x, original)) = app.sculpt.adjust {
        let x = ctx.input(|i| i.pointer.latest_pos()).map_or(start_x, |p| p.x);
        let value = if strength { (original+(x-start_x)*0.005).clamp(0.0,1.0) } else { (original*((x-start_x)*0.01).exp()).clamp(0.01,10.0) };
        if strength { app.sculpt.strength = value; } else { app.sculpt.radius = value; }
        let cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.pointer.secondary_clicked());
        if cancel {
            if strength { app.sculpt.strength = original; } else { app.sculpt.radius = original; }
        }
        if cancel || ctx.input(|i| i.pointer.primary_clicked() || i.key_pressed(egui::Key::Enter)) { app.sculpt.adjust = None; }
        return;
    }
    // --- navigation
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
/// even in touch mode; drag the background to orbit on touch screens).
pub fn viewport_input(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, rect: Rect, resp: &egui::Response, eye: &Eye, size: Vec2) {
    let (mods, pointer) = ctx.input(|i| (i.modifiers, i.pointer.latest_pos()));
    // Decide ownership at the press origin, so a background orbit cannot
    // turn into a brush stroke when the finger crosses the model.
    let orbit_id = resp.id.with("sculpt_background_orbit");
    if resp.drag_started_by(egui::PointerButton::Primary) {
        let background = app.prefs.touch && ctx.input(|i| i.pointer.press_origin())
            .is_some_and(|p| raycast_active(app, eye, v2(p)).is_none());
        ctx.data_mut(|d| d.insert_temp(orbit_id, background));
    }
    let background_orbit = ctx.data(|d| d.get_temp::<bool>(orbit_id)).unwrap_or(false);
    if !ctx.input(|i| i.pointer.primary_down()) {
        ctx.data_mut(|d| d.remove::<bool>(orbit_id));
    }
    navigate(app, ctx, resp, size, app.sculpt_stroke.is_some());
    if background_orbit && !mods.alt && resp.dragged_by(egui::PointerButton::Primary) {
        crate::viewport::leave_camera_view(app);
        let d = resp.drag_delta();
        app.view.orbit(Vec2::new(d.x, d.y));
    }
    // --- strokes (not on the real navigation gizmo screen rect)
    let _ = rect;
    let nav_zone = ctx
        .data(|d| d.get_temp::<Rect>(egui::Id::unique("atlas_nav_gizmo_rect")))
        .map(|r| r.expand(8.0))
        .unwrap_or(Rect::NOTHING);
    let invert = mods.shift ^ app.sculpt.invert;
    if resp.drag_started_by(egui::PointerButton::Primary) && !mods.alt {
        if let Some(p) = ctx.input(|i| i.pointer.press_origin()) {
            if !nav_zone.contains(p) {
                if let Some((id, hit, n)) = raycast_active(app, eye, v2(p)) {
                    app.sculpt_stroke = Some(SculptStroke { id, last_world: hit, last_screen: v2(p), normal_world: n });
                    dab_at(app, id, hit, n, Vec3::ZERO, invert);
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
                if matches!(app.sculpt.brush, Brush::Grab | Brush::SnakeHook) {
                    let delta = eye.screen_delta_to_world(st.last_world, m - st.last_screen);
                    dab_at(app, st.id, st.last_world, st.normal_world, delta, invert);
                    if let Some(s) = app.sculpt_stroke.as_mut() {
                        s.last_world += delta;
                        s.last_screen = m;
                    }
                } else if let Some((_, hit, n)) = raycast_active(app, eye, m) {
                    dab_at(app, st.id, hit, n, Vec3::ZERO, invert);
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

/// Clean vector-icon sculpt settings popover (used by Desktop and Mobile sculpt popovers).
pub fn toolbar_settings(app: &mut App, ui: &mut egui::Ui) {
    use crate::ui::icons::Icon;
    use crate::ui::primitives::{hairline_sep, menu_row, secondary_button, toggle_row};
    use crate::ui::scrub::elastic_scrub;
    use crate::ui::tokens::{self, space, type_scale};

    let t = tokens::of(ui);
    let row_h = tokens::row_height(ui);
    let full = egui::vec2(ui.available_width().max(120.0), row_h);

    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
    elastic_scrub(ui, "sculpt_radius", tr("Radius"), &mut app.sculpt.radius, 0.05, 5.0, 0.05, " m", false);
    elastic_scrub(ui, "sculpt_strength", tr("Strength"), &mut app.sculpt.strength, 0.0, 1.0, 0.02, "", false);
    let carve_row = toggle_row(ui, tr("Carve"), &mut app.sculpt.invert);
    if !crate::ui::shell::is_touch_ui(ui.ctx()) {
        carve_row.on_hover_text(tr("Invert brush stroke to carve inward (same as holding Shift)"));
    }
    toggle_row(ui, tr("Mirror X"), &mut app.sculpt.mirror_x)
        .on_hover_text(tr("Mirror every stroke on the local X axis"));
    toggle_row(ui, tr("Mirror Y"), &mut app.sculpt.mirror_y);
    toggle_row(ui, tr("Mirror Z"), &mut app.sculpt.mirror_z);

    ui.add_space(space::XS);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr("Falloff")).color(t.ink_secondary));
        let w = (ui.available_width() - space::XS).max(100.0);
        egui::ComboBox::from_id_salt("falloff")
            .width(w)
            .selected_text(tr(curve_name(app.sculpt.falloff)))
            .show_ui(ui, |ui| {
                for curve in [Falloff::Smooth, Falloff::Linear, Falloff::Sharp, Falloff::Constant] {
                    ui.selectable_value(&mut app.sculpt.falloff, curve, tr(curve_name(curve)));
                }
            });
    });
    toggle_row(ui, tr("Show mask"), &mut app.sculpt.show_mask);

    hairline_sep(ui);
    elastic_scrub(ui, "sculpt_voxel", tr("Voxel size"), &mut app.sculpt.voxel, 0.02, 1.0, 0.01, " m", false);
    for a in [
        Act::SculptRemesh,
        Act::SculptDynamic,
        Act::MultiresAdd,
        Act::MultiresLower,
        Act::MultiresHigher,
        Act::SculptRadius,
        Act::SculptStrength,
    ] {
        let en = a.enabled(app);
        let r = ui.add_enabled_ui(en, |ui| secondary_button(ui, None, tr(a.label()), full));
        if en && r.inner.clicked() {
            a.run(app, ui.ctx());
        }
    }
    if let Some(o) = app.active_object() {
        ui.label(
            egui::RichText::new(format!(
                "{}: {} / {}",
                tr("Multires level"),
                o.multires.level,
                o.multires.levels.len().saturating_sub(1)
            ))
            .size(type_scale::META)
            .color(t.ink_muted),
        );
    }
    ui.label(
        egui::RichText::new(if app.sculpt.dynamic {
            tr("Dynamic topology enabled")
        } else {
            tr("Dynamic topology disabled")
        })
        .size(type_scale::META)
        .color(t.ink_muted),
    );

    hairline_sep(ui);
    for (a, ic) in [
        (Act::MaskClear, Icon::Close),
        (Act::MaskInvert, Icon::BrushMask),
        (Act::MaskSmooth, Icon::BrushSmooth),
    ] {
        let en = a.enabled(app);
        if menu_row(ui, Some(ic), tr(a.label()), &a.shortcut_text(), false, en).clicked() && en {
            a.run(app, ui.ctx());
        }
    }
    ui.add_space(space::XS);
    ui.label(
        egui::RichText::new(tr("Remesh closed meshes. Remeshing and dynamic topology discard UVs; multires protects topology."))
            .size(type_scale::META)
            .color(t.ink_muted),
    );
}

/// Toolbar contents in sculpt mode (clean vector brush list + settings, zero emojis).
pub fn toolbar(app: &mut App, ui: &mut egui::Ui) {
    use crate::ui::mode_strip::sculpt_brush_icon;
    use crate::ui::primitives::{hairline_sep, menu_row};
    use crate::ui::tokens::{self, type_scale};

    let t = tokens::of(ui);
    ui.label(egui::RichText::new(tr("Brushes")).size(type_scale::META).color(t.ink_muted));
    for b in Brush::ALL {
        let resp = menu_row(
            ui,
            Some(sculpt_brush_icon(b)),
            tr(b.name()),
            "",
            app.sculpt.brush == b,
            true,
        )
        .on_hover_text(tr(b.tip()));
        if resp.clicked() {
            brush_action(b).run(app, ui.ctx());
        }
    }
    hairline_sep(ui);
    toolbar_settings(app, ui);
}

fn curve_name(curve: Falloff) -> &'static str {
    match curve { Falloff::Smooth => "Smooth", Falloff::Linear => "Linear", Falloff::Sharp => "Sharp", Falloff::Constant => "Constant" }
}
pub fn brush_action(brush: Brush) -> Act {
    match brush {
        Brush::Draw => Act::SculptDraw,
        Brush::Smooth => Act::SculptSmooth,
        Brush::Grab => Act::SculptGrab,
        Brush::Inflate => Act::SculptInflate,
        Brush::Flatten => Act::SculptFlatten,
        Brush::Mask => Act::SculptMask,
        Brush::ClayStrips => Act::SculptClayStrips,
        Brush::Pinch => Act::SculptPinch,
        Brush::Crease => Act::SculptCrease,
        Brush::SnakeHook => Act::SculptSnakeHook,
        Brush::Layer => Act::SculptLayer,
        Brush::Scrape => Act::SculptScrape,
        Brush::Stamp => Act::SculptStamp,
    }
}

pub fn topology_action(app: &mut App, action: Act) {
    let voxel = app.sculpt.voxel;
    let Some(id) = app.active() else { return; };
    let Some(object) = app.scene.get_mut(id) else { return; };
    let mut mr = std::mem::take(&mut object.multires);
    let success = if let Some(mesh) = object.mesh_mut() {
        match action {
            Act::SculptRemesh => match mesh.voxel_remesh(voxel) { Ok(result) => { *mesh = result; true }, Err(_) => false },
            Act::MultiresAdd => mr.add(mesh),
            Act::MultiresLower => mr.switch(mesh, mr.level.saturating_sub(1)),
            Act::MultiresHigher => mr.switch(mesh, mr.level+1),
            _ => false,
        }
    } else { false };
    object.multires = mr;
    if success { app.label(action.label()); } else { app.toast(tr("Sculpt operation unavailable: increase voxel size or check topology and level limits")); }
}
