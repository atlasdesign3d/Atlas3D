//! Quick character animation: hand sliders, built-in poses, custom pose
//! sliders, a walk/run generator and facial mixes from shape keys.
//!
//! Everything works on a *humanoid* found by bone names (`Humanoid::detect`),
//! so imported rigs (Mixamo-style, Rigify-style, `Hand.L`, `LeftHandIndex1`…)
//! work as well as the standard skeleton made by `human_armature`.
//! Poses are written as world-space rotations, so they do not depend on how
//! the bones' own axes were built. Scene is Z-up, the standard skeleton
//! faces −Y (like Blender) and its left side is +X.

use crate::anim::Interp;
use crate::rig::{Armature, ShapeKeyData};
use crate::scene::Object;
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ---------------------------------------------------------------- data kept in the scene

/// A user slider: blends from the rest pose (0) to a captured pose (1).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PoseSlider {
    pub name: String,
    /// Bone name -> [location, rotation, scale] at value 1.
    #[serde(default)]
    pub bones: BTreeMap<String, [Vec3; 3]>,
    /// Shape key name -> value at 1.
    #[serde(default)]
    pub shapes: BTreeMap<String, f32>,
    #[serde(default)]
    pub value: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QuickRig {
    #[serde(default)]
    pub sliders: Vec<PoseSlider>,
    /// F-curve paths written by the walk generator (so they can be removed alone).
    #[serde(default)]
    pub walk_paths: Vec<String>,
}

impl PoseSlider {
    /// Capture the bones that differ from rest (or only `only`) and the
    /// shape keys that are not zero.
    pub fn capture(name: &str, arm: &Armature, shapes: Option<&ShapeKeyData>, only: Option<&[usize]>) -> Option<Self> {
        let mut bones = BTreeMap::new();
        for (i, b) in arm.bones.iter().enumerate() {
            let chosen = match only {
                Some(list) => list.contains(&i),
                None => b.loc != Vec3::ZERO || b.rot != Vec3::ZERO || b.scale != Vec3::ONE,
            };
            if chosen {
                bones.insert(b.name.clone(), [b.loc, b.rot, b.scale]);
            }
        }
        let shapes: BTreeMap<String, f32> = shapes
            .map(|s| s.keys.iter().filter(|k| k.value.abs() > 1e-4).map(|k| (k.name.clone(), k.value)).collect())
            .unwrap_or_default();
        let name = name.trim();
        (!name.is_empty() && !(bones.is_empty() && shapes.is_empty()))
            .then(|| Self { name: name.into(), bones, shapes, value: 0.0 })
    }

    /// Drive the bones and shape keys to `value` (0 = rest, 1 = captured).
    pub fn apply(&self, arm: Option<&mut Armature>, shapes: Option<&mut ShapeKeyData>, value: f32) {
        if let Some(arm) = arm {
            for (name, [l, r, s]) in &self.bones {
                if let Some(b) = arm.bones.iter_mut().find(|b| &b.name == name) {
                    b.loc = *l * value;
                    b.rot = *r * value;
                    b.scale = Vec3::ONE.lerp(*s, value);
                }
            }
        }
        if let Some(sh) = shapes {
            for (name, v) in &self.shapes {
                if let Some(k) = sh.keys.iter_mut().find(|k| &k.name == name) {
                    k.value = *v * value;
                }
            }
        }
    }
}

// ---------------------------------------------------------------- humanoid detection

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Hips,
    Spine,
    Thigh,
    Shin,
    Foot,
    UpperArm,
    ForeArm,
    Hand,
    Finger(usize),
    Other,
}

/// Left = 0, right = 1.
fn side_of(name: &str, head_x: f32) -> usize {
    let low = name.to_lowercase();
    if low.contains("left") {
        return 0;
    }
    if low.contains("right") {
        return 1;
    }
    for t in low.split(|c: char| !c.is_alphanumeric()) {
        match t {
            "l" => return 0,
            "r" => return 1,
            _ => {}
        }
    }
    // Names like "HandL" / "ThumbR".
    let letters: Vec<char> = name.chars().collect();
    if let Some(&last) = letters.last() {
        let before_lower = letters.len() > 1 && letters[letters.len() - 2].is_lowercase();
        if before_lower && last == 'L' {
            return 0;
        }
        if before_lower && last == 'R' {
            return 1;
        }
    }
    usize::from(head_x < 0.0)
}

fn finger_of(low: &str) -> Option<usize> {
    [("thumb", 0), ("index", 1), ("middle", 2), ("ring", 3), ("pinky", 4), ("pinkie", 4), ("little", 4)]
        .iter()
        .find(|(t, _)| low.contains(t))
        .map(|(_, f)| *f)
}

