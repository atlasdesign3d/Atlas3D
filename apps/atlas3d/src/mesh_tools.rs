//! App side of the extra Edit Mode tools (`atlas_core::mesh_ops`): Spin/Screw
//! window, rip, separate, slide, shrink/fatten, proportional editing and the
//! vertex groups panel.

use crate::app::{App, Mode};
use crate::tr;
use crate::viewport::XKind;
use atlas_core::glam::Vec3;
use atlas_core::mesh::{Mesh, MeshRef};
use atlas_core::mesh_ops::{self as ops, AlignAxis, PropFalloff, SpinParams};
use atlas_core::anim::Action;
use atlas_core::scene::ObjKind;
use eframe::egui::{self, RichText};
use std::collections::HashSet;

/// What a modal edit does. `Transform` is the normal Move/Rotate/Scale.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum XOp {
    #[default]
    Transform,
    /// Slide vertices along their edges (G G).
    Slide,
    /// Shrink / Fatten along normals (Alt+S).
    Fatten,
}

/// Settings of the Spin / Screw window.
pub struct SpinUi {
    pub steps: usize,
    pub angle: f32,
    pub pitch: f32,
    pub axis: usize,
    pub close: bool,
}

impl Default for SpinUi {
    fn default() -> Self {
        Self { steps: 16, angle: 360.0, pitch: 0.0, axis: 2, close: true }
    }
}

/// All state of the tools in this module (not saved with the scene).
pub struct MeshTools {
    pub prop_on: bool,
    pub prop_radius: f32,
    pub prop_falloff: PropFalloff,
    pub spin_open: bool,
    pub spin: SpinUi,
    /// Group shown in the vertex groups panel.
    pub group: usize,
    pub group_name: String,
    pub group_weight: f32,
}

impl Default for MeshTools {
    fn default() -> Self {
        Self {
            prop_on: false,
            prop_radius: 1.0,
            prop_falloff: PropFalloff::Smooth,
            spin_open: false,
            spin: SpinUi::default(),
            group: 0,
            group_name: String::new(),
            group_weight: 1.0,
        }
    }
}

impl App {
    fn edit_mesh(&self) -> Option<&Mesh> {
        if self.mode != Mode::Edit {
            return None;
        }
        self.active_object().and_then(|o| o.mesh())
    }

    // ------------------------------------------------------------ spin / screw

    /// Open the window; Screw starts with a pitch so something visible happens.
    pub fn open_spin(&mut self, screw: bool) {
        self.mt.spin_open = true;
        let s = &mut self.mt.spin;
        if screw && s.pitch.abs() < 1e-4 {
            s.pitch = 1.0;
        } else if !screw {
            s.pitch = 0.0;
        }
    }

    pub fn spin_apply(&mut self) {
        let Some(id) = self.active() else { return };
        let world = self.scene.world_matrix(id);
        let inv = world.inverse();
        let s = &self.mt.spin;
        let axis_w = Vec3::AXES[s.axis.min(2)];
        let params = SpinParams {
            center: inv.transform_point3(self.scene.cursor),
            axis: inv.transform_vector3(axis_w).normalize_or(Vec3::Z),
            steps: s.steps,
            angle_rad: s.angle.to_radians(),
            screw_pitch: s.pitch,
            close: s.close,
        };
        let before = self.edit_mesh().map(|m| m.faces.len());
        self.edit_op(if s.pitch.abs() > 1e-4 { "Screw" } else { "Spin" }, |m, sel| *sel = ops::spin(m, sel, &params));
        if before == self.edit_mesh().map(|m| m.faces.len()) {
            self.toast(tr("Select a profile (vertices joined by edges) to spin"));
        }
    }

    // ------------------------------------------------------------ rip / separate

    pub fn rip_edit(&mut self, ctx: &egui::Context) {
        let mut tore = false;
        self.edit_op("Rip", |m, sel| {
            let new = ops::rip(m, sel);
            if !new.is_empty() {
                *sel = new;
                tore = true;
            }
        });
        if tore {
            self.start_modal(XKind::Move, ctx);
        } else {
            self.toast(tr("Nothing to tear: select a vertex shared by two or more faces"));
        }
    }

