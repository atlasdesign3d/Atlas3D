//! Armatures, bones, skinning, IK and shape keys (issue #1).
//!
//! # Data model
//!
//! * An [`Armature`] is an object kind (`ObjKind::Armature`). Its bones live
//!   in the armature object's local space, Z-up like the rest of the scene.
//!   - `head` / `tail` are the **rest pose** (edited in Edit Mode). Rest
//!     bones only translate: there is no bone roll/orientation, so a pose
//!     rotation turns about the bone head in the parent's axes.
//!   - `loc` / `rot` / `scale` are the **pose** on top of the rest (Pose
//!     Mode, animated). `rot` is Euler XYZ in degrees like
//!     [`crate::scene::Object::rotation`]; [`Bone::quat`] / [`Bone::set_quat`]
//!     convert.
//!   - `parent` is an index into `bones`; parents need not come first.
//!     Bone **names are unique** per armature ([`Armature::unique_bone_name`]):
//!     skins, retargeting and pose libraries should match bones by name.
//! * [`IkChain`]s sit on the armature; they are solved every evaluation
//!   (CCD) on top of the animated pose, never baked into `rot`.
//! * A mesh follows an armature through [`crate::scene::Object::skin`]
//!   ([`Skin`]: armature id + weight column per bone name, one value per
//!   vertex, rows summing to 1).
//! * [`crate::scene::Object::shape_keys`] holds morph targets ([`ShapeKeyData`]).
//!
//! # Evaluation order
//!
//! [`crate::scene::Scene::evaluated`]: base mesh → shape keys → skinning
//! (CPU linear blend, [`skinning`], with [`Armature::skin_matrices`] = IK
//! solved pose × rest⁻¹) → modifier stack.
//!
//! # Animation paths
//!
//! Everything animates through the object's normal `Action` F-curves:
//! `bone.{i}.location|rotation|scale.{0..2}`, `ik.{i}.target.{0..2}` and
//! `shape.{i}` (see `Object::get_prop`). The paths use **indices**, so always
//! remove items with [`remove_bone`], [`remove_ik`] and [`remove_shape_key`],
//! which renumber the curves.
//!
//! # Building on this
//!
//! * Pose library / hand sliders (#17): a pose is a map bone name →
//!   (`loc`, `rot`, `scale`); apply it by name and key the bone paths.
//!   A walk generator writes keys on the same paths.
//! * Auto-rig / retargeting (#18): create bones with [`Armature::add_bone`] /
//!   [`Armature::set_parent`], weights with [`Skin::automatic`]; map source
//!   to target bones by name. Imported skeletons arrive via
//!   [`crate::io::rigged`] (FBX, Source MDL).
//! * NLA (#21): strips can blend Actions that use these same paths; nothing
//!   here stores time, so evaluation stays "set props, then evaluate".
//! * Jiggle bones / cloth (#22): a simulation can write `loc`/`rot` of chosen
//!   bones after `Scene::apply_animation` and before evaluation, or deform
//!   the skinned verts after [`skinning`].

use crate::anim::Action;
use crate::mesh::Mesh;
use crate::scene::{ObjId, Object};
use glam::{Affine3A, EulerRot, Mat4, Quat, Vec3, Vec3A};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

fn yes() -> bool {
    true
}

fn one3() -> Vec3 {
    Vec3::ONE
}

fn two() -> u32 {
    2
}

// ---------------------------------------------------------------- bones

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bone {
    #[serde(default)]
    pub spring: Option<crate::secondary::Spring>,
    pub name: String,
    #[serde(default)]
    pub parent: Option<usize>,
    pub head: Vec3,
    pub tail: Vec3,
    /// Full imported rest transform in armature space; editable bones use head/tail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_matrix: Option<Mat4>,
    /// Pose offset in the parent bone's space (animated).
    #[serde(default)]
    pub loc: Vec3,
    /// Pose rotation, Euler XYZ degrees (animated).
    #[serde(default)]
    pub rot: Vec3,
    /// Pose scale (animated).
    #[serde(default = "one3")]
    pub scale: Vec3,
}

impl Bone {
    pub fn new(name: impl Into<String>, head: Vec3, tail: Vec3) -> Self {
        Self { spring: None, name: name.into(), parent: None, head, tail, rest_matrix: None, loc: Vec3::ZERO, rot: Vec3::ZERO, scale: Vec3::ONE }
    }

    pub fn len(&self) -> f32 {
        self.head.distance(self.tail)
    }

    pub fn dir(&self) -> Vec3 {
        (self.tail - self.head).normalize_or(Vec3::Z)
    }

    pub fn quat(&self) -> Quat {
        let r = self.rot * (std::f32::consts::PI / 180.0);
        Quat::from_euler(EulerRot::ZYX, r.z, r.y, r.x)
    }

    pub fn set_quat(&mut self, q: Quat) {
        let prev = self.rot;
        let (z, y, x) = q.to_euler(EulerRot::ZYX);
        self.rot = Vec3::new(x, y, z) * (180.0 / std::f32::consts::PI);
        // Keep the euler close to the previous one to avoid 180° flips.
        for i in 0..3 {
            while self.rot[i] - prev[i] > 180.0 {
                self.rot[i] -= 360.0;
            }
            while prev[i] - self.rot[i] > 180.0 {
                self.rot[i] += 360.0;
            }
        }
    }

    pub fn clear_pose(&mut self) {
        self.loc = Vec3::ZERO;
        self.rot = Vec3::ZERO;
        self.scale = Vec3::ONE;
    }
}

// ---------------------------------------------------------------- IK

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IkChain {
    /// Index of the tip (end effector) bone.
    pub tip: usize,
    /// Goal in the armature's local space (animated).
    pub target: Vec3,
    /// How many bones up from the tip may rotate (tip included).
    #[serde(default = "two")]
    pub chain_len: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
}

// ---------------------------------------------------------------- armature

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Armature {
    #[serde(default)]
    pub bones: Vec<Bone>,
    #[serde(default)]
    pub ik: Vec<IkChain>,
}