fn classify(name: &str, under_hand: bool) -> Role {
    let low = name.to_lowercase();
    if let Some(f) = finger_of(&low) {
        if under_hand || low.contains("hand") || low.contains("finger") {
            return Role::Finger(f);
        }
    }
    if low.contains("forearm") || low.contains("lowerarm") || low.contains("lower_arm") || low.contains("lowarm") {
        Role::ForeArm
    } else if low.contains("upperarm") || low.contains("upper_arm") || low.contains("uparm") {
        Role::UpperArm
    } else if low.contains("upleg") || low.contains("upperleg") || low.contains("upper_leg") || low.contains("thigh") {
        Role::Thigh
    } else if low.contains("calf") || low.contains("shin") || low.contains("lowerleg") || low.contains("lower_leg") || low.contains("lowleg") {
        Role::Shin
    } else if low.contains("foot") {
        Role::Foot
    } else if low.contains("hand") {
        Role::Hand
    } else if low.contains("hips") || low.contains("pelvis") {
        Role::Hips
    } else if low.contains("spine") || low.contains("chest") {
        Role::Spine
    } else {
        Role::Other
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FingerBone {
    pub bone: usize,
    /// 0 thumb, 1 index, 2 middle, 3 ring, 4 pinky.
    pub finger: usize,
    /// 0 = base segment.
    pub seg: usize,
    pub side: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Humanoid {
    pub hips: Option<usize>,
    pub spine: Vec<usize>,
    pub thigh: [Option<usize>; 2],
    pub shin: [Option<usize>; 2],
    pub foot: [Option<usize>; 2],
    pub upper_arm: [Option<usize>; 2],
    pub fore_arm: [Option<usize>; 2],
    pub hand: [Option<usize>; 2],
    pub fingers: Vec<FingerBone>,
    /// Horizontal direction the character faces.
    pub forward: Vec3,
}

fn depth(arm: &Armature, mut i: usize) -> usize {
    let mut d = 0;
    while let Some(p) = arm.bones[i].parent {
        i = p;
        d += 1;
        if d > 256 {
            break;
        }
    }
    d
}

impl Humanoid {
    pub fn detect(arm: &Armature) -> Self {
        let n = arm.bones.len();
        // Pass 1: roles without fingers, so fingers can look for a hand ancestor.
        let mut roles: Vec<Role> = arm.bones.iter().map(|b| classify(&b.name, false)).collect();
        let hand_roles: Vec<bool> = roles.iter().map(|r| *r == Role::Hand).collect();
        #[allow(clippy::needless_range_loop)]
        for i in 0..n {
            let mut cur = arm.bones[i].parent;
            let mut under = false;
            let mut guard = 0;
            while let Some(p) = cur {
                if hand_roles[p] {
                    under = true;
                    break;
                }
                cur = arm.bones[p].parent;
                guard += 1;
                if guard > 256 {
                    break;
                }
            }
            if under {
                roles[i] = classify(&arm.bones[i].name, true);
            }
        }
        let mut h = Humanoid { forward: -Vec3::Y, ..Default::default() };
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| depth(arm, i));
        for &i in &order {
            let b = &arm.bones[i];
            let s = side_of(&b.name, b.head.x);
            let slot = |a: &mut [Option<usize>; 2]| {
                // Keep the first (closest to the root) bone of each role.
                if a[s].is_none() {
                    a[s] = Some(i);
                }
            };
            match roles[i] {
                Role::Hips => {
                    if h.hips.is_none() {
                        h.hips = Some(i);
                    }
                }
                Role::Spine => h.spine.push(i),
                Role::Thigh => slot(&mut h.thigh),
                Role::Shin => slot(&mut h.shin),
                Role::Foot => slot(&mut h.foot),
                Role::UpperArm => slot(&mut h.upper_arm),
                Role::ForeArm => slot(&mut h.fore_arm),
                Role::Hand => slot(&mut h.hand),
                Role::Finger(f) => {
                    let mut seg = 0;
                    let mut cur = b.parent;
                    while let Some(p) = cur {
                        if roles[p] == Role::Finger(f) {
                            seg += 1;
                            cur = arm.bones[p].parent;
                        } else {
                            break;
                        }
                    }
                    h.fingers.push(FingerBone { bone: i, finger: f, seg, side: s });
                }
                Role::Other => {}
            }
        }
        h.spine.sort_by(|a, b| arm.bones[*a].head.z.total_cmp(&arm.bones[*b].head.z));
        // Facing: where the feet point.
        let mut f = Vec3::ZERO;
        for foot in h.foot.iter().flatten() {
            let d = arm.bones[*foot].tail - arm.bones[*foot].head;
            let flat = Vec3::new(d.x, d.y, 0.0);
            if flat.length() > 0.04 && flat.length() > d.z.abs() * 0.5 {
                f += flat.normalize();
            }
        }
        if f.length() > 0.3 {
            h.forward = f.normalize();
        }
        h
    }

    pub fn has_legs(&self) -> bool {
        self.thigh.iter().any(Option::is_some)
    }

    pub fn has_hand(&self, side: usize) -> bool {
        self.fingers.iter().any(|f| f.side == side)
    }

    /// The axis a hanging limb swings about so that positive = forward.
    fn swing_axis(&self) -> Vec3 {
        (-Vec3::Z).cross(self.forward).normalize_or(Vec3::X)
    }
}

// ---------------------------------------------------------------- world-space posing

fn rot3(m: &Mat4) -> Quat {
    m.to_scale_rotation_translation().1
}

/// Frame the pose rotation of bone `i` is expressed in (parent pose + rest).
fn frame(arm: &Armature, i: usize, globals: &[Mat4]) -> Quat {
    let gp = arm.bones[i].parent.map_or(Mat4::IDENTITY, |p| globals[p]);
    rot3(&(gp * arm.rest_local(i)))
}

/// Bone-local rest direction -> world, given the parents' current pose.
fn to_now(arm: &Armature, i: usize, globals: &[Mat4], v_rest: Vec3) -> Vec3 {
    let ri = rot3(&arm.rest_global(i));
    frame(arm, i, globals) * (ri.inverse() * v_rest)
}

/// Rotate bone `i` by `world_rot` (about its head), keeping its parents' pose.
fn pose_world(arm: &mut Armature, i: usize, world_rot: Quat) {
    let g = arm.pose_globals();
    let fr = frame(arm, i, &g);
    arm.bones[i].set_quat(fr.inverse() * world_rot * fr);
}

fn rot_about(axis: Vec3, deg: f32) -> Quat {
    if axis.length_squared() < 1e-9 {
        return Quat::IDENTITY;
    }
    Quat::from_axis_angle(axis.normalize(), deg.to_radians())
}

fn parents_first(arm: &Armature, mut list: Vec<usize>) -> Vec<usize> {
    list.sort_by_key(|&i| depth(arm, i));
    list
}

// ---------------------------------------------------------------- hand sliders

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HandPose {
    /// Curl all fingers (0 open … 1 closed).
    pub close: f32,
    /// Fan the fingers apart.
    pub spread: f32,
    /// Closed fingers with the thumb wrapped over them.
    pub fist: f32,
    /// Natural half-curled resting hand.
    pub relax: f32,
    /// Stretched, spread open hand.
    pub open: f32,
    /// Extra curl per finger: thumb, index, middle, ring, pinky.
    pub fingers: [f32; 5],
}

impl Default for HandPose {
    fn default() -> Self {
        Self { close: 0.0, spread: 0.0, fist: 0.0, relax: 0.0, open: 0.0, fingers: [0.0; 5] }
    }
}

const RELAX: [f32; 5] = [0.15, 0.25, 0.3, 0.4, 0.5];
const MAX_CURL: [[f32; 3]; 5] = [[25.0, 40.0, 55.0], [85.0, 100.0, 65.0], [85.0, 100.0, 65.0], [85.0, 100.0, 65.0], [85.0, 100.0, 65.0]];
const SPREAD: [f32; 5] = [25.0, 12.0, 0.0, 10.0, 20.0];

impl HandPose {
    pub fn curl(&self, finger: usize) -> f32 {
        let thumb = if finger == 0 { 0.6 } else { 1.0 };
        ((self.close + self.fist) * thumb + self.relax * RELAX[finger] - 0.15 * self.open + self.fingers[finger]).clamp(-0.3, 1.0)
    }

    pub fn spread_amount(&self) -> f32 {
        (self.spread + 0.5 * self.open - 0.3 * self.fist).clamp(-1.0, 1.0)
    }

    pub fn is_rest(&self) -> bool {
        *self == Self::default()
    }
}

/// Pose the fingers of one side (0 = left, 1 = right) from the sliders.
pub fn apply_hand(arm: &mut Armature, hm: &Humanoid, side: usize, p: &HandPose) {
    let mut bones: Vec<FingerBone> = hm.fingers.iter().copied().filter(|f| f.side == side).collect();
    bones.sort_by_key(|f| depth(arm, f.bone));
    // Lateral reference: the middle finger's base (or the mean of the bases).
    let bases: Vec<(usize, Vec3)> = bones.iter().filter(|f| f.seg == 0).map(|f| (f.finger, arm.bones[f.bone].head)).collect();
    let mid = bases.iter().find(|(f, _)| *f == 2).map(|(_, h)| *h).or_else(|| {
        (!bases.is_empty()).then(|| bases.iter().map(|(_, h)| *h).sum::<Vec3>() / bases.len() as f32)
    });
    let sign_x = if side == 0 { 1.0 } else { -1.0 };
    for fb in &bones {
        arm.bones[fb.bone].clear_pose();
    }
    let mut globals = arm.pose_globals();
    for fb in bones {
        if fb.seg >= 3 {
            continue;
        }
        let b = &arm.bones[fb.bone];
        let d_rest = b.dir();
        // Palm normal: down for a flat hand, toward the body for a hanging one.
        let n_rest = if d_rest.z.abs() < 0.7 { -Vec3::Z } else { Vec3::X * -sign_x };
        let fr = frame(arm, fb.bone, &globals);
        let ri_inv = rot3(&arm.rest_global(fb.bone)).inverse();
        let d = fr * (ri_inv * d_rest);
        let n = fr * (ri_inv * n_rest);
        let mut q = Quat::IDENTITY;
        if fb.seg == 0 {
            let lateral = n.cross(d);
            let off = mid.map_or(0.0, |m| (b.head - m).dot(lateral));
            let s = if off.abs() < 1e-4 { 0.0 } else { off.signum() };
            q = rot_about(n, SPREAD[fb.finger] * p.spread_amount() * s);
        }
        let curl = p.curl(fb.finger) * MAX_CURL[fb.finger][fb.seg];
        q = rot_about(d.cross(n), curl) * q;
        if q != Quat::IDENTITY {
            arm.bones[fb.bone].set_quat(fr.inverse() * q * fr);
            let gp = arm.bones[fb.bone].parent.map_or(Mat4::IDENTITY, |parent| globals[parent]);
            globals[fb.bone] = gp * arm.pose_local(fb.bone);
        }
    }
}

// ---------------------------------------------------------------- built-in poses

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinPose {
    Rest,
    ArmsDown,
    ArmsUp,
    Sit,
}

impl BuiltinPose {
    pub const ALL: [BuiltinPose; 4] = [Self::Rest, Self::ArmsDown, Self::ArmsUp, Self::Sit];

    pub fn name(self) -> &'static str {
        match self {
            Self::Rest => "Rest Pose",
            Self::ArmsDown => "Arms Down",
            Self::ArmsUp => "Arms Up",
            Self::Sit => "Sitting",
        }
    }

    /// Pose the humanoid's body (fingers are left alone). Returns how many
    /// bones were posed.
    pub fn apply(self, arm: &mut Armature, hm: &Humanoid) -> usize {
        let driven = |hm: &Humanoid| -> Vec<usize> {
            let mut v: Vec<usize> = hm.hips.into_iter().chain(hm.spine.iter().copied()).collect();
            for s in 0..2 {
                v.extend([hm.thigh[s], hm.shin[s], hm.foot[s], hm.upper_arm[s], hm.fore_arm[s], hm.hand[s]].into_iter().flatten());
            }
            v
        };
        let list = parents_first(arm, driven(hm));
        for &i in &list {
            arm.bones[i].clear_pose();
        }
        if self == Self::Rest {
            return list.len();
        }
        let axis = hm.swing_axis();
        let mut n = 0;
        for s in 0..2 {
            let sx = if s == 0 { 1.0 } else { -1.0 };
            if let Some(a) = hm.upper_arm[s] {
                let g = arm.pose_globals();
                let d = to_now(arm, a, &g, arm.bones[a].dir());
                let target = match self {
                    Self::ArmsDown => -Vec3::Z,
                    Self::ArmsUp => Vec3::new(sx * 0.35, 0.0, 1.0).normalize(),
                    _ => -Vec3::Z,
                };
                pose_world(arm, a, Quat::from_rotation_arc(d.normalize_or(Vec3::X), target));
                n += 1;
            }
            if self == Self::Sit {
                if let Some(t) = hm.thigh[s] {
                    pose_world(arm, t, rot_about(axis, 90.0));
                    n += 1;
                }
                if let Some(k) = hm.shin[s] {
                    pose_world(arm, k, rot_about(axis, -90.0));
                    n += 1;
                }
                if let Some(f) = hm.foot[s] {
                    pose_world(arm, f, rot_about(axis, 0.0));
                }
            }
        }
        n
    }
}

// ---------------------------------------------------------------- walk / run generator

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WalkParams {
    pub run: bool,
    /// Steps per second (one step = one foot).
    pub speed: f32,
    /// Leg swing in degrees (stride length).
    pub stride: f32,
    /// Hip up/down bounce, in scene units.
    pub bounce: f32,
    /// Arm swing in degrees.
    pub arm_swing: f32,
    /// Also move the hips forward (otherwise the walk is in place).
    pub travel: bool,
    pub start: i32,
    pub end: i32,
    pub fps: u32,
}

impl WalkParams {
    pub fn walk(start: i32, end: i32, fps: u32) -> Self {
        Self { run: false, speed: 2.0, stride: 28.0, bounce: 0.03, arm_swing: 25.0, travel: false, start, end, fps }
    }

    pub fn run(start: i32, end: i32, fps: u32) -> Self {
        Self { run: true, speed: 3.4, stride: 45.0, bounce: 0.07, arm_swing: 50.0, travel: false, start, end, fps }
    }

    /// Frames per full cycle (two steps).
    pub fn cycle_frames(&self) -> f32 {
        (self.fps.max(1) as f32 * 2.0 / self.speed.max(0.2)).max(8.0)
    }
}

/// Pose of every driven bone at `phase` (radians, 0..2π per cycle).
fn walk_pose(arm: &mut Armature, hm: &Humanoid, order: &[usize], p: &WalkParams, phase: f32, forward_dist: f32) {
    let axis = hm.swing_axis();
    let run = if p.run { 1.0 } else { 0.0 };
    let yaw = 0.22 * p.stride * phase.sin();
    let lean = -(3.0 + 6.0 * run); // negative = forward
    let nspine = hm.spine.len().max(1) as f32;
    let mut globals = arm.pose_globals();
    let set_world = |arm: &mut Armature, globals: &mut [Mat4], i: usize, world_rot: Quat| {
        let fr = frame(arm, i, globals);
        arm.bones[i].set_quat(fr.inverse() * world_rot * fr);
        let gp = arm.bones[i].parent.map_or(Mat4::IDENTITY, |parent| globals[parent]);
        globals[i] = gp * arm.pose_local(i);
    };
    for &i in order {
        // Which role is this bone? (first match wins)
        if Some(i) == hm.hips {
            let fr = frame(arm, i, &globals);
            let up = p.bounce * (2.0 * phase).cos();
            let fwd = if p.travel { hm.forward * forward_dist } else { Vec3::ZERO };
            arm.bones[i].loc = fr.inverse() * (Vec3::Z * up + fwd);
            set_world(arm, &mut globals, i, rot_about(Vec3::Z, yaw) * rot_about(axis, lean * 0.4));
            continue;
        }
        if hm.spine.contains(&i) {
            set_world(arm, &mut globals, i, rot_about(Vec3::Z, -0.8 * yaw / nspine) * rot_about(axis, lean * 0.6 / nspine));
            continue;
        }
        for s in 0..2 {
            // Left leg uses +sin, right leg -sin; arms are opposite to the same-side leg.
            let leg = if s == 0 { phase.sin() } else { -phase.sin() };
            let leg_vel = if s == 0 { phase.cos() } else { -phase.cos() };
            let thigh = p.stride * leg;
            let knee = -p.stride * (1.0 + 0.6 * run) * 1.3 * leg_vel.max(0.0).powf(1.5) - p.stride * 0.15;
            if hm.thigh[s] == Some(i) {
                set_world(arm, &mut globals, i, rot_about(axis, thigh));
            } else if hm.shin[s] == Some(i) {
                set_world(arm, &mut globals, i, rot_about(axis, knee.min(0.0)));
            } else if hm.foot[s] == Some(i) {
                set_world(arm, &mut globals, i, rot_about(axis, -(thigh + knee.min(0.0)) * 0.6));
            } else if hm.upper_arm[s] == Some(i) {
                let d = to_now(arm, i, &globals, arm.bones[i].dir()).normalize_or(-Vec3::Z);
                let drop = Quat::from_rotation_arc(d, -Vec3::Z);
                set_world(arm, &mut globals, i, rot_about(axis, -p.arm_swing * leg) * drop);
            } else if hm.fore_arm[s] == Some(i) {
                let fwd_swing = (-leg).max(0.0);
                let bend = 12.0 + 55.0 * run + 0.5 * p.arm_swing * fwd_swing;
                let d = to_now(arm, i, &globals, arm.bones[i].dir()).normalize_or(-Vec3::Z);
                let drop = Quat::from_rotation_arc(d, -Vec3::Z);
                set_world(arm, &mut globals, i, rot_about(axis, bend) * drop);
            }
        }
    }
}

/// Remove the keys written by an earlier `generate_walk`.
pub fn clear_walk(obj: &mut Object) -> usize {
    let paths = std::mem::take(&mut obj.quick.walk_paths);
    let mut n = 0;
    for p in &paths {
        n += usize::from(obj.action.curves.remove(p).is_some());
    }
    n
}

/// Write walk/run keys on the armature object's action. Returns the number
/// of keyed bones, or `None` if the rig has no legs.
pub fn generate_walk(obj: &mut Object, p: &WalkParams) -> Option<usize> {
    let hm = Humanoid::detect(obj.armature()?);
    if !hm.has_legs() {
        return None;
    }
    clear_walk(obj);
    let mut arm = obj.armature()?.clone();
    let mut driven: Vec<usize> = hm.hips.into_iter().chain(hm.spine.iter().copied()).collect();
    for s in 0..2 {
        driven.extend([hm.thigh[s], hm.shin[s], hm.foot[s], hm.upper_arm[s], hm.fore_arm[s]].into_iter().flatten());
    }
    for &i in &driven {
        arm.bones[i].clear_pose();
    }
    let order = parents_first(&arm, driven.clone());
    let cycle = p.cycle_frames();
    let end = (p.end as f32).max(p.start as f32 + cycle);
    let step = cycle / 8.0;
    // Forward travel: feet cover about two thigh swings per cycle.
    let leg_len = hm.thigh[0].zip(hm.shin[0]).map_or(0.9, |(t, k)| arm.bones[t].len() + arm.bones[k].len());
    let per_frame = 2.0 * leg_len * (p.stride.to_radians() * (1.0 + 0.3 * f32::from(p.run))).sin() / cycle;
    let mut frames: Vec<f32> = Vec::new();
    let mut k = 0;
    loop {
        let f = (p.start as f32 + k as f32 * step).round();
        if f >= end {
            break;
        }
        if frames.last() != Some(&f) {
            frames.push(f);
        }
        k += 1;
    }
    frames.push(end.round());
    let mut paths: Vec<String> = Vec::with_capacity(driven.len() * 3 + 3);
    let mut path_set = std::collections::HashSet::with_capacity(driven.len() * 3 + 3);
    let mut keyed = std::collections::BTreeSet::new();
    // Pre-format curve path strings once per driven bone instead of per frame.
    let bone_paths: Vec<(usize, [String; 3], Option<[String; 3]>)> = driven
        .iter()
        .map(|&i| {
            let rot = [
                format!("bone.{i}.rotation.0"),
                format!("bone.{i}.rotation.1"),
                format!("bone.{i}.rotation.2"),
            ];
            let loc = (Some(i) == hm.hips).then(|| {
                [
                    format!("bone.{i}.location.0"),
                    format!("bone.{i}.location.1"),
                    format!("bone.{i}.location.2"),
                ]
            });
            (i, rot, loc)
        })
        .collect();
    for &f in &frames {
        let t = f - p.start as f32;
        walk_pose(&mut arm, &hm, &order, p, std::f32::consts::TAU * t / cycle, per_frame * t);
        for (i, rot_p, loc_p) in &bone_paths {
            let b = &arm.bones[*i];
            for a in 0..3 {
                let path = &rot_p[a];
                if let Some(curve) = obj.action.curves.get_mut(path) {
                    curve.insert(f, b.rot[a], Interp::Bezier);
                } else {
                    let mut c = crate::anim::FCurve::default();
                    c.insert(f, b.rot[a], Interp::Bezier);
                    obj.action.curves.insert(path.clone(), c);
                }
                if path_set.insert(path.as_str()) {
                    paths.push(path.clone());
                }
            }
            if let Some(loc_p) = loc_p {
                for a in 0..3 {
                    let path = &loc_p[a];
                    if let Some(curve) = obj.action.curves.get_mut(path) {
                        curve.insert(f, b.loc[a], Interp::Bezier);
                    } else {
                        let mut c = crate::anim::FCurve::default();
                        c.insert(f, b.loc[a], Interp::Bezier);
                        obj.action.curves.insert(path.clone(), c);
                    }
                    if path_set.insert(path.as_str()) {
                        paths.push(path.clone());
                    }
                }
            }
            keyed.insert(*i);
        }
    }
    obj.quick.walk_paths = paths;
    Some(keyed.len())
}

// ---------------------------------------------------------------- standard human skeleton

/// A standard humanoid skeleton ~1.8 units tall, T-pose, facing −Y, with a
/// left side at +X and five-finger hands.
/// Size of the default four-legged skeleton (width, length nose-to-tail
/// tip, height to the top of the head), in metres: a medium dog.
pub const QUADRUPED_SIZE: Vec3 = Vec3::new(0.3, 1.5, 0.9);

/// A four-legged animal skeleton (dog, cat, horse, lion…) facing −Y like
/// the human one: root, spine, neck, head, jaw, ears, tail, four legs with
/// IK on each paw, and rig-control shapes already set. `size` stretches it
/// to the animal (see [`QUADRUPED_SIZE`]).
pub fn quadruped_armature(size: Vec3) -> Armature {
    use crate::rig::{BoneShape, IkChain};
    let k = size / QUADRUPED_SIZE;
    let v = |x: f32, y: f32, z: f32| Vec3::new(x * k.x, y * k.y, z * k.z);
    let mut a = Armature { bones: Vec::new(), ik: Vec::new() };
    let add = |a: &mut Armature, name: &str, h: Vec3, t: Vec3, parent: Option<usize>| {
        let i = a.add_bone(h, t, parent);
        a.bones[i].name = name.to_string();
        i
    };
    let shape = |a: &mut Armature, i: usize, s: BoneShape, size: f32, color: Option<[f32; 3]>| {
        a.bones[i].shape = s;
        a.bones[i].shape_size = size;
        a.bones[i].shape_color = color;
    };
    let gold = Some([1.0, 0.78, 0.2]);
    let root = add(&mut a, "Root", v(0.0, 0.0, 0.0), v(0.0, -0.3, 0.0), None);
    shape(&mut a, root, BoneShape::Arrows, 2.2, gold);
    let hips = add(&mut a, "Hips", v(0.0, 0.32, 0.62), v(0.0, 0.14, 0.64), Some(root));
    shape(&mut a, hips, BoneShape::Circle, 1.6, gold);
    let spine = add(&mut a, "Spine", v(0.0, 0.14, 0.64), v(0.0, -0.1, 0.66), Some(hips));
    shape(&mut a, spine, BoneShape::Circle, 1.0, None);
    let chest = add(&mut a, "Chest", v(0.0, -0.1, 0.66), v(0.0, -0.3, 0.66), Some(spine));
    shape(&mut a, chest, BoneShape::Circle, 1.4, None);
    let neck = add(&mut a, "Neck", v(0.0, -0.3, 0.66), v(0.0, -0.44, 0.84), Some(chest));
    shape(&mut a, neck, BoneShape::Circle, 0.9, None);
    let head = add(&mut a, "Head", v(0.0, -0.44, 0.84), v(0.0, -0.68, 0.8), Some(neck));
    shape(&mut a, head, BoneShape::Sphere, 0.8, None);
    let jaw = add(&mut a, "Jaw", v(0.0, -0.48, 0.78), v(0.0, -0.66, 0.74), Some(head));
    shape(&mut a, jaw, BoneShape::Diamond, 0.6, None);
    for (sfx, sx) in [("L", 1.0f32), ("R", -1.0)] {
        add(&mut a, &format!("Ear.{sfx}"), v(0.06 * sx, -0.46, 0.88), v(0.08 * sx, -0.44, 0.98), Some(head));
    }
    let mut parent = hips;
    let tail = [(0.32, 0.62), (0.46, 0.63), (0.6, 0.6), (0.73, 0.54), (0.84, 0.46)];
    for (n, w) in tail.windows(2).enumerate() {
        let b = add(&mut a, &format!("Tail{}", n + 1), v(0.0, w[0].0, w[0].1), v(0.0, w[1].0, w[1].1), Some(parent));
        shape(&mut a, b, BoneShape::Circle, 0.6, None);
        parent = b;
    }
    let red = Some([1.0, 0.35, 0.35]);
    let blue = Some([0.35, 0.6, 1.0]);
    for (sfx, sx) in [("L", 1.0f32), ("R", -1.0)] {
        let x = 0.11 * sx;
        // Front legs: elbow bends back, so the pole goes behind (+Y).
        let up = add(&mut a, &format!("FrontUpperLeg.{sfx}"), v(x, -0.28, 0.6), v(x, -0.24, 0.34), Some(chest));
        let low = add(&mut a, &format!("FrontLowerLeg.{sfx}"), v(x, -0.24, 0.34), v(x, -0.28, 0.07), Some(up));
        let paw = add(&mut a, &format!("FrontPaw.{sfx}"), v(x, -0.28, 0.07), v(x, -0.36, 0.0), Some(low));
        shape(&mut a, paw, BoneShape::Box, 1.3, if sx > 0.0 { blue } else { red });
        a.ik.push(IkChain { tip: low, target: v(x, -0.28, 0.07), chain_len: 2, pole_target: Some(v(x, 0.1, 0.34)), ..Default::default() });
        // Hind legs: the knee points forward (−Y), the hock back.
        let thigh = add(&mut a, &format!("BackUpperLeg.{sfx}"), v(x, 0.3, 0.6), v(x, 0.22, 0.36), Some(hips));
        let shin = add(&mut a, &format!("BackLowerLeg.{sfx}"), v(x, 0.22, 0.36), v(x, 0.32, 0.08), Some(thigh));
        let foot = add(&mut a, &format!("BackPaw.{sfx}"), v(x, 0.32, 0.08), v(x, 0.25, 0.0), Some(shin));
        shape(&mut a, foot, BoneShape::Box, 1.3, if sx > 0.0 { blue } else { red });
        a.ik.push(IkChain { tip: shin, target: v(x, 0.32, 0.08), chain_len: 2, pole_target: Some(v(x, -0.2, 0.36)), ..Default::default() });
    }
    a
}

pub fn human_armature() -> Armature {
    let mut a = Armature { bones: Vec::new(), ik: Vec::new() };
    let add = |a: &mut Armature, name: &str, h: Vec3, t: Vec3, parent: Option<usize>| {
        let i = a.add_bone(h, t, parent);
        a.bones[i].name = name.to_string();
        i
    };
    let v = Vec3::new;
    let hips = add(&mut a, "Hips", v(0., 0., 0.95), v(0., 0., 1.05), None);
    let spine = add(&mut a, "Spine", v(0., 0., 1.05), v(0., 0., 1.2), Some(hips));
    let chest = add(&mut a, "Chest", v(0., 0., 1.2), v(0., 0., 1.4), Some(spine));
    let neck = add(&mut a, "Neck", v(0., 0., 1.4), v(0., 0., 1.52), Some(chest));
    add(&mut a, "Head", v(0., 0., 1.52), v(0., 0., 1.75), Some(neck));
    for (s, sfx, sx) in [(0, "L", 1.0f32), (1, "R", -1.0)] {
        let _ = s;
        let thigh = add(&mut a, &format!("UpperLeg.{sfx}"), v(0.09 * sx, 0., 0.95), v(0.09 * sx, 0., 0.52), Some(hips));
        let shin = add(&mut a, &format!("LowerLeg.{sfx}"), v(0.09 * sx, 0., 0.52), v(0.09 * sx, 0., 0.08), Some(thigh));
        let foot = add(&mut a, &format!("Foot.{sfx}"), v(0.09 * sx, 0., 0.08), v(0.09 * sx, -0.14, 0.0), Some(shin));
        add(&mut a, &format!("Toe.{sfx}"), v(0.09 * sx, -0.14, 0.0), v(0.09 * sx, -0.22, 0.0), Some(foot));
        let clav = add(&mut a, &format!("Shoulder.{sfx}"), v(0.03 * sx, 0., 1.36), v(0.17 * sx, 0., 1.38), Some(chest));
        let up = add(&mut a, &format!("UpperArm.{sfx}"), v(0.17 * sx, 0., 1.38), v(0.45 * sx, 0., 1.38), Some(clav));
        let fo = add(&mut a, &format!("LowerArm.{sfx}"), v(0.45 * sx, 0., 1.38), v(0.72 * sx, 0., 1.38), Some(up));
        let hand = add(&mut a, &format!("Hand.{sfx}"), v(0.72 * sx, 0., 1.38), v(0.80 * sx, 0., 1.38), Some(fo));
        // Fingers lie along the arm direction; z offset spreads index → pinky along −Y→+Y.
        let fingers = [("Thumb", -0.035f32, 0.0f32, [0.04f32, 0.035, 0.03]), ("Index", -0.03, 0.0, [0.045, 0.03, 0.025]), ("Middle", -0.01, 0.0, [0.05, 0.033, 0.026]), ("Ring", 0.01, 0.0, [0.045, 0.03, 0.025]), ("Pinky", 0.03, 0.0, [0.035, 0.022, 0.018])];
        for (name, y, _z, segs) in fingers {
            let mut x = 0.80;
            let mut parent = hand;
            let mut yy = y;
            let mut zz = 0.0;
            if name == "Thumb" {
                // The thumb starts near the wrist and angles forward.
                x = 0.74;
                yy = -0.03;
                zz = -0.005;
            }
            for (k, len) in segs.iter().enumerate() {
                let (nx, ny) = if name == "Thumb" { (x + len * 0.8, yy - len * 0.6) } else { (x + len, yy) };
                parent = add(&mut a, &format!("{name}{}.{sfx}", k + 1), v(x * sx, yy, 1.38 + zz), v(nx * sx, ny, 1.38 + zz), Some(parent));
                x = nx;
                yy = ny;
            }
        }
    }
    a
}

// ---------------------------------------------------------------- quick facial mixes

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Neutral,
    Happy,
    Sad,
    Angry,
    Surprised,
    Blink,
}

