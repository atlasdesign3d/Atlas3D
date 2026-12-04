//! Soft bodies: substepped XPBD elastic meshes that squash, bulge, and bounce back.
//!
//! Every vertex is a particle governed by timestep-independent XPBD constraints
//! (Macklin et al. MIG 2016):
//! - Compliant edge distance constraints (stretch resistance).
//! - Closed-mesh global volume conservation (hydrostatic overpressure preventing
//!   flattening or inversion while creating natural sideways bulge).
//! - Compliant rigid shape matching (restoring the mesh's rest shape without exploding).

use crate::forces::{self, FieldSrc};
use crate::mesh::ekey;
use crate::physics::Collider;
use crate::sim::Obstacle;
use crate::xpbd::{
    mesh_signed_volume, solve_distance_xpbd, solve_mesh_volume_xpbd, solve_shape_matching_xpbd,
};
use glam::{Quat, Vec3};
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
    inv_mass: Vec<f32>,
    /// Rest offsets from the rest center of mass.
    q: Vec<Vec3>,
    edges: Vec<(u32, u32, f32)>,
    tris: Vec<[u32; 3]>,
    rest_volume: f32,
    preserve_volume: bool,
    rot: Quat,
    // Reusable scratch buffers to avoid per-step heap allocations.
    pred: Vec<Vec3>,
    hit_ground: Vec<bool>,
    edge_lambdas: Vec<f32>,
    shape_lambdas: Vec<Vec3>,
    vol_grad: Vec<Vec3>,
}

const SUBSTEPS: usize = 4;
const ITERS_PER_SUBSTEP: usize = 1;

fn is_closed_surface(tris: &[[u32; 3]]) -> bool {
    if tris.len() < 4 {
        return false;
    }
    let mut directed: Vec<(u32, u32)> = Vec::with_capacity(tris.len() * 3);
    for &[a, b, c] in tris {
        directed.push((a, b));
        directed.push((b, c));
        directed.push((c, a));
    }
    directed.sort_unstable();
    for &(a, b) in &directed {
        if directed.binary_search(&(b, a)).is_err() {
            return false;
        }
    }
    true
}

impl SoftSim {
    /// `world` are the vertex positions at the start.
    pub fn new(world: Vec<Vec3>, faces: &[Vec<u32>]) -> Self {
        let len = world.len();
        let n = len.max(1) as f32;
        let cm = world.iter().copied().sum::<Vec3>() / n;
        let mut raw_edges = Vec::with_capacity(faces.len() * 4);
        let mut tris = Vec::with_capacity(faces.len() * 2);
        for f in faces {
            let fl = f.len();
            for i in 0..fl {
                let (a, b) = ekey(f[i], f[(i + 1) % fl]);
                if a != b && (b as usize) < len {
                    raw_edges.push((a, b));
                }
            }
            if fl >= 3 {
                for k in 1..fl - 1 {
                    let (a, b, c) = (f[0], f[k], f[k + 1]);
                    if (a as usize) < len && (b as usize) < len && (c as usize) < len {
                        tris.push([a, b, c]);
                    }
                }
            }
        }
        raw_edges.sort_unstable();
        raw_edges.dedup();
        let edges: Vec<(u32, u32, f32)> = raw_edges
            .into_iter()
            .map(|(a, b)| (a, b, (world[a as usize] - world[b as usize]).length()))
            .collect();
        let mut rest_volume = mesh_signed_volume(&world, &tris);
        // If triangles have inward winding, flip them so signed volume is positive.
        if rest_volume < 0.0 {
            for t in &mut tris {
                t.swap(1, 2);
            }
            rest_volume = -rest_volume;
        }
        let preserve_volume = rest_volume > 1e-5 && is_closed_surface(&tris);
        let q = world.iter().map(|p| *p - cm).collect();
        let edge_count = edges.len();
        Self {
            v: vec![Vec3::ZERO; len],
            inv_mass: vec![1.0; len],
            q,
            x: world,
            edges,
            tris,
            rest_volume,
            preserve_volume,
            rot: Quat::IDENTITY,
            pred: vec![Vec3::ZERO; len],
            hit_ground: vec![false; len],
            edge_lambdas: vec![0.0; edge_count],
            shape_lambdas: vec![Vec3::ZERO; len],
            vol_grad: vec![Vec3::ZERO; len],
        }
    }

