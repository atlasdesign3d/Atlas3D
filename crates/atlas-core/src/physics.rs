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
use glam::{Mat3, Quat, Vec3};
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
    let n = mesh.verts.len() + mesh.faces.len();
    if mesh.verts.len() < 8 || n == 0 {
        return false;
    }
    let mut sum = 0.0f32;
    for v in &mesh.verts {
        sum += (*v - center).length();
    }
    for f in &mesh.faces {
        sum += (mesh.face_center(f) - center).length();
    }
    let mean = (sum / n as f32).max(1e-6);
    let mut var_sum = 0.0f32;
    for v in &mesh.verts {
        let d = (*v - center).length() - mean;
        var_sum += d * d;
    }
    for f in &mesh.faces {
        let d = (mesh.face_center(f) - center).length() - mean;
        var_sum += d * d;
    }
    (var_sum / n as f32).sqrt() / mean < 0.12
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
    ra: Vec3,
    rb: Vec3,
    local_a: Vec3,
    local_b: Vec3,
    /// From B toward A; A is pushed along it.
    normal: Vec3,
    pen: f32,
    pre_vn: f32,
    bounce: f32,
    friction: f32,
    denom_n: f32,
    acc_n: f32,
    acc_t: Vec3,
    lambda_n: f32,
    lambda_t: f32,
}

#[derive(Clone, Copy)]
struct BodyCache {
    rot: Mat3,
    inv_i_world: Mat3,
    aabb_min: Vec3,
    aabb_max: Vec3,
}

#[derive(Default)]
struct StepScratch {
    caches: Vec<BodyCache>,
    contacts: Vec<Contact>,
    order: Vec<usize>,
    pairs: Vec<(usize, usize)>,
    prev_pos: Vec<Vec3>,
    prev_quat: Vec<Quat>,
    manifold: Vec<crate::xpbd::Contact>,
}

const XPBD_SUBSTEPS: usize = 2;
const XPBD_POS_ITERS: usize = 2;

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
    let mut scratch = StepScratch::default();
    step_with_scratch(bodies, gravity, ground, dt, extras, &mut scratch);
}

fn build_caches(bodies: &[Body], caches: &mut Vec<BodyCache>) {
    caches.clear();
    caches.reserve(bodies.len());
    for b in bodies.iter() {
        let rot = Mat3::from_quat(b.quat);
        let inv_i_world = if b.active {
            let scaled = Mat3::from_cols(
                rot.x_axis * b.inv_inertia.x,
                rot.y_axis * b.inv_inertia.y,
                rot.z_axis * b.inv_inertia.z,
            );
            scaled * rot.transpose()
        } else {
            Mat3::ZERO
        };
        let ext = match b.collider {
            Collider::Sphere { r } => Vec3::splat(r),
            Collider::Box { half } => {
                rot.x_axis.abs() * half.x + rot.y_axis.abs() * half.y + rot.z_axis.abs() * half.z
            }
        };
        caches.push(BodyCache {
            rot,
            inv_i_world,
            aabb_min: b.pos - ext,
            aabb_max: b.pos + ext,
        });
    }
}

fn integrate_predict(bodies: &mut [Body], gravity: Vec3, dt: f32, fields: &[FieldSrc], time: f32) {
    let g_dt = gravity * dt;
    let lin_damp = 1.0 / (1.0 + 0.02 * dt);
    let ang_damp = 1.0 / (1.0 + 0.1 * dt);
    let half_dt = 0.5 * dt;
    let has_fields = !fields.is_empty();
    for b in bodies.iter_mut() {
        if !b.active {
            continue;
        }
        b.vel += g_dt;
        if has_fields {
            b.vel += forces::accel(fields, b.pos, time) * dt;
        }
        // Mild damping so stacks settle; balls still roll for a long while.
        b.vel *= lin_damp;
        b.angvel *= ang_damp;
        // Gyroscopic term: w += I^-1 * (-w x (I w)) * dt.
        let inertia = Vec3::new(1.0 / b.inv_inertia.x, 1.0 / b.inv_inertia.y, 1.0 / b.inv_inertia.z);
        let w = b.quat.conjugate() * b.angvel;
        let gyro = -w.cross(inertia * w) * b.inv_inertia;
        b.angvel += (b.quat * gyro) * dt;
        b.pos += b.vel * dt;
        // Quaternion integration: q += 0.5 * dt * (w, 0) * q.
        let wq = Quat::from_xyzw(b.angvel.x, b.angvel.y, b.angvel.z, 0.0);
        let dq = wq * b.quat;
        b.quat = Quat::from_xyzw(
            b.quat.x + half_dt * dq.x,
            b.quat.y + half_dt * dq.y,
            b.quat.z + half_dt * dq.z,
            b.quat.w + half_dt * dq.w,
        )
        .normalize();
    }
}

