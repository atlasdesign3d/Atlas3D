//! A tiny deterministic rigid-body solver: spheres, boxes and a ground plane.
//!
//! No physics engine dependency: semi-implicit Euler at a fixed step with
//! sequential-impulse contacts (restitution + Coulomb friction), solved in
//! scene order with a fixed iteration count, so the same scene always bakes
//! the same keys. Rotation is fully simulated (diagonal inertia tensors),
//! so boxes tumble and balls roll.
//!
//! Colliders come from the mesh bounds: meshes whose vertices sit on a
//! sphere become balls, everything else becomes a box. Units are metres,
//! the scene is Z-up and the ground plane (when enabled) is z = 0.

use crate::anim::Interp;
use crate::forces::{self, FieldSrc};
use crate::joints::{self, JointC};
use crate::mesh::Mesh;
use crate::scene::{ObjId, Scene};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

/// What the physics simulation does with an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BodyKind {
    /// Ignored by the simulation.
    #[default]
    None,
    /// Falls and collides; its motion can be baked to keyframes.
    Active,
    /// Fixed in place, but active bodies collide with it.
    Passive,
}

impl BodyKind {
    pub const ALL: [BodyKind; 3] = [BodyKind::None, BodyKind::Active, BodyKind::Passive];
    /// English name (also the translation key).
    pub fn name(self) -> &'static str {
        match self {
            BodyKind::None => "None",
            BodyKind::Active => "Active",
            BodyKind::Passive => "Passive",
        }
    }
}

/// Hand-off between keyframes and physics for one active body.
///
/// Before `release` the body follows its own keys (and acts as a solid,
/// immovable obstacle). At `release` physics takes over and keeps the
/// momentum the keys had at that moment. At `resume` the baked physics keys
/// stop and the original keys after that frame take over again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Handoff {
    #[serde(default)]
    pub release: Option<f32>,
    #[serde(default)]
    pub resume: Option<f32>,
}

impl Handoff {
    pub fn is_set(&self) -> bool {
        self.release.is_some() || self.resume.is_some()
    }
}

/// Linear and angular velocity (per second) that moves a body from one
/// pose to the next in `dt` seconds.
pub fn velocity_between(p0: Vec3, q0: Quat, p1: Vec3, q1: Quat, dt: f32) -> (Vec3, Vec3) {
    let dt = dt.max(1e-6);
    let mut dq = q1 * q0.inverse();
    if dq.w < 0.0 {
        dq = -dq;
    }
    let (axis, angle) = dq.to_axis_angle();
    let ang = if axis.is_finite() { axis * angle } else { Vec3::ZERO };
    ((p1 - p0) / dt, ang / dt)
}

/// Collider in world space, centered on the body's position.
#[derive(Clone, Copy, Debug)]
pub enum Collider {
    Sphere { r: f32 },
    Box { half: Vec3 },
}

/// One simulated body. Positions are world-space, of the collider center.
#[derive(Clone, Debug)]
pub struct Body {
    pub id: ObjId,
    pub active: bool,
    pub pos: Vec3,
    pub quat: Quat,
    pub vel: Vec3,
    pub angvel: Vec3,
    pub inv_mass: f32,
    /// Inverse of the diagonal inertia tensor (local space, world scale).
    pub inv_inertia: Vec3,
    pub collider: Collider,
    pub bounce: f32,
    pub friction: f32,
}

/// Substeps per frame (Unity's bake used 4 too).
pub const SUBSTEPS: u32 = 4;
const SOLVER_ITERS: u32 = 8;
/// Impacts slower than this do not bounce (avoids resting jitter).
const REST_THRESHOLD: f32 = 0.75;
/// Penetration below this is tolerated (also avoids jitter).
const SLOP: f32 = 0.002;

impl Body {
    pub(crate) fn inv_inertia_world(&self, v: Vec3) -> Vec3 {
        // I^-1 (world) = R * I^-1 (local) * R^T for a diagonal tensor.
        self.quat * (self.inv_inertia * (self.quat.inverse() * v))
    }
}

/// Pick a collider from a mesh: balls for ball-like meshes (their vertices
/// sit on a sphere), boxes otherwise. Cylinders and cones become boxes
/// (Unity used capsules; boxes are close enough for a tiny solver).
/// Returns the collider in local space plus the mesh-space center it is
/// offset by.
pub fn collider_for(mesh: &Mesh, scale: Vec3) -> (Collider, Vec3) {
    let (lo, hi) = mesh.bounds().unwrap_or((Vec3::splat(-0.5), Vec3::splat(0.5)));
    let center = (lo + hi) * 0.5;
    let size = ((hi - lo) * scale.abs()).max(Vec3::splat(0.01));
    if is_ball(mesh, center) {
        let r = mean_radius(mesh, center) * scale.abs().max_element().max(0.01);
        (Collider::Sphere { r }, center)
    } else {
        (Collider::Box { half: size * 0.5 }, center)
    }
}