impl Armature {
    /// A new armature starts with one bone along +Z, like Blender.
    pub fn new() -> Self {
        Self { bones: vec![Bone::new("Bone", Vec3::ZERO, Vec3::Z)], ik: Vec::new() }
    }

    pub fn unique_bone_name(&self, base: &str) -> String {
        if !self.bones.iter().any(|b| b.name == base) {
            return base.to_string();
        }
        let stem = match base.rsplit_once('.') {
            Some((s, n)) if n.len() == 3 && n.bytes().all(|c| c.is_ascii_digit()) => s,
            _ => base,
        };
        let n = self.bones.len();
        let mut used = vec![false; n + 2];
        for b in &self.bones {
            if let Some(rest) = b.name.strip_prefix(stem) {
                if let Some(digits) = rest.strip_prefix('.') {
                    if digits.len() >= 3 && digits.bytes().all(|c| c.is_ascii_digit()) {
                        if let Ok(idx) = digits.parse::<usize>() {
                            if idx >= 1 && idx < used.len() && format!("{stem}.{idx:03}") == b.name {
                                used[idx] = true;
                            }
                        }
                    }
                }
            }
        }
        let free = (1..used.len()).find(|&i| !used[i]).unwrap();
        format!("{stem}.{free:03}")
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|b| b.name == name)
    }

    pub fn add_bone(&mut self, head: Vec3, tail: Vec3, parent: Option<usize>) -> usize {
        let parent = parent.filter(|p| *p < self.bones.len());
        let name = self.unique_bone_name("Bone");
        let mut b = Bone::new(name, head, tail);
        b.parent = parent;
        self.bones.push(b);
        self.bones.len() - 1
    }

    /// A child bone starting where `idx` ends, pointing the same way.
    pub fn extrude(&mut self, idx: usize) -> Option<usize> {
        let b = self.bones.get(idx)?.clone();
        let dir = b.dir();
        let len = b.len().max(0.2);
        let head = b.tail;
        Some(self.add_bone(head, head + dir * len, Some(idx)))
    }

    /// Delete a bone. Its children are reparented to its own parent so
    /// chains stay connected; indices above it shift down.
    pub fn remove(&mut self, idx: usize) {
        if idx >= self.bones.len() {
            return;
        }
        let parent = self.bones[idx].parent;
        self.bones.remove(idx);
        for b in &mut self.bones {
            b.parent = match b.parent {
                Some(p) if p == idx => parent,
                Some(p) if p > idx => Some(p - 1),
                p => p,
            };
        }
        self.ik.retain(|c| c.tip != idx);
        for c in &mut self.ik {
            if c.tip > idx {
                c.tip -= 1;
            }
        }
    }

    pub fn is_ancestor(&self, maybe_parent: usize, idx: usize) -> bool {
        let mut cur = self.bones.get(idx).and_then(|b| b.parent);
        let mut guard = 0;
        while let Some(p) = cur {
            if p == maybe_parent {
                return true;
            }
            cur = self.bones.get(p).and_then(|b| b.parent);
            guard += 1;
            if guard > 128 {
                return true;
            }
        }
        false
    }

    pub fn set_parent(&mut self, idx: usize, parent: Option<usize>) -> bool {
        if idx >= self.bones.len() {
            return false;
        }
        if let Some(p) = parent {
            if p >= self.bones.len() || p == idx || self.is_ancestor(idx, p) {
                return false;
            }
        }
        self.bones[idx].parent = parent;
        true
    }

    pub fn children(&self, idx: usize) -> Vec<usize> {
        self.bones.iter().enumerate().filter(|(_, b)| b.parent == Some(idx)).map(|(i, _)| i).collect()
    }

    /// Every bone under `idx` (children, grandchildren…).
    pub fn descendants(&self, idx: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack = self.children(idx);
        while let Some(i) = stack.pop() {
            out.push(i);
            stack.extend(self.children(i));
        }
        out
    }

    /// Bones from the tip up, `len` at most (tip first).
    pub fn chain_bones(&self, tip: usize, len: u32) -> Vec<usize> {
        let mut out = Vec::new();
        let mut cur = Some(tip);
        while let Some(i) = cur {
            if i >= self.bones.len() || out.len() >= len.max(1) as usize {
                break;
            }
            out.push(i);
            cur = self.bones[i].parent;
        }
        out
    }

    // -------------------------------------------------- rest and pose

    /// Rest offset of a bone relative to its parent's head (armature space).
    pub fn rest_offset(&self, idx: usize) -> Vec3 {
        let head = self.bones[idx].head;
        match self.bones[idx].parent {
            Some(p) => head - self.bones[p].head,
            None => head,
        }
    }

    /// Rest matrix (armature space). Rest bones only translate.
    #[inline]
    pub fn rest_global(&self, idx: usize) -> Mat4 {
        self.bones[idx].rest_matrix.unwrap_or_else(|| Mat4::from_translation(self.bones[idx].head))
    }

    #[inline]
    pub(crate) fn rest_global_inv(&self, idx: usize) -> Mat4 {
        match self.bones[idx].rest_matrix {
            Some(m) => m.inverse(),
            None => Mat4::from_translation(-self.bones[idx].head),
        }
    }

    #[inline]
    pub(crate) fn rest_local(&self, idx: usize) -> Mat4 {
        let b = &self.bones[idx];
        match b.parent {
            Some(p) => {
                let pb = &self.bones[p];
                match (pb.rest_matrix, b.rest_matrix) {
                    (None, None) => Mat4::from_translation(b.head - pb.head),
                    _ => self.rest_global_inv(p) * self.rest_global(idx),
                }
            }
            None => self.rest_global(idx),
        }
    }

    /// Pose matrix relative to the parent (rotation about the head).
    #[inline]
    pub fn pose_local(&self, idx: usize) -> Mat4 {
        let b = &self.bones[idx];
        self.rest_local(idx) * Mat4::from_scale_rotation_translation(b.scale, b.quat(), b.loc)
    }

    fn globals_from_locals_into(&self, locals: &[Mat4], out: &mut [Mat4]) {
        let n = self.bones.len();
        // Fast path: parents precede children (true for almost every armature).
        let mut ordered = true;
        for (i, b) in self.bones.iter().enumerate() {
            match b.parent {
                None => out[i] = locals[i],
                Some(p) if p < i => out[i] = out[p] * locals[i],
                Some(_) => {
                    ordered = false;
                    break;
                }
            }
        }
        if ordered {
            return;
        }
        // General O(B) memoized topological pass with cycle guard.
        let mut state = vec![0u8; n];
        let mut stack = [0usize; 257];
        for i in 0..n {
            if state[i] == 2 {
                continue;
            }
            let mut depth = 0usize;
            let mut cur = Some(i);
            while let Some(idx) = cur {
                if state[idx] == 2 || state[idx] == 1 || depth >= 256 {
                    break;
                }
                state[idx] = 1;
                stack[depth] = idx;
                depth += 1;
                cur = self.bones[idx].parent;
            }
            let mut acc = match cur {
                Some(p) if state[p] == 2 => out[p],
                _ => Mat4::IDENTITY,
            };
            for k in (0..depth).rev() {
                let idx = stack[k];
                acc *= locals[idx];
                out[idx] = acc;
                state[idx] = 2;
            }
        }
    }

    fn globals_from_locals(&self, locals: &[Mat4]) -> Vec<Mat4> {
        let mut out = vec![Mat4::IDENTITY; self.bones.len()];
        self.globals_from_locals_into(locals, &mut out);
        out
    }

    /// Forward kinematics: every bone's matrix in armature space.
    pub fn pose_globals(&self) -> Vec<Mat4> {
        let n = self.bones.len();
        let mut locals = Vec::with_capacity(n);
        for i in 0..n {
            locals.push(self.pose_local(i));
        }
        self.globals_from_locals(&locals)
    }

    /// Head and tail of every bone in armature space, FK only.
    pub fn posed_endpoints(&self) -> Vec<(Vec3, Vec3)> {
        self.endpoints(&self.pose_globals())
    }

    /// Head and tail in armature space with the IK constraints applied.
    pub fn solved_endpoints(&self) -> Vec<(Vec3, Vec3)> {
        self.endpoints(&self.solved_globals())
    }

    fn endpoints(&self, globals: &[Mat4]) -> Vec<(Vec3, Vec3)> {
        self.bones
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let g = globals[i];
                let local_tail = match b.rest_matrix {
                    Some(m) => m.inverse().transform_point3(b.tail),
                    None => b.tail - b.head,
                };
                (g.w_axis.truncate(), g.transform_point3(local_tail))
            })
            .collect()
    }

    /// Matrices that take a rest-pose point (armature space) to its posed
    /// position. Used by [`skinning`].
    pub fn skin_matrices(&self) -> Vec<Mat4> {
        let solved = self.solved_globals();
        self.bones
            .iter()
            .enumerate()
            .map(|(i, _)| solved[i] * self.rest_global_inv(i))
            .collect()
    }

    // -------------------------------------------------- IK (CCD)

    /// Pose globals with every enabled IK chain solved (CCD: cyclic
    /// coordinate descent). The stored pose is untouched, so the result
    /// follows the animated pose and target every frame.
    pub fn solved_globals(&self) -> Vec<Mat4> {
        if !self.ik.iter().any(|c| c.enabled) {
            return self.pose_globals();
        }
        let n = self.bones.len();
        let mut rest_locals = Vec::with_capacity(n);
        let mut rots = Vec::with_capacity(n);
        let mut locals = Vec::with_capacity(n);
        for i in 0..n {
            let rl = self.rest_local(i);
            let b = &self.bones[i];
            let q = b.quat();
            rest_locals.push(rl);
            rots.push(q);
            locals.push(rl * Mat4::from_scale_rotation_translation(b.scale, q, b.loc));
        }
        let mut globals = vec![Mat4::IDENTITY; n];
        self.globals_from_locals_into(&locals, &mut globals);
        for chain in self.ik.iter().filter(|c| c.enabled) {
            if self.solve_chain(chain, &rest_locals, &mut rots, &mut locals, &mut globals) {
                // Propagate solved chain locals to any descendants outside the chain
                // (or downstream IK chains).
                self.globals_from_locals_into(&locals, &mut globals);
            }
        }
        globals
    }

    fn solve_chain(
        &self,
        chain: &IkChain,
        rest_locals: &[Mat4],
        rots: &mut [Quat],
        locals: &mut [Mat4],
        globals: &mut [Mat4],
    ) -> bool {
        if chain.tip >= self.bones.len() {
            return false;
        }
        let joints = self.chain_bones(chain.tip, chain.chain_len);
        if joints.is_empty() {
            return false;
        }
        let tip_bone = &self.bones[chain.tip];
        let rest_tail = match tip_bone.rest_matrix {
            Some(m) => m.inverse().transform_point3(tip_bone.tail),
            None => tip_bone.tail - tip_bone.head,
        };
        let mut changed = false;
        for _ in 0..12 {
            let eff = globals[chain.tip].transform_point3(rest_tail);
            if eff.distance_squared(chain.target) < 1e-8 {
                return changed;
            }
            for (pos, &j) in joints.iter().enumerate() {
                let head = globals[j].w_axis.truncate();
                let eff = globals[chain.tip].transform_point3(rest_tail);
                let (a, b) = (eff - head, chain.target - head);
                let a2 = a.length_squared();
                let b2 = b.length_squared();
                if a2 < 1e-12 || b2 < 1e-12 {
                    continue;
                }
                let delta = Quat::from_rotation_arc(a * a2.sqrt().recip(), b * b2.sqrt().recip());
                // World-frame (armature-space) delta -> the joint's local rotation.
                let parent_g = self.bones[j].parent.map_or(Mat4::IDENTITY, |p| globals[p]);
                let (_, parent_rot, _) = (parent_g * rest_locals[j]).to_scale_rotation_translation();
                let new_rot = parent_rot.inverse() * delta * parent_rot * rots[j];
                rots[j] = new_rot;
                let bone = &self.bones[j];
                locals[j] = rest_locals[j] * Mat4::from_scale_rotation_translation(bone.scale, new_rot, bone.loc);
                changed = true;
                // Update only the affected suffix of this IK chain (j down to tip).
                let mut cur_g = parent_g * locals[j];
                globals[j] = cur_g;
                for &child in joints[..pos].iter().rev() {
                    cur_g *= locals[child];
                    globals[child] = cur_g;
                }
            }
        }
        changed
    }

    /// Frame immediately before the pose delta, including imported rest orientation.
    pub fn pose_frame(&self, idx: usize, globals: &[Mat4]) -> Mat4 {
        let parent = self.bones[idx].parent.map_or(Mat4::IDENTITY, |p| globals[p]);
        parent * self.rest_local(idx)
    }
}

