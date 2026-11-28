//! Rigging: armatures, Pose Mode, skinning, IK and shape keys (issue #1).
//!
//! The data lives in [`atlas_core::rig`]; this module holds the app-side
//! operations, bone picking/drawing and the rig panels. Every command is an
//! [`Act`](crate::actions::Act) so it shows in menus, F3 search and shortcuts.

use crate::actions::Act;
use crate::app::{App, Mode};
use crate::camera::Eye;
use crate::panels::{act_button, keyed_button, vec3_row};
use crate::render::Batch;
use crate::tr;
use crate::viewport::XKind;
use atlas_core::glam::{Mat4, Quat, Vec2, Vec3};
use atlas_core::rig::{self, Armature, Capture, IkChain, Skin};
use atlas_core::scene::{ObjId, ObjKind, Object};
use eframe::egui::{self, RichText};
use std::collections::HashSet;

// ---------------------------------------------------------------- helpers

/// F-Curve paths of one bone property, e.g. `bone.2.rotation.0..2`.
pub fn bone_key_paths(b: usize, prop: &str) -> [String; 3] {
    [format!("bone.{b}.{prop}.0"), format!("bone.{b}.{prop}.1"), format!("bone.{b}.{prop}.2")]
}

/// F-Curve paths of one IK target (`ik.{i}.target.0..2`).
pub fn ik_key_paths(i: usize) -> [String; 3] {
    [format!("ik.{i}.target.0"), format!("ik.{i}.target.1"), format!("ik.{i}.target.2")]
}

/// F-Curve path of one shape key value.
pub fn shape_key_path(i: usize) -> String {
    format!("shape.{i}")
}

/// Hash the skin/shape state numerically (weight tables are too big for
/// Debug strings). The armature pose is hashed by the caller.
pub fn hash_rig_state(h: &mut impl std::hash::Hasher, o: &Object) {
    use std::hash::Hash;
    if let Some(s) = &o.skin {
        s.armature.hash(h);
        for (name, w) in &s.weights {
            name.hash(h);
            w.len().hash(h);
            for x in w {
                x.to_bits().hash(h);
            }
        }
    }
    let sk = &o.shape_keys;
    sk.basis.len().hash(h);
    sk.keys.len().hash(h);
    for k in &sk.keys {
        k.name.hash(h);
        k.delta.len().hash(h);
        k.value.to_bits().hash(h);
    }
}

/// Rig tool settings kept between frames (not saved in the scene).
#[derive(Clone, Debug)]
pub struct RigUi {
    /// Bone whose weights are painted/shown in mesh Edit Mode.
    pub weight_bone: Option<String>,
    /// Weight given by "Assign Weight to Bone" (0–1).
    pub weight_value: f32,
    pub painting: bool,
    pub brush: atlas_core::weights::Brush,
    pub radius: f32,
    pub strength: f32,
    pub normalize: bool,
    pub mirror: bool,
    pub stroke: Option<(ObjId, Skin)>,
    pub expression_name: String,
    pub expression_index: usize,
    pub clip_index: usize,
    pub quick: crate::ui_quickchar::QuickUi,
    pub auto: crate::ui_autorig::AutoRigUi,
}

impl Default for RigUi {
    fn default() -> Self {
        Self { weight_bone: None, weight_value: 1.0, painting: false,
            brush: Default::default(), radius: 0.5, strength: 0.5, normalize: true, mirror: false,
            stroke: None, expression_name: "Expression".into(), expression_index: 0, clip_index: 0, quick: Default::default(), auto: Default::default() }
    }
}

impl App {
    // ------------------------------------------------------------ armature

    pub fn add_armature(&mut self) {
        self.set_object_mode();
        let mut o = Object::new(0, "Armature", ObjKind::Armature(Armature::new()));
        o.location = self.scene.cursor;
        let id = self.scene.add(o);
        self.select_only(id);
        self.label("Add Armature");
    }

    pub fn active_armature_id(&self) -> Option<ObjId> {
        self.active().filter(|id| self.scene.get(*id).is_some_and(|o| o.armature().is_some()))
    }

    pub fn toggle_pose(&mut self) {
        if self.mode == Mode::Pose {
            self.set_object_mode();
            return;
        }
        let Some(id) = self.active_armature_id() else {
            self.toast(tr("Select an armature to pose"));
            return;
        };
        self.selection = vec![id];
        self.mode = Mode::Pose;
        self.toast(tr("Pose Mode: click a bone and rotate it (R), key it with I"));
    }

    /// Bones to pose/key: the selection, or the active bone.
    pub fn pose_targets(&self) -> Vec<usize> {
        let n = self.active_armature_id().and_then(|id| self.scene.get(id)).and_then(|o| o.armature()).map(|a| a.bones.len()).unwrap_or(0);
        let mut v: Vec<usize> = self.pose_sel.iter().copied().filter(|&b| b < n).collect();
        if v.is_empty() {
            v.extend(self.active_bone.filter(|&b| b < n));
        }
        v.sort_unstable();
        v
    }

    /// Key location + rotation + scale of one bone on the current frame.
    pub fn key_bone(&mut self, arm: ObjId, b: usize) {
        let (f, interp) = (self.frame.round(), self.interp);
        if let Some(o) = self.scene.get_mut(arm) {
            for prop in ["location", "rotation", "scale"] {
                let p = bone_key_paths(b, prop);
                let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
                o.key_props(&r, f, interp);
            }
        }
        self.label("Insert Keyframe");
    }

    pub fn insert_bone_key(&mut self) {
        let Some(id) = self.active_armature_id() else { return };
        let bones = self.pose_targets();
        if bones.is_empty() {
            self.toast(tr("Select a bone first"));
            return;
        }
        for b in bones {
            self.key_bone(id, b);
        }
        self.toast(format!("{} {}", tr("Keyframe inserted at frame"), self.frame.round()));
    }