#[inline]
fn split_body_pair(bodies: &mut [Body], a: usize, b: usize) -> (&mut Body, &mut Body) {
    assert_ne!(a, b);
    if a < b {
        let (lo, hi) = bodies.split_at_mut(b);
        (&mut lo[a], &mut hi[0])
    } else {
        let (lo, hi) = bodies.split_at_mut(a);
        (&mut hi[0], &mut lo[b])
    }
}

fn solve_xpbd_contact_pos(
    bodies: &mut [Body],
    prev_pos: &[Vec3],
    prev_quat: &[Quat],
    c: &mut Contact,
    h: f32,
) {
    let ra = bodies[c.a].quat * c.local_a;
    let pa = bodies[c.a].pos + ra;
    let (pb, rb) = match c.b {
        Some(bi) => {
            let r = bodies[bi].quat * c.local_b;
            (bodies[bi].pos + r, r)
        }
        None => (c.local_b, Vec3::ZERO),
    };
    let pen = (pb - pa).dot(c.normal);
    if pen <= 0.0 {
        return;
    }
    let ii_a = if bodies[c.a].active {
        crate::xpbd::inv_inertia_world_mat(bodies[c.a].quat, bodies[c.a].inv_inertia)
    } else {
        Mat3::ZERO
    };
    let dl = if let Some(bi) = c.b {
        let (ba, bb) = split_body_pair(bodies, c.a, bi);
        let ii_b = if bb.active {
            crate::xpbd::inv_inertia_world_mat(bb.quat, bb.inv_inertia)
        } else {
            Mat3::ZERO
        };
        crate::xpbd::solve_rigid_positional_constraint(
            &mut ba.pos,
            &mut ba.quat,
            ba.inv_mass,
            ii_a,
            ra,
            Some((&mut bb.pos, &mut bb.quat, bb.inv_mass, ii_b, rb)),
            c.normal,
            -pen,
            0.0,
            h,
            &mut c.lambda_n,
            true,
        )
    } else {
        let ba = &mut bodies[c.a];
        crate::xpbd::solve_rigid_positional_constraint(
            &mut ba.pos,
            &mut ba.quat,
            ba.inv_mass,
            ii_a,
            ra,
            None,
            c.normal,
            -pen,
            0.0,
            h,
            &mut c.lambda_n,
            true,
        )
    };

    if dl <= 0.0 || c.friction <= 0.0 {
        return;
    }

    // Static friction positional resistance (Müller 2020 §3.5).
    let ra_now = bodies[c.a].quat * c.local_a;
    let pa_now = bodies[c.a].pos + ra_now;
    let pa_prev = prev_pos[c.a] + prev_quat[c.a] * c.local_a;
    let (pb_now, pb_prev, rb_now) = match c.b {
        Some(bi) => {
            let r = bodies[bi].quat * c.local_b;
            (bodies[bi].pos + r, prev_pos[bi] + prev_quat[bi] * c.local_b, r)
        }
        None => (c.local_b, c.local_b, Vec3::ZERO),
    };
    let dp = (pa_now - pa_prev) - (pb_now - pb_prev);
    let dp_t = dp - c.normal * dp.dot(c.normal);
    let dp_t_len = dp_t.length();
    if dp_t_len <= 1e-8 {
        return;
    }
    let t_dir = dp_t / dp_t_len;
    let ii_a2 = if bodies[c.a].active {
        crate::xpbd::inv_inertia_world_mat(bodies[c.a].quat, bodies[c.a].inv_inertia)
    } else {
        Mat3::ZERO
    };
    let w_a = crate::xpbd::generalized_inv_mass(bodies[c.a].inv_mass, ii_a2, ra_now, t_dir);
    let (ii_b2, w_b) = match c.b {
        Some(bi) if bodies[bi].active => {
            let ii = crate::xpbd::inv_inertia_world_mat(bodies[bi].quat, bodies[bi].inv_inertia);
            (ii, crate::xpbd::generalized_inv_mass(bodies[bi].inv_mass, ii, rb_now, t_dir))
        }
        _ => (Mat3::ZERO, 0.0),
    };
    let w_sum = w_a + w_b;
    if w_sum <= 1e-12 {
        return;
    }
    let d_lt = dp_t_len / w_sum;
    if c.lambda_t + d_lt <= c.friction * c.lambda_n {
        c.lambda_t += d_lt;
        let p = -t_dir * d_lt;
        crate::xpbd::apply_positional_impulse(
            &mut bodies[c.a].pos,
            &mut bodies[c.a].quat,
            bodies[c.a].inv_mass,
            ii_a2,
            ra_now,
            p,
        );
        if let Some(bi) = c.b {
            crate::xpbd::apply_positional_impulse(
                &mut bodies[bi].pos,
                &mut bodies[bi].quat,
                bodies[bi].inv_mass,
                ii_b2,
                rb_now,
                -p,
            );
        }
    }
}

