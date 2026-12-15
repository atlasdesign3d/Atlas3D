//! The 3D viewport: navigation, selection, transform gizmo, Blender-style
//! G/R/S modal transforms, overlays and the GL paint callback.

use crate::app::{App, EditSelMode, Mode, Tool};
use crate::camera::Eye;
use crate::render::{Batch, DrawItem, FrameDesc, GpuLight, PaintOpts, RenderMesh, Renderer, Shading};
use crate::tr;
use atlas_core::glam::{Mat4, Quat, Vec2, Vec3};
use atlas_core::cinema::Gobo;
use atlas_core::scene::{LightKind, ObjId, ObjKind, Scene};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke};
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

static GL_ERROR: OnceLock<Mutex<Option<String>>> = OnceLock::new();

const AXIS_COLORS: [Color32; 3] = [Color32::from_rgb(235, 64, 80), Color32::from_rgb(130, 205, 40), Color32::from_rgb(60, 135, 245)];
const SELECT: [f32; 4] = [1.0, 0.55, 0.1, 1.0];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum XKind {
    Move,
    Rotate,
    Scale,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    Axis(XKind, usize),
    Center(XKind),
}

#[derive(Clone)]
pub enum XTargets {
    Objects(Vec<(ObjId, Mat4)>),
    Verts { id: ObjId, world: Mat4, idx: Vec<u32>, start: Vec<Vec3> },
    /// Posed bones: armature, bone indices, start (loc, quat, scale).
    Bones { arm: ObjId, bones: Vec<usize>, start: Vec<(Vec3, Quat, Vec3)> },
    /// Rest-pose bones in Edit Mode (starts for all bones, edited + descendants).
    EditBones { id: ObjId, heads: Vec<Vec3>, tails: Vec<Vec3>, targets: Vec<usize> },
}

pub struct Xform {
    pub kind: XKind,
    pub axis: Option<usize>,
    pub custom_axis: Option<Vec3>,
    pub start_mouse: Vec2,
    pub mouse: Vec2,
    pub pivot: Vec3,
    pub targets: XTargets,
    pub numeric: String,
    pub from_gizmo: bool,
    pub before: Scene,
    pub value_text: String,
    /// Slide / Shrink-Fatten instead of a plain transform.
    pub op: crate::mesh_tools::XOp,
    /// Proportional editing: world positions of every vertex at the start
    /// (empty when it is off) and the cached (radius, weights).
    pub prop_start: Vec<Vec3>,
    pub prop_cache: Option<(f32, Vec<(u32, f32)>)>,
}

/// A gizmo handle and its outline in screen space.
type GizmoShape = (Handle, Vec<Vec2>);

pub struct EditCache {
    key: u64,
    edges: Batch,
    points: Batch,
    tint: Option<Arc<RenderMesh>>,
}

fn v2(p: Pos2) -> Vec2 {
    Vec2::new(p.x, p.y)
}
fn p2(v: Vec2) -> Pos2 {
    Pos2::new(v.x, v.y)
}

fn dist_to_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

impl App {
    /// Begin a modal transform (G/R/S keys, Duplicate, Extrude) or a gizmo drag.
    pub fn start_modal(&mut self, kind: XKind, ctx: &egui::Context) {
        let mouse = ctx.pointer_latest_pos().map(v2).or_else(|| self.last_eye.map(|e| e.rect_min + e.size * 0.5)).unwrap_or_default();
        self.begin_xform(kind, None, mouse, false);
    }

