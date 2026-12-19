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

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

// ---------------------------------------------------------------- bone shapes

/// How a bone is drawn outside Edit Mode, like Blender's custom bone shapes:
/// rig controls (a circle around the waist, a box on a foot, arrows to move
/// the whole character) are easier to see and to tap than thin sticks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoneShape {
    /// The plain bone line.
    #[default]
    Stick,
    Circle,
    Square,
    Box,
    Sphere,
    Diamond,
    Arrows,
}

impl BoneShape {
    pub const ALL: [BoneShape; 7] =
        [BoneShape::Stick, BoneShape::Circle, BoneShape::Square, BoneShape::Box, BoneShape::Sphere, BoneShape::Diamond, BoneShape::Arrows];

    pub fn label(self) -> &'static str {
        match self {
            BoneShape::Stick => "Bone",
            BoneShape::Circle => "Circle",
            BoneShape::Square => "Square",
            BoneShape::Box => "Box",
            BoneShape::Sphere => "Sphere",
            BoneShape::Diamond => "Diamond",
            BoneShape::Arrows => "Arrows",
        }
    }

    /// Line segments of the shape in bone space: the bone runs along +Y
    /// from 0 (head) to 1 (tail), so shapes scale with the bone's length.
    /// `size` scales the shape around the head.
    pub fn segments(self, size: f32) -> Vec<(Vec3, Vec3)> {
        const SEG: usize = 32;
        let ring = |r: f32, centre: Vec3, axes: (Vec3, Vec3)| -> Vec<(Vec3, Vec3)> {
            let p = |i: usize| {
                let a = i as f32 / SEG as f32 * std::f32::consts::TAU;
                centre + (axes.0 * a.cos() + axes.1 * a.sin()) * r
            };
            (0..SEG).map(|i| (p(i), p(i + 1))).collect()
        };
        let s = size.max(0.01);
        match self {
            BoneShape::Stick => vec![(Vec3::ZERO, Vec3::Y)],
            BoneShape::Circle => ring(0.5 * s, Vec3::ZERO, (Vec3::X, Vec3::Z)),
            BoneShape::Square => {
                let h = 0.5 * s;
                let c = [Vec3::new(-h, 0.0, -h), Vec3::new(h, 0.0, -h), Vec3::new(h, 0.0, h), Vec3::new(-h, 0.0, h)];
                (0..4).map(|i| (c[i], c[(i + 1) % 4])).collect()
            }
            BoneShape::Box => {
                let h = 0.5 * s;
                let (y0, y1) = (0.5 - h, 0.5 + h);
                let c = |x: f32, y: f32, z: f32| Vec3::new(x * h, y, z * h);
                let corners = [c(-1.0, y0, -1.0), c(1.0, y0, -1.0), c(1.0, y0, 1.0), c(-1.0, y0, 1.0), c(-1.0, y1, -1.0), c(1.0, y1, -1.0), c(1.0, y1, 1.0), c(-1.0, y1, 1.0)];
                let mut out = Vec::with_capacity(12);
                for i in 0..4 {
                    out.push((corners[i], corners[(i + 1) % 4]));
                    out.push((corners[4 + i], corners[4 + (i + 1) % 4]));
                    out.push((corners[i], corners[4 + i]));
                }
                out
            }
            BoneShape::Sphere => {
                let r = 0.5 * s;
                let mut out = ring(r, Vec3::ZERO, (Vec3::X, Vec3::Z));
                out.extend(ring(r, Vec3::ZERO, (Vec3::X, Vec3::Y)));
                out.extend(ring(r, Vec3::ZERO, (Vec3::Y, Vec3::Z)));
                out
            }
            BoneShape::Diamond => {
                let r = 0.3 * s;
                let tips = [Vec3::X * r, -Vec3::X * r, Vec3::Z * r, -Vec3::Z * r];
                let (top, bottom) = (Vec3::Y * r, -Vec3::Y * r);
                let mut out = Vec::with_capacity(12);
                for (i, t) in tips.iter().enumerate() {
                    out.push((*t, top));
                    out.push((*t, bottom));
                    let next = [2, 3, 1, 0][i];
                    out.push((*t, tips[next]));
                }
                out
            }
            BoneShape::Arrows => {
                let (len, head) = (0.6 * s, 0.15 * s);
                let mut out = Vec::with_capacity(12);
                for dir in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
                    let side = Vec3::new(dir.z, 0.0, -dir.x);
                    let tip = dir * len;
                    out.push((Vec3::ZERO, tip));
                    out.push((tip, tip - dir * head + side * head));
                    out.push((tip, tip - dir * head - side * head));
                }
                out
            }
        }
    }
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
    /// How the bone is drawn outside Edit Mode (rig controls).
    #[serde(default, skip_serializing_if = "is_stick")]
    pub shape: BoneShape,
    /// Size of the shape (1 = the bone's length).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub shape_size: f32,
    /// Colour of the shape (theme colour when unset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape_color: Option<[f32; 3]>,
}

fn is_stick(s: &BoneShape) -> bool {
    *s == BoneShape::Stick
}

impl Bone {
    pub fn new(name: impl Into<String>, head: Vec3, tail: Vec3) -> Self {
        Self {
            spring: None,
            name: name.into(),
            parent: None,
            head,
            tail,
            rest_matrix: None,
            loc: Vec3::ZERO,
            rot: Vec3::ZERO,
            scale: Vec3::ONE,
            shape: BoneShape::Stick,
            shape_size: 1.0,
            shape_color: None,
        }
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

/// IK solver algorithm for an [`IkChain`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IkSolver {
    /// Exact O(1) Law-of-Cosines analytic solver for 2-bone limbs (falls back to FABRIK for 3+ bones).
    #[default]
    Analytic2Bone,
    /// Constrained FABRIK iterative solver for arbitrary chain lengths.
    Fabrik,
    /// Cyclic Coordinate Descent iterative solver.
    Ccd,
}

impl IkSolver {
    pub const ALL: [IkSolver; 3] = [IkSolver::Analytic2Bone, IkSolver::Fabrik, IkSolver::Ccd];

    pub fn name(self) -> &'static str {
        match self {
            IkSolver::Analytic2Bone => "Analytic 2-Bone",
            IkSolver::Fabrik => "FABRIK",
            IkSolver::Ccd => "CCD",
        }
    }
}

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
    /// Solver algorithm (defaults to Analytic 2-Bone for old files).
    #[serde(default)]
    pub solver: IkSolver,
    /// Optional pole target (elbow/knee bend direction) in armature local space.
    #[serde(default)]
    pub pole_target: Option<Vec3>,
}

impl Default for IkChain {
    fn default() -> Self {
        Self {
            tip: 0,
            target: Vec3::ZERO,
            chain_len: 2,
            enabled: true,
            solver: IkSolver::Analytic2Bone,
            pole_target: None,
        }
    }
}

/// Angular joint limit for Constrained FABRIK and swing-twist rotation clamping.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct JointLimit {
    /// Maximum cone swing angle away from the joint's reference bone axis (radians, `0..=PI`).
    pub max_swing: f32,
    /// Minimum twist angle around the bone axis (radians, `-PI..=0`).
    pub min_twist: f32,
    /// Maximum twist angle around the bone axis (radians, `0..=PI`).
    pub max_twist: f32,
    /// Optional hinge axis (in parent/rest frame). When set, motion stays perpendicular to this axis.
    #[serde(default)]
    pub hinge_axis: Option<Vec3>,
    /// Minimum signed hinge angle (radians).
    #[serde(default)]
    pub hinge_min: f32,
    /// Maximum signed hinge angle (radians).
    #[serde(default)]
    pub hinge_max: f32,
}

impl Default for JointLimit {
    fn default() -> Self {
        Self {
            max_swing: std::f32::consts::PI,
            min_twist: -std::f32::consts::PI,
            max_twist: std::f32::consts::PI,
            hinge_axis: None,
            hinge_min: -std::f32::consts::PI,
            hinge_max: std::f32::consts::PI,
        }
    }
}

impl JointLimit {
    /// Conical swing limit around the rest direction.
    pub fn cone(max_swing_rad: f32) -> Self {
        Self {
            max_swing: max_swing_rad.clamp(0.0, std::f32::consts::PI),
            ..Default::default()
        }
    }

    /// Conical swing + axial twist limits.
    pub fn swing_twist(max_swing_rad: f32, min_twist_rad: f32, max_twist_rad: f32) -> Self {
        let lo = min_twist_rad.clamp(-std::f32::consts::PI, std::f32::consts::PI);
        let hi = max_twist_rad.clamp(lo, std::f32::consts::PI);
        Self {
            max_swing: max_swing_rad.clamp(0.0, std::f32::consts::PI),
            min_twist: lo,
            max_twist: hi,
            ..Default::default()
        }
    }