fn solve_xpbd_contact_vel(bodies: &mut [Body], c: &Contact, h: f32) {
    if c.lambda_n <= 0.0 {
        return;
    }
    let ra = bodies[c.a].quat * c.local_a;
    let rb = c.b.map_or(Vec3::ZERO, |bi| bodies[bi].quat * c.local_b);
    let ii_a = if bodies[c.a].active {
        crate::xpbd::inv_inertia_world_mat(bodies[c.a].quat, bodies[c.a].inv_inertia)
    } else {
        Mat3::ZERO
    };
    let ii_b = match c.b {
        Some(bi) if bodies[bi].active => {
            crate::xpbd::inv_inertia_world_mat(bodies[bi].quat, bodies[bi].inv_inertia)
        }
        _ => Mat3::ZERO,
    };

    let va = bodies[c.a].vel + bodies[c.a].angvel.cross(ra);
    let vb = c.b.map_or(Vec3::ZERO, |bi| bodies[bi].vel + bodies[bi].angvel.cross(rb));
    let v_rel = va - vb;
    let vn = v_rel.dot(c.normal);

    // Dynamic Coulomb friction.
    let vt = v_rel - c.normal * vn;
    let vt_len = vt.length();
    if vt_len > 1e-8 && c.friction > 0.0 {
        let t = vt / vt_len;
        let w_t = crate::xpbd::generalized_inv_mass(bodies[c.a].inv_mass, ii_a, ra, t)
            + c.b.map_or(0.0, |bi| {
                crate::xpbd::generalized_inv_mass(bodies[bi].inv_mass, ii_b, rb, t)
            });
        if w_t > 1e-12 {
            let max_j_t = c.friction * (c.lambda_n / h.max(1e-6));
            let j_t = (vt_len / w_t).min(max_j_t);
            let imp = -t * j_t;
            crate::xpbd::apply_velocity_impulse(
                &mut bodies[c.a].vel,
                &mut bodies[c.a].angvel,
                bodies[c.a].inv_mass,
                ii_a,
                ra,
                imp,
            );
            if let Some(bi) = c.b {
                crate::xpbd::apply_velocity_impulse(
                    &mut bodies[bi].vel,
                    &mut bodies[bi].angvel,
                    bodies[bi].inv_mass,
                    ii_b,
                    rb,
                    -imp,
                );
            }
        }
    }

    // Normal restitution (disabled below REST_THRESHOLD to avoid resting jitter).
    let e = if c.pre_vn < -REST_THRESHOLD { c.bounce } else { 0.0 };
    let target_vn = if e > 0.0 { (-e * c.pre_vn).max(0.0) } else { 0.0 };
    let dv_n = target_vn - vn;
    if dv_n > 0.0 {
        let w_n = crate::xpbd::generalized_inv_mass(bodies[c.a].inv_mass, ii_a, ra, c.normal)
            + c.b.map_or(0.0, |bi| {
                crate::xpbd::generalized_inv_mass(bodies[bi].inv_mass, ii_b, rb, c.normal)
            });
        if w_n > 1e-12 {
            let imp = c.normal * (dv_n / w_n);
            crate::xpbd::apply_velocity_impulse(
                &mut bodies[c.a].vel,
                &mut bodies[c.a].angvel,
                bodies[c.a].inv_mass,
                ii_a,
                ra,
                imp,
            );
            if let Some(bi) = c.b {
                crate::xpbd::apply_velocity_impulse(
                    &mut bodies[bi].vel,
                    &mut bodies[bi].angvel,
                    bodies[bi].inv_mass,
                    ii_b,
                    rb,
                    -imp,
                );
            }
        }
    }
}