    /// Clear one bone property (0 = location, 1 = rotation, 2 = scale).
    pub fn clear_bone_transform(&mut self, what: u8) {
        let Some(id) = self.active_armature_id() else { return };
        let bones = self.pose_targets();
        if let Some(a) = self.scene.get_mut(id).and_then(|o| o.armature_mut()) {
            for b in &bones {
                if let Some(bone) = a.bones.get_mut(*b) {
                    match what {
                        0 => bone.loc = Vec3::ZERO,
                        1 => bone.rot = Vec3::ZERO,
                        _ => bone.scale = Vec3::ONE,
                    }
                }
            }
        }
        self.label(["Clear Location", "Clear Rotation", "Clear Scale"][what.min(2) as usize]);
    }

    // ------------------------------------------------------------ edit bones

    pub fn add_bone(&mut self) {
        let Some(id) = self.active_armature_id() else { return };
        let w = self.scene.world_matrix(id);
        let head = w.inverse().transform_point3(self.scene.cursor);
        if let Some(a) = self.scene.get_mut(id).and_then(|o| o.armature_mut()) {
            let i = a.add_bone(head, head + Vec3::Z, None);
            self.edit_sel = [i as u32].into_iter().collect();
            self.active_bone = Some(i);
        }
        self.label("Add Bone");
    }

    pub fn extrude_bone(&mut self) {
        let Some(id) = self.active_armature_id() else { return };
        let sel: Vec<usize> = self.edit_sel.iter().map(|&v| v as usize).collect();
        if sel.is_empty() {
            return;
        }
        let mut new = HashSet::new();
        let mut active = None;
        if let Some(a) = self.scene.get_mut(id).and_then(|o| o.armature_mut()) {
            for b in sel {
                if let Some(n) = a.extrude(b) {
                    new.insert(n as u32);
                    active = Some(n);
                }
            }
        }
        if !new.is_empty() {
            self.edit_sel = new;
            self.active_bone = active;
        }
        self.label("Extrude Bone");
    }

    pub fn delete_bones(&mut self) {
        let Some(id) = self.active_armature_id() else { return };
        let mut sel: Vec<usize> = self.edit_sel.iter().map(|&v| v as usize).collect();
        sel.sort_unstable_by(|a, b| b.cmp(a));
        if let Some(o) = self.scene.get_mut(id) {
            for b in sel {
                // Also renumbers the animation of the bones after it.
                rig::remove_bone(o, b);
            }
        }
        self.edit_sel.clear();
        self.active_bone = None;
        self.label("Delete Bone");
    }

    pub fn parent_bone_to_active(&mut self) {
        let Some(id) = self.active_armature_id() else { return };
        let Some(active) = self.active_bone else { return };
        let kids: Vec<usize> = self.edit_sel.iter().map(|&v| v as usize).filter(|&b| b != active).collect();
        if kids.is_empty() {
            return;
        }
        let mut refused = false;
        if let Some(a) = self.scene.get_mut(id).and_then(|o| o.armature_mut()) {
            for k in kids {
                if !a.set_parent(k, Some(active)) {
                    refused = true;
                }
            }
        }
        if refused {
            self.toast(tr("Some bones could not be parented (loop)"));
        }
        self.label("Parent Bone");
    }

    // ------------------------------------------------------------ skinning

    /// Parent a mesh to an armature with automatic weights (by bone distance).
    pub fn parent_mesh_to_armature(&mut self, mesh_id: ObjId, arm_id: ObjId) {
        let mw = self.scene.world_matrix(mesh_id);
        let aw = self.scene.world_matrix(arm_id);
        let mesh = self.scene.get(mesh_id).and_then(|o| o.mesh()).cloned();
        let arm = self.scene.get(arm_id).and_then(|o| o.armature()).cloned();
        let (Some(mesh), Some(arm)) = (mesh, arm) else { return };
        let weights = Skin::automatic(&mesh, &arm, aw.inverse() * mw);
        self.scene.set_parent(mesh_id, Some(arm_id));
        if let Some(o) = self.scene.get_mut(mesh_id) {
            o.skin = Some(Skin { armature: arm_id, inverse_bind: Vec::new(), weights: weights.into() });
        }
        self.label("Parent to Armature");
        self.toast(tr("Mesh parented: it now follows the bones"));
    }

    /// Parent every other selected mesh to the active armature.
    pub fn parent_selection_to_armature(&mut self) {
        let Some(arm) = self.active_armature_id() else { return };
        let meshes: Vec<ObjId> =
            self.selection.iter().copied().filter(|&id| id != arm && self.scene.get(id).is_some_and(|o| o.mesh().is_some())).collect();
        for m in meshes {
            self.parent_mesh_to_armature(m, arm);
        }
    }

    pub fn update_weights(&mut self, mesh_id: ObjId) {
        let arm = self.scene.get(mesh_id).and_then(|o| o.skin.as_ref()).map(|s| s.armature);
        if let Some(arm) = arm {
            let mw = self.scene.world_matrix(mesh_id);
            let aw = self.scene.world_matrix(arm);
            let mesh = self.scene.get(mesh_id).and_then(|o| o.mesh()).cloned();
            let arm_data = self.scene.get(arm).and_then(|o| o.armature()).cloned();
            if let (Some(mesh), Some(arm_data)) = (mesh, arm_data) {
                let weights = Skin::automatic(&mesh, &arm_data, aw.inverse() * mw);
                if let Some(o) = self.scene.get_mut(mesh_id) {
                    o.skin = Some(Skin { armature: arm, inverse_bind: Vec::new(), weights: weights.into() });
                }
                self.label("Update Weights");
            }
        }
    }