// ---------------------------------------------------------------- skinning

/// How much each bone moves each vertex of a mesh. Weights are stored per
/// bone name so they survive bone reordering; every vertex row should sum
/// to 1 (see [`Skin::normalize`] and [`Skin::automatic`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Skin {
    pub armature: ObjId,
    /// Imported mesh-local to joint bind-space matrices, in bone index order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inverse_bind: Vec<Mat4>,
    #[serde(default)]
    pub weights: crate::shared::Shared<BTreeMap<String, Vec<f32>>>,
}

impl Skin {
    /// Bones actually used, with their indices (skips renamed/deleted ones).
    fn bone_index(&self, arm: &Armature) -> Vec<(usize, &[f32])> {
        if arm.bones.len() > 16 {
            let mut by_name: HashMap<&str, usize> = HashMap::with_capacity(arm.bones.len());
            for (i, b) in arm.bones.iter().enumerate() {
                by_name.entry(b.name.as_str()).or_insert(i);
            }
            self.weights
                .iter()
                .filter_map(|(name, w)| by_name.get(name.as_str()).map(|&i| (i, w.as_slice())))
                .collect()
        } else {
            self.weights
                .iter()
                .filter_map(|(name, w)| arm.find(name).map(|i| (i, w.as_slice())))
                .collect()
        }
    }