    pub fn begin_xform(&mut self, kind: XKind, axis: Option<usize>, mouse: Vec2, from_gizmo: bool) {
        if self.last_eye.is_none() {
            return;
        }
        let targets = if self.mode == Mode::Pose {
            let Some(arm) = self.active_armature_id() else { return };
            let Some(a) = self.scene.get(arm).and_then(|o| o.armature()).cloned() else { return };
            let bones = self.pose_targets();
            if bones.is_empty() {
                return;
            }
            let start = bones.iter().map(|&b| (a.bones[b].loc, a.bones[b].quat(), a.bones[b].scale)).collect();
            XTargets::Bones { arm, bones, start }
        } else if self.mode == Mode::Edit && self.active_armature_id().is_some() {
            let arm = self.active_armature_id().unwrap();
            let Some(a) = self.scene.get(arm).and_then(|o| o.armature()).cloned() else { return };
            let sel: Vec<usize> = self.edit_sel.iter().map(|&v| v as usize).filter(|&b| b < a.bones.len()).collect();
            if sel.is_empty() {
                return;
            }
            let mut targets = sel.clone();
            for b in &sel {
                targets.extend(a.descendants(*b));
            }
            targets.sort_unstable();
            targets.dedup();
            let heads = a.bones.iter().map(|b| b.head).collect();
            let tails = a.bones.iter().map(|b| b.tail).collect();
            XTargets::EditBones { id: arm, heads, tails, targets }
        } else if self.mode == Mode::Edit {
            let Some(id) = self.active() else { return };
            let world = self.scene.world_matrix(id);
            let Some(o) = self.scene.get(id) else { return };
            let Some(n) = o.edit_len() else { return };
            let idx: Vec<u32> = self.edit_sel.iter().copied().filter(|&v| (v as usize) < n).collect();
            if idx.is_empty() {
                return;
            }
            let start = idx.iter().filter_map(|&v| o.edit_point(v)).map(|p| world.transform_point3(p)).collect();
            XTargets::Verts { id, world, idx, start }
        } else {
            // Move parents only: children follow on their own.
            let sel: HashSet<ObjId> = self.selection.iter().copied().collect();
            let list: Vec<(ObjId, Mat4)> = self
                .selection
                .iter()
                .copied()
                .filter(|&id| self.scene.get(id).is_some_and(|o| !o.locked))
                .filter(|&id| !sel.iter().any(|&p| p != id && self.scene.is_ancestor(p, id)))
                .map(|id| (id, self.scene.world_matrix(id)))
                .collect();
            if list.is_empty() {
                return;
            }
            XTargets::Objects(list)
        };
        let prop_start = match &targets {
            XTargets::Verts { id, world, .. } if self.mt.prop_on => {
                self.scene.get(*id).and_then(|o| o.mesh()).map(|m| m.verts.iter().map(|v| world.transform_point3(*v)).collect()).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        let pts = self.selected_points();
        let pivot = if pts.is_empty() { Vec3::ZERO } else { pts.iter().sum::<Vec3>() / pts.len() as f32 };
        self.xform = Some(Xform {
            kind,
            axis,
            custom_axis: None,
            start_mouse: mouse,
            mouse,
            pivot,
            targets,
            numeric: String::new(),
            from_gizmo,
            before: self.scene.clone(),
            value_text: String::new(),
            op: crate::mesh_tools::XOp::Transform,
            prop_start,
            prop_cache: None,
        });
    }

    fn update_xform(&mut self, snap: bool) {
        if self.xform.as_ref().is_some_and(|x| x.op != crate::mesh_tools::XOp::Transform) {
            self.update_special();
            return;
        }
        let Some(eye) = self.last_eye else { return };
        let Some(x) = self.xform.as_mut() else { return };
        let p = x.pivot;
        let ps = eye.project(p).unwrap_or(x.start_mouse);
        let md = x.mouse - x.start_mouse;
        let axis = x.custom_axis.or(x.axis.map(|i| Vec3::AXES[i]));
        let num: Option<f32> = x.numeric.trim().parse().ok();
        let d = match x.kind {
            XKind::Move => {
                let mut delta = if let Some(n) = num {
                    axis.unwrap_or(Vec3::X) * n
                } else if let Some(a) = axis {
                    match (eye.project(p), eye.project(p + a)) {
                        (Some(s0), Some(s1)) if (s1 - s0).length() > 1e-3 => {
                            let sd = s1 - s0;
                            a * (md.dot(sd) / sd.length_squared())
                        }
                        _ => Vec3::ZERO,
                    }
                } else {
                    eye.screen_delta_to_world(p, md)
                };
                if snap && num.is_none() {
                    let step = 0.25;
                    delta = (delta / step).round() * step;
                }
                x.value_text = match axis {
                    Some(a) => format!("{:.3}", delta.dot(a)),
                    None => format!("{:.3}  {:.3}  {:.3}", delta.x, delta.y, delta.z),
                };
                Mat4::from_translation(delta)
            }
            XKind::Rotate => {
                let a0 = (-(x.start_mouse.y - ps.y)).atan2(x.start_mouse.x - ps.x);
                let a1 = (-(x.mouse.y - ps.y)).atan2(x.mouse.x - ps.x);
                let toward = if eye.ortho { -eye.forward() } else { (eye.pos - p).normalize_or(Vec3::Z) };
                let mut ang = a1 - a0;
                let ax = match axis {
                    Some(a) => {
                        if a.dot(toward) < 0.0 {
                            ang = -ang;
                        }
                        a
                    }
                    None => toward,
                };
                if let Some(n) = num {
                    ang = n.to_radians();
                } else if snap {
                    let s = 15.0_f32.to_radians();
                    ang = (ang / s).round() * s;
                }
                x.value_text = format!("{:.1}°", ang.to_degrees());
                Mat4::from_translation(p) * Mat4::from_quat(Quat::from_axis_angle(ax, ang)) * Mat4::from_translation(-p)
            }
            XKind::Scale => {
                let r0 = (x.start_mouse - ps).length().max(4.0);
                let mut f = (x.mouse - ps).length() / r0;
                if x.from_gizmo {
                    // Gizmo: drag outward to grow, along the handle.
                    f = 1.0 + md.dot(Vec2::new(1.0, -1.0).normalize()) / 100.0;
                    if let Some(a) = axis {
                        if let (Some(s0), Some(s1)) = (eye.project(p), eye.project(p + a)) {
                            let sd = (s1 - s0).normalize_or_zero();
                            f = 1.0 + md.dot(sd) / 100.0;
                        }
                    }
                }
                if let Some(n) = num {
                    f = n;
                } else if snap {
                    f = (f * 10.0).round() / 10.0;
                }
                x.value_text = format!("{f:.3}");
                let s = match axis {
                    Some(a) => Vec3::ONE + a.abs() * (f - 1.0),
                    None => Vec3::splat(f),
                };
                Mat4::from_translation(p) * Mat4::from_scale(s) * Mat4::from_translation(-p)
            }
        };
        // Owned copy: the bone paths need `&mut self`.
        let (kind, targets) = (x.kind, x.targets.clone());
        match targets {
            XTargets::Objects(list) => {
                for (id, start) in list {
                    self.scene.set_world_matrix(id, d * start);
                }
                self.scene.apply_constraints_and_drivers(self.frame);
            }
            XTargets::Verts { id, world, idx, start } => {
                let inv = world.inverse();
                // Proportional editing: neighbours follow with a falloff weight.
                let (radius, falloff) = (self.mt.prop_radius, self.mt.prop_falloff);
                if !x.prop_start.is_empty() && x.prop_cache.as_ref().is_none_or(|c| (c.0 - radius).abs() > 1e-6) {
                    let sel: HashSet<u32> = idx.iter().copied().collect();
                    x.prop_cache = Some((radius, atlas_core::mesh_ops::proportional_weights(&x.prop_start, &sel, radius, falloff)));
                }
                let prop = x.prop_cache.as_ref().filter(|_| !x.prop_start.is_empty()).map(|c| (&x.prop_start, &c.1));
                if let Some(o) = self.scene.get_mut(id) {
                    if let Some((all, extra)) = prop {
                        if let Some(m) = o.mesh_mut() {
                            // Put every vertex back first: the radius may have shrunk.
                            for (v, p) in m.verts.iter_mut().zip(all) {
                                *v = inv.transform_point3(*p);
                            }
                            for &(i, w) in extra {
                                let p = all[i as usize];
                                m.verts[i as usize] = inv.transform_point3(p.lerp(d.transform_point3(p), w));
                            }
                        }
                    }
                    for (i, s) in idx.iter().zip(&start) {
                        o.set_edit_point(*i, inv.transform_point3(d.transform_point3(*s)));
                    }
                }
            }
            XTargets::Bones { arm, bones, start } => {
                self.pose_bones(kind, arm, &bones, &start, d);
            }
            XTargets::EditBones { id, heads, tails, targets } => {
                self.edit_bones_apply(id, &heads, &tails, &targets, d);
            }
        }
    }

    pub fn debug_update_xform(&mut self) {
        self.update_xform(false);
    }
    pub fn debug_confirm_xform(&mut self) {
        self.confirm_xform();
    }

    fn confirm_xform(&mut self) {
        let Some(x) = self.xform.take() else { return };
        let label = match (x.op, x.kind) {
            (crate::mesh_tools::XOp::Transform, XKind::Move) => "Move",
            (crate::mesh_tools::XOp::Transform, XKind::Rotate) => "Rotate",
            (crate::mesh_tools::XOp::Transform, XKind::Scale) => "Scale",
            (op, _) => App::special_label(op),
        };
        if self.pending_label.is_none() {
            self.label(label);
        }
        if self.auto_key {
            match (&x.targets, self.mode) {
                (XTargets::Objects(list), Mode::Object) => {
                    let ids: Vec<ObjId> = list.iter().map(|(id, _)| *id).collect();
                    for id in ids {
                        self.key_property(id, &atlas_core::scene::KEY_LOC);
                        self.key_property(id, &atlas_core::scene::KEY_ROT);
                        self.key_property(id, &atlas_core::scene::KEY_SCALE);
                    }
                }
                (XTargets::Bones { arm, bones, .. }, Mode::Pose) => {
                    let (arm, bones) = (*arm, bones.clone());
                    for b in bones {
                        self.key_bone(arm, b);
                    }
                }
                _ => {}
            }
        }
    }

    fn cancel_xform(&mut self) {
        if let Some(x) = self.xform.take() {
            self.scene = x.before;
            self.pending_label = None;
        }
    }

    /// View and projection of the active scene camera.
    pub fn camera_matrices(&self, aspect: f32, fit: f32) -> Option<(Mat4, Mat4)> {
        let cam_id = self.scene.active_camera?;
        let o = self.scene.get(cam_id)?;
        let ObjKind::Camera(c) = &o.kind else { return None };
        let (_, r, t) = self.scene.world_matrix(cam_id).to_scale_rotation_translation();
        let view = Mat4::from_rotation_translation(r, t).inverse();
        // One projection for the frame, the camera view and every export.
        let f = self.scene.camera_format(cam_id);
        let half_v = atlas_core::cam_format::view_half_tan_y(c.fov_deg, f.width, f.height, f.sensor_fit, aspect, fit);
        let proj = crate::camera::perspective(2.0 * half_v.atan(), aspect, c.near.max(0.001), c.far.max(c.near + 0.01));
        Some((view, proj))
    }

    fn gizmo_handles(&self, eye: &Eye) -> Option<(Vec2, Vec<GizmoShape>)> {
        let kind = match self.tool {
            Tool::Move => XKind::Move,
            Tool::Rotate => XKind::Rotate,
            Tool::Scale => XKind::Scale,
            Tool::Select => return None,
        };
        let pts = self.selected_points();
        if pts.is_empty() || (self.mode == Mode::Object && self.selection.iter().all(|&id| self.scene.get(id).is_none_or(|o| o.locked))) {
            return None;
        }
        let p = pts.iter().sum::<Vec3>() / pts.len() as f32;
        let c = eye.project(p)?;
        let len = eye.units_per_px(p) * 85.0;
        let mut out = Vec::new();
        for i in 0..3 {
            let a = Vec3::AXES[i];
            let poly: Vec<Vec2> = if kind == XKind::Rotate {
                let u = a.any_orthonormal_vector();
                let w = a.cross(u);
                (0..=48)
                    .filter_map(|k| {
                        let t = k as f32 / 48.0 * std::f32::consts::TAU;
                        eye.project(p + (u * t.cos() + w * t.sin()) * len)
                    })
                    .collect()
            } else {
                match eye.project(p + a * len) {
                    Some(e) => vec![c + (e - c) * 0.2, e],
                    None => continue,
                }
            };
            out.push((Handle::Axis(kind, i), poly));
        }
        out.push((Handle::Center(kind), vec![c]));
        Some((c, out))
    }

    fn hit_gizmo(&self, eye: &Eye, m: Vec2) -> Option<Handle> {
        let (c, handles) = self.gizmo_handles(eye)?;
        pick_gizmo_handle(c, &handles, m, self.prefs.touch)
    }

    fn draw_gizmo(&self, painter: &egui::Painter, eye: &Eye) {
        let Some((c, handles)) = self.gizmo_handles(eye) else { return };
        let w = if self.prefs.touch { 4.0 } else { 2.5 };
        for (h, poly) in &handles {
            let hover = self.gizmo_hover == Some(*h) || self.xform.as_ref().is_some_and(|x| x.from_gizmo && x.axis == if let Handle::Axis(_, i) = h { Some(*i) } else { None });
            match h {
                Handle::Axis(k, i) => {
                    let col = if hover { Color32::from_rgb(255, 235, 120) } else { AXIS_COLORS[*i] };
                    let mut pts: Vec<Pos2> = poly.iter().map(|v| p2(*v)).collect();
                    // Move: a pointed arrow (the line stops where the tip begins).
                    let tip = (*k == XKind::Move && pts.len() >= 2).then(|| {
                        let end = pts[pts.len() - 1];
                        let dir = (end - pts[0]).normalized();
                        let len = (w * 4.5_f32).min((end - pts[0]).length() * 0.6);
                        let base = end - dir * len;
                        let side = egui::vec2(-dir.y, dir.x) * w * 2.0;
                        *pts.last_mut().unwrap() = base;
                        [end, base + side, base - side]
                    });
                    painter.add(egui::Shape::line(pts.clone(), Stroke::new(w * 0.75, col)));
                    if let Some(tri) = tip {
                        painter.add(egui::Shape::convex_polygon(tri.to_vec(), col, Stroke::NONE));
                    }
                    if let Some(end) = pts.last() {
                        match k {
                            XKind::Move => {}
                            XKind::Scale => {
                                painter.rect_filled(Rect::from_center_size(*end, egui::vec2(w * 4.0, w * 4.0)), 1.0, col);
                            }
                            XKind::Rotate => {}
                        }
                    }
                }
                Handle::Center(_) => {
                    let hc = self.gizmo_hover == Some(*h);
                    // White ring with an orange dot, as in the Godot ATLAS.
                    painter.circle_stroke(p2(c), 9.0, Stroke::new(2.0, if hc { Color32::from_rgb(255, 235, 120) } else { Color32::WHITE }));
                    painter.circle_filled(p2(c), 3.0, Color32::from_rgb(0xF2, 0x8C, 0x28));
                }
            }
        }
    }

    fn pick_object(&mut self, eye: &Eye, m: Vec2) -> Option<ObjId> {
        let (o, d) = eye.ray(m);
        let mut best: Option<(f32, ObjId)> = None;
        let ids: Vec<(ObjId, u8)> = self
            .scene
            .objects
            .iter()
            // Imported joint helpers are invisible: tapping a joint picked
            // them instead of the bone (a «duplicate bone» that moved nothing).
            .filter(|o| self.scene.is_obj_visible(o) && !o.locked && !o.import_helper)
            .map(|o| (o.id, if o.has_surface() { 0 } else if o.armature().is_some() { 1 } else { 2 }))
            .collect();
        for (id, tag) in ids {
            let w = self.scene.world_matrix(id);
            let t = if matches!(self.scene.get(id).map(|o| &o.kind), Some(ObjKind::CollectionInstance(_))) {
                // Click the instanced geometry itself; the origin works too.
                let mut hit: Option<f32> = None;
                for (mid, mm) in self.scene.instance_items(id) {
                    let Some((mesh, _)) = self.eval(mid) else { continue };
                    let inv = mm.inverse();
                    if let Some((t, _)) = mesh.raycast(inv.transform_point3(o), inv.transform_vector3(d)) {
                        hit = Some(hit.map_or(t, |h| h.min(t)));
                    }
                }
                let pos = w.w_axis.truncate();
                let lim = if self.prefs.touch { 26.0 } else { 16.0 };
                hit.or_else(|| eye.project(pos).filter(|s| s.distance(m) < lim).map(|_| (pos - o).length() * 0.5))
            } else if tag == 0 {
                let Some((mesh, _)) = self.eval(id) else { continue };
                let inv = w.inverse();
                mesh.raycast(inv.transform_point3(o), inv.transform_vector3(d)).map(|h| h.0)
            } else if tag == 1 {
                self.pick_bone_depth(eye, m, id, false).map(|b| b.1)
            } else {
                let pos = w.w_axis.truncate();
                let lim = if self.prefs.touch { 26.0 } else { 16.0 };
                let near = |p: Vec3| eye.project(p).is_some_and(|s| s.distance(m) < lim);
                let on_lattice = match self.scene.get(id).map(|o| &o.kind) {
                    Some(ObjKind::Lattice(l)) => l.points.iter().any(|p| near(w.transform_point3(*p))),
                    Some(ObjKind::Pencil(_)) => crate::pencil_tool::hit(self.scene.get(id).unwrap(), &w, eye, self.frame, m, lim),
                    _ => false,
                };
                if on_lattice || near(pos) {
                    Some((pos - o).length() * 0.5)
                } else {
                    None
                }
            };
            if let Some(t) = t {
                if best.is_none_or(|(bt, _)| t < bt) {
                    best = Some((t, id));
                }
            }
        }
        best.map(|b| b.1)
    }

    /// Edit mode click: nearest vertex (vertex mode) or face under the cursor.
    /// Curves pick their control points the same way (face mode is ignored).
    fn pick_edit(&self, eye: &Eye, m: Vec2) -> Option<Vec<u32>> {
        let id = self.active()?;
        let w = self.scene.world_matrix(id);
        let obj = self.scene.get(id)?;
        if matches!(obj.kind, ObjKind::Curve(_)) {
            return self.pick_curve_point(eye, m, id);
        }
        let mesh = obj.mesh()?;
        let inv = w.inverse();
        let (o, d) = eye.ray(m);
        let hit = mesh.raycast(inv.transform_point3(o), inv.transform_vector3(d));
        if self.sel_mode == EditSelMode::Face {
            return hit.map(|(_, f)| mesh.faces[f].clone());
        }
        let lim = if self.prefs.touch { 24.0 } else { 14.0 };
        let mut best: Option<(f32, u32)> = None;
        for (i, v) in mesh.verts.iter().enumerate() {
            let wp = w.transform_point3(*v);
            let Some(s) = eye.project(wp) else { continue };
            let dist = s.distance(m);
            if dist > lim {
                continue;
            }
            if !self.xray {
                if let Some((t, _)) = hit {
                    let tv = (wp - o).dot(d);
                    if tv > t + 0.02 * t.max(1.0) {
                        continue; // hidden behind the surface
                    }
                }
            }
            if best.is_none_or(|(bd, _)| dist < bd) {
                best = Some((dist, i as u32));
            }
        }
        best.map(|b| vec![b.1])
    }
}

impl App {
    fn pick_edge(&self, eye: &Eye, m: Vec2) -> Option<(u32, u32)> {
        let id = self.active()?;
        let w = self.scene.world_matrix(id);
        let mesh = self.scene.get(id)?.mesh()?;
        let inv = w.inverse();
        let (o, d) = eye.ray(m);
        let hit = mesh.raycast(inv.transform_point3(o), inv.transform_vector3(d));
        let lim = if self.prefs.touch { 26.0 } else { 16.0 };
        let mut best: Option<(f32, (u32, u32))> = None;
        for [a, b] in mesh.edges() {
            let pa = w.transform_point3(mesh.verts[a as usize]);
            let pb = w.transform_point3(mesh.verts[b as usize]);
            let (Some(sa), Some(sb)) = (eye.project(pa), eye.project(pb)) else { continue };
            let dist = dist_to_segment(m, sa, sb);
            if dist > lim {
                continue;
            }
            if !self.xray {
                if let Some((t, _)) = hit {
                    let mid = (pa + pb) * 0.5;
                    let tv = (mid - o).dot(d);
                    if tv > t + 0.05 * t.max(1.0) {
                        continue;
                    }
                }
            }
            if best.is_none_or(|(bd, _)| dist < bd) {
                best = Some((dist, atlas_core::mesh_tools::edge_key(a, b)));
            }
        }
        best.map(|b| b.1)
    }

    /// Edit mode click on a curve: nearest control point to the cursor.
    fn pick_curve_point(&self, eye: &Eye, m: Vec2, id: ObjId) -> Option<Vec<u32>> {
        let o = self.scene.get(id)?;
        let ObjKind::Curve(c) = &o.kind else { return None };
        let w = self.scene.world_matrix(id);
        // Points hidden behind the tube are skipped (unless X-Ray). Control
        // points sit on the centerline, so the threshold allows one diameter.
        let ws = w.x_axis.length().max(w.y_axis.length()).max(w.z_axis.length());
        let diam = c.radius.max(0.0005) * ws * 2.0;
        let occ = (!self.xray).then(|| {
            let base = c.build_mesh();
            let inv = w.inverse();
            let (ro, rd) = eye.ray(m);
            base.raycast(inv.transform_point3(ro), inv.transform_vector3(rd)).map(|h| h.0)
        });
        let (ro, rd) = eye.ray(m);
        let lim = if self.prefs.touch { 24.0 } else { 14.0 };
        let mut best: Option<(f32, u32)> = None;
        for (i, p) in c.points.iter().enumerate() {
            let wp = w.transform_point3(*p);
            let Some(s) = eye.project(wp) else { continue };
            let dist = s.distance(m);
            if dist > lim {
                continue;
            }
            if let Some(Some(t)) = occ {
                let tv = (wp - ro).dot(rd);
                if tv > t + diam + 0.02 * t.max(1.0) {
                    continue;
                }
            }
            if best.is_none_or(|(bd, _)| dist < bd) {
                best = Some((dist, i as u32));
            }
        }
        best.map(|b| vec![b.1])
    }

    fn box_select(&mut self, eye: &Eye, r: Rect, mode: i8) {
        let inside = |p: Vec3| eye.project(p).is_some_and(|s| r.contains(p2(s)));
        if self.mode == Mode::Pose {
            let Some(id) = self.active_armature_id() else { return };
            let ends = self.bone_world_endpoints(id, false).unwrap_or_default();
            let hits: Vec<usize> = ends.iter().enumerate().filter(|(_, e)| inside(e.0) || inside(e.1)).map(|(i, _)| i).collect();
            if mode == 0 {
                self.pose_sel.clear();
            }
            for h in &hits {
                if mode < 0 {
                    self.pose_sel.remove(h);
                } else {
                    self.pose_sel.insert(*h);
                }
            }
            if let Some(last) = hits.iter().max() {
                self.active_bone = Some(*last);
            }
            return;
        }
        if self.mode == Mode::Edit {
            let Some(id) = self.active() else { return };
            if self.scene.get(id).is_some_and(|o| o.armature().is_some()) {
                let ends = self.bone_world_endpoints(id, true).unwrap_or_default();
                let hits: Vec<u32> = ends.iter().enumerate().filter(|(_, e)| inside(e.0) || inside(e.1)).map(|(i, _)| i as u32).collect();
                if mode == 0 {
                    self.edit_sel.clear();
                }
                for h in &hits {
                    if mode < 0 {
                        self.edit_sel.remove(h);
                    } else {
                        self.edit_sel.insert(*h);
                    }
                }
                if let Some(last) = hits.iter().max() {
                    self.active_bone = Some(*last as usize);
                }
                return;
            }
            let w = self.scene.world_matrix(id);
            let Some(o) = self.scene.get(id) else { return };
            let (hits, edges): (Vec<u32>, Vec<[u32; 2]>) = if let Some(mesh) = o.mesh() {
                let hits: Vec<u32> = (0..mesh.verts.len() as u32)
                    .filter(|&i| inside(w.transform_point3(mesh.verts[i as usize]))).collect();
                (hits, mesh.edges())
            } else if let Some(n) = o.edit_len() {
                let hits: Vec<u32> =
                    (0..n as u32).filter(|&i| o.edit_point(i).is_some_and(|p| inside(w.transform_point3(p)))).collect();
                (hits, Vec::new())
            } else {
                return;
            };
            if mode == 0 {
                self.edit_sel.clear();
                self.edit_edges.clear();
                self.vert_order.clear();
            }
            for h in hits {
                if mode < 0 {
                    self.edit_sel.remove(&h);
                    self.vert_order.retain(|&v| v != h);
                } else if self.edit_sel.insert(h) {
                    self.vert_order.push(h);
                }
            }
            if self.sel_mode == EditSelMode::Edge {
                self.edit_edges = edges.into_iter().filter(|[a,b]| self.edit_sel.contains(a) && self.edit_sel.contains(b))
                    .map(|[a,b]| atlas_core::mesh_tools::edge_key(a,b)).collect();
                self.edit_sel = self.edit_edges.iter().flat_map(|&(a,b)| [a,b]).collect();
            }
            return;
        }
        let ids: Vec<ObjId> = self.scene.objects.iter().filter(|o| self.scene.is_obj_visible(o) && !o.locked && !o.import_helper).map(|o| o.id).collect();
        let mut hits = std::collections::HashSet::new();
        for id in ids {
            let w = self.scene.world_matrix(id);
            let hit = match self.eval(id) {
                Some((m, _)) => {
                    let step = (m.verts.len() / 2000).max(1);
                    m.verts.iter().step_by(step).any(|v| inside(w.transform_point3(*v)))
                }
                None => inside(w.w_axis.truncate()),
            };
            if hit {
                hits.insert(id);
                if let Some(o) = self.scene.get(id) {
                    if !o.group.is_empty() {
                        hits.extend(self.scene.objects.iter().filter(|other| other.group == o.group && other.visible && !other.locked).map(|other| other.id));
                    }
                }
            }
        }
        if mode == 0 { self.selection.clear(); }
        let mut hits: Vec<_> = hits.into_iter().collect();
        hits.sort_unstable();
        for h in hits {
            self.selection.retain(|&x| x != h);
            if mode >= 0 { self.selection.push(h); }
        }
    }

    /// Edit Mode overlay for a curve: the smooth centerline, the control
    /// polygon and the control points (selected ones orange).
    fn curve_overlay(&mut self, id: ObjId) -> Option<(Batch, Batch, Option<Arc<RenderMesh>>)> {
        let o = self.scene.get(id)?;
        let ObjKind::Curve(c) = &o.kind else { return None };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!("{c:?}").hash(&mut h);
        let mut s: Vec<u32> = self.edit_sel.iter().copied().collect();
        s.sort_unstable();
        s.hash(&mut h);
        7u8.hash(&mut h); // distinct from the mesh overlay key space
        let key = h.finish();
        let world = self.scene.world_matrix(id);
        if self.edit_cache.as_ref().is_none_or(|cc| cc.key != key) {
            let mut edges = Batch::lines();
            for w in c.centerline().windows(2) {
                edges.line(w[0], w[1], [1.0, 1.0, 1.0, 0.9]);
            }
            let n = c.points.len();
            for i in 0..n {
                let j = (i + 1) % n;
                if !c.closed && j == 0 {
                    break;
                }
                edges.line(c.points[i], c.points[j], [0.0, 0.0, 0.0, 0.7]);
            }
            let mut points = Batch { points: true, point_size: if self.prefs.touch { 11.0 } else { 8.0 }, depth_test: true, ..Default::default() };
            for (i, p) in c.points.iter().enumerate() {
                let col = if self.edit_sel.contains(&(i as u32)) { SELECT } else { [0.05, 0.05, 0.05, 1.0] };
                points.point(*p, col);
            }
            self.edit_cache = Some(EditCache { key, edges, points, tint: None });
        }
        let cc = self.edit_cache.as_ref().unwrap();
        let mut e = cc.edges.clone();
        let mut p = cc.points.clone();
        e.model = world;
        p.model = world;
        e.depth_test = !self.xray;
        p.depth_test = !self.xray;
        Some((e, p, None))
    }

    fn edit_overlay(&mut self) -> Option<(Batch, Batch, Option<Arc<RenderMesh>>)> {
        let id = self.active()?;
        let o = self.scene.get(id)?;
        if matches!(o.kind, ObjKind::Curve(_)) {
            return self.curve_overlay(id);
        }
        let ObjKind::Mesh(mr) = &o.kind else { return None };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        mr.cache_key().hash(&mut h);
        let mut s: Vec<u32> = self.edit_sel.iter().copied().collect();
        s.sort_unstable();
        s.hash(&mut h);
        self.sel_mode.hash(&mut h);
        let mut ee: Vec<(u32, u32)> = self.edit_edges.iter().copied().collect();
        ee.sort_unstable();
        ee.hash(&mut h);
        mr.get().seams.hash(&mut h);
        mr.get().sharp_edges.hash(&mut h);
        let key = h.finish();
        let world = self.scene.world_matrix(id);
        if self.edit_cache.as_ref().is_none_or(|c| c.key != key) {
            let m = mr.get();
            let mut edges = Batch::lines();
            for [a, b] in m.edges() {
                let k = atlas_core::mesh_tools::edge_key(a, b);
                let sel = match self.sel_mode {
                    EditSelMode::Edge => self.edit_edges.contains(&k),
                    _ => self.edit_sel.contains(&a) && self.edit_sel.contains(&b),
                };
                // Seams are red, sharp edges cyan (like Blender).
                let c = if sel {
                    SELECT
                } else if m.seams.contains(&(a.min(b), a.max(b))) {
                    [0.95, 0.15, 0.15, 1.0]
                } else if m.sharp_edges.contains(&(a.min(b), a.max(b))) {
                    [0.1, 0.85, 0.95, 1.0]
                } else {
                    [0.0, 0.0, 0.0, 0.9]
                };
                edges.line(m.verts[a as usize], m.verts[b as usize], c);
            }
            let mut points = Batch {
                points: true,
                point_size: match self.sel_mode {
                    EditSelMode::Face => 5.0,
                    EditSelMode::Edge => if self.prefs.touch { 8.0 } else { 5.0 },
                    EditSelMode::Vertex => if self.prefs.touch { 9.0 } else { 6.0 },
                },
                depth_test: true,
                ..Default::default()
            };
            match self.sel_mode {
                EditSelMode::Vertex => {
                    for (i, v) in m.verts.iter().enumerate() {
                        let c = if self.edit_sel.contains(&(i as u32)) { SELECT } else { [0.05, 0.05, 0.05, 1.0] };
                        points.point(*v, c);
                    }
                }
                EditSelMode::Edge => {
                    for [a, b] in m.edges() {
                        let k = atlas_core::mesh_tools::edge_key(a, b);
                        let mid = (m.verts[a as usize] + m.verts[b as usize]) * 0.5;
                        let c = if self.edit_edges.contains(&k) { SELECT } else { [0.05, 0.05, 0.05, 1.0] };
                        points.point(mid, c);
                    }
                }
                EditSelMode::Face => {
                    for f in &m.faces {
                        let c = if f.iter().all(|v| self.edit_sel.contains(v)) { SELECT } else { [0.05, 0.05, 0.05, 1.0] };
                        points.point(m.face_center(f), c);
                    }
                }
            }
            let sel_faces = m.selected_faces(&self.edit_sel);
            let tint = (!sel_faces.is_empty()).then(|| {
                let sub = atlas_core::mesh::Mesh::new(m.verts.clone(), sel_faces.iter().map(|&f| m.faces[f].clone()).collect());
                Arc::new(RenderMesh::build(&sub))
            });
            self.edit_cache = Some(EditCache { key, edges, points, tint });
        }
        let c = self.edit_cache.as_ref().unwrap();
        let mut e = c.edges.clone();
        let mut p = c.points.clone();
        e.model = world;
        p.model = world;
        e.depth_test = !self.xray;
        p.depth_test = !self.xray;
        Some((e, p, c.tint.clone()))
    }

    /// Dark-red overlay over masked faces in sculpt mode (cached by mesh + mask).
    fn sculpt_tint(&mut self) -> Option<(Arc<RenderMesh>, Mat4, [f32; 4])> {
        let id = self.active()?;
        let o = self.scene.get(id)?;
        let mesh = o.mesh()?;
        if !mesh.mask_any() {
            return None;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        mesh.sculpt_mask.iter().for_each(|m| ((m * 1000.0) as i32).hash(&mut h));
        let key = h.finish();
        let mesh_key = match &o.kind {
            ObjKind::Mesh(mr) => mr.cache_key(),
            _ => (0, 0),
        };
        let dirty = self.sculpt_tint.as_ref().is_none_or(|(p, k, _)| *p != mesh_key || *k != key);
        if dirty {
            let faces: Vec<Vec<u32>> = mesh
                .faces
                .iter()
                .filter(|f| !f.is_empty() && f.iter().map(|&v| mesh.mask_at(v as usize)).sum::<f32>() / f.len() as f32 > 0.05)
                .cloned()
                .collect();
            let built = (!faces.is_empty()).then(|| Arc::new(RenderMesh::build(&atlas_core::mesh::Mesh::new(mesh.verts.clone(), faces))));
            self.sculpt_tint = Some((mesh_key, key, built));
        }
        let model = self.scene.world_matrix(id);
        self.sculpt_tint.as_ref().and_then(|(_, _, b)| b.clone()).map(|b| (b, model, [0.45, 0.02, 0.02, 0.5]))
    }

    /// Everything the GPU needs for one frame.
    pub fn build_desc(&mut self, eye: &Eye, for_render: bool) -> FrameDesc {
        let weight_heatmap_mode = !for_render && self.mode == Mode::Edit && self.rig_ui.painting;
        let base_view = self.mode == Mode::Sculpt
            || (self.mode == Mode::Paint && self.paint.target == crate::paint_tool::PaintTarget::Vertex)
            || weight_heatmap_mode;
        if !base_view || self.active().is_none() {
            self.base_mesh_cache.clear();
        }
        let ids: Vec<ObjId> = self.scene.objects.iter().filter(|o| self.scene.shows(o, for_render) && o.opacity > 0.0).map(|o| o.id).collect();
        let active = self.active();
        let sel: HashSet<ObjId> = self.selection.iter().copied().collect();
        let shading = if for_render { Shading::Material } else { self.shading };
        let textured = shading == Shading::Material;
        let base_dir = self.file.as_ref().and_then(|p| p.parent().map(|p| p.to_path_buf()));
        let mut items = Vec::new();
        if self.mode == Mode::Paint {
            crate::paint_tool::validate(self);
        }
        let mut batches = Vec::new();
        let mut lights = Vec::new();
        let mut shadow_light = None;
        let mut quads = Vec::new();
        let mut extras = Batch::lines();
        let mut particles = Vec::new();
        let mut owners: Vec<ObjId> = Vec::new();
        let mut owner = 0;
        for id in ids {
            // Items pushed so far belong to the previous object (motion blur).
            owners.resize(items.len(), owner);
            owner = id;
            let w = self.scene.world_matrix(id);
            let selected = if for_render {
                0
            } else if Some(id) == active {
                2
            } else if sel.contains(&id) {
                1
            } else {
                0
            };
            let o = self.scene.get(id).unwrap().clone();
            let ocol = if selected > 0 { SELECT } else { [0.0, 0.0, 0.0, 1.0] };
            match &o.kind {
                ObjKind::Mesh(_) | ObjKind::Curve(_) | ObjKind::Text(_) | ObjKind::Meta(_) => {
                    // A baked fluid draws as particles; its source shape only shows when selected.
                    if o.fluid_points(self.frame).is_some() {
                        crate::ui_sim::draw_fluid(&o, self.frame, eye, &mut particles);
                        if for_render || selected == 0 {
                            continue;
                        }
                    }
                    // Smooth shaded weight heatmap override when Weight Painting is active on this skinned mesh.
                    let weight_heatmap_bone: Option<String> = if weight_heatmap_mode && Some(id) == active {
                        o.skin.as_ref().and_then(|s| {
                            self.rig_ui.weight_bone.clone().or_else(|| {
                                self.scene
                                    .get(s.armature)
                                    .and_then(|a| a.armature())
                                    .and_then(|a| a.bones.first())
                                    .map(|b| b.name.clone())
                            })
                        })
                    } else {
                        None
                    };
                    if let (Some(bone_name), Some(m), Some(skin)) = (&weight_heatmap_bone, o.mesh_ref(), o.skin.as_ref()) {
                        let rm = self.base_mesh_cache.get_for_weight_heatmap(
                            id,
                            m,
                            skin,
                            bone_name,
                            self.rig_ui.weight_rev,
                        );
                        items.push(DrawItem {
                            mesh: rm,
                            model: w,
                            color: [1.0, 1.0, 1.0, 1.0],
                            cast_shadow: o.cast_shadow,
                            receive_shadow: o.receive_shadow,
                            metallic: 0.0,
                            roughness: 0.72,
                            emission: 0.0,
                            toon: false,
                            toon_style: Default::default(),
                            pure_emission: false,
                            uv_transform: [1.0, 1.0, 0.0, 0.0],
                            bump: 0.0,
                            base_tex: None,
                            norm_tex: None,
                            emit_tex: None,
                            surface: crate::render::SurfaceDraw::default(),
                            selected: 0,
                            wire: None,
                        });
                        continue;
                    }

                    // Sculpting and vertex painting edit the base mesh directly.
                    let use_base = !for_render && base_view && Some(id) == active && !weight_heatmap_mode;
                    let edit = !for_render && self.mode == Mode::Edit && Some(id) == active;
                    let (eff_mat, fx_glsl) = if o.has_surface_fx() {
                        match self.effective_object_material(id, for_render || !textured) {
                            Some((m, g)) => (Some(m), g),
                            None => (None, None),
                        }
                    } else {
                        (None, None)
                    };

                    // Multi-material per-face slot rendering: emit one DrawItem per active material slot.
                    let slot_batches = if !use_base && !o.extra_materials.is_empty() {
                        self.eval_slot_meshes(id)
                    } else {
                        None
                    };
                    if let Some(batches_by_slot) = slot_batches {
                        for (slot_idx, slot_rm) in batches_by_slot.iter() {
                            let mat = if *slot_idx == 0 {
                                eff_mat.as_ref().unwrap_or(&o.material)
                            } else {
                                o.material_at(*slot_idx)
                            };
                            let mut color = mat.base_color;
                            if shading == Shading::Solid && !for_render {
                                color[3] = color[3].max(0.999);
                            }
                            color[3] *= o.opacity.clamp(0.0, 1.0);
                            if color[3] <= 0.0 {
                                continue;
                            }
                            let (bt, nt, et) = if textured {
                                let live = if for_render || *slot_idx != 0 {
                                    None
                                } else {
                                    self.paint.live_draw_image(id, &mat.base_tex.key())
                                };
                                (
                                    live.or_else(|| self.tex_cache.get(&mat.base_tex, base_dir.as_deref())),
                                    self.tex_cache.get_normal(&mat.normal_tex, base_dir.as_deref()),
                                    self.tex_cache.get(&mat.emit_tex, base_dir.as_deref()),
                                )
                            } else {
                                (None, None, None)
                            };
                            let mut surface = crate::render::SurfaceDraw::of(mat, &mut self.tex_cache, base_dir.as_deref(), textured);
                            if textured && *slot_idx == 0 {
                                if let Some((glsl, knobs)) = &fx_glsl {
                                    surface.glsl_mat = Some(glsl.clone());
                                    surface.fx_knobs = *knobs;
                                }
                            }
                            items.push(DrawItem {
                                mesh: slot_rm.clone(),
                                model: w,
                                color,
                                cast_shadow: o.cast_shadow,
                                receive_shadow: o.receive_shadow,
                                metallic: mat.metallic,
                                roughness: mat.roughness,
                                emission: mat.emission,
                                toon: mat.toon,
                                toon_style: mat.toon_style.clone(),
                                pure_emission: mat.pure_emission,
                                uv_transform: mat.uv_transform,
                                bump: mat.bump,
                                base_tex: bt,
                                norm_tex: nt,
                                emit_tex: et,
                                surface,
                                selected: if edit { 0 } else { selected },
                                wire: None,
                            });
                        }
                        if o.video.is_some() {
                            if let Some((mesh, rm)) = self.eval(id) {
                                if let Some(q) = self.video_quad(id, rm, &mesh) {
                                    quads.push(q);
                                }
                            }
                        }
                        continue;
                    }

                    let rm = if use_base {
                        match o.mesh_ref() {
                            Some(m) if self.mode == Mode::Paint && self.paint.target == crate::paint_tool::PaintTarget::Vertex => {
                                self.base_mesh_cache.get_for_vpaint(id, m)
                            }
                            Some(m) => self.base_mesh_cache.get(id, m),
                            None => continue,
                        }
                    } else {
                        let Some((_, rm)) = self.eval(id) else { continue };
                        rm
                    };
                    let mat = eff_mat.as_ref().unwrap_or(&o.material);
                    let mut color = mat.base_color;
                    if shading == Shading::Solid && !for_render {
                        color[3] = color[3].max(0.999);
                    }
                    color[3] *= o.opacity.clamp(0.0, 1.0);
                    if color[3] <= 0.0 { continue; }
                    let (bt, nt, et) = if textured {
                        // A texture being painted streams incremental dirty-rect patches straight from its canvas.
                        let live = if for_render { None } else { self.paint.live_draw_image(id, &mat.base_tex.key()) };
                        (
                            live.or_else(|| self.tex_cache.get(&mat.base_tex, base_dir.as_deref())),
                            self.tex_cache.get_normal(&mat.normal_tex, base_dir.as_deref()),
                            self.tex_cache.get(&mat.emit_tex, base_dir.as_deref()),
                        )
                    } else {
                        if !for_render && Some(id) == active {
                            self.paint.mark_live_needs_full();
                        }
                        (None, None, None)
                    };
                    let mut surface = crate::render::SurfaceDraw::of(mat, &mut self.tex_cache, base_dir.as_deref(), textured);
                    if textured {
                        if let Some((glsl, knobs)) = fx_glsl {
                            surface.glsl_mat = Some(glsl);
                            surface.fx_knobs = knobs;
                        }
                    }
                    items.push(DrawItem {
                        mesh: rm.clone(),
                        model: w,
                        color,
                        cast_shadow: o.cast_shadow,
                        receive_shadow: o.receive_shadow,
                        metallic: mat.metallic,
                        roughness: mat.roughness,
                        emission: mat.emission,
                        toon: mat.toon,
                        toon_style: mat.toon_style.clone(),
                        pure_emission: mat.pure_emission,
                        uv_transform: mat.uv_transform,
                        bump: mat.bump,
                        base_tex: bt,
                        norm_tex: nt,
                        emit_tex: et,
                        surface,
                        selected: if edit { 0 } else { selected },
                        wire: None,
                    });
                    if o.video.is_some() {
                        let quad = self.eval(id).and_then(|(mesh, _)| self.video_quad(id, rm, &mesh));
                        if let Some(q) = quad {
                            quads.push(q);
                        }
                    }
                }
                ObjKind::Light(l) => {
                    let pos = w.w_axis.truncate();
                    let z = w.z_axis.truncate().normalize_or(Vec3::Z);
                    let power = l.power * o.opacity.clamp(0.0, 1.0) * o.light_fx.flicker.factor(self.frame, self.scene.fps as f32);
                    let col = [l.color[0] * power, l.color[1] * power, l.color[2] * power];
                    if l.kind != LightKind::Point && lights.len() < 8 &&
                        (self.scene.look.shadow_light == Some(id) || (self.scene.look.shadow_light.is_none() && shadow_light.is_none())) {
                        shadow_light = Some(lights.len());
                    }
                    lights.push(match l.kind {
                        LightKind::Sun => GpuLight { pos: [z.x, z.y, z.z, 0.0], color: [col[0], col[1], col[2], 0.0], dir: [0.0; 3], ..Default::default() },
                        LightKind::Point => GpuLight { pos: [pos.x, pos.y, pos.z, 1.0], color: [col[0], col[1], col[2], 0.0], dir: [0.0; 3], ..Default::default() },
                        LightKind::Spot => GpuLight {
                            pos: [pos.x, pos.y, pos.z, 2.0],
                            color: [col[0], col[1], col[2], (l.spot_angle.to_radians() * 0.5).cos()],
                            dir: [-z.x, -z.y, -z.z],
                            gobo: if o.light_fx.gobo == Gobo::None { [0.0; 3] } else {
                                [o.light_fx.gobo.code() as f32, o.light_fx.gobo_scale.clamp(0.2, 8.0), (l.spot_angle.to_radians() * 0.5).tan().max(0.01)]
                            },
                            gobo_u: {
                                let x = w.x_axis.truncate().normalize_or(Vec3::X);
                                (Quat::from_axis_angle(z, o.light_fx.gobo_rotation.to_radians()) * x).to_array()
                            },
                        },
                    });
                    if !for_render && l.kind != LightKind::Point {
                        let c = if selected > 0 { SELECT } else { [0.1, 0.1, 0.1, 1.0] };
                        extras.line(pos, pos - z * 2.0, c);
                    }
                }
                ObjKind::Camera(c) => {
                    if !for_render {
                        let s = 0.5;
                        let f = self.scene.camera_format(id);
                        let (tx, ty) = atlas_core::cam_format::half_tans(c.fov_deg, f.width, f.height, f.sensor_fit);
                        let (hw, hh) = (tx * 2.0 * s, ty * 2.0 * s);
                        let pts = [Vec3::new(-hw, -hh, -2.0 * s), Vec3::new(hw, -hh, -2.0 * s), Vec3::new(hw, hh, -2.0 * s), Vec3::new(-hw, hh, -2.0 * s)];
                        let (_, r, t) = w.to_scale_rotation_translation();
                        let m = Mat4::from_rotation_translation(r, t);
                        let col = if Some(id) == self.scene.active_camera && selected == 0 { [0.2, 0.2, 0.2, 1.0] } else { ocol };
                        for i in 0..4 {
                            extras.line(m.transform_point3(Vec3::ZERO), m.transform_point3(pts[i]), col);
                            extras.line(m.transform_point3(pts[i]), m.transform_point3(pts[(i + 1) % 4]), col);
                        }
                        // Up triangle so you can tell which side is up.
                        let up = [Vec3::new(-hw * 0.5, hh * 1.1, -2.0 * s), Vec3::new(hw * 0.5, hh * 1.1, -2.0 * s), Vec3::new(0.0, hh * 1.6, -2.0 * s)];
                        for i in 0..3 {
                            extras.line(m.transform_point3(up[i]), m.transform_point3(up[(i + 1) % 3]), col);
                        }
                    }
                }
                ObjKind::Empty => {
                    if !for_render && !(o.import_helper && selected == 0) {
                        let c = if selected > 0 { SELECT } else { [0.0, 0.0, 0.0, 1.0] };
                        if o.sim.is_empty() {
                            for a in Vec3::AXES {
                                extras.line(w.transform_point3(-a), w.transform_point3(a), c);
                            }
                        } else {
                            crate::ui_sim::draw_helper(self, &o, &w, selected, &mut extras);
                        }
                    }
                }
                ObjKind::Armature(_) => {
                    // Bones draw in rig_batches() below (on top of meshes).
                }
                ObjKind::CollectionInstance(_) => {
                    // The members of the collection, drawn again at this transform.
                    for (mid, mw) in self.scene.instance_items(id) {
                        let Some(mo) = self.scene.get(mid).cloned() else { continue };
                        if for_render && !mo.render {
                            continue;
                        }
                        let Some((_, rm)) = self.eval(mid) else { continue };
                        let mut color = mo.material.base_color;
                        if shading == Shading::Solid && !for_render {
                            color[3] = color[3].max(0.999);
                        }
                        let (bt, nt, et) = if textured {
                            (
                                self.tex_cache.get(&mo.material.base_tex, base_dir.as_deref()),
                                self.tex_cache.get(&mo.material.normal_tex, base_dir.as_deref()),
                                self.tex_cache.get(&mo.material.emit_tex, base_dir.as_deref()),
                            )
                        } else {
                            (None, None, None)
                        };
                        items.push(DrawItem {
                            mesh: rm,
                            model: mw,
                            color,
                            cast_shadow: mo.cast_shadow,
                            receive_shadow: mo.receive_shadow,
                            metallic: mo.material.metallic,
                            roughness: mo.material.roughness,
                            emission: mo.material.emission,
                            toon: mo.material.toon,
                            toon_style: mo.material.toon_style.clone(),
                            pure_emission: mo.material.pure_emission,
                            uv_transform: mo.material.uv_transform,
                            bump: mo.material.bump,
                            base_tex: bt,
                            norm_tex: nt,
                            emit_tex: et,
                            surface: crate::render::SurfaceDraw::of(&mo.material, &mut self.tex_cache, base_dir.as_deref(), textured),
                            selected,
                            wire: None,
                        });
                    }
                    if !for_render {
                        let c = if selected > 0 { SELECT } else { [0.0, 0.0, 0.0, 1.0] };
                        for a in Vec3::AXES {
                            extras.line(w.transform_point3(-a * 0.5), w.transform_point3(a * 0.5), c);
                        }
                    }
                }
                ObjKind::Pencil(p) => {
                    let ghosts = !for_render && Some(id) == active && self.mode == Mode::Draw;
                    crate::pencil_tool::draw(p, &w, eye, self.frame, ghosts, &mut particles);
                    if !for_render && selected > 0 && self.mode != Mode::Draw {
                        if let Some((lo, hi)) = crate::pencil_tool::world_bounds(&o, &w) {
                            let c = [SELECT[0], SELECT[1], SELECT[2], 0.6];
                            for i in 0..12usize {
                                let (a, b) = [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)][i];
                                let corner = |k: usize| Vec3::new(if k & 1 == 0 { lo.x } else { hi.x }, if k & 2 == 0 { lo.y } else { hi.y }, if k & 4 == 0 { lo.z } else { hi.z });
                                extras.line(corner(a), corner(b), c);
                            }
                        }
                    }
                }
                ObjKind::Lattice(l) => {
                    if !for_render {
                        let c = if selected > 0 { SELECT } else { [0.0, 0.0, 0.0, 1.0] };
                        for (a, b) in l.segments() {
                            extras.line(w.transform_point3(a), w.transform_point3(b), c);
                        }
                    }
                }
                ObjKind::Emitter(_) => {
                    crate::ui_fx::draw_emitter(
                        self,
                        id,
                        crate::ui_fx::EmitterDraw { w: &w, eye, for_render, selected, extras: &mut extras, particles: &mut particles },
                    );
                }
            }
        }
        owners.resize(items.len(), owner);
        let mut post = self.post_desc(eye, for_render);
        if let Some(p) = post.as_mut() {
            p.motion = self.motion_desc(eye, for_render, &items, &owners);
        }
        let world = self.scene.world.clone();
        let mut lighting = self.scene.effective_look();
        let perf = self.perf();
        if !for_render {
            // The view never pays for more than the quality profile allows.
            perf.limit_look(&mut lighting);
        }
        let lod_budget = if !for_render && self.mode == Mode::Object && self.camera_moving() && !self.prefs.sharp_moving { perf.moving_tris } else { 0 };
        let mut tint = Vec::new();
        if !for_render && self.mode == Mode::Edit && !self.rig_ui.painting {
            if let Some((e, p, t)) = self.edit_overlay() {
                let model = e.model;
                batches.push(e);
                batches.push(p);
                if let Some(t) = t {
                    tint.push((t, model, [1.0, 0.55, 0.1, 0.28]));
                }
            }
        }
        if !for_render && self.mode == Mode::Sculpt && self.sculpt.show_mask {
            if let Some(t) = self.sculpt_tint() {
                tint.push(t);
            }
        }
        if !for_render {
            tint.extend(crate::onion::ghosts(self));
        }
        if !for_render {
            batches.extend(self.rig_batches());
            batches.extend(self.auto_rig_batches());
            // 3D cursor.
            let c = self.scene.cursor;
            let k = eye.units_per_px(c) * 12.0;
            let mut cur = Batch { depth_test: false, ..Batch::lines() };
            for (i, a) in Vec3::AXES.iter().enumerate() {
                let col = if i == 2 { [0.9, 0.9, 0.9, 1.0] } else { [0.9, 0.2, 0.2, 1.0] };
                cur.line(c - *a * k, c + *a * k, col);
            }
            batches.push(cur);
            batches.insert(0, extras);
        }
        if lights.is_empty() && world.default_light {
            let d = Vec3::new(0.35, -0.45, 0.82).normalize();
            if self.scene.look.shadow_light.is_none() { shadow_light = Some(0); }
            lights.push(GpuLight { pos: [d.x, d.y, d.z, 0.0], color: [3.0, 3.0, 3.0, 0.0], dir: [0.0; 3], ..Default::default() });
        }
        let gamma = |c: f32| c.max(0.0).powf(1.0 / 2.2);
        let background = if shading == Shading::Material || for_render {
            let a = if for_render && self.scene.render.transparent { 0.0 } else { 1.0 };
            [gamma(world.color[0]), gamma(world.color[1]), gamma(world.color[2]), a]
        } else if self.prefs.dark {
            [0.235, 0.235, 0.235, 1.0]
        } else {
            [0.62, 0.62, 0.64, 1.0]
        };
        FrameDesc {
            view: eye.view,
            proj: eye.proj,
            cam_pos: eye.pos,
            items,
            quads,
            tint,
            batches,
            particles,
            lights,
            panorama: self.tex_cache.get(&self.scene.look.panorama, base_dir.as_deref()),
            lighting,
            shadow_light,
            ambient: [
                world.color[0] + world.ambient * 0.15,
                world.color[1] + world.ambient * 0.15,
                world.color[2] + world.ambient * 0.15,
            ],
            background,
            shading,
            xray: self.xray && !for_render,
            grid: self.show_grid && !for_render && !self.camera_view,
            outline: !for_render,
            outline_width: self.prefs.overlays.outline_width(),
            wire_on_top: !for_render && self.prefs.overlays.wire_on_top,
            face_orient: !for_render && self.prefs.overlays.face_orientation,
            matcap: if for_render { 0 } else { self.prefs.overlays.matcap },
            grid_scale: 10.0_f32.powf(((self.view.target.length() + self.view.dist) / 30.0).max(1.0).log10().ceil()),
            post,
            cull: !for_render,
            lod_budget,
        }
    }
}

/// Draw the viewport into `ui` (fills the available space).
/// egui clears press_origin on release, so retain it for the whole stroke.
fn knife_segment(start: &mut Option<Pos2>, ctx: &egui::Context, response: &egui::Response) -> Option<(Pos2, Pos2)> {
    if response.drag_started_by(egui::PointerButton::Primary) {
        *start = ctx.input(|i| i.pointer.press_origin());
    }
    if response.drag_stopped_by(egui::PointerButton::Primary) {
        return start.take().zip(ctx.input(|i| i.pointer.interact_pos()));
    }
    None
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let rect = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    let ctx = ui.ctx().clone();
    let size = Vec2::new(rect.width().max(1.0), rect.height().max(1.0));
    let rmin = v2(rect.min);

    // Camera for this frame.
    let mut frame_rect = None;
    let eye = if app.camera_view {
        match app.camera_matrices(size.x / size.y, 0.9) {
            Some((v, p)) => {
                let ra = app.scene.render_format().aspect();
                let (fw, fh) = atlas_core::cam_format::frame_size_in_view(size.x, size.y, ra, 0.9);
                frame_rect = Some(Rect::from_center_size(rect.center(), egui::vec2(fw, fh)));
                Eye::from_matrices(v, p, false, rmin, size)
            }
            None => {
                app.camera_view = false;
                app.view.eye(rmin, size)
            }
        }
    } else {
        app.view.eye(rmin, size)
    };
    app.note_view(&ctx, eye.view);
    app.last_eye = Some(eye);
    app.ui_state.ux.viewport = Some(rect);

    let (mods, pointer, primary_down) = ctx.input(|i| (i.modifiers, i.pointer.latest_pos(), i.pointer.primary_down()));
    // A finger that just lifted has no pointer position any more: keep the
    // place where it pressed so the tap can still pick what is under it.
    let pointer = pointer.or_else(|| resp.interact_pointer_pos());
    let hovered = resp.hovered() || resp.dragged();
    let (pinch, touches_active) = ctx.input(|i| (i.multi_touch(), i.any_touches()));
    let pinch_id = ui.scope_id().with("pinch_owns_touch");
    let pinch_owns_touch = ctx.data_mut(|data| {
        let owns_touch = data.get_temp::<bool>(pinch_id).unwrap_or(false) || pinch.is_some();
        // The first finger also produces primary-pointer events. Consume the
        // release frame before letting a new single-finger gesture orbit.
        data.insert_temp(pinch_id, owns_touch && touches_active);
        owns_touch
    });
    if pinch_owns_touch {
        crate::ui_rig::cancel_weight_stroke(app);
        crate::ui_rig::end_rig_handle_drag(app, true);
        app.sculpt_stroke = None;
        crate::paint_tool::cancel_stroke(app);
        app.box_sel = None;
        if app.xform.as_ref().is_some_and(|xform| xform.from_gizmo) {
            app.cancel_xform();
        }
    }
    if hovered && app.xform.is_none() {
        if let Some(pinch) = pinch {
            if pinch.zoom_delta != 1.0 || pinch.translation_delta != egui::Vec2::ZERO {
                leave_camera_view(app);
                app.view.zoom(1.0 / pinch.zoom_delta);
                app.view.pan(Vec2::new(pinch.translation_delta.x, pinch.translation_delta.y), size.y);
            }
        }
    }

    // ---------------------------------------------------------- modal transform
    if app.xform.is_some() {
        if let Some(p) = pointer.filter(|_| !pinch_owns_touch) {
            app.xform.as_mut().unwrap().mouse = v2(p);
        }
        let mut cancel = false;
        let mut confirm = false;
        let from_gizmo = app.xform.as_ref().unwrap().from_gizmo;
        let edit_mode = app.mode == Mode::Edit;
        // Mouse wheel resizes the proportional influence while moving.
        let wheel = ctx.input(|i| i.smooth_scroll_delta.y);
        if wheel != 0.0 && app.xform.as_ref().is_some_and(|x| !x.prop_start.is_empty()) {
            app.mt.prop_radius = (app.mt.prop_radius * (1.0 + wheel * 0.002).clamp(0.5, 2.0)).clamp(0.01, 1000.0);
        }
        ctx.input_mut(|i| {
            let x = app.xform.as_mut().unwrap();
            // G pressed again while moving vertices: slide along the edges.
            if edit_mode && !x.from_gizmo && x.kind == XKind::Move && x.op == crate::mesh_tools::XOp::Transform && i.consume_key(egui::Modifiers::NONE, egui::Key::G) {
                x.op = crate::mesh_tools::XOp::Slide;
                x.start_mouse = x.mouse;
                x.numeric.clear();
            }
            for (k, ax) in [(egui::Key::X, 0), (egui::Key::Y, 1), (egui::Key::Z, 2)] {
                if i.consume_key(egui::Modifiers::NONE, k) {
                    x.custom_axis = None;
                    x.axis = if x.axis == Some(ax) { None } else { Some(ax) };
                }
            }
            for ev in &i.events {
                if let egui::Event::Text(t) = ev {
                    for ch in t.chars() {
                        if ch.is_ascii_digit() || ch == '.' || (ch == '-' && x.numeric.is_empty()) {
                            x.numeric.push(ch);
                        }
                    }
                }
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace) {
                x.numeric.pop();
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                cancel = true;
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
                confirm = true;
            }
        });
        if !from_gizmo {
            if !pinch_owns_touch && (resp.clicked() || ctx.input(|i| i.pointer.primary_pressed()) && hovered) {
                confirm = true;
            }
            if resp.secondary_clicked() || ctx.input(|i| i.pointer.secondary_pressed()) {
                cancel = true;
            }
        } else if !primary_down {
            confirm = true;
        }
        if cancel {
            app.cancel_xform();
        } else {
            app.update_xform(app.snap ^ (mods.command || mods.ctrl));
            if confirm {
                app.confirm_xform();
            }
        }
        ctx.request_repaint();
    } else if app.rig_ui.handle_drag.is_some() {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            crate::ui_rig::end_rig_handle_drag(app, true);
        } else if !primary_down || pinch_owns_touch {
            crate::ui_rig::end_rig_handle_drag(app, pinch_owns_touch);
        } else {
            let d = resp.drag_delta();
            if d != egui::Vec2::ZERO {
                crate::ui_rig::update_rig_handle_drag(app, &eye, Vec2::new(d.x, d.y));
            }
        }
        ctx.request_repaint();
    } else if app.ui_state.ux.tool != crate::ux::DrawTool::None {
        if !pinch_owns_touch {
            crate::ux::tool_input(app, &ctx, &resp, &eye);
        }
    } else if app.rig_ui.painting && app.mode == Mode::Edit {
        if !pinch_owns_touch { crate::ui_rig::weight_input(app, &ctx, &resp, &eye, size); }
    } else if app.mode == Mode::Sculpt {
        if !pinch_owns_touch {
            crate::sculpt_tool::viewport_input(app, ui, &ctx, rect, &resp, &eye, size);
        }
    } else if app.mode == Mode::Paint {
        if !pinch_owns_touch {
            crate::paint_tool::viewport_input(app, &ctx, rect, &resp, &eye, size);
        }
    } else if app.mode == Mode::Draw {
        if !pinch_owns_touch {
            crate::pencil_tool::viewport_input(app, &ctx, rect, &resp, &eye, size);
        }
    } else {
        // The knife owns the entire gesture, including its release frame.
        let knife_owns_pointer = app.knife_active;
        if app.knife_active {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || resp.secondary_clicked() {
                app.knife_active = false;
                app.knife_start = None;
            } else if let Some((p0, p1)) = knife_segment(&mut app.knife_start, &ctx, &resp) {
                if let Some(id) = app.active() {
                    if rect.contains(p0) && p0.distance(p1) > 8.0 {
                        let (o0, d0) = eye.ray(v2(p0));
                        let (o1, d1) = eye.ray(v2(p1));
                        // Works for perspective and orthographic cameras.
                        let n = (o1 - o0 + d1).cross(d0).normalize_or_zero();
                        let w = app.scene.world_matrix(id);
                        let origin = w.inverse().transform_point3(o0);
                        let normal = w.transpose().transform_vector3(n).normalize_or_zero();
                        let ab = v2(p1) - v2(p0);
                        let within = |p| eye.project(w.transform_point3(p)).is_some_and(|sp| {
                            let u = (sp - v2(p0)).dot(ab) / ab.length_squared();
                            (-0.02..=1.02).contains(&u)
                        });
                        if normal.length_squared() > 0.5 {
                            app.edit_op("Knife Cut", |mesh, _| {
                                atlas_core::mesh_tools::knife_plane(mesh, origin, normal, within);
                            });
                        }
                    }
                }
                app.knife_active = false;
            }
        }

        // ------------------------------------------------------ gizmo / select
        let mouse = pointer.map(v2);
        app.gizmo_hover = if hovered && !primary_down && !knife_owns_pointer { mouse.and_then(|m| app.hit_gizmo(&eye, m)) } else { app.gizmo_hover };
        if !pinch_owns_touch && !knife_owns_pointer && resp.drag_started_by(egui::PointerButton::Primary) && !mods.alt {
            let start = ctx.input(|i| i.pointer.press_origin()).map(v2).unwrap_or_default();
            if crate::ui_rig::try_begin_rig_handle_drag(app, &eye, start) {
                let d = resp.drag_delta();
                if d != egui::Vec2::ZERO {
                    crate::ui_rig::update_rig_handle_drag(app, &eye, Vec2::new(d.x, d.y));
                }
                ctx.request_repaint();
            } else if let Some(h) = app.hit_gizmo(&eye, start) {
                let (kind, axis) = match h {
                    Handle::Axis(k, i) => (k, Some(i)),
                    Handle::Center(k) => (k, None),
                };
                app.begin_xform(kind, axis, start, true);
                // Right after Extrude (touch): moving goes along the faces' normal.
                let along = match &app.extrude_axis {
                    Some((a, sel)) if kind == XKind::Move && app.mode == Mode::Edit && *sel == app.edit_sel => Some(*a),
                    _ => None,
                };
                if along.is_none() && kind == XKind::Move {
                    app.extrude_axis = None;
                }
                if let Some(x) = app.xform.as_mut() {
                    x.mouse = mouse.unwrap_or(start);
                    if let Some(a) = along {
                        x.custom_axis = Some(a);
                        x.axis = None;
                    }
                }
                app.update_xform(app.snap ^ (mods.command || mods.ctrl));
                ctx.request_repaint();
            } else if !app.prefs.touch || (app.tool == Tool::Select && app.multi_select) {
                // Touch: dragging on empty space orbits; the box only comes
                // with multi-select on.
                app.box_sel = Some(p2(start));
            }
        }
        let placing_drag = app.place_on_tap && app.mode == Mode::Object && app.xform.is_none() && !pinch_owns_touch && !knife_owns_pointer && place_drag(app, &ctx, &resp, &eye, pointer);
        if app.xform.is_none() && !knife_owns_pointer {
            // ------------------------------------------------------ navigation
            let drag = resp.drag_delta();
            if resp.dragged() && drag != egui::Vec2::ZERO {
                let d = Vec2::new(drag.x, drag.y);
                if resp.dragged_by(egui::PointerButton::Middle) {
                    leave_camera_view(app);
                    if mods.shift {
                        app.view.pan(d, size.y);
                    } else if mods.ctrl || mods.command {
                        app.view.zoom(1.0 + d.y * 0.01);
                    } else {
                        app.view.orbit(d);
                    }
                } else if resp.dragged_by(egui::PointerButton::Secondary) {
                    leave_camera_view(app);
                    app.view.pan(d, size.y);
                } else if !pinch_owns_touch && resp.dragged_by(egui::PointerButton::Primary) && (mods.alt || app.prefs.touch) && app.box_sel.is_none() && !placing_drag {
                    leave_camera_view(app);
                    app.view.orbit(d);
                }
            }
            if hovered && !pinch_owns_touch {
                let (scroll, zoom) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
                if scroll != 0.0 {
                    leave_camera_view(app);
                    app.view.zoom((1.0 - scroll * 0.0015).clamp(0.5, 1.5));
                }
                if zoom != 1.0 {
                    leave_camera_view(app);
                    app.view.zoom(1.0 / zoom);
                }
            }

        }
        if let Some(start) = app.box_sel {
            if let Some(m) = pointer {
                let r = Rect::from_two_pos(start, m);
                if !primary_down {
                    let mode = if mods.ctrl || mods.command { -1 } else if mods.shift || app.multi_select { 1 } else { 0 };
                    app.box_select(&eye, r, mode);
                    app.box_sel = None;
                }
            } else {
                app.box_sel = None;
            }
        }
        if !pinch_owns_touch && !knife_owns_pointer && resp.clicked() && !mods.alt {
            if let Some(m) = mouse {
                if app.place_on_tap && app.mode == Mode::Object {
                    place_at(app, &eye, m, true);
                } else if app.mode == Mode::Pose {
                    match app.active_armature_id().and_then(|aid| app.pick_bone(&eye, m, aid, false)) {
                        Some(b) => {
                            if mods.shift {
                                if !app.pose_sel.remove(&b) {
                                    app.pose_sel.insert(b);
                                }
                            } else {
                                app.pose_sel = [b].into_iter().collect();
                            }
                            app.active_bone = Some(b);
                        }
                        None if !mods.shift => {
                            app.pose_sel.clear();
                            app.active_bone = None;
                        }
                        None => {}
                    }
                } else if app.mode == Mode::Edit && app.active_armature_id().is_some() {
                    match app.active_armature_id().and_then(|aid| app.pick_bone(&eye, m, aid, true)) {
                        Some(b) => {
                            let b = b as u32;
                            if mods.shift {
                                if !app.edit_sel.remove(&b) {
                                    app.edit_sel.insert(b);
                                }
                            } else {
                                app.edit_sel = [b].into_iter().collect();
                            }
                            app.active_bone = Some(b as usize);
                        }
                        None if !mods.shift => {
                            app.edit_sel.clear();
                            app.active_bone = None;
                        }
                        None => {}
                    }
                } else if app.mode == Mode::Edit {
                    match app.sel_mode {
                        EditSelMode::Edge => {
                            if let Some(edge) = app.pick_edge(&eye, m) {
                                if mods.shift || app.multi_select {
                                    if app.edit_edges.contains(&edge) {
                                        app.edit_edges.remove(&edge);
                                    } else {
                                        app.edit_edges.insert(edge);
                                    }
                                } else {
                                    app.edit_edges.clear();
                                    app.edit_edges.insert(edge);
                                }
                                app.edit_sel.clear();
                                for &(u, v) in &app.edit_edges {
                                    app.edit_sel.insert(u);
                                    app.edit_sel.insert(v);
                                }
                            } else if !(mods.shift || app.multi_select) {
                                app.edit_edges.clear();
                                app.edit_sel.clear();
                            }
                        }
                        EditSelMode::Vertex => {
                            match app.pick_edit(&eye, m) {
                                Some(vs) => {
                                    if mods.shift || app.multi_select {
                                        let all = vs.iter().all(|v| app.edit_sel.contains(v));
                                        for v in &vs {
                                            if all {
                                                app.edit_sel.remove(v);
                                                app.vert_order.retain(|x| x != v);
                                            } else {
                                                app.edit_sel.insert(*v);
                                                if !app.vert_order.contains(v) {
                                                    app.vert_order.push(*v);
                                                }
                                            }
                                        }
                                    } else {
                                        app.edit_sel = vs.iter().copied().collect();
                                        app.vert_order = vs.clone();
                                    }
                                }
                                None if !(mods.shift || app.multi_select) => {
                                    app.edit_sel.clear();
                                    app.vert_order.clear();
                                }
                                None => {}
                            }
                        }
                        EditSelMode::Face => {
                            match app.pick_edit(&eye, m) {
                                Some(vs) => {
                                    if mods.shift || app.multi_select {
                                        let all = vs.iter().all(|v| app.edit_sel.contains(v));
                                        for v in vs {
                                            if all {
                                                app.edit_sel.remove(&v);
                                            } else {
                                                app.edit_sel.insert(v);
                                            }
                                        }
                                    } else {
                                        app.edit_sel = vs.into_iter().collect();
                                    }
                                }
                                None if !(mods.shift || app.multi_select) => app.edit_sel.clear(),
                                None => {}
                            }
                        }
                    }
                } else {
                    match app.pick_object(&eye, m) {
                        Some(id) if mods.shift || app.multi_select => app.toggle_select(id),
                        Some(id) => app.select_model(id),
                        None if !(mods.shift || app.multi_select) => app.selection.clear(),
                        None => {}
                    }
                }
            }
        }
        if resp.long_touched() && !pinch_owns_touch {
            // Press and hold on a touch screen: pie menu under the finger.
            if let Some(p) = pointer {
                crate::ux::open_pie_touch(app, &ctx, p);
            }
        } else if resp.secondary_clicked() && !knife_owns_pointer {
            app.ui_state.ctx_menu_at = pointer;
        }
        if !pinch_owns_touch && resp.double_clicked() {
            if app.mode == Mode::Edit && app.sel_mode == EditSelMode::Edge {
                if let Some(m) = mouse {
                    if let Some(edge) = app.pick_edge(&eye, m) {
                        if mods.alt {
                            app.edit_edges = [edge].into_iter().collect();
                            app.select_edge_ring();
                        } else {
                            app.edit_edges = [edge].into_iter().collect();
                            app.select_edge_loop();
                        }
                    }
                }
            } else if app.mode == Mode::Object && app.pick_object(&eye, mouse.unwrap_or_default()).is_some() {
                if app.active_object().is_some_and(|o| o.edit_len().is_some()) {
                    app.toggle_edit();
                } else if app.active_object().is_some_and(|o| o.armature().is_some()) {
                    app.toggle_pose();
                }
            }
        }
    }

    // ---------------------------------------------------------- render request
    let mut render_req = None;
    if app.render_ready() {
        if let Some(job) = app.render_job.as_mut() {
            job.waiting = true;
        }
        app.rq.mark_requested(app.frames_seen());
        let (w, h) = app.scene.render_size();
        let samples = app.scene.render.samples;
        let aspect = w as f32 / h as f32;
        // Progressive pass: the scene is evaluated inside the shutter time and
        // the camera is shifted a little; everything is put back right after.
        let (prog, jit) = app.pass_jitter();
        let base_frame = app.frame;
        if jit.time != 0.0 {
            app.scene.apply_animation(base_frame + jit.time);
        }
        let turntable = app.render_job.as_ref().and_then(|j| j.turntable.clone());
        let reye = if let Some(tt) = turntable {
            tt.eye(w as f32, h as f32)
        } else {
            match app.camera_matrices(aspect, 1.0) {
                Some((v, p)) => {
                    let (v, p) = app.jitter_matrices(v, p, w as f32, h as f32, &prog, &jit);
                    Eye::from_matrices(v, p, false, Vec2::ZERO, Vec2::new(w as f32, h as f32))
                }
                None => app.view.eye(Vec2::ZERO, Vec2::new(w as f32, h as f32)),
            }
        };
        let mut d = app.build_desc(&reye, true);
        if app.lens_dof_active() {
            if let Some(p) = d.post.as_mut() {
                p.dof = None;
            }
        }
        if jit.time != 0.0 {
            app.scene.apply_animation(base_frame);
        }
        render_req = Some((d, w, h, samples));
    }

    // ---------------------------------------------------------- paint
    let prep_start = std::time::Instant::now();
    let mut desc = app.build_desc(&eye, false);
    let prep = prep_start.elapsed().as_secs_f32() * 1000.0;
    app.health.prep_ms = if app.health.prep_ms == 0.0 { prep } else { app.health.prep_ms * 0.8 + prep * 0.2 };
    if !app.prefs.view_effects {
        desc.particles.retain(|p| p.keep);
    }
    app.health.drawn = crate::stability::Drawn {
        triangles: desc.items.iter().map(|i| i.mesh.tris.len() / 33).sum(),
        particles: desc.particles.iter().map(|p| p.data.len() / 60).sum(),
    };
    let scale = crate::stability::view_scale(app);
    let trim = app.health.trim_gpu.clone();
    let gpu_name = app.health.gpu.clone();
    let stats_slot = app.health.render_stats.clone();
    let measure = app.prefs.show_stats;
    let renderer = app.renderer.clone();
    let slot = app.render_slot.clone();
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        let mut r = renderer.lock().unwrap();
        if r.is_none() {
            match Renderer::new(gl) {
                Ok(x) => *r = Some(x),
                Err(e) => {
                    *GL_ERROR.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(e);
                    return;
                }
            }
        }
        let r = r.as_mut().unwrap();
                if let Ok(mut g) = gpu_name.try_lock() {
            if g.is_empty() {
                *g = r.gpu_name.clone();
            }
        }
        if let Some((d, w, h, s)) = &render_req {
            let res = r.render_image(gl, d, *w, *h, *s).map(|px| (*w, *h, px));
            *slot.lock().unwrap() = Some(res);
        }
        let vp = info.viewport_in_pixels();
        let opts = PaintOpts {
            scale,
            dest: [vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px],
            trim: trim.swap(false, std::sync::atomic::Ordering::Relaxed),
            measure,
            smooth: crate::platform::startup_window_msaa() < 2,
        };
        r.paint(gl, &desc, [vp.width_px as f32, vp.height_px as f32], opts);
        if let Ok(mut s) = stats_slot.try_lock() {
            *s = r.stats;
        }
    });
    ui.painter().add(egui::PaintCallback { rect, callback: Arc::new(cb) });

    // ---------------------------------------------------------- 2D overlays
    let painter = ui.painter_at(rect);
    // Box-select rectangle: drawn here, after the 3D callback, so the scene
    // never covers it (mouse and touch).
    if let (Some(start), Some(m)) = (app.box_sel, pointer) {
        let r = Rect::from_two_pos(start, m);
        painter.rect(r, 0.0, Color32::from_rgba_unmultiplied(90, 160, 255, 48), Stroke::new(1.5, Color32::from_rgb(140, 190, 255)), egui::StrokeKind::Inside);
    }
    if let Some(fr) = frame_rect {
        let g = app.scene.frame_guides;
        let dim = Color32::from_black_alpha((g.mask.clamp(0.0, 1.0) * 255.0) as u8);
        for r in [
            Rect::from_min_max(rect.min, Pos2::new(rect.max.x, fr.min.y)),
            Rect::from_min_max(Pos2::new(rect.min.x, fr.max.y), rect.max),
            Rect::from_min_max(Pos2::new(rect.min.x, fr.min.y), Pos2::new(fr.min.x, fr.max.y)),
            Rect::from_min_max(Pos2::new(fr.max.x, fr.min.y), Pos2::new(rect.max.x, fr.max.y)),
        ] {
            painter.rect_filled(r, 0.0, dim);
        }
        painter.rect_stroke(fr, 0.0, Stroke::new(1.0, Color32::from_gray(200)), egui::StrokeKind::Outside);
        let guide = Stroke::new(1.0, Color32::from_white_alpha(110));
        if g.thirds {
            for k in [1.0 / 3.0, 2.0 / 3.0] {
                let x = fr.min.x + fr.width() * k;
                let y = fr.min.y + fr.height() * k;
                painter.line_segment([Pos2::new(x, fr.min.y), Pos2::new(x, fr.max.y)], guide);
                painter.line_segment([Pos2::new(fr.min.x, y), Pos2::new(fr.max.x, y)], guide);
            }
        }
        if g.safe {
            for (k, col) in [(atlas_core::cam_format::ACTION_SAFE, Color32::from_rgba_unmultiplied(255, 220, 90, 150)), (atlas_core::cam_format::TITLE_SAFE, Color32::from_rgba_unmultiplied(120, 220, 255, 150))] {
                painter.rect_stroke(Rect::from_center_size(fr.center(), fr.size() * k), 0.0, Stroke::new(1.0, col), egui::StrokeKind::Middle);
            }
        }
        let f = app.scene.render_format();
        painter.text(Pos2::new(fr.min.x + 4.0, fr.max.y - 3.0), egui::Align2::LEFT_BOTTOM, format!("{}×{}  {}", f.width, f.height, if f.preset == atlas_core::cam_format::AspectPreset::Custom { tr("Custom").to_string() } else { f.preset.label().to_string() }), egui::FontId::proportional(11.0), Color32::from_gray(210));
    }
    if !matches!(app.mode, Mode::Sculpt | Mode::Paint | Mode::Draw) && (app.mode == Mode::Object || app.xform.is_none()) {
        app.draw_gizmo(&painter, &eye);
    }
    if app.mode == Mode::Sculpt {
        crate::sculpt_tool::overlay(app, &painter);
    }
    if app.mode == Mode::Paint {
        crate::paint_tool::overlay(app, &painter);
    }
    if app.mode == Mode::Draw {
        crate::pencil_tool::overlay(app, &painter, &eye);
    }
    if app.rig_ui.painting {
        crate::ui_rig::weight_overlay(app, &painter);
    }
    crate::ui_rig::handle_overlay(app, &painter, &eye);
    crate::dopesheet::draw_paths(app, &painter, &eye);
    crate::ux::draw_marks(app, &painter, &eye, rect);
    // Light icons so lights are easy to see and click (native vector icon, zero emoji).
    for o in app.scene.objects.iter().filter(|o| app.scene.is_obj_visible(o) && matches!(o.kind, ObjKind::Light(_))) {
        if let Some(s) = eye.project(app.scene.world_matrix(o.id).w_axis.truncate()) {
            let sel = app.selection.contains(&o.id);
            crate::ui::viewport_hud::draw_light_marker(&painter, p2(s), sel, ui.visuals().dark_mode);
        }
    }
    if let Some(e) = GL_ERROR.get().and_then(|m| m.lock().unwrap().clone()) {
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, format!("{}\n{e}", tr("OpenGL error")), egui::FontId::proportional(14.0), Color32::RED);
    }

    // Contrast-safe top-left Viewport HUD (Dark & Light WCAG compliant).
    crate::ui::viewport_hud::draw_top_left_hud(app, &ctx, &painter, rect);
    crate::ui::viewport_hud::draw_isolated_pill(app, ui, rect);
    let ppp = ctx.pixels_per_point();
    crate::stability::stats_overlay(app, &painter, rect, [rect.width() * ppp, rect.height() * ppp]);

    // Modal transform help line.
    if let Some(x) = &app.xform {
        let what = match (x.op, x.kind) {
            (crate::mesh_tools::XOp::Transform, XKind::Move) => tr("Move"),
            (crate::mesh_tools::XOp::Transform, XKind::Rotate) => tr("Rotate"),
            (crate::mesh_tools::XOp::Transform, XKind::Scale) => tr("Scale"),
            (op, _) => tr(App::special_label(op)),
        };
        let axis = match (x.custom_axis, x.axis) {
            (Some(_), _) => format!(" | {}", tr("along normal")),
            (None, Some(i)) => format!(" | {} {}", tr("axis"), ["X", "Y", "Z"][i]),
            _ => String::new(),
        };
        let val = if x.numeric.is_empty() { x.value_text.clone() } else { format!("[{}]", x.numeric) };
        let help = if x.from_gizmo || crate::ui::shell::is_touch_ui(&ctx) {
            String::new()
        } else {
            format!("   {}", tr("X/Y/Z: lock axis | type a number | Ctrl: snap | Click/Enter: confirm | Esc: cancel"))
        };
        let prop = if x.prop_start.is_empty() { String::new() } else { format!(" | {} {:.2}", tr("Proportional size"), app.mt.prop_radius) };
        let text = format!("{what}{axis}: {val}{prop}{help}");
        crate::ui::viewport_hud::draw_modal_banner(&ctx, &painter, rect, &text, false);
        // Proportional influence circle around the selection centre.
        if !x.prop_start.is_empty() {
            if let Some(c) = eye.project(x.pivot) {
                let r = app.mt.prop_radius / eye.units_per_px(x.pivot).max(1e-6);
                painter.circle_stroke(p2(c), r, Stroke::new(1.0, Color32::from_white_alpha(120)));
            }
        }
        // Constraint line through the pivot.
        if let Some(a) = x.custom_axis.or(x.axis.map(|i| Vec3::AXES[i])) {
            let k = eye.units_per_px(x.pivot) * 5000.0;
            if let (Some(s0), Some(s1)) = (eye.project(x.pivot - a * k), eye.project(x.pivot + a * k)) {
                let col = x.axis.map(|i| AXIS_COLORS[i]).unwrap_or(Color32::from_rgb(255, 200, 80));
                painter.line_segment([p2(s0), p2(s1)], Stroke::new(1.0, col));
            }
        }
    }

    if app.knife_active {
        let help_text = if crate::ui::shell::is_touch_ui(&ctx) {
            tr("Knife")
        } else {
            tr("Knife: drag across mesh to cut (Esc to cancel)")
        };
        crate::ui::viewport_hud::draw_modal_banner(&ctx, &painter, rect, help_text, true);
        if let (Some(p0), Some(p1)) = (app.knife_start, pointer) {
            if primary_down && p0.distance(p1) > 2.0 {
                painter.line_segment([p0, p1], Stroke::new(2.5, Color32::from_rgb(255, 60, 60)));
                painter.circle_filled(p0, 4.0, Color32::from_rgb(255, 60, 60));
                painter.circle_filled(p1, 4.0, Color32::from_rgb(255, 60, 60));
            }
        }
    }

    nav_gizmo(app, ui, rect, &eye, !pinch_owns_touch);

    // Right-click menu.
    if let Some(at) = app.ui_state.ctx_menu_at {
        let mut close = false;
        let area = egui::Area::new(egui::Id::unique("vp_ctx")).order(egui::Order::Foreground).fixed_pos(at).show(&ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(200.0);
                use crate::actions::Act::*;
                let arm_edit = app.mode == Mode::Edit && app.active_armature_id().is_some();
                let list: &[crate::actions::Act] = if app.mode == Mode::Pose {
                    &[Grab, Rotate, Scale, InsertKey, DeleteKey, AddIk, ClearLocation, ClearRotation, ClearScale, TogglePose]
                } else if arm_edit {
                    &[Grab, Rotate, Scale, AddBone, ExtrudeBone, ParentBone, Delete, ToggleEdit]
                } else if app.mode == Mode::Edit {
                    &[
                        Grab, Rotate, Scale, Extrude, Inset, Bevel, LoopCut, Knife, Connect, Dissolve,
                        Fill, FillHoles, BridgeEdgeLoops, Subdivide, SubdivideSmooth,
                        MergeCenter, FlipNormals, Rip, SeparateSelection, SlideVertex, Delete, SelectAll, SelectLinked, SelectEdgeLoop, SelectEdgeRing,
                        UvEditor, UnwrapSmart, ToggleEdit
                    ]
                } else if app.mode == Mode::Paint {
                    &[PaintDraw, PaintErase, PaintBlur, PaintClone, PaintFill, PaintNewTexture, PaintExportPng, PaintFillAll, PaintClearColors, UvEditor, TogglePaintTexture, TogglePaintVertex]
                } else if app.mode == Mode::Sculpt {
                    &[SculptDraw, SculptSmooth, SculptGrab, SculptInflate, SculptFlatten, SculptMask, MaskClear, MaskInvert, MaskSmooth, UvEditor, ToggleSculpt]
                } else {
                    &[
                        Grab, Rotate, Scale, Duplicate, DuplicateLinked, Delete, Rename, MoveToCollection, Group, Ungroup,
                        InsertKey, ShadeSmooth, ShadeFlat, ApplyTransform, OriginToGeometry,
                        Parent, ClearParent, SelectionTools, ToggleEdit, ToggleSculpt, TogglePaintTexture, TogglePaintVertex, UvEditor, AddMenu
                    ]
                };
                egui::ScrollArea::vertical().max_height((rect.height() - 24.0).max(100.0)).show(ui, |ui| {
                    for a in list {
                        if crate::panels::act_button(ui, app, *a, true) {
                            close = true;
                        }
                    }
                });
            });
        });
        if close || ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && !egui::Popup::is_any_open(&ctx) || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            app.ui_state.ctx_menu_at = None;
        }
    }
}