    /// Add a skeleton read from a model file: one armature at the 3D
    /// cursor (like the imported meshes), with those meshes parented and
    /// skinned to it. `meshes[i]` is the object made from imported mesh `i`.
    pub fn add_imported_rig(&mut self, rig: atlas_core::io::rigged::ImportedRig, meshes: &[ObjId]) {
        if rig.armature.bones.is_empty() {
            return;
        }
        let mut o = Object::new(0, rig.name, ObjKind::Armature(rig.armature));
        o.location = self.scene.cursor;
        let arm = self.scene.add(o);
        for (i, mut weights) in rig.skins {
            let Some(&mesh_id) = meshes.get(i) else { continue };
            let n = self.scene.get(mesh_id).and_then(|o| o.mesh()).map(|m| m.verts.len()).unwrap_or(0);
            for w in weights.values_mut() {
                w.resize(n, 0.0);
            }
            self.scene.set_parent(mesh_id, Some(arm));
            if let Some(o) = self.scene.get_mut(mesh_id) {
                o.skin = Some(Skin { armature: arm, inverse_bind: Vec::new(), weights: weights.into() });
            }
        }
        self.selection.push(arm);
    }

    /// Give the selected vertices (mesh Edit Mode) the chosen weight of the
    /// chosen bone (`assign`), or take that bone off them.
    pub fn assign_weight(&mut self, assign: bool) {
        let Some(id) = self.active() else { return };
        let Some(bone) = self.rig_ui.weight_bone.clone() else { return };
        let verts: Vec<usize> = self.edit_sel.iter().map(|&v| v as usize).collect();
        let value = if assign { self.rig_ui.weight_value } else { 0.0 };
        if let Some(o) = self.scene.get_mut(id) {
            let n = o.mesh().map(|m| m.verts.len()).unwrap_or(0);
            if let Some(skin) = o.skin.as_mut() {
                skin.assign(&bone, &verts, value, n);
            }
        }
        self.label(if assign { "Assign Weight" } else { "Remove Weight" });
    }

    pub fn clear_skin(&mut self, mesh_id: ObjId) {
        if let Some(o) = self.scene.get_mut(mesh_id) {
            o.skin = None;
        }
        self.label("Clear Skin");
    }

    // ------------------------------------------------------------ IK

    pub fn add_ik(&mut self) {
        let Some(id) = self.active_armature_id() else { return };
        let tip = if self.mode == Mode::Pose { self.active_bone } else { self.edit_sel.iter().next().map(|&v| v as usize) };
        let Some(tip) = tip else { return };
        let target = self
            .scene
            .get(id)
            .and_then(|o| o.armature())
            .and_then(|a| a.solved_endpoints().get(tip).map(|e| e.1))
            .unwrap_or(Vec3::ZERO);
        if let Some(a) = self.scene.get_mut(id).and_then(|o| o.armature_mut()) {
            if tip < a.bones.len() {
                a.ik.push(IkChain { tip, target, chain_len: 2, enabled: true });
            }
        }
        self.label("Add IK");
        self.toast(tr("IK added: move its target to bend the chain"));
    }

    pub fn remove_ik(&mut self, arm_id: ObjId, i: usize) {
        if let Some(o) = self.scene.get_mut(arm_id) {
            rig::remove_ik(o, i);
        }
        self.label("Remove IK");
    }

    pub fn ik_target_from_cursor(&mut self, arm_id: ObjId, i: usize) {
        let w = self.scene.world_matrix(arm_id);
        let t = w.inverse().transform_point3(self.scene.cursor);
        if let Some(a) = self.scene.get_mut(arm_id).and_then(|o| o.armature_mut()) {
            if let Some(c) = a.ik.get_mut(i) {
                c.target = t;
            }
        }
        self.label("IK Target");
    }

    // ------------------------------------------------------------ shape keys

    pub fn add_shape_key(&mut self) {
        let Some(id) = self.active() else { return };
        let Some(mesh) = self.scene.get(id).and_then(|o| o.mesh()).cloned() else { return };
        let name = self.scene.get(id).map(|o| o.shape_keys.unique_name(&format!("Key {}", o.shape_keys.keys.len() + 1))).unwrap();
        let result = self.scene.get_mut(id).map(|o| o.shape_keys.capture(&mesh.verts, name)).unwrap();
        match result {
            Capture::BasisSaved => {
                self.label("Shape Basis");
                self.toast(tr("Basis saved: sculpt the mesh, then Add Shape Key again"));
            }
            Capture::Added => {
                // Back to the basis: the new slider (at full) shows the sculpt.
                let basis = self.scene.get(id).map(|o| o.shape_keys.basis.to_vec()).unwrap_or_default();
                if let Some(m) = self.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
                    m.verts = basis;
                }
                self.label("Add Shape Key");
                self.toast(tr("Shape key added: drag its slider to morph"));
            }
            Capture::NoChange => {
                self.toast(tr("No change from the basis: sculpt the mesh first"));
            }
        }
    }

    pub fn remove_shape_key(&mut self, mesh_id: ObjId, i: usize) {
        if let Some(o) = self.scene.get_mut(mesh_id) {
            rig::remove_shape_key(o, i);
        }
        self.label("Remove Shape Key");
    }
}

impl App {
    // ------------------------------------------------------------ picking

    /// Head/tail of every bone in world space (rest pose in Edit Mode so
    /// bones are edited where they are defined, posed elsewhere).
    pub fn bone_world_endpoints(&self, arm_id: ObjId, use_rest: bool) -> Option<Vec<(Vec3, Vec3)>> {
        let o = self.scene.get(arm_id)?;
        let a = o.armature()?;
        let w = self.scene.world_matrix(arm_id);
        let ends: Vec<(Vec3, Vec3)> =
            if use_rest { a.bones.iter().map(|b| (b.head, b.tail)).collect() } else { atlas_core::secondary::spring_pose(&self.scene, arm_id, self.frame).unwrap_or_else(|_|a.clone()).solved_endpoints() };
        Some(ends.into_iter().map(|(h, t)| (w.transform_point3(h), w.transform_point3(t))).collect())
    }

