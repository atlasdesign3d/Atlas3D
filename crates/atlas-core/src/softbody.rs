//! Soft bodies: a mesh that squashes and bounces back.
//!
//! Every vertex is a particle. Edges keep their length and a shape-matching
//! goal (the vertices' best rigid fit) pulls them back toward the original
//! shape; `stiffness` scales both, so 1 is almost a rigid body and low values
//! are jelly. Position-based, so it never explodes, and deterministic.

use crate::forces::{self, FieldSrc};
use crate::mesh::ekey;
use crate::physics::Collider;
use crate::sim::Obstacle;
use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// More vertices than this make baking too slow for a phone.
pub const MAX_VERTS: usize = 4000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoftBody {
    /// 0.05 (jelly) to 1 (almost rigid).
    pub stiffness: f32,
    /// 0 (wobbles for a long time) to 1 (settles at once).
    pub damping: f32,
}

impl Default for SoftBody {
    fn default() -> Self {
        Self { stiffness: 0.35, damping: 0.15 }
    }
}

/// What the soft body bumps into and feels.
pub struct Env<'a> {
    pub gravity: Vec3,
    pub ground: bool,
    pub obstacles: &'a [Obstacle],
    pub fields: &'a [FieldSrc],
    pub time: f32,
    pub bounce: f32,
    pub friction: f32,
}

pub struct SoftSim {
    pub x: Vec<Vec3>,
    v: Vec<Vec3>,
    /// Rest offsets from the rest center of mass.
    q: Vec<Vec3>,
    edges: Vec<(u32, u32, f32)>,
    rot: Quat,
}

const ITERS: usize = 4;

impl SoftSim {
    /// `world` are the vertex positions at the start.
    pub fn new(world: Vec<Vec3>, faces: &[Vec<u32>]) -> Self {
        let n = world.len().max(1) as f32;
        let cm = world.iter().copied().sum::<Vec3>() / n;
        let mut set = BTreeSet::new();
        for f in faces {
            for i in 0..f.len() {
                let (a, b) = ekey(f[i], f[(i + 1) % f.len()]);
                if a != b {
                    set.insert((a, b));
                }
            }
        }
        let edges = set.into_iter().map(|(a, b)| (a, b, (world[a as usize] - world[b as usize]).length())).collect();
        Self { v: vec![Vec3::ZERO; world.len()], q: world.iter().map(|p| *p - cm).collect(), x: world, edges, rot: Quat::IDENTITY }
    }

    pub fn center(&self) -> Vec3 {
        self.x.iter().copied().sum::<Vec3>() / self.x.len().max(1) as f32
    }

    pub fn step(&mut self, p: &SoftBody, env: &Env, dt: f32) {
        let n = self.x.len();
        if n == 0 {
            return;
        }
        let stiff = p.stiffness.powi(3).clamp(0.001, 1.0);
        let mut pred: Vec<Vec3> = Vec::with_capacity(n);
        for i in 0..n {
            let mut a = env.gravity;
            if !env.fields.is_empty() {
                a += forces::accel(env.fields, self.x[i], env.time);
            }
            self.v[i] += a * dt;
            pred.push(self.x[i] + self.v[i] * dt);
        }
        let mut hit_ground = vec![false; n];
        for _ in 0..ITERS {
            // Edges keep their length.
            for &(a, b, l) in &self.edges {
                let d = pred[b as usize] - pred[a as usize];
                let len = d.length();
                if len > 1e-9 {
                    let c = d * ((len - l) / len * 0.5 * stiff);
                    pred[a as usize] += c;
                    pred[b as usize] -= c;
                }
            }
            // Shape matching: pull toward the best rigid fit.
            let cm = pred.iter().copied().sum::<Vec3>() / n as f32;
            let mut a = Mat3::ZERO;
            for (p, q) in pred.iter().zip(&self.q) {
                let r = *p - cm;
                a += Mat3::from_cols(r * q.x, r * q.y, r * q.z);
            }
            self.rot = extract_rotation(a, self.rot);
            for (p, q) in pred.iter_mut().zip(&self.q) {
                let goal = cm + self.rot * *q;
                *p += (goal - *p) * stiff;
            }
            // Collisions.
            for (i, p) in pred.iter_mut().enumerate() {
                if env.ground && p.z < 0.0 {
                    p.z = 0.0;
                    let k = 1.0 - env.friction.clamp(0.0, 1.0);
                    p.x = self.x[i].x + (p.x - self.x[i].x) * k;
                    p.y = self.x[i].y + (p.y - self.x[i].y) * k;
                    hit_ground[i] = true;
                }
                for o in env.obstacles {
                    push_out(p, o);
                }
            }
        }
        // Velocities from the motion; damp the wobble but keep the overall
        // movement (so a falling blob keeps falling).
        let inv = 1.0 / dt;
        let mut vcm = Vec3::ZERO;
        for i in 0..n {
            let pre = self.v[i];
            self.v[i] = (pred[i] - self.x[i]) * inv;
            if hit_ground[i] && pre.z < -1.0 && env.bounce > 0.0 {
                self.v[i].z = self.v[i].z.max(-pre.z * env.bounce * 0.5);
            }
            vcm += self.v[i];
        }
        vcm /= n as f32;
        let keep = 1.0 - p.damping.clamp(0.0, 1.0) * 0.5;
        for ((v, x), p) in self.v.iter_mut().zip(self.x.iter_mut()).zip(&pred) {
            *v = vcm + (*v - vcm) * keep;
            *x = *p;
        }
    }
}