    /// Clamp every row to the known bones and make it sum to 1.
    pub fn normalize(&mut self, nverts: usize) {
        if self.weights.is_empty() {
            return;
        }
        let mut sums = vec![0.0f32; nverts];
        for w in self.weights.values_mut() {
            w.resize(nverts, 0.0);
            for (x, s) in w.iter_mut().zip(&mut sums) {
                let c = x.clamp(0.0, 1.0);
                *x = c;
                *s += c;
            }
        }
        for w in self.weights.values_mut() {
            for (x, &s) in w.iter_mut().zip(&sums) {
                if s > 1e-6 {
                    *x /= s;
                }
            }
        }
    }

    /// Automatic weights from the distance to each bone segment: vertices
    /// near a bone follow it, with a smooth falloff. Only the 4 strongest
    /// bones per vertex are kept (like game engines do).
    pub fn automatic(mesh: &Mesh, arm: &Armature, mesh_to_arm: Mat4) -> BTreeMap<String, Vec<f32>> {
        let n = mesh.verts.len();
        if arm.bones.is_empty() {
            return BTreeMap::new();
        }
        let auto_bones = AutoBone::from_armature(arm);
        let to_arm = Affine3A::from_mat4(mesh_to_arm);
        let mut cols: Vec<Vec<f32>> = vec![vec![0.0; n]; arm.bones.len()];
        for (v, p) in mesh.verts.iter().enumerate() {
            let pa = to_arm.transform_point3(*p);
            let (row, count) = auto_row_fast(&auto_bones, pa);
            for &(i, w) in &row[..count] {
                cols[i][v] = w;
            }
        }
        let mut out = BTreeMap::new();
        for (b, col) in arm.bones.iter().zip(cols) {
            out.entry(b.name.clone())
                .and_modify(|existing: &mut Vec<f32>| {
                    for (dst, src) in existing.iter_mut().zip(&col) {
                        if *src != 0.0 {
                            *dst = *src;
                        }
                    }
                })
                .or_insert(col);
        }
        out
    }

    /// Weight of `bone` on vertex `v` (0 when the bone has no column).
    pub fn weight(&self, bone: &str, v: usize) -> f32 {
        self.weights.get(bone).and_then(|w| w.get(v)).copied().unwrap_or(0.0)
    }

    /// Paint `value` (0–1) of `bone` onto the given vertices; the other
    /// bones on those vertices share the rest, so each row still sums to 1
    /// (a vertex with no other bone simply gets the value).
    pub fn assign(&mut self, bone: &str, verts: &[usize], value: f32, nverts: usize) {
        let value = value.clamp(0.0, 1.0);
        self.weights.entry(bone.to_string()).or_default();
        for w in self.weights.values_mut() {
            w.resize(nverts, 0.0);
        }
        for &v in verts.iter().filter(|&&v| v < nverts) {
            let others: f32 = self.weights.iter().filter(|(n, _)| n.as_str() != bone).map(|(_, w)| w[v]).sum();
            for (n, w) in self.weights.iter_mut() {
                if n == bone {
                    w[v] = value;
                } else if others > 1e-6 {
                    w[v] = w[v] / others * (1.0 - value);
                }
            }
        }
    }
}

struct AutoBone {
    head: Vec3,
    ab: Vec3,
    inv_ab_len_sq: f32,
    r_sq: f32,
    inv_r: f32,
}

impl AutoBone {
    fn from_armature(arm: &Armature) -> Vec<Self> {
        arm.bones
            .iter()
            .map(|b| {
                let ab = b.tail - b.head;
                let len_sq = ab.length_squared();
                let r = (len_sq.sqrt() * 2.0 + 0.5).max(0.5);
                Self {
                    head: b.head,
                    ab,
                    inv_ab_len_sq: 1.0 / len_sq.max(1e-12),
                    r_sq: r * r,
                    inv_r: 1.0 / r,
                }
            })
            .collect()
    }
}