    /// Nearest bone to the cursor, with its depth along the ray.
    pub fn pick_bone_depth(&self, eye: &Eye, m: Vec2, arm_id: ObjId, use_rest: bool) -> Option<(usize, f32)> {
        let ends = self.bone_world_endpoints(arm_id, use_rest)?;
        let (o, d) = eye.ray(m);
        let lim = if self.prefs.touch { 26.0 } else { 15.0 };
        let mut best: Option<(f32, usize)> = None;
        for (i, (h, t)) in ends.iter().enumerate() {
            let (Some(sh), Some(st)) = (eye.project(*h), eye.project(*t)) else { continue };
            let ab = st - sh;
            let tt = ((m - sh).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
            if m.distance(sh + ab * tt) > lim {
                continue;
            }
            let depth = (*h + (*t - *h) * tt - o).dot(d);
            if best.is_none_or(|(bd, _)| depth < bd) {
                best = Some((depth, i));
            }
        }
        best.map(|(depth, i)| (i, depth))
    }

    pub fn pick_bone(&self, eye: &Eye, m: Vec2, arm_id: ObjId, use_rest: bool) -> Option<usize> {
        self.pick_bone_depth(eye, m, arm_id, use_rest).map(|b| b.0)
    }

    /// World-space pivot points for the gizmo and modal tools.
    pub fn bone_pose_points(&self) -> Vec<Vec3> {
        let Some(id) = self.active_armature_id() else { return vec![] };
        let ends = self.bone_world_endpoints(id, false).unwrap_or_default();
        let mut pts: Vec<Vec3> = self.pose_targets().iter().filter_map(|&b| ends.get(b)).map(|e| e.0).collect();
        if pts.is_empty() {
            pts.extend(self.active_bone.and_then(|b| ends.get(b)).map(|e| e.0));
        }
        pts
    }

    pub fn bone_edit_points(&self, id: ObjId) -> Vec<Vec3> {
        let ends = self.bone_world_endpoints(id, true).unwrap_or_default();
        self.edit_sel.iter().filter_map(|&v| ends.get(v as usize)).flat_map(|e| [e.0, e.1]).collect()
    }

    // ------------------------------------------------------------ modal transform

    /// Apply a modal transform matrix (world space) to posed bones.
    pub fn pose_bones(&mut self, kind: XKind, arm: ObjId, bones: &[usize], start: &[(Vec3, Quat, Vec3)], d: Mat4) {
        let arm_world = self.scene.world_matrix(arm);
        let Some(a) = self.scene.get(arm).and_then(|o| o.armature()).cloned() else { return };
        let globals = a.pose_globals();
        let parent_world = |b: usize| -> Mat4 {
            match a.bones.get(b).and_then(|bone| bone.parent) {
                Some(p) => arm_world * globals[p],
                None => arm_world,
            }
        };
        let bones = bones.to_vec();
        let start = start.to_vec();
        let Some(am) = self.scene.get_mut(arm).and_then(|o| o.armature_mut()) else { return };
        for (n, &b) in bones.iter().enumerate() {
            let Some(bone) = am.bones.get_mut(b) else { continue };
            let (ls, qs, ss) = start[n];
            match kind {
                XKind::Move => {
                    bone.loc = ls + parent_world(b).inverse().transform_vector3(d.w_axis.truncate());
                }
                XKind::Rotate => {
                    let (_, qd, _) = d.to_scale_rotation_translation();
                    let (_, qp, _) = parent_world(b).to_scale_rotation_translation();
                    bone.set_quat(qp.inverse() * qd * qp * qs);
                }
                XKind::Scale => {
                    let (s, _, _) = d.to_scale_rotation_translation();
                    bone.scale = ss * s;
                }
            }
        }
    }

    /// Apply a modal transform matrix to rest-pose bones in Edit Mode
    /// (`targets` includes the descendants so chains stay connected).
    pub fn edit_bones_apply(&mut self, id: ObjId, heads: &[Vec3], tails: &[Vec3], targets: &[usize], d: Mat4) {
        let w = self.scene.world_matrix(id);
        let local = w.inverse() * d * w;
        if let Some(a) = self.scene.get_mut(id).and_then(|o| o.armature_mut()) {
            for &t in targets {
                if let Some(b) = a.bones.get_mut(t) {
                    if let Some(h) = heads.get(t) {
                        b.head = local.transform_point3(*h);
                    }
                    if let Some(tl) = tails.get(t) {
                        b.tail = local.transform_point3(*tl);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ drawing

    /// Bone shafts, joints and IK targets of every visible armature.
    /// Bones draw on top (no depth test) so rigs stay visible inside meshes.
    pub fn rig_batches(&self) -> Vec<Batch> {
        let base: [f32; 4] = if self.prefs.dark { [1.0, 1.0, 1.0, 0.85] } else { [0.05, 0.05, 0.1, 0.9] };
        let joint: [f32; 4] = [0.15, 0.3, 0.9, 1.0];
        let mut lines = Batch { depth_test: false, ..Batch::lines() };
        let pt = if self.prefs.touch { 9.0 } else { 6.0 };
        let mut points = Batch { points: true, point_size: pt, depth_test: false, ..Default::default() };
        let mut sel_points = Batch { points: true, point_size: pt + 3.0, depth_test: false, ..Default::default() };
        let ids: Vec<ObjId> = self.scene.objects.iter().filter(|o| o.visible && o.armature().is_some()).map(|o| o.id).collect();
        for arm_id in ids {
            let o = self.scene.get(arm_id).unwrap().clone();
            let a = o.armature().unwrap();
            let w = self.scene.world_matrix(arm_id);
            let use_rest = self.mode == Mode::Edit && Some(arm_id) == self.active();
            let ends: Vec<(Vec3, Vec3)> = if use_rest {
                a.bones.iter().map(|b| (b.head, b.tail)).collect()
            } else {
                atlas_core::secondary::spring_pose(&self.scene, arm_id, self.frame).unwrap_or_else(|_|a.clone()).solved_endpoints()
            };
            let is_active = Some(arm_id) == self.active();
            for (i, b) in a.bones.iter().enumerate() {
                let (h, t) = (w.transform_point3(ends[i].0), w.transform_point3(ends[i].1));
                let selected = is_active
                    && ((self.mode == Mode::Pose && (self.pose_sel.contains(&i) || self.active_bone == Some(i)))
                        || (self.mode == Mode::Edit && self.edit_sel.contains(&(i as u32))));
                let active = is_active && self.active_bone == Some(i) && self.mode != Mode::Object;
                let col = if active { [1.0, 0.8, 0.2, 1.0] } else if selected { [1.0, 0.55, 0.1, 1.0] } else { base };
                lines.line(h, t, col);
                if let Some(p) = b.parent {
                    if let Some(ph) = ends.get(p) {
                        let parent_tail = w.transform_point3(ph.1);
                        if h.distance(parent_tail) > 1e-4 {
                            lines.line(parent_tail, h, [0.5, 0.5, 0.5, 0.6]);
                        }
                    }
                }
                if selected {
                    sel_points.point(h, col);
                    sel_points.point(t, col);
                } else {
                    points.point(h, joint);
                    points.point(t, joint);
                }
            }
            for c in &a.ik {
                if !c.enabled {
                    continue;
                }
                let wt = w.transform_point3(c.target);
                let s = self.last_eye.map(|e| e.units_per_px(wt) * 10.0).unwrap_or(0.2);
                let col = [1.0, 0.85, 0.1, 1.0];
                for ax in Vec3::AXES {
                    lines.line(wt - ax * s, wt + ax * s, col);
                }
            }
        }
        let mut batches = vec![lines, points, sel_points];
        batches.extend(self.weight_dots());
        batches
    }

    /// Mesh Edit Mode on a skinned mesh: each vertex coloured by the weight
    /// of the chosen bone (blue = 0, green = half, red = 1).
    fn weight_dots(&self) -> Option<Batch> {
        if self.mode != Mode::Edit {
            return None;
        }
        let id = self.active()?;
        let o = self.scene.get(id)?;
        let (mesh, skin, bone) = (o.mesh()?, o.skin.as_ref()?, self.rig_ui.weight_bone.as_ref()?);
        // Smaller than the edit-mode vertex dots, so the selection colour
        // still shows as a ring around each weight dot.
        let size = if self.rig_ui.painting { 10.0 } else if self.prefs.touch { 5.0 } else { 3.5 };
        let mut dots = Batch { points: true, point_size: size, depth_test: true, model: self.scene.world_matrix(id), ..Default::default() };
        for (v, p) in mesh.verts.iter().enumerate() {
            dots.point(*p, weight_color(skin.weight(bone, v)));
        }
        Some(dots)
    }
}

/// Blue → green → red heat colour for a 0–1 weight.
pub fn weight_color(w: f32) -> [f32; 4] {
    let w = w.clamp(0.0, 1.0);
    if w < 0.5 {
        let t = w * 2.0;
        [0.0, t, 1.0 - t, 1.0]
    } else {
        let t = (w - 0.5) * 2.0;
        [t, 1.0 - t, 0.0, 1.0]
    }
}

// ---------------------------------------------------------------- panels

/// Data tab for armatures: bones, pose transform and IK.
pub fn armature_panel(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    expression_tools(app, ui, id);
    let Some(o) = app.scene.get(id).cloned() else { return };
    let Some(a) = o.armature().cloned() else { return };
    let frame = app.frame.round();
    ui.heading(format!("☠ {}", tr("Armature")));
    ui.label(RichText::new(format!("{}: {}", tr("Bones"), a.bones.len())).weak());
    ui.horizontal(|ui| {
        act_button(ui, app, Act::TogglePose, false);
        act_button(ui, app, Act::ToggleEdit, false);
    });

    crate::ui_quickchar::armature_quick_panel(app, ui, id);
    crate::ui_autorig::retarget_panel(app, ui, id);
    act_button(ui, app, Act::EnableSprings, false);
    act_button(ui, app, Act::BakeSecondary, false);
    if let Some(i) = app.active_bone {
        if let Some(b) = a.bones.get(i) {
            let mut spring = b.spring.clone();
            let mut enabled = spring.is_some();
            ui.checkbox(&mut enabled, tr("Spring Bone"));
            if enabled && spring.is_none() {spring = Some(atlas_core::secondary::Spring::default());}
            if !enabled {spring=None;}
            if let Some(p) = &mut spring {
                ui.add(egui::Slider::new(&mut p.stiffness, 0.0..=200.0).text(tr("Stiffness")));
                ui.add(egui::Slider::new(&mut p.damping, 0.0..=1.0).text(tr("Damping")));
                ui.add(egui::Slider::new(&mut p.gravity, -2.0..=2.0).text(tr("Gravity")));
            }
            if spring != b.spring {
                if let Some(a)=app.scene.get_mut(id).and_then(|o|o.armature_mut()) {a.bones[i].spring=spring;}
                app.label("Spring Bone");
            }
        }
    }
    // Bone list.
    ui.separator();
    ui.label(RichText::new(tr("Bones")).strong());
    if a.bones.is_empty() {
        ui.label(RichText::new(tr("No bones yet: use Add Bone in Edit Mode.")).weak());
    }
    egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
        for (i, b) in a.bones.iter().enumerate() {
            let selected = if app.mode == Mode::Pose {
                app.pose_sel.contains(&i) || app.active_bone == Some(i)
            } else if app.mode == Mode::Edit {
                app.edit_sel.contains(&(i as u32))
            } else {
                app.active_bone == Some(i)
            };
            let parent = b.parent.and_then(|p| a.bones.get(p)).map(|p| p.name.as_str()).unwrap_or("–");
            let r = ui.selectable_label(selected, format!("☠ {}   → {parent}", b.name));
            if r.clicked() {
                app.active_bone = Some(i);
                if app.mode == Mode::Pose {
                    if ui.input(|i| i.modifiers.shift) {
                        if !app.pose_sel.remove(&i) {
                            app.pose_sel.insert(i);
                        }
                    } else {
                        app.pose_sel = [i].into_iter().collect();
                    }
                } else if app.mode == Mode::Edit {
                    if ui.input(|i| i.modifiers.shift) {
                        if !app.edit_sel.remove(&(i as u32)) {
                            app.edit_sel.insert(i as u32);
                        }
                    } else {
                        app.edit_sel = [i as u32].into_iter().collect();
                    }
                }
            }
            r.on_hover_text(format!("{} → {}", tr("Parent"), parent));
        }
    });

    if app.mode == Mode::Edit {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            act_button(ui, app, Act::AddBone, false);
            act_button(ui, app, Act::ExtrudeBone, false);
            act_button(ui, app, Act::ParentBone, false);
            act_button(ui, app, Act::Delete, false);
        });
        // Rest pose of the active bone.
        if let Some(bi) = app.active_bone {
            if let Some(b) = a.bones.get(bi).cloned() {
                ui.separator();
                ui.label(RichText::new(format!("☠ {}", b.name)).strong());
                let mut head = b.head;
                let mut tail = b.tail;
                let mut changed = false;
                egui::Grid::new("bone_rest").num_columns(2).spacing([4.0, 6.0]).show(ui, |ui| {
                    ui.vertical(|ui| changed |= vec3_row(ui, "Head", &mut head, 0.05, " m"));
                    ui.end_row();
                    ui.vertical(|ui| changed |= vec3_row(ui, "Tail", &mut tail, 0.05, " m"));
                    ui.end_row();
                });
                if changed {
                    if let Some(ab) = app.scene.get_mut(id).and_then(|ob| ob.armature_mut()) {
                        if let Some(bb) = ab.bones.get_mut(bi) {
                            bb.head = head;
                            bb.tail = tail;
                        }
                    }
                    app.label("Edit Bone");
                }
            }
        }
    }

    // Pose transform of the active bone.
    if app.mode == Mode::Pose {
        if let Some(bi) = app.active_bone {
            if let Some(b) = a.bones.get(bi).cloned() {
                ui.separator();
                ui.label(RichText::new(format!("☠ {}", b.name)).strong());
                let mut loc = b.loc;
                let mut rot = b.rot;
                let mut scl = b.scale;
                let mut key: Option<[String; 3]> = None;
                let mut auto = None;
                egui::Grid::new("bone_pose").num_columns(2).spacing([4.0, 6.0]).show(ui, |ui| {
                    ui.vertical(|ui| {
                        vec3_row(ui, "Location", &mut loc, 0.05, " m");
                    });
                    let p = bone_key_paths(bi, "location");
                    let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
                    if keyed_button(ui, &o, &r, frame) {
                        key = Some(p);
                    }
                    ui.end_row();
                    ui.vertical(|ui| {
                        vec3_row(ui, "Rotation", &mut rot, 1.0, "°");
                    });
                    let p = bone_key_paths(bi, "rotation");
                    let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
                    if keyed_button(ui, &o, &r, frame) {
                        key = Some(p);
                    }
                    ui.end_row();
                    ui.vertical(|ui| {
                        vec3_row(ui, "Scale", &mut scl, 0.01, "");
                    });
                    let p = bone_key_paths(bi, "scale");
                    let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
                    if keyed_button(ui, &o, &r, frame) {
                        key = Some(p);
                    }
                    ui.end_row();
                });
                if loc != b.loc || rot != b.rot || scl != b.scale {
                    if let Some(ab) = app.scene.get_mut(id).and_then(|ob| ob.armature_mut()) {
                        if let Some(bb) = ab.bones.get_mut(bi) {
                            (bb.loc, bb.rot, bb.scale) = (loc, rot, scl);
                        }
                    }
                    app.label("Pose Bone");
                    if app.auto_key {
                        auto = Some(bi);
                    }
                }
                if let Some(bi) = auto {
                    app.key_bone(id, bi);
                }
                if let Some(p) = key {
                    let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
                    app.key_property(id, &r);
                }
                ui.horizontal(|ui| {
                    if ui.button(format!("◆ {}", tr("Insert Keyframe"))).on_hover_text("I").clicked() {
                        app.insert_bone_key();
                    }
                });
                ui.horizontal(|ui| {
                    for act in [Act::ClearLocation, Act::ClearRotation, Act::ClearScale] {
                        act_button(ui, app, act, false);
                    }
                });
            }
        } else {
            ui.label(RichText::new(tr("Click a bone to pose it.")).weak());
        }
    }

    // IK constraints.
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("🎯 {}", tr("IK Constraints"))).strong());
    });
    act_button(ui, app, Act::AddIk, false);
    let mut arm = a.clone();
    let mut remove = None;
    let mut from_cursor = None;
    let mut key_ik = None;
    for (i, c) in arm.ik.iter_mut().enumerate() {
        let tip_name = arm.bones.get(c.tip).map(|b| b.name.clone()).unwrap_or_else(|| "?".into());
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut c.enabled, "").on_hover_text(tr("Enable"));
                ui.label(RichText::new(format!("{} → {tip_name}", tr("IK"))).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("🗑").on_hover_text(tr("Remove")).clicked() {
                        remove = Some(i);
                    }
                });
            });
            vec3_row(ui, "Target", &mut c.target, 0.05, " m");
            ui.add(egui::Slider::new(&mut c.chain_len, 1..=8).text(tr("Chain length")));
            ui.horizontal(|ui| {
                if ui.button(tr("From 3D Cursor")).on_hover_text(tr("Move the target to the 3D cursor")).clicked() {
                    from_cursor = Some(i);
                }
                let p = ik_key_paths(i);
                let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
                if keyed_button(ui, &o, &r, frame) {
                    key_ik = Some(p);
                }
            });
        });
    }
    if let Some(i) = remove {
        app.remove_ik(id, i);
    } else if let Some(i) = from_cursor {
        app.ik_target_from_cursor(id, i);
    } else {
        if let Some(p) = key_ik {
            let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
            app.key_property(id, &r);
        }
        if arm.ik != a.ik {
            if let Some(ab) = app.scene.get_mut(id).and_then(|ob| ob.armature_mut()) {
                ab.ik = arm.ik;
            }
            app.label("IK");
            if app.auto_key {
                // Key every edited target (cheap: only the IK curves).
                for i in 0..app.scene.get(id).and_then(|ob| ob.armature()).map(|ab| ab.ik.len()).unwrap_or(0) {
                    let p = ik_key_paths(i);
                    let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
                    app.key_property(id, &r);
                }
            }
        }
    }
}