    /// Planar hinge limit around `axis` within `[min_rad, max_rad]`.
    pub fn hinge(axis: Vec3, min_rad: f32, max_rad: f32) -> Self {
        let lo = min_rad.clamp(-std::f32::consts::PI, std::f32::consts::PI);
        let hi = max_rad.clamp(lo, std::f32::consts::PI);
        Self {
            hinge_axis: Some(axis.normalize_or(Vec3::Y)),
            hinge_min: lo,
            hinge_max: hi,
            ..Default::default()
        }
    }
}

/// Configuration for Constrained FABRIK (Aristidou & Lasenby 2011).
#[derive(Clone, Debug, PartialEq)]
pub struct FabrikConfig {
    /// Maximum forward/backward iteration pairs.
    pub max_iters: usize,
    /// Stop once end-effector distance to target is below this threshold.
    pub tolerance: f32,
    /// Optional pole target (in armature/world space) controlling the bend plane.
    pub pole_target: Option<Vec3>,
    /// Optional per-joint angular limits indexed from chain root (`0`) to tip (`n - 1`).
    pub limits: Vec<Option<JointLimit>>,
}

impl Default for FabrikConfig {
    fn default() -> Self {
        Self {
            max_iters: 20,
            tolerance: 1e-5,
            pole_target: None,
            limits: Vec::new(),
        }
    }
}

/// Extended IK request carrying optional pole target and joint limits without altering [`IkChain`].
#[derive(Clone, Debug, PartialEq)]
pub struct IkConstraint {
    pub chain: IkChain,
    pub pole_target: Option<Vec3>,
    pub config: FabrikConfig,
}

impl IkConstraint {
    pub fn two_bone(tip: usize, target: Vec3, pole_target: Option<Vec3>) -> Self {
        Self {
            chain: IkChain { tip, target, chain_len: 2, enabled: true, solver: IkSolver::Analytic2Bone, pole_target },
            pole_target,
            config: FabrikConfig { pole_target, ..Default::default() },
        }
    }

    pub fn fabrik(tip: usize, target: Vec3, chain_len: u32, config: FabrikConfig) -> Self {
        Self {
            chain: IkChain { tip, target, chain_len, enabled: true, solver: IkSolver::Fabrik, pole_target: config.pole_target },
            pole_target: config.pole_target,
            config,
        }
    }
}

#[inline]
fn ortho_unit(n: Vec3) -> Vec3 {
    let ref_ax = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    n.cross(ref_ax).normalize_or(Vec3::Z)
}

#[inline]
fn safe_rotation_arc(from: Vec3, to: Vec3, fallback_axis: Vec3) -> Quat {
    let f = from.normalize_or(Vec3::Z);
    let t = to.normalize_or(Vec3::Z);
    let d = f.dot(t);
    if d > 0.999_999 {
        return Quat::IDENTITY;
    }
    if d < -0.999_999 {
        let ax = fallback_axis.normalize_or(ortho_unit(f));
        return Quat::from_axis_angle(ax, std::f32::consts::PI);
    }
    Quat::from_rotation_arc(f, t)
}

/// Exact O(1) analytic Law-of-Cosines 2-bone IK solver.
///
/// Given joint positions `(root, mid, tip)`, target position `target`, and an optional
/// `pole` target controlling the elbow/knee bend plane, returns exact `(new_mid, new_tip)`
/// preserving both bone lengths to floating-point precision with zero iterative jitter.
pub fn solve_two_bone_ik(
    root: Vec3,
    mid: Vec3,
    tip: Vec3,
    target: Vec3,
    pole: Option<Vec3>,
) -> (Vec3, Vec3) {
    let l1 = root.distance(mid);
    let l2 = mid.distance(tip);
    if !root.is_finite()
        || !mid.is_finite()
        || !tip.is_finite()
        || !target.is_finite()
        || l1 < 1e-8
        || l2 < 1e-8
    {
        return (mid, tip);
    }
    if pole.is_none() && tip.distance_squared(target) < 1e-10 {
        return (mid, tip);
    }

    // Overflow-safe target direction & distance (handles extreme targets like 1e9).
    let raw_t = target - root;
    let max_c = raw_t.abs().max_element();
    let (t_hat, dist) = if max_c < 1e-8 {
        ((mid - root).normalize_or(Vec3::Z), 0.0)
    } else {
        let scaled = raw_t / max_c;
        let slen = scaled.length();
        (scaled / slen, slen * max_c)
    };

    // Determine bend plane direction perpendicular to `t_hat`.
    let pole_perp = pole
        .filter(|p| p.is_finite())
        .and_then(|p| {
            let v = (p - root) - t_hat * (p - root).dot(t_hat);
            let l2v = v.length_squared();
            if l2v > 1e-10 { Some(v * l2v.sqrt().recip()) } else { None }
        })
        .or_else(|| {
            let vm = (mid - root) - t_hat * (mid - root).dot(t_hat);
            let l2v = vm.length_squared();
            if l2v > 1e-10 { Some(vm * l2v.sqrt().recip()) } else { None }
        })
        .or_else(|| {
            let vt = (tip - mid) - t_hat * (tip - mid).dot(t_hat);
            let l2v = vt.length_squared();
            if l2v > 1e-10 { Some(vt * l2v.sqrt().recip()) } else { None }
        })
        .unwrap_or_else(|| ortho_unit(t_hat));

    let max_reach = l1 + l2;
    let min_reach = (l1 - l2).abs();

    if dist >= max_reach - 1e-7 {
        let new_mid = root + t_hat * l1;
        let new_tip = new_mid + t_hat * l2;
        return (new_mid, new_tip);
    }
    if dist <= min_reach + 1e-7 {
        return if l1 >= l2 {
            let new_mid = root + t_hat * l1;
            let new_tip = new_mid - t_hat * l2;
            (new_mid, new_tip)
        } else {
            let new_mid = root - t_hat * l1;
            let new_tip = new_mid + t_hat * l2;
            (new_mid, new_tip)
        };
    }

    // Exact Law of Cosines for angle between upper bone and root->target vector.
    let cos_a = ((l1 * l1 + dist * dist - l2 * l2) / (2.0 * l1 * dist)).clamp(-1.0, 1.0);
    let sin_a = (1.0 - cos_a * cos_a).max(0.0).sqrt();
    let new_mid = root + (t_hat * cos_a + pole_perp * sin_a) * l1;
    let tip_dir = (target - new_mid).normalize_or(t_hat);
    let new_tip = new_mid + tip_dir * l2;
    (new_mid, new_tip)
}

/// Clamp local rotation `q` against cone swing and axial twist limits around `axis`
/// via exact swing-twist decomposition (`q = q_swing * q_twist`).
pub fn clamp_swing_twist(q: Quat, axis: Vec3, limit: &JointLimit) -> Quat {
    let ax = axis.normalize_or(Vec3::Z);
    let qn = if q.w < 0.0 { -q.normalize() } else { q.normalize() };
    let v = Vec3::new(qn.x, qn.y, qn.z);
    let proj = ax * v.dot(ax);
    let mut twist = Quat::from_xyzw(proj.x, proj.y, proj.z, qn.w);
    let twist_len = twist.length();
    twist = if twist_len > 1e-8 { twist / twist_len } else { Quat::IDENTITY };
    let mut swing = (qn * twist.conjugate()).normalize();
    if swing.w < 0.0 {
        swing = -swing;
    }

    // Clamp twist angle around `ax`.
    let twist_angle = 2.0 * Vec3::new(twist.x, twist.y, twist.z).dot(ax).atan2(twist.w);
    let clamped_twist = twist_angle.clamp(limit.min_twist, limit.max_twist);
    let twist_out = Quat::from_axis_angle(ax, clamped_twist);

    // Clamp swing cone angle.
    let (s_axis, s_angle) = swing.to_axis_angle();
    let swing_out = if s_angle > limit.max_swing && s_axis.is_finite() {
        Quat::from_axis_angle(s_axis, limit.max_swing)
    } else {
        swing
    };
    (swing_out * twist_out).normalize()
}

