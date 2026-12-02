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
    h2: f32,
    inv_h: f32,
    poly6_k: f32,
    spiky_k: f32,
    poly6_0: f32,
    inv_wq: f32,
    eps: f32,
    scorr_k: f32,
    inv_rho0: f32,
    lo: Vec3,
    hi: Vec3,
    visc: f32,
    // Reusable per-step scratch buffers (zero heap allocations after warmup).
    pred: Vec<Vec3>,
    lambda: Vec<f32>,
    delta: Vec<Vec3>,
    vel_scratch: Vec<Vec3>,
    old_v_scratch: Vec<Vec3>,
    grown_obs: Vec<Obstacle>,
    // Flat open-addressed counting-sort spatial hash & CSR neighbour list.
    ht_keys: Vec<IVec3>,
    ht_counts: Vec<u32>,
    ht_starts: Vec<u32>,
    ht_used: Vec<u32>,
    p_slot: Vec<u32>,
    p_cell: Vec<IVec3>,
    sorted_ids: Vec<u32>,
    nbr_off: Vec<u32>,
    nbr_data: Vec<u32>,
}

const ITERS: usize = 4;

#[inline]
fn cell_hash(c: IVec3) -> usize {
    ((c.x as u32).wrapping_mul(73856093)
        ^ (c.y as u32).wrapping_mul(19349663)
        ^ (c.z as u32).wrapping_mul(83492791)) as usize
}

#[inline]
fn poly6_const(r2: f32, h2: f32, poly6_k: f32) -> f32 {
    if r2 >= h2 {
        return 0.0;
    }
    let d = h2 - r2;
    poly6_k * d * d * d
}