/// Skinning + shape keys section, appended to the mesh Data tab.
pub fn mesh_rig_panel(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    ui.separator();
    ui.label(RichText::new(format!("☠ {}", tr("Skinning"))).strong());
    crate::ui_autorig::auto_rig_panel(app, ui, id);
    let skin = app.scene.get(id).and_then(|o| o.skin.clone());
    match skin {
        Some(s) => {
            let name = app.scene.get(s.armature).map(|a| a.name.clone()).unwrap_or_else(|| tr("Missing").to_string());
            ui.label(format!("{}: {name}", tr("Armature")));
            ui.horizontal(|ui| {
                if ui.button(tr("Update Weights")).on_hover_text(tr("Recompute automatic weights from the bones")).clicked() {
                    app.update_weights(id);
                }
                if ui.button(tr("Clear Skin")).clicked() {
                    app.clear_skin(id);
                }
            });
            weight_tools(app, ui, &s);
        }
        None => {
            let arms: Vec<(ObjId, String)> =
                app.scene.objects.iter().filter(|o| o.armature().is_some()).map(|o| (o.id, o.name.clone())).collect();
            if arms.is_empty() {
                ui.label(RichText::new(tr("Add an armature first (Add → Armature).")).weak());
            } else {
                ui.horizontal(|ui| {
                    ui.label(tr("Armature"));
                    egui::ComboBox::from_id_salt("skin_arm").selected_text(tr("Choose…")).show_ui(ui, |ui| {
                        for (aid, name) in &arms {
                            if ui.selectable_label(false, name).clicked() {
                                app.parent_mesh_to_armature(id, *aid);
                            }
                        }
                    });
                });
            }
            ui.label(RichText::new(tr("Parent the mesh so it follows the bones.")).weak());
        }
    }

    expression_tools(app, ui, id);
    crate::ui_quickchar::face_quick_panel(app, ui, id);
    ui.separator();
    ui.label(RichText::new(format!("◉ {}", tr("Shape Keys"))).strong());
    let data = app.scene.get(id).map(|o| o.shape_keys.clone()).unwrap_or_default();
    act_button(ui, app, Act::AddShapeKey, false);
    if data.keys.is_empty() {
        ui.label(RichText::new(tr("Sculpt the mesh, then add a key: the first click saves the basis.")).weak());
    }
    let mut data = data;
    let mut remove = None;
    let mut keyed = None;
    for (i, k) in data.keys.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.label(&k.name);
            let resp = ui.add(egui::Slider::new(&mut k.value, 0.0..=1.0).show_value(true));
            if resp.changed() && app.auto_key {
                keyed = Some(i);
            }
            let path = shape_key_path(i);
            if keyed_button(ui, app.scene.get(id).unwrap(), &[path.as_str()], app.frame.round()) {
                keyed = Some(i);
            }
            if ui.small_button("🗑").on_hover_text(tr("Remove")).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        app.remove_shape_key(id, i);
    } else {
        if let Some(i) = keyed {
            let path = shape_key_path(i);
            app.key_property(id, &[path.as_str()]);
        }
        let cur = app.scene.get(id).map(|o| o.shape_keys.clone()).unwrap_or_default();
        if data.keys != cur.keys {
            if let Some(o) = app.scene.get_mut(id) {
                o.shape_keys.keys = data.keys;
            }
            app.label("Shape Key");
        }
    }
}