/// Constrained FABRIK solver (Aristidou & Lasenby 2011; Aristidou et al. 2016).
///
/// `positions` holds `N + 1` joint coordinates `[root, joint_1, ..., tip_effector]`.
/// Preserves all bone lengths strictly, supports optional pole targeting and per-joint
/// cone swing / planar hinge limits, and returns `true` if the tip converged within `config.tolerance`.
pub fn solve_fabrik(positions: &mut [Vec3], target: Vec3, config: &FabrikConfig) -> bool {
    let m = positions.len();
    if m < 2 || !target.is_finite() || positions.iter().any(|p| !p.is_finite()) {
        return false;
    }
    let n_bones = m - 1;
    let origin = positions[0];
    let mut lengths = Vec::with_capacity(n_bones);
    let mut ref_dirs = Vec::with_capacity(n_bones);
    let mut total_len = 0.0f32;
    for i in 0..n_bones {
        let d = positions[i + 1] - positions[i];
        let l = d.length();
        lengths.push(l);
        total_len += l;
        ref_dirs.push(if l > 1e-8 { d / l } else { Vec3::Z });
    }
    if total_len < 1e-8 {
        return false;
    }

    let has_limits = config.limits.iter().any(Option::is_some);
    let has_hinge = config.limits.iter().any(|l| l.is_some_and(|j| j.hinge_axis.is_some()));

    if !has_limits
        && config.pole_target.is_none()
        && positions[n_bones].distance(target) <= config.tolerance
    {
        return true;
    }

    // Overflow-safe direction & distance from root to target.
    let raw_t = target - origin;
    let max_c = raw_t.abs().max_element();
    let (t_hat, target_dist) = if max_c < 1e-8 {
        (ref_dirs[0], 0.0)
    } else {
        let scaled = raw_t / max_c;
        let slen = scaled.length();
        (scaled / slen, slen * max_c)
    };

    // Unconstrained unreachable fast path: stretch straight toward target.
    if !has_limits && target_dist >= total_len - 1e-6 {
        positions[0] = origin;
        for i in 0..n_bones {
            positions[i + 1] = positions[i] + t_hat * lengths[i];
        }
        return positions[n_bones].distance(target) <= config.tolerance;
    }

    // Break collinear singularity when target lies along the initial straight chain line.
    if target_dist < total_len - 1e-5 {
        let max_off_line = positions[1..n_bones]
            .iter()
            .map(|p| {
                let v = *p - origin;
                (v - t_hat * v.dot(t_hat)).length()
            })
            .fold(0.0f32, f32::max);
        if max_off_line < 1e-4 * total_len {
            let bend_dir = config
                .pole_target
                .filter(|p| p.is_finite())
                .and_then(|p| {
                    let v = (p - origin) - t_hat * (p - origin).dot(t_hat);
                    let l2 = v.length_squared();
                    if l2 > 1e-10 { Some(v * l2.sqrt().recip()) } else { None }
                })
                .or_else(|| {
                    config.limits.iter().flatten().find_map(|lim| {
                        lim.hinge_axis.map(|ax| ax.cross(ref_dirs[0]).normalize_or(ortho_unit(t_hat)))
                    })
                })
                .unwrap_or_else(|| ortho_unit(t_hat));
            for (i, pos) in positions.iter_mut().enumerate().take(n_bones).skip(1) {
                let frac = (i as f32 / n_bones as f32) * std::f32::consts::PI;
                *pos += bend_dir * (0.05 * total_len * frac.sin());
            }
        }
    }

    // Optional pole half-plane basis for natural bend orientation.
    let pole_basis = if !has_hinge {
        config.pole_target.filter(|p| p.is_finite()).and_then(|pole| {
            let v = (pole - origin) - t_hat * (pole - origin).dot(t_hat);
            let l2 = v.length_squared();
            if l2 > 1e-10 { Some(v * l2.sqrt().recip()) } else { None }
        })
    } else {
        None
    };

    let max_iters = config.max_iters.max(1);
    let tol_sq = config.tolerance * config.tolerance;

    for _ in 0..max_iters {
        // Stage 1: Forward reaching (tip to root).
        positions[n_bones] = target;
        for i in (0..n_bones).rev() {
            let dir = (positions[i] - positions[i + 1]).normalize_or(-ref_dirs[i]);
            positions[i] = positions[i + 1] + dir * lengths[i];
        }

        // Optional pole-plane projection on interior joints before backward pass.
        if let Some(p_hat) = pole_basis {
            for pos in &mut positions[1..n_bones] {
                let v = *pos - origin;
                let along = v.dot(t_hat);
                let out = v.dot(p_hat).abs();
                *pos = origin + t_hat * along + p_hat * out;
            }
        }

        // Stage 2: Backward reaching (root to tip) with exact length & angular joint limits.
        positions[0] = origin;
        let mut parent_q = Quat::IDENTITY;
        for i in 0..n_bones {
            let ref_dir = (parent_q * ref_dirs[i]).normalize_or(ref_dirs[i]);
            let mut dir = (positions[i + 1] - positions[i]).normalize_or(ref_dir);

            if let Some(limit) = config.limits.get(i).and_then(|l| *l) {
                if let Some(h_ax) = limit.hinge_axis {
                    let w_ax = (parent_q * h_ax).normalize_or(h_ax);
                    let r0 = (ref_dir - w_ax * ref_dir.dot(w_ax)).normalize_or(ortho_unit(w_ax));
                    let r1_raw = dir - w_ax * dir.dot(w_ax);
                    let r1 = if r1_raw.length_squared() > 1e-10 {
                        r1_raw.normalize()
                    } else {
                        r0
                    };
                    let theta = r0.cross(r1).dot(w_ax).atan2(r0.dot(r1));
                    let clamped = theta.clamp(limit.hinge_min, limit.hinge_max);
                    dir = (Quat::from_axis_angle(w_ax, clamped) * r0).normalize_or(r0);
                }
                if limit.max_swing < std::f32::consts::PI - 1e-5 {
                    let cos_a = ref_dir.dot(dir).clamp(-1.0, 1.0);
                    let angle = cos_a.acos();
                    if angle > limit.max_swing {
                        let rot_ax = ref_dir.cross(dir).normalize_or(ortho_unit(ref_dir));
                        dir = (Quat::from_axis_angle(rot_ax, limit.max_swing) * ref_dir)
                            .normalize_or(ref_dir);
                    }
                }
            }

            positions[i + 1] = positions[i] + dir * lengths[i];
            let step_q = safe_rotation_arc(ref_dir, dir, ortho_unit(ref_dir));
            parent_q = (step_q * parent_q).normalize();
        }

        if positions[n_bones].distance_squared(target) <= tol_sq {
            return true;
        }
    }

    positions[n_bones].distance_squared(target) <= tol_sq
}