/// Automatic weight row of one point (armature space): the 4 strongest bones
/// by distance, normalised; the nearest bone alone when none is in range.
fn auto_row_fast(bones: &[AutoBone], pa: Vec3) -> ([(usize, f32); 4], usize) {
    let mut top = [(0usize, 0.0f32); 4];
    let mut count = 0usize;
    let mut nearest = (0usize, f32::MAX);
    for (i, b) in bones.iter().enumerate() {
        let ap = pa - b.head;
        let t = (ap.dot(b.ab) * b.inv_ab_len_sq).clamp(0.0, 1.0);
        let d2 = (ap - b.ab * t).length_squared();
        if d2 < nearest.1 {
            nearest = (i, d2);
        }
        if d2 < b.r_sq {
            let t_falloff = 1.0 - d2.sqrt() * b.inv_r;
            let w = t_falloff * t_falloff;
            if count < 4 || w > top[3].1 {
                let mut pos = if count < 4 {
                    let p = count;
                    count += 1;
                    p
                } else {
                    3
                };
                while pos > 0 && w > top[pos - 1].1 {
                    top[pos] = top[pos - 1];
                    pos -= 1;
                }
                top[pos] = (i, w);
            }
        }
    }
    let mut sum = 0.0f32;
    for &(_, w) in &top[..count] {
        sum += w;
    }
    if sum > 1e-6 {
        let inv = 1.0 / sum;
        for entry in &mut top[..count] {
            entry.1 *= inv;
        }
        (top, count)
    } else if bones.is_empty() {
        (top, 0)
    } else {
        top[0] = (nearest.0, 1.0);
        (top, 1)
    }
}

/// CPU linear-blend skinning: every vertex follows its bones. Returns the
/// deformed positions in the mesh's local space.
pub fn skinning(mesh: &Mesh, skin: &Skin, arm: &Armature, mesh_world: Mat4, arm_world: Mat4) -> Vec<Vec3> {
    let n = mesh.verts.len();
    if n == 0 {
        return Vec::new();
    }
    let has_inv_bind = skin.inverse_bind.len() == arm.bones.len();
    let mats: Vec<Mat4> = if has_inv_bind {
        arm.solved_globals().iter().zip(&skin.inverse_bind).map(|(pose, bind)| *pose * *bind).collect()
    } else {
        arm.skin_matrices()
    };
    let to_arm = arm_world.inverse() * mesh_world;
    let to_mesh = mesh_world.inverse() * arm_world;
    let baked: Vec<Affine3A> = mats
        .iter()
        .map(|m| {
            let combined = if has_inv_bind { to_mesh * *m } else { to_mesh * *m * to_arm };
            Affine3A::from_mat4(combined)
        })
        .collect();

    let cols = skin.bone_index(arm);
    let mut acc = vec![Vec3A::ZERO; n];
    let mut wsum = vec![0.0f32; n];
    let verts = &mesh.verts;

    for (bone_idx, wcol) in &cols {
        let m = baked[*bone_idx];
        let len = wcol.len().min(n);
        let ws = &wcol[..len];
        let mut base = 0;
        while base + 16 <= len {
            let chunk = &ws[base..base + 16];
            if chunk.iter().any(|&w| w > 0.0) {
                for (k, &w) in chunk.iter().enumerate() {
                    if w > 0.0 {
                        let wv = w.min(1.0);
                        let v = base + k;
                        acc[v] += m.transform_point3a(Vec3A::from(verts[v])) * wv;
                        wsum[v] += wv;
                    }
                }
            }
            base += 16;
        }
        for (v, &w) in ws[base..].iter().enumerate() {
            if w > 0.0 {
                let wv = w.min(1.0);
                let idx = base + v;
                acc[idx] += m.transform_point3a(Vec3A::from(verts[idx])) * wv;
                wsum[idx] += wv;
            }
        }
    }

    let mut out = Vec::with_capacity(n);
    let can_auto = skin.inverse_bind.is_empty() && !arm.bones.is_empty();
    let mut auto_bones: Option<Vec<AutoBone>> = None;
    let to_arm_affine = Affine3A::from_mat4(to_arm);
    for v in 0..n {
        let s = wsum[v];
        if s > 1e-6 {
            out.push((acc[v] / s).into());
        } else if can_auto {
            // A vertex with no weights (added after the weights were made, or
            // a short weight table): follow the nearest bones like automatic
            // weights would, instead of staying behind while the body moves.
            let ab = auto_bones.get_or_insert_with(|| AutoBone::from_armature(arm));
            let pa = to_arm_affine.transform_point3(verts[v]);
            let (row, count) = auto_row_fast(ab, pa);
            let vp = Vec3A::from(verts[v]);
            let mut a = Vec3A::ZERO;
            for &(i, w) in &row[..count] {
                a += baked[i].transform_point3a(vp) * w;
            }
            out.push(a.into());
        } else {
            out.push(verts[v]);
        }
    }
    out
}

// ---------------------------------------------------------------- shape keys

/// One morph target: offsets from the basis shape, mixed in by `value`
/// (0 = off, 1 = full). The value is animated like any other property.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShapeKey {
    pub name: String,
    #[serde(default)]
    pub delta: Vec<Vec3>,
    #[serde(default)]
    pub value: f32,
}

/// The basis (reference shape) plus every morph target of a mesh.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ShapeKeyData {
    #[serde(default)]
    pub basis: crate::shared::Shared<Vec<Vec3>>,
    #[serde(default)]
    pub keys: crate::shared::Shared<Vec<ShapeKey>>,
}

pub enum Capture {
    /// First use: the current shape was stored as the basis.
    BasisSaved,
    /// A new key captured the difference to the basis.
    Added,
    /// The mesh matches the basis: nothing to capture.
    NoChange,
}

impl ShapeKeyData {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Mix every key into `verts` (basis + value * delta).
    pub fn apply(&self, verts: &mut [Vec3]) {
        for k in &self.keys {
            if k.value.abs() < 1e-6 {
                continue;
            }
            for (v, d) in verts.iter_mut().zip(&k.delta) {
                *v += *d * k.value;
            }
        }
    }