fn mean_radius(mesh: &Mesh, center: Vec3) -> f32 {
    if mesh.verts.is_empty() {
        return 0.5;
    }
    mesh.verts.iter().map(|v| (*v - center).length()).sum::<f32>() / mesh.verts.len() as f32
}

/// True when the vertices and face centers are all about as far from the
/// center (a ball, not a box: a cube's corners are 73% further out than its
/// face centers, while a real ball is even all over).
fn is_ball(mesh: &Mesh, center: Vec3) -> bool {
    if mesh.verts.len() < 8 {
        return false;
    }
    let radii: Vec<f32> =
        mesh.verts.iter().map(|v| (*v - center).length()).chain(mesh.faces.iter().map(|f| (mesh.face_center(f) - center).length())).collect();
    let mean = (radii.iter().sum::<f32>() / radii.len() as f32).max(1e-6);
    let var = radii.iter().map(|r| (r - mean).powi(2)).sum::<f32>() / radii.len() as f32;
    var.sqrt() / mean < 0.12
}

/// Diagonal inertia tensor of a body with the given world-space size.
fn inertia(collider: Collider, mass: f32) -> Vec3 {
    match collider {
        Collider::Sphere { r } => Vec3::splat(0.4 * mass * r * r),
        Collider::Box { half } => {
            let s = half * 2.0;
            mass / 12.0 * Vec3::new(s.y * s.y + s.z * s.z, s.x * s.x + s.z * s.z, s.x * s.x + s.y * s.y)
        }
    }
    .max(Vec3::splat(1e-6))
}

#[derive(Clone, Copy, Debug)]
struct Contact {
    a: usize,
    /// None = the ground plane.
    b: Option<usize>,
    point: Vec3,
    /// From B toward A; A is pushed along it.
    normal: Vec3,
    pen: f32,
    bounce: f32,
    friction: f32,
    acc_n: f32,
    acc_t: Vec3,
}

fn body_point_velocity(b: &Body, p: Vec3) -> Vec3 {
    b.vel + b.angvel.cross(p - b.pos)
}

/// Extra things that act on the bodies during a step.
#[derive(Clone, Copy, Default)]
pub struct Extras<'a> {
    pub joints: &'a [JointC],
    pub fields: &'a [FieldSrc],
    /// Seconds into the animation (turbulence changes with it).
    pub time: f32,
}

/// One fixed simulation step for all bodies.
pub fn step(bodies: &mut [Body], gravity: Vec3, ground: bool, dt: f32) {
    step_with(bodies, gravity, ground, dt, &Extras::default());
}

/// A step with joints and force fields.
pub fn step_with(bodies: &mut [Body], gravity: Vec3, ground: bool, dt: f32, extras: &Extras) {
    for b in bodies.iter_mut().filter(|b| b.active) {
        b.vel += gravity * dt;
        if !extras.fields.is_empty() {
            b.vel += forces::accel(extras.fields, b.pos, extras.time) * dt;
        }
        // Mild damping so stacks settle; balls still roll for a long while.
        b.vel *= 1.0 / (1.0 + 0.02 * dt);
        b.angvel *= 1.0 / (1.0 + 0.1 * dt);
        // Gyroscopic term: w += I^-1 * (-w x (I w)) * dt.
        let inertia = Vec3::new(1.0 / b.inv_inertia.x, 1.0 / b.inv_inertia.y, 1.0 / b.inv_inertia.z);
        let w = b.quat.inverse() * b.angvel;
        let gyro = -w.cross(inertia * w) * b.inv_inertia;
        b.angvel += (b.quat * gyro) * dt;
        b.pos += b.vel * dt;
        // Quaternion integration: q += 0.5 * dt * (w, 0) * q.
        let wq = Quat::from_xyzw(b.angvel.x, b.angvel.y, b.angvel.z, 0.0);
        let dq = wq * b.quat;
        let k = 0.5 * dt;
        b.quat = Quat::from_xyzw(b.quat.x + k * dq.x, b.quat.y + k * dq.y, b.quat.z + k * dq.z, b.quat.w + k * dq.w).normalize();
    }
    let mut contacts = collide(bodies, ground);
    joints::apply_springs(bodies, extras.joints, dt);
    for _ in 0..SOLVER_ITERS {
        for c in contacts.iter_mut() {
            solve_contact(bodies, c);
        }
        joints::solve(bodies, extras.joints, dt);
    }
    // Positional correction (split from the impulses, like most small solvers).
    for c in contacts.iter() {
        let corr = (c.pen - SLOP).max(0.0) * 0.35 * c.normal;
        let (ia, ib) = (bodies[c.a].inv_mass, c.b.map(|b| bodies[b].inv_mass).unwrap_or(0.0));
        let sum = ia + ib;
        if sum <= 0.0 {
            continue;
        }
        bodies[c.a].pos += corr * (ia / sum);
        if let Some(b) = c.b {
            bodies[b].pos -= corr * (ib / sum);
        }
    }
}