/// Manual weights: pick a bone, see its weights as coloured dots in Edit
/// Mode, and assign/remove them on the selected vertices.
fn weight_tools(app: &mut App, ui: &mut egui::Ui, skin: &Skin) {
    let bones: Vec<String> =
        app.scene.get(skin.armature).and_then(|a| a.armature()).map(|a| a.bones.iter().map(|b| b.name.clone()).collect()).unwrap_or_default();
    if bones.is_empty() {
        return;
    }
    if app.rig_ui.weight_bone.as_ref().is_some_and(|b| !bones.contains(b)) {
        app.rig_ui.weight_bone = None;
    }
    ui.horizontal(|ui| {
        ui.label(tr("Weight bone"));
        let shown = app.rig_ui.weight_bone.clone().unwrap_or_else(|| tr("Choose…").to_string());
        egui::ComboBox::from_id_salt("weight_bone").selected_text(shown).show_ui(ui, |ui| {
            for b in &bones {
                if ui.selectable_label(app.rig_ui.weight_bone.as_ref() == Some(b), b).clicked() {
                    app.rig_ui.weight_bone = Some(b.clone());
                }
            }
        });
    })
    .response
    .on_hover_text(tr("In Edit Mode the vertices show this bone's weight: blue 0, green half, red 1"));
    act_button(ui, app, Act::PaintWeights, app.rig_ui.painting);
    if app.rig_ui.painting {
        for (act, brush) in [(Act::WeightAdd, atlas_core::weights::Brush::Add), (Act::WeightSubtract, atlas_core::weights::Brush::Subtract), (Act::WeightSmooth, atlas_core::weights::Brush::Smooth), (Act::WeightSet, atlas_core::weights::Brush::Set)] {
            act_button(ui, app, act, app.rig_ui.brush == brush);
        }
        ui.add(egui::Slider::new(&mut app.rig_ui.radius, 0.01..=5.).text(tr("Radius")));
        ui.add(egui::Slider::new(&mut app.rig_ui.strength, 0.01..=1.).text(tr("Strength")));
        ui.checkbox(&mut app.rig_ui.normalize, tr("Normalize weights"));
        ui.checkbox(&mut app.rig_ui.mirror, tr("Mirror X"));
    }
    if app.mode != Mode::Edit {
        ui.label(RichText::new(tr("Enter Edit Mode and select vertices to change their weights.")).weak());
        return;
    }
    ui.horizontal(|ui| {
        ui.label(tr("Weight"));
        ui.add(egui::Slider::new(&mut app.rig_ui.weight_value, 0.0..=1.0));
    });
    ui.horizontal_wrapped(|ui| {
        act_button(ui, app, Act::AssignWeight, false);
        act_button(ui, app, Act::RemoveWeight, false);
    });
}