fn step_with_scratch(
    bodies: &mut [Body],
    gravity: Vec3,
    ground: bool,
    dt: f32,
    extras: &Extras,
    scratch: &mut StepScratch,
) {
    let has_joints = !extras.joints.is_empty();
    if !has_joints {
        // Substepped XPBD rigid-body solver (Müller et al. 2020) with GJK/EPA contacts.
        let h = dt / XPBD_SUBSTEPS as f32;
        let inv_h = 1.0 / h.max(1e-8);
        let n = bodies.len();
        if scratch.prev_pos.len() != n {
            scratch.prev_pos.resize(n, Vec3::ZERO);
            scratch.prev_quat.resize(n, Quat::IDENTITY);
        }
        for sub in 0..XPBD_SUBSTEPS {
            for (i, b) in bodies.iter().enumerate() {
                scratch.prev_pos[i] = b.pos;
                scratch.prev_quat[i] = b.quat;
            }
            integrate_predict(bodies, gravity, h, extras.fields, extras.time + sub as f32 * h);
            build_caches(bodies, &mut scratch.caches);
            collide_into(
                bodies,
                &scratch.caches,
                ground,
                &mut scratch.order,
                &mut scratch.pairs,
                &mut scratch.manifold,
                &mut scratch.contacts,
            );
            for _ in 0..XPBD_POS_ITERS {
                for c in scratch.contacts.iter_mut() {
                    solve_xpbd_contact_pos(bodies, &scratch.prev_pos, &scratch.prev_quat, c, h);
                }
            }
            // Derive linear and angular velocities from XPBD position deltas.
            for (i, b) in bodies.iter_mut().enumerate() {
                if !b.active {
                    continue;
                }
                b.vel = (b.pos - scratch.prev_pos[i]) * inv_h;
                let mut dq = b.quat * scratch.prev_quat[i].conjugate();
                if dq.w < 0.0 {
                    dq = -dq;
                }
                b.angvel = Vec3::new(dq.x, dq.y, dq.z) * (2.0 * inv_h);
            }
            // Velocity pass for restitution & dynamic Coulomb friction.
            for c in scratch.contacts.iter() {
                solve_xpbd_contact_vel(bodies, c, h);
            }
        }
        return;
    }

    // Joint-coupled path: preserves full compatibility with velocity-level `joints::solve`
    // while using GJK/EPA narrowphase and XPBD rotational+positional contact projection.
    integrate_predict(bodies, gravity, dt, extras.fields, extras.time);
    build_caches(bodies, &mut scratch.caches);
    collide_into(
        bodies,
        &scratch.caches,
        ground,
        &mut scratch.order,
        &mut scratch.pairs,
        &mut scratch.manifold,
        &mut scratch.contacts,
    );
    joints::apply_springs(bodies, extras.joints, dt);
    for _ in 0..SOLVER_ITERS {
        for c in scratch.contacts.iter_mut() {
            solve_contact(bodies, &scratch.caches, c);
        }
        joints::solve(bodies, extras.joints, dt);
    }
    for c in scratch.contacts.iter_mut() {
        let excess = c.pen - SLOP;
        if excess <= 0.0 {
            continue;
        }
        let ii_a = if bodies[c.a].active {
            crate::xpbd::inv_inertia_world_mat(bodies[c.a].quat, bodies[c.a].inv_inertia)
        } else {
            Mat3::ZERO
        };
        let mut lam = 0.0;
        if let Some(bi) = c.b {
            let (ba, bb) = split_body_pair(bodies, c.a, bi);
            let ii_b = if bb.active {
                crate::xpbd::inv_inertia_world_mat(bb.quat, bb.inv_inertia)
            } else {
                Mat3::ZERO
            };
            crate::xpbd::solve_rigid_positional_constraint(
                &mut ba.pos,
                &mut ba.quat,
                ba.inv_mass,
                ii_a,
                c.ra,
                Some((&mut bb.pos, &mut bb.quat, bb.inv_mass, ii_b, c.rb)),
                c.normal,
                -excess * 0.5,
                0.0,
                dt,
                &mut lam,
                true,
            );
        } else {
            let ba = &mut bodies[c.a];
            crate::xpbd::solve_rigid_positional_constraint(
                &mut ba.pos,
                &mut ba.quat,
                ba.inv_mass,
                ii_a,
                c.ra,
                None,
                c.normal,
                -excess * 0.5,
                0.0,
                dt,
                &mut lam,
                true,
            );
        }
    }
}