fn pick_gizmo_handle(c: Vec2, handles: &[(Handle, Vec<Vec2>)], m: Vec2, touch: bool) -> Option<Handle> {
    // Reserve the central touch target for unconstrained movement. Axis
    // hit slop otherwise wins here, especially on a phone.
    let center_radius = if touch { 18.0 } else { 6.0 };
    if m.distance(c) <= center_radius {
        return handles.iter().find_map(|(h, _)| matches!(h, Handle::Center(_)).then_some(*h));
    }
    let mut best: Option<(f32, Handle)> = None;
    for (h, poly) in handles {
        let d = match h {
            Handle::Center(_) => m.distance(c) - 6.0,
            _ => poly.windows(2).map(|w| dist_to_segment(m, w[0], w[1])).fold(f32::MAX, f32::min),
        };
        let lim = if touch { 18.0 } else { 9.0 };
        if d < lim && best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, *h));
        }
    }
    best.map(|b| b.1)
}

pub(crate) fn leave_camera_view(app: &mut App) {
    if app.camera_view {
        app.camera_view = false;
        // Continue from where the camera was.
        if let Some(id) = app.scene.active_camera {
            let w = app.scene.world_matrix(id);
            let pos = w.w_axis.truncate();
            let fwd = -w.z_axis.truncate().normalize_or(Vec3::Y);
            app.view.target = pos + fwd * app.view.dist;
            let dir = -fwd;
            app.view.yaw = dir.y.atan2(dir.x).to_degrees();
            app.view.pitch = dir.z.clamp(-1.0, 1.0).asin().to_degrees();
        }
    }
}

