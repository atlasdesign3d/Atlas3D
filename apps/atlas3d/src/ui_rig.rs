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
use atlas_core::mesh::{Mesh, MeshBvh};
use atlas_core::rig::{self, Armature, Capture, IkChain, IkSolver, Skin};
use atlas_core::scene::{ObjId, ObjKind, Object, Scene};
use eframe::egui::{self, Color32, Pos2, RichText, Stroke};
use std::collections::HashSet;
use std::sync::Arc;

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

/// Skinning algorithm for automatic bone weights.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SkinMethod {
    /// Geodesic Voxel Binding (prevents limb-to-torso and finger bleeding).
    #[default]
    GeodesicVoxel,
    /// Fast Euclidean segment-distance skinning.
    FastDistance,
}

impl SkinMethod {
    pub fn name(self) -> &'static str {
        match self {
            SkinMethod::GeodesicVoxel => "Geodesic Voxel",
            SkinMethod::FastDistance => "Fast Distance",
        }
    }
}

/// Stored bone pose transforms for Copy / Paste / Paste Mirrored in Pose Mode.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PoseClipboard {
    /// `(bone_name, loc, rot_deg, scale)`
    pub bones: Vec<(String, Vec3, Vec3, Vec3)>,
}

/// Mirror a bone's local pose transform across the X = 0 (YZ) plane.
pub fn mirror_pose_transform(loc: Vec3, rot: Vec3, scale: Vec3) -> (Vec3, Vec3, Vec3) {
    (
        Vec3::new(-loc.x, loc.y, loc.z),
        Vec3::new(rot.x, -rot.y, -rot.z),
        scale,
    )
}

/// Capture selected bone poses (or all bones if `indices` is empty) into a clipboard.
pub fn capture_pose(arm: &Armature, indices: &[usize]) -> PoseClipboard {
    let mut bones = Vec::new();
    if indices.is_empty() {
        for b in &arm.bones {
            bones.push((b.name.clone(), b.loc, b.rot, b.scale));
        }
    } else {
        for &i in indices {
            if let Some(b) = arm.bones.get(i) {
                bones.push((b.name.clone(), b.loc, b.rot, b.scale));
            }
        }
    }
    PoseClipboard { bones }
}

/// Apply `clip` onto `arm`, optionally mirroring bone names (`.L` <-> `.R`)
/// and flipping X-axis translation / Y,Z rotations. Returns bones updated.
pub fn apply_pose_clipboard(arm: &mut Armature, clip: &PoseClipboard, mirrored: bool) -> usize {
    let mut count = 0usize;
    for (name, loc, rot, scale) in &clip.bones {
        let target_name = if mirrored {
            atlas_core::weights::mirrored_bone(name)
        } else {
            name.clone()
        };
        let Some(idx) = arm.find(&target_name) else {
            continue;
        };
        let (l, r, s) = if mirrored {
            mirror_pose_transform(*loc, *rot, *scale)
        } else {
            (*loc, *rot, *scale)
        };
        let b = &mut arm.bones[idx];
        b.loc = l;
        b.rot = r;
        b.scale = s;
        count += 1;
    }
    count
}

/// Cached BVH for the active weight-painted mesh so raycasts & occlusion run in O(log F).
#[derive(Clone)]
pub struct WeightBvhCache {
    pub obj: ObjId,
    pub mesh_ptr: usize,
    pub mesh_rev: u64,
    pub bvh: Arc<MeshBvh>,
}

/// Active interactive viewport drag for an IK target/pole or Auto-Rig marker.
#[derive(Clone)]
pub enum RigHandleDrag {
    Ik {
        arm: ObjId,
        idx: usize,
        pole: bool,
        before: Box<Scene>,
    },
    AutoRigMarker {
        mesh: ObjId,
        /// 0..8 = Markers::points_mut index, 8 = Head top
        idx: usize,
        mirrored: bool,
    },
}

/// Rig tool settings kept between frames (not saved in the scene).
#[derive(Clone)]
pub struct RigUi {
    /// Bone whose weights are painted/shown on a skinned mesh.
    pub weight_bone: Option<String>,
    /// Weight given by "Assign Weight to Bone" (0-1).
    pub weight_value: f32,
    pub painting: bool,
    /// Tap/click a bone in the viewport to switch active painted bone.
    pub pick_bone_mode: bool,
    pub brush: atlas_core::weights::Brush,
    pub radius: f32,
    pub strength: f32,
    pub normalize: bool,
    pub mirror: bool,
    pub stroke: Option<(ObjId, Skin)>,
    pub last_pos: Option<Vec2>,
    pub cursor_px: Option<(Pos2, f32)>,
    pub weight_rev: u64,
    pub bvh_cache: Option<WeightBvhCache>,
    pub skin_method: SkinMethod,
    pub geodesic_res: usize,
    pub handle_drag: Option<RigHandleDrag>,
    pub pose_clipboard: PoseClipboard,
    pub expression_name: String,
    pub expression_index: usize,
    pub clip_index: usize,
    pub quick: crate::ui_quickchar::QuickUi,
    pub auto: crate::ui_autorig::AutoRigUi,
}

