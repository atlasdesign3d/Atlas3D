//! Joints between rigid bodies: fixed, hinge, spring and slider, with limits.
//!
//! A joint lives on an Empty: its position is the pivot and its Z axis is the
//! hinge or slide axis. It connects body A to body B (either may be left
//! empty to pin that side to the world). The solver is the same small
//! sequential-impulse one the contacts use, run inside `physics::step`.

use crate::physics::Body;
use crate::scene::{ObjId, ObjKind, Scene};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum JointKind {
    /// Welds the two bodies together.
    Fixed,
    /// Turns around the joint's Z axis (a door, a wheel).
    #[default]
    Hinge,
    /// Elastic link between the two bodies.
    Spring,
    /// Slides along the joint's Z axis, no turning.
    Slider,
}

impl JointKind {
    pub const ALL: [JointKind; 4] = [JointKind::Hinge, JointKind::Fixed, JointKind::Spring, JointKind::Slider];

    /// English name (also the translation key).
    pub fn name(self) -> &'static str {
        match self {
            JointKind::Fixed => "Fixed Joint",
            JointKind::Hinge => "Hinge Joint",
            JointKind::Spring => "Spring Joint",
            JointKind::Slider => "Slider Joint",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Joint {
    pub kind: JointKind,
    /// Bodies it connects; `None` pins that side to the world.
    pub a: Option<ObjId>,
    pub b: Option<ObjId>,
    pub limits: bool,
    /// Hinge: degrees. Slider: metres from the start. Spring: length in metres.
    pub min: f32,
    pub max: f32,
    /// Spring stiffness (N/m).
    pub stiffness: f32,
    /// Spring damping (N·s/m).
    pub damping: f32,
}

impl Joint {
    pub fn new(kind: JointKind) -> Self {
        let (min, max) = match kind {
            JointKind::Hinge => (-90.0, 90.0),
            JointKind::Slider => (-1.0, 1.0),
            JointKind::Spring => (0.2, 4.0),
            JointKind::Fixed => (0.0, 0.0),
        };
        Self { kind, a: None, b: None, limits: false, min, max, stiffness: 80.0, damping: 4.0 }
    }
}

/// A joint resolved against the bodies of one simulation.
#[derive(Clone, Debug)]
pub struct JointC {
    pub kind: JointKind,
    pub a: Option<usize>,
    pub b: Option<usize>,
    /// Anchor in each body's local space (world space when that side is the world).
    pub la: Vec3,
    pub lb: Vec3,
    pub qa0: Quat,
    pub qb0: Quat,
    /// Hinge / slide axis in world space at the start.
    pub axis0: Vec3,
    pub rest: f32,
    pub limits: bool,
    pub min: f32,
    pub max: f32,
    pub stiffness: f32,
    pub damping: f32,
}

/// Resolve the scene's joints. `index` maps an object id to its body.
pub fn compile(scene: &Scene, bodies: &[Body]) -> Vec<JointC> {
    let find = |id: Option<ObjId>| id.and_then(|id| bodies.iter().position(|b| b.id == id));
    let mut out = Vec::new();
    for o in scene.objects.iter().filter(|o| o.visible && matches!(o.kind, ObjKind::Empty)) {
        let Some(j) = &o.sim.joint else { continue };
        let (a, b) = (find(j.a), find(j.b));
        // Needs at least one body that can move.
        if !(a.is_some_and(|i| bodies[i].active) || b.is_some_and(|i| bodies[i].active)) {
            continue;
        }
        let w = scene.world_matrix(o.id);
        let pivot = w.w_axis.truncate();
        let axis0 = w.z_axis.truncate().normalize_or(Vec3::Z);
        let local = |i: Option<usize>, p: Vec3| match i {
            Some(i) => bodies[i].quat.inverse() * (p - bodies[i].pos),
            None => p,
        };
        // A spring links body centers (pivot only stands in for the world).
        let (pa, pb) = if j.kind == JointKind::Spring {
            (a.map(|i| bodies[i].pos).unwrap_or(pivot), b.map(|i| bodies[i].pos).unwrap_or(pivot))
        } else {
            (pivot, pivot)
        };
        let rest = (pb - pa).length();
        out.push(JointC {
            kind: j.kind,
            a,
            b,
            la: local(a, pa),
            lb: local(b, pb),
            qa0: a.map(|i| bodies[i].quat).unwrap_or(Quat::IDENTITY),
            qb0: b.map(|i| bodies[i].quat).unwrap_or(Quat::IDENTITY),
            axis0,
            rest,
            limits: j.limits,
            min: j.min,
            max: j.max,
            stiffness: j.stiffness.max(0.0),
            damping: j.damping.max(0.0),
        });
    }
    out
}

// ------------------------------------------------------------------ solver

/// Baumgarte factor: how much of the position error is fixed per step.
const BETA: f32 = 0.2;

fn quat_of(bodies: &[Body], i: Option<usize>) -> Quat {
    i.map(|i| bodies[i].quat).unwrap_or(Quat::IDENTITY)
}

fn anchor(bodies: &[Body], i: Option<usize>, local: Vec3) -> Vec3 {
    match i {
        Some(i) => bodies[i].pos + bodies[i].quat * local,
        None => local,
    }
}

fn inv_mass(bodies: &[Body], i: Option<usize>) -> f32 {
    i.map(|i| bodies[i].inv_mass).unwrap_or(0.0)
}

fn point_vel(bodies: &[Body], i: Option<usize>, r: Vec3) -> Vec3 {
    match i {
        Some(i) => bodies[i].vel + bodies[i].angvel.cross(r),
        None => Vec3::ZERO,
    }
}

fn inv_i(bodies: &[Body], i: Option<usize>, v: Vec3) -> Vec3 {
    match i {
        Some(i) if bodies[i].inv_mass > 0.0 => bodies[i].inv_inertia_world(v),
        _ => Vec3::ZERO,
    }
}

/// Linear row along `n`: drives the relative anchor velocity (B minus A) to
/// `target`. `unilateral` only pushes B away from A (`j >= 0`).
fn lin_row(bodies: &mut [Body], j: &JointC, ra: Vec3, rb: Vec3, n: Vec3, target: f32, unilateral: bool) {
    let vrel = (point_vel(bodies, j.b, rb) - point_vel(bodies, j.a, ra)).dot(n);
    let eff = |i: Option<usize>, r: Vec3| {
        let rn = r.cross(n);
        inv_mass(bodies, i) + rn.dot(inv_i(bodies, i, rn))
    };
    let denom = eff(j.a, ra) + eff(j.b, rb);
    if denom < 1e-9 {
        return;
    }
    let mut imp = (target - vrel) / denom;
    if unilateral {
        imp = imp.max(0.0);
    }
    let p = n * imp;
    if let Some(i) = j.a {
        bodies[i].vel -= p * bodies[i].inv_mass;
        let dw = inv_i(bodies, Some(i), ra.cross(p));
        bodies[i].angvel -= dw;
    }
    if let Some(i) = j.b {
        bodies[i].vel += p * bodies[i].inv_mass;
        let dw = inv_i(bodies, Some(i), rb.cross(p));
        bodies[i].angvel += dw;
    }
}

/// Angular row along `n`: drives the relative angular velocity (B minus A).
fn ang_row(bodies: &mut [Body], j: &JointC, n: Vec3, target: f32, unilateral: bool) {
    let w = |i: Option<usize>| i.map(|i| bodies[i].angvel).unwrap_or(Vec3::ZERO);
    let wrel = (w(j.b) - w(j.a)).dot(n);
    let denom = n.dot(inv_i(bodies, j.a, n)) + n.dot(inv_i(bodies, j.b, n));
    if denom < 1e-9 {
        return;
    }
    let mut imp = (target - wrel) / denom;
    if unilateral {
        imp = imp.max(0.0);
    }
    if let Some(i) = j.a {
        let dw = inv_i(bodies, Some(i), n * imp);
        bodies[i].angvel -= dw;
    }
    if let Some(i) = j.b {
        let dw = inv_i(bodies, Some(i), n * imp);
        bodies[i].angvel += dw;
    }
}

/// Rotation of B relative to A since the start, in world space, plus the
/// current world axis.
fn relative_rotation(bodies: &[Body], j: &JointC) -> (Quat, Vec3) {
    let da = quat_of(bodies, j.a) * j.qa0.inverse();
    let db = quat_of(bodies, j.b) * j.qb0.inverse();
    let mut d = (db * da.inverse()).normalize();
    if d.w < 0.0 {
        d = -d;
    }
    (d, (da * j.axis0).normalize_or(j.axis0))
}

/// Two unit vectors perpendicular to `n` (and to each other).
fn perpendicular(n: Vec3) -> (Vec3, Vec3) {
    let t = if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    let u = n.cross(t).normalize_or(Vec3::Y);
    (u, n.cross(u))
}

/// Springs are soft, so they are applied once per step (not per iteration).
pub fn apply_springs(bodies: &mut [Body], joints: &[JointC], dt: f32) {
    for j in joints.iter().filter(|j| j.kind == JointKind::Spring && j.stiffness > 0.0) {
        let ra = quat_of(bodies, j.a) * j.la;
        let rb = quat_of(bodies, j.b) * j.lb;
        let ra = if j.a.is_some() { ra } else { Vec3::ZERO };
        let rb = if j.b.is_some() { rb } else { Vec3::ZERO };
        let d = anchor(bodies, j.b, j.lb) - anchor(bodies, j.a, j.la);
        let len = d.length();
        if len < 1e-5 {
            continue;
        }
        let n = d / len;
        let vn = (point_vel(bodies, j.b, rb) - point_vel(bodies, j.a, ra)).dot(n);
        let eff = |i: Option<usize>, r: Vec3| {
            let rn = r.cross(n);
            inv_mass(bodies, i) + rn.dot(inv_i(bodies, i, rn))
        };
        let denom = eff(j.a, ra) + eff(j.b, rb);
        if denom < 1e-9 {
            continue;
        }
        // Implicit (soft constraint) form: stable for any stiffness.
        let gamma = 1.0 / (dt * (j.damping + dt * j.stiffness));
        let bias = dt * j.stiffness * gamma * (len - j.rest);
        let imp = -(vn + bias) / (denom + gamma);
        let p = n * imp;
        if let Some(i) = j.a {
            bodies[i].vel -= p * bodies[i].inv_mass;
            let dw = inv_i(bodies, Some(i), ra.cross(p));
            bodies[i].angvel -= dw;
        }
        if let Some(i) = j.b {
            bodies[i].vel += p * bodies[i].inv_mass;
            let dw = inv_i(bodies, Some(i), rb.cross(p));
            bodies[i].angvel += dw;
        }
    }
}

/// One solver iteration over the hard joints (fixed, hinge, slider) and the
/// limits of every joint.
pub fn solve(bodies: &mut [Body], joints: &[JointC], dt: f32) {
    let k = BETA / dt;
    for j in joints {
        let ra = if j.a.is_some() { quat_of(bodies, j.a) * j.la } else { Vec3::ZERO };
        let rb = if j.b.is_some() { quat_of(bodies, j.b) * j.lb } else { Vec3::ZERO };
        let err = anchor(bodies, j.b, j.lb) - anchor(bodies, j.a, j.la);
        match j.kind {
            JointKind::Spring => {
                if j.limits {
                    let len = err.length();
                    if len > 1e-5 {
                        let n = err / len;
                        if len < j.min {
                            lin_row(bodies, j, ra, rb, n, (j.min - len) * k, true);
                        } else if len > j.max {
                            lin_row(bodies, j, ra, rb, -n, (len - j.max) * k, true);
                        }
                    }
                }
            }
            JointKind::Fixed | JointKind::Hinge | JointKind::Slider => {
                let (d, ax) = relative_rotation(bodies, j);
                let ev = Vec3::new(d.x, d.y, d.z) * 2.0;
                // Angular part.
                match j.kind {
                    JointKind::Hinge => {
                        let twist = ev.dot(ax);
                        let swing = ev - ax * twist;
                        let (u, v) = perpendicular(ax);
                        ang_row(bodies, j, u, -swing.dot(u) * k, false);
                        ang_row(bodies, j, v, -swing.dot(v) * k, false);
                        if j.limits {
                            let angle = 2.0 * d.xyz().dot(ax).atan2(d.w);
                            let (lo, hi) = (j.min.to_radians(), j.max.to_radians());
                            if angle < lo {
                                ang_row(bodies, j, ax, (lo - angle) * k, true);
                            } else if angle > hi {
                                ang_row(bodies, j, -ax, (angle - hi) * k, true);
                            }
                        }
                    }
                    _ => {
                        for n in [Vec3::X, Vec3::Y, Vec3::Z] {
                            ang_row(bodies, j, n, -ev.dot(n) * k, false);
                        }
                    }
                }
                // Linear part.
                if j.kind == JointKind::Slider {
                    let (u, v) = perpendicular(ax);
                    lin_row(bodies, j, ra, rb, u, -err.dot(u) * k, false);
                    lin_row(bodies, j, ra, rb, v, -err.dot(v) * k, false);
                    if j.limits {
                        let s = err.dot(ax);
                        if s < j.min {
                            lin_row(bodies, j, ra, rb, ax, (j.min - s) * k, true);
                        } else if s > j.max {
                            lin_row(bodies, j, ra, rb, -ax, (s - j.max) * k, true);
                        }
                    }
                } else {
                    for n in [Vec3::X, Vec3::Y, Vec3::Z] {
                        lin_row(bodies, j, ra, rb, n, -err.dot(n) * k, false);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::{self, Collider};

    fn body(id: ObjId, pos: Vec3, active: bool) -> Body {
        let half = Vec3::splat(0.5);
        let mass = 1.0;
        let s = half * 2.0;
        let i = mass / 12.0 * Vec3::new(s.y * s.y + s.z * s.z, s.x * s.x + s.z * s.z, s.x * s.x + s.y * s.y);
        Body {
            id,
            active,
            pos,
            quat: Quat::IDENTITY,
            vel: Vec3::ZERO,
            angvel: Vec3::ZERO,
            inv_mass: if active { 1.0 } else { 0.0 },
            inv_inertia: if active { Vec3::ONE / i } else { Vec3::ZERO },
            collider: Collider::Box { half },
            bounce: 0.0,
            friction: 0.5,
        }
    }

    fn joint(kind: JointKind, a: Option<usize>, b: Option<usize>, bodies: &[Body], pivot: Vec3, axis: Vec3) -> JointC {
        let local = |i: Option<usize>, p: Vec3| match i {
            Some(i) => bodies[i].quat.inverse() * (p - bodies[i].pos),
            None => p,
        };
        let (pa, pb) = if kind == JointKind::Spring {
            (a.map(|i| bodies[i].pos).unwrap_or(pivot), b.map(|i| bodies[i].pos).unwrap_or(pivot))
        } else {
            (pivot, pivot)
        };
        JointC {
            kind,
            a,
            b,
            la: local(a, pa),
            lb: local(b, pb),
            qa0: quat_of(bodies, a),
            qb0: quat_of(bodies, b),
            axis0: axis,
            rest: (pb - pa).length(),
            limits: false,
            min: 0.0,
            max: 0.0,
            stiffness: 60.0,
            damping: 2.0,
        }
    }

    fn run(bodies: &mut [Body], joints: &[JointC], secs: f32) {
        let dt = 1.0 / (24.0 * physics::SUBSTEPS as f32);
        for _ in 0..(secs / dt) as usize {
            physics::step_with(bodies, Vec3::new(0.0, 0.0, -9.81), false, dt, &physics::Extras { joints, ..Default::default() });
        }
    }

    #[test]
    fn hinge_swings_like_a_pendulum() {
        // A box hanging off a world pivot at its top: it must keep the same
        // distance from the pivot while it swings.
        let pivot = Vec3::new(0.0, 0.0, 5.0);
        let mut bodies = vec![body(1, pivot + Vec3::new(2.0, 0.0, 0.0), true)];
        let j = joint(JointKind::Hinge, None, Some(0), &bodies, pivot, Vec3::Y);
        let joints = [j];
        let mut lowest = f32::MAX;
        let dt = 1.0 / (24.0 * physics::SUBSTEPS as f32);
        for _ in 0..(3.0 / dt) as usize {
            physics::step_with(&mut bodies, Vec3::new(0.0, 0.0, -9.81), false, dt, &physics::Extras { joints: &joints, ..Default::default() });
            let d = (bodies[0].pos - pivot).length();
            assert!((d - 2.0).abs() < 0.15, "left the pivot circle: {d}");
            assert!(bodies[0].pos.y.abs() < 0.1, "left the hinge plane: {}", bodies[0].pos.y);
            lowest = lowest.min(bodies[0].pos.z);
        }
        assert!(lowest < 3.6, "it never swung down: {lowest}");
    }

    #[test]
    fn hinge_limits_stop_the_swing() {
        let pivot = Vec3::new(0.0, 0.0, 5.0);
        let mut bodies = vec![body(1, pivot + Vec3::new(2.0, 0.0, 0.0), true)];
        let mut j = joint(JointKind::Hinge, None, Some(0), &bodies, pivot, Vec3::Y);
        j.limits = true;
        j.min = -30.0;
        j.max = 30.0;
        run(&mut bodies, &[j], 3.0);
        // Hanging 30° or less below horizontal: z stays above pivot - 2 sin 30.
        assert!(bodies[0].pos.z > 5.0 - 2.0 * 0.5 - 0.3, "swung past the limit: z = {}", bodies[0].pos.z);
    }

    #[test]
    fn fixed_joint_carries_the_other_body() {
        let mut bodies = vec![body(1, Vec3::new(0.0, 0.0, 5.0), false), body(2, Vec3::new(1.0, 0.0, 5.0), true)];
        let j = joint(JointKind::Fixed, Some(0), Some(1), &bodies, Vec3::new(0.5, 0.0, 5.0), Vec3::Z);
        run(&mut bodies, &[j], 2.0);
        assert!((bodies[1].pos - Vec3::new(1.0, 0.0, 5.0)).length() < 0.1, "drifted: {}", bodies[1].pos);
    }

    #[test]
    fn slider_moves_only_along_its_axis() {
        let mut bodies = vec![body(1, Vec3::new(0.0, 0.0, 5.0), true)];
        bodies[0].vel = Vec3::new(2.0, 1.0, 0.0);
        let mut j = joint(JointKind::Slider, None, Some(0), &bodies, Vec3::new(0.0, 0.0, 5.0), Vec3::X);
        j.limits = true;
        j.min = -1.0;
        j.max = 1.0;
        run(&mut bodies, &[j], 2.0);
        let p = bodies[0].pos;
        assert!(p.y.abs() < 0.1 && (p.z - 5.0).abs() < 0.1, "left the rail: {p}");
        assert!(p.x > 0.5 && p.x < 1.2, "limit not respected: {}", p.x);
    }

    #[test]
    fn spring_holds_a_hanging_body_near_rest_length_plus_sag() {
        let mut bodies = vec![body(1, Vec3::new(0.0, 0.0, 3.0), true)];
        // World anchor 2 m above the body.
        let mut j = joint(JointKind::Spring, None, Some(0), &bodies, Vec3::new(0.0, 0.0, 5.0), Vec3::Z);
        j.la = Vec3::new(0.0, 0.0, 5.0);
        j.rest = 2.0;
        j.stiffness = 100.0;
        j.damping = 8.0;
        run(&mut bodies, &[j], 6.0);
        // Static sag = m g / k ≈ 0.1 m.
        let len = 5.0 - bodies[0].pos.z;
        assert!((len - 2.1).abs() < 0.08, "spring length {len}");
    }

    #[test]
    fn spring_between_bodies_pulls_them_together() {
        let mut bodies = vec![body(1, Vec3::new(-2.0, 0.0, 5.0), true), body(2, Vec3::new(2.0, 0.0, 5.0), true)];
        let mut j = joint(JointKind::Spring, Some(0), Some(1), &bodies, Vec3::new(0.0, 0.0, 5.0), Vec3::Z);
        j.rest = 1.0;
        let dt = 1.0 / (24.0 * physics::SUBSTEPS as f32);
        for _ in 0..(0.5 / dt) as usize {
            physics::step_with(&mut bodies, Vec3::ZERO, false, dt, &physics::Extras { joints: &[j.clone()], ..Default::default() });
        }
        assert!(bodies[1].pos.x - bodies[0].pos.x < 3.5, "no pull: {}", bodies[1].pos.x - bodies[0].pos.x);
    }
}