/// Put the active object on the ground under the point `m` of the screen.
fn place_at(app: &mut App, eye: &Eye, m: Vec2, commit: bool) {
    let Some(id) = app.active() else { return };
    let (o, d) = eye.ray(m);
    let reach = (app.view.dist * 6.0).max(10.0);
    let Some(p) = atlas_core::touch::ground_point(o, d, 0.0, reach) else { return };
    let p = if app.snap { (p * 2.0).round() / 2.0 } else { p };
    if let Some(ob) = app.scene.get_mut(id) {
        ob.location = p;
    }
    app.scene.cursor = p;
    if commit {
        app.label("Place");
    }
}

/// Place mode: dragging the active object slides it over the ground. Returns
/// true while that drag owns the finger (so the view does not orbit).
fn place_drag(app: &mut App, ctx: &egui::Context, resp: &egui::Response, eye: &Eye, pointer: Option<Pos2>) -> bool {
    let id = resp.id.with("place_drag");
    let mut on = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if resp.drag_started_by(egui::PointerButton::Primary) {
        let start = ctx.input(|i| i.pointer.press_origin());
        on = start.is_some_and(|s| app.pick_object(eye, v2(s)).is_some() && app.pick_object(eye, v2(s)) == app.active());
    }
    if on {
        if resp.dragged() {
            if let Some(p) = pointer {
                place_at(app, eye, v2(p), false);
            }
        } else {
            on = false;
            app.label("Place");
        }
    }
    ctx.data_mut(|d| d.insert_temp(id, on));
    on
}

