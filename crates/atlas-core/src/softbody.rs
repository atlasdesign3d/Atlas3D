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
    // Reusable scratch buffers to avoid per-step heap allocations.
    pred: Vec<Vec3>,
    hit_ground: Vec<bool>,
}

const ITERS: usize = 4;

impl SoftSim {
    /// `world` are the vertex positions at the start.
    pub fn new(world: Vec<Vec3>, faces: &[Vec<u32>]) -> Self {
        let len = world.len();
        let n = len.max(1) as f32;
        let cm = world.iter().copied().sum::<Vec3>() / n;
        let mut raw_edges = Vec::with_capacity(faces.len() * 4);
        for f in faces {
            let fl = f.len();
            for i in 0..fl {
                let (a, b) = ekey(f[i], f[(i + 1) % fl]);
                if a != b {
                    raw_edges.push((a, b));
                }
            }
        }
        raw_edges.sort_unstable();
        raw_edges.dedup();
        let edges = raw_edges
            .into_iter()
            .map(|(a, b)| (a, b, (world[a as usize] - world[b as usize]).length()))
            .collect();
        let q = world.iter().map(|p| *p - cm).collect();
        Self {
            v: vec![Vec3::ZERO; len],
            q,
            x: world,
            edges,
            rot: Quat::IDENTITY,
            pred: vec![Vec3::ZERO; len],
            hit_ground: vec![false; len],
        }
    }

    pub fn center(&self) -> Vec3 {
        self.x.iter().copied().sum::<Vec3>() / self.x.len().max(1) as f32
    }

    pub fn step(&mut self, p: &SoftBody, env: &Env, dt: f32) {
        let n = self.x.len();
        if n == 0 {
            return;
        }
        if self.pred.len() != n {
            self.pred.resize(n, Vec3::ZERO);
            self.hit_ground.resize(n, false);
        }
        let stiff = p.stiffness.powi(3).clamp(0.001, 1.0);
        let half_stiff = 0.5 * stiff;
        let has_fields = !env.fields.is_empty();
        let g_dt = env.gravity * dt;
        for i in 0..n {
            if has_fields {
                self.v[i] += (env.gravity + forces::accel(env.fields, self.x[i], env.time)) * dt;
            } else {
                self.v[i] += g_dt;
            }
            self.pred[i] = self.x[i] + self.v[i] * dt;
            self.hit_ground[i] = false;
        }
        let inv_n = 1.0 / n as f32;
        let k_fric = 1.0 - env.friction.clamp(0.0, 1.0);
        let has_obs = !env.obstacles.is_empty();
        for _ in 0..ITERS {
            // Edges keep their length.
            for &(a, b, l) in &self.edges {
                let pa = self.pred[a as usize];
                let pb = self.pred[b as usize];
                let d = pb - pa;
                let len2 = d.length_squared();
                if len2 > 1e-18 {
                    let len = len2.sqrt();
                    let c = d * ((len - l) / len * half_stiff);
                    self.pred[a as usize] = pa + c;
                    self.pred[b as usize] = pb - c;
                }
            }
            // Shape matching: pull toward the best rigid fit.
            let mut cm = Vec3::ZERO;
            for &pos in &self.pred {
                cm += pos;
            }
            cm *= inv_n;
            let mut a = Mat3::ZERO;
            for (&pos, &q) in self.pred.iter().zip(&self.q) {
                let r = pos - cm;
                a.x_axis += r * q.x;
                a.y_axis += r * q.y;
                a.z_axis += r * q.z;
            }
            self.rot = extract_rotation(a, self.rot);
            let r_mat = Mat3::from_quat(self.rot);
            for (pos, &q) in self.pred.iter_mut().zip(&self.q) {
                let goal = cm + r_mat * q;
                *pos += (goal - *pos) * stiff;
            }
            // Collisions.
            if env.ground || has_obs {
                for (i, pos) in self.pred.iter_mut().enumerate() {
                    if env.ground && pos.z < 0.0 {
                        pos.z = 0.0;
                        let xi = self.x[i];
                        pos.x = xi.x + (pos.x - xi.x) * k_fric;
                        pos.y = xi.y + (pos.y - xi.y) * k_fric;
                        self.hit_ground[i] = true;
                    }
                    if has_obs {
                        for o in env.obstacles {
                            push_out(pos, o);
                        }
                    }
                }
            }
        }
        // Velocities from the motion; damp the wobble but keep the overall
        // movement (so a falling blob keeps falling).
        let inv = 1.0 / dt;
        let mut vcm = Vec3::ZERO;
        let bounce_k = env.bounce * 0.5;
        for i in 0..n {
            let pre = self.v[i];
            let mut nv = (self.pred[i] - self.x[i]) * inv;
            if self.hit_ground[i] && pre.z < -1.0 && env.bounce > 0.0 {
                nv.z = nv.z.max(-pre.z * bounce_k);
            }
            self.v[i] = nv;
            vcm += nv;
        }
        vcm *= inv_n;
        let keep = 1.0 - p.damping.clamp(0.0, 1.0) * 0.5;
        for ((v, x), &pos) in self.v.iter_mut().zip(self.x.iter_mut()).zip(&self.pred) {
            *v = vcm + (*v - vcm) * keep;
            *x = pos;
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
        let w2 = omega.length_squared();
        if w2 < 1e-18 {
            break;
        }
        let w = w2.sqrt();
        q = (Quat::from_axis_angle(omega / w, w) * q).normalize();
    }
    q
}

/// Move `p` out of the obstacle (the surface it was pushed to).
#[inline]
pub fn push_out(p: &mut Vec3, o: &Obstacle) {
    match o.collider {
        Collider::Sphere { r } => {
            let d = *p - o.pos;
            let d2 = d.length_squared();
            if d2 < r * r {
                let dir = if d2 > 1e-12 { d * d2.sqrt().recip() } else { Vec3::Z };
                *p = o.pos + dir * r;
            }
        }
        Collider::Box { half } => {
            let local = o.quat.conjugate() * (*p - o.pos);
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