impl Face {
    pub const ALL: [Face; 6] = [Self::Neutral, Self::Happy, Self::Sad, Self::Angry, Self::Surprised, Self::Blink];

    pub fn name(self) -> &'static str {
        match self {
            Self::Neutral => "Neutral",
            Self::Happy => "Happy",
            Self::Sad => "Sad",
            Self::Angry => "Angry",
            Self::Surprised => "Surprised",
            Self::Blink => "Blink",
        }
    }

    /// Shape key name fragments (lowercase) and the value they get.
    fn mix(self) -> &'static [(&'static [&'static str], f32)] {
        match self {
            Self::Neutral => &[],
            Self::Happy => &[(&["smile", "happy", "joy"], 1.0), (&["cheek"], 0.5)],
            Self::Sad => &[(&["sad", "frown", "mouthfrown"], 1.0), (&["browinnerup", "brow_inner", "browsad"], 0.7)],
            Self::Angry => &[(&["angry", "anger", "browdown", "brow_down"], 1.0), (&["frown"], 0.4)],
            Self::Surprised => &[(&["surprise", "browup", "brow_up", "browouterup"], 1.0), (&["jawopen", "mouthopen", "mouth_open", "jaw_open"], 0.6), (&["eyewide", "wide"], 0.8)],
            Self::Blink => &[(&["blink", "eyesclosed", "eyeclose", "eye_close", "eyeblink"], 1.0)],
        }
    }
}

