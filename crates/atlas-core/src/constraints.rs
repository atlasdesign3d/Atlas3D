//! Object constraints and drivers.
//!
//! Constraints tie an object's transform to another object or keep it within limits.
//! Applied after keyframe animation in each frame.
//! Drivers link any object property to another object's property (or time) via safe formulas.

use crate::expr::Expr;
use crate::scene::{ObjId, ObjKind, Object, Scene};
use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AimAxis {
    #[default]
    PosZ = 0, // +Z
    NegZ = 1, // -Z
    PosY = 2, // +Y
    NegY = 3, // -Y
    PosX = 4, // +X
    NegX = 5, // -X
}

impl AimAxis {
    pub const ALL: [AimAxis; 6] = [
        AimAxis::PosZ,
        AimAxis::NegZ,
        AimAxis::PosY,
        AimAxis::NegY,
        AimAxis::PosX,
        AimAxis::NegX,
    ];

    pub fn to_vec3(self) -> Vec3 {
        match self {
            AimAxis::PosZ => Vec3::Z,
            AimAxis::NegZ => -Vec3::Z,
            AimAxis::PosY => Vec3::Y,
            AimAxis::NegY => -Vec3::Y,
            AimAxis::PosX => Vec3::X,
            AimAxis::NegX => -Vec3::X,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AimAxis::PosZ => "+Z",
            AimAxis::NegZ => "-Z",
            AimAxis::PosY => "+Y",
            AimAxis::NegY => "-Y",
            AimAxis::PosX => "+X",
            AimAxis::NegX => "-X",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ConstraintKind {
    CopyLocation {
        target: Option<ObjId>,
        axes: [bool; 3],
    },
    CopyRotation {
        target: Option<ObjId>,
        axes: [bool; 3],
    },
    CopyScale {
        target: Option<ObjId>,
        axes: [bool; 3],
    },
    TrackTo {
        target: Option<ObjId>,
        axis: AimAxis,
    },
    DampedTrack {
        target: Option<ObjId>,
        axis: AimAxis,
    },
    ChildOf {
        target: Option<ObjId>,
        rel_pos: Vec3,
        rel_rot: [f32; 4], // Quat [x, y, z, w]
        rel_scale: Vec3,
    },
    LimitLocation {
        axes: [bool; 3],
        min: Vec3,
        max: Vec3,
    },
    LimitRotation {
        axes: [bool; 3],
        min_deg: Vec3,
        max_deg: Vec3,
    },
    LimitScale {
        axes: [bool; 3],
        min: Vec3,
        max: Vec3,
    },
    KeepVolume {
        axis: usize, // 0 X, 1 Y, 2 Z
    },
}

impl ConstraintKind {
    pub fn name(&self) -> &'static str {
        match self {
            ConstraintKind::CopyLocation { .. } => "Copy Location",
            ConstraintKind::CopyRotation { .. } => "Copy Rotation",
            ConstraintKind::CopyScale { .. } => "Copy Scale",
            ConstraintKind::TrackTo { .. } => "Track To",
            ConstraintKind::DampedTrack { .. } => "Damped Track",
            ConstraintKind::ChildOf { .. } => "Child Of",
            ConstraintKind::LimitLocation { .. } => "Limit Location",
            ConstraintKind::LimitRotation { .. } => "Limit Rotation",
            ConstraintKind::LimitScale { .. } => "Limit Scale",
            ConstraintKind::KeepVolume { .. } => "Keep Volume",
        }
    }

    pub fn help(&self) -> &'static str {
        match self {
            ConstraintKind::CopyLocation { .. } => "Copies the position of another object along chosen axes.",
            ConstraintKind::CopyRotation { .. } => "Copies the rotation of another object along chosen axes.",
            ConstraintKind::CopyScale { .. } => "Copies the scale of another object along chosen axes.",
            ConstraintKind::TrackTo { .. } => "Points a chosen axis towards the target while keeping the world up direction.",
            ConstraintKind::DampedTrack { .. } => "Rotates the smallest amount to point a chosen axis towards the target.",
            ConstraintKind::ChildOf { .. } => "Follows another object as if it were parented to it.",
            ConstraintKind::LimitLocation { .. } => "Keeps the position within minimum and maximum bounds per axis.",
            ConstraintKind::LimitRotation { .. } => "Keeps the rotation within minimum and maximum degree bounds per axis.",
            ConstraintKind::LimitScale { .. } => "Keeps the scale within minimum and maximum bounds per axis.",
            ConstraintKind::KeepVolume { .. } => "Stretching one axis squashes the other two to preserve volume.",
        }
    }

    pub fn has_target(&self) -> bool {
        matches!(
            self,
            ConstraintKind::CopyLocation { .. }
                | ConstraintKind::CopyRotation { .. }
                | ConstraintKind::CopyScale { .. }
                | ConstraintKind::TrackTo { .. }
                | ConstraintKind::DampedTrack { .. }
                | ConstraintKind::ChildOf { .. }
        )
    }

    pub fn target(&self) -> Option<ObjId> {
        match self {
            ConstraintKind::CopyLocation { target, .. }
            | ConstraintKind::CopyRotation { target, .. }
            | ConstraintKind::CopyScale { target, .. }
            | ConstraintKind::TrackTo { target, .. }
            | ConstraintKind::DampedTrack { target, .. }
            | ConstraintKind::ChildOf { target, .. } => *target,
            _ => None,
        }
    }

    pub fn set_target(&mut self, new_target: Option<ObjId>) {
        match self {
            ConstraintKind::CopyLocation { target, .. }
            | ConstraintKind::CopyRotation { target, .. }
            | ConstraintKind::CopyScale { target, .. }
            | ConstraintKind::TrackTo { target, .. }
            | ConstraintKind::DampedTrack { target, .. }
            | ConstraintKind::ChildOf { target, .. } => *target = new_target,
            _ => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Constraint {
    pub kind: ConstraintKind,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_one")]
    pub influence: f32,
}

fn default_true() -> bool {
    true
}

fn default_one() -> f32 {
    1.0
}

impl Constraint {
    pub fn new(kind: ConstraintKind) -> Self {
        Self {
            kind,
            enabled: true,
            influence: 1.0,
        }
    }

    pub fn default_for(type_id: &str) -> Self {
        let kind = match type_id {
            "copy_location" => ConstraintKind::CopyLocation {
                target: None,
                axes: [true, true, true],
            },
            "copy_rotation" => ConstraintKind::CopyRotation {
                target: None,
                axes: [true, true, true],
            },
            "copy_scale" => ConstraintKind::CopyScale {
                target: None,
                axes: [true, true, true],
            },
            "track_to" => ConstraintKind::TrackTo {
                target: None,
                axis: AimAxis::PosZ,
            },
            "damped_track" => ConstraintKind::DampedTrack {
                target: None,
                axis: AimAxis::PosZ,
            },
            "child_of" => ConstraintKind::ChildOf {
                target: None,
                rel_pos: Vec3::ZERO,
                rel_rot: [0.0, 0.0, 0.0, 1.0],
                rel_scale: Vec3::ONE,
            },
            "limit_location" => ConstraintKind::LimitLocation {
                axes: [true, true, true],
                min: Vec3::new(-5.0, -5.0, 0.0),
                max: Vec3::new(5.0, 5.0, 5.0),
            },
            "limit_rotation" => ConstraintKind::LimitRotation {
                axes: [true, true, true],
                min_deg: Vec3::new(-45.0, -45.0, -45.0),
                max_deg: Vec3::new(45.0, 45.0, 45.0),
            },
            "limit_scale" => ConstraintKind::LimitScale {
                axes: [true, true, true],
                min: Vec3::new(0.5, 0.5, 0.5),
                max: Vec3::new(2.0, 2.0, 2.0),
            },
            "keep_volume" => ConstraintKind::KeepVolume { axis: 2 }, // Z axis
            _ => ConstraintKind::CopyLocation {
                target: None,
                axes: [true, true, true],
            },
        };
        Self::new(kind)
    }
}

/// Runtime tracking of the base unconstrained transform so constraints do not drift.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConstraintState {
    pub base_location: Vec3,
    pub base_rotation: Vec3,
    pub base_scale: Vec3,
    pub out_location: Vec3,
    pub out_rotation: Vec3,
    pub out_scale: Vec3,
    pub applied: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Driver {
    pub prop: String,
    #[serde(default)]
    pub source: Option<ObjId>,
    #[serde(default = "default_source_prop")]
    pub source_prop: String,
    #[serde(default = "default_expr")]
    pub expr: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_source_prop() -> String {
    "rotation.1".to_string()
}

fn default_expr() -> String {
    "x".to_string()
}

impl Default for Driver {
    fn default() -> Self {
        Self {
            prop: "rotation.1".to_string(),
            source: None,
            source_prop: "rotation.0".to_string(),
            expr: "x".to_string(),
            enabled: true,
        }
    }
}

pub const DRIVER_PROPS: [&str; 14] = [
    "location.0",
    "location.1",
    "location.2",
    "rotation.0",
    "rotation.1",
    "rotation.2",
    "scale",
    "scale.0",
    "scale.1",
    "scale.2",
    "color.3",
    "emission",
    "power",
    "fov",
];

pub fn prop_label(prop: &str) -> &'static str {
    match prop {
        "location.0" | "posX" => "Location X",
        "location.1" | "posY" => "Location Y",
        "location.2" | "posZ" => "Location Z",
        "rotation.0" | "rotX" => "Rotation X",
        "rotation.1" | "rotY" => "Rotation Y",
        "rotation.2" | "rotZ" => "Rotation Z",
        "scale" => "Scale (Uniform)",
        "scale.0" | "scaleX" => "Scale X",
        "scale.1" | "scaleY" => "Scale Y",
        "scale.2" | "scaleZ" => "Scale Z",
        "color.3" | "opacity" => "Opacity",
        "emission" | "glow" => "Emission",
        "power" | "light" => "Light Power",
        "fov" => "Camera FOV",
        _ => "Property",
    }
}

pub fn canonical_prop(prop: &str) -> &'static str {
    match prop {
        "location.0" | "posX" => "location.0",
        "location.1" | "posY" => "location.1",
        "location.2" | "posZ" => "location.2",
        "rotation.0" | "rotX" => "rotation.0",
        "rotation.1" | "rotY" => "rotation.1",
        "rotation.2" | "rotZ" => "rotation.2",
        "scale" => "scale",
        "scale.0" | "scaleX" => "scale.0",
        "scale.1" | "scaleY" => "scale.1",
        "scale.2" | "scaleZ" => "scale.2",
        "color.3" | "opacity" => "color.3",
        "emission" | "glow" => "emission",
        "power" | "light" => "power",
        "fov" => "fov",
        _ => "rotation.1",
    }
}

pub fn signed_deg(deg: f32) -> f32 {
    ((deg + 180.0).rem_euclid(360.0)) - 180.0
}

pub fn euler_deg_to_quat(deg: Vec3) -> Quat {
    let r = deg * (std::f32::consts::PI / 180.0);
    Quat::from_euler(EulerRot::ZYX, r.z, r.y, r.x)
}

pub fn quat_to_euler_deg(q: Quat) -> Vec3 {
    let (z, y, x) = q.to_euler(EulerRot::ZYX);
    Vec3::new(x, y, z) * (180.0 / std::f32::consts::PI)
}

pub fn read_object_prop(o: &Object, prop: &str) -> f32 {
    match canonical_prop(prop) {
        "location.0" => o.location.x,
        "location.1" => o.location.y,
        "location.2" => o.location.z,
        "rotation.0" => signed_deg(o.rotation.x),
        "rotation.1" => signed_deg(o.rotation.y),
        "rotation.2" => signed_deg(o.rotation.z),
        "scale" => (o.scale.x + o.scale.y + o.scale.z) / 3.0,
        "scale.0" => o.scale.x,
        "scale.1" => o.scale.y,
        "scale.2" => o.scale.z,
        "color.3" => o.material.base_color[3],
        "emission" => o.material.emission,
        "power" => o.get_prop("power").unwrap_or(0.0),
        "fov" => o.get_prop("fov").unwrap_or(0.0),
        _ => 0.0,
    }
}

pub fn write_object_prop(o: &mut Object, prop: &str, val: f32) {
    match canonical_prop(prop) {
        "location.0" => o.location.x = val,
        "location.1" => o.location.y = val,
        "location.2" => o.location.z = val,
        "rotation.0" => o.rotation.x = val,
        "rotation.1" => o.rotation.y = val,
        "rotation.2" => o.rotation.z = val,
        "scale" => o.scale = Vec3::splat(val.max(0.0001)),
        "scale.0" => o.scale.x = val,
        "scale.1" => o.scale.y = val,
        "scale.2" => o.scale.z = val,
        "color.3" => o.material.base_color[3] = val.clamp(0.0, 1.0),
        "emission" => o.material.emission = val.max(0.0),
        "power" => o.set_prop("power", val.max(0.0)),
        "fov" => o.set_prop("fov", val.clamp(1.0, 179.0)),
        _ => {}
    }
}

/// Sets the initial offset for a ChildOf constraint so the object doesn't jump.
pub fn set_child_of_offset(child: &mut Constraint, child_obj: &Object, target_obj: &Object) {
    if let ConstraintKind::ChildOf {
        rel_pos,
        rel_rot,
        rel_scale,
        ..
    } = &mut child.kind
    {
        let t_quat = target_obj.quat();
        let t_scale = target_obj.scale.max(Vec3::splat(1e-5));
        let t_inv_mat = Mat4::from_scale_rotation_translation(t_scale, t_quat, target_obj.location).inverse();

        *rel_pos = t_inv_mat.transform_point3(child_obj.location);
        let r = t_quat.inverse() * child_obj.quat();
        *rel_rot = [r.x, r.y, r.z, r.w];
        *rel_scale = child_obj.scale / t_scale;
    }
}

/// Applies all constraints and drivers to the scene.
pub fn evaluate_scene(scene: &mut Scene, frame: f32) {
    evaluate_constraints(scene);
    evaluate_drivers(scene, frame);
}

/// Applies constraints to all objects in the scene.
pub fn evaluate_constraints(scene: &mut Scene) {
    if !scene.objects.iter().any(|o| !o.constraints.is_empty() || o.constraint_state.applied) {
        return;
    }

    fn visit(scene: &Scene, idx: usize, seen: &mut [bool], order: &mut Vec<usize>) {
        if seen[idx] {
            return;
        }
        seen[idx] = true;
        let o = &scene.objects[idx];
        for target in o
            .parent
            .into_iter()
            .chain(targets(o))
            .chain(o.constraints.iter().filter_map(|c| c.kind.target()))
            .chain(o.attachments.iter().filter_map(|e| e.target))
        {
            if let Some(ti) = scene.index_of(target) {
                visit(scene, ti, seen, order);
            }
        }
        if !o.constraints.is_empty() || o.constraint_state.applied {
            order.push(idx);
        }
    }

    let n = scene.objects.len();
    let mut order = Vec::new();
    let mut seen = vec![false; n];
    for idx in 0..n {
        if !seen[idx] {
            visit(scene, idx, &mut seen, &mut order);
        }
    }

    for idx in order {
        let id = scene.objects[idx].id;
        let has_active = scene.objects[idx].constraints.iter().any(|c| c.enabled && c.influence > 0.0);

        if !has_active {
            let o = &mut scene.objects[idx];
            if o.constraint_state.applied {
                o.location = o.constraint_state.base_location;
                o.rotation = o.constraint_state.base_rotation;
                o.scale = o.constraint_state.base_scale;
                o.constraint_state.applied = false;
            }
            continue;
        }

        let constraints = scene.objects[idx].constraints.clone();

        // Restore unconstrained base if not moved externally since last evaluation
        let (mut pos, mut quat, mut scale) = {
            let o = &mut scene.objects[idx];
            let loc_diff = (o.location - o.constraint_state.out_location).length_squared();
            let rot_diff = (o.rotation - o.constraint_state.out_rotation).length_squared();
            let scale_diff = (o.scale - o.constraint_state.out_scale).length_squared();
            if o.constraint_state.applied && loc_diff < 1e-6 && rot_diff < 1e-4 && scale_diff < 1e-6 {
                o.location = o.constraint_state.base_location;
                o.rotation = o.constraint_state.base_rotation;
                o.scale = o.constraint_state.base_scale;
            } else {
                o.constraint_state.base_location = o.location;
                o.constraint_state.base_rotation = o.rotation;
                o.constraint_state.base_scale = o.scale;
            }
            (o.location, o.quat(), o.scale)
        };

        let mut parent_inv: Option<Mat4> = None;

        for c in &constraints {
            if !c.enabled || c.influence <= 0.0 {
                continue;
            }
            let w = c.influence.clamp(0.0, 1.0);

            let target_transform = match c.kind.target() {
                Some(tid) if tid != id => scene.index_of(tid).map(|_| {
                    let pinv = *parent_inv.get_or_insert_with(|| {
                        match scene.objects[idx].parent {
                            Some(p) => scene.world_matrix(p).inverse(),
                            None => Mat4::IDENTITY,
                        }
                    });
                    let matrix = pinv * scene.world_matrix(tid);
                    let (scale, rotation, position) = matrix.to_scale_rotation_translation();
                    (position, rotation, scale)
                }),
                _ => None,
            };

            match &c.kind {
                ConstraintKind::CopyLocation { axes, .. } => {
                    if let Some((t_pos, _, _)) = target_transform {
                        let picked = Vec3::new(
                            if axes[0] { t_pos.x } else { pos.x },
                            if axes[1] { t_pos.y } else { pos.y },
                            if axes[2] { t_pos.z } else { pos.z },
                        );
                        pos = pos.lerp(picked, w);
                    }
                }
                ConstraintKind::CopyRotation { axes, .. } => {
                    if let Some((_, t_quat, _)) = target_transform {
                        let target_q = if axes[0] && axes[1] && axes[2] {
                            t_quat
                        } else {
                            let t_euler = quat_to_euler_deg(t_quat);
                            let own_euler = quat_to_euler_deg(quat);
                            let picked_euler = Vec3::new(
                                if axes[0] { t_euler.x } else { own_euler.x },
                                if axes[1] { t_euler.y } else { own_euler.y },
                                if axes[2] { t_euler.z } else { own_euler.z },
                            );
                            euler_deg_to_quat(picked_euler)
                        };
                        quat = quat.slerp(target_q, w);
                    }
                }
                ConstraintKind::CopyScale { axes, .. } => {
                    if let Some((_, _, t_scale)) = target_transform {
                        let picked = Vec3::new(
                            if axes[0] { t_scale.x } else { scale.x },
                            if axes[1] { t_scale.y } else { scale.y },
                            if axes[2] { t_scale.z } else { scale.z },
                        );
                        scale = scale.lerp(picked, w);
                    }
                }
                ConstraintKind::TrackTo { axis, .. } => {
                    if let Some((t_pos, _, _)) = target_transform {
                        let d = t_pos - pos;
                        if d.length_squared() >= 1e-10 {
                            let dir = d.normalize();
                            let up_ref = if dir.dot(Vec3::Z).abs() > 0.999 {
                                Vec3::Y
                            } else {
                                Vec3::Z
                            };
                            let right = up_ref.cross(dir).normalize();
                            let up = dir.cross(right).normalize();
                            let look_mat = Mat3::from_cols(right, up, dir);
                            let look_q = Quat::from_mat3(&look_mat);
                            let fix = Quat::from_rotation_arc(axis.to_vec3(), Vec3::Z);
                            let target_q = look_q * fix;
                            quat = quat.slerp(target_q, w);
                        }
                    }
                }
                ConstraintKind::DampedTrack { axis, .. } => {
                    if let Some((t_pos, _, _)) = target_transform {
                        let d = t_pos - pos;
                        if d.length_squared() >= 1e-10 {
                            let dir = d.normalize();
                            let cur_dir = (quat * axis.to_vec3()).normalize();
                            let rot = Quat::from_rotation_arc(cur_dir, dir);
                            let target_q = rot * quat;
                            quat = quat.slerp(target_q, w);
                        }
                    }
                }
                ConstraintKind::ChildOf {
                    rel_pos,
                    rel_rot,
                    rel_scale,
                    ..
                } => {
                    if let Some((t_pos, t_quat, t_scale)) = target_transform {
                        let t_mat = Mat4::from_scale_rotation_translation(t_scale, t_quat, t_pos);
                        let p = t_mat.transform_point3(*rel_pos);
                        let r = t_quat * Quat::from_array(*rel_rot);
                        let s = t_scale * *rel_scale;
                        pos = pos.lerp(p, w);
                        quat = quat.slerp(r, w);
                        scale = scale.lerp(s, w);
                    }
                }
                ConstraintKind::LimitLocation { axes, min, max } => {
                    let mut q = pos;
                    if axes[0] {
                        q.x = q.x.clamp(min.x, max.x);
                    }
                    if axes[1] {
                        q.y = q.y.clamp(min.y, max.y);
                    }
                    if axes[2] {
                        q.z = q.z.clamp(min.z, max.z);
                    }
                    pos = pos.lerp(q, w);
                }
                ConstraintKind::LimitRotation {
                    axes,
                    min_deg,
                    max_deg,
                } => {
                    let euler = quat_to_euler_deg(quat);
                    let mut q = Vec3::new(
                        signed_deg(euler.x),
                        signed_deg(euler.y),
                        signed_deg(euler.z),
                    );
                    if axes[0] {
                        q.x = q.x.clamp(min_deg.x, max_deg.x);
                    }
                    if axes[1] {
                        q.y = q.y.clamp(min_deg.y, max_deg.y);
                    }
                    if axes[2] {
                        q.z = q.z.clamp(min_deg.z, max_deg.z);
                    }
                    let target_q = euler_deg_to_quat(q);
                    quat = quat.slerp(target_q, w);
                }
                ConstraintKind::LimitScale { axes, min, max } => {
                    let mut q = scale;
                    if axes[0] {
                        q.x = q.x.clamp(min.x, max.x);
                    }
                    if axes[1] {
                        q.y = q.y.clamp(min.y, max.y);
                    }
                    if axes[2] {
                        q.z = q.z.clamp(min.z, max.z);
                    }
                    scale = scale.lerp(q, w);
                }
                ConstraintKind::KeepVolume { axis } => {
                    let a = (*axis).min(2);
                    let main = (match a {
                        0 => scale.x,
                        1 => scale.y,
                        _ => scale.z,
                    })
                    .abs()
                    .max(1e-4);
                    let other = 1.0 / main.sqrt();
                    let q = match a {
                        0 => Vec3::new(scale.x, other, other),
                        1 => Vec3::new(other, scale.y, other),
                        _ => Vec3::new(other, other, scale.z),
                    };
                    scale = scale.lerp(q, w);
                }
            }
        }

        let o = &mut scene.objects[idx];
        o.location = pos;
        o.set_quat(quat);
        o.scale = scale;

        o.constraint_state.out_location = o.location;
        o.constraint_state.out_rotation = o.rotation;
        o.constraint_state.out_scale = o.scale;
        o.constraint_state.applied = true;
    }
}

thread_local! {
    static DRIVER_EXPR_CACHE: std::cell::RefCell<std::collections::HashMap<String, Option<Expr>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

fn eval_driver_expr(formula: &str, x: f32, seconds: f32) -> Option<f32> {
    DRIVER_EXPR_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(compiled) = map.get(formula) {
            return compiled.as_ref().map(|e| e.eval_f32(x, seconds));
        }
        if map.len() >= 512 {
            map.clear();
        }
        let compiled = Expr::parse(formula).ok();
        let val = compiled.as_ref().map(|e| e.eval_f32(x, seconds));
        map.insert(formula.to_string(), compiled);
        val
    })
}

/// Applies drivers to all objects in the scene.
pub fn evaluate_drivers(scene: &mut Scene, frame: f32) {
    if !scene.objects.iter().any(|o| !o.drivers.is_empty()) {
        return;
    }
    let fps = scene.fps.max(1) as f32;
    let seconds = frame / fps;

    for idx in 0..scene.objects.len() {
        let nd = scene.objects[idx].drivers.len();
        if nd == 0 {
            continue;
        }
        for di in 0..nd {
            if !scene.objects[idx].drivers[di].enabled {
                continue;
            }
            let src_idx = scene.objects[idx].drivers[di].source.and_then(|sid| scene.index_of(sid));
            let x = match src_idx {
                Some(si) => read_object_prop(&scene.objects[si], &scene.objects[idx].drivers[di].source_prop),
                None => 0.0,
            };
            let Some(val) = eval_driver_expr(&scene.objects[idx].drivers[di].expr, x, seconds) else {
                continue;
            };
            let prop = canonical_prop(&scene.objects[idx].drivers[di].prop);
            write_object_prop(&mut scene.objects[idx], prop, val);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::MeshRef;
    use crate::primitives::cube;
    use crate::scene::ObjKind;

    fn make_test_scene() -> (Scene, ObjId, ObjId) {
        let mut s = Scene::default();
        let a = s.add(Object::new(
            0,
            "ObjectA",
            ObjKind::Mesh(MeshRef::new(cube(1.0))),
        ));
        let b = s.add(Object::new(
            0,
            "ObjectB",
            ObjKind::Mesh(MeshRef::new(cube(1.0))),
        ));
        (s, a, b)
    }

    #[test]
    fn copy_location_constraint() {
        let (mut s, a, b) = make_test_scene();
        s.get_mut(b).unwrap().location = Vec3::new(10.0, 20.0, 30.0);

        let c = Constraint::new(ConstraintKind::CopyLocation {
            target: Some(b),
            axes: [true, true, false],
        });
        s.get_mut(a).unwrap().constraints.push(c);

        evaluate_constraints(&mut s);

        let oa = s.get(a).unwrap();
        assert_eq!(oa.location.x, 10.0);
        assert_eq!(oa.location.y, 20.0);
        assert_eq!(oa.location.z, 0.0); // Z not copied
    }

    #[test]
    fn copy_location_influence() {
        let (mut s, a, b) = make_test_scene();
        s.get_mut(a).unwrap().location = Vec3::ZERO;
        s.get_mut(b).unwrap().location = Vec3::new(10.0, 0.0, 0.0);

        let mut c = Constraint::new(ConstraintKind::CopyLocation {
            target: Some(b),
            axes: [true, true, true],
        });
        c.influence = 0.5;
        s.get_mut(a).unwrap().constraints.push(c);

        evaluate_constraints(&mut s);

        let oa = s.get(a).unwrap();
        assert!((oa.location.x - 5.0).abs() < 1e-4);
    }

    #[test]
    fn limit_location_constraint() {
        let (mut s, a, _) = make_test_scene();
        s.get_mut(a).unwrap().location = Vec3::new(15.0, -10.0, 3.0);

        let c = Constraint::new(ConstraintKind::LimitLocation {
            axes: [true, true, true],
            min: Vec3::new(-5.0, -5.0, 0.0),
            max: Vec3::new(5.0, 5.0, 10.0),
        });
        s.get_mut(a).unwrap().constraints.push(c);

        evaluate_constraints(&mut s);

        let oa = s.get(a).unwrap();
        assert_eq!(oa.location, Vec3::new(5.0, -5.0, 3.0));
    }

    #[test]
    fn damped_track_aims_axis() {
        let (mut s, a, b) = make_test_scene();
        s.get_mut(a).unwrap().location = Vec3::ZERO;
        s.get_mut(b).unwrap().location = Vec3::new(10.0, 0.0, 0.0); // +X direction

        let c = Constraint::new(ConstraintKind::DampedTrack {
            target: Some(b),
            axis: AimAxis::PosZ,
        });
        s.get_mut(a).unwrap().constraints.push(c);

        evaluate_constraints(&mut s);

        let oa = s.get(a).unwrap();
        let aimed = oa.quat() * AimAxis::PosZ.to_vec3();
        assert!((aimed.x - 1.0).abs() < 1e-3, "aimed={aimed:?}");
    }

    #[test]
    fn driver_evaluation() {
        let (mut s, a, b) = make_test_scene();
        s.get_mut(b).unwrap().rotation.y = 45.0; // lever rotated 45 deg

        let d = Driver {
            prop: "location.2".to_string(), // door opens along Z
            source: Some(b),
            source_prop: "rotation.1".to_string(),
            expr: "x * 2".to_string(),
            enabled: true,
        };
        s.get_mut(a).unwrap().drivers.push(d);

        evaluate_drivers(&mut s, 0.0);

        let oa = s.get(a).unwrap();
        assert_eq!(oa.location.z, 90.0);
    }

    #[test]
    fn driver_with_time() {
        let (mut s, a, _) = make_test_scene();
        s.fps = 24;

        let d = Driver {
            prop: "rotation.2".to_string(),
            source: None,
            source_prop: "".to_string(),
            expr: "t * 360".to_string(),
            enabled: true,
        };
        s.get_mut(a).unwrap().drivers.push(d);

        // At frame 24 (1 second)
        evaluate_drivers(&mut s, 24.0);

        let oa = s.get(a).unwrap();
        assert_eq!(oa.rotation.z, 360.0);
    }

    #[test]
    fn repeated_evaluation_does_not_drift() {
        let (mut s, a, b) = make_test_scene();
        s.get_mut(a).unwrap().location = Vec3::new(1.0, 0.0, 0.0);
        s.get_mut(b).unwrap().location = Vec3::new(10.0, 0.0, 0.0);
        let mut c = Constraint::new(ConstraintKind::CopyLocation { target: Some(b), axes: [true, true, true] });
        c.influence = 0.5;
        s.get_mut(a).unwrap().constraints.push(c);
        for _ in 0..5 {
            evaluate_constraints(&mut s);
        }
        assert!((s.get(a).unwrap().location.x - 5.5).abs() < 1e-4);
    }

    #[test]
    fn removing_constraints_restores_base() {
        let (mut s, a, b) = make_test_scene();
        s.get_mut(b).unwrap().location = Vec3::new(10.0, 0.0, 0.0);
        s.get_mut(a).unwrap().constraints.push(Constraint::new(ConstraintKind::CopyLocation { target: Some(b), axes: [true; 3] }));
        evaluate_constraints(&mut s);
        assert_eq!(s.get(a).unwrap().location.x, 10.0);
        s.get_mut(a).unwrap().constraints.clear();
        evaluate_constraints(&mut s);
        assert_eq!(s.get(a).unwrap().location.x, 0.0);
    }

    #[test]
    fn track_to_aims_axis_at_target() {
        let (mut s, a, b) = make_test_scene();
        s.get_mut(b).unwrap().location = Vec3::new(0.0, 5.0, 0.0);
        s.get_mut(a).unwrap().constraints.push(Constraint::new(ConstraintKind::TrackTo { target: Some(b), axis: AimAxis::PosY }));
        evaluate_constraints(&mut s);
        let aimed = s.get(a).unwrap().quat() * Vec3::Y;
        assert!((aimed - Vec3::Y).length() < 1e-3, "aimed={aimed:?}");
    }

    #[test]
    fn limit_rotation_and_scale_clamp() {
        let (mut s, a, _) = make_test_scene();
        {
            let o = s.get_mut(a).unwrap();
            o.rotation = Vec3::new(0.0, 0.0, 90.0);
            o.scale = Vec3::new(5.0, 1.0, 1.0);
            o.constraints.push(Constraint::new(ConstraintKind::LimitRotation {
                axes: [false, false, true],
                min_deg: Vec3::splat(-45.0),
                max_deg: Vec3::splat(45.0),
            }));
            o.constraints.push(Constraint::new(ConstraintKind::LimitScale {
                axes: [true, true, true],
                min: Vec3::splat(0.5),
                max: Vec3::splat(2.0),
            }));
        }
        evaluate_constraints(&mut s);
        let o = s.get(a).unwrap();
        assert!((signed_deg(o.rotation.z) - 45.0).abs() < 0.1, "rot={:?}", o.rotation);
        assert_eq!(o.scale.x, 2.0);
    }

    #[test]
    fn disabled_or_targetless_constraint_is_noop() {
        let (mut s, a, b) = make_test_scene();
        s.get_mut(b).unwrap().location = Vec3::new(3.0, 3.0, 3.0);
        let mut off = Constraint::new(ConstraintKind::CopyLocation { target: Some(b), axes: [true; 3] });
        off.enabled = false;
        let none = Constraint::new(ConstraintKind::CopyLocation { target: None, axes: [true; 3] });
        s.get_mut(a).unwrap().constraints.extend([off, none]);
        evaluate_constraints(&mut s);
        assert_eq!(s.get(a).unwrap().location, Vec3::ZERO);
    }

    #[test]
    fn bad_formula_leaves_property_untouched() {
        let (mut s, a, _) = make_test_scene();
        s.get_mut(a).unwrap().location.x = 7.0;
        s.get_mut(a).unwrap().drivers.push(Driver { prop: "location.0".into(), source: None, source_prop: String::new(), expr: "system(1)".into(), enabled: true });
        evaluate_drivers(&mut s, 0.0);
        assert_eq!(s.get(a).unwrap().location.x, 7.0);
    }

    #[test]
    fn old_objects_without_constraints_still_load() {
        let (s, a, _) = make_test_scene();
        let mut v = serde_json::to_value(s.get(a).unwrap()).unwrap();
        v.as_object_mut().unwrap().remove("constraints");
        v.as_object_mut().unwrap().remove("drivers");
        let o: Object = serde_json::from_value(v).unwrap();
        assert!(o.constraints.is_empty() && o.drivers.is_empty());
    }
}

// ---- Follow / look-at / shake (camera tools) -------------------------------
// Kept working alongside the constraint/driver system above: `follow`,
// `look_at` and `shake` are older per-object fields with their own panel.

/// Travel with another object, keeping a fixed world-space offset.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Follow {
    pub target: ObjId,
    #[serde(default)]
    pub offset: Vec3,
}

/// Which local axis turns toward the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aim {
    /// Cameras and lights look down their local -Z (Y stays up).
    NegZ,
    /// Other objects turn their front (-Y) toward it (Z stays up).
    Front,
}

pub fn aim_for(o: &Object) -> Aim {
    match o.kind {
        ObjKind::Camera(_) | ObjKind::Light(_) => Aim::NegZ,
        _ => Aim::Front,
    }
}

/// Rotation that makes `aim` point from `eye` toward `target`, keeping the
/// world Z axis up. `None` when the two points coincide.
pub fn look_rotation(eye: Vec3, target: Vec3, aim: Aim) -> Option<Quat> {
    let f = target - eye;
    if f.length_squared() < 1e-10 {
        return None;
    }
    let f = f.normalize();
    // Straight up or down: any "up" that is not parallel will do.
    let up = if f.cross(Vec3::Z).length_squared() < 1e-8 { Vec3::Y } else { Vec3::Z };
    let m = match aim {
        Aim::NegZ => {
            let z = -f;
            let x = up.cross(z).normalize();
            Mat3::from_cols(x, z.cross(x), z)
        }
        Aim::Front => {
            let y = -f;
            let x = y.cross(up).normalize();
            Mat3::from_cols(x, y, x.cross(y))
        }
    };
    Some(Quat::from_mat3(&m).normalize())
}

/// True if the object has anything that changes its evaluated transform.
pub fn has_rig(o: &Object) -> bool {
    o.look_at.is_some() || o.follow.is_some() || o.shake.is_on()
}

/// Ids an object depends on through its constraints.
pub fn targets(o: &Object) -> impl Iterator<Item = ObjId> {
    o.look_at.into_iter().chain(o.follow.map(|f| f.target))
}

/// Would `obj` depending on `target` create a loop (directly, through
/// parents or through other constraints)?
pub fn would_loop(scene: &Scene, obj: ObjId, target: ObjId) -> bool {
    let mut todo = vec![target];
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = todo.pop() {
        if id == obj {
            return true;
        }
        if seen.len() > 4096 || !seen.insert(id) {
            continue;
        }
        if let Some(o) = scene.get(id) {
            todo.extend(o.parent);
            todo.extend(targets(o));
            todo.extend(o.constraints.iter().filter_map(|c| c.kind.target()));
            todo.extend(o.attachments.iter().filter_map(|e| e.target));
        }
    }
    false
}

/// Applies follow, look-at and shake to `base` (the object's world matrix
/// from its own transform and parents). `target_world` resolves another
/// object's evaluated world matrix, or `None` if it is missing or would loop.
pub fn apply(o: &Object, base: Mat4, frame: f32, fps: f32, mut target_world: impl FnMut(ObjId) -> Option<Mat4>) -> Mat4 {
    let (scale, mut rot, mut pos) = base.to_scale_rotation_translation();
    if let Some(f) = o.follow {
        if let Some(t) = target_world(f.target) {
            pos = t.w_axis.truncate() + f.offset;
        }
    }
    if let Some(id) = o.look_at {
        if let Some(t) = target_world(id) {
            if let Some(q) = look_rotation(pos, t.w_axis.truncate(), aim_for(o)) {
                rot = q;
            }
        }
    }
    if o.shake.is_on() {
        let (dp, dq) = o.shake.offset(frame, fps, o.id);
        pos += rot * dp;
        rot = (rot * dq).normalize();
    }
    Mat4::from_scale_rotation_translation(scale, rot, pos)
}

#[cfg(test)]
mod follow_lookat_tests {
    use super::*;
    use crate::camera_fx::{Shake, ShakeStyle};
    use crate::scene::Camera;

    fn cam_scene() -> (Scene, ObjId, ObjId) {
        let mut s = Scene::default();
        let target = s.add(Object::new(0, "Target", ObjKind::Empty));
        let cam = s.add(Object::new(0, "Cam", ObjKind::Camera(Camera { fov_deg: 40.0, near: 0.1, far: 100.0, dof: Default::default(), format: None })));
        (s, cam, target)
    }

    #[test]
    fn camera_looks_down_neg_z_at_target() {
        let eye = Vec3::new(3.0, -4.0, 2.0);
        let target = Vec3::new(-1.0, 2.0, 0.5);
        let q = look_rotation(eye, target, Aim::NegZ).unwrap();
        let dir = q * Vec3::NEG_Z;
        assert!(dir.abs_diff_eq((target - eye).normalize(), 1e-5));
        // No roll: the camera's right axis stays level.
        assert!((q * Vec3::X).z.abs() < 1e-5);
        assert!((q * Vec3::Y).z > 0.0, "up stays up");
    }

    #[test]
    fn objects_turn_their_front() {
        let q = look_rotation(Vec3::ZERO, Vec3::new(5.0, 0.0, 0.0), Aim::Front).unwrap();
        assert!((q * Vec3::NEG_Y).abs_diff_eq(Vec3::X, 1e-5));
        assert!((q * Vec3::Z).abs_diff_eq(Vec3::Z, 1e-5));
    }

    #[test]
    fn straight_down_and_same_point() {
        let q = look_rotation(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Aim::NegZ).unwrap();
        assert!((q * Vec3::NEG_Z).abs_diff_eq(Vec3::NEG_Z, 1e-5));
        assert!(look_rotation(Vec3::ONE, Vec3::ONE, Aim::NegZ).is_none());
    }

    #[test]
    fn scene_world_matrix_uses_look_at_and_follow() {
        let (mut s, cam, target) = cam_scene();
        s.get_mut(target).unwrap().location = Vec3::new(2.0, 3.0, 1.0);
        let c = s.get_mut(cam).unwrap();
        c.location = Vec3::new(10.0, 0.0, 0.0);
        c.look_at = Some(target);
        let w = s.world_matrix(cam);
        let dir = w.transform_vector3(Vec3::NEG_Z).normalize();
        assert!(dir.abs_diff_eq((Vec3::new(2.0, 3.0, 1.0) - Vec3::new(10.0, 0.0, 0.0)).normalize(), 1e-4));

        s.get_mut(cam).unwrap().follow = Some(Follow { target, offset: Vec3::new(0.0, -6.0, 2.0) });
        let w = s.world_matrix(cam);
        assert!(w.w_axis.truncate().abs_diff_eq(Vec3::new(2.0, -3.0, 3.0), 1e-4));
        // The stored transform is untouched.
        assert_eq!(s.get(cam).unwrap().location, Vec3::new(10.0, 0.0, 0.0));
        assert_eq!(s.get(cam).unwrap().rotation, Vec3::ZERO);
    }

    #[test]
    fn follow_tracks_animated_target() {
        let (mut s, cam, target) = cam_scene();
        let t = s.get_mut(target).unwrap();
        t.key_props(&crate::scene::KEY_LOC, 1.0, crate::anim::Interp::Linear);
        t.location = Vec3::new(10.0, 0.0, 0.0);
        t.key_props(&crate::scene::KEY_LOC, 11.0, crate::anim::Interp::Linear);
        s.get_mut(cam).unwrap().follow = Some(Follow { target, offset: Vec3::new(0.0, 0.0, 1.0) });
        s.apply_animation(6.0);
        assert!(s.world_matrix(cam).w_axis.truncate().abs_diff_eq(Vec3::new(5.0, 0.0, 1.0), 1e-4));
    }

    #[test]
    fn loops_are_refused_and_harmless() {
        let (mut s, cam, target) = cam_scene();
        s.get_mut(cam).unwrap().look_at = Some(target);
        assert!(would_loop(&s, target, cam));
        assert!(!would_loop(&s, cam, target));
        // Even if a file has a loop, evaluation finishes.
        s.get_mut(target).unwrap().follow = Some(Follow { target: cam, offset: Vec3::ONE });
        let _ = s.world_matrix(cam);
        let _ = s.world_matrix(target);
        s.get_mut(cam).unwrap().look_at = Some(cam);
        assert!(s.world_matrix(cam).is_finite());
    }

    #[test]
    fn children_ride_along_with_shake() {
        let (mut s, cam, target) = cam_scene();
        s.get_mut(target).unwrap().parent = Some(cam);
        s.get_mut(target).unwrap().location = Vec3::new(0.0, 0.0, -2.0);
        s.get_mut(cam).unwrap().shake = Shake::preset(ShakeStyle::Earthquake, 1.0);
        s.apply_animation(17.0);
        let cw = s.world_matrix(cam);
        let tw = s.world_matrix(target);
        assert!(tw.abs_diff_eq(cw * Mat4::from_translation(Vec3::new(0.0, 0.0, -2.0)), 1e-4));
        assert!(!cw.abs_diff_eq(Mat4::IDENTITY, 1e-5), "the shake moved the camera");
        assert_eq!(s.get(cam).unwrap().location, Vec3::ZERO);
    }

    #[test]
    fn moving_a_shaken_object_does_not_bake_the_shake() {
        let (mut s, cam, _) = cam_scene();
        s.get_mut(cam).unwrap().shake = Shake::preset(ShakeStyle::Earthquake, 1.0);
        s.apply_animation(9.0);
        let w = s.world_matrix(cam);
        s.set_world_matrix(cam, Mat4::from_translation(Vec3::X) * w);
        let o = s.get(cam).unwrap();
        assert!(o.location.abs_diff_eq(Vec3::X, 1e-4), "{}", o.location);
        assert!(o.rotation.abs_diff_eq(Vec3::ZERO, 1e-3), "{}", o.rotation);
    }

    #[test]
    fn shake_is_keyable() {
        let (mut s, cam, _) = cam_scene();
        let c = s.get_mut(cam).unwrap();
        c.shake = Shake::preset(ShakeStyle::Handheld, 1.0);
        c.set_prop(crate::camera_fx::KEY_SHAKE_INTENSITY, 0.0);
        c.key_props(&[crate::camera_fx::KEY_SHAKE_INTENSITY], 1.0, crate::anim::Interp::Linear);
        c.set_prop(crate::camera_fx::KEY_SHAKE_INTENSITY, 2.0);
        c.key_props(&[crate::camera_fx::KEY_SHAKE_INTENSITY], 11.0, crate::anim::Interp::Linear);
        s.apply_animation(6.0);
        assert!((s.get(cam).unwrap().shake.intensity - 1.0).abs() < 1e-5);
        assert_eq!(s.get(cam).unwrap().get_prop(crate::camera_fx::KEY_SHAKE_SPEED), Some(1.0));
    }

    #[test]
    fn old_files_open_without_rigs() {
        let mut s = Scene::startup();
        let mut v: serde_json::Value = serde_json::from_str(&s.to_json()).unwrap();
        for o in v["objects"].as_array_mut().unwrap() {
            let m = o.as_object_mut().unwrap();
            m.remove("shake");
            m.remove("look_at");
            m.remove("follow");
        }
        let back = Scene::from_json(&v.to_string()).unwrap();
        assert!(back.objects.iter().all(|o| !has_rig(o)));
        s.objects[2].follow = Some(Follow { target: 1, offset: Vec3::ONE });
        assert_eq!(Scene::from_json(&s.to_json()).unwrap(), s);
    }
}