fn expression_tools(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    ui.separator();
    ui.label(RichText::new(tr("Facial Expressions")).strong());
    ui.text_edit_singleline(&mut app.rig_ui.expression_name);
    act_button(ui, app, Act::SaveExpression, false);
    let expressions = app.scene.get(id).map(|o| o.expressions.clone()).unwrap_or_default();
    for (i,e) in expressions.iter().enumerate() {
        if ui.selectable_label(app.rig_ui.expression_index == i, &e.name).clicked() { app.rig_ui.expression_index = i; Act::ApplyExpression.run(app, ui.ctx()); }
    }
    ui.menu_button(tr("Copy Expressions from Model"), |ui| {
        let models: Vec<_> = app.scene.objects.iter().filter(|o| o.id != id && !o.expressions.is_empty()).map(|o| (o.name.clone(),o.expressions.clone())).collect();
        for (name,expressions) in models {
            if ui.button(name).clicked() {
                if let Some(object) = app.scene.get_mut(id) {
                    for e in expressions { object.expressions.retain(|old| old.name != e.name); object.expressions.push(e); }
                }
                app.label("Copy Expressions from Model"); app.commit(); ui.close();
            }
        }
    });
    ui.label(RichText::new(tr("Expressions travel with the model in My Models.")).weak());
}

