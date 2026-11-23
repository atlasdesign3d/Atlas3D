//! Armatures, bones, skinning, IK and shape keys (issue #1).
//!
//! Coordinates are Z-up like the rest of the scene. Bones live in the
//! armature object's local space: `head`/`tail` are the rest pose, `loc` /
//! `rot` / `scale` the animated pose on top of it. Rotation is Euler XYZ in
//! degrees, like [`crate::scene::Object`].
//!
//! Skinning is CPU linear-blend: each mesh vertex stores one weight per
//! bone, and [`skinning`] maps the mesh through the posed bones before the
//! modifier stack runs (see [`crate::scene::Scene::evaluated`]).

use crate::mesh::Mesh;
use crate::scene::ObjId;
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
    pub name: String,
    #[serde(default)]
    pub parent: Option<usize>,
    pub head: Vec3,
    pub tail: Vec3,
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
        Self { name: name.into(), parent: None, head, tail, loc: Vec3::ZERO, rot: Vec3::ZERO, scale: Vec3::ONE }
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
            Some((s, n)) if n.len() == 3 && n.chars().all(|c| c.is_ascii_digit()) => s,
            _ => base,
        };
        (1..).map(|i| format!("{stem}.{i:03}")).find(|n| !self.bones.iter().any(|b| &b.name == n)).unwrap()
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
    pub fn rest_global(&self, idx: usize) -> Mat4 {
        Mat4::from_translation(self.bones[idx].head)
    }

    /// Pose matrix relative to the parent (rotation about the head).
    pub fn pose_local(&self, idx: usize) -> Mat4 {
        let b = &self.bones[idx];
        Mat4::from_translation(self.rest_offset(idx) + b.loc) * Mat4::from_quat(b.quat()) * Mat4::from_scale(b.scale)
    }

    fn globals_from_locals(&self, locals: &[Mat4]) -> Vec<Mat4> {
        let mut out = vec![Mat4::IDENTITY; self.bones.len()];
        // Bones usually come parents-first, but don't rely on it.
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self.global_from(i, locals);
        }
        out
    }

    fn global_from(&self, idx: usize, locals: &[Mat4]) -> Mat4 {
        // Walk up to the root, then multiply down.
        let mut chain = Vec::new();
        let mut cur = Some(idx);
        let mut guard = 0;
        while let Some(i) = cur {
            chain.push(i);
            cur = self.bones[i].parent;
            guard += 1;
            if guard > 256 {
                break;
            }
        }
        let mut m = Mat4::IDENTITY;
        for i in chain.into_iter().rev() {
            m *= locals[i];
        }
        m
    }

    /// Forward kinematics: every bone's matrix in armature space.
    pub fn pose_globals(&self) -> Vec<Mat4> {
        let locals: Vec<Mat4> = (0..self.bones.len()).map(|i| self.pose_local(i)).collect();
        self.globals_from_locals(&locals)
    }

    fn globals_with_rot(&self, rots: &[Quat]) -> Vec<Mat4> {
        let locals: Vec<Mat4> = self
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| Mat4::from_translation(self.rest_offset(i) + b.loc) * Mat4::from_quat(rots[i]) * Mat4::from_scale(b.scale))
            .collect();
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
                (g.transform_point3(Vec3::ZERO), g.transform_point3(b.tail - b.head))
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
            .map(|(i, b)| solved[i] * Mat4::from_translation(-b.head))
            .collect()
    }

    // -------------------------------------------------- IK (CCD)

    /// Pose globals with every enabled IK chain solved (CCD: cyclic
    /// coordinate descent). The stored pose is untouched, so the result
    /// follows the animated pose and target every frame.
    pub fn solved_globals(&self) -> Vec<Mat4> {
        let mut rots: Vec<Quat> = self.bones.iter().map(|b| b.quat()).collect();
        for chain in self.ik.iter().filter(|c| c.enabled) {
            self.solve_chain(chain, &mut rots);
        }
        self.globals_with_rot(&rots)
    }

    fn solve_chain(&self, chain: &IkChain, rots: &mut [Quat]) {
        if chain.tip >= self.bones.len() {
            return;
        }
        let joints = self.chain_bones(chain.tip, chain.chain_len);
        if joints.is_empty() {
            return;
        }
        let rest_tail = self.bones[chain.tip].tail - self.bones[chain.tip].head;
        for _ in 0..12 {
            let globals = self.globals_with_rot(rots);
            let eff = globals[chain.tip].transform_point3(rest_tail);
            if eff.distance(chain.target) < 1e-4 {
                return;
            }
            for &j in &joints {
                let globals = self.globals_with_rot(rots);
                let head = globals[j].transform_point3(Vec3::ZERO);
                let eff = globals[chain.tip].transform_point3(rest_tail);
                let (a, b) = (eff - head, chain.target - head);
                if a.length_squared() < 1e-12 || b.length_squared() < 1e-12 {
                    continue;
                }
                let delta = Quat::from_rotation_arc(a.normalize(), b.normalize());
                // World-frame (armature-space) delta -> the joint's local rotation.
                let parent_rot = self.parent_world_rot(j, rots);
                rots[j] = parent_rot.inverse() * delta * parent_rot * rots[j];
            }
        }
    }

    /// Product of the working rotations from the root to the parent of `idx`.
    /// Note: rotations only — bones with non-uniform scale or offsets make
    /// the CCD convergence slightly approximate (fine for a simple IK).
    fn parent_world_rot(&self, idx: usize, rots: &[Quat]) -> Quat {
        let mut chain = Vec::new();
        let mut cur = self.bones[idx].parent;
        let mut guard = 0;
        while let Some(i) = cur {
            chain.push(i);
            cur = self.bones[i].parent;
            guard += 1;
            if guard > 256 {
                break;
            }
        }
        let mut q = Quat::IDENTITY;
        for i in chain.into_iter().rev() {
            q *= rots[i];
        }
        q
    }
}