    /// Move faces (or loose parts) to new objects. Original stays in Edit Mode.
    pub fn separate(&mut self, loose: bool) {
        let Some(id) = self.active() else { return };
        let mut sel = std::mem::take(&mut self.edit_sel);
        let parts: Vec<Mesh> = match self.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
            Some(m) if loose => ops::separate_loose_parts(m),
            Some(m) => ops::separate_selection(m, &sel).into_iter().collect(),
            None => Vec::new(),
        };
        if parts.is_empty() {
            self.edit_sel = sel;
            let msg = if loose { "The mesh is a single piece" } else { "Select some faces, but not all of them" };
            self.toast(tr(msg));
            return;
        }
        sel.clear();
        let Some(src) = self.scene.get(id).cloned() else { return };
        let n = parts.len();
        for part in parts {
            let mut o = src.clone();
            o.kind = ObjKind::Mesh(MeshRef::new(part));
            o.action = Action::default();
            self.scene.add(o);
        }
        self.label(if loose { "Separate by Loose Parts" } else { "Separate Selection" });
        self.toast(format!("{} {}", n, tr("new objects")));
    }

    // ------------------------------------------------------------ simple ops

    pub fn flatten_edit(&mut self, axis: AlignAxis) {
        self.edit_op("Scale to Zero", |m, sel| ops::align_to_axis(m, sel, axis));
    }

    pub fn smooth_edit(&mut self) {
        self.edit_op("Smooth Vertices", |m, sel| ops::smooth_vertices(m, sel, 0.5, 2));
    }

    /// Seam / sharp marks work on the edges between selected vertices.
    pub fn mark_edit(&mut self, seam: bool, on: bool) {
        let mut n = 0;
        let label = match (seam, on) {
            (true, true) => "Mark Seam",
            (true, false) => "Clear Seam",
            (false, true) => "Mark Sharp",
            (false, false) => "Clear Sharp",
        };
        self.edit_op(label, |m, sel| n = if seam { ops::set_seams(m, sel, on) } else { ops::set_sharp(m, sel, on) });
        if n == 0 {
            self.toast(tr("Select at least two connected vertices"));
        }
    }

    /// Slide (G G) or Shrink/Fatten (Alt+S) with the mouse.
    pub fn start_special(&mut self, op: XOp, ctx: &egui::Context) {
        self.start_modal(XKind::Move, ctx);
        if let Some(x) = self.xform.as_mut() {
            x.op = op;
            x.start_mouse = x.mouse;
        }
    }

    /// Mouse update of Slide / Fatten: rebuilt from the mesh before the edit.
    pub fn update_special(&mut self) {
        let Some(eye) = self.last_eye else { return };
        let Some(x) = self.xform.as_mut() else { return };
        let crate::viewport::XTargets::Verts { id, idx, .. } = &x.targets else { return };
        let (id, sel): (_, HashSet<u32>) = (*id, idx.iter().copied().collect());
        let md = x.mouse - x.start_mouse;
        let num: Option<f32> = x.numeric.trim().parse().ok();
        let op = x.op;
        let value = match op {
            XOp::Slide => num.unwrap_or(md.x / 200.0).clamp(-1.0, 1.0),
            _ => num.unwrap_or(md.x * eye.units_per_px(x.pivot)),
        };
        x.value_text = format!("{value:.3}");
        let Some(mut m) = x.before.get(id).and_then(|o| o.mesh()).cloned() else { return };
        match op {
            XOp::Slide => ops::slide_vertices(&mut m, &sel, value),
            _ => ops::shrink_fatten(&mut m, &sel, value),
        }
        if let Some(dst) = self.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
            *dst = m;
        }
    }

    pub fn special_label(op: XOp) -> &'static str {
        match op {
            XOp::Slide => "Slide Vertex",
            XOp::Fatten => "Shrink/Fatten",
            XOp::Transform => "Move",
        }
    }

    // ------------------------------------------------------------ vertex groups

    pub fn group_new(&mut self) {
        let name = std::mem::take(&mut self.mt.group_name);
        let mut idx = 0;
        self.edit_op("New Vertex Group", |m, _| idx = m.add_vertex_group(&name));
        self.mt.group = idx;
    }

    pub fn group_assign(&mut self) {
        let (g, w) = (self.mt.group, self.mt.group_weight);
        if self.edit_mesh().is_some_and(|m| g >= m.vertex_groups.len()) {
            self.group_new();
        }
        let g = self.mt.group;
        self.edit_op("Assign to Group", |m, sel| m.group_assign(g, sel, w));
    }

    pub fn group_remove(&mut self) {
        let g = self.mt.group;
        self.edit_op("Remove from Group", |m, sel| m.group_remove(g, sel));
    }

    pub fn group_select(&mut self, add: bool) {
        let g = self.mt.group;
        let Some(members) = self.edit_mesh().map(|m| m.group_members(g)) else { return };
        if add {
            self.edit_sel.extend(members);
        } else {
            self.edit_sel.retain(|v| !members.contains(v));
        }
    }

    pub fn group_delete(&mut self) {
        let g = self.mt.group;
        self.edit_op("Delete Vertex Group", |m, _| m.remove_vertex_group(g));
        self.mt.group = g.saturating_sub(1);
    }
}