    /// Capture the current shape as a new key. The first call only stores
    /// the basis; later calls diff against it.
    pub fn capture(&mut self, current: &[Vec3], name: String) -> Capture {
        if self.basis.len() != current.len() {
            self.basis = current.to_vec().into();
            return Capture::BasisSaved;
        }
        let delta: Vec<Vec3> = current.iter().zip(&self.basis).map(|(c, b)| *c - *b).collect();
        if delta.iter().all(|d| d.length_squared() < 1e-12) {
            return Capture::NoChange;
        }
        self.keys.push(ShapeKey { name, delta, value: 1.0 });
        Capture::Added
    }

    pub fn unique_name(&self, base: &str) -> String {
        if !self.keys.iter().any(|k| k.name == base) {
            return base.to_string();
        }
        (1..).map(|i| format!("{base}.{i:03}")).find(|n| !self.keys.iter().any(|k| &k.name == n)).unwrap()
    }
}

// ---------------------------------------------------------------- editing helpers
//
// Bones, IK chains and shape keys are animated through index paths
// (`bone.{i}.…`, `ik.{i}.…`, `shape.{i}`, see `Object::get_prop`). When one is
// removed, the curves of the later ones must shift down or they would drive
// the wrong item. Always remove rig items through these helpers.

/// Drop the curves of item `removed` under `prefix` (e.g. `"bone."`) and
/// renumber the ones above it.
pub fn shift_indexed_curves(action: &mut Action, prefix: &str, removed: usize) {
    let curves = std::mem::take(&mut action.curves);
    for (path, curve) in curves {
        let Some(rest) = path.strip_prefix(prefix) else {
            action.curves.insert(path, curve);
            continue;
        };
        let (idx, tail) = match rest.split_once('.') {
            Some((i, t)) => (i, Some(t)),
            None => (rest, None),
        };
        match idx.parse::<usize>() {
            Ok(i) if i == removed => {}
            Ok(i) => {
                let i = if i > removed { i - 1 } else { i };
                let path = match tail {
                    Some(t) => format!("{prefix}{i}.{t}"),
                    None => format!("{prefix}{i}"),
                };
                action.curves.insert(path, curve);
            }
            Err(_) => {
                action.curves.insert(path, curve);
            }
        }
    }
}

/// Remove IK chain `i` of an armature object, with its animation.
pub fn remove_ik(obj: &mut Object, i: usize) {
    let Some(a) = obj.armature_mut() else { return };
    if i >= a.ik.len() {
        return;
    }
    a.ik.remove(i);
    shift_indexed_curves(&mut obj.action, "ik.", i);
}

/// Remove bone `idx` of an armature object: children move to its parent,
/// IK chains ending on it go, and the animation of later bones and chains
/// keeps pointing at the right ones.
pub fn remove_bone(obj: &mut Object, idx: usize) {
    let Some(a) = obj.armature() else { return };
    if idx >= a.bones.len() {
        return;
    }
    let dead_ik: Vec<usize> = a.ik.iter().enumerate().filter(|(_, c)| c.tip == idx).map(|(i, _)| i).rev().collect();
    for i in dead_ik {
        remove_ik(obj, i);
    }
    if let Some(a) = obj.armature_mut() {
        a.remove(idx);
    }
    shift_indexed_curves(&mut obj.action, "bone.", idx);
}