fn all_face_fragments() -> impl Iterator<Item = &'static str> {
    Face::ALL.into_iter().flat_map(|f| f.mix().iter().flat_map(|(frags, _)| frags.iter().copied()))
}

fn matches_any_low(low: &str, frags: &[&str]) -> bool {
    frags.iter().any(|f| low.contains(f))
}

fn matches_any_face_low(low: &str) -> bool {
    all_face_fragments().any(|f| low.contains(f))
}

impl Face {
    /// How many of this expression's shape keys exist (Neutral: any face key).
    pub fn available(self, keys: &ShapeKeyData) -> bool {
        if self == Self::Neutral {
            return keys.keys.iter().any(|k| matches_any_face_low(&k.name.to_lowercase()));
        }
        let mix = self.mix();
        keys.keys.iter().any(|k| {
            let low = k.name.to_lowercase();
            mix.iter().any(|(frags, _)| matches_any_low(&low, frags))
        })
    }

    /// Set the matching keys and zero the other face keys. Returns the number
    /// of keys that received a value.
    pub fn apply(self, keys: &mut ShapeKeyData) -> usize {
        let mix = self.mix();
        let mut hits = 0;
        for k in &mut keys.keys {
            let low = k.name.to_lowercase();
            if !matches_any_face_low(&low) {
                continue;
            }
            k.value = 0.0;
            // A key matching the wide fragments of another expression keeps priority order.
            if let Some((_, v)) = mix.iter().find(|(f, _)| matches_any_low(&low, f)) {
                k.value = *v;
                hits += 1;
            }
        }
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{ObjKind, Object};

    fn rig() -> Armature {
        human_armature()
    }

    #[test]
    fn detects_standard_skeleton() {
        let a = rig();
        let h = Humanoid::detect(&a);
        assert!(h.hips.is_some() && h.has_legs());
        assert!(h.thigh[0].is_some() && h.thigh[1].is_some());
        assert_ne!(h.thigh[0], h.thigh[1]);
        assert_eq!(a.bones[h.thigh[0].unwrap()].name, "UpperLeg.L");
        assert_eq!(h.fingers.len(), 30);
        assert!(h.has_hand(0) && h.has_hand(1));
        assert!((h.forward - -Vec3::Y).length() < 0.1);
    }

    #[test]
    fn detects_mixamo_names() {
        assert_eq!(classify("mixamorig:LeftHandIndex2", false), Role::Finger(1));
        assert_eq!(side_of("mixamorig:RightUpLeg", 0.0), 1);
        assert_eq!(classify("mixamorig:LeftForeArm", false), Role::ForeArm);
        assert_eq!(classify("Spring", false), Role::Other);
        assert_eq!(side_of("Hand.L", -1.0), 0);
        assert_eq!(side_of("HandR", 1.0), 1);
    }

    #[test]
    fn closing_the_hand_moves_fingertips_toward_the_palm() {
        let mut a = rig();
        let h = Humanoid::detect(&a);
        let tip = |a: &Armature, bone: usize| a.solved_endpoints()[bone].1;
        let idx = h.fingers.iter().find(|f| f.side == 0 && f.finger == 1 && f.seg == 2).unwrap().bone;
        let before = tip(&a, idx);
        apply_hand(&mut a, &h, 0, &HandPose { close: 1.0, ..Default::default() });
        let after = tip(&a, idx);
        // Palm faces down: curling lowers the fingertip and pulls it toward the wrist.
        assert!(after.z < before.z - 0.005, "{before:?} {after:?}");
        assert!(after.x < before.x, "{before:?} {after:?}");
        // The other hand is untouched.
        let other = h.fingers.iter().find(|f| f.side == 1).unwrap().bone;
        assert_eq!(a.bones[other].rot, Vec3::ZERO);
        // Back to zero restores the rest pose.
        apply_hand(&mut a, &h, 0, &HandPose::default());
        assert!(a.bones.iter().all(|b| b.rot.length() < 1e-3));
    }

    #[test]
    fn spread_separates_fingers() {
        let mut a = rig();
        let h = Humanoid::detect(&a);
        let tip = |a: &Armature, finger: usize| {
            let b = h.fingers.iter().find(|f| f.side == 0 && f.finger == finger && f.seg == 2).unwrap().bone;
            a.solved_endpoints()[b].1
        };
        let gap = |a: &Armature| (tip(a, 1) - tip(a, 4)).length();
        let rest = gap(&a);
        apply_hand(&mut a, &h, 0, &HandPose { spread: 1.0, ..Default::default() });
        assert!(gap(&a) > rest + 0.01, "{rest} -> {}", gap(&a));
    }

    #[test]
    fn fist_curls_more_than_relax() {
        let p = HandPose { fist: 1.0, ..Default::default() };
        let r = HandPose { relax: 1.0, ..Default::default() };
        assert!(p.curl(2) > r.curl(2) && r.curl(2) > 0.0);
        assert!(HandPose { open: 1.0, ..Default::default() }.curl(2) < 0.0);
    }

    #[test]
    fn arms_down_hangs_the_arms() {
        let mut a = rig();
        let h = Humanoid::detect(&a);
        BuiltinPose::ArmsDown.apply(&mut a, &h);
        let e = a.solved_endpoints();
        let fore = h.fore_arm[0].unwrap();
        assert!(e[fore].1.z < e[fore].0.z - 0.2, "{:?}", e[fore]);
        BuiltinPose::Rest.apply(&mut a, &h);
        assert!(a.bones.iter().all(|b| b.rot.length() < 1e-3));
    }

    #[test]
    fn sitting_bends_legs_forward() {
        let mut a = rig();
        let h = Humanoid::detect(&a);
        BuiltinPose::Sit.apply(&mut a, &h);
        let e = a.solved_endpoints();
        let t = h.thigh[0].unwrap();
        let fwd = (e[t].1 - e[t].0).dot(h.forward);
        assert!(fwd > 0.3, "thigh should point forward, got {fwd}");
    }

    fn walk_obj() -> Object {
        Object::new(1, "Rig", ObjKind::Armature(rig()))
    }

    #[test]
    fn walk_swings_legs_in_opposite_phase_and_clears() {
        let mut o = walk_obj();
        let p = WalkParams::walk(1, 49, 24);
        let n = generate_walk(&mut o, &p).unwrap();
        assert!(n >= 10);
        let h = Humanoid::detect(o.armature().unwrap());
        let (l, r) = (h.thigh[0].unwrap(), h.thigh[1].unwrap());
        // Quarter cycle in (12 frames at 24fps, 2 steps/s): left forward, right back.
        let at = |o: &Object, bone: usize, f: f32| -> f32 {
            // Rotation about the swing axis shows on X for a −Y facing rig.
            o.action.curves[&format!("bone.{bone}.rotation.0")].eval(f).unwrap()
        };
        let (a, b) = (at(&o, l, 4.0), at(&o, r, 4.0));
        assert!(a * b < 0.0 && a.abs() > 10.0, "{a} {b}");
        // Hips bounce.
        let hips = h.hips.unwrap();
        let z0 = o.action.curves[&format!("bone.{hips}.location.2")].eval(1.0).unwrap();
        let z1 = o.action.curves[&format!("bone.{hips}.location.2")].eval(7.0).unwrap();
        assert!((z0 - z1).abs() > 0.01);
        // Regeneration replaces, clearing removes only walk curves.
        o.action.curves.insert("location.0".into(), Default::default());
        generate_walk(&mut o, &p).unwrap();
        assert!(clear_walk(&mut o) > 0);
        assert_eq!(o.action.curves.len(), 1);
        assert!(o.action.curves.contains_key("location.0"));
    }

    #[test]
    fn walk_needs_legs() {
        let mut o = Object::new(1, "Rig", ObjKind::Armature(Armature::new()));
        assert!(generate_walk(&mut o, &WalkParams::walk(1, 24, 24)).is_none());
    }

    #[test]
    fn run_is_bigger_than_walk() {
        let (w, r) = (WalkParams::walk(1, 24, 24), WalkParams::run(1, 24, 24));
        assert!(r.stride > w.stride && r.bounce > w.bounce && r.cycle_frames() < w.cycle_frames());
    }

    #[test]
    fn slider_blends_between_rest_and_pose() {
        let mut a = rig();
        let i = a.find("Spine").unwrap();
        a.bones[i].rot = Vec3::new(40.0, 0.0, 0.0);
        let s = PoseSlider::capture("Bow", &a, None, None).unwrap();
        assert_eq!(s.bones.len(), 1);
        a.bones[i].clear_pose();
        s.apply(Some(&mut a), None, 0.5);
        assert!((a.bones[i].rot.x - 20.0).abs() < 1e-4);
        s.apply(Some(&mut a), None, 0.0);
        assert_eq!(a.bones[i].rot, Vec3::ZERO);
        assert!(PoseSlider::capture("Nothing", &rig(), None, None).is_none());
    }

    #[test]
    fn faces_use_shape_key_names() {
        use crate::rig::ShapeKey;
        let key = |n: &str| ShapeKey { name: n.into(), delta: vec![], value: 0.0 };
        let mut sk = ShapeKeyData { basis: vec![].into(), keys: vec![key("Smile"), key("Blink_L"), key("browDown"), key("Unrelated")].into() };
        sk.keys[3].value = 0.7;
        assert!(Face::Happy.available(&sk) && Face::Blink.available(&sk) && !Face::Surprised.available(&sk));
        assert_eq!(Face::Happy.apply(&mut sk), 1);
        assert_eq!(sk.keys[0].value, 1.0);
        Face::Blink.apply(&mut sk);
        assert_eq!((sk.keys[0].value, sk.keys[1].value), (0.0, 1.0));
        Face::Neutral.apply(&mut sk);
        assert!(sk.keys[..3].iter().all(|k| k.value == 0.0));
        assert_eq!(sk.keys[3].value, 0.7);
    }
}

#[cfg(test)]
mod quadruped_tests {
    use super::*;