/// Navigation gizmo (top-right): click an axis to look along it, drag the
/// ball to orbit, and 4 themed vector helper buttons (Zoom, Pan, Ortho, Frame All).
fn nav_gizmo(app: &mut App, ui: &mut egui::Ui, rect: Rect, eye: &Eye, interactive: bool) {
    let t = crate::ui::tokens::of(ui);
    let scale = if app.prefs.touch { atlas_core::touch::metrics(rect.height(), app.prefs.touch_button_size).gizmo_scale } else { 1.0 };
    let compact_short = app.prefs.touch && rect.height() < 460.0;
    let r = if compact_short { (32.0 * scale).min(28.0) } else { 38.0 * scale };
    let edge = 14.0;
    let inset = ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::unique("mobile_top_inset"))).unwrap_or(0.0);
    let right_inset = ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::unique("right_drawer_inset"))).unwrap_or(0.0);
    let is_touch = crate::ui::shell::is_touch_ui(ui.ctx());
    let safe = crate::ui::shell::safe_rect(ui.ctx());
    let max_x = if is_touch {
        (rect.max.x - right_inset).min(safe.right())
    } else {
        rect.max.x - right_inset
    };
    let nav_rect = Rect::from_min_max(
        rect.min,
        Pos2::new(max_x.max(rect.min.x + 120.0), rect.max.y),
    );
    let top_pad = if compact_short { 4.0 } else { 10.0 };
    let min_cy = if is_touch {
        (safe.top() + 66.0 + r).max(nav_rect.min.y + r + top_pad + inset)
    } else {
        nav_rect.min.y + r + top_pad + inset
    };
    let center = Pos2::new(nav_rect.max.x - r - edge, min_cy);
    let ball = Rect::from_center_size(center, egui::vec2(r * 2.0, r * 2.0));
    let resp = ui.interact(ball, ui.scope_id().with("navball"), Sense::click_and_drag());
    let painter = ui.painter_at(nav_rect);
    if resp.hovered() || resp.dragged() {
        painter.circle_filled(center, r, t.bg_hover.gamma_multiply(0.55));
        painter.circle_stroke(center, r, Stroke::new(1.0, t.hairline));
    }
    let rot = Mat4::from_quat(Quat::from_mat4(&eye.view));
    let axis_cols = [t.ax_x, t.ax_y, t.ax_z];
    let mut axes: Vec<(f32, Pos2, usize, bool)> = Vec::new();
    for i in 0..3 {
        // Only the positive axes: the faded negative balls were clutter.
        let v = rot.transform_vector3(Vec3::AXES[i]);
        axes.push((v.z, center + egui::vec2(v.x, -v.y) * (r - 10.0 * scale), i, false));
    }
    axes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mouse = ui.ctx().pointer_latest_pos();
    let mut clicked_axis = None;
    for (_, p, i, neg) in &axes {
        let col = axis_cols[*i];
        let hot = mouse.is_some_and(|m| m.distance(*p) < 9.0 * scale);
        painter.line_segment([center, *p], Stroke::new(2.0, col));
        painter.circle_filled(*p, 8.0 * scale, if hot { t.ink_primary } else { col });
        let label_ink = if t.dark { t.bg_deep } else { Color32::WHITE };
        painter.text(*p, egui::Align2::CENTER_CENTER, ["X", "Y", "Z"][*i], egui::FontId::proportional(10.0 * scale), label_ink);
        if interactive && hot && resp.clicked() {
            clicked_axis = Some((*i, *neg));
        }
    }
    if let Some((i, neg)) = clicked_axis {
        let (yaw, pitch) = match (i, neg) {
            (0, false) => (0.0, 0.0),
            (0, true) => (180.0, 0.0),
            (1, false) => (90.0, 0.0),
            (1, true) => (-90.0, 0.0),
            (2, false) => (-90.0, 90.0),
            _ => (-90.0, -90.0),
        };
        app.set_view(yaw, pitch);
    } else if interactive && resp.dragged() {
        leave_camera_view(app);
        let d = resp.drag_delta();
        app.view.orbit(Vec2::new(d.x, d.y));
    }
    if !is_touch {
        resp.on_hover_text(tr("Drag to orbit | click an axis to view along it"));
    }

    // Desktop keeps the 4 crisp vector nav gizmo buttons under the 3D axis ball.
    // Mobile relies on native touch gestures (1-finger orbit, 2-finger pan, pinch zoom)
    // and keeps ONLY the clean 3D orientation axis gizmo for an unobstructed canvas.
    let is_mobile = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(egui::Id::unique("atlas_is_mobile")))
        .unwrap_or(false);
    let gizmo_rect = if is_mobile {
        ball
    } else {
        let btns_rect = crate::ui::viewport_hud::draw_nav_buttons(
            app,
            ui,
            nav_rect,
            center,
            r,
            edge,
            scale,
            interactive,
        );
        ball.union(btns_rect)
    };
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("atlas_nav_gizmo_rect"), gizmo_rect));
}