// ------------------------------------------------------------------ UI

/// Spin / Screw window.
pub fn windows(app: &mut App, ctx: &egui::Context) {
    if app.mt.spin_open && app.mode != Mode::Edit {
        app.mt.spin_open = false;
    }
    if !app.mt.spin_open {
        return;
    }
    let mut open = true;
    let mut apply = false;
    let win = egui::Window::new(tr("Spin / Screw")).default_pos([210.0, 120.0]).open(&mut open).resizable(false).collapsible(false);
    crate::ui::shell::mobile_constrain_compact_dialog(ctx, win).show(ctx, |ui| {
        ui.label(RichText::new(tr("Turns the selected profile around the 3D cursor.")).weak());
        let s = &mut app.mt.spin;
        egui::Grid::new("spin_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label(tr("Steps"));
            ui.add(egui::DragValue::new(&mut s.steps).update_while_editing(false).range(1..=256));
            ui.end_row();
            ui.label(tr("Angle"));
            ui.add(egui::DragValue::new(&mut s.angle).update_while_editing(false).range(-720.0..=720.0).suffix("°"));
            ui.end_row();
            ui.label(tr("Screw height"));
            ui.add(egui::DragValue::new(&mut s.pitch).update_while_editing(false).speed(0.05).suffix(" m"));
            ui.end_row();
            ui.label(tr("Axis"));
            ui.horizontal(|ui| {
                for (i, n) in ["X", "Y", "Z"].iter().enumerate() {
                    ui.selectable_value(&mut s.axis, i, *n);
                }
            });
            ui.end_row();
        });
        ui.checkbox(&mut s.close, tr("Join the ends on a full turn"));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button(format!("✔ {}", tr("Apply"))).clicked() {
                apply = true;
            }
            if ui.button(tr("3D Cursor to Selected")).clicked() {
                crate::actions::Act::CursorToSelected.run(app, ui.ctx());
            }
        });
    });
    if apply {
        app.spin_apply();
    }
    app.mt.spin_open = open;
}

/// Vertex groups panel (Data tab, Edit Mode).
pub fn group_panel(app: &mut App, ui: &mut egui::Ui) {
    let Some(names) = app.edit_mesh().map(|m| m.vertex_groups.iter().map(|g| g.name.clone()).collect::<Vec<_>>()) else { return };
    ui.add_space(8.0);
    ui.heading(tr("Vertex Groups"));
    if app.mt.group >= names.len() {
        app.mt.group = names.len().saturating_sub(1);
    }
    for (i, n) in names.iter().enumerate() {
        ui.selectable_value(&mut app.mt.group, i, n);
    }
    if names.is_empty() {
        ui.label(RichText::new(tr("No groups yet.")).weak());
    }
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::TextEdit::singleline(&mut app.mt.group_name).hint_text(tr("Group name")).desired_width(110.0));
        if ui.button(format!("➕ {}", tr("New group"))).clicked() {
            app.group_new();
        }
    });
    if names.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(tr("Weight"));
        ui.add(egui::Slider::new(&mut app.mt.group_weight, 0.0..=1.0));
    });
    use crate::actions::Act::*;
    ui.horizontal_wrapped(|ui| {
        for a in [GroupAssign, GroupRemove, GroupSelect, GroupDeselect] {
            crate::panels::act_button(ui, app, a, false);
        }
        if ui.button(format!("🗑 {}", tr("Delete group"))).clicked() {
            app.group_delete();
        }
    });
}

/// Proportional editing controls for Edit Mode popovers (pure-ASCII vector icon).
pub fn proportional_controls(app: &mut App, ui: &mut egui::Ui) {
    use crate::ui::primitives::{hairline_sep, toggle_row};
    use crate::ui::scrub::elastic_scrub;
    use crate::ui::tokens::{self, space};

    let t = tokens::of(ui);
    toggle_row(ui, tr("Proportional Editing"), &mut app.mt.prop_on);
    if app.mt.prop_on {
        ui.add_space(space::XS);
        elastic_scrub(
            ui,
            "edit_prop_radius",
            tr("Size"),
            &mut app.mt.prop_radius,
            0.05,
            20.0,
            0.05,
            " m",
            false,
        );
        ui.horizontal_wrapped(|ui| {
            for f in PropFalloff::ALL {
                ui.selectable_value(&mut app.mt.prop_falloff, f, tr(f.name()));
            }
        });
        ui.label(RichText::new(tr("Mouse wheel changes the size while moving")).color(t.ink_muted).small());
    }
    hairline_sep(ui);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_labels_are_distinct() {
        assert_ne!(App::special_label(XOp::Slide), App::special_label(XOp::Fatten));
    }
}