#[inline]
fn spiky_grad_const(d: Vec3, r2: f32, h: f32, h2: f32, spiky_k: f32) -> Vec3 {
    if r2 >= h2 || r2 < 1e-14 {
        return Vec3::ZERO;
    }
    let r = r2.sqrt();
    let diff = h - r;
    d * (spiky_k * diff * diff / r)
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
        let h2 = h * h;
        let inv_h = 1.0 / h;
        let poly6_k = 315.0 / (64.0 * std::f32::consts::PI * h.powi(9));
        let spiky_k = -45.0 / (std::f32::consts::PI * h.powi(6));
        let poly6_0 = poly6_k * h2 * h2 * h2;
        let wq = poly6_const((0.2 * h) * (0.2 * h), h2, poly6_k);
        let inv_wq = 1.0 / wq;
        // Rest density: what a fully surrounded particle of the lattice sees.
        let mut rho0 = 0.0;
        for k in -3..=3 {
            for j in -3..=3 {
                for i in -3..=3 {
                    rho0 += poly6_const((Vec3::new(i as f32, j as f32, k as f32) * spacing).length_squared(), h2, poly6_k);
                }
            }
        }
        let wall = f.domain.max(1.0);
        let reach = Vec3::new(half.x.max(half.y), half.x.max(half.y), 0.0) * wall + Vec3::new(spacing, spacing, 0.0);
        let lo = Vec3::new(pos.x - reach.x, pos.y - reach.y, floor_z);
        let hi = Vec3::new(pos.x + reach.x, pos.y + reach.y, f32::MAX);
        let count = x.len();
        let ht_len = (count * 4).next_power_of_two().max(64);
        Self {
            v: vec![Vec3::ZERO; count],
            x,
            spacing,
            h,
            h2,
            inv_h,
            poly6_k,
            spiky_k,
            poly6_0,
            inv_wq,
            eps: 6.0 / h2,
            scorr_k: -0.1 * h2,
            inv_rho0: 1.0 / rho0,
            lo,
            hi,
            visc: f.viscosity.clamp(0.0, 1.0),
            pred: vec![Vec3::ZERO; count],
            lambda: vec![0.0; count],
            delta: vec![Vec3::ZERO; count],
            vel_scratch: vec![Vec3::ZERO; count],
            old_v_scratch: vec![Vec3::ZERO; count],
            grown_obs: Vec::new(),
            ht_keys: vec![IVec3::ZERO; ht_len],
            ht_counts: vec![0; ht_len],
            ht_starts: vec![0; ht_len],
            ht_used: Vec::with_capacity(count),
            p_slot: vec![0; count],
            p_cell: vec![IVec3::ZERO; count],
            sorted_ids: vec![0; count],
            nbr_off: vec![0; count + 1],
            nbr_data: Vec::with_capacity(count * 24),
        }
    }

    pub fn step(&mut self, env: &FluidEnv, dt: f32) {
        let n = self.x.len();
        if n == 0 {
            return;
        }
        // Keep scratch buffers sized if `self.x` was resized externally.
        if self.pred.len() != n {
            self.v.resize(n, Vec3::ZERO);
            self.pred.resize(n, Vec3::ZERO);
            self.lambda.resize(n, 0.0);
            self.delta.resize(n, Vec3::ZERO);
            self.vel_scratch.resize(n, Vec3::ZERO);
            self.old_v_scratch.resize(n, Vec3::ZERO);
            self.p_slot.resize(n, 0);
            self.p_cell.resize(n, IVec3::ZERO);
            self.sorted_ids.resize(n, 0);
            self.nbr_off.resize(n + 1, 0);
        }
        let want_ht = (n * 4).next_power_of_two().max(64);
        if self.ht_counts.len() < want_ht {
            self.ht_keys.resize(want_ht, IVec3::ZERO);
            self.ht_counts.resize(want_ht, 0);
            self.ht_starts.resize(want_ht, 0);
        }

        let h = self.h;
        let h2 = self.h2;
        let inv_h = self.inv_h;
        let poly6_k = self.poly6_k;
        let spiky_k = self.spiky_k;
        let poly6_0 = self.poly6_0;
        let inv_wq = self.inv_wq;
        let eps = self.eps;
        let scorr_k = self.scorr_k;
        let inv_rho0 = self.inv_rho0;

        let has_fields = !env.fields.is_empty();
        let g_dt = env.gravity * dt;
        for i in 0..n {
            if has_fields {
                self.v[i] += (env.gravity + forces::accel(env.fields, self.x[i], env.time)) * dt;
            } else {
                self.v[i] += g_dt;
            }
            // Nothing in a small scene should move faster than this.
            let sp2 = self.v[i].length_squared();
            if sp2 > 900.0 {
                self.v[i] *= 30.0 / sp2.sqrt();
            }
            self.pred[i] = self.x[i] + self.v[i] * dt;
        }

        // Pre-grow obstacles once for all solver iterations.
        let r = self.spacing * 0.5;
        let lo_x = self.lo.x + r;
        let hi_x = self.hi.x - r;
        let lo_y = self.lo.y + r;
        let hi_y = self.hi.y - r;
        let lo_z = self.lo.z + r;
        self.grown_obs.clear();
        for o in env.obstacles {
            let grown = match o.collider {
                Collider::Sphere { r: s } => Collider::Sphere { r: s + r },
                Collider::Box { half } => Collider::Box { half: half + Vec3::splat(r) },
            };
            self.grown_obs.push(Obstacle { collider: grown, ..*o });
        }

        // Flat spatial hash + CSR neighbour lists (preserves exact ascending particle order).
        let mask = self.ht_counts.len() - 1;
        for &s in &self.ht_used {
            self.ht_counts[s as usize] = 0;
        }
        self.ht_used.clear();
        for i in 0..n {
            let c = (self.pred[i] * inv_h).floor().as_ivec3();
            self.p_cell[i] = c;
            let mut slot = cell_hash(c) & mask;
            loop {
                let cnt = self.ht_counts[slot];
                if cnt == 0 {
                    self.ht_keys[slot] = c;
                    self.ht_counts[slot] = 1;
                    self.ht_used.push(slot as u32);
                    self.p_slot[i] = slot as u32;
                    break;
                }
                if self.ht_keys[slot] == c {
                    self.ht_counts[slot] = cnt + 1;
                    self.p_slot[i] = slot as u32;
                    break;
                }
                slot = (slot + 1) & mask;
            }
        }
        let mut off = 0u32;
        for &s in &self.ht_used {
            let su = s as usize;
            let cnt = self.ht_counts[su];
            self.ht_starts[su] = off;
            self.ht_counts[su] = off;
            off += cnt;
        }
        for i in 0..n {
            let su = self.p_slot[i] as usize;
            let pos = self.ht_counts[su] as usize;
            self.sorted_ids[pos] = i as u32;
            self.ht_counts[su] = (pos + 1) as u32;
        }
        // Build CSR neighbour array in the exact `dz, dy, dx` order.
        self.nbr_data.clear();
        self.nbr_off[0] = 0;
        for i in 0..n {
            let c = self.p_cell[i];
            let pi = self.pred[i];
            for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let nc = IVec3::new(c.x + dx, c.y + dy, c.z + dz);
                        let mut slot = cell_hash(nc) & mask;
                        loop {
                            let end = self.ht_counts[slot];
                            if end == 0 {
                                break;
                            }
                            if self.ht_keys[slot] == nc {
                                let start = self.ht_starts[slot] as usize;
                                for &j in &self.sorted_ids[start..end as usize] {
                                    let ju = j as usize;
                                    if ju != i && (self.pred[ju] - pi).length_squared() < h2 {
                                        self.nbr_data.push(j);
                                    }
                                }
                                break;
                            }
                            slot = (slot + 1) & mask;
                        }
                    }
                }
            }
            self.nbr_off[i + 1] = self.nbr_data.len() as u32;
        }

        let has_obs = !self.grown_obs.is_empty();
        for _ in 0..ITERS {
            for i in 0..n {
                let pi = self.pred[i];
                let mut rho = poly6_0;
                let mut grad_i = Vec3::ZERO;
                let mut sum = 0.0f32;
                let start = self.nbr_off[i] as usize;
                let end = self.nbr_off[i + 1] as usize;
                for &j in &self.nbr_data[start..end] {
                    let d = pi - self.pred[j as usize];
                    let r2 = d.length_squared();
                    if r2 < h2 {
                        let diff = h2 - r2;
                        rho += poly6_k * diff * diff * diff;
                        let g = spiky_grad_const(d, r2, h, h2, spiky_k) * inv_rho0;
                        grad_i += g;
                        sum += g.length_squared();
                    }
                }
                sum += grad_i.length_squared();
                // Only push apart: free surfaces must not be pulled together.
                let c = (rho * inv_rho0 - 1.0).max(0.0);
                self.lambda[i] = -c / (sum + eps);
            }
            for i in 0..n {
                let pi = self.pred[i];
                let li = self.lambda[i];
                let mut d = Vec3::ZERO;
                let start = self.nbr_off[i] as usize;
                let end = self.nbr_off[i + 1] as usize;
                for &j in &self.nbr_data[start..end] {
                    let ju = j as usize;
                    let r_vec = pi - self.pred[ju];
                    let r2 = r_vec.length_squared();
                    if r2 < h2 {
                        let diff = h2 - r2;
                        let s = poly6_k * diff * diff * diff * inv_wq;
                        let s2 = s * s;
                        let scorr = scorr_k * s2 * s2;
                        d += (li + self.lambda[ju] + scorr) * spiky_grad_const(r_vec, r2, h, h2, spiky_k);
                    }
                }
                self.delta[i] = d * inv_rho0;
            }
            for i in 0..n {
                let mut p = self.pred[i] + self.delta[i];
                p.x = p.x.clamp(lo_x, hi_x);
                p.y = p.y.clamp(lo_y, hi_y);
                if p.z < lo_z {
                    p.z = lo_z;
                }
                if has_obs {
                    for o in &self.grown_obs {
                        crate::softbody::push_out(&mut p, o);
                    }
                }
                self.pred[i] = p;
            }
        }

        // New velocities, plus a little viscosity (XSPH).
        let c = self.visc * 0.5;
        let inv_dt = 1.0 / dt;
        self.old_v_scratch.copy_from_slice(&self.v);
        for i in 0..n {
            self.vel_scratch[i] = (self.pred[i] - self.x[i]) * inv_dt;
        }
        if c > 0.0 {
            for i in 0..n {
                let pi = self.pred[i];
                let vi = self.vel_scratch[i];
                let mut dv = Vec3::ZERO;
                let mut rho = poly6_0;
                let start = self.nbr_off[i] as usize;
                let end = self.nbr_off[i + 1] as usize;
                for &j in &self.nbr_data[start..end] {
                    let ju = j as usize;
                    let r2 = (pi - self.pred[ju]).length_squared();
                    if r2 < h2 {
                        let diff = h2 - r2;
                        let w = poly6_k * diff * diff * diff;
                        dv += (self.vel_scratch[ju] - vi) * w;
                        rho += w;
                    }
                }
                let nv = vi + dv * (c / rho);
                self.v[i] = if nv.is_finite() { nv } else { self.old_v_scratch[i] };
                self.x[i] = pi;
            }
        } else {
            for i in 0..n {
                let nv = self.vel_scratch[i];
                self.v[i] = if nv.is_finite() { nv } else { self.old_v_scratch[i] };
                self.x[i] = self.pred[i];
            }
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
    let dx_len = dims.x as usize;
    let dy_len = dims.y as usize;
    let dz_len = dims.z as usize;
    let sxy = dx_len * dy_len;
    let total = sxy * dz_len;
    let mut field = vec![0.0f32; total];
    let inv_cs = 1.0 / cs;
    let reach2 = reach * reach;
    let inv_reach2 = 1.0 / reach2;
    let span = (reach * inv_cs).ceil() as i32;
    for p in points {
        let c = ((*p - lo) * inv_cs).round().as_ivec3();
        let z0 = (c.z - span).max(0);
        let z1 = (c.z + span).min(dims.z - 1);
        let y0 = (c.y - span).max(0);
        let y1 = (c.y + span).min(dims.y - 1);
        let x0 = (c.x - span).max(0);
        let x1 = (c.x + span).min(dims.x - 1);
        for gz in z0..=z1 {
            let dz = lo.z + gz as f32 * cs - p.z;
            let dz2 = dz * dz;
            if dz2 >= reach2 {
                continue;
            }
            let z_off = gz as usize * sxy;
            for gy in y0..=y1 {
                let dy = lo.y + gy as f32 * cs - p.y;
                let dyz2 = dz2 + dy * dy;
                if dyz2 >= reach2 {
                    continue;
                }
                let row_off = z_off + gy as usize * dx_len;
                for gx in x0..=x1 {
                    let dx = lo.x + gx as f32 * cs - p.x;
                    let d2 = (dyz2 + dx * dx) * inv_reach2;
                    if d2 < 1.0 {
                        let w = 1.0 - d2;
                        field[row_off + gx as usize] += w * w * w;
                    }
                }
            }
        }
    }
    let iso = 0.5f32;
    // One vertex per cell the surface crosses (flat grid instead of HashMap).
    let mut cell_vert = vec![u32::MAX; total];
    let mut verts: Vec<Vec3> = Vec::new();
    const EDGES: [(usize, usize); 12] = [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)];
    const CORNER_OFF: [Vec3; 8] = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(1.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::new(1.0, 0.0, 1.0),
        Vec3::new(0.0, 1.0, 1.0),
        Vec3::new(1.0, 1.0, 1.0),
    ];
    for z in 0..dz_len - 1 {
        let z_off = z * sxy;
        for y in 0..dy_len - 1 {
            let y_off = z_off + y * dx_len;
            for x in 0..dx_len - 1 {
                let base = y_off + x;
                let v0 = field[base] - iso;
                let v1 = field[base + 1] - iso;
                let v2 = field[base + dx_len] - iso;
                let v3 = field[base + dx_len + 1] - iso;
                let v4 = field[base + sxy] - iso;
                let v5 = field[base + sxy + 1] - iso;
                let v6 = field[base + sxy + dx_len] - iso;
                let v7 = field[base + sxy + dx_len + 1] - iso;
                let mask = ((v0 > 0.0) as u8)
                    | (((v1 > 0.0) as u8) << 1)
                    | (((v2 > 0.0) as u8) << 2)
                    | (((v3 > 0.0) as u8) << 3)
                    | (((v4 > 0.0) as u8) << 4)
                    | (((v5 > 0.0) as u8) << 5)
                    | (((v6 > 0.0) as u8) << 6)
                    | (((v7 > 0.0) as u8) << 7);
                if mask == 0 || mask == 0xff {
                    continue;
                }
                let vals = [v0, v1, v2, v3, v4, v5, v6, v7];
                let cell_base = lo + Vec3::new(x as f32, y as f32, z as f32) * cs;
                let mut sum = Vec3::ZERO;
                let mut cnt = 0u32;
                for (a, b) in EDGES {
                    if (vals[a] > 0.0) != (vals[b] > 0.0) {
                        let t = vals[a] / (vals[a] - vals[b]);
                        let pa = cell_base + CORNER_OFF[a] * cs;
                        let pb = cell_base + CORNER_OFF[b] * cs;
                        sum += pa.lerp(pb, t);
                        cnt += 1;
                    }
                }
                if cnt > 0 {
                    cell_vert[base] = verts.len() as u32;
                    verts.push(sum / cnt as f32);
                }
            }
        }
    }
    // One quad per grid edge the surface crosses, joining the 4 cells around it.
    let mut faces: Vec<Vec<u32>> = Vec::with_capacity(verts.len());
    let strides = [1usize, dx_len, sxy];
    for z in 1..dz_len - 1 {
        let z_off = z * sxy;
        for y in 1..dy_len - 1 {
            let y_off = z_off + y * dx_len;
            for x in 1..dx_len - 1 {
                let base = y_off + x;
                let inside = field[base] > iso;
                for axis in 0..3 {
                    let s_ax = strides[axis];
                    if (field[base + s_ax] > iso) == inside {
                        continue;
                    }
                    let su = strides[(axis + 1) % 3];
                    let sv = strides[(axis + 2) % 3];
                    let a = cell_vert[base - su - sv];
                    let b = cell_vert[base - sv];
                    let c = cell_vert[base];
                    let d = cell_vert[base - su];
                    if a != u32::MAX && b != u32::MAX && c != u32::MAX && d != u32::MAX {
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