// ---------------------------------------------------------------- skinning

/// How much each bone moves each vertex of a mesh. Weights are stored per
/// bone name so they survive bone reordering; every vertex row should sum
/// to 1 (see [`Skin::normalize`] and [`Skin::automatic`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Skin {
    pub armature: ObjId,
    #[serde(default)]
    pub weights: BTreeMap<String, Vec<f32>>,
}

impl Skin {
    /// Bones actually used, with their indices (skips renamed/deleted ones).
    fn bone_index(&self, arm: &Armature) -> Vec<(usize, &Vec<f32>)> {
        self.weights.iter().filter_map(|(name, w)| arm.find(name).map(|i| (i, w))).collect()
    }

    /// Clamp every row to the known bones and make it sum to 1.
    pub fn normalize(&mut self, nverts: usize) {
        for w in self.weights.values_mut() {
            w.resize(nverts, 0.0);
            for x in w.iter_mut() {
                *x = x.clamp(0.0, 1.0);
            }
        }
        for v in 0..nverts {
            let sum: f32 = self.weights.values().map(|w| w[v]).sum();
            if sum > 1e-6 {
                for w in self.weights.values_mut() {
                    w[v] /= sum;
                }
            }
        }
    }

    /// Automatic weights from the distance to each bone segment: vertices
    /// near a bone follow it, with a smooth falloff. Only the 4 strongest
    /// bones per vertex are kept (like game engines do).
    pub fn automatic(mesh: &Mesh, arm: &Armature, mesh_to_arm: Mat4) -> BTreeMap<String, Vec<f32>> {
        let n = mesh.verts.len();
        let mut out: BTreeMap<String, Vec<f32>> = arm.bones.iter().map(|b| (b.name.clone(), vec![0.0; n])).collect();
        if arm.bones.is_empty() {
            return out;
        }
        for (v, p) in mesh.verts.iter().enumerate() {
            let pa = mesh_to_arm.transform_point3(*p);
            let mut ws: Vec<(usize, f32)> = Vec::with_capacity(arm.bones.len());
            let mut nearest = (0, f32::MAX);
            for (i, b) in arm.bones.iter().enumerate() {
                let d = dist_to_segment(pa, b.head, b.tail);
                if d < nearest.1 {
                    nearest = (i, d);
                }
                // Influence radius grows with the bone so big rigs work.
                let r = (b.len() * 2.0 + 0.5).max(0.5);
                let w = if d < r { let t = 1.0 - d / r; t * t } else { 0.0 };
                ws.push((i, w));
            }
            ws.sort_by(|a, b| b.1.total_cmp(&a.1));
            ws.truncate(4);
            let sum: f32 = ws.iter().map(|w| w.1).sum();
            if sum > 1e-6 {
                for (i, w) in ws {
                    if let Some(col) = out.get_mut(&arm.bones[i].name) {
                        col[v] = w / sum;
                    }
                }
            } else if let Some(col) = out.get_mut(&arm.bones[nearest.0].name) {
                col[v] = 1.0;
            }
        }
        out
    }
}

fn dist_to_segment(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// CPU linear-blend skinning: every vertex follows its bones. Returns the
/// deformed positions in the mesh's local space.
pub fn skinning(mesh: &Mesh, skin: &Skin, arm: &Armature, mesh_world: Mat4, arm_world: Mat4) -> Vec<Vec3> {
    let mats = arm.skin_matrices();
    let to_arm = arm_world.inverse() * mesh_world;
    let to_mesh = mesh_world.inverse() * arm_world;
    let cols = skin.bone_index(arm);
    mesh.verts
        .iter()
        .enumerate()
        .map(|(v, p)| {
            let pa = to_arm.transform_point3(*p);
            let mut acc = Vec3::ZERO;
            let mut sum = 0.0;
            for (i, w) in &cols {
                let wv = w.get(v).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                if wv > 0.0 {
                    acc += mats[*i].transform_point3(pa) * wv;
                    sum += wv;
                }
            }
            if sum > 1e-6 { to_mesh.transform_point3(acc / sum) } else { *p }
        })
        .collect()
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
    pub basis: Vec<Vec3>,
    #[serde(default)]
    pub keys: Vec<ShapeKey>,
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
            self.basis = current.to_vec();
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
        let skin = Skin { armature: 1, weights: w };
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
}