    fn idx(a: &Armature, name: &str) -> usize {
        a.bones.iter().position(|b| b.name == name).unwrap_or_else(|| panic!("no bone {name}"))
    }

    #[test]
    fn rest_pose_is_not_bent_by_the_leg_ik() {
        let a = quadruped_armature(QUADRUPED_SIZE);
        assert_eq!(a.ik.len(), 4, "one IK chain per leg");
        for ((h, t), b) in a.solved_endpoints().iter().zip(&a.bones) {
            assert!(h.distance(b.head) < 1e-3 && t.distance(b.tail) < 1e-3, "{} moved at rest", b.name);
        }
    }

    #[test]
    fn lifting_a_paw_bends_each_leg_the_right_way() {
        let mut a = quadruped_armature(QUADRUPED_SIZE);
        let front_knee = idx(&a, "FrontLowerLeg.L");
        let back_knee = idx(&a, "BackLowerLeg.L");
        let rest = a.solved_endpoints();
        for c in &mut a.ik {
            c.target.z += 0.15;
        }
        let lifted = a.solved_endpoints();
        // Front elbow goes back (+Y), hind knee goes forward (−Y).
        assert!(lifted[front_knee].0.y > rest[front_knee].0.y + 0.01, "front: {} -> {}", rest[front_knee].0, lifted[front_knee].0);
        assert!(lifted[back_knee].0.y < rest[back_knee].0.y - 0.01, "back: {} -> {}", rest[back_knee].0, lifted[back_knee].0);
    }

    #[test]
    fn size_stretches_the_skeleton() {
        let big = quadruped_armature(QUADRUPED_SIZE * Vec3::new(2.0, 3.0, 4.0));
        let a = quadruped_armature(QUADRUPED_SIZE);
        let head = idx(&a, "Head");
        assert!((big.bones[head].head - a.bones[head].head * Vec3::new(2.0, 3.0, 4.0)).length() < 1e-4);
    }

    #[test]
    fn controls_have_shapes_and_unique_names() {
        let a = quadruped_armature(QUADRUPED_SIZE);
        for n in ["Root", "Hips", "Chest", "Head", "FrontPaw.L", "BackPaw.R"] {
            assert_ne!(a.bones[idx(&a, n)].shape, crate::rig::BoneShape::Stick, "{n}");
        }
        let mut names: Vec<_> = a.bones.iter().map(|b| b.name.clone()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), a.bones.len());
    }
}