/// Relative surface velocity at a contact (A minus B), plus the effective
/// mass along `dir` for an impulse applied there.
fn contact_velocity(bodies: &[Body], a: usize, b: Option<usize>, point: Vec3, dir: Vec3) -> (f32, f32) {
    let dv = body_point_velocity(&bodies[a], point) - b.map(|b| body_point_velocity(&bodies[b], point)).unwrap_or(Vec3::ZERO);
    let eff = |i: usize| {
        let r = point - bodies[i].pos;
        let rn = r.cross(dir);
        // (r x n) . I^-1 (r x n): always >= 0.
        bodies[i].inv_mass + rn.dot(bodies[i].inv_inertia_world(rn))
    };
    let denom = eff(a) + b.map(eff).unwrap_or(0.0);
    (dv.dot(dir), denom)
}

fn solve_contact(bodies: &mut [Body], c: &mut Contact) {
    // Normal impulse, but only while the surfaces approach: later solver
    // iterations must never pull a separating contact back (that would eat
    // every bounce). Friction refines every iteration instead.
    let (vn, denom_n) = contact_velocity(bodies, c.a, c.b, c.point, c.normal);
    if vn < 0.0 && denom_n > 1e-9 {
        // Restitution only for real impacts.
        let e = if vn < -REST_THRESHOLD { c.bounce } else { 0.0 };
        let d_jn = (-(1.0 + e) * vn / denom_n).max(0.0);
        c.acc_n += d_jn;
        apply(bodies, c.a, c.b, c.point, c.normal * d_jn);
    }
    // Friction, clamped to mu * accumulated normal impulse (Coulomb).
    let (vt_n, _) = contact_velocity(bodies, c.a, c.b, c.point, c.normal);
    let dv = body_point_velocity(&bodies[c.a], c.point) - c.b.map(|b| body_point_velocity(&bodies[b], c.point)).unwrap_or(Vec3::ZERO);
    let vt = dv - c.normal * vt_n;
    let speed = vt.length();
    if speed > 1e-6 {
        let t = vt / speed;
        let (_, denom_t) = contact_velocity(bodies, c.a, c.b, c.point, t);
        if denom_t > 1e-9 {
            let max_f = c.friction * c.acc_n;
            let d_jt = (-speed / denom_t).clamp(-max_f - c.acc_t.dot(t), max_f - c.acc_t.dot(t));
            c.acc_t += t * d_jt;
            apply(bodies, c.a, c.b, c.point, t * d_jt);
        }
    }
}

fn apply(bodies: &mut [Body], a: usize, b: Option<usize>, point: Vec3, j: Vec3) {
    bodies[a].vel += j * bodies[a].inv_mass;
    bodies[a].angvel += bodies[a].inv_inertia_world((point - bodies[a].pos).cross(j));
    if let Some(b) = b {
        bodies[b].vel -= j * bodies[b].inv_mass;
        bodies[b].angvel -= bodies[b].inv_inertia_world((point - bodies[b].pos).cross(j));
    }
}

fn collide(bodies: &[Body], ground: bool) -> Vec<Contact> {
    let mut out = Vec::new();
    for (i, a) in bodies.iter().enumerate() {
        if a.active && ground {
            push_ground(a, i, &mut out);
        }
        // Every pair with at least one active body collides, whatever the
        // scene order (a passive floor usually comes before what falls).
        for (j, b) in bodies.iter().enumerate().skip(i + 1) {
            if a.active || b.active {
                push_pair(a, b, i, j, &mut out);
            }
        }
    }
    out
}

fn mix(a: &Body, b: Option<&Body>) -> (f32, f32) {
    match b {
        Some(b) => (a.bounce.max(b.bounce), (a.friction * b.friction).sqrt()),
        None => (a.bounce, a.friction),
    }
}

fn push_ground(a: &Body, i: usize, out: &mut Vec<Contact>) {
    let (bounce, friction) = mix(a, None);
    let mut contact = |point: Vec3, pen: f32| {
        if pen > 0.0 {
            out.push(Contact { a: i, b: None, point, normal: Vec3::Z, pen, bounce, friction, acc_n: 0.0, acc_t: Vec3::ZERO });
        }
    };
    match a.collider {
        Collider::Sphere { r } => contact(Vec3::new(a.pos.x, a.pos.y, 0.0), r - a.pos.z),
        Collider::Box { half } => {
            for corner in box_corners(a.pos, a.quat, half) {
                contact(Vec3::new(corner.x, corner.y, 0.0), -corner.z);
            }
        }
    }
}