#[inline]
fn contact_eff_mass(bodies: &[Body], caches: &[BodyCache], a: usize, b: Option<usize>, ra: Vec3, rb: Vec3, dir: Vec3) -> f32 {
    let rna = ra.cross(dir);
    let mut denom = bodies[a].inv_mass + rna.dot(caches[a].inv_i_world * rna);
    if let Some(bi) = b {
        let rnb = rb.cross(dir);
        denom += bodies[bi].inv_mass + rnb.dot(caches[bi].inv_i_world * rnb);
    }
    denom
}

#[inline]
fn contact_dv(bodies: &[Body], a: usize, b: Option<usize>, ra: Vec3, rb: Vec3) -> Vec3 {
    let ba = &bodies[a];
    let va = ba.vel + ba.angvel.cross(ra);
    match b {
        Some(bi) => {
            let bb = &bodies[bi];
            va - (bb.vel + bb.angvel.cross(rb))
        }
        None => va,
    }
}

#[inline]
fn apply_cached(bodies: &mut [Body], caches: &[BodyCache], a: usize, b: Option<usize>, ra: Vec3, rb: Vec3, j: Vec3) {
    let ba = &mut bodies[a];
    ba.vel += j * ba.inv_mass;
    ba.angvel += caches[a].inv_i_world * ra.cross(j);
    if let Some(bi) = b {
        let bb = &mut bodies[bi];
        bb.vel -= j * bb.inv_mass;
        bb.angvel -= caches[bi].inv_i_world * rb.cross(j);
    }
}