/// Cyclic Coordinate Descent (CCD) IK solver on joint positions.
/// Preserves bone lengths and optionally nudges the bend plane toward `pole`.
fn solve_ccd_positions(
    initial: &[Vec3],
    target: Vec3,
    pole: Option<Vec3>,
    max_iters: usize,
) -> Vec<Vec3> {
    let mut pos = initial.to_vec();
    let m = pos.len();
    if m < 2 || !target.is_finite() {
        return pos;
    }
    let n_bones = m - 1;
    let origin = pos[0];
    let raw_t = target - origin;
    let t_hat = raw_t.normalize_or(Vec3::Z);
    let pole_perp = pole.filter(|p| p.is_finite()).and_then(|p| {
        let v = (p - origin) - t_hat * (p - origin).dot(t_hat);
        let l2 = v.length_squared();
        if l2 > 1e-10 { Some(v * l2.sqrt().recip()) } else { None }
    });

    for _ in 0..max_iters.max(1) {
        for j in (0..n_bones).rev() {
            let pivot = pos[j];
            let to_eff = pos[n_bones] - pivot;
            let to_tgt = target - pivot;
            if to_eff.length_squared() < 1e-12 || to_tgt.length_squared() < 1e-12 {
                continue;
            }
            let rot = safe_rotation_arc(to_eff, to_tgt, pole_perp.unwrap_or(Vec3::Y));
            for p in &mut pos[(j + 1)..=n_bones] {
                *p = pivot + rot * (*p - pivot);
            }
        }
        if let Some(p_hat) = pole_perp {
            // Gently align interior joints toward the pole half-plane without breaking bone lengths.
            if n_bones >= 2 {
                let eff_dir = (pos[n_bones] - origin).normalize_or(t_hat);
                let mid = pos[n_bones / 2] - origin;
                let cur_perp = mid - eff_dir * mid.dot(eff_dir);
                let want_perp = p_hat - eff_dir * p_hat.dot(eff_dir);
                if cur_perp.length_squared() > 1e-8 && want_perp.length_squared() > 1e-8 {
                    let twist = safe_rotation_arc(cur_perp, want_perp, eff_dir);
                    for p in &mut pos[1..=n_bones] {
                        *p = origin + twist * (*p - origin);
                    }
                }
            }
        }
        if pos[n_bones].distance_squared(target) < 1e-8 {
            break;
        }
    }
    pos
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

    /// Matrix from bone-shape space (+Y along the bone, 1 = its length) to
    /// armature space for every bone, following the given pose globals.
    pub fn shape_frames(&self, globals: &[Mat4]) -> Vec<Mat4> {
        self.bones
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let local_tail = match b.rest_matrix {
                    Some(m) => m.inverse().transform_point3(b.tail),
                    None => b.tail - b.head,
                };
                let len = local_tail.length().max(1e-4);
                let turn = Quat::from_rotation_arc(Vec3::Y, local_tail / len);
                globals.get(i).copied().unwrap_or(Mat4::IDENTITY) * Mat4::from_scale_rotation_translation(Vec3::splat(len), turn, Vec3::ZERO)
            })
            .collect()
    }

    /// Line segments of every bone in armature space, posed (with IK): the
    /// bone line for plain bones, the shape for rig controls.
    pub fn shape_segments(&self) -> Vec<Vec<(Vec3, Vec3)>> {
        let globals = self.solved_globals();
        let frames = self.shape_frames(&globals);
        self.bones
            .iter()
            .zip(frames)
            .map(|(b, f)| b.shape.segments(b.shape_size).into_iter().map(|(p, q)| (f.transform_point3(p), f.transform_point3(q))).collect())
            .collect()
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

    // -------------------------------------------------- IK (Analytic 2-Bone + FABRIK)

    /// Alias for [`Armature::solved_globals`]: evaluates all enabled IK chains using
    /// exact analytic 2-bone IK (`chain_len == 2`) and FABRIK (`chain_len > 2`).
    pub fn solve_ik(&self) -> Vec<Mat4> {
        self.solved_globals()
    }

    /// Solve arbitrary [`IkConstraint`]s (supporting pole targets and per-joint angular limits)
    /// on top of the current pose without mutating the armature.
    pub fn solve_ik_constrained(&self, constraints: &[IkConstraint]) -> Vec<Mat4> {
        if !constraints.iter().any(|c| c.chain.enabled) {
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
        for c in constraints.iter().filter(|c| c.chain.enabled) {
            let pole = c.pole_target.or(c.config.pole_target);
            if self.solve_chain_ext(
                &c.chain,
                pole,
                Some(&c.config),
                &rest_locals,
                &mut rots,
                &mut locals,
                &mut globals,
            ) {
                self.globals_from_locals_into(&locals, &mut globals);
            }
        }
        globals
    }

    /// Pose globals with every enabled IK chain solved (analytic 2-bone Law-of-Cosines
    /// for 2-bone limbs, FABRIK for longer chains). The stored pose is untouched, so
    /// the result follows the animated pose and target every frame.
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
            if self.solve_chain_ext(
                chain,
                chain.pole_target,
                None,
                &rest_locals,
                &mut rots,
                &mut locals,
                &mut globals,
            ) {
                // Propagate solved chain locals to any descendants outside the chain
                // (or downstream IK chains).
                self.globals_from_locals_into(&locals, &mut globals);
            }
        }
        globals
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_chain_ext(
        &self,
        chain: &IkChain,
        pole: Option<Vec3>,
        fabrik_cfg: Option<&FabrikConfig>,
        rest_locals: &[Mat4],
        rots: &mut [Quat],
        locals: &mut [Mat4],
        globals: &mut [Mat4],
    ) -> bool {
        if chain.tip >= self.bones.len() || !chain.target.is_finite() {
            return false;
        }
        let joints_tip_first = self.chain_bones(chain.tip, chain.chain_len);
        if joints_tip_first.is_empty() {
            return false;
        }
        // Order joints root -> ... -> tip for analytic / FABRIK solving.
        let mut chain_bones: Vec<usize> = joints_tip_first;
        chain_bones.reverse();
        let k = chain_bones.len();

        let tip_bone = &self.bones[chain.tip];
        let rest_tail = match tip_bone.rest_matrix {
            Some(m) => m.inverse().transform_point3(tip_bone.tail),
            None => tip_bone.tail - tip_bone.head,
        };

        let mut positions = Vec::with_capacity(k + 1);
        for &b in &chain_bones {
            positions.push(globals[b].w_axis.truncate());
        }
        let cur_eff = globals[chain.tip].transform_point3(rest_tail);
        positions.push(cur_eff);

        let has_limits = fabrik_cfg.is_some_and(|c| c.limits.iter().any(Option::is_some));
        if !has_limits && pole.is_none() && cur_eff.distance_squared(chain.target) < 1e-10 {
            return false;
        }

        // Compute target joint positions via O(1) single-bone aim, exact analytic 2-bone IK,
        // Constrained FABRIK, or CCD depending on chain.solver.
        let solved_positions: Vec<Vec3> = if k == 1 && !has_limits {
            let root = positions[0];
            let len = root.distance(cur_eff);
            let raw = chain.target - root;
            let max_c = raw.abs().max_element();
            let dir = if max_c > 1e-8 {
                let s = raw / max_c;
                s.normalize_or(Vec3::Z)
            } else {
                (cur_eff - root).normalize_or(Vec3::Z)
            };
            vec![root, root + dir * len]
        } else if chain.solver == IkSolver::Ccd && !has_limits {
            solve_ccd_positions(&positions, chain.target, pole, 16)
        } else if chain.solver == IkSolver::Analytic2Bone && k == 2 && !has_limits {
            let (new_mid, new_tip) =
                solve_two_bone_ik(positions[0], positions[1], positions[2], chain.target, pole);
            vec![positions[0], new_mid, new_tip]
        } else {
            let mut pos_work = positions.clone();
            let default_cfg;
            let cfg = match fabrik_cfg {
                Some(c) => c,
                None => {
                    default_cfg = FabrikConfig { pole_target: pole, ..Default::default() };
                    &default_cfg
                }
            };
            solve_fabrik(&mut pos_work, chain.target, cfg);
            pos_work
        };

        // Reconstruct local bone rotations root-to-tip so bone lengths stay strictly invariant.
        let mut changed = false;
        let bend_fallback = pole
            .and_then(|p| {
                let v = (chain.target - positions[0]).cross(p - positions[0]);
                if v.length_squared() > 1e-10 { Some(v.normalize()) } else { None }
            })
            .unwrap_or(Vec3::Y);

        for idx in 0..k {
            let j = chain_bones[idx];
            let cur_head = globals[j].w_axis.truncate();
            let cur_next = if idx + 1 < k {
                globals[chain_bones[idx + 1]].w_axis.truncate()
            } else {
                globals[j].transform_point3(rest_tail)
            };
            let old_vec = cur_next - cur_head;
            let new_vec = solved_positions[idx + 1] - cur_head;
            if old_vec.length_squared() < 1e-12 || new_vec.length_squared() < 1e-12 {
                continue;
            }
            let delta = safe_rotation_arc(old_vec, new_vec, bend_fallback);
            let parent_g = self.bones[j].parent.map_or(Mat4::IDENTITY, |p| globals[p]);
            let (_, parent_rot, _) = (parent_g * rest_locals[j]).to_scale_rotation_translation();
            let mut new_rot = (parent_rot.inverse() * delta * parent_rot * rots[j]).normalize();
            if let Some(lim) = fabrik_cfg.and_then(|c| c.limits.get(idx)).and_then(|l| *l) {
                if lim.min_twist > -std::f32::consts::PI + 1e-5
                    || lim.max_twist < std::f32::consts::PI - 1e-5
                {
                    let bone_axis = self.bones[j].dir();
                    new_rot = clamp_swing_twist(new_rot, bone_axis, &lim);
                }
            }
            rots[j] = new_rot;
            let bone = &self.bones[j];
            locals[j] =
                rest_locals[j] * Mat4::from_scale_rotation_translation(bone.scale, new_rot, bone.loc);
            changed = true;

            // Propagate updated transform down the remainder of the IK chain.
            let mut cur_g = parent_g * locals[j];
            globals[j] = cur_g;
            for &child in &chain_bones[(idx + 1)..] {
                cur_g *= locals[child];
                globals[child] = cur_g;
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

    /// Geodesic Voxel Binding (Dionne & de Lasa, SCA 2013) in armature space (`Mat4::IDENTITY`).
    ///
    /// Voxelizes the mesh interior/surface shell, runs multi-source 26-neighbor Dijkstra geodesic
    /// propagation strictly inside solid/surface voxels (never crossing empty air gaps), and assigns
    /// smooth normalized inverse-power top-4 weights per vertex.
    pub fn automatic_geodesic(mesh: &Mesh, arm: &Armature, resolution: usize) -> Skin {
        let weights = Self::automatic_geodesic_weights(mesh, arm, Mat4::IDENTITY, resolution);
        Skin { armature: 0, inverse_bind: Vec::new(), weights: weights.into() }
    }

    /// Geodesic Voxel Binding weight table with explicit `mesh_to_arm` transform.
    pub fn automatic_geodesic_weights(
        mesh: &Mesh,
        arm: &Armature,
        mesh_to_arm: Mat4,
        resolution: usize,
    ) -> BTreeMap<String, Vec<f32>> {
        let n = mesh.verts.len();
        let nb = arm.bones.len();
        if n == 0 || nb == 0 {
            return BTreeMap::new();
        }
        if mesh.faces.is_empty() {
            return Self::automatic(mesh, arm, mesh_to_arm);
        }

        let to_arm = Affine3A::from_mat4(mesh_to_arm);
        let verts_arm: Vec<Vec3> = mesh.verts.iter().map(|p| to_arm.transform_point3(*p)).collect();

        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for &p in &verts_arm {
            if p.is_finite() {
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
        if !lo.is_finite() || !hi.is_finite() {
            return Self::automatic(mesh, arm, mesh_to_arm);
        }

        let extent = (hi - lo).max(Vec3::splat(1e-4));
        let max_dim = extent.max_element();
        let res = resolution.clamp(8, 64);
        let cell_size = max_dim / (res - 2) as f32;
        let inv_cell = 1.0 / cell_size;

        // Aspect-ratio-fitted cubic voxel grid with a guaranteed 1-voxel exterior border.
        let nx = ((extent.x * inv_cell).ceil() as usize + 2).clamp(3, res);
        let ny = ((extent.y * inv_cell).ceil() as usize + 2).clamp(3, res);
        let nz = ((extent.z * inv_cell).ceil() as usize + 2).clamp(3, res);
        let grid_extent = Vec3::new(nx as f32, ny as f32, nz as f32) * cell_size;
        let grid_min = (lo + hi) * 0.5 - grid_extent * 0.5;
        let total = nx * ny * nz;
        let idx3 = |x: usize, y: usize, z: usize| -> usize { (z * ny + y) * nx + x };
        let center_of = |x: usize, y: usize, z: usize| -> Vec3 {
            grid_min + Vec3::new(x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5) * cell_size
        };

        // 0 = EMPTY, 1 = SURFACE, 2 = EXTERIOR, 3 = INTERIOR
        const EMPTY: u8 = 0;
        const SURFACE: u8 = 1;
        const EXTERIOR: u8 = 2;
        const INTERIOR: u8 = 3;
        let mut grid = vec![EMPTY; total];

        // 1. Conservative surface triangle voxelization via exact 13-axis Akenine-Möller SAT.
        let half = cell_size * 0.5001;
        for [ia, ib, ic] in mesh.triangles() {
            let (a, b, c) = (ia as usize, ib as usize, ic as usize);
            if a >= n || b >= n || c >= n {
                continue;
            }
            let (p0, p1, p2) = (verts_arm[a], verts_arm[b], verts_arm[c]);
            let tmin = p0.min(p1).min(p2);
            let tmax = p0.max(p1).max(p2);
            let x0 = (((tmin.x - grid_min.x) * inv_cell).floor() as isize).clamp(1, (nx - 2) as isize) as usize;
            let y0 = (((tmin.y - grid_min.y) * inv_cell).floor() as isize).clamp(1, (ny - 2) as isize) as usize;
            let z0 = (((tmin.z - grid_min.z) * inv_cell).floor() as isize).clamp(1, (nz - 2) as isize) as usize;
            let x1 = (((tmax.x - grid_min.x) * inv_cell).floor() as isize).clamp(1, (nx - 2) as isize) as usize;
            let y1 = (((tmax.y - grid_min.y) * inv_cell).floor() as isize).clamp(1, (ny - 2) as isize) as usize;
            let z1 = (((tmax.z - grid_min.z) * inv_cell).floor() as isize).clamp(1, (nz - 2) as isize) as usize;
            for z in z0..=z1 {
                for y in y0..=y1 {
                    let row = (z * ny + y) * nx;
                    for x in x0..=x1 {
                        let cell_idx = row + x;
                        if grid[cell_idx] == SURFACE {
                            continue;
                        }
                        if tri_intersects_cube(p0, p1, p2, center_of(x, y, z), half) {
                            grid[cell_idx] = SURFACE;
                        }
                    }
                }
            }
        }

        // 2. 6-connected exterior flood fill from boundary voxel (0, 0, 0).
        let mut queue = std::collections::VecDeque::with_capacity(total / 4);
        grid[0] = EXTERIOR;
        queue.push_back((0usize, 0usize, 0usize));
        while let Some((x, y, z)) = queue.pop_front() {
            let nbrs = [
                (x.wrapping_sub(1), y, z, x > 0),
                (x + 1, y, z, x + 1 < nx),
                (x, y.wrapping_sub(1), z, y > 0),
                (x, y + 1, z, y + 1 < ny),
                (x, y, z.wrapping_sub(1), z > 0),
                (x, y, z + 1, z + 1 < nz),
            ];
            for (ux, uy, uz, ok) in nbrs {
                if ok {
                    let u = idx3(ux, uy, uz);
                    if grid[u] == EMPTY {
                        grid[u] = EXTERIOR;
                        queue.push_back((ux, uy, uz));
                    }
                }
            }
        }
        for cell in &mut grid {
            if *cell == EMPTY {
                *cell = INTERIOR;
            }
        }
        let is_valid = |cell: u8| cell == SURFACE || cell == INTERIOR;

        // 3. Simultaneous multi-source top-4 26-neighbor geodesic Dijkstra strictly through solid/surface voxels.
        let mut count = vec![0u8; total];
        let mut top_bone = vec![[u16::MAX; 4]; total];
        let mut top_dist = vec![[f32::INFINITY; 4]; total];
        let mut queued_best = vec![[(u16::MAX, u32::MAX); 4]; total];
        let mut heap: std::collections::BinaryHeap<std::cmp::Reverse<(u32, u32, u16)>> =
            std::collections::BinaryHeap::new();

        let try_push = |heap: &mut std::collections::BinaryHeap<std::cmp::Reverse<(u32, u32, u16)>>,
                        queued_best: &mut [[(u16, u32); 4]],
                        u: usize,
                        bone: u16,
                        dq: u32| {
            let slots = &mut queued_best[u];
            // Update existing slot for this bone if improved.
            for slot in slots.iter_mut() {
                if slot.0 == bone {
                    if dq < slot.1 {
                        slot.1 = dq;
                        heap.push(std::cmp::Reverse((dq, u as u32, bone)));
                    }
                    return;
                }
            }
            // Insert into an empty slot or replace the worst slot if strictly closer.
            let mut worst_i = 0usize;
            let mut worst_d = slots[0].1;
            for (k, slot) in slots.iter().enumerate() {
                if slot.0 == u16::MAX {
                    slots[k] = (bone, dq);
                    heap.push(std::cmp::Reverse((dq, u as u32, bone)));
                    return;
                }
                if slot.1 > worst_d {
                    worst_d = slot.1;
                    worst_i = k;
                }
            }
            if dq < worst_d {
                slots[worst_i] = (bone, dq);
                heap.push(std::cmp::Reverse((dq, u as u32, bone)));
            }
        };

        // Collect valid voxel indices once for fallback seeding of external/hollow-cavity bones.
        let mut valid_voxels: Option<Vec<(usize, usize, usize, usize)>> = None;

        for (b_idx, bone) in arm.bones.iter().enumerate() {
            if b_idx >= u16::MAX as usize {
                break;
            }
            let b_u16 = b_idx as u16;
            let seg_len = bone.head.distance(bone.tail);
            let steps = ((seg_len * inv_cell * 4.0).ceil() as usize).max(4);
            let mut seeded_any = false;
            for s in 0..=steps {
                let t = s as f32 / steps as f32;
                let p = bone.head.lerp(bone.tail, t);
                let ix = ((p.x - grid_min.x) * inv_cell).floor() as isize;
                let iy = ((p.y - grid_min.y) * inv_cell).floor() as isize;
                let iz = ((p.z - grid_min.z) * inv_cell).floor() as isize;
                if ix >= 0 && ix < nx as isize && iy >= 0 && iy < ny as isize && iz >= 0 && iz < nz as isize {
                    let (ux, uy, uz) = (ix as usize, iy as usize, iz as usize);
                    let u = idx3(ux, uy, uz);
                    if is_valid(grid[u]) {
                        let d_vox = point_to_segment_dist(center_of(ux, uy, uz), bone.head, bone.tail);
                        let dq = ((d_vox * inv_cell) * 100.0).round() as u32;
                        try_push(&mut heap, &mut queued_best, u, b_u16, dq);
                        seeded_any = true;
                    }
                }
            }
            if !seeded_any {
                // Bone lies outside solid voxels (e.g. hollow open mesh): seed nearest valid voxel.
                let list = valid_voxels.get_or_insert_with(|| {
                    let mut v = Vec::new();
                    for z in 1..nz - 1 {
                        for y in 1..ny - 1 {
                            for x in 1..nx - 1 {
                                let u = idx3(x, y, z);
                                if is_valid(grid[u]) {
                                    v.push((u, x, y, z));
                                }
                            }
                        }
                    }
                    v
                });
                let mut best_u = None;
                let mut best_d = f32::INFINITY;
                for &(u, x, y, z) in list.iter() {
                    let d = point_to_segment_dist(center_of(x, y, z), bone.head, bone.tail);
                    if d < best_d {
                        best_d = d;
                        best_u = Some(u);
                    }
                }
                if let Some(u) = best_u {
                    let dq = ((best_d * inv_cell) * 100.0).round() as u32;
                    try_push(&mut heap, &mut queued_best, u, b_u16, dq);
                }
            }
        }

        let xy_stride = nx * ny;
        while let Some(std::cmp::Reverse((dq, v_u32, b_u16))) = heap.pop() {
            let v = v_u32 as usize;
            let c = count[v] as usize;
            if c >= 4 || top_bone[v][..c].contains(&b_u16) {
                continue;
            }
            top_bone[v][c] = b_u16;
            top_dist[v][c] = dq as f32 * 0.01 * cell_size;
            count[v] = (c + 1) as u8;

            let vz = v / xy_stride;
            let rem = v - vz * xy_stride;
            let vy = rem / nx;
            let vx = rem - vy * nx;

            for dz in -1isize..=1 {
                let uz = vz as isize + dz;
                if uz < 1 || uz >= (nz - 1) as isize {
                    continue;
                }
                for dy in -1isize..=1 {
                    let uy = vy as isize + dy;
                    if uy < 1 || uy >= (ny - 1) as isize {
                        continue;
                    }
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 && dz == 0 {
                            continue;
                        }
                        let ux = vx as isize + dx;
                        if ux < 1 || ux >= (nx - 1) as isize {
                            continue;
                        }
                        let u = idx3(ux as usize, uy as usize, uz as usize);
                        if !is_valid(grid[u]) {
                            continue;
                        }
                        // Prevent diagonal corner-cutting across empty exterior air gaps.
                        if dx != 0 && dy != 0
                            && (!is_valid(grid[idx3(ux as usize, vy, vz)])
                                || !is_valid(grid[idx3(vx, uy as usize, vz)]))
                        {
                            continue;
                        }
                        if dx != 0 && dz != 0
                            && (!is_valid(grid[idx3(ux as usize, vy, vz)])
                                || !is_valid(grid[idx3(vx, vy, uz as usize)]))
                        {
                            continue;
                        }
                        if dy != 0 && dz != 0
                            && (!is_valid(grid[idx3(vx, uy as usize, vz)])
                                || !is_valid(grid[idx3(vx, vy, uz as usize)]))
                        {
                            continue;
                        }
                        let uc = count[u] as usize;
                        if uc >= 4 || top_bone[u][..uc].contains(&b_u16) {
                            continue;
                        }
                        let step_q = match dx.abs() + dy.abs() + dz.abs() {
                            1 => 100u32,
                            2 => 141u32,
                            _ => 173u32,
                        };
                        try_push(&mut heap, &mut queued_best, u, b_u16, dq.saturating_add(step_q));
                    }
                }
            }
        }

        // 4. Evaluate smooth Dionne & de Lasa (2013) inverse-power weights per vertex.
        let auto_bones = AutoBone::from_armature(arm);
        let scale = max_dim.max(1e-4);
        let eps = 0.25 * cell_size;
        let alpha = 0.65f32;
        let mut vert_rows: Vec<([(usize, f32); 4], usize)> = Vec::with_capacity(n);

        for &pa in &verts_arm {
            let ix = (((pa.x - grid_min.x) * inv_cell).floor() as isize).clamp(0, (nx - 1) as isize) as usize;
            let iy = (((pa.y - grid_min.y) * inv_cell).floor() as isize).clamp(0, (ny - 1) as isize) as usize;
            let iz = (((pa.z - grid_min.z) * inv_cell).floor() as isize).clamp(0, (nz - 1) as isize) as usize;
            let mut chosen = idx3(ix, iy, iz);
            if count[chosen] == 0 {
                let mut best_u = None;
                let mut best_d2 = f32::INFINITY;
                for dz in -1isize..=1 {
                    let uz = iz as isize + dz;
                    if uz < 0 || uz >= nz as isize {
                        continue;
                    }
                    for dy in -1isize..=1 {
                        let uy = iy as isize + dy;
                        if uy < 0 || uy >= ny as isize {
                            continue;
                        }
                        for dx in -1isize..=1 {
                            let ux = ix as isize + dx;
                            if ux < 0 || ux >= nx as isize {
                                continue;
                            }
                            let u = idx3(ux as usize, uy as usize, uz as usize);
                            if count[u] > 0 {
                                let d2 = pa.distance_squared(center_of(ux as usize, uy as usize, uz as usize));
                                if d2 < best_d2 {
                                    best_d2 = d2;
                                    best_u = Some(u);
                                }
                            }
                        }
                    }
                }
                if let Some(u) = best_u {
                    chosen = u;
                }
            }

            let c = count[chosen] as usize;
            if c > 0 {
                let mut row = [(0usize, 0.0f32); 4];
                let mut sum = 0.0f32;
                for k in 0..c {
                    let bi = top_bone[chosen][k] as usize;
                    let dn = (top_dist[chosen][k] + eps) / scale;
                    let denom = (1.0 - alpha) * dn + alpha * dn * dn;
                    let w = 1.0 / (denom * denom).max(1e-20);
                    row[k] = (bi, w);
                    sum += w;
                }
                if sum > 1e-12 && sum.is_finite() {
                    let inv = 1.0 / sum;
                    for entry in &mut row[..c] {
                        entry.1 *= inv;
                    }
                    vert_rows.push((row, c));
                } else {
                    vert_rows.push(auto_row_fast(&auto_bones, pa));
                }
            } else {
                vert_rows.push(auto_row_fast(&auto_bones, pa));
            }
        }

        // 5. One mild pass of mesh-edge-only Laplacian smoothing (strictly topological, zero air-gap bleed).
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        for f in &mesh.faces {
            let fl = f.len();
            for i in 0..fl {
                let a = f[i] as usize;
                let b = f[(i + 1) % fl] as usize;
                if a < n && b < n && a != b {
                    adj[a].push(b);
                    adj[b].push(a);
                }
            }
        }
        let mut smoothed: Vec<([(usize, f32); 4], usize)> = Vec::with_capacity(n);
        let mut accum: Vec<(usize, f32)> = Vec::with_capacity(16);
        for v in 0..n {
            let nbrs = &adj[v];
            if nbrs.is_empty() {
                smoothed.push(vert_rows[v]);
                continue;
            }
            accum.clear();
            let (self_row, self_c) = vert_rows[v];
            for &(bi, w) in &self_row[..self_c] {
                accum.push((bi, w * 0.85));
            }
            let nb_scale = 0.15 / nbrs.len() as f32;
            for &nb in nbrs {
                let (nb_row, nb_c) = vert_rows[nb];
                for &(bi, w) in &nb_row[..nb_c] {
                    if let Some(slot) = accum.iter_mut().find(|(b, _)| *b == bi) {
                        slot.1 += w * nb_scale;
                    } else {
                        accum.push((bi, w * nb_scale));
                    }
                }
            }
            accum.sort_by(|a, b| b.1.total_cmp(&a.1));
            let keep = accum.len().min(4);
            let mut row = [(0usize, 0.0f32); 4];
            let sum: f32 = accum[..keep].iter().map(|&(_, w)| w).sum();
            let inv = if sum > 1e-12 { 1.0 / sum } else { 1.0 };
            for (k, &(bi, w)) in accum[..keep].iter().enumerate() {
                row[k] = (bi, w * inv);
            }
            smoothed.push((row, keep));
        }

        let mut cols: Vec<Vec<f32>> = vec![vec![0.0; n]; nb];
        for (v, (row, c)) in smoothed.into_iter().enumerate() {
            for &(bi, w) in &row[..c] {
                if bi < nb {
                    cols[bi][v] = w;
                }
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

#[inline]
fn point_to_segment_dist(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 < 1e-12 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Exact 13-axis Akenine-Möller SAT test for triangle-cube intersection.
#[inline]
fn tri_intersects_cube(p0: Vec3, p1: Vec3, p2: Vec3, center: Vec3, half: f32) -> bool {
    let v0 = p0 - center;
    let v1 = p1 - center;
    let v2 = p2 - center;

    // 1. 3 box axes (X, Y, Z).
    let lo = v0.min(v1).min(v2);
    let hi = v0.max(v1).max(v2);
    if lo.x > half || hi.x < -half || lo.y > half || hi.y < -half || lo.z > half || hi.z < -half {
        return false;
    }

    let edges = [v1 - v0, v2 - v1, v0 - v2];

    // 2. 9 cross-product axes (box axes x triangle edges).
    for e in edges {
        let ex = e.x.abs();
        let ey = e.y.abs();
        let ez = e.z.abs();

        // X x e = (0, -e.z, e.y)
        let a0 = -e.z * v0.y + e.y * v0.z;
        let a1 = -e.z * v1.y + e.y * v1.z;
        let a2 = -e.z * v2.y + e.y * v2.z;
        let rad = half * (ez + ey);
        if a0.min(a1).min(a2) > rad || a0.max(a1).max(a2) < -rad {
            return false;
        }

        // Y x e = (e.z, 0, -e.x)
        let b0 = e.z * v0.x - e.x * v0.z;
        let b1 = e.z * v1.x - e.x * v1.z;
        let b2 = e.z * v2.x - e.x * v2.z;
        let rad = half * (ez + ex);
        if b0.min(b1).min(b2) > rad || b0.max(b1).max(b2) < -rad {
            return false;
        }

        // Z x e = (-e.y, e.x, 0)
        let c0 = -e.y * v0.x + e.x * v0.y;
        let c1 = -e.y * v1.x + e.x * v1.y;
        let c2 = -e.y * v2.x + e.x * v2.y;
        let rad = half * (ey + ex);
        if c0.min(c1).min(c2) > rad || c0.max(c1).max(c2) < -rad {
            return false;
        }
    }

    // 3. Triangle plane normal.
    let n = edges[0].cross(edges[1]);
    let d = n.dot(v0);
    let rad = half * (n.x.abs() + n.y.abs() + n.z.abs());
    d.abs() <= rad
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
        a.ik.push(IkChain { tip: 1, target: a.bones[1].tail, chain_len: 2, enabled: true, ..Default::default() });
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
        a.ik.push(IkChain { tip: 1, target, chain_len: 2, enabled: true, ..Default::default() });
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
        a.ik.push(IkChain { tip: 1, target, chain_len: 2, enabled: true, ..Default::default() });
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
        a.ik.push(IkChain { tip: 1, target: Vec3::new(0.5, 0.0, 1.9), chain_len: 1, enabled: true, ..Default::default() });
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
        a.ik.push(IkChain { tip: 1, target: Vec3::X, chain_len: 2, enabled: true, ..Default::default() });
        a.ik.push(IkChain { tip: 2, target: Vec3::Y, chain_len: 2, enabled: true, ..Default::default() });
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

    #[test]
    fn analytic_two_bone_ik_exact_target_lengths_and_pole() {
        let root = Vec3::ZERO;
        let mid = Vec3::new(0.0, 0.0, 1.0);
        let tip = Vec3::new(0.0, 0.0, 2.2);
        let l1 = root.distance(mid);
        let l2 = mid.distance(tip);

        for (target, pole) in [
            (Vec3::new(1.2, 0.0, 1.0), Some(Vec3::new(0.0, 3.0, 1.0))),
            (Vec3::new(0.3, -0.8, 1.1), Some(Vec3::new(-2.0, 0.0, 0.5))),
            (Vec3::new(0.0, 0.0, 0.8), Some(Vec3::new(0.0, -2.0, 0.4))),
        ] {
            let (nm, nt) = solve_two_bone_ik(root, mid, tip, target, pole);
            assert!(nt.distance(target) < 1e-4, "tip {nt:?} missed target {target:?}");
            assert!((root.distance(nm) - l1).abs() < 1e-5, "l1 changed");
            assert!((nm.distance(nt) - l2).abs() < 1e-5, "l2 changed");
            if let Some(p) = pole {
                // Mid joint must bend toward the pole side of the root->target axis.
                let t_dir = (target - root).normalize();
                let pole_perp = ((p - root) - t_dir * (p - root).dot(t_dir)).normalize();
                let mid_perp = (nm - root) - t_dir * (nm - root).dot(t_dir);
                assert!(mid_perp.dot(pole_perp) > 0.0, "elbow bent away from pole: {mid_perp:?} vs {pole_perp:?}");
            }
        }

        // Armature::solve_ik for 2-bone chain hits target to < 1e-4 with exact bone lengths.
        let mut a = two_bone_arm();
        let target = Vec3::new(1.1, -0.4, 0.9);
        a.ik.push(IkChain { tip: 1, target, chain_len: 2, enabled: true, ..Default::default() });
        let ends = a.endpoints(&a.solve_ik());
        assert!(ends[1].1.distance(target) < 1e-4, "armature 2-bone IK err = {}", ends[1].1.distance(target));
        assert!((ends[0].0.distance(ends[0].1) - 1.0).abs() < 1e-5);
        assert!((ends[1].0.distance(ends[1].1) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn constrained_fabrik_reaches_target_preserves_lengths_and_respects_limits() {
        // 4-bone chain: unconstrained FABRIK hits exact target (< 1e-4) and preserves all lengths (< 1e-5).
        let mut pts = vec![
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, 2.0),
            Vec3::new(0.0, 0.0, 3.0),
            Vec3::new(0.0, 0.0, 4.0),
        ];
        let target = Vec3::new(2.0, 1.0, 1.5);
        let cfg = FabrikConfig {
            max_iters: 32,
            tolerance: 1e-5,
            pole_target: Some(Vec3::new(0.0, 5.0, 2.0)),
            limits: Vec::new(),
        };
        assert!(solve_fabrik(&mut pts, target, &cfg));
        assert!(pts[4].distance(target) < 1e-4, "FABRIK tip error = {}", pts[4].distance(target));
        for i in 0..4 {
            assert!((pts[i].distance(pts[i + 1]) - 1.0).abs() < 1e-5, "bone {i} length drifted");
        }

        // Constrained FABRIK with 25-degree cone swing limit on every joint must strictly respect it.
        let mut lim_pts = vec![
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, 2.0),
            Vec3::new(0.0, 0.0, 3.0),
        ];
        let max_swing = 25.0f32.to_radians();
        let lim_cfg = FabrikConfig {
            max_iters: 24,
            tolerance: 1e-4,
            pole_target: None,
            limits: vec![Some(JointLimit::cone(max_swing)); 3],
        };
        let _ = solve_fabrik(&mut lim_pts, Vec3::new(2.5, 0.0, -1.0), &lim_cfg);
        let mut prev_dir = Vec3::Z;
        for i in 0..3 {
            assert!((lim_pts[i].distance(lim_pts[i + 1]) - 1.0).abs() < 1e-5);
            let dir = (lim_pts[i + 1] - lim_pts[i]).normalize();
            let angle = prev_dir.dot(dir).clamp(-1.0, 1.0).acos();
            assert!(angle <= max_swing + 1e-4, "joint {i} exceeded cone limit: {angle} > {max_swing}");
            prev_dir = dir;
        }

        // Hinge limit around Y axis keeps every bone strictly in the XZ plane (y == 0).
        let mut hinge_pts = vec![
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, 2.0),
            Vec3::new(0.0, 0.0, 3.0),
        ];
        let hinge_cfg = FabrikConfig {
            max_iters: 24,
            tolerance: 1e-4,
            pole_target: None,
            limits: vec![Some(JointLimit::hinge(Vec3::Y, -0.8, 0.8)); 3],
        };
        let _ = solve_fabrik(&mut hinge_pts, Vec3::new(1.5, 2.0, 1.5), &hinge_cfg);
        for p in &hinge_pts {
            assert!(p.y.abs() < 1e-4, "hinge chain left XZ plane: {p:?}");
        }

        // Armature::solve_ik with 4-bone chain uses FABRIK and hits target accurately.
        let mut arm4 = Armature { bones: Vec::new(), ik: Vec::new() };
        for i in 0..4 {
            let parent = if i == 0 { None } else { Some(i - 1) };
            let mut b = Bone::new(format!("B{i}"), Vec3::new(0.0, 0.0, i as f32), Vec3::new(0.0, 0.0, (i + 1) as f32));
            b.parent = parent;
            arm4.bones.push(b);
        }
        arm4.ik.push(IkChain { tip: 3, target: Vec3::new(1.8, -0.7, 2.0), chain_len: 4, enabled: true, ..Default::default() });
        let ends = arm4.endpoints(&arm4.solve_ik());
        assert!(ends[3].1.distance(Vec3::new(1.8, -0.7, 2.0)) < 1e-4, "4-bone FABRIK err = {}", ends[3].1.distance(Vec3::new(1.8, -0.7, 2.0)));
        for (h, t) in ends {
            assert!((h.distance(t) - 1.0).abs() < 1e-5, "4-bone length drift");
        }
    }

    /// Build a closed, watertight U-shaped parallel-prongs (two-finger / two-leg) mesh
    /// with a narrow air gap between left prong (`x in [-0.30, -0.05]`) and right prong (`x in [0.05, 0.30]`),
    /// joined only by a bottom bridge (`z in [0.0, 0.20]`).
    fn u_fork_mesh() -> Mesh {
        // Construct a single watertight U-shape by stacking subdivided boxes / extruded U-profile:
        // Profile in XZ plane (12 vertices around the outer & inner perimeter of the U), extruded in Y in [-0.1, 0.1].
        let profile = [
            (-0.30f32, 0.00f32),
            (0.30, 0.00),
            (0.30, 0.40),
            (0.30, 0.70),
            (0.30, 1.00),
            (0.05, 1.00),
            (0.05, 0.70),
            (0.05, 0.40),
            (0.05, 0.20),
            (-0.05, 0.20),
            (-0.05, 0.40),
            (-0.05, 0.70),
            (-0.05, 1.00),
            (-0.30, 1.00),
            (-0.30, 0.70),
            (-0.30, 0.40),
        ];
        // Build 3 solid closed boxes merged cleanly? Even simpler: assemble 3 axis-aligned subdivided boxes
        // (left prong, right prong, bottom bridge) with open shared seam? Better: build exact triangulated
        // front/back caps + side walls of the U profile (100% closed watertight single shell!).
        let m = profile.len();
        let mut verts = Vec::with_capacity(m * 2);
        for &(x, z) in &profile {
            verts.push(Vec3::new(x, -0.10, z)); // front: 0..m
        }
        for &(x, z) in &profile {
            verts.push(Vec3::new(x, 0.10, z)); // back: m..2m
        }
        let mut faces: Vec<Vec<u32>> = Vec::new();
        // Side walls around perimeter.
        for i in 0..m {
            let j = (i + 1) % m;
            faces.push(vec![i as u32, j as u32, (m + j) as u32, (m + i) as u32]);
        }
        // Decompose U-profile into 7 convex quads (front & back caps):
        // Base bridge: (0, 1, 8, 9) -> wait: (0,1) is z=0, (8,9) is z=0.2; add (0,1,2,15) splits cleanly:
        // Actually use explicit triangles covering base, right prong (3 segments), left prong (3 segments):
        let quads: [[usize; 4]; 7] = [
            // Base bridge (-0.30..0.30, z=0..0.20) + lower transition to z=0.40 on left/right:
            [0, 1, 8, 9],   // base center-ish? Wait: x=0.30 at z=0 is idx 1, x=0.05 at z=0.20 is idx 8.
            // Let's cover the exact U polygon cleanly with non-overlapping triangles:
            // Right prong: (8, 2, 3, 7)? No, idx 2 is (0.30, 0.40), idx 7 is (0.05, 0.40).
            [1, 2, 7, 8],   // right lower (z=0..0.40)
            [2, 3, 6, 7],   // right mid (z=0.40..0.70)
            [3, 4, 5, 6],   // right top (z=0.70..1.00)
            [0, 9, 10, 15], // left lower (z=0..0.40)
            [15, 10, 11, 14], // left mid (z=0.40..0.70)
            [14, 11, 12, 13], // left top (z=0.70..1.00)
        ];
        for q in quads {
            // Front cap (-Y normal)
            faces.push(vec![q[0] as u32, q[3] as u32, q[2] as u32, q[1] as u32]);
            // Back cap (+Y normal)
            faces.push(vec![
                (m + q[0]) as u32,
                (m + q[1]) as u32,
                (m + q[2]) as u32,
                (m + q[3]) as u32,
            ]);
        }
        Mesh::new(verts, faces)
    }

    #[test]
    fn geodesic_voxel_skinning_eliminates_cross_talk_across_air_gap() {
        let mesh = u_fork_mesh();
        let mut arm = Armature { bones: Vec::new(), ik: Vec::new() };
        arm.bones.push(Bone::new(
            "LeftFinger",
            Vec3::new(-0.175, 0.0, 0.25),
            Vec3::new(-0.175, 0.0, 0.95),
        ));
        arm.bones.push(Bone::new(
            "RightFinger",
            Vec3::new(0.175, 0.0, 0.25),
            Vec3::new(0.175, 0.0, 0.95),
        ));

        let skin = Skin::automatic_geodesic(&mesh, &arm, 48);
        let w_left = &skin.weights["LeftFinger"];
        let w_right = &skin.weights["RightFinger"];
        assert_eq!(w_left.len(), mesh.verts.len());
        assert_eq!(w_right.len(), mesh.verts.len());

        // Every vertex row must be finite and sum to 1.0.
        for v in 0..mesh.verts.len() {
            let sum = w_left[v] + w_right[v];
            assert!(sum.is_finite() && (sum - 1.0).abs() < 1e-5, "row {v} sum = {sum}");
        }

        // Upper left prong vertices (including inner edge adjacent to the 0.10 air gap!)
        // must have > 0.95 weight on LeftFinger, and upper right prong > 0.95 on RightFinger.
        let mut checked_left = 0;
        let mut checked_right = 0;
        for (v, &p) in mesh.verts.iter().enumerate() {
            if p.z >= 0.65 {
                if p.x < 0.0 {
                    assert!(
                        w_left[v] > 0.95,
                        "left prong vertex {v} ({p:?}) bled across air gap: L={}, R={}",
                        w_left[v],
                        w_right[v]
                    );
                    checked_left += 1;
                } else {
                    assert!(
                        w_right[v] > 0.95,
                        "right prong vertex {v} ({p:?}) bled across air gap: L={}, R={}",
                        w_left[v],
                        w_right[v]
                    );
                    checked_right += 1;
                }
            }
        }
        assert!(checked_left >= 8 && checked_right >= 8);
    }
}

#[cfg(test)]
mod bone_shape_tests {
    use super::*;

    fn arm_along_z() -> Armature {
        let mut a = Armature { bones: vec![Bone::new("Root", Vec3::ZERO, Vec3::new(0.0, 0.0, 2.0))], ik: Vec::new() };
        a.bones[0].shape = BoneShape::Circle;
        a
    }

    #[test]
    fn stick_shape_is_the_bone_line() {
        let mut a = arm_along_z();
        a.bones[0].shape = BoneShape::Stick;
        let segs = a.shape_segments();
        let ends = a.solved_endpoints();
        assert_eq!(segs[0].len(), 1);
        assert!(segs[0][0].0.distance(ends[0].0) < 1e-5 && segs[0][0].1.distance(ends[0].1) < 1e-5);
    }

    #[test]
    fn circle_goes_around_the_bone_at_its_head_and_scales_with_it() {
        let a = arm_along_z();
        for (p, q) in &a.shape_segments()[0] {
            for v in [p, q] {
                // Radius 0.5 × bone length (2) = 1, in the plane across the bone.
                assert!((v.truncate().length() - 1.0).abs() < 1e-4, "{v}");
                assert!(v.z.abs() < 1e-4, "{v}");
            }
        }
    }

    #[test]
    fn shapes_follow_the_pose() {
        let mut a = arm_along_z();
        a.bones[0].loc = Vec3::new(3.0, 0.0, 0.0);
        let segs = a.shape_segments();
        let centre = segs[0].iter().fold(Vec3::ZERO, |acc, (p, _)| acc + *p) / segs[0].len() as f32;
        assert!(centre.distance(Vec3::new(3.0, 0.0, 0.0)) < 1e-3, "{centre}");
    }

    #[test]
    fn size_scales_the_shape() {
        let mut a = arm_along_z();
        a.bones[0].shape_size = 2.0;
        let r = a.shape_segments()[0][0].0.truncate().length();
        assert!((r - 2.0).abs() < 1e-4, "{r}");
    }

    #[test]
    fn every_shape_has_lines() {
        for s in BoneShape::ALL {
            assert!(!s.segments(1.0).is_empty(), "{s:?}");
        }
    }

    #[test]
    fn old_bones_without_a_shape_still_load() {
        let json = r#"{"name":"B","head":[0,0,0],"tail":[0,0,1]}"#;
        let b: Bone = serde_json::from_str(json).unwrap();
        assert_eq!(b.shape, BoneShape::Stick);
        assert_eq!(b.shape_size, 1.0);
        let back: Bone = serde_json::from_str(&serde_json::to_string(&Bone { shape: BoneShape::Box, shape_size: 1.5, shape_color: Some([1.0, 0.0, 0.0]), ..b }).unwrap()).unwrap();
        assert_eq!((back.shape, back.shape_size, back.shape_color), (BoneShape::Box, 1.5, Some([1.0, 0.0, 0.0])));
    }
}
