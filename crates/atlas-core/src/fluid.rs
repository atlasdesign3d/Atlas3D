//! A simple particle fluid (position-based fluids, an SPH relative).
//!
//! The source object's volume is filled with particles that fall, splash and
//! collide with the ground, the walls of the domain and rigid bodies. The
//! result is baked per frame and can be shown as points, or turned into a
//! surface mesh. Quality only changes how many particles are used.

use crate::forces::{self, FieldSrc};
use crate::mesh::Mesh;
use crate::physics::Collider;
use crate::sim::Obstacle;
use glam::{IVec3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Quality {
    Low,
    #[default]
    Medium,
    High,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Low, Quality::Medium, Quality::High];

    /// English name (also the translation key).
    pub fn name(self) -> &'static str {
        match self {
            Quality::Low => "Low",
            Quality::Medium => "Medium",
            Quality::High => "High",
        }
    }

    /// Particles used to fill the source volume.
    pub fn particles(self) -> usize {
        match self {
            Quality::Low => 500,
            Quality::Medium => 1400,
            Quality::High => 3200,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fluid {
    pub quality: Quality,
    /// 0 (water) to 1 (honey).
    pub viscosity: f32,
    /// How much wider than the source the fluid can spread (1 = a tank the
    /// size of the source, 6 = a wide floor).
    pub domain: f32,
}

impl Default for Fluid {
    fn default() -> Self {
        Self { quality: Quality::Medium, viscosity: 0.1, domain: 2.5 }
    }
}

pub struct FluidEnv<'a> {
    pub gravity: Vec3,
    pub ground: bool,
    pub obstacles: &'a [Obstacle],
    pub fields: &'a [FieldSrc],
    pub time: f32,
}

pub struct FluidSim {
    pub x: Vec<Vec3>,
    v: Vec<Vec3>,
    /// Distance between neighbouring particles at rest.
    pub spacing: f32,
    h: f32,
    rho0: f32,
    lo: Vec3,
    hi: Vec3,
    visc: f32,
}

const ITERS: usize = 4;

fn poly6(r2: f32, h: f32) -> f32 {
    let h2 = h * h;
    if r2 >= h2 {
        return 0.0;
    }
    315.0 / (64.0 * std::f32::consts::PI * h.powi(9)) * (h2 - r2).powi(3)
}

fn spiky_grad(d: Vec3, h: f32) -> Vec3 {
    let r = d.length();
    if r >= h || r < 1e-7 {
        return Vec3::ZERO;
    }
    -45.0 / (std::f32::consts::PI * h.powi(6)) * (h - r).powi(2) * (d / r)
}

impl FluidSim {
    /// Fill the source volume. `source` is the collider (world pose) of the
    /// source object; the domain is the source bounds scaled by `domain`.
    pub fn new(f: &Fluid, pos: Vec3, quat: Quat, source: Collider, floor_z: f32) -> Self {
        let half = match source {
            Collider::Sphere { r } => Vec3::splat(r),
            Collider::Box { half } => half,
        };
        let volume = match source {
            Collider::Sphere { r } => 4.0 / 3.0 * std::f32::consts::PI * r * r * r,
            Collider::Box { half } => 8.0 * half.x * half.y * half.z,
        };
        let spacing = (volume / f.quality.particles() as f32).cbrt().max(0.01);
        let n = (half * 2.0 / spacing).ceil().as_ivec3().max(IVec3::ONE);
        let mut x = Vec::new();
        for k in 0..n.z {
            for j in 0..n.y {
                for i in 0..n.x {
                    let local = (Vec3::new(i as f32 + 0.5, j as f32 + 0.5, k as f32 + 0.5) * spacing) - half;
                    let inside = match source {
                        Collider::Sphere { r } => local.length() <= r,
                        Collider::Box { half } => local.abs().cmple(half).all(),
                    };
                    if inside {
                        x.push(pos + quat * local);
                    }
                }
            }
        }
        let h = spacing * 2.0;
        // Rest density: what a fully surrounded particle of the lattice sees.
        let mut rho0 = 0.0;
        for k in -3..=3 {
            for j in -3..=3 {
                for i in -3..=3 {
                    rho0 += poly6((Vec3::new(i as f32, j as f32, k as f32) * spacing).length_squared(), h);
                }
            }
        }
        let wall = f.domain.max(1.0);
        let reach = Vec3::new(half.x.max(half.y), half.x.max(half.y), 0.0) * wall + Vec3::new(spacing, spacing, 0.0);
        let lo = Vec3::new(pos.x - reach.x, pos.y - reach.y, floor_z);
        let hi = Vec3::new(pos.x + reach.x, pos.y + reach.y, f32::MAX);
        Self { v: vec![Vec3::ZERO; x.len()], x, spacing, h, rho0, lo, hi, visc: f.viscosity.clamp(0.0, 1.0) }
    }

    fn collide(&self, p: &mut Vec3, obstacles: &[Obstacle]) {
        let r = self.spacing * 0.5;
        p.x = p.x.clamp(self.lo.x + r, self.hi.x - r);
        p.y = p.y.clamp(self.lo.y + r, self.hi.y - r);
        if p.z < self.lo.z + r {
            p.z = self.lo.z + r;
        }
        for o in obstacles {
            let grown = match o.collider {
                Collider::Sphere { r: s } => Collider::Sphere { r: s + r },
                Collider::Box { half } => Collider::Box { half: half + Vec3::splat(r) },
            };
            crate::softbody::push_out(p, &Obstacle { collider: grown, ..*o });
        }
    }

    pub fn step(&mut self, env: &FluidEnv, dt: f32) {
        let n = self.x.len();
        if n == 0 {
            return;
        }
        let h = self.h;
        let mut pred: Vec<Vec3> = Vec::with_capacity(n);
        for i in 0..n {
            let mut a = env.gravity;
            if !env.fields.is_empty() {
                a += forces::accel(env.fields, self.x[i], env.time);
            }
            self.v[i] += a * dt;
            // Nothing in a small scene should move faster than this.
            let sp = self.v[i].length();
            if sp > 30.0 {
                self.v[i] *= 30.0 / sp;
            }
            pred.push(self.x[i] + self.v[i] * dt);
        }
        // Neighbours (found once per step, as the paper does).
        let cell = |p: Vec3| (p / h).floor().as_ivec3();
        let mut grid: HashMap<IVec3, Vec<u32>> = HashMap::with_capacity(n);
        for (i, p) in pred.iter().enumerate() {
            grid.entry(cell(*p)).or_default().push(i as u32);
        }
        let mut nbrs: Vec<Vec<u32>> = Vec::with_capacity(n);
        for (i, p) in pred.iter().enumerate() {
            let c = cell(*p);
            let mut list = Vec::new();
            for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if let Some(cellv) = grid.get(&(c + IVec3::new(dx, dy, dz))) {
                            list.extend(cellv.iter().copied().filter(|&j| j as usize != i && (pred[j as usize] - *p).length_squared() < h * h));
                        }
                    }
                }
            }
            nbrs.push(list);
        }
        let eps = 6.0 / (h * h);
        let wq = poly6((0.2 * h) * (0.2 * h), h);
        let mut lambda = vec![0.0f32; n];
        let mut delta = vec![Vec3::ZERO; n];
        for _ in 0..ITERS {
            for i in 0..n {
                let mut rho = poly6(0.0, h);
                let mut grad_i = Vec3::ZERO;
                let mut sum = 0.0;
                for &j in &nbrs[i] {
                    let d = pred[i] - pred[j as usize];
                    rho += poly6(d.length_squared(), h);
                    let g = spiky_grad(d, h) / self.rho0;
                    grad_i += g;
                    sum += g.length_squared();
                }
                sum += grad_i.length_squared();
                // Only push apart: free surfaces must not be pulled together.
                let c = (rho / self.rho0 - 1.0).max(0.0);
                lambda[i] = -c / (sum + eps);
            }
            for i in 0..n {
                let mut d = Vec3::ZERO;
                for &j in &nbrs[i] {
                    let r = pred[i] - pred[j as usize];
                    let s = poly6(r.length_squared(), h) / wq;
                    let scorr = -0.1 * h * h * s.powi(4);
                    d += (lambda[i] + lambda[j as usize] + scorr) * spiky_grad(r, h);
                }
                delta[i] = d / self.rho0;
            }
            for i in 0..n {
                pred[i] += delta[i];
                let mut p = pred[i];
                self.collide(&mut p, env.obstacles);
                pred[i] = p;
            }
        }
        // New velocities, plus a little viscosity (XSPH).
        let c = self.visc * 0.5;
        let old_v = self.v.clone();
        for ((v, p), x) in self.v.iter_mut().zip(&pred).zip(&self.x) {
            *v = (*p - *x) / dt;
        }
        let vel = self.v.clone();
        for i in 0..n {
            let mut dv = Vec3::ZERO;
            let mut rho = poly6(0.0, h);
            for &j in &nbrs[i] {
                let w = poly6((pred[i] - pred[j as usize]).length_squared(), h);
                dv += (vel[j as usize] - vel[i]) * w;
                rho += w;
            }
            self.v[i] = vel[i] + dv / rho * c;
            // Particles pushed by walls only: ignore tiny numerical drift.
            if !self.v[i].is_finite() {
                self.v[i] = old_v[i];
            }
            self.x[i] = pred[i];
        }
    }
}