    pub fn center(&self) -> Vec3 {
        self.x.iter().copied().sum::<Vec3>() / self.x.len().max(1) as f32
    }

    /// Current enclosed signed volume of the mesh (useful for monitoring compression/inversion).
    pub fn volume(&self) -> f32 {
        mesh_signed_volume(&self.x, &self.tris)
    }

    /// Rest signed volume recorded at initialization.
    pub fn rest_volume(&self) -> f32 {
        self.rest_volume
    }

    pub fn step(&mut self, p: &SoftBody, env: &Env, dt: f32) {
        let n = self.x.len();
        if n == 0 || dt <= 0.0 {
            return;
        }
        if self.pred.len() != n {
            self.pred.resize(n, Vec3::ZERO);
            self.hit_ground.resize(n, false);
            self.inv_mass.resize(n, 1.0);
            self.shape_lambdas.resize(n, Vec3::ZERO);
            self.vol_grad.resize(n, Vec3::ZERO);
        }
        if self.edge_lambdas.len() != self.edges.len() {
            self.edge_lambdas.resize(self.edges.len(), 0.0);
        }

        let s = p.stiffness.clamp(0.05, 1.0);
        let t = 1.0 - s;
        // Timestep-independent XPBD compliances: stiff=1 -> near-rigid, stiff=0.1 -> soft jelly.
        let edge_compliance = 0.0001 + 0.035 * t * t * t;
        let shape_compliance = 0.00015 + 0.055 * t * t * t;
        let vol_compliance = 0.00005 + 0.0015 * t * t;

        let sub_dt = dt / SUBSTEPS as f32;
        let inv_sub_dt = 1.0 / sub_dt.max(1e-8);
        let inv_n = 1.0 / n as f32;
        let mu = env.friction.clamp(0.0, 2.0);
        let has_obs = !env.obstacles.is_empty();
        let has_fields = !env.fields.is_empty();
        let g_dt = env.gravity * sub_dt;
        let bounce_k = env.bounce.clamp(0.0, 1.0);
        // Timestep-independent internal vibration damping (preserves center-of-mass motion).
        let damp_rate = p.damping.clamp(0.0, 1.0) * 6.0;
        let keep = (-damp_rate * sub_dt).exp();

        for sub in 0..SUBSTEPS {
            let sub_time = env.time + sub as f32 * sub_dt;
            for i in 0..n {
                if has_fields {
                    self.v[i] +=
                        (env.gravity + forces::accel(env.fields, self.x[i], sub_time)) * sub_dt;
                } else {
                    self.v[i] += g_dt;
                }
                self.pred[i] = self.x[i] + self.v[i] * sub_dt;
                self.hit_ground[i] = false;
            }

            // Reset XPBD Lagrange multipliers for this substep.
            self.edge_lambdas.fill(0.0);
            self.shape_lambdas.fill(Vec3::ZERO);
            let mut vol_lambda = 0.0f32;

            if env.ground {
                for (i, pos) in self.pred.iter_mut().enumerate() {
                    if pos.z < 0.0 {
                        pos.z = 0.0;
                        self.hit_ground[i] = true;
                    }
                }
            }

            for _ in 0..ITERS_PER_SUBSTEP {
                // 1. XPBD edge stretch constraints.
                for (&(a, b, rest_len), lam) in self.edges.iter().zip(&mut self.edge_lambdas) {
                    let (ia, ib) = (a as usize, b as usize);
                    let (mut pa, mut pb) = (self.pred[ia], self.pred[ib]);
                    solve_distance_xpbd(
                        &mut pa,
                        &mut pb,
                        self.inv_mass[ia],
                        self.inv_mass[ib],
                        rest_len,
                        edge_compliance,
                        sub_dt,
                        lam,
                    );
                    self.pred[ia] = pa;
                    self.pred[ib] = pb;
                }

                // 2. XPBD global volume preservation (prevents collapse/inversion).
                if self.preserve_volume {
                    solve_mesh_volume_xpbd(
                        &mut self.pred,
                        &self.inv_mass,
                        &self.tris,
                        self.rest_volume,
                        vol_compliance,
                        sub_dt,
                        &mut vol_lambda,
                        &mut self.vol_grad,
                    );
                }

                // 3. XPBD compliant shape matching.
                solve_shape_matching_xpbd(
                    &mut self.pred,
                    &self.inv_mass,
                    &self.q,
                    &mut self.rot,
                    shape_compliance,
                    sub_dt,
                    &mut self.shape_lambdas,
                );

                // 4. Collisions with ground (Coulomb friction) & obstacles.
                if env.ground || has_obs {
                    for (i, pos) in self.pred.iter_mut().enumerate() {
                        if env.ground && pos.z < 0.0 {
                            let pen = -pos.z;
                            pos.z = 0.0;
                            if mu > 0.0 {
                                let xi = self.x[i];
                                let dx = pos.x - xi.x;
                                let dy = pos.y - xi.y;
                                let slide = (dx * dx + dy * dy).sqrt();
                                if slide > 1e-12 {
                                    let max_fric = mu * pen;
                                    if slide <= max_fric {
                                        pos.x = xi.x;
                                        pos.y = xi.y;
                                    } else {
                                        let scale = (slide - max_fric) / slide;
                                        pos.x = xi.x + dx * scale;
                                        pos.y = xi.y + dy * scale;
                                    }
                                }
                            }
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

            // Derive velocities from XPBD position deltas; apply bounce & internal damping.
            let mut vcm = Vec3::ZERO;
            for i in 0..n {
                let pre = self.v[i];
                let mut nv = (self.pred[i] - self.x[i]) * inv_sub_dt;
                if self.hit_ground[i] && pre.z < -0.75 && bounce_k > 0.0 {
                    nv.z = nv.z.max(-pre.z * bounce_k);
                }
                self.v[i] = nv;
                vcm += nv;
            }
            vcm *= inv_n;
            for ((v, x), &pos) in self.v.iter_mut().zip(self.x.iter_mut()).zip(&self.pred) {
                *v = vcm + (*v - vcm) * keep;
                *x = pos;
            }
        }
    }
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

    #[test]
    fn xpbd_softbody_preserves_volume_on_floor_bounce() {
        let mut sim = cube_at(4.0);
        let v0 = sim.rest_volume();
        assert!((v0 - 8.0).abs() < 1e-4, "rest volume = {v0}");
        let p = SoftBody { stiffness: 0.3, damping: 0.08 };
        let dt = 1.0 / 96.0;
        let mut min_vol = f32::MAX;
        let mut min_cz = f32::MAX;
        let mut touched = false;
        let mut bounce_apex = 0.0f32;
        for i in 0..(3.0 / dt) as usize {
            let env = Env {
                gravity: Vec3::new(0.0, 0.0, -9.81),
                ground: true,
                obstacles: &[],
                fields: &[],
                time: i as f32 * dt,
                bounce: 0.7,
                friction: 0.4,
            };
            sim.step(&p, &env, dt);
            let v = sim.volume();
            assert!(v.is_finite() && v > 0.0, "softbody inverted or blew up: vol={v}");
            min_vol = min_vol.min(v);
            let cz = sim.center().z;
            min_cz = min_cz.min(cz);
            if cz < 0.95 {
                touched = true;
            }
            if touched {
                bounce_apex = bounce_apex.max(cz);
            }
        }
        assert!(touched && min_cz < 0.95, "softbody never squashed: min_cz={min_cz}");
        assert!(bounce_apex > 1.2, "softbody failed to bounce above rest height 1.0: apex={bounce_apex}");
        assert!(min_vol > v0 * 0.85, "excessive volume collapse during impact: {min_vol} vs {v0}");
        assert!((sim.volume() - v0).abs() / v0 < 0.05, "volume did not recover: {} vs {v0}", sim.volume());
    }
}