/// Remove shape key `i` of a mesh object, with its animation.
pub fn remove_shape_key(obj: &mut Object, i: usize) {
    if i >= obj.shape_keys.keys.len() {
        return;
    }
    obj.shape_keys.keys.remove(i);
    shift_indexed_curves(&mut obj.action, "shape.", i);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    fn two_bone_arm() -> Armature {
        let mut a = Armature { bones: Vec::new(), ik: Vec::new() };
        a.bones.push(Bone::new("Root", Vec3::ZERO, Vec3::Z));
        a.bones.push(Bone::new("Child", Vec3::Z, Vec3::new(0.0, 0.0, 2.0)));
        a.bones[1].parent = Some(0);
        a
    }

    #[test]
    fn rest_pose_is_identity() {
        let a = two_bone_arm();
        for (i, g) in a.pose_globals().iter().enumerate() {
            assert!(g.abs_diff_eq(a.rest_global(i), 1e-6));
        }
        let ends = a.posed_endpoints();
        assert!(ends[0].0.abs_diff_eq(Vec3::ZERO, 1e-6));
        assert!(ends[1].1.abs_diff_eq(Vec3::new(0.0, 0.0, 2.0), 1e-6));
    }

    #[test]
    fn child_follows_parent_rotation() {
        let mut a = two_bone_arm();
        a.bones[0].rot = Vec3::new(0.0, 90.0, 0.0);
        let ends = a.posed_endpoints();
        // Root tail pointed +Z, now points +X; child follows rigidly.
        assert!(ends[0].1.abs_diff_eq(Vec3::new(1.0, 0.0, 0.0), 1e-4), "{:?}", ends[0].1);
        assert!(ends[1].0.abs_diff_eq(Vec3::new(1.0, 0.0, 0.0), 1e-4), "{:?}", ends[1].0);
        assert!(ends[1].1.abs_diff_eq(Vec3::new(2.0, 0.0, 0.0), 1e-4), "{:?}", ends[1].1);
    }

    #[test]
    fn skin_rest_is_identity_and_pose_moves() {
        let a = two_bone_arm();
        let mesh = primitives::cube(2.0);
        let w = Skin::automatic(&mesh, &a, Mat4::IDENTITY);
        let skin = Skin { armature: 1, inverse_bind: Vec::new(), weights: w.into() };
        let rest = skinning(&mesh, &skin, &a, Mat4::IDENTITY, Mat4::IDENTITY);
        for (r, v) in rest.iter().zip(&mesh.verts) {
            assert!(r.abs_diff_eq(*v, 1e-5));
        }
        let mut posed = a.clone();
        posed.bones[0].rot = Vec3::new(0.0, 90.0, 0.0);
        let bent = skinning(&mesh, &skin, &posed, Mat4::IDENTITY, Mat4::IDENTITY);
        assert!(bent.iter().zip(&mesh.verts).any(|(b, v)| b.distance(*v) > 0.05));
    }

    #[test]
    fn auto_weights_sum_to_one_and_prefer_near() {
        let a = two_bone_arm();
        let mut mesh = Mesh::new(vec![Vec3::new(0.0, 0.0, 0.1), Vec3::new(0.0, 0.0, 1.9)], vec![]);
        let _ = &mut mesh;
        let w = Skin::automatic(&mesh, &a, Mat4::IDENTITY);
        for v in 0..2 {
            let sum: f32 = w.values().map(|c| c[v]).sum();
            assert!((sum - 1.0).abs() < 1e-5, "{sum}");
        }
        assert!(w["Root"][0] > w["Child"][0]);
        assert!(w["Child"][1] > w["Root"][1]);
    }

    #[test]
    fn extrude_parent_remove_keep_chains() {
        let mut a = Armature::new();
        let c = a.extrude(0).unwrap();
        assert_eq!(a.bones[c].parent, Some(0));
        assert!(a.bones[c].head.abs_diff_eq(Vec3::Z, 1e-6));
        assert!(!a.set_parent(0, Some(c)), "cycle must be refused");
        assert!(!a.set_parent(0, Some(0)), "self parent refused");
        a.remove(0);
        assert_eq!(a.bones.len(), 1);
        assert_eq!(a.bones[0].parent, None);
    }

    #[test]
    fn ik_at_rest_target_does_not_rotate_imported_bones() {
        let mut a = two_bone_arm();
        a.bones[0].rest_matrix = Some(Mat4::from_rotation_y(0.7));
        a.bones[1].rest_matrix = Some(Mat4::from_rotation_translation(Quat::from_rotation_x(0.6), Vec3::Z));
        let before = a.pose_globals();
        a.ik.push(IkChain { tip: 1, target: a.bones[1].tail, chain_len: 2, enabled: true });
        for (expected, actual) in before.iter().zip(a.solved_globals()) {
            assert!(expected.abs_diff_eq(actual, 1e-5));
        }
    }

    #[test]
    fn imported_rest_orientation_is_used_by_ik() {
        let mut a = two_bone_arm();
        for b in &mut a.bones {
            b.rest_matrix = Some(Mat4::from_rotation_translation(Quat::from_rotation_y(0.7), b.head));
        }
        let target = Vec3::new(1.2, 0.0, 1.2);
        a.ik.push(IkChain { tip: 1, target, chain_len: 2, enabled: true });
        assert!(a.solved_endpoints()[1].1.distance(target) < 0.05);
        assert_eq!(a.bones[0].rot, Vec3::ZERO);
    }

    #[test]
    fn world_rotation_uses_rest_frame_and_preserves_head() {
        let mut a = two_bone_arm();
        a.bones[0].rot = Vec3::new(20.0, 10.0, 30.0);
        a.bones[1].rest_matrix = Some(Mat4::from_rotation_translation(Quat::from_rotation_x(0.8), Vec3::Z));
        let globals = a.pose_globals();
        let before = a.posed_endpoints()[1];
        let delta = Quat::from_rotation_y(0.4);
        let (_, frame, _) = a.pose_frame(1, &globals).to_scale_rotation_translation();
        let original = a.bones[1].quat();
        a.bones[1].set_quat(frame.inverse() * delta * frame * original);
        let after = a.posed_endpoints()[1];
        assert!(after.0.abs_diff_eq(before.0, 1e-5));
        assert!((after.1 - after.0).abs_diff_eq(delta * (before.1 - before.0), 1e-5));
    }

    #[test]
    fn ik_reaches_target() {
        let mut a = two_bone_arm();
        let target = Vec3::new(1.2, 0.0, 1.2);
        a.ik.push(IkChain { tip: 1, target, chain_len: 2, enabled: true });
        let ends = a.solved_endpoints();
        let eff = ends[1].1;
        assert!(eff.distance(target) < 0.05, "{eff:?} vs {target:?}");
        // Disabled chains change nothing.
        a.ik[0].enabled = false;
        let ends = a.solved_endpoints();
        assert!(ends[1].1.abs_diff_eq(Vec3::new(0.0, 0.0, 2.0), 1e-4));
        // The stored pose is untouched by the solve.
        assert_eq!(a.bones[0].rot, Vec3::ZERO);
    }

    #[test]
    fn ik_chain_len_limits_joints() {
        let mut a = two_bone_arm();
        a.ik.push(IkChain { tip: 1, target: Vec3::new(0.5, 0.0, 1.9), chain_len: 1, enabled: true });
        // Only the tip rotates: the root head stays and its tail (the
        // joint) does not move.
        let ends = a.solved_endpoints();
        assert!(ends[0].1.abs_diff_eq(Vec3::Z, 1e-4), "{:?}", ends[0].1);
    }

    #[test]
    fn shape_capture_and_mix() {
        let base = vec![Vec3::ZERO, Vec3::X];
        let mut s = ShapeKeyData::default();
        assert!(matches!(s.capture(&base, "Key 1".into()), Capture::BasisSaved));
        assert!(matches!(s.capture(&base, "Key 2".into()), Capture::NoChange));
        let sculpted = vec![Vec3::Z, Vec3::X];
        assert!(matches!(s.capture(&sculpted, "Key 1".into()), Capture::Added));
        let mut v = base.clone();
        s.keys[0].value = 0.0;
        s.apply(&mut v);
        assert_eq!(v, base);
        s.keys[0].value = 0.5;
        s.apply(&mut v);
        assert!(v[0].abs_diff_eq(Vec3::new(0.0, 0.0, 0.5), 1e-6));
    }

    #[test]
    fn quat_euler_roundtrip() {
        let mut b = Bone::new("B", Vec3::ZERO, Vec3::Z);
        b.set_quat(Quat::from_rotation_y(1.0) * Quat::from_rotation_x(0.3));
        let back = b.quat();
        let p = Vec3::new(0.4, -0.2, 0.9).normalize();
        assert!((back * p).abs_diff_eq((Quat::from_rotation_y(1.0) * Quat::from_rotation_x(0.3)) * p, 1e-4));
    }

    #[test]
    fn removing_rig_items_shifts_their_curves() {
        use crate::anim::Interp;
        use crate::scene::{ObjKind, Object};
        let mut a = two_bone_arm();
        a.bones.push(Bone::new("Tip", Vec3::new(0.0, 0.0, 2.0), Vec3::new(0.0, 0.0, 3.0)));
        a.bones[2].parent = Some(1);
        a.ik.push(IkChain { tip: 1, target: Vec3::X, chain_len: 2, enabled: true });
        a.ik.push(IkChain { tip: 2, target: Vec3::Y, chain_len: 2, enabled: true });
        let mut o = Object::new(1, "Arm", ObjKind::Armature(a));
        o.set_prop("bone.2.rotation.0", 45.0);
        o.set_prop("ik.1.target.0", 3.0);
        o.key_props(&["bone.0.rotation.0", "bone.1.rotation.0", "bone.2.rotation.0", "ik.0.target.0", "ik.1.target.0"], 1.0, Interp::Linear);
        remove_bone(&mut o, 1);
        let a = o.armature().unwrap();
        assert_eq!(a.bones.len(), 2);
        assert_eq!(a.bones[1].parent, Some(0), "Tip moves up to Root");
        assert_eq!(a.ik.len(), 1, "the chain ending on the deleted bone goes");
        assert_eq!(a.ik[0].tip, 1);
        let paths: Vec<&str> = o.action.curves.keys().map(|s| s.as_str()).collect();
        assert_eq!(paths, ["bone.0.rotation.0", "bone.1.rotation.0", "ik.0.target.0"]);
        assert_eq!(o.action.curves["bone.1.rotation.0"].keys[0].value, 45.0, "Tip keeps its own curve");
        assert_eq!(o.action.curves["ik.0.target.0"].keys[0].value, 3.0);
    }

    #[test]
    fn removing_a_shape_key_shifts_curves() {
        use crate::anim::Interp;
        use crate::scene::{ObjKind, Object};
        let mut o = Object::new(1, "M", ObjKind::Empty);
        for (i, v) in [0.1, 0.2, 0.3].into_iter().enumerate() {
            o.shape_keys.keys.push(ShapeKey { name: format!("K{i}"), delta: Vec::new(), value: v });
        }
        o.key_props(&["shape.0", "shape.1", "shape.2"], 1.0, Interp::Linear);
        remove_shape_key(&mut o, 0);
        assert_eq!(o.shape_keys.keys[0].name, "K1");
        assert_eq!(o.action.curves["shape.0"].keys[0].value, 0.2);
        assert_eq!(o.action.curves["shape.1"].keys[0].value, 0.3);
        assert!(!o.action.curves.contains_key("shape.2"));
    }

    #[test]
    fn assign_keeps_rows_normalized() {
        let mut s = Skin { armature: 1, inverse_bind: Vec::new(), weights: BTreeMap::new().into() };
        s.weights.insert("A".into(), vec![1.0, 0.5, 0.0]);
        s.weights.insert("B".into(), vec![0.0, 0.5, 0.0]);
        s.assign("C", &[0, 1, 2, 9], 0.5, 3);
        for v in 0..3 {
            let sum: f32 = s.weights.values().map(|w| w[v]).sum();
            let want = if v == 2 { 0.5 } else { 1.0 };
            assert!((sum - want).abs() < 1e-5, "row {v} sums to {sum}");
        }
        assert_eq!(s.weight("C", 1), 0.5);
        assert!((s.weight("A", 1) - 0.25).abs() < 1e-6);
        s.assign("A", &[0], 0.0, 3);
        assert_eq!(s.weight("A", 0), 0.0);
        assert!((s.weight("C", 0) - 1.0).abs() < 1e-6, "removing a bone gives its share to the others");
    }

    #[test]
    fn out_of_order_parents_and_ik_skinning_parity() {
        // Child placed at index 0, parent at index 1 to exercise topological FK fallback.
        let mut a = Armature { bones: Vec::new(), ik: Vec::new() };
        let mut child = Bone::new("Child", Vec3::Z, Vec3::new(0.0, 0.0, 2.0));
        child.parent = Some(1);
        let mut root = Bone::new("Root", Vec3::ZERO, Vec3::Z);
        root.rot = Vec3::new(0.0, 90.0, 0.0);
        a.bones.push(child);
        a.bones.push(root);
        let ends = a.posed_endpoints();
        assert!(ends[1].1.abs_diff_eq(Vec3::new(1.0, 0.0, 0.0), 1e-4));
        assert!(ends[0].0.abs_diff_eq(Vec3::new(1.0, 0.0, 0.0), 1e-4));
        assert!(ends[0].1.abs_diff_eq(Vec3::new(2.0, 0.0, 0.0), 1e-4));

        // Top-4 automatic weights with >4 bones stay normalized and deterministic.
        let mut many = Armature { bones: Vec::new(), ik: Vec::new() };
        for i in 0..8 {
            let z = i as f32 * 0.2;
            many.bones.push(Bone::new(format!("B{i}"), Vec3::new(0.0, 0.0, z), Vec3::new(0.0, 0.0, z + 0.2)));
        }
        let mesh = primitives::cube(1.0);
        let w = Skin::automatic(&mesh, &many, Mat4::IDENTITY);
        for v in 0..mesh.verts.len() {
            let mut nonzero = 0;
            let mut sum = 0.0f32;
            for col in w.values() {
                if col[v] > 0.0 {
                    nonzero += 1;
                    sum += col[v];
                }
            }
            assert!((1..=4).contains(&nonzero));
            assert!((sum - 1.0).abs() < 1e-5, "{sum}");
        }
    }

}