/// Droplet mesh: a tiny octahedron per particle (renders anywhere).
pub fn droplets(points: &[Vec3], radius: f32) -> Mesh {
    let mut verts = Vec::with_capacity(points.len() * 6);
    let mut faces = Vec::with_capacity(points.len() * 8);
    let dirs = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z];
    const F: [[u32; 3]; 8] = [[4, 0, 2], [4, 2, 1], [4, 1, 3], [4, 3, 0], [5, 2, 0], [5, 1, 2], [5, 3, 1], [5, 0, 3]];
    for p in points {
        let base = verts.len() as u32;
        verts.extend(dirs.iter().map(|d| *p + *d * radius));
        faces.extend(F.iter().map(|f| f.iter().map(|i| base + i).collect::<Vec<u32>>()));
    }
    let mut m = Mesh::new(verts, faces);
    m.smooth = true;
    m
}

/// Smooth surface around the particles (surface nets on a density grid).
pub fn surface_mesh(points: &[Vec3], spacing: f32) -> Mesh {
    if points.is_empty() {
        return Mesh::new(Vec::new(), Vec::new());
    }
    let reach = spacing * 2.0;
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for p in points {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    lo -= Vec3::splat(reach + spacing);
    hi += Vec3::splat(reach + spacing);
    // Cell size: fine enough to see the surface, coarse enough for a phone.
    let mut cs = spacing * 0.7;
    while ((hi - lo) / cs).max_element() > 90.0 {
        cs *= 1.2;
    }
    let dims = ((hi - lo) / cs).ceil().as_ivec3() + IVec3::ONE;
    let idx = |i: IVec3| (i.x + dims.x * (i.y + dims.y * i.z)) as usize;
    let mut field = vec![0.0f32; (dims.x * dims.y * dims.z) as usize];
    let span = (reach / cs).ceil() as i32;
    for p in points {
        let c = ((*p - lo) / cs).round().as_ivec3();
        for dz in -span..=span {
            for dy in -span..=span {
                for dx in -span..=span {
                    let g = c + IVec3::new(dx, dy, dz);
                    if g.cmplt(IVec3::ZERO).any() || g.cmpge(dims).any() {
                        continue;
                    }
                    let d2 = (lo + g.as_vec3() * cs - *p).length_squared() / (reach * reach);
                    if d2 < 1.0 {
                        let w = 1.0 - d2;
                        field[idx(g)] += w * w * w;
                    }
                }
            }
        }
    }
    let iso = 0.5;
    let at = |i: IVec3| field[idx(i)] - iso;
    // One vertex per cell the surface crosses.
    let mut cell_vert: HashMap<IVec3, u32> = HashMap::new();
    let mut verts: Vec<Vec3> = Vec::new();
    const EDGES: [(usize, usize); 12] = [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)];
    for z in 0..dims.z - 1 {
        for y in 0..dims.y - 1 {
            for x in 0..dims.x - 1 {
                let c = IVec3::new(x, y, z);
                let corner = |k: usize| c + IVec3::new((k & 1) as i32, ((k >> 1) & 1) as i32, ((k >> 2) & 1) as i32);
                let vals: Vec<f32> = (0..8).map(|k| at(corner(k))).collect();
                let mut sum = Vec3::ZERO;
                let mut cnt = 0;
                for (a, b) in EDGES {
                    if (vals[a] > 0.0) != (vals[b] > 0.0) {
                        let t = vals[a] / (vals[a] - vals[b]);
                        let pa = lo + corner(a).as_vec3() * cs;
                        let pb = lo + corner(b).as_vec3() * cs;
                        sum += pa.lerp(pb, t);
                        cnt += 1;
                    }
                }
                if cnt > 0 {
                    cell_vert.insert(c, verts.len() as u32);
                    verts.push(sum / cnt as f32);
                }
            }
        }
    }
    // One quad per grid edge the surface crosses, joining the 4 cells around it.
    let mut faces: Vec<Vec<u32>> = Vec::new();
    for z in 1..dims.z - 1 {
        for y in 1..dims.y - 1 {
            for x in 1..dims.x - 1 {
                let p = IVec3::new(x, y, z);
                let inside = at(p) > 0.0;
                for axis in 0..3 {
                    let mut q = p;
                    q[axis] += 1;
                    if q[axis] >= dims[axis] || (at(q) > 0.0) == inside {
                        continue;
                    }
                    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                    let off = |du: i32, dv: i32| {
                        let mut c = p;
                        c[u] += du;
                        c[v] += dv;
                        cell_vert.get(&c).copied()
                    };
                    if let (Some(a), Some(b), Some(c), Some(d)) = (off(-1, -1), off(0, -1), off(0, 0), off(-1, 0)) {
                        faces.push(if inside { vec![a, b, c, d] } else { vec![a, d, c, b] });
                    }
                }
            }
        }
    }
    let mut m = Mesh::new(verts, faces);
    m.smooth = true;
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(quality: Quality) -> FluidSim {
        let f = Fluid { quality, viscosity: 0.1, domain: 2.0 };
        FluidSim::new(&f, Vec3::new(0.0, 0.0, 2.0), Quat::IDENTITY, Collider::Box { half: Vec3::new(0.8, 0.8, 0.8) }, 0.0)
    }

    fn run(sim: &mut FluidSim, secs: f32, obstacles: &[Obstacle]) {
        let dt = 1.0 / 48.0;
        for i in 0..(secs / dt) as usize {
            sim.step(&FluidEnv { gravity: Vec3::new(0.0, 0.0, -9.81), ground: true, obstacles, fields: &[], time: i as f32 * dt }, dt);
        }
    }

    #[test]
    fn quality_sets_the_particle_count() {
        let (l, m, h) = (block(Quality::Low).x.len(), block(Quality::Medium).x.len(), block(Quality::High).x.len());
        assert!(l < m && m < h, "{l} {m} {h}");
        assert!((300..800).contains(&l), "low: {l}");
    }

    #[test]
    fn fluid_falls_and_spreads_on_the_floor() {
        let mut sim = block(Quality::Low);
        let n = sim.x.len();
        run(&mut sim, 3.0, &[]);
        assert!(sim.x.iter().all(|p| p.is_finite()));
        assert_eq!(sim.x.len(), n);
        let top = sim.x.iter().map(|p| p.z).fold(f32::MIN, f32::max);
        let low = sim.x.iter().map(|p| p.z).fold(f32::MAX, f32::min);
        assert!(low >= -0.001, "sank through the floor: {low}");
        // The 1.6 m tall block collapses into a puddle inside its domain.
        assert!(top < 1.2, "did not collapse: top = {top}");
        let reach = sim.x.iter().map(|p| p.x.abs().max(p.y.abs())).fold(0.0, f32::max);
        assert!(reach > 0.9 && reach < 1.8, "reach {reach}");
    }

    #[test]
    fn fluid_stays_out_of_obstacles() {
        let mut sim = block(Quality::Low);
        let slab = Obstacle { pos: Vec3::new(0.0, 0.0, 0.6), quat: Quat::IDENTITY, collider: Collider::Box { half: Vec3::new(3.0, 3.0, 0.2) } };
        run(&mut sim, 2.0, &[slab]);
        // Nothing ends up inside the slab (z 0.4..0.8 over |x|,|y| < 3).
        let inside = sim.x.iter().filter(|p| p.z > 0.45 && p.z < 0.75).count();
        assert_eq!(inside, 0);
    }

    #[test]
    fn simulation_is_deterministic() {
        let go = || {
            let mut s = block(Quality::Low);
            run(&mut s, 0.5, &[]);
            s.x
        };
        assert_eq!(go(), go());
    }

    #[test]
    fn surface_of_a_ball_of_particles_is_closed_and_outward() {
        let s = 0.1;
        let mut pts = Vec::new();
        for i in -5..=5 {
            for j in -5..=5 {
                for k in -5..=5 {
                    let p = Vec3::new(i as f32, j as f32, k as f32) * s;
                    if p.length() <= 0.5 {
                        pts.push(p);
                    }
                }
            }
        }
        let m = surface_mesh(&pts, s);
        assert!(m.faces.len() > 100, "faces: {}", m.faces.len());
        // Outward winding: signed volume (divergence theorem) is positive.
        let mut vol = 0.0;
        for f in &m.faces {
            for t in 1..f.len() - 1 {
                let (a, b, c) = (m.verts[f[0] as usize], m.verts[f[t] as usize], m.verts[f[t + 1] as usize]);
                vol += a.dot(b.cross(c)) / 6.0;
            }
        }
        let ideal = 4.0 / 3.0 * std::f32::consts::PI * 0.125;
        assert!(vol > ideal * 0.6 && vol < ideal * 1.6, "volume {vol} vs {ideal}");
    }

    #[test]
    fn droplets_make_one_octahedron_per_particle() {
        let m = droplets(&[Vec3::ZERO, Vec3::X], 0.05);
        assert_eq!(m.verts.len(), 12);
        assert_eq!(m.faces.len(), 16);
    }
}