/// Rotation part of `a` (Müller's iterative extraction, warm-started).
fn extract_rotation(a: Mat3, start: Quat) -> Quat {
    let mut q = start;
    for _ in 0..12 {
        let r = Mat3::from_quat(q);
        let omega = r.x_axis.cross(a.x_axis) + r.y_axis.cross(a.y_axis) + r.z_axis.cross(a.z_axis);
        let denom = (r.x_axis.dot(a.x_axis) + r.y_axis.dot(a.y_axis) + r.z_axis.dot(a.z_axis)).abs() + 1e-9;
        let omega = omega / denom;
        let w = omega.length();
        if w < 1e-9 {
            break;
        }
        q = (Quat::from_axis_angle(omega / w, w) * q).normalize();
    }
    q
}

/// Move `p` out of the obstacle (the surface it was pushed to).
pub fn push_out(p: &mut Vec3, o: &Obstacle) {
    match o.collider {
        Collider::Sphere { r } => {
            let d = *p - o.pos;
            let dist = d.length();
            if dist < r {
                *p = o.pos + if dist > 1e-6 { d / dist } else { Vec3::Z } * r;
            }
        }
        Collider::Box { half } => {
            let local = o.quat.inverse() * (*p - o.pos);
            let depth = half - local.abs();
            if depth.x < 0.0 || depth.y < 0.0 || depth.z < 0.0 {
                return;
            }
            let mut l = local;
            let sign = |v: f32| if v < 0.0 { -1.0 } else { 1.0 };
            if depth.x < depth.y && depth.x < depth.z {
                l.x = half.x * sign(local.x);
            } else if depth.y < depth.z {
                l.y = half.y * sign(local.y);
            } else {
                l.z = half.z * sign(local.z);
            }
            *p = o.pos + o.quat * l;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    fn cube_at(z: f32) -> SoftSim {
        let m = primitives::cube(2.0);
        SoftSim::new(m.verts.iter().map(|v| *v + Vec3::new(0.0, 0.0, z)).collect(), &m.faces)
    }

    fn run(sim: &mut SoftSim, p: &SoftBody, secs: f32, track: &mut dyn FnMut(&SoftSim)) {
        let dt = 1.0 / 96.0;
        for i in 0..(secs / dt) as usize {
            let env = Env { gravity: Vec3::new(0.0, 0.0, -9.81), ground: true, obstacles: &[], fields: &[], time: i as f32 * dt, bounce: 0.0, friction: 0.5 };
            sim.step(p, &env, dt);
            track(sim);
        }
    }

    fn height(s: &SoftSim) -> f32 {
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for p in &s.x {
            lo = lo.min(p.z);
            hi = hi.max(p.z);
        }
        hi - lo
    }

    #[test]
    fn soft_cube_squashes_and_recovers() {
        let mut sim = cube_at(4.0);
        let p = SoftBody { stiffness: 0.3, damping: 0.1 };
        let mut min_h = f32::MAX;
        run(&mut sim, &p, 3.0, &mut |s| min_h = min_h.min(height(s)));
        assert!(min_h < 1.9, "never squashed: {min_h}");
        assert!(sim.x.iter().all(|p| p.z > -0.01 && p.is_finite()), "went through the ground or blew up");
        let h = height(&sim);
        assert!(h > 1.2, "stayed flat: {h}");
    }

    #[test]
    fn stiffer_bodies_squash_less() {
        let squash = |stiffness: f32| {
            let mut sim = cube_at(3.0);
            let mut min_h = f32::MAX;
            run(&mut sim, &SoftBody { stiffness, damping: 0.1 }, 2.0, &mut |s| min_h = min_h.min(height(s)));
            min_h
        };
        let (soft, hard) = (squash(0.1), squash(1.0));
        assert!(soft < hard, "soft {soft} vs stiff {hard}");
        assert!(hard > 1.8, "a stiff body must keep its shape: {hard}");
    }

    #[test]
    fn simulation_is_deterministic() {
        let go = || {
            let mut sim = cube_at(3.0);
            run(&mut sim, &SoftBody::default(), 1.0, &mut |_| {});
            sim.x
        };
        assert_eq!(go(), go());
    }

    #[test]
    fn soft_body_rests_on_an_obstacle() {
        let mut sim = cube_at(4.0);
        let platform = Obstacle { pos: Vec3::new(0.0, 0.0, 1.0), quat: Quat::IDENTITY, collider: Collider::Box { half: Vec3::new(3.0, 3.0, 0.5) } };
        let dt = 1.0 / 96.0;
        for _ in 0..(3.0 / dt) as usize {
            let env = Env { gravity: Vec3::new(0.0, 0.0, -9.81), ground: true, obstacles: &[platform], fields: &[], time: 0.0, bounce: 0.0, friction: 0.5 };
            sim.step(&SoftBody { stiffness: 0.8, damping: 0.3 }, &env, dt);
        }
        let low = sim.x.iter().map(|p| p.z).fold(f32::MAX, f32::min);
        assert!(low > 1.35, "sank into the platform: {low}");
    }
}