pub fn cancel_weight_stroke(app: &mut App) {
    if let Some((id, skin)) = app.rig_ui.stroke.take() { if let Some(o) = app.scene.get_mut(id) { o.skin = Some(skin); } }
}

pub fn weight_input(app: &mut App, ctx: &egui::Context, resp: &egui::Response, eye: &Eye, size: Vec2) {
    crate::sculpt_tool::navigate(app, ctx, resp, size, app.rig_ui.stroke.is_some());
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) { cancel_weight_stroke(app); return; }
    if !ctx.input(|i| i.pointer.primary_down()) {
        if app.rig_ui.stroke.take().is_some() { app.label("Paint Bone Weights"); app.commit(); }
        return;
    }
    let Some(pos) = ctx.input(|i| i.pointer.latest_pos()) else { return };
    if !resp.rect.contains(pos) { return; }
    if app.rig_ui.stroke.is_none() && !(resp.hovered() && ctx.input(|i| i.pointer.primary_pressed() && !i.modifiers.alt)) { return; }
    let Some(id) = app.active() else { return };
    let Some(bone) = app.rig_ui.weight_bone.clone() else { return };
    let Some(object) = app.scene.get(id) else { return };
    let (Some(mesh), Some(skin)) = (object.mesh().cloned(), object.skin.clone()) else { return };
    let bones: Vec<_> = app.scene.get(skin.armature).and_then(|o| o.armature()).map(|a| a.bones.iter().map(|b| b.name.clone()).collect()).unwrap_or_default();
    let world = app.scene.world_matrix(id);
    if world.determinant().abs() < 1e-10 { return; }
    let inv = world.inverse();
    let (ro,rd) = eye.ray(Vec2::new(pos.x,pos.y));
    let Some((t,face)) = mesh.raycast(inv.transform_point3(ro), inv.transform_vector3(rd)) else { return };
    // Normals use the inverse transpose, including nonuniform object scale.
    let normal = inv.transpose().transform_vector3(mesh.face_normal(&mesh.faces[face])).normalize_or_zero();
    if normal.dot(rd) >= 0. { return; }
    let blocked = |origin: Vec3, direction: Vec3, distance: f32| app.scene.objects.iter().filter(|o| o.visible).any(|o| {
        let Some(m) = o.mesh() else { return false };
        let inverse = app.scene.world_matrix(o.id).inverse();
        m.raycast(inverse.transform_point3(origin), inverse.transform_vector3(direction)).is_some_and(|(hit,_)| hit < distance - 1e-4 * distance.max(1.))
    });
    if blocked(ro,rd,t) { return; }
    let visible: Vec<_> = mesh.verts.iter().map(|p| {
        if p.distance(inv.transform_point3(ro+rd*t)) >= app.rig_ui.radius { return false; }
        let wp = world.transform_point3(*p);
        let Some(screen) = eye.project(wp) else { return false };
        let (origin, direction) = eye.ray(screen);
        let distance = (wp-origin).dot(direction);
        distance > 1e-6 && !blocked(origin,direction,distance)
    }).collect();
    let dab = atlas_core::weights::Dab { center: inv.transform_point3(ro+rd*t), radius: app.rig_ui.radius, strength: app.rig_ui.strength, value: app.rig_ui.weight_value, brush: app.rig_ui.brush, normalize: app.rig_ui.normalize, mirror: app.rig_ui.mirror };
    if app.rig_ui.stroke.is_none() { app.rig_ui.stroke = Some((id,skin)); }
    if let Some(skin) = app.scene.get_mut(id).and_then(|o| o.skin.as_mut()) { skin.paint_dab(&mesh,&bone,&dab,&visible,&bones); }
    ctx.request_repaint();
}