#[cfg(test)]
mod modeling_input_tests {
    use super::*;

    #[test]
    fn center_move_wins_over_overlapping_touch_axis_targets() {
        let c = Vec2::ZERO;
        let handles = vec![
            (Handle::Axis(XKind::Move, 0), vec![c, Vec2::new(80.0, 0.0)]),
            (Handle::Center(XKind::Move), vec![c]),
        ];
        assert!(matches!(pick_gizmo_handle(c, &handles, Vec2::new(12.0, 0.0), true), Some(Handle::Center(XKind::Move))));
        assert!(matches!(pick_gizmo_handle(c, &handles, Vec2::new(35.0, 0.0), true), Some(Handle::Axis(XKind::Move, 0))));
        assert!(pick_gizmo_handle(c, &handles, Vec2::new(35.0, 40.0), true).is_none());
    }

    #[test]
    fn knife_keeps_press_origin_until_release() {
        let ctx = egui::Context::default();
        let mut start = None;
        let mut segment = None;
        let a = egui::pos2(20.0, 20.0);
        let b = egui::pos2(90.0, 90.0);
        for (frame, events) in [
            vec![],
            vec![egui::Event::PointerMoved(a), egui::Event::PointerButton { pos: a, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }],
            vec![egui::Event::PointerMoved(b)],
            vec![egui::Event::PointerButton { pos: b, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }],
        ].into_iter().enumerate() {
            let mut output = ctx.run_ui(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(200.0,200.0))),
                time: Some(frame as f64),
                events,
                ..Default::default()
            }, |ui| {
                let response = ui.interact(ui.max_rect(), egui::Id::unique("knife-test"), Sense::click_and_drag());
                if let Some(line) = knife_segment(&mut start, ui.ctx(), &response) {
                    assert!(ui.input(|i| i.pointer.press_origin().is_none()));
                    segment = Some(line);
                }
            });
            output.textures_delta.clear();
        }
        assert_eq!(segment, Some((a,b)));
        assert!(start.is_none());
    }

    #[test]
    fn multi_material_slots_split_into_distinct_draw_items() {
        let mut app = crate::app::test_app_empty();
        let mut cube = atlas_core::primitives::Primitive::Cube.build();
        assert_eq!(cube.faces.len(), 6);
        cube.assign_material_to_faces(&[0, 1], 1);
        cube.assign_material_to_faces(&[2], 2);

        let mut obj = atlas_core::scene::Object::new(
            0,
            "MultiMat",
            ObjKind::Mesh(atlas_core::mesh::MeshRef::new(cube)),
        );
        obj.material.base_color = [1.0, 0.0, 0.0, 1.0];
        let mat1 = atlas_core::scene::Material {
            base_color: [0.0, 1.0, 0.0, 1.0],
            metallic: 0.8,
            ..Default::default()
        };
        let mat2 = atlas_core::scene::Material {
            base_color: [0.0, 0.0, 1.0, 1.0],
            roughness: 0.15,
            ..Default::default()
        };
        obj.add_material_slot(mat1);
        obj.add_material_slot(mat2);

        let id = app.scene.add(obj);
        app.select_only(id);
        let eye = app.view.eye(Vec2::ZERO, Vec2::new(640.0, 480.0));
        let desc = app.build_desc(&eye, false);

        assert_eq!(desc.items.len(), 3, "expected 3 distinct DrawItems for 3 active material slots");
        assert_eq!(desc.items[0].color[0], 1.0);
        assert_eq!(desc.items[1].color[1], 1.0);
        assert!((desc.items[1].metallic - 0.8).abs() < 1e-5);
        assert_eq!(desc.items[2].color[2], 1.0);
        assert!((desc.items[2].roughness - 0.15).abs() < 1e-5);
        // Total triangulated vertices across all 3 slots == 6 quads * 2 tris * 3 verts = 36 verts.
        let total_verts: usize = desc.items.iter().map(|it| it.mesh.tris.len() / it.mesh.stride).sum();
        assert_eq!(total_verts, 36);
    }
}