fn push_pair(a: &Body, b: &Body, i: usize, j: usize, out: &mut Vec<Contact>) {
    let (bounce, friction) = mix(a, Some(b));
    let mut contact = |point: Vec3, normal: Vec3, pen: f32| {
        if pen > 0.0 && normal.is_finite() {
            out.push(Contact { a: i, b: Some(j), point, normal, pen, bounce, friction, acc_n: 0.0, acc_t: Vec3::ZERO });
        }
    };
    match (a.collider, b.collider) {
        (Collider::Sphere { r: ra }, Collider::Sphere { r: rb }) => {
            let d = a.pos - b.pos;
            let dist = d.length();
            let n = if dist > 1e-6 { d / dist } else { Vec3::X };
            contact((a.pos + b.pos) * 0.5, n, ra + rb - dist);
        }
        (Collider::Sphere { r }, Collider::Box { half }) => {
            sphere_box(a.pos, r, b, half, false, &mut contact);
        }
        (Collider::Box { half }, Collider::Sphere { r }) => {
            // Note the flipped normal: it must point from B toward A.
            sphere_box(b.pos, r, a, half, true, &mut contact);
        }
        (Collider::Box { half: ha }, Collider::Box { half: hb }) => {
            // Corner sampling both ways: good enough for stacking, and cheap.
            let mut added = 0;
            for p in box_corners(a.pos, a.quat, ha).into_iter().map(|p| (p, false)).chain(box_corners(b.pos, b.quat, hb).map(|p| (p, true))) {
                if added >= 8 {
                    break;
                }
                let hit = if p.1 { inside_box(p.0, a.pos, a.quat, ha).map(|(n, pen)| (-n, pen)) } else { inside_box(p.0, b.pos, b.quat, hb) };
                if let Some((n, pen)) = hit {
                    contact(p.0, n, pen);
                    added += 1;
                }
            }
        }
    }
}

/// Sphere (A) against box (B). When `flip`, A and B are swapped and the
/// normal is negated so it still points from B toward A.
fn sphere_box(
    center: Vec3,
    r: f32,
    bx: &Body,
    half: Vec3,
    flip: bool,
    contact: &mut impl FnMut(Vec3, Vec3, f32),
) {
    let local = bx.quat.inverse() * (center - bx.pos);
    let clamped = local.clamp(-half, half);
    let d = local - clamped;
    let (n_local, pen) = if d.length_squared() > 1e-12 {
        let dist = d.length();
        (d / dist, r - dist)
    } else {
        // Center inside the box: push out along the least-penetration axis.
        let depths = half - clamped.abs();
        if depths.x < depths.y && depths.x < depths.z {
            (Vec3::X * sgn(clamped.x), depths.x + r)
        } else if depths.y < depths.z {
            (Vec3::Y * sgn(clamped.y), depths.y + r)
        } else {
            (Vec3::Z * sgn(clamped.z), depths.z + r)
        }
    };
    let mut n = (bx.quat * n_local).normalize_or(Vec3::Z);
    if flip {
        n = -n;
    }
    contact(center - n * r * if flip { -1.0 } else { 1.0 }, n, pen);
}

/// If `p` is inside the box, the world-space push-out normal (pointing out
/// of the box) and penetration depth.
fn inside_box(p: Vec3, center: Vec3, quat: Quat, half: Vec3) -> Option<(Vec3, f32)> {
    let local = quat.inverse() * (p - center);
    let depths = half - local.abs();
    if depths.x < 0.0 || depths.y < 0.0 || depths.z < 0.0 {
        return None;
    }
    let n_local = if depths.x < depths.y && depths.x < depths.z {
        Vec3::X * sgn(local.x)
    } else if depths.y < depths.z {
        Vec3::Y * sgn(local.y)
    } else {
        Vec3::Z * sgn(local.z)
    };
    let pen = depths.x.min(depths.y).min(depths.z);
    Some(((quat * n_local).normalize_or(Vec3::Z), pen))
}

/// Sign that never returns 0 (for push-out axes).
fn sgn(v: f32) -> f32 {
    if v < 0.0 {
        -1.0
    } else {
        1.0
    }
}

fn box_corners(center: Vec3, quat: Quat, half: Vec3) -> [Vec3; 8] {
    let mut out = [Vec3::ZERO; 8];
    for (i, slot) in out.iter_mut().enumerate() {
        let l = Vec3::new(
            if i & 1 == 0 { -half.x } else { half.x },
            if i & 2 == 0 { -half.y } else { half.y },
            if i & 4 == 0 { -half.z } else { half.z },
        );
        *slot = center + quat * l;
    }
    out
}

// ------------------------------------------------------------------ baking