impl Default for RigUi {
    fn default() -> Self {
        Self {
            weight_bone: None,
            weight_value: 1.0,
            painting: false,
            pick_bone_mode: false,
            brush: Default::default(),
            radius: 0.5,
            strength: 0.5,
            normalize: true,
            mirror: false,
            stroke: None,
            last_pos: None,
            cursor_px: None,
            weight_rev: 0,
            bvh_cache: None,
            skin_method: SkinMethod::GeodesicVoxel,
            geodesic_res: atlas_core::autorig::DEFAULT_GEODESIC_RESOLUTION,
            handle_drag: None,
            pose_clipboard: PoseClipboard::default(),
            expression_name: "Expression".into(),
            expression_index: 0,
            clip_index: 0,
            quick: Default::default(),
            auto: Default::default(),
        }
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

    /// The skeleton to work on: the active armature, the one a selected
    /// model is skinned to or parented under, or the only one in the scene.
    pub fn target_armature_id(&self) -> Option<ObjId> {
        if let Some(id) = self.active_armature_id() {
            return Some(id);
        }
        let is_arm = |id: ObjId| self.scene.get(id).is_some_and(|o| o.armature().is_some());
        for &id in self.selection.iter().rev() {
            let Some(o) = self.scene.get(id) else { continue };
            if let Some(s) = o.skin.as_ref().filter(|s| is_arm(s.armature)) {
                return Some(s.armature);
            }
            if let Some(p) = o.parent.filter(|p| is_arm(*p)) {
                return Some(p);
            }
        }
        let mut arms = self.scene.objects.iter().filter(|o| o.armature().is_some());
        match (arms.next(), arms.next()) {
            (Some(a), None) => Some(a.id),
            _ => None,
        }
    }

    /// One tap: IK on legs and arms, knee/elbow poles and control shapes on
    /// any skeleton (imported ones too), found from the bone names or shape.
    pub fn create_controls(&mut self) {
        let Some(id) = self.target_armature_id() else {
            self.toast(tr("Select a character or its skeleton first"));
            return;
        };
        let Some(a) = self.scene.get_mut(id).and_then(|o| o.armature_mut()) else { return };
        let r = atlas_core::autocontrols::add_controls(a);
        if r.is_empty() {
            self.toast(tr("This skeleton already has its controls"));
            return;
        }
        if self.mode != Mode::Object {
            self.set_object_mode();
        }
        self.select_only(id);
        self.label("Create Controls");
        self.toast(format!(
            "{}: {} {} · {} {} · {} {}",
            tr("Controls ready"),
            r.legs,
            tr("legs"),
            r.arms,
            tr("arms"),
            r.shaped,
            tr("shapes")
        ));
        if r.guessed {
            self.toast(tr("The bone names said nothing, so the limbs were found from the skeleton's shape: check them in Pose Mode"));
        }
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

    /// Copy selected bones' pose (or all bones if none selected) into the pose clipboard.
    pub fn copy_pose(&mut self) {
        let Some(id) = self.active_armature_id() else { return };
        let targets = self.pose_targets();
        let Some(arm) = self.scene.get(id).and_then(|o| o.armature()) else { return };
        let clip = capture_pose(arm, &targets);
        let n = clip.bones.len();
        self.rig_ui.pose_clipboard = clip;
        self.toast(format!("{}: {n}", tr("Pose copied")));
    }

    /// Paste stored bone poses onto the active armature (optionally mirrored across X).
    pub fn paste_pose(&mut self, mirrored: bool) {
        let Some(id) = self.active_armature_id() else { return };
        if self.rig_ui.pose_clipboard.bones.is_empty() {
            self.toast(tr("Copy a pose first"));
            return;
        }
        let clip = self.rig_ui.pose_clipboard.clone();
        let count = self
            .scene
            .get_mut(id)
            .and_then(|o| o.armature_mut())
            .map(|arm| apply_pose_clipboard(arm, &clip, mirrored))
            .unwrap_or(0);
        if count == 0 {
            self.toast(tr("No matching bones in armature"));
            return;
        }
        if self.auto_key {
            let names: Vec<String> = clip
                .bones
                .iter()
                .map(|(n, _, _, _)| if mirrored { atlas_core::weights::mirrored_bone(n) } else { n.clone() })
                .collect();
            let indices: Vec<usize> = self
                .scene
                .get(id)
                .and_then(|o| o.armature())
                .map(|arm| names.iter().filter_map(|n| arm.find(n)).collect())
                .unwrap_or_default();
            for b in indices {
                self.key_bone(id, b);
            }
        }
        self.label(if mirrored { "Paste Pose Mirrored" } else { "Paste Pose" });
        self.toast(format!(
            "{}: {count}",
            if mirrored { tr("Mirrored pose pasted") } else { tr("Pose pasted") }
        ));
    }

    /// Reset selected bones (or all bones if none selected) to rest pose in one click.
    pub fn reset_pose(&mut self) {
        let Some(id) = self.active_armature_id() else { return };
        let mut bones = self.pose_targets();
        let all_len = self
            .scene
            .get(id)
            .and_then(|o| o.armature())
            .map(|a| a.bones.len())
            .unwrap_or(0);
        if bones.is_empty() {
            bones = (0..all_len).collect();
        }
        if let Some(a) = self.scene.get_mut(id).and_then(|o| o.armature_mut()) {
            for &b in &bones {
                if let Some(bone) = a.bones.get_mut(b) {
                    bone.clear_pose();
                }
            }
        }
        if self.auto_key {
            for b in bones {
                self.key_bone(id, b);
            }
        }
        self.label("Reset Pose");
    }

    /// Find a skinned mesh bound to the active armature (or the active skinned mesh itself).
    pub fn skinned_mesh_for_rig(&self) -> Option<ObjId> {
        if let Some(id) = self.active() {
            if let Some(o) = self.scene.get(id) {
                if o.mesh().is_some() && o.skin.is_some() {
                    return Some(id);
                }
                if o.armature().is_some() {
                    return self
                        .scene
                        .objects
                        .iter()
                        .find(|m| m.mesh().is_some() && m.skin.as_ref().is_some_and(|s| s.armature == id))
                        .map(|m| m.id);
                }
            }
        }
        None
    }

    /// Toggle smooth heatmap Weight Painting from Object, Edit, or Pose mode.
    pub fn toggle_weight_paint(&mut self) {
        if self.rig_ui.stroke.take().is_some() {
            self.label("Paint Bone Weights");
            self.commit();
        }
        if self.rig_ui.painting {
            self.rig_ui.painting = false;
            self.rig_ui.pick_bone_mode = false;
            self.rig_ui.last_pos = None;
            self.rig_ui.cursor_px = None;
            self.base_mesh_cache.clear();
            return;
        }
        let Some(mesh_id) = self.skinned_mesh_for_rig() else {
            self.toast(tr("Bind a mesh to an armature first"));
            return;
        };
        let preferred_bone = self.active_armature_id().and_then(|aid| {
            let bi = self.active_bone?;
            self.scene.get(aid)?.armature()?.bones.get(bi).map(|b| b.name.clone())
        });
        if self.active() != Some(mesh_id) {
            self.set_object_mode();
            self.select_only(mesh_id);
        }
        if self.mode != Mode::Edit {
            self.toggle_edit();
        }
        // Auto-select preferred bone or first bone of the armature so the heatmap shows immediately.
        if let Some(b) = preferred_bone {
            self.rig_ui.weight_bone = Some(b);
        } else if self.rig_ui.weight_bone.is_none() {
            let first = self
                .scene
                .get(mesh_id)
                .and_then(|o| o.skin.as_ref())
                .and_then(|s| self.scene.get(s.armature))
                .and_then(|a| a.armature())
                .and_then(|a| a.bones.first())
                .map(|b| b.name.clone());
            self.rig_ui.weight_bone = first;
        }
        self.rig_ui.painting = true;
        self.rig_ui.last_pos = None;
        self.rig_ui.weight_rev = self.rig_ui.weight_rev.wrapping_add(1);
    }

    pub fn weight_normalize_all(&mut self) {
        let Some(id) = self.skinned_mesh_for_rig() else { return };
        let nverts = self.scene.get(id).and_then(|o| o.mesh()).map(|m| m.verts.len()).unwrap_or(0);
        if let Some(skin) = self.scene.get_mut(id).and_then(|o| o.skin.as_mut()) {
            skin.normalize_all(nverts);
        }
        self.rig_ui.weight_rev = self.rig_ui.weight_rev.wrapping_add(1);
        self.label("Normalize Weights");
        self.toast(tr("All vertex weights normalized"));
    }

    pub fn weight_limit_4(&mut self) {
        let Some(id) = self.skinned_mesh_for_rig() else { return };
        let nverts = self.scene.get(id).and_then(|o| o.mesh()).map(|m| m.verts.len()).unwrap_or(0);
        if let Some(skin) = self.scene.get_mut(id).and_then(|o| o.skin.as_mut()) {
            skin.limit_influences(nverts, 4);
        }
        self.rig_ui.weight_rev = self.rig_ui.weight_rev.wrapping_add(1);
        self.label("Limit 4 Bones");
        self.toast(tr("Limited to top 4 bone influences per vertex"));
    }

    pub fn weight_smooth_all(&mut self) {
        let Some(id) = self.skinned_mesh_for_rig() else { return };
        let Some(bone) = self.rig_ui.weight_bone.clone() else {
            self.toast(tr("Select a bone first"));
            return;
        };
        let Some(mesh) = self.scene.get(id).and_then(|o| o.mesh()).cloned() else { return };
        let norm = self.rig_ui.normalize;
        if let Some(skin) = self.scene.get_mut(id).and_then(|o| o.skin.as_mut()) {
            skin.smooth_bone_weights(&mesh, &bone, 0.5, 2, norm);
        }
        self.rig_ui.weight_rev = self.rig_ui.weight_rev.wrapping_add(1);
        self.label("Smooth Weights");
    }

    pub fn weight_mirror_x(&mut self) {
        let Some(id) = self.skinned_mesh_for_rig() else { return };
        let Some(mesh) = self.scene.get(id).and_then(|o| o.mesh()).cloned() else { return };
        let arm_id = self.scene.get(id).and_then(|o| o.skin.as_ref()).map(|s| s.armature);
        let bones: Vec<String> = arm_id
            .and_then(|aid| self.scene.get(aid))
            .and_then(|a| a.armature())
            .map(|a| a.bones.iter().map(|b| b.name.clone()).collect())
            .unwrap_or_default();
        let active_bone = self.rig_ui.weight_bone.clone();
        let norm = self.rig_ui.normalize;
        let mirrored = self
            .scene
            .get_mut(id)
            .and_then(|o| o.skin.as_mut())
            .map(|skin| skin.mirror_weights_x(&mesh, active_bone.as_deref(), &bones, norm))
            .unwrap_or(0);
        self.rig_ui.weight_rev = self.rig_ui.weight_rev.wrapping_add(1);
        self.label("Mirror Weights X");
        if mirrored == 0 {
            self.toast(tr("No matching L/R bone pair to mirror"));
        } else {
            self.toast(tr("Weights mirrored across X"));
        }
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

    /// Parent a mesh to an armature with automatic weights (Geodesic Voxel by default,
    /// or Fast Distance fallback).
    pub fn parent_mesh_to_armature(&mut self, mesh_id: ObjId, arm_id: ObjId) {
        let mw = self.scene.world_matrix(mesh_id);
        let aw = self.scene.world_matrix(arm_id);
        let mesh = self.scene.get(mesh_id).and_then(|o| o.mesh()).cloned();
        let arm = self.scene.get(arm_id).and_then(|o| o.armature()).cloned();
        let (Some(mesh), Some(arm)) = (mesh, arm) else { return };
        let mesh_to_arm = aw.inverse() * mw;
        let weights = match self.rig_ui.skin_method {
            SkinMethod::GeodesicVoxel => {
                Skin::automatic_geodesic_weights(&mesh, &arm, mesh_to_arm, self.rig_ui.geodesic_res)
            }
            SkinMethod::FastDistance => Skin::automatic(&mesh, &arm, mesh_to_arm),
        };
        self.scene.set_parent(mesh_id, Some(arm_id));
        if let Some(o) = self.scene.get_mut(mesh_id) {
            o.skin = Some(Skin { armature: arm_id, inverse_bind: Vec::new(), weights: weights.into() });
        }
        self.rig_ui.weight_rev = self.rig_ui.weight_rev.wrapping_add(1);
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
                let mesh_to_arm = aw.inverse() * mw;
                let weights = match self.rig_ui.skin_method {
                    SkinMethod::GeodesicVoxel => Skin::automatic_geodesic_weights(
                        &mesh,
                        &arm_data,
                        mesh_to_arm,
                        self.rig_ui.geodesic_res,
                    ),
                    SkinMethod::FastDistance => Skin::automatic(&mesh, &arm_data, mesh_to_arm),
                };
                if let Some(o) = self.scene.get_mut(mesh_id) {
                    o.skin = Some(Skin { armature: arm, inverse_bind: Vec::new(), weights: weights.into() });
                }
                self.rig_ui.weight_rev = self.rig_ui.weight_rev.wrapping_add(1);
                self.label("Update Weights");
            }
        }
    }

    /// Add a skeleton read from a model file: one armature at the 3D
    /// cursor (like the imported meshes), with those meshes parented and
    /// skinned to it. `meshes[i]` is the object made from imported mesh `i`.
    /// The new armature object, if the rig has bones.
    pub fn add_imported_rig(&mut self, rig: atlas_core::io::rigged::ImportedRig, meshes: &[ObjId]) -> Option<ObjId> {
        if rig.armature.bones.is_empty() {
            return None;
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
        Some(arm)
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
        self.rig_ui.weight_rev = self.rig_ui.weight_rev.wrapping_add(1);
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
                a.ik.push(IkChain {
                    tip,
                    target,
                    chain_len: 2,
                    enabled: true,
                    solver: IkSolver::Analytic2Bone,
                    pole_target: None,
                });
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

    pub fn ik_pole_from_cursor(&mut self, arm_id: ObjId, i: usize) {
        let w = self.scene.world_matrix(arm_id);
        let t = w.inverse().transform_point3(self.scene.cursor);
        if let Some(a) = self.scene.get_mut(arm_id).and_then(|o| o.armature_mut()) {
            if let Some(c) = a.ik.get_mut(i) {
                c.pole_target = Some(t);
            }
        }
        self.label("IK Pole Target");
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

    /// The pose the bones are drawn and picked in: the one the skinned
    /// meshes use (`Scene::evaluated`). Only spring bones need the secondary
    /// simulation; without them it re-ran the animation from the first frame
    /// several times per frame (slow on phones) and drew the keyed pose
    /// instead of the one being edited, apart from the mesh.
    pub fn shown_pose(&self, arm_id: ObjId, a: &atlas_core::rig::Armature) -> atlas_core::rig::Armature {
        if a.bones.iter().any(|b| b.spring.is_some()) {
            atlas_core::secondary::spring_pose(&self.scene, arm_id, self.frame).unwrap_or_else(|_| a.clone())
        } else {
            a.clone()
        }
    }

    /// Head/tail of every bone in world space (rest pose in Edit Mode so
    /// bones are edited where they are defined, posed elsewhere).
    pub fn bone_world_endpoints(&self, arm_id: ObjId, use_rest: bool) -> Option<Vec<(Vec3, Vec3)>> {
        let o = self.scene.get(arm_id)?;
        let a = o.armature()?;
        let w = self.scene.world_matrix(arm_id);
        let ends: Vec<(Vec3, Vec3)> =
            if use_rest { a.bones.iter().map(|b| (b.head, b.tail)).collect() } else { self.shown_pose(arm_id, a).solved_endpoints() };
        Some(ends.into_iter().map(|(h, t)| (w.transform_point3(h), w.transform_point3(t))).collect())
    }

    /// Posed line segments of every bone in world space: the bone line, or
    /// its shape for rig controls (Object and Pose Mode only).
    pub fn bone_world_shapes(&self, arm_id: ObjId) -> Option<Vec<Vec<(Vec3, Vec3)>>> {
        let o = self.scene.get(arm_id)?;
        let a = o.armature()?;
        let w = self.scene.world_matrix(arm_id);
        let posed = self.shown_pose(arm_id, a);
        Some(
            posed
                .shape_segments()
                .into_iter()
                .map(|segs| segs.into_iter().map(|(p, q)| (w.transform_point3(p), w.transform_point3(q))).collect())
                .collect(),
        )
    }

    /// Nearest bone to the cursor, with its depth along the ray. Rig
    /// controls are picked anywhere along their shape.
    pub fn pick_bone_depth(&self, eye: &Eye, m: Vec2, arm_id: ObjId, use_rest: bool) -> Option<(usize, f32)> {
        let segs: Vec<Vec<(Vec3, Vec3)>> = if use_rest {
            self.bone_world_endpoints(arm_id, true)?.into_iter().map(|e| vec![e]).collect()
        } else {
            self.bone_world_shapes(arm_id)?
        };
        let (o, d) = eye.ray(m);
        let lim = if self.prefs.touch { 26.0 } else { 15.0 };
        let mut best: Option<(f32, usize)> = None;
        for (i, lines) in segs.iter().enumerate() {
            for (h, t) in lines {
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
        let Some(mut a) = self.scene.get(arm).and_then(|o| o.armature()).cloned() else { return };
        // Frames from the pose when the drag began: measured from the pose
        // already changed by this drag, the rotation was added again every
        // frame and the bones twisted more and more.
        for (n, &b) in bones.iter().enumerate() {
            if let (Some(bone), Some(&(l, q, sc))) = (a.bones.get_mut(b), start.get(n)) {
                bone.loc = l;
                bone.set_quat(q);
                bone.scale = sc;
            }
        }
        let globals = a.pose_globals();
        let pose_frame = |b: usize| arm_world * a.pose_frame(b, &globals);
        // A bone whose parent (or grand-parent…) is also selected already
        // follows it: turning it too bent the arm twice as much («broken» bone).
        let has_selected_ancestor = |b: usize| {
            let mut p = a.bones.get(b).and_then(|x| x.parent);
            let mut guard = 0;
            while let Some(i) = p {
                if bones.contains(&i) {
                    return true;
                }
                guard += 1;
                if guard > a.bones.len() {
                    break;
                }
                p = a.bones.get(i).and_then(|x| x.parent);
            }
            false
        };
        let skip: Vec<bool> = bones.iter().map(|&b| has_selected_ancestor(b)).collect();
        let bones = bones.to_vec();
        let start = start.to_vec();
        let Some(am) = self.scene.get_mut(arm).and_then(|o| o.armature_mut()) else { return };
        for (n, &b) in bones.iter().enumerate() {
            if skip[n] {
                continue;
            }
            let Some(bone) = am.bones.get_mut(b) else { continue };
            let (ls, qs, ss) = start[n];
            match kind {
                XKind::Move => {
                    bone.loc = ls + pose_frame(b).inverse().transform_vector3(d.w_axis.truncate());
                }
                XKind::Rotate => {
                    let (_, qd, _) = d.to_scale_rotation_translation();
                    let (_, qp, _) = pose_frame(b).to_scale_rotation_translation();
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
        let mut batches_pts: Vec<Batch> = Vec::new();
        let ids: Vec<ObjId> = self.scene.objects.iter().filter(|o| o.visible && o.armature().is_some()).map(|o| o.id).collect();
        for arm_id in ids {
            let mut points = Batch { points: true, point_size: pt, depth_test: false, ..Default::default() };
            let mut sel_points = Batch { points: true, point_size: pt + 3.0, depth_test: false, ..Default::default() };
            let o = self.scene.get(arm_id).unwrap().clone();
            let a = o.armature().unwrap();
            let w = self.scene.world_matrix(arm_id);
            let use_rest = self.mode == Mode::Edit && Some(arm_id) == self.active();
            let posed = if use_rest { None } else { Some(self.shown_pose(arm_id, a)) };
            let ends: Vec<(Vec3, Vec3)> = match &posed {
                None => a.bones.iter().map(|b| (b.head, b.tail)).collect(),
                Some(p) => p.solved_endpoints(),
            };
            // Rig controls (bone shapes) replace the stick outside Edit Mode.
            let shapes: Option<Vec<Vec<(Vec3, Vec3)>>> = posed.as_ref().filter(|p| p.bones.iter().any(|b| b.shape != atlas_core::rig::BoneShape::Stick)).map(|p| p.shape_segments());
            // Joint dots shrink with the rig on screen: at a fixed size a far
            // (or small-boned) character turned into one blue blob.
            if let Some(eye) = self.last_eye {
                let mut lens: Vec<f32> = ends
                    .iter()
                    .map(|(h, t)| {
                        let (h, t) = (w.transform_point3(*h), w.transform_point3(*t));
                        h.distance(t) / eye.units_per_px((h + t) * 0.5).max(1e-9)
                    })
                    .filter(|l| l.is_finite() && *l > 0.0)
                    .collect();
                lens.sort_by(f32::total_cmp);
                if let Some(&median) = lens.get(lens.len() / 2) {
                    let size = (median * 0.35).clamp(3.0, pt);
                    points.point_size = size;
                    sel_points.point_size = size + 3.0;
                }
            }
            // A tail that is a child's head is drawn once (by the child).
            let mut tail_joint = vec![false; a.bones.len()];
            for (c, cb) in a.bones.iter().enumerate() {
                if let (Some(p), Some(e)) = (cb.parent, ends.get(c)) {
                    if ends.get(p).is_some_and(|pe| pe.1.distance(e.0) < 1e-4) && p < tail_joint.len() {
                        tail_joint[p] = true;
                    }
                }
            }
            let is_active = Some(arm_id) == self.active();
            let painted_bone = if self.rig_ui.painting {
                self.active()
                    .and_then(|mid| self.scene.get(mid))
                    .and_then(|mo| mo.skin.as_ref())
                    .filter(|s| s.armature == arm_id)
                    .and(self.rig_ui.weight_bone.as_deref())
            } else {
                None
            };
            for (i, b) in a.bones.iter().enumerate() {
                let (h, t) = (w.transform_point3(ends[i].0), w.transform_point3(ends[i].1));
                let selected = is_active
                    && ((self.mode == Mode::Pose && (self.pose_sel.contains(&i) || self.active_bone == Some(i)))
                        || (self.mode == Mode::Edit && self.edit_sel.contains(&(i as u32))));
                let active = is_active && self.active_bone == Some(i) && self.mode != Mode::Object;
                let is_painted = painted_bone.is_some_and(|bn| bn == b.name);
                let col = if is_painted {
                    [0.15, 0.95, 1.0, 1.0]
                } else if active {
                    [1.0, 0.8, 0.2, 1.0]
                } else if selected {
                    [1.0, 0.55, 0.1, 1.0]
                } else {
                    base
                };
                if let Some(segs) = shapes.as_ref().and_then(|sh| sh.get(i)).filter(|_| b.shape != atlas_core::rig::BoneShape::Stick) {
                    let c = if is_painted || active || selected {
                        col
                    } else {
                        let rgb = b.shape_color.unwrap_or([0.25, 0.85, 0.65]);
                        [rgb[0], rgb[1], rgb[2], 1.0]
                    };
                    for (p, q) in segs {
                        lines.line(w.transform_point3(*p), w.transform_point3(*q), c);
                    }
                    continue;
                }
                lines.line(h, t, col);
                if let Some(p) = b.parent {
                    if let Some(ph) = ends.get(p) {
                        let parent_tail = w.transform_point3(ph.1);
                        if h.distance(parent_tail) > 1e-4 {
                            lines.line(parent_tail, h, [0.5, 0.5, 0.5, 0.6]);
                        }
                    }
                }
                let tail_is_joint = tail_joint.get(i).copied().unwrap_or(false);
                if selected || is_painted {
                    sel_points.point(h, col);
                    if !tail_is_joint {
                        sel_points.point(t, col);
                    }
                } else {
                    points.point(h, joint);
                    if !tail_is_joint {
                        points.point(t, joint);
                    }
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
                if let Some(pole) = c.pole_target {
                    let wp = w.transform_point3(pole);
                    let sp = self.last_eye.map(|e| e.units_per_px(wp) * 8.0).unwrap_or(0.16);
                    let pcol = [0.2, 0.9, 1.0, 1.0];
                    for ax in Vec3::AXES {
                        lines.line(wp - ax * sp, wp + ax * sp, pcol);
                    }
                    let chain = a.chain_bones(c.tip, c.chain_len);
                    if let Some(&mid_b) = chain.get(chain.len() / 2) {
                        if let Some((mh, _)) = ends.get(mid_b) {
                            lines.line(w.transform_point3(*mh), wp, [0.2, 0.9, 1.0, 0.45]);
                        }
                    }
                }
            }
            batches_pts.push(points);
            batches_pts.push(sel_points);
        }
        let mut batches = vec![lines];
        batches.extend(batches_pts);
        if !self.rig_ui.painting {
            batches.extend(self.weight_dots());
        }
        batches
    }

    /// Mesh Edit Mode on a skinned mesh (when not in smooth heatmap Weight Painting):
    /// subtle vertex dots coloured by the chosen bone's weight.
    fn weight_dots(&self) -> Option<Batch> {
        if self.mode != Mode::Edit || self.rig_ui.painting {
            return None;
        }
        let id = self.active()?;
        let o = self.scene.get(id)?;
        let (mesh, skin, bone) = (o.mesh()?, o.skin.as_ref()?, self.rig_ui.weight_bone.as_ref()?);
        let size = if self.prefs.touch { 5.0 } else { 3.5 };
        let mut dots = Batch { points: true, point_size: size, depth_test: true, model: self.scene.world_matrix(id), ..Default::default() };
        for (v, p) in mesh.verts.iter().enumerate() {
            dots.point(*p, weight_color(skin.weight(bone, v)));
        }
        Some(dots)
    }
}

/// Smooth 5-stop weight heatmap colour: blue 0 -> cyan 0.25 -> green 0.5 -> yellow 0.75 -> red 1.0.
pub fn weight_color(w: f32) -> [f32; 4] {
    atlas_core::weights::heatmap_color(w)
}

/// 2D viewport overlay for Weight Painting: brush radius circle cursor and pick-bone indicator.
pub fn weight_overlay(app: &App, painter: &egui::Painter) {
    if !app.rig_ui.painting {
        return;
    }
    if let Some((center, px_r)) = app.rig_ui.cursor_px {
        let r = px_r.clamp(6.0, 240.0);
        let (col, inner) = if app.rig_ui.pick_bone_mode {
            (Color32::from_rgb(60, 230, 255), Color32::from_rgba_unmultiplied(60, 230, 255, 28))
        } else {
            (Color32::from_rgb(255, 195, 70), Color32::from_rgba_unmultiplied(255, 195, 70, 20))
        };
        painter.circle_filled(center, r, inner);
        painter.circle_stroke(center, r, Stroke::new(1.5, col));
        painter.circle_stroke(center, 2.5, Stroke::new(1.2, Color32::WHITE));
    }
}

/// 2D viewport overlay for draggable IK target/pole handles and Auto-Rig joint markers.
pub fn handle_overlay(app: &App, painter: &egui::Painter, eye: &Eye) {
    let dragging = &app.rig_ui.handle_drag;
    // Auto-Rig markers (orange circles, highlighted when dragged).
    if let Some((mesh_id, m)) = app.rig_ui.auto.markers {
        if app.scene.get(mesh_id).is_some() {
            let w = app.scene.world_matrix(mesh_id);
            let r = if app.prefs.touch { 10.0 } else { 7.0 };
            for (idx, mirrored, local_p) in autorig_draggable_points(&m) {
                if let Some(sp) = eye.project(w.transform_point3(local_p)) {
                    let active = matches!(
                        dragging,
                        Some(RigHandleDrag::AutoRigMarker { mesh, idx: di, mirrored: dm })
                        if *mesh == mesh_id && *di == idx && *dm == mirrored
                    );
                    let fill = if active {
                        Color32::from_rgb(255, 235, 120)
                    } else {
                        Color32::from_rgb(255, 125, 35)
                    };
                    let p = Pos2::new(sp.x, sp.y);
                    painter.circle_filled(p, r * 0.65, fill);
                    painter.circle_stroke(p, r, Stroke::new(1.5, Color32::WHITE));
                }
            }
        }
    }

    // IK targets (yellow circles) and Pole targets (cyan diamonds) on visible armatures.
    if matches!(app.mode, Mode::Object | Mode::Pose) {
        let r = if app.prefs.touch { 11.0 } else { 7.5 };
        for o in app.scene.objects.iter().filter(|o| o.visible && o.armature().is_some()) {
            let Some(a) = o.armature() else { continue };
            let w = app.scene.world_matrix(o.id);
            for (idx, c) in a.ik.iter().enumerate() {
                if !c.enabled {
                    continue;
                }
                if let Some(sp) = eye.project(w.transform_point3(c.target)) {
                    let active = matches!(
                        dragging,
                        Some(RigHandleDrag::Ik { arm, idx: di, pole: false, .. })
                        if *arm == o.id && *di == idx
                    );
                    let col = if active { Color32::WHITE } else { Color32::from_rgb(255, 215, 40) };
                    painter.circle_stroke(Pos2::new(sp.x, sp.y), r, Stroke::new(2.0, col));
                }
                if let Some(pole) = c.pole_target {
                    if let Some(sp) = eye.project(w.transform_point3(pole)) {
                        let active = matches!(
                            dragging,
                            Some(RigHandleDrag::Ik { arm, idx: di, pole: true, .. })
                            if *arm == o.id && *di == idx
                        );
                        let col = if active { Color32::WHITE } else { Color32::from_rgb(55, 225, 255) };
                        let p = Pos2::new(sp.x, sp.y);
                        painter.add(egui::Shape::closed_line(
                            vec![
                                p + egui::vec2(0.0, -r),
                                p + egui::vec2(r, 0.0),
                                p + egui::vec2(0.0, r),
                                p + egui::vec2(-r, 0.0),
                            ],
                            Stroke::new(2.0, col),
                        ));
                    }
                }
            }
        }
    }
}

/// Enumerate all draggable Auto-Rig markers `(marker_idx, is_mirrored, local_pos)`.
fn autorig_draggable_points(m: &atlas_core::autorig::Markers) -> Vec<(usize, bool, Vec3)> {
    let mirror = |p: Vec3| Vec3::new(2.0 * m.center_x - p.x, p.y, p.z);
    let primary = [m.chin, m.neck, m.shoulder, m.elbow, m.wrist, m.groin, m.knee, m.ankle];
    let mut out = Vec::with_capacity(14);
    for (idx, p) in primary.into_iter().enumerate() {
        out.push((idx, false, p));
        if matches!(idx, 2 | 3 | 4 | 6 | 7) {
            out.push((idx, true, mirror(p)));
        }
    }
    out.push((8, false, Vec3::new(m.center_x, m.center_y, m.top)));
    out
}

/// Try to start dragging an Auto-Rig marker or IK/Pole viewport handle near `start`.
pub fn try_begin_rig_handle_drag(app: &mut App, eye: &Eye, start: Vec2) -> bool {
    let lim = if app.prefs.touch { 24.0 } else { 13.0 };

    // 1. Auto-Rig markers have highest priority while Auto-Rig preview is active.
    if let Some((mesh_id, m)) = app.rig_ui.auto.markers {
        if app.scene.get(mesh_id).is_some() {
            let w = app.scene.world_matrix(mesh_id);
            let mut best: Option<(f32, usize, bool)> = None;
            for (idx, mirrored, lp) in autorig_draggable_points(&m) {
                if let Some(sp) = eye.project(w.transform_point3(lp)) {
                    let d = sp.distance(start);
                    if d <= lim && best.is_none_or(|(bd, _, _)| d < bd) {
                        best = Some((d, idx, mirrored));
                    }
                }
            }
            if let Some((_, idx, mirrored)) = best {
                app.rig_ui.handle_drag = Some(RigHandleDrag::AutoRigMarker {
                    mesh: mesh_id,
                    idx,
                    mirrored,
                });
                return true;
            }
        }
    }

    // 2. IK targets & IK pole targets on visible armatures (Object / Pose mode).
    if matches!(app.mode, Mode::Object | Mode::Pose) {
        let mut best: Option<(f32, ObjId, usize, bool)> = None;
        for o in app.scene.objects.iter().filter(|o| o.visible && o.armature().is_some()) {
            let Some(a) = o.armature() else { continue };
            let w = app.scene.world_matrix(o.id);
            for (idx, c) in a.ik.iter().enumerate() {
                if !c.enabled {
                    continue;
                }
                if let Some(sp) = eye.project(w.transform_point3(c.target)) {
                    let d = sp.distance(start);
                    if d <= lim && best.is_none_or(|(bd, _, _, _)| d < bd) {
                        best = Some((d, o.id, idx, false));
                    }
                }
                if let Some(pole) = c.pole_target {
                    if let Some(sp) = eye.project(w.transform_point3(pole)) {
                        let d = sp.distance(start);
                        if d <= lim && best.is_none_or(|(bd, _, _, _)| d < bd) {
                            best = Some((d, o.id, idx, true));
                        }
                    }
                }
            }
        }
        if let Some((_, arm, idx, pole)) = best {
            app.rig_ui.handle_drag = Some(RigHandleDrag::Ik {
                arm,
                idx,
                pole,
                before: Box::new(app.scene.clone()),
            });
            return true;
        }
    }
    false
}

/// Update an active IK/Pole or Auto-Rig marker drag using screen-space pointer delta.
pub fn update_rig_handle_drag(app: &mut App, eye: &Eye, delta_px: Vec2) {
    if delta_px.length_squared() < 1e-6 {
        return;
    }
    let Some(drag) = app.rig_ui.handle_drag.clone() else {
        return;
    };
    match drag {
        RigHandleDrag::AutoRigMarker { mesh, idx, mirrored } => {
            let w = app.scene.world_matrix(mesh);
            if w.determinant().abs() < 1e-10 {
                return;
            }
            let inv = w.inverse();
            if let Some((mid, m)) = app.rig_ui.auto.markers.as_mut() {
                if *mid != mesh {
                    return;
                }
                let local_pos = if idx == 8 {
                    Vec3::new(m.center_x, m.center_y, m.top)
                } else {
                    let p = *m.points_mut()[idx].1;
                    if mirrored { Vec3::new(2.0 * m.center_x - p.x, p.y, p.z) } else { p }
                };
                let world_pos = w.transform_point3(local_pos);
                let world_delta = eye.screen_delta_to_world(world_pos, delta_px);
                let mut local_delta = inv.transform_vector3(world_delta);
                if mirrored {
                    local_delta.x = -local_delta.x;
                }
                let cx = m.center_x;
                if idx == 8 {
                    m.top += local_delta.z;
                } else {
                    let pts = m.points_mut();
                    *pts[idx].1 += local_delta;
                    if matches!(idx, 0 | 1 | 5) {
                        pts[idx].1.x = cx;
                    }
                }
                m.sanitize();
            }
        }
        RigHandleDrag::Ik { arm, idx, pole, .. } => {
            let w = app.scene.world_matrix(arm);
            if w.determinant().abs() < 1e-10 {
                return;
            }
            let inv = w.inverse();
            let cur_local = app
                .scene
                .get(arm)
                .and_then(|o| o.armature())
                .and_then(|a| a.ik.get(idx))
                .and_then(|c| if pole { c.pole_target } else { Some(c.target) });
            let Some(lp) = cur_local else { return };
            let wp = w.transform_point3(lp);
            let wd = eye.screen_delta_to_world(wp, delta_px);
            let ld = inv.transform_vector3(wd);
            if let Some(c) = app
                .scene
                .get_mut(arm)
                .and_then(|o| o.armature_mut())
                .and_then(|a| a.ik.get_mut(idx))
            {
                if pole {
                    c.pole_target = Some(lp + ld);
                } else {
                    c.target = lp + ld;
                }
            }
        }
    }
}

/// Finish (or cancel on Escape) an active IK/Pole or Auto-Rig marker viewport drag.
pub fn end_rig_handle_drag(app: &mut App, cancel: bool) {
    let Some(drag) = app.rig_ui.handle_drag.take() else {
        return;
    };
    if let RigHandleDrag::Ik { arm, idx, pole, before } = drag {
        if cancel {
            app.scene = *before;
        } else {
            app.label(if pole { "IK Pole Target" } else { "IK Target" });
            if !pole && app.auto_key {
                let p = ik_key_paths(idx);
                let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
                app.key_property(arm, &r);
            }
            app.commit();
        }
    }
}

// ---------------------------------------------------------------- panels

/// Data tab for armatures: bones, pose transform and IK.
/// Shape, size and colour of a bone used as a rig control.
fn bone_shape_ui(app: &mut App, ui: &mut egui::Ui, id: ObjId, bi: usize, b: &atlas_core::rig::Bone) {
    use atlas_core::rig::BoneShape;
    ui.add_space(4.0);
    crate::ui::primitives::disclosure(ui, ("bone_shape", id), tr("Control shape"), b.shape != BoneShape::Stick, None, |ui| {
        let mut shape = b.shape;
        let mut size = b.shape_size;
        let mut color = b.shape_color.unwrap_or([0.25, 0.85, 0.65]);
        let mut custom_color = b.shape_color.is_some();
        ui.horizontal_wrapped(|ui| {
            for s in BoneShape::ALL {
                if ui.selectable_label(shape == s, tr(s.label())).clicked() {
                    shape = s;
                }
            }
        });
        if shape != BoneShape::Stick {
            ui.horizontal(|ui| {
                ui.label(tr("Size"));
                ui.add(egui::Slider::new(&mut size, 0.1..=5.0).logarithmic(true));
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut custom_color, tr("Color"));
                if custom_color {
                    ui.color_edit_button_rgb(&mut color);
                }
            });
            ui.label(RichText::new(tr("The shape is shown in Object and Pose Mode; tap it to select the bone.")).weak().small());
        }
        let new_color = custom_color.then_some(color);
        if shape != b.shape || size != b.shape_size || new_color != b.shape_color {
            if let Some(bb) = app.scene.get_mut(id).and_then(|o| o.armature_mut()).and_then(|ar| ar.bones.get_mut(bi)) {
                bb.shape = shape;
                bb.shape_size = size;
                bb.shape_color = new_color;
            }
            app.label("Bone Shape");
        }
    });
}

pub fn armature_panel(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use crate::ui::icons::Icon;
    use crate::ui::primitives::{disclosure, icon_button, secondary_button};
    use crate::ui::tokens::{self, space, type_scale};

    let t = tokens::of(ui);
    let Some(o) = app.scene.get(id).cloned() else { return };
    let Some(a) = o.armature().cloned() else { return };
    let frame = app.frame.round();

    ui.label(
        RichText::new(tr("Armature"))
            .font(tokens::font_semibold(type_scale::TITLE))
            .color(t.ink_primary),
    );
    ui.label(
        RichText::new(format!("{}: {}", tr("Bones"), a.bones.len()))
            .size(type_scale::META)
            .color(t.ink_muted),
    );
    ui.add_space(space::XS);
    ui.horizontal_wrapped(|ui| {
        act_button(ui, app, Act::TogglePose, false);
        act_button(ui, app, Act::ToggleEdit, false);
    });
    if a.ik.is_empty() || !a.bones.iter().any(|b| b.shape != atlas_core::rig::BoneShape::Stick) {
        act_button(ui, app, Act::CreateControls, false);
        ui.label(RichText::new(tr("Adds IK to legs and arms, knee and elbow handles, and shapes you can grab, from the bone names.")).size(type_scale::META).color(t.ink_muted));
    }

    // Bone list.
    ui.add_space(space::XS);
    let bones_badge = a.bones.len().to_string();
    disclosure(ui, ("arm_bones", id), tr("Bones"), true, Some(&bones_badge), |ui| {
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
                let parent = b.parent.and_then(|p| a.bones.get(p)).map(|p| p.name.as_str()).unwrap_or("-");
                let r = ui.selectable_label(selected, format!("{}  -> {parent}", b.name));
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
                r.on_hover_text(format!("{} -> {}", tr("Parent"), parent));
            }
        });
    });

    if app.mode == Mode::Edit {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            act_button(ui, app, Act::AddBone, false);
            act_button(ui, app, Act::ExtrudeBone, false);
            act_button(ui, app, Act::ParentBone, false);
            act_button(ui, app, Act::Delete, false);
        });
        if let Some(bi) = app.active_bone {
            if let Some(b) = a.bones.get(bi).cloned() {
                ui.separator();
                ui.label(RichText::new(&b.name).strong());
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

    // Rig control: how the active bone is drawn (Blender's custom shapes).
    if matches!(app.mode, Mode::Pose | Mode::Edit) {
        if let Some(b) = app.active_bone.and_then(|bi| a.bones.get(bi).cloned()) {
            bone_shape_ui(app, ui, id, app.active_bone.unwrap_or(0), &b);
        }
    }

    if app.mode == Mode::Pose {
        if let Some(bi) = app.active_bone {
            if let Some(b) = a.bones.get(bi).cloned() {
                ui.separator();
                ui.label(RichText::new(&b.name).strong());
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
                        vec3_row(ui, "Rotation", &mut rot, 1.0, " deg");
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
                ui.horizontal_wrapped(|ui| {
                    if secondary_button(ui, Some(Icon::Diamond), tr("Insert Keyframe"), egui::Vec2::ZERO).clicked() {
                        app.insert_bone_key();
                    }
                    for act in [Act::CopyPose, Act::PastePose, Act::PastePoseMirrored, Act::ResetPose] {
                        act_button(ui, app, act, false);
                    }
                    for act in [Act::ClearLocation, Act::ClearRotation, Act::ClearScale] {
                        act_button(ui, app, act, false);
                    }
                });
            }
        } else {
            ui.label(RichText::new(tr("Click a bone to pose it.")).weak());
            ui.horizontal_wrapped(|ui| {
                for act in [Act::CopyPose, Act::PastePose, Act::PastePoseMirrored, Act::ResetPose] {
                    act_button(ui, app, act, false);
                }
            });
        }
        if app.skinned_mesh_for_rig().is_some() {
            ui.add_space(space::XS);
            act_button(ui, app, Act::PaintWeights, app.rig_ui.painting);
        }
    }

    // IK Constraints (collapsed unless present)
    let ik_badge = if a.ik.is_empty() { None } else { Some(a.ik.len().to_string()) };
    disclosure(ui, ("arm_ik", id), tr("IK Constraints"), !a.ik.is_empty(), ik_badge.as_deref(), |ui| {
        act_button(ui, app, Act::AddIk, false);
        let mut arm = a.clone();
        let mut remove = None;
        let mut from_cursor = None;
        let mut pole_from_cursor = None;
        let mut key_ik = None;
        for (i, c) in arm.ik.iter_mut().enumerate() {
            let tip_name = arm.bones.get(c.tip).map(|b| b.name.clone()).unwrap_or_else(|| "?".into());
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut c.enabled, "").on_hover_text(tr("Enable"));
                    ui.label(RichText::new(format!("{} -> {tip_name}", tr("IK"))).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, Some(Icon::Trash), "", false, egui::Vec2::splat(24.0))
                            .on_hover_text(tr("Remove"))
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(tr("Solver"));
                    egui::ComboBox::from_id_salt(("ik_solver", id, i))
                        .selected_text(tr(c.solver.name()))
                        .show_ui(ui, |ui| {
                            for s in IkSolver::ALL {
                                ui.selectable_value(&mut c.solver, s, tr(s.name()));
                            }
                        });
                });
                vec3_row(ui, "Target", &mut c.target, 0.05, " m");
                ui.add(egui::Slider::new(&mut c.chain_len, 1..=8).text(tr("Chain length")));
                let mut use_pole = c.pole_target.is_some();
                if ui.checkbox(&mut use_pole, tr("Pole Target")).changed() {
                    if use_pole {
                        let mid = arm.bones.get(c.tip).map(|b| b.head + Vec3::Y * 0.5).unwrap_or(c.target + Vec3::Y * 0.5);
                        c.pole_target = Some(mid);
                    } else {
                        c.pole_target = None;
                    }
                }
                if let Some(pole) = &mut c.pole_target {
                    vec3_row(ui, "Pole", pole, 0.05, " m");
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button(tr("From 3D Cursor")).on_hover_text(tr("Move the target to the 3D cursor")).clicked() {
                        from_cursor = Some(i);
                    }
                    if c.pole_target.is_some()
                        && ui.button(tr("Pole from Cursor")).on_hover_text(tr("Move the pole target to the 3D cursor")).clicked()
                    {
                        pole_from_cursor = Some(i);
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
        } else if let Some(i) = pole_from_cursor {
            app.ik_pole_from_cursor(id, i);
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
                    for i in 0..app.scene.get(id).and_then(|ob| ob.armature()).map(|ab| ab.ik.len()).unwrap_or(0) {
                        let p = ik_key_paths(i);
                        let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
                        app.key_property(id, &r);
                    }
                }
            }
        }
    });

    // Secondary rigging tools neatly collapsed behind disclosures
    let has_spring = a.bones.iter().any(|b| b.spring.is_some());
    disclosure(ui, ("arm_springs", id), tr("Spring Bones"), has_spring, if has_spring { Some(tr("Active")) } else { None }, |ui| {
        ui.horizontal_wrapped(|ui| {
            act_button(ui, app, Act::EnableSprings, false);
            act_button(ui, app, Act::BakeSecondary, false);
        });
        if let Some(i) = app.active_bone {
            if let Some(b) = a.bones.get(i) {
                let mut spring = b.spring.clone();
                let mut enabled = spring.is_some();
                ui.checkbox(&mut enabled, tr("Spring Bone"));
                if enabled && spring.is_none() {
                    spring = Some(atlas_core::secondary::Spring::default());
                }
                if !enabled {
                    spring = None;
                }
                if let Some(p) = &mut spring {
                    ui.add(egui::Slider::new(&mut p.stiffness, 0.0..=200.0).text(tr("Stiffness")));
                    ui.add(egui::Slider::new(&mut p.damping, 0.0..=1.0).text(tr("Damping")));
                    ui.add(egui::Slider::new(&mut p.gravity, -2.0..=2.0).text(tr("Gravity")));
                }
                if spring != b.spring {
                    if let Some(a) = app.scene.get_mut(id).and_then(|o| o.armature_mut()) {
                        a.bones[i].spring = spring;
                    }
                    app.label("Spring Bone");
                }
            }
        }
    });

    disclosure(ui, ("arm_quick_retarget", id), tr("Quick Rig & Retargeting"), false, None, |ui| {
        crate::ui_quickchar::armature_quick_panel(app, ui, id);
        crate::ui_autorig::retarget_panel(app, ui, id);
    });

    disclosure(ui, ("arm_expressions", id), tr("Facial Expressions"), false, None, |ui| {
        expression_tools(app, ui, id);
    });
}

/// Skinning + shape keys section, appended to the mesh Data tab (collapsed cleanly unless active).
pub fn mesh_rig_panel(app: &mut App, ui: &mut egui::Ui, id: ObjId) {
    use crate::ui::icons::Icon;
    use crate::ui::primitives::{disclosure, icon_button};

    let skin = app.scene.get(id).and_then(|o| o.skin.clone());
    let skin_active = skin.is_some() || app.rig_ui.painting;
    let skin_badge = if skin.is_some() { Some(tr("Active")) } else { None };
    disclosure(ui, ("mesh_skinning", id), tr("Skinning & Auto-Rig"), skin_active, skin_badge, |ui| {
        crate::ui_autorig::auto_rig_panel(app, ui, id);
        ui.horizontal(|ui| {
            ui.label(tr("Binding Method"));
            egui::ComboBox::from_id_salt(("skin_method", id))
                .selected_text(tr(app.rig_ui.skin_method.name()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut app.rig_ui.skin_method, SkinMethod::GeodesicVoxel, tr("Geodesic Voxel"));
                    ui.selectable_value(&mut app.rig_ui.skin_method, SkinMethod::FastDistance, tr("Fast Distance"));
                });
        });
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
                    ui.label(RichText::new(tr("Add an armature first (Add -> Armature).")).weak());
                } else {
                    ui.horizontal(|ui| {
                        ui.label(tr("Armature"));
                        egui::ComboBox::from_id_salt("skin_arm").selected_text(tr("Choose...")).show_ui(ui, |ui| {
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
    });

    let data = app.scene.get(id).map(|o| o.shape_keys.clone()).unwrap_or_default();
    let sk_badge = if data.keys.is_empty() { None } else { Some(data.keys.len().to_string()) };
    disclosure(ui, ("mesh_shape_keys", id), tr("Shape Keys"), !data.keys.is_empty(), sk_badge.as_deref(), |ui| {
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
                if icon_button(ui, Some(Icon::Trash), "", false, egui::Vec2::splat(24.0))
                    .on_hover_text(tr("Remove"))
                    .clicked()
                {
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
    });

    disclosure(ui, ("mesh_expressions", id), tr("Facial Expressions"), false, None, |ui| {
        expression_tools(app, ui, id);
        crate::ui_quickchar::face_quick_panel(app, ui, id);
    });
}

/// Manual weights: pick a bone (from list or by tapping/clicking in viewport),
/// view smooth heatmap weights, paint with BVH brush, and run batch weight ops.
fn weight_tools(app: &mut App, ui: &mut egui::Ui, skin: &Skin) {
    let bones: Vec<String> =
        app.scene.get(skin.armature).and_then(|a| a.armature()).map(|a| a.bones.iter().map(|b| b.name.clone()).collect()).unwrap_or_default();
    if bones.is_empty() {
        return;
    }
    if app.rig_ui.weight_bone.as_ref().is_some_and(|b| !bones.contains(b)) {
        app.rig_ui.weight_bone = None;
    }
    if app.rig_ui.painting && app.rig_ui.weight_bone.is_none() {
        app.rig_ui.weight_bone = bones.first().cloned();
    }
    ui.horizontal(|ui| {
        ui.label(tr("Weight bone"));
        let shown = app.rig_ui.weight_bone.clone().unwrap_or_else(|| tr("Choose...").to_string());
        egui::ComboBox::from_id_salt("weight_bone").selected_text(shown).show_ui(ui, |ui| {
            for b in &bones {
                if ui.selectable_label(app.rig_ui.weight_bone.as_ref() == Some(b), b).clicked() {
                    app.rig_ui.weight_bone = Some(b.clone());
                    app.rig_ui.weight_rev = app.rig_ui.weight_rev.wrapping_add(1);
                }
            }
        });
    })
    .response
    .on_hover_text(tr("Heatmap: blue 0, cyan 0.25, green 0.5, yellow 0.75, red 1"));

    ui.horizontal_wrapped(|ui| {
        act_button(ui, app, Act::PaintWeights, app.rig_ui.painting);
        if app.rig_ui.painting {
            ui.toggle_value(&mut app.rig_ui.pick_bone_mode, tr("Pick Bone"))
                .on_hover_text(tr("Tap or click any bone in the viewport to paint its weights"));
        }
    });

    if app.rig_ui.painting {
        ui.horizontal_wrapped(|ui| {
            for (act, brush) in [
                (Act::WeightAdd, atlas_core::weights::Brush::Add),
                (Act::WeightSubtract, atlas_core::weights::Brush::Subtract),
                (Act::WeightSmooth, atlas_core::weights::Brush::Smooth),
                (Act::WeightSet, atlas_core::weights::Brush::Set),
            ] {
                act_button(ui, app, act, app.rig_ui.brush == brush);
            }
        });
        ui.add(egui::Slider::new(&mut app.rig_ui.radius, 0.01..=5.0).text(tr("Radius")));
        ui.add(egui::Slider::new(&mut app.rig_ui.strength, 0.01..=1.0).text(tr("Strength")));
        if app.rig_ui.brush == atlas_core::weights::Brush::Set {
            ui.add(egui::Slider::new(&mut app.rig_ui.weight_value, 0.0..=1.0).text(tr("Weight")));
        }
        ui.checkbox(&mut app.rig_ui.normalize, tr("Normalize weights"));
        ui.checkbox(&mut app.rig_ui.mirror, tr("Mirror X"));
        // Quick scrollable bone picker list so users can switch bones without a dropdown.
        egui::ScrollArea::vertical().id_salt("weight_bone_list").max_height(110.0).show(ui, |ui| {
            for b in &bones {
                let sel = app.rig_ui.weight_bone.as_ref() == Some(b);
                if ui.selectable_label(sel, b).clicked() {
                    app.rig_ui.weight_bone = Some(b.clone());
                    app.rig_ui.weight_rev = app.rig_ui.weight_rev.wrapping_add(1);
                }
            }
        });
    }

    // Essential 1-click weight batch operators (Normalize All, Limit 4 Bones, Smooth, Mirror X).
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        for act in [
            Act::WeightNormalizeAll,
            Act::WeightLimit4,
            Act::WeightSmoothAll,
            Act::WeightMirrorX,
        ] {
            act_button(ui, app, act, false);
        }
    });

    if app.mode != Mode::Edit {
        ui.label(RichText::new(tr("Enter Edit Mode and select vertices to change their weights.")).weak());
        return;
    }
    if !app.rig_ui.painting {
        ui.horizontal(|ui| {
            ui.label(tr("Weight"));
            ui.add(egui::Slider::new(&mut app.rig_ui.weight_value, 0.0..=1.0));
        });
        ui.horizontal_wrapped(|ui| {
            act_button(ui, app, Act::AssignWeight, false);
            act_button(ui, app, Act::RemoveWeight, false);
        });
    }
}

/// Compact Weight Paint strip shown in Desktop mode strip when weight painting is active.
pub fn weight_mode_strip(app: &mut App, ui: &mut egui::Ui) {
    use crate::ui::icons::Icon;
    use crate::ui::primitives::{dropdown_button, hairline_vsep, icon_button};
    use crate::ui::tokens::space;
    let h = space::ROW_DESKTOP;
    let sz = egui::Vec2::new(0.0, h);

    if icon_button(ui, Some(Icon::Check), tr("Done"), true, sz).clicked() {
        app.toggle_weight_paint();
        return;
    }
    hairline_vsep(ui, 20.0);

    for (act, brush, ic, lbl) in [
        (Act::WeightAdd, atlas_core::weights::Brush::Add, Icon::BrushDraw, "Add"),
        (Act::WeightSubtract, atlas_core::weights::Brush::Subtract, Icon::Close, "Subtract"),
        (Act::WeightSmooth, atlas_core::weights::Brush::Smooth, Icon::BrushSmooth, "Smooth"),
        (Act::WeightSet, atlas_core::weights::Brush::Set, Icon::Material, "Set"),
    ] {
        if icon_button(ui, Some(ic), tr(lbl), app.rig_ui.brush == brush, sz).clicked() {
            act.run(app, ui.ctx());
        }
    }
    hairline_vsep(ui, 20.0);

    if icon_button(ui, Some(Icon::Rig), tr("Pick Bone"), app.rig_ui.pick_bone_mode, sz)
        .on_hover_text(tr("Tap or click any bone in the viewport to paint its weights"))
        .clicked()
    {
        app.rig_ui.pick_bone_mode = !app.rig_ui.pick_bone_mode;
    }
    if icon_button(ui, None, "X", app.rig_ui.mirror, egui::Vec2::new(28.0, h))
        .on_hover_text(tr("Mirror X"))
        .clicked()
    {
        app.rig_ui.mirror = !app.rig_ui.mirror;
    }

    let ops = dropdown_button(ui, Some(Icon::Sliders), tr("Weights"), false, false, sz);
    egui::Popup::menu(&ops).show(|ui| {
        ui.set_min_width(200.0);
        for act in [
            Act::WeightNormalizeAll,
            Act::WeightLimit4,
            Act::WeightSmoothAll,
            Act::WeightMirrorX,
        ] {
            if ui.button(tr(act.label())).clicked() {
                act.run(app, ui.ctx());
                ui.close();
            }
        }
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
    app.rig_ui.last_pos = None;
    if let Some((id, skin)) = app.rig_ui.stroke.take() {
        if let Some(o) = app.scene.get_mut(id) {
            o.skin = Some(skin);
        }
        app.rig_ui.weight_rev = app.rig_ui.weight_rev.wrapping_add(1);
    }
}

/// Get or build a cached `MeshBvh` for the active mesh during Weight Painting.
fn cached_weight_bvh(app: &mut App, id: ObjId, mesh_ptr: usize, mesh_rev: u64, mesh: &Mesh) -> Arc<MeshBvh> {
    if let Some(c) = &app.rig_ui.bvh_cache {
        if c.obj == id && c.mesh_ptr == mesh_ptr && c.mesh_rev == mesh_rev {
            return c.bvh.clone();
        }
    }
    let bvh = Arc::new(MeshBvh::build(mesh));
    app.rig_ui.bvh_cache = Some(WeightBvhCache {
        obj: id,
        mesh_ptr,
        mesh_rev,
        bvh: bvh.clone(),
    });
    bvh
}

pub fn weight_input(app: &mut App, ctx: &egui::Context, resp: &egui::Response, eye: &Eye, size: Vec2) {
    crate::sculpt_tool::navigate(app, ctx, resp, size, app.rig_ui.stroke.is_some());
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        cancel_weight_stroke(app);
        return;
    }
    let (primary_down, primary_pressed, mods, pos_opt) = ctx.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.primary_pressed(),
            i.modifiers,
            i.pointer.latest_pos(),
        )
    });

    let Some(id) = app.active() else {
        app.rig_ui.cursor_px = None;
        return;
    };
    let Some((mesh, mesh_ptr, mesh_rev, skin)) = app.scene.get(id).and_then(|o| {
        let mr = o.mesh_ref()?;
        Some((mr.get().clone(), mr.ptr(), mr.rev(), o.skin.clone()?))
    }) else {
        app.rig_ui.cursor_px = None;
        return;
    };
    let world = app.scene.world_matrix(id);
    if world.determinant().abs() < 1e-10 {
        return;
    }
    let inv = world.inverse();
    let inv_t = inv.transpose();
    let bvh = cached_weight_bvh(app, id, mesh_ptr, mesh_rev, &mesh);

    // Update hover brush radius ring in screen pixels whenever the pointer is over the viewport.
    let mut screen_radius_px = 28.0_f32;
    if let Some(pos) = pos_opt.filter(|p| resp.rect.contains(*p)) {
        let (ro, rd) = eye.ray(Vec2::new(pos.x, pos.y));
        let lo = inv.transform_point3(ro);
        let ld = inv.transform_vector3(rd);
        let hit_world = bvh
            .raycast(lo, ld)
            .map(|(t, _)| ro + rd * t)
            .unwrap_or(world.w_axis.truncate());
        let world_scale = world.x_axis.length().max(world.y_axis.length()).max(world.z_axis.length()).max(1e-4);
        let upp = eye.units_per_px(hit_world).max(1e-5);
        screen_radius_px = ((app.rig_ui.radius * world_scale) / upp).clamp(6.0, 220.0);
        app.rig_ui.cursor_px = Some((pos, screen_radius_px));
    } else {
        app.rig_ui.cursor_px = None;
    }

    // Click-to-pick bone: Ctrl+Click on Desktop or direct tap when Pick Bone toggle is enabled.
    let pick_requested = primary_pressed
        && resp.hovered()
        && !mods.alt
        && (mods.ctrl || mods.command || app.rig_ui.pick_bone_mode);
    if pick_requested {
        if let Some(pos) = pos_opt.filter(|p| resp.rect.contains(*p)) {
            let m = Vec2::new(pos.x, pos.y);
            if let Some(bi) = app.pick_bone(eye, m, skin.armature, false) {
                if let Some(bname) = app
                    .scene
                    .get(skin.armature)
                    .and_then(|o| o.armature())
                    .and_then(|a| a.bones.get(bi))
                    .map(|b| b.name.clone())
                {
                    app.rig_ui.weight_bone = Some(bname.clone());
                    app.rig_ui.weight_rev = app.rig_ui.weight_rev.wrapping_add(1);
                    app.rig_ui.pick_bone_mode = false;
                    app.toast(format!("{}: {bname}", tr("Weight bone")));
                    ctx.request_repaint();
                    return;
                }
            }
        }
        if app.rig_ui.pick_bone_mode {
            return;
        }
    }

    if !primary_down {
        app.rig_ui.last_pos = None;
        if app.rig_ui.stroke.take().is_some() {
            app.label("Paint Bone Weights");
            app.commit();
        }
        return;
    }

    let Some(pos) = pos_opt else { return };
    if !resp.rect.contains(pos) {
        return;
    }
    if app.rig_ui.stroke.is_none() && !(resp.hovered() && primary_pressed && !mods.alt) {
        return;
    }

    // Auto-select first bone if none chosen yet so painting works immediately.
    let bones: Vec<String> = app
        .scene
        .get(skin.armature)
        .and_then(|o| o.armature())
        .map(|a| a.bones.iter().map(|b| b.name.clone()).collect())
        .unwrap_or_default();
    if app.rig_ui.weight_bone.is_none() {
        app.rig_ui.weight_bone = bones.first().cloned();
    }
    let Some(bone) = app.rig_ui.weight_bone.clone() else { return };

    let cur = Vec2::new(pos.x, pos.y);
    let prev = app.rig_ui.last_pos.unwrap_or(cur);
    let spacing = (screen_radius_px * 0.25).max(4.0);
    let dist_px = cur.distance(prev);
    let steps = ((dist_px / spacing).ceil() as usize).clamp(1, 24);
    app.rig_ui.last_pos = Some(cur);

    let vnorms = mesh.vertex_normals();
    let cam_local = inv.transform_point3(eye.pos);
    let mut painted_any = false;

    for step in 1..=steps {
        let frac = step as f32 / steps as f32;
        let sample_px = prev.lerp(cur, frac);
        let (ro, rd) = eye.ray(sample_px);
        let lo = inv.transform_point3(ro);
        let ld = inv.transform_vector3(rd);
        let Some((t, face)) = bvh.raycast(lo, ld) else { continue };
        let normal = inv_t.transform_vector3(mesh.face_normal(&mesh.faces[face])).normalize_or_zero();
        if normal.dot(rd) >= 0.0 {
            continue;
        }
        let center_local = lo + ld * t;
        let dab = atlas_core::weights::Dab {
            center: center_local,
            radius: app.rig_ui.radius,
            strength: app.rig_ui.strength,
            value: app.rig_ui.weight_value,
            brush: app.rig_ui.brush,
            normalize: app.rig_ui.normalize,
            mirror: app.rig_ui.mirror,
        };
        if app.rig_ui.stroke.is_none() {
            app.rig_ui.stroke = Some((id, skin.clone()));
        }
        let is_visible = |v: usize| -> bool {
            let p = mesh.verts[v];
            let to_cam = if eye.ortho {
                inv.transform_vector3(-eye.forward()).normalize_or_zero()
            } else {
                (cam_local - p).normalize_or_zero()
            };
            if vnorms.get(v).is_some_and(|vn| vn.dot(to_cam) < -0.15) {
                return false;
            }
            let dist = if eye.ortho {
                1000.0
            } else {
                (cam_local - p).length()
            };
            if dist <= 1e-5 {
                return false;
            }
            let eps = (dist * 1e-3).max(1e-4);
            !bvh.raycast_any_within(p + to_cam * eps, to_cam, dist - eps * 2.0)
        };
        if let Some(s) = app.scene.get_mut(id).and_then(|o| o.skin.as_mut()) {
            s.paint_dab_bvh(&mesh, &bvh, &bone, &dab, is_visible, &bones);
            painted_any = true;
        }
    }

    if painted_any {
        app.rig_ui.weight_rev = app.rig_ui.weight_rev.wrapping_add(1);
    }
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;
    use atlas_core::rig::Bone;

    #[test]
    fn pose_copy_paste_and_mirror_x_swaps_lr_bones() {
        let mut arm = Armature {
            bones: vec![
                Bone::new("Spine", Vec3::ZERO, Vec3::Z),
                Bone::new("Arm.L", Vec3::new(0.5, 0.0, 1.0), Vec3::new(1.0, 0.0, 1.0)),
                Bone::new("Arm.R", Vec3::new(-0.5, 0.0, 1.0), Vec3::new(-1.0, 0.0, 1.0)),
            ],
            ik: Vec::new(),
        };
        arm.bones[1].loc = Vec3::new(0.25, 0.1, -0.05);
        arm.bones[1].rot = Vec3::new(15.0, 30.0, -45.0);
        arm.bones[1].scale = Vec3::new(1.0, 1.1, 1.0);

        let clip = capture_pose(&arm, &[1]);
        assert_eq!(clip.bones.len(), 1);
        assert_eq!(clip.bones[0].0, "Arm.L");

        // Reset Arm.L and paste normally -> exact restore.
        arm.bones[1].clear_pose();
        assert_eq!(apply_pose_clipboard(&mut arm, &clip, false), 1);
        assert_eq!(arm.bones[1].loc, Vec3::new(0.25, 0.1, -0.05));
        assert_eq!(arm.bones[1].rot, Vec3::new(15.0, 30.0, -45.0));

        // Paste mirrored -> lands on Arm.R with X loc and Y/Z rot flipped.
        assert_eq!(apply_pose_clipboard(&mut arm, &clip, true), 1);
        assert_eq!(arm.bones[2].loc, Vec3::new(-0.25, 0.1, -0.05));
        assert_eq!(arm.bones[2].rot, Vec3::new(15.0, -30.0, 45.0));
        assert_eq!(arm.bones[2].scale, Vec3::new(1.0, 1.1, 1.0));
    }
}