#[inline]
fn solve_contact(bodies: &mut [Body], caches: &[BodyCache], c: &mut Contact) {
    // Normal impulse, but only while the surfaces approach: later solver
    // iterations must never pull a separating contact back (that would eat
    // every bounce). Friction refines every iteration instead.
    let mut dv = contact_dv(bodies, c.a, c.b, c.ra, c.rb);
    let mut vn = dv.dot(c.normal);
    if vn < 0.0 && c.denom_n > 1e-9 {
        // Restitution only for real impacts.
        let e = if vn < -REST_THRESHOLD { c.bounce } else { 0.0 };
        let d_jn = (-(1.0 + e) * vn / c.denom_n).max(0.0);
        c.acc_n += d_jn;
        apply_cached(bodies, caches, c.a, c.b, c.ra, c.rb, c.normal * d_jn);
        dv = contact_dv(bodies, c.a, c.b, c.ra, c.rb);
        vn = dv.dot(c.normal);
    }
    // Friction, clamped to mu * accumulated normal impulse (Coulomb).
    let vt = dv - c.normal * vn;
    let speed_sq = vt.length_squared();
    if speed_sq > 1e-12 {
        let speed = speed_sq.sqrt();
        let t = vt / speed;
        let denom_t = contact_eff_mass(bodies, caches, c.a, c.b, c.ra, c.rb, t);
        if denom_t > 1e-9 {
            let max_f = c.friction * c.acc_n;
            let acc_proj = c.acc_t.dot(t);
            let d_jt = (-speed / denom_t).clamp(-max_f - acc_proj, max_f - acc_proj);
            c.acc_t += t * d_jt;
            apply_cached(bodies, caches, c.a, c.b, c.ra, c.rb, t * d_jt);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn make_contact(
    bodies: &[Body],
    caches: &[BodyCache],
    a: usize,
    b: Option<usize>,
    point_a: Vec3,
    point_b: Vec3,
    normal: Vec3,
    pen: f32,
    bounce: f32,
    friction: f32,
) -> Contact {
    let mid = (point_a + point_b) * 0.5;
    let ra = mid - bodies[a].pos;
    let rb = b.map_or(Vec3::ZERO, |bi| mid - bodies[bi].pos);
    let local_a = bodies[a].quat.conjugate() * (point_a - bodies[a].pos);
    let local_b = match b {
        Some(bi) => bodies[bi].quat.conjugate() * (point_b - bodies[bi].pos),
        None => point_b,
    };
    let pre_vn = contact_dv(bodies, a, b, point_a - bodies[a].pos, b.map_or(Vec3::ZERO, |bi| point_b - bodies[bi].pos)).dot(normal);
    let denom_n = contact_eff_mass(bodies, caches, a, b, ra, rb, normal);
    Contact {
        a,
        b,
        ra,
        rb,
        local_a,
        local_b,
        normal,
        pen,
        pre_vn,
        bounce,
        friction,
        denom_n,
        acc_n: 0.0,
        acc_t: Vec3::ZERO,
        lambda_n: 0.0,
        lambda_t: 0.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn collide_into(
    bodies: &[Body],
    caches: &[BodyCache],
    ground: bool,
    order: &mut Vec<usize>,
    pairs: &mut Vec<(usize, usize)>,
    manifold: &mut Vec<crate::xpbd::Contact>,
    out: &mut Vec<Contact>,
) {
    out.clear();
    let n = bodies.len();
    if n <= 24 {
        for (i, a) in bodies.iter().enumerate() {
            let ca = &caches[i];
            if a.active && ground && ca.aabb_min.z < 0.0 {
                push_ground(bodies, caches, a, ca, i, out);
            }
            // Every pair with at least one active body collides, whatever the
            // scene order (a passive floor usually comes before what falls).
            for (j, b) in bodies.iter().enumerate().skip(i + 1) {
                if !a.active && !b.active {
                    continue;
                }
                let cb = &caches[j];
                if ca.aabb_max.cmplt(cb.aabb_min).any() || cb.aabb_max.cmplt(ca.aabb_min).any() {
                    continue;
                }
                push_pair(bodies, caches, a, b, ca, cb, i, j, manifold, out);
            }
        }
        return;
    }

    // X-axis Sweep-and-Prune broadphase for larger scenes, sorted back into
    // exact `(i, j)` scene order so contacts stay bit-for-bit deterministic.
    order.clear();
    order.extend(0..n);
    order.sort_unstable_by(|&a, &b| caches[a].aabb_min.x.total_cmp(&caches[b].aabb_min.x));
    pairs.clear();
    for p in 0..n {
        let i = order[p];
        let ci = &caches[i];
        let max_x = ci.aabb_max.x;
        let act_i = bodies[i].active;
        for &j in &order[p + 1..] {
            let cj = &caches[j];
            if cj.aabb_min.x > max_x {
                break;
            }
            if (!act_i && !bodies[j].active)
                || ci.aabb_max.y < cj.aabb_min.y
                || cj.aabb_max.y < ci.aabb_min.y
                || ci.aabb_max.z < cj.aabb_min.z
                || cj.aabb_max.z < ci.aabb_min.z
            {
                continue;
            }
            pairs.push(if i < j { (i, j) } else { (j, i) });
        }
    }
    pairs.sort_unstable();

    let mut pc = 0usize;
    let plen = pairs.len();
    for (i, a) in bodies.iter().enumerate() {
        let ca = &caches[i];
        if a.active && ground && ca.aabb_min.z < 0.0 {
            push_ground(bodies, caches, a, ca, i, out);
        }
        while pc < plen && pairs[pc].0 == i {
            let j = pairs[pc].1;
            push_pair(bodies, caches, a, &bodies[j], ca, &caches[j], i, j, manifold, out);
            pc += 1;
        }
    }
}

fn mix(a: &Body, b: Option<&Body>) -> (f32, f32) {
    match b {
        Some(b) => (a.bounce.max(b.bounce), (a.friction * b.friction).sqrt()),
        None => (a.bounce, a.friction),
    }
}

fn push_ground(bodies: &[Body], caches: &[BodyCache], a: &Body, ca: &BodyCache, i: usize, out: &mut Vec<Contact>) {
    let (bounce, friction) = mix(a, None);
    let mut contact = |point_a: Vec3, point_b: Vec3, pen: f32| {
        if pen > 0.0 {
            out.push(make_contact(bodies, caches, i, None, point_a, point_b, Vec3::Z, pen, bounce, friction));
        }
    };
    match a.collider {
        Collider::Sphere { r } => {
            contact(a.pos - Vec3::Z * r, Vec3::new(a.pos.x, a.pos.y, 0.0), r - a.pos.z);
        }
        Collider::Box { half } => {
            for corner in box_corners_mat(a.pos, ca.rot, half) {
                if corner.z < 0.0 {
                    contact(corner, Vec3::new(corner.x, corner.y, 0.0), -corner.z);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_pair(
    bodies: &[Body],
    caches: &[BodyCache],
    a: &Body,
    b: &Body,
    ca: &BodyCache,
    cb: &BodyCache,
    i: usize,
    j: usize,
    manifold: &mut Vec<crate::xpbd::Contact>,
    out: &mut Vec<Contact>,
) {
    if let (Collider::Sphere { r: ra }, Collider::Sphere { r: rb }) = (a.collider, b.collider) {
        let d = a.pos - b.pos;
        let rsum = ra + rb;
        let dist_sq = d.length_squared();
        if dist_sq >= rsum * rsum {
            return;
        }
        let dist = dist_sq.sqrt();
        let pen = rsum - dist;
        if pen > 0.0 {
            let n = if dist > 1e-6 { d / dist } else { Vec3::X };
            if n.is_finite() {
                let (bounce, friction) = mix(a, Some(b));
                let pa = a.pos - n * ra;
                let pb = b.pos + n * rb;
                out.push(make_contact(bodies, caches, i, Some(j), pa, pb, n, pen, bounce, friction));
            }
        }
        return;
    }

    // GJK + EPA narrowphase for oriented boxes & sphere-box pairs (captures edge-edge & arbitrary orientations).
    let shape_a = crate::xpbd::ConvexShape::from_physics_collider(a.collider);
    let shape_b = crate::xpbd::ConvexShape::from_physics_collider(b.collider);
    let xa = crate::xpbd::Transform::new(a.pos, a.quat);
    let xb = crate::xpbd::Transform::new(b.pos, b.quat);
    let Some(epa) = crate::xpbd::gjk_epa(&shape_a, &xa, &shape_b, &xb) else {
        return;
    };
    if epa.depth <= 0.0 || !epa.normal.is_finite() {
        return;
    }

    let (bounce, friction) = mix(a, Some(b));
    if let (Collider::Box { half: ha }, Collider::Box { half: hb }) = (a.collider, b.collider) {
        manifold.clear();
        crate::xpbd::box_face_manifold(a.pos, ca.rot, ha, b.pos, cb.rot, hb, &epa, manifold);
        for c in manifold.iter() {
            if c.depth > 0.0 && c.normal.is_finite() {
                out.push(make_contact(
                    bodies,
                    caches,
                    i,
                    Some(j),
                    c.point_a,
                    c.point_b,
                    c.normal,
                    c.depth,
                    bounce,
                    friction,
                ));
            }
        }
    } else {
        out.push(make_contact(
            bodies,
            caches,
            i,
            Some(j),
            epa.point_a,
            epa.point_b,
            epa.normal,
            epa.depth,
            bounce,
            friction,
        ));
    }
}

#[inline]
fn box_corners_mat(center: Vec3, rot: Mat3, half: Vec3) -> [Vec3; 8] {
    let rx = rot.x_axis * half.x;
    let ry = rot.y_axis * half.y;
    let rz = rot.z_axis * half.z;
    let cm_z = center - rz;
    let cp_z = center + rz;
    let mm = cm_z - ry;
    let mp = cm_z + ry;
    let pm = cp_z - ry;
    let pp = cp_z + ry;
    [
        mm - rx,
        mm + rx,
        mp - rx,
        mp + rx,
        pm - rx,
        pm + rx,
        pp - rx,
        pp + rx,
    ]
}

#[cfg(test)]
fn box_corners(center: Vec3, quat: Quat, half: Vec3) -> [Vec3; 8] {
    box_corners_mat(center, Mat3::from_quat(quat), half)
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
        parent_inv: glam::Mat4,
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
            parent_inv: posed.parent_matrix(o.id).inverse(),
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
    let mut scratch = StepScratch::default();
    for f in start..=end {
        if f > start {
            if has_handoff || has_fields {
                posed.apply_animation(f as f32);
            }
            let fields = if has_fields { forces::sources(&posed) } else { Vec::new() };
            for sub in 0..SUBSTEPS {
                let time = ((f - 1 - start) as f32 + sub as f32 / SUBSTEPS as f32) / fps;
                step_with_scratch(
                    &mut bodies,
                    gravity,
                    ground,
                    dt,
                    &Extras { joints: &joints, fields: &fields, time },
                    &mut scratch,
                );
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
            let local = b.parent_inv * world;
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

    #[test]
    fn gjk_epa_crossed_beams_collide_edge_to_edge() {
        // A long active beam falls squarely across a perpendicular passive beam:
        // zero corners of either box ever enter the other box, so corner-only tests miss this!
        let beam_collider = Collider::Box { half: Vec3::new(3.0, 0.3, 0.3) };
        let mass = 2.0;
        let passive = Body {
            id: 1,
            active: false,
            pos: Vec3::new(0.0, 0.0, 1.0),
            quat: Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            vel: Vec3::ZERO,
            angvel: Vec3::ZERO,
            inv_mass: 0.0,
            inv_inertia: Vec3::ZERO,
            collider: beam_collider,
            bounce: 0.0,
            friction: 0.7,
        };
        let active = Body {
            id: 2,
            active: true,
            pos: Vec3::new(0.0, 0.0, 2.5),
            quat: Quat::IDENTITY,
            vel: Vec3::ZERO,
            angvel: Vec3::ZERO,
            inv_mass: 1.0 / mass,
            inv_inertia: Vec3::ONE / inertia(beam_collider, mass),
            collider: beam_collider,
            bounce: 0.0,
            friction: 0.7,
        };
        let bodies = run_ground(vec![passive, active], 2.0, true);
        // Active beam must rest on top of the passive beam at z ~ 1.6 (not fall to ground z = 0.3).
        assert!(bodies[1].pos.z > 1.45, "beam fell through crossed beam: z = {}", bodies[1].pos.z);
        assert!(bodies[1].pos.is_finite());
    }

    #[test]
    fn xpbd_multi_box_stack_stays_stable() {
        let mut bodies = Vec::new();
        for i in 0..4 {
            let mut b = box_body();
            b.id = i as u64 + 1;
            b.pos = Vec3::new(0.0, 0.0, 1.0 + i as f32 * 2.01);
            b.bounce = 0.0;
            b.friction = 0.8;
            bodies.push(b);
        }
        let result = run(bodies, 2.5);
        for (i, b) in result.iter().enumerate() {
            let want_z = 1.0 + i as f32 * 2.0;
            assert!(b.pos.is_finite());
            assert!((b.pos.z - want_z).abs() < 0.15, "stacked box {i} z = {} (want {want_z})", b.pos.z);
            assert!(b.pos.x.abs() < 0.15 && b.pos.y.abs() < 0.15, "stacked box {i} drifted: {:?}", b.pos);
        }
    }
}