/// Simulate from `start` to `end` (inclusive) and store every active body's
/// position and rotation as linear keyframes, so the result scrubs, plays
/// and renders like any animation. Returns the number of baked objects.
/// The simulation always starts from the poses at `start`, so re-baking the
/// same frames gives the same keys.
pub fn bake_to_keys(scene: &mut Scene, start: i32, end: i32) -> Result<usize, String> {
    let fps = scene.fps.max(1) as f32;
    let dt = 1.0 / (fps * SUBSTEPS as f32);
    // Initial poses: the scene as it looks on the start frame.
    let mut posed = scene.clone();
    posed.apply_animation(start as f32);
    struct Baked {
        body: Body,
        center: Vec3,
        scale: Vec3,
        parent_world: glam::Mat4,
        handoff: Handoff,
        /// Mass properties while the keys still drive the body.
        inv_mass: f32,
        inv_inertia: Vec3,
        /// Pose on the previous frame, to measure the keyed momentum.
        prev: (Vec3, Quat),
    }
    let mut baked: Vec<Baked> = Vec::new();
    for o in posed.objects.iter().filter(|o| o.visible) {
        if o.physics != BodyKind::Active && o.physics != BodyKind::Passive {
            continue;
        }
        // Soft bodies and fluids have their own solvers.
        if o.sim.soft.is_some() || o.sim.fluid.is_some() {
            continue;
        }
        let Some(mesh) = posed.evaluated_mesh(o.id, start as f32) else { continue };
        let world = posed.world_matrix(o.id);
        let (scale, quat, origin) = world.to_scale_rotation_translation();
        let (collider, center) = collider_for(&mesh, scale);
        let mass = o.mass.max(0.01);
        let active = o.physics == BodyKind::Active;
        baked.push(Baked {
            body: Body {
                id: o.id,
                active,
                pos: origin + quat * (scale * center),
                quat,
                vel: Vec3::ZERO,
                angvel: Vec3::ZERO,
                inv_mass: if active { 1.0 / mass } else { 0.0 },
                inv_inertia: if active { Vec3::ONE / inertia(collider, mass) } else { Vec3::ZERO },
                collider,
                bounce: o.bounciness.clamp(0.0, 1.0),
                friction: o.friction.clamp(0.0, 2.0),
            },
            center,
            scale,
            parent_world: posed.parent_matrix(o.id),
            handoff: if active { o.handoff } else { Handoff::default() },
            inv_mass: if active { 1.0 / mass } else { 0.0 },
            inv_inertia: if active { Vec3::ONE / inertia(collider, mass) } else { Vec3::ZERO },
            prev: (origin + quat * (scale * center), quat),
        });
    }
    if !baked.iter().any(|b| b.body.active) {
        return Err("no active body".into());
    }
    let gravity = scene.gravity;
    let ground = scene.physics_ground;
    let has_handoff = baked.iter().any(|b| b.handoff.release.is_some());
    // Keyed motion one frame before the start, to hand its momentum over.
    if has_handoff {
        let mut before = scene.clone();
        before.apply_animation((start - 1) as f32);
        for b in baked.iter_mut().filter(|b| b.handoff.release.is_some()) {
            let (s, q, o) = before.world_matrix(b.body.id).to_scale_rotation_translation();
            b.prev = (o + q * (s * b.center), q);
        }
    }
    // Bodies that start under key control are immovable until released.
    for b in baked.iter_mut().filter(|b| b.handoff.release.is_some_and(|r| r.round() as i32 > start)) {
        b.body.active = false;
        b.body.inv_mass = 0.0;
        b.body.inv_inertia = Vec3::ZERO;
    }
    let mut bodies: Vec<Body> = baked.iter().map(|b| b.body.clone()).collect();
    let joints = joints::compile(&posed, &bodies);
    let has_fields = posed.objects.iter().any(|o| o.sim.field.is_some());
    // Window of frames in which each body's keys come from the simulation.
    let window = |b: &Baked| -> (i32, i32) {
        let from = b.handoff.release.map_or(start, |r| (r.round() as i32).max(start));
        let to = b.handoff.resume.map_or(end, |r| (r.round() as i32).min(end));
        (from, to)
    };
    for b in &baked {
        if b.inv_mass == 0.0 {
            continue;
        }
        let (from, to) = window(b);
        if let Some(o) = scene.get_mut(b.body.id) {
            for path in crate::scene::KEY_LOC.iter().chain(crate::scene::KEY_ROT.iter()) {
                if let Some(c) = o.action.curves.get_mut(*path) {
                    c.keys.retain(|k| k.frame < from as f32 - 0.5 || k.frame > to as f32 + 0.5);
                }
            }
        }
    }
    for f in start..=end {
        if has_handoff && f > start {
            posed.apply_animation(f as f32);
        }
        if f > start {
            // Fields may be animated: look at them on every frame.
            if !has_handoff {
                posed.apply_animation(f as f32);
            }
            let fields = if has_fields { forces::sources(&posed) } else { Vec::new() };
            for sub in 0..SUBSTEPS {
                let time = ((f - 1 - start) as f32 + sub as f32 / SUBSTEPS as f32) / fps;
                step_with(&mut bodies, gravity, ground, dt, &Extras { joints: &joints, fields: &fields, time });
            }
        }
        if has_handoff {
            for (b, body) in baked.iter_mut().zip(bodies.iter_mut()) {
                let Some(release) = b.handoff.release else { continue };
                let release = release.round() as i32;
                if f > release || (f == release && body.active) {
                    continue;
                }
                // Still under key control: follow the keys this frame.
                let (s, q, o) = posed.world_matrix(body.id).to_scale_rotation_translation();
                let (pos, quat) = (o + q * (s * b.center), q);
                let (v, w) = velocity_between(b.prev.0, b.prev.1, pos, quat, 1.0 / fps);
                body.pos = pos;
                body.quat = quat;
                b.prev = (pos, quat);
                if f == release {
                    // Physics takes over carrying the keyed momentum.
                    body.active = true;
                    body.inv_mass = b.inv_mass;
                    body.inv_inertia = b.inv_inertia;
                    body.vel = v;
                    body.angvel = w;
                }
            }
        }
        for (b, body) in baked.iter().zip(&bodies) {
            if b.inv_mass == 0.0 {
                continue;
            }
            if b.handoff.is_set() {
                let (from, to) = window(b);
                if f < from || f > to {
                    continue;
                }
            }
            let origin = body.pos - body.quat * (b.scale * b.center);
            let world = glam::Mat4::from_scale_rotation_translation(b.scale, body.quat, origin);
            let local = b.parent_world.inverse() * world;
            // `set_local_matrix` keeps the euler angles near the previous
            // frame's, so the baked curve has no 360° jumps.
            if let Some(o) = scene.get_mut(body.id) {
                o.set_local_matrix(local);
                o.key_props(&crate::scene::KEY_LOC, f as f32, Interp::Linear);
                o.key_props(&crate::scene::KEY_ROT, f as f32, Interp::Linear);
            }
        }
    }
    Ok(baked.iter().filter(|b| b.inv_mass > 0.0).count())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;
    use crate::scene::{Object, ObjKind};

    fn ball_body() -> Body {
        let mesh = primitives::uv_sphere(16, 8, 1.0);
        let (collider, center) = collider_for(&mesh, Vec3::ONE);
        assert!(matches!(collider, Collider::Sphere { .. }), "a sphere mesh must become a ball");
        let mass = 1.0;
        Body {
            id: 1,
            active: true,
            pos: Vec3::new(0.0, 0.0, 5.0) + center,
            quat: Quat::IDENTITY,
            vel: Vec3::ZERO,
            angvel: Vec3::ZERO,
            inv_mass: 1.0,
            inv_inertia: Vec3::ONE / inertia(collider, mass),
            collider,
            bounce: 0.0,
            friction: 0.5,
        }
    }

    fn box_body() -> Body {
        let mesh = primitives::cube(2.0);
        let (collider, center) = collider_for(&mesh, Vec3::ONE);
        assert!(matches!(collider, Collider::Box { .. }), "a cube mesh must become a box");
        assert!(center.length() < 1e-6);
        let mass = 2.0;
        Body {
            id: 2,
            active: true,
            pos: Vec3::new(0.0, 0.0, 5.0),
            quat: Quat::IDENTITY,
            vel: Vec3::ZERO,
            angvel: Vec3::ZERO,
            inv_mass: 1.0 / mass,
            inv_inertia: Vec3::ONE / inertia(collider, mass),
            collider,
            bounce: 0.2,
            friction: 0.6,
        }
    }

    fn run(bodies: Vec<Body>, secs: f32) -> Vec<Body> {
        run_ground(bodies, secs, true)
    }

    fn run_ground(mut bodies: Vec<Body>, secs: f32, ground: bool) -> Vec<Body> {
        let dt = 1.0 / (24.0 * SUBSTEPS as f32);
        let n = (secs / dt).round() as usize;
        for _ in 0..n {
            step(&mut bodies, Vec3::new(0.0, 0.0, -9.81), ground, dt);
        }
        bodies
    }

    #[test]
    fn ball_falls_and_rests_on_ground() {
        let bodies = run(vec![ball_body()], 3.0);
        let b = &bodies[0];
        // Resting contact: center one radius above the ground, barely moving.
        assert!((b.pos.z - 1.0).abs() < 0.05, "z = {}", b.pos.z);
        assert!(b.vel.length() < 0.3, "v = {}", b.vel.length());
        assert!(b.pos.z >= 1.0 - 0.01, "must not sink: z = {}", b.pos.z);
    }

    #[test]
    fn box_lands_without_sinking() {
        let bodies = run(vec![box_body()], 3.0);
        let b = &bodies[0];
        assert!((b.pos.z - 1.0).abs() < 0.08, "z = {}", b.pos.z);
        // Every corner stays above the ground (minus a hair of slop).
        if let Collider::Box { half } = b.collider {
            for c in box_corners(b.pos, b.quat, half) {
                assert!(c.z > -0.02, "corner under the ground: {c}");
            }
        }
    }

    #[test]
    fn bouncy_ball_bounces() {
        let mut b = ball_body();
        b.bounce = 0.85;
        let mut bodies = vec![b];
        let dt = 1.0 / (24.0 * SUBSTEPS as f32);
        let mut touched = false;
        let mut apex = 0.0f32;
        for _ in 0..(4.0 / dt) as usize {
            step(&mut bodies, Vec3::new(0.0, 0.0, -9.81), true, dt);
            if bodies[0].pos.z < 1.2 {
                touched = true;
            }
            if touched {
                apex = apex.max(bodies[0].pos.z);
            }
        }
        assert!(touched);
        // e=0.85 from 5 m should come back up well above 2 m (ideal: 3.6 m).
        assert!(apex > 2.0, "apex = {apex}");
    }

    #[test]
    fn boxes_stack_on_a_passive_box() {
        let mut floor = box_body();
        floor.id = 10;
        floor.active = false;
        floor.inv_mass = 0.0;
        floor.inv_inertia = Vec3::ZERO;
        if let Collider::Box { half } = &mut floor.collider {
            *half = Vec3::new(5.0, 5.0, 0.5);
        }
        floor.pos = Vec3::new(0.0, 0.0, -0.5); // top face at z = 0
        let top = box_body();
        // No ground plane: only the passive box can hold the top one up.
        let bodies = run_ground(vec![floor, top], 3.0, false);
        let z = bodies[1].pos.z;
        assert!((z - 1.0).abs() < 0.1, "stacked box z = {z}");
    }

    #[test]
    fn active_lands_on_passive_whatever_the_order() {
        // A raised platform: the ground plane cannot mask a missed pair,
        // and the passive body comes first (the natural scene order).
        let mut platform = box_body();
        platform.id = 10;
        platform.active = false;
        platform.inv_mass = 0.0;
        platform.inv_inertia = Vec3::ZERO;
        if let Collider::Box { half } = &mut platform.collider {
            *half = Vec3::new(4.0, 4.0, 0.5);
        }
        platform.pos = Vec3::new(0.0, 0.0, 1.5); // top face at z = 2
        let mut top = box_body();
        top.pos = Vec3::new(0.5, 0.0, 5.0);
        for bodies in [vec![platform.clone(), top.clone()], vec![top, platform]] {
            let bodies = run(bodies, 3.0);
            let z = bodies.iter().find(|b| b.active).unwrap().pos.z;
            assert!((z - 3.0).abs() < 0.15, "box on platform z = {z}");
        }
    }

    #[test]
    fn friction_stops_sliding() {
        let mut sliding = box_body();
        sliding.pos = Vec3::new(0.0, 0.0, 1.0);
        sliding.vel = Vec3::new(5.0, 0.0, 0.0);
        sliding.friction = 1.0;
        sliding.bounce = 0.0;
        let bodies = run(vec![sliding], 3.0);
        assert!(bodies[0].vel.length() < 0.5, "still sliding: {}", bodies[0].vel.length());
        assert!((bodies[0].pos.z - 1.0).abs() < 0.1, "left the ground: z = {}", bodies[0].pos.z);
        // Without friction it keeps going (minus a hair of air damping).
        let mut slick = box_body();
        slick.pos = Vec3::new(0.0, 0.0, 1.0);
        slick.vel = Vec3::new(5.0, 0.0, 0.0);
        slick.friction = 0.0;
        slick.bounce = 0.0;
        let bodies = run(vec![slick], 3.0);
        assert!(bodies[0].vel.x > 4.0, "frictionless box slowed: {}", bodies[0].vel.x);
    }

    #[test]
    fn simulation_is_deterministic() {
        let scene = || {
            let mut a = ball_body();
            a.pos.x = -2.0;
            a.vel = Vec3::new(3.0, 0.5, 0.0);
            a.bounce = 0.6;
            let mut b = box_body();
            b.pos.x = 2.0;
            b.vel = Vec3::new(-2.0, -0.3, 1.0);
            b.angvel = Vec3::new(0.0, 3.0, 1.0);
            vec![a, b]
        };
        let r1 = run(scene(), 2.0);
        let r2 = run(scene(), 2.0);
        for (a, b) in r1.iter().zip(&r2) {
            assert_eq!(a.pos, b.pos);
            assert_eq!(a.vel, b.vel);
            assert_eq!(a.quat.to_array(), b.quat.to_array());
        }
    }

    #[test]
    fn bake_writes_linear_keys() {
        let mut scene = Scene::default();
        let mut cube = Object::new(0, "Cube", ObjKind::Mesh(crate::mesh::MeshRef::new(primitives::cube(2.0))));
        cube.location = Vec3::new(0.0, 0.0, 5.0);
        cube.physics = BodyKind::Active;
        scene.add(cube);
        scene.frame_start = 1;
        scene.frame_end = 10;
        let n = bake_to_keys(&mut scene, 1, 10).unwrap();
        assert_eq!(n, 1);
        let o = &scene.objects[0];
        let c = &o.action.curves["location.2"];
        assert_eq!(c.keys.len(), 10);
        assert!(c.keys.iter().all(|k| k.interp == Interp::Linear));
        assert!(c.keys.first().unwrap().value > c.keys.last().unwrap().value, "the cube must fall");
        // Re-baking gives the same keys.
        let first = c.keys.clone();
        bake_to_keys(&mut scene, 1, 10).unwrap();
        assert_eq!(first, scene.objects[0].action.curves["location.2"].keys);
    }

    fn keyed_cube() -> Scene {
        let mut scene = Scene::default();
        let mut cube = Object::new(0, "Cube", ObjKind::Mesh(crate::mesh::MeshRef::new(primitives::cube(2.0))));
        cube.location = Vec3::new(0.0, 0.0, 10.0);
        cube.physics = BodyKind::Active;
        cube.key_props(&crate::scene::KEY_LOC, 1.0, Interp::Linear);
        cube.location = Vec3::new(10.0, 0.0, 10.0);
        cube.key_props(&crate::scene::KEY_LOC, 11.0, Interp::Linear);
        cube.location = Vec3::new(0.0, 0.0, 10.0);
        // Original key far in the future: keys take over again there.
        cube.key_props(&crate::scene::KEY_LOC, 40.0, Interp::Linear);
        scene.add(cube);
        scene.frame_start = 1;
        scene.frame_end = 40;
        scene
    }

    #[test]
    fn keys_hand_over_to_physics_and_back() {
        let mut scene = keyed_cube();
        scene.objects[0].handoff = Handoff { release: Some(6.0), resume: Some(25.0) };
        assert_eq!(bake_to_keys(&mut scene, 1, 40).unwrap(), 1);
        let x = &scene.objects[0].action.curves["location.0"];
        let z = &scene.objects[0].action.curves["location.2"];
        // Before the release the original keys are untouched (linear x).
        assert!((x.eval(3.0).unwrap() - 2.0).abs() < 1e-3);
        assert!((z.eval(3.0).unwrap() - 10.0).abs() < 1e-3);
        // At the release the pose is the keyed one, and the keyed momentum
        // (1 m per frame along +x) carries on while the body falls.
        assert!((x.eval(6.0).unwrap() - 5.0).abs() < 0.05);
        assert!(x.eval(10.0).unwrap() > 8.5, "momentum lost: {}", x.eval(10.0).unwrap());
        assert!(z.eval(20.0).unwrap() < 9.5, "the body must fall once released");
        // Physics keys stop at the resume frame; the original key at 40 is kept
        // and nothing is baked between them.
        assert!(x.keys.iter().all(|k| k.frame <= 25.5 || (k.frame - 40.0).abs() < 0.5));
        assert!(x.keys.iter().any(|k| (k.frame - 40.0).abs() < 0.5));
        assert!(x.keys.iter().any(|k| (k.frame - 25.0).abs() < 0.5));
        // Deterministic: baking again gives the same keys.
        let first = x.keys.clone();
        bake_to_keys(&mut scene, 1, 40).unwrap();
        assert_eq!(first, scene.objects[0].action.curves["location.0"].keys);
    }

    #[test]
    fn handoff_survives_save_and_old_files_open() {
        let mut scene = keyed_cube();
        scene.objects[0].handoff = Handoff { release: Some(6.0), resume: None };
        let json = serde_json::to_string(&scene).unwrap();
        let back: Scene = serde_json::from_str(&json).unwrap();
        assert_eq!(back.objects[0].handoff.release, Some(6.0));
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v["objects"][0].as_object_mut().unwrap().remove("handoff");
        let old: Scene = serde_json::from_value(v).unwrap();
        assert!(!old.objects[0].handoff.is_set());
    }

    #[test]
    fn velocity_between_poses() {
        let q1 = Quat::from_rotation_z(0.5);
        let (v, w) = velocity_between(Vec3::ZERO, Quat::IDENTITY, Vec3::X, q1, 0.5);
        assert!((v - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-5);
        assert!((w - Vec3::new(0.0, 0.0, 1.0)).length() < 1e-4, "{w}");
    }

    #[test]
    fn bake_needs_an_active_body() {
        let mut scene = Scene::default();
        assert!(bake_to_keys(&mut scene, 1, 5).is_err());
    }

    #[test]
    fn old_files_load_without_physics_fields() {
        let json = r#"{"version":1,"objects":[{"id":1,"name":"Cube","kind":{"Mesh":{"verts":[[0,0,0]],"faces":[]}},"location":[0,0,0],"rotation":[0,0,0],"scale":[1,1,1]}],"next_id":2,"frame_start":1,"frame_end":120,"fps":24,"active_camera":null}"#;
        let s = Scene::from_json(json).unwrap();
        assert_eq!(s.objects[0].physics, BodyKind::None);
        assert_eq!(s.gravity, Vec3::new(0.0, 0.0, -9.81));
        assert!(s.physics_ground);
    }
}
