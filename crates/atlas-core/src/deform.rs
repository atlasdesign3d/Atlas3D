//! Deformation and shape modifiers: Lattice, Shrinkwrap, Hook, Cast, Screw,
//! Wireframe, Skin and Bevel. Pure functions over meshes (no scene access);
//! `modifiers.rs` calls them with the data of the target objects.

use crate::mesh::{fast_map_with_capacity, FastHashMap, Mesh};
pub use crate::mesh_tools::BevelParams;
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};

// ------------------------------------------------------------------ lattice

/// A grid of control points. Lives in the lattice object's own space, where
/// the undeformed grid fills the cube from -0.5 to 0.5 (scale the object to
/// resize it). Moving points deforms every mesh that uses it as a Lattice
/// modifier target.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lattice {
    pub res: [u32; 3],
    /// Current point positions, index `i + res.x * (j + res.y * k)`.
    pub points: Vec<Vec3>,
}

impl Lattice {
    pub const MAX_RES: u32 = 8;

    pub fn new(res: [u32; 3]) -> Self {
        let res = res.map(|r| r.clamp(2, Self::MAX_RES));
        let mut l = Self { res, points: Vec::new() };
        l.reset();
        l
    }

    pub fn index(&self, i: u32, j: u32, k: u32) -> usize {
        (i + self.res[0] * (j + self.res[1] * k)) as usize
    }

    /// Undeformed position of point `(i, j, k)`.
    pub fn rest(&self, i: u32, j: u32, k: u32) -> Vec3 {
        let f = |n: u32, r: u32| n as f32 / (r - 1) as f32 - 0.5;
        Vec3::new(f(i, self.res[0]), f(j, self.res[1]), f(k, self.res[2]))
    }

    pub fn rest_of(&self, idx: usize) -> Vec3 {
        let (rx, ry) = (self.res[0] as usize, self.res[1] as usize);
        self.rest((idx % rx) as u32, ((idx / rx) % ry) as u32, (idx / (rx * ry)) as u32)
    }

    pub fn reset(&mut self) {
        let mut pts = Vec::with_capacity((self.res[0] * self.res[1] * self.res[2]) as usize);
        for k in 0..self.res[2] {
            for j in 0..self.res[1] {
                for i in 0..self.res[0] {
                    pts.push(self.rest(i, j, k));
                }
            }
        }
        self.points = pts;
    }

    /// Whether `points` matches `res` (files from other versions may not).
    pub fn is_valid(&self) -> bool {
        self.points.len() == (self.res[0] * self.res[1] * self.res[2]) as usize
    }

    /// Change the resolution keeping the current deformation (resampled).
    pub fn set_res(&mut self, res: [u32; 3]) {
        let res = res.map(|r| r.clamp(2, Self::MAX_RES));
        if res == self.res {
            return;
        }
        let old = self.clone();
        self.res = res;
        self.reset();
        if old.is_valid() {
            for idx in 0..self.points.len() {
                let r = self.rest_of(idx);
                self.points[idx] = r + old.offset_at(r + Vec3::splat(0.5));
            }
        }
    }

    /// Displacement at `u` (lattice space moved to 0..1, clamped), trilinear.
    pub fn offset_at(&self, u: Vec3) -> Vec3 {
        if !self.is_valid() {
            return Vec3::ZERO;
        }
        let mut lo = [0u32; 3];
        let mut t = [0.0f32; 3];
        for a in 0..3 {
            let x = u[a].clamp(0.0, 1.0) * (self.res[a] - 1) as f32;
            let f = x.floor().min((self.res[a] - 2) as f32);
            lo[a] = f as u32;
            t[a] = x - f;
        }
        let mut acc = Vec3::ZERO;
        for dk in 0..2 {
            for dj in 0..2 {
                for di in 0..2 {
                    let w = (if di == 1 { t[0] } else { 1.0 - t[0] })
                        * (if dj == 1 { t[1] } else { 1.0 - t[1] })
                        * (if dk == 1 { t[2] } else { 1.0 - t[2] });
                    if w == 0.0 {
                        continue;
                    }
                    let (i, j, k) = (lo[0] + di, lo[1] + dj, lo[2] + dk);
                    acc += w * (self.points[self.index(i, j, k)] - self.rest(i, j, k));
                }
            }
        }
        acc
    }

    /// Wire segments (pairs of points, lattice space) to draw the grid.
    pub fn segments(&self) -> Vec<(Vec3, Vec3)> {
        let mut v = Vec::new();
        if !self.is_valid() {
            return v;
        }
        let [rx, ry, rz] = self.res;
        for k in 0..rz {
            for j in 0..ry {
                for i in 0..rx {
                    let p = self.points[self.index(i, j, k)];
                    if i + 1 < rx {
                        v.push((p, self.points[self.index(i + 1, j, k)]));
                    }
                    if j + 1 < ry {
                        v.push((p, self.points[self.index(i, j + 1, k)]));
                    }
                    if k + 1 < rz {
                        v.push((p, self.points[self.index(i, j, k + 1)]));
                    }
                }
            }
        }
        v
    }
}

/// Deform `m` (object space, `world` = its matrix) by a lattice whose matrix
/// is `lat_world`. `strength` blends 0 (off) to 1 (full).
pub fn lattice_deform(m: &Mesh, world: Mat4, lat: &Lattice, lat_world: Mat4, strength: f32) -> Mesh {
    let mut out = m.clone();
    if !lat.is_valid() || strength == 0.0 {
        return out;
    }
    let [rx, ry, rz] = lat.res;
    let (rxu, ryu) = (rx as usize, ry as usize);
    let sy = rxu;
    let sz = rxu * ryu;
    // Precompute per-control-point displacement once instead of calling rest() 8x per vertex.
    let mut offsets = Vec::with_capacity(lat.points.len());
    for k in 0..rz {
        let rk = k as f32 / (rz - 1) as f32 - 0.5;
        for j in 0..ry {
            let rj = j as f32 / (ry - 1) as f32 - 0.5;
            for i in 0..rx {
                let ri = i as f32 / (rx - 1) as f32 - 0.5;
                let idx = i as usize + sy * j as usize + sz * k as usize;
                offsets.push(lat.points[idx] - Vec3::new(ri, rj, rk));
            }
        }
    }
    let scale = Vec3::new((rx - 1) as f32, (ry - 1) as f32, (rz - 1) as f32);
    let max_lo = Vec3::new((rx - 2) as f32, (ry - 2) as f32, (rz - 2) as f32);

    let to_lat = lat_world.inverse() * world;
    let back = world.inverse() * lat_world;
    for v in &mut out.verts {
        let p = to_lat.transform_point3(*v);
        let u = (p + Vec3::splat(0.5)).clamp(Vec3::ZERO, Vec3::ONE) * scale;
        let f = u.floor().min(max_lo);
        let t = u - f;
        let (ix, iy, iz) = (f.x as usize, f.y as usize, f.z as usize);
        let base = ix + sy * iy + sz * iz;
        let c00 = offsets[base].lerp(offsets[base + 1], t.x);
        let c10 = offsets[base + sy].lerp(offsets[base + sy + 1], t.x);
        let c01 = offsets[base + sz].lerp(offsets[base + sz + 1], t.x);
        let c11 = offsets[base + sy + sz].lerp(offsets[base + sy + sz + 1], t.x);
        let d = c00.lerp(c10, t.y).lerp(c01.lerp(c11, t.y), t.z);
        let q = back.transform_point3(p + d);
        *v = v.lerp(q, strength);
    }
    out
}

// -------------------------------------------------------------- shrinkwrap

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShrinkMode {
    /// Move each vertex to the closest point of the target surface.
    Nearest,
    /// Move each vertex along its normal until it hits the target.
    Project,
}

#[inline]
fn closest_on_tri(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

/// Bidirectional Möller–Trumbore: returns signed `t` (with `|t| > 1e-5`) for ray `o + t * d`.
#[inline]
fn ray_tri_both(o: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t.abs() > 1e-5).then_some(t)
}

struct BvhNode {
    min: Vec3,
    max: Vec3,
    /// Leaf when `count > 0`: `tris[first..first + count]`.
    /// Interior when `count == 0`: children are `first` and `first + 1`.
    first: u32,
    count: u32,
}

struct TriBvh {
    nodes: Vec<BvhNode>,
    tris: Vec<[Vec3; 3]>,
}

#[inline]
fn aabb_dist_sq(p: Vec3, lo: Vec3, hi: Vec3) -> f32 {
    (p.clamp(lo, hi) - p).length_squared()
}

/// Minimum `|t|` where line `o + t * d` intersects `[lo, hi]`, or `None` if disjoint.
#[inline]
fn line_aabb_min_abs_t(o: Vec3, d: Vec3, inv_d: Vec3, lo: Vec3, hi: Vec3, max_abs_t: f32) -> Option<f32> {
    let mut tmin = -max_abs_t;
    let mut tmax = max_abs_t;
    for a in 0..3 {
        if d[a].abs() <= 1e-12 {
            if o[a] < lo[a] || o[a] > hi[a] {
                return None;
            }
        } else {
            let t0 = (lo[a] - o[a]) * inv_d[a];
            let t1 = (hi[a] - o[a]) * inv_d[a];
            tmin = tmin.max(t0.min(t1));
            tmax = tmax.min(t0.max(t1));
            if tmin > tmax {
                return None;
            }
        }
    }
    let abs_t = if tmin > 0.0 {
        tmin
    } else if tmax < 0.0 {
        -tmax
    } else {
        0.0
    };
    (abs_t < max_abs_t).then_some(abs_t)
}

impl TriBvh {
    fn build(mut tris: Vec<[Vec3; 3]>) -> Self {
        let n = tris.len();
        let mut nodes = Vec::with_capacity((n / 2).max(1));
        if n == 0 {
            return Self { nodes, tris };
        }
        nodes.push(BvhNode { min: Vec3::ZERO, max: Vec3::ZERO, first: 0, count: n as u32 });
        let mut stack: Vec<(usize, u32)> = Vec::with_capacity(64);
        stack.push((0, 0));

        while let Some((ni, depth)) = stack.pop() {
            let first = nodes[ni].first as usize;
            let count = nodes[ni].count as usize;
            let slice = &mut tris[first..first + count];
            let mut bmin = slice[0][0];
            let mut bmax = bmin;
            let mut cmin = (slice[0][0] + slice[0][1] + slice[0][2]) * (1.0 / 3.0);
            let mut cmax = cmin;
            for t in slice.iter() {
                bmin = bmin.min(t[0]).min(t[1]).min(t[2]);
                bmax = bmax.max(t[0]).max(t[1]).max(t[2]);
                let c = (t[0] + t[1] + t[2]) * (1.0 / 3.0);
                cmin = cmin.min(c);
                cmax = cmax.max(c);
            }
            nodes[ni].min = bmin;
            nodes[ni].max = bmax;

            if count <= 8 || depth >= 56 {
                continue;
            }
            let extent = cmax - cmin;
            let ax = if extent.x >= extent.y && extent.x >= extent.z {
                0
            } else if extent.y >= extent.z {
                1
            } else {
                2
            };
            let split = 0.5 * (cmin[ax] + cmax[ax]);
            // Partition in place by triangle centroid along longest axis.
            let mut i = 0usize;
            let mut j = count;
            while i < j {
                let c = (slice[i][0][ax] + slice[i][1][ax] + slice[i][2][ax]) * (1.0 / 3.0);
                if c < split {
                    i += 1;
                } else {
                    j -= 1;
                    slice.swap(i, j);
                }
            }
            let left_count = if i == 0 || i == count { count / 2 } else { i };
            let right_count = count - left_count;

            let left_idx = nodes.len();
            nodes.push(BvhNode {
                min: Vec3::ZERO,
                max: Vec3::ZERO,
                first: first as u32,
                count: left_count as u32,
            });
            nodes.push(BvhNode {
                min: Vec3::ZERO,
                max: Vec3::ZERO,
                first: (first + left_count) as u32,
                count: right_count as u32,
            });
            nodes[ni].first = left_idx as u32;
            nodes[ni].count = 0;
            stack.push((left_idx + 1, depth + 1));
            stack.push((left_idx, depth + 1));
        }
        Self { nodes, tris }
    }

    fn nearest(&self, p: Vec3) -> Option<(Vec3, Vec3)> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best_d2 = f32::INFINITY;
        let mut best_q = Vec3::ZERO;
        let mut best_tri = usize::MAX;
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;

        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            if aabb_dist_sq(p, node.min, node.max) >= best_d2 {
                continue;
            }
            if node.count > 0 {
                let start = node.first as usize;
                let end = start + node.count as usize;
                for (off, t) in self.tris[start..end].iter().enumerate() {
                    let q = closest_on_tri(p, t[0], t[1], t[2]);
                    let d2 = q.distance_squared(p);
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_q = q;
                        best_tri = start + off;
                    }
                }
            } else {
                let l = node.first;
                let r = l + 1;
                let dl = aabb_dist_sq(p, self.nodes[l as usize].min, self.nodes[l as usize].max);
                let dr = aabb_dist_sq(p, self.nodes[r as usize].min, self.nodes[r as usize].max);
                if dl < dr {
                    if dr < best_d2 {
                        stack[sp] = r;
                        sp += 1;
                    }
                    if dl < best_d2 {
                        stack[sp] = l;
                        sp += 1;
                    }
                } else {
                    if dl < best_d2 {
                        stack[sp] = l;
                        sp += 1;
                    }
                    if dr < best_d2 {
                        stack[sp] = r;
                        sp += 1;
                    }
                }
            }
        }
        if best_tri != usize::MAX {
            let t = self.tris[best_tri];
            Some((best_q, (t[1] - t[0]).cross(t[2] - t[0])))
        } else {
            None
        }
    }

    fn project(&self, p: Vec3, n: Vec3) -> Option<(Vec3, Vec3)> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv_d = Vec3::new(
            if n.x.abs() > 1e-12 { 1.0 / n.x } else { 0.0 },
            if n.y.abs() > 1e-12 { 1.0 / n.y } else { 0.0 },
            if n.z.abs() > 1e-12 { 1.0 / n.z } else { 0.0 },
        );
        let mut best_d = f32::INFINITY;
        let mut best_t = 0.0f32;
        let mut best_tri = usize::MAX;
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;

        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            if line_aabb_min_abs_t(p, n, inv_d, node.min, node.max, best_d).is_none() {
                continue;
            }
            if node.count > 0 {
                let start = node.first as usize;
                let end = start + node.count as usize;
                for (off, t) in self.tris[start..end].iter().enumerate() {
                    if let Some(signed_t) = ray_tri_both(p, n, t[0], t[1], t[2]) {
                        let d = signed_t.abs();
                        if d < best_d {
                            best_d = d;
                            best_t = signed_t;
                            best_tri = start + off;
                        }
                    }
                }
            } else {
                let l = node.first;
                let r = l + 1;
                let dl = line_aabb_min_abs_t(p, n, inv_d, self.nodes[l as usize].min, self.nodes[l as usize].max, best_d);
                let dr = line_aabb_min_abs_t(p, n, inv_d, self.nodes[r as usize].min, self.nodes[r as usize].max, best_d);
                match (dl, dr) {
                    (Some(a), Some(b)) => {
                        if a < b {
                            stack[sp] = r;
                            stack[sp + 1] = l;
                        } else {
                            stack[sp] = l;
                            stack[sp + 1] = r;
                        }
                        sp += 2;
                    }
                    (Some(_), None) => {
                        stack[sp] = l;
                        sp += 1;
                    }
                    (None, Some(_)) => {
                        stack[sp] = r;
                        sp += 1;
                    }
                    (None, None) => {}
                }
            }
        }
        if best_tri != usize::MAX {
            let t = self.tris[best_tri];
            Some((p + n * best_t, (t[1] - t[0]).cross(t[2] - t[0])))
        } else {
            None
        }
    }
}

/// Skip shrinkwrap beyond this many vertex x triangle tests (keeps the UI alive).
const SHRINK_BUDGET: usize = 60_000_000;

pub fn shrinkwrap(m: &Mesh, world: Mat4, target: &Mesh, t_world: Mat4, mode: ShrinkMode, offset: f32) -> Mesh {
    let mut out = m.clone();
    let tc = target.tri_count();
    if tc == 0 || tc.saturating_mul(m.verts.len()) > SHRINK_BUDGET {
        return out;
    }
    // Transform target vertices once instead of ~6x per vertex across shared faces.
    let t_verts: Vec<Vec3> = target.verts.iter().map(|&v| t_world.transform_point3(v)).collect();
    let mut tris = Vec::with_capacity(tc);
    for t in target.triangles() {
        tris.push([t_verts[t[0] as usize], t_verts[t[1] as usize], t_verts[t[2] as usize]]);
    }
    let bvh = TriBvh::build(tris);
    let normals = if mode == ShrinkMode::Project { Some(m.vertex_normals()) } else { None };
    let inv = world.inverse();
    for (i, v) in out.verts.iter_mut().enumerate() {
        let p = world.transform_point3(*v);
        let hit = match mode {
            ShrinkMode::Nearest => bvh.nearest(p),
            ShrinkMode::Project => {
                let n = world.transform_vector3(normals.as_ref().unwrap()[i]).normalize_or_zero();
                if n == Vec3::ZERO {
                    continue;
                }
                bvh.project(p, n)
            }
        };
        if let Some((q, sn)) = hit {
            let mut sn = sn.normalize_or_zero();
            if sn.dot(p - q) < 0.0 {
                sn = -sn;
            }
            *v = inv.transform_point3(q + sn * offset);
        }
    }
    out
}

// -------------------------------------------------------------------- hook

/// Move vertices with `target`. `rest` is where the target was when the hook
/// was set; vertices within `radius` (0 = all) of that point follow it.
pub fn hook(m: &Mesh, world: Mat4, target_world: Mat4, rest: Mat4, radius: f32, strength: f32) -> Mesh {
    let mut out = m.clone();
    if strength == 0.0 {
        return out;
    }
    let delta = target_world * rest.inverse();
    let center = rest.w_axis.truncate();
    let inv = world.inverse();
    let delta_local = inv * delta * world;
    let use_radius = radius > 1e-6;
    let r2 = radius * radius;
    let inv_r = if use_radius { 1.0 / radius } else { 0.0 };
    for v in &mut out.verts {
        let w = if use_radius {
            let p = world.transform_point3(*v);
            let d2 = p.distance_squared(center);
            if d2 >= r2 {
                continue;
            }
            let t = (1.0 - d2.sqrt() * inv_r).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        } else {
            1.0
        };
        if w > 0.0 {
            *v = v.lerp(delta_local.transform_point3(*v), w * strength);
        }
    }
    out
}

// -------------------------------------------------------------------- cast

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CastShape {
    Sphere,
    Cylinder,
    Cube,
}

/// Push vertices toward a sphere / cylinder (around Z) / cube centred on the
/// object origin. `radius` 0 picks the average size of the mesh.
pub fn cast(m: &Mesh, shape: CastShape, factor: f32, radius: f32) -> Mesh {
    let mut out = m.clone();
    if factor == 0.0 || m.verts.is_empty() {
        return out;
    }
    let measure = |v: Vec3| match shape {
        CastShape::Sphere => v.length(),
        CastShape::Cylinder => v.truncate().length(),
        CastShape::Cube => v.abs().max_element(),
    };
    let r = if radius > 1e-6 {
        radius
    } else {
        (m.verts.iter().map(|v| measure(*v)).sum::<f32>() / m.verts.len() as f32).max(1e-4)
    };
    for v in &mut out.verts {
        let k = measure(*v);
        if k > 1e-9 {
            let s = r / k;
            let target = match shape {
                CastShape::Sphere | CastShape::Cube => *v * s,
                CastShape::Cylinder => Vec3::new(v.x * s, v.y * s, v.z),
            };
            *v = v.lerp(target, factor);
        }
    }
    out
}

// ------------------------------------------------------------------- screw

/// Spin the mesh's edges around the Z axis (lathe) while moving along it.
pub fn screw(m: &Mesh, angle_deg: f32, offset: f32, steps: u32, iterations: u32) -> Mesh {
    let steps = steps.clamp(1, 128);
    let iters = iterations.clamp(1, 8);
    let total = steps * iters;
    let full = angle_deg.abs() >= 359.99 && offset == 0.0;
    let rings = if full { total } else { total + 1 };
    let edges = m.edges();
    let nv = m.verts.len() as u32;
    let mut out = Mesh {
        verts: Vec::with_capacity(rings as usize * nv as usize),
        faces: Vec::with_capacity(total as usize * edges.len()),
        smooth: m.smooth,
        ..Default::default()
    };
    let angle_step = angle_deg.to_radians() / steps as f32;
    let offset_step = offset / steps as f32;
    for r in 0..rings {
        let rf = r as f32;
        let (s, c) = (angle_step * rf).sin_cos();
        let dz = offset_step * rf;
        for v in &m.verts {
            out.verts.push(Vec3::new(v.x * c - v.y * s, v.x * s + v.y * c, v.z + dz));
        }
    }
    for r in 0..total {
        let a = r * nv;
        let b = ((r + 1) % rings) * nv;
        for &[i, j] in &edges {
            out.faces.push(vec![a + i, a + j, b + j, b + i]);
        }
    }
    out
}

// --------------------------------------------------------------- wireframe

/// Turn every face into a frame of the given thickness (optionally extruded
/// `depth` along the face normal).
pub fn wireframe(m: &Mesh, thickness: f32, depth: f32) -> Mesh {
    let has_depth = depth.abs() > 1e-9;
    let has_fm = m.has_face_materials();
    let total_corners: usize = m.faces.iter().filter(|f| f.len() >= 3).map(Vec::len).sum();
    let face_cap = total_corners * if has_depth { 4 } else { 1 };
    let mut out = Mesh {
        verts: Vec::with_capacity(total_corners * if has_depth { 4 } else { 2 }),
        faces: Vec::with_capacity(face_cap),
        face_materials: if has_fm { Vec::with_capacity(face_cap) } else { Vec::new() },
        ..Default::default()
    };
    for (fi, f) in m.faces.iter().enumerate() {
        let k = f.len();
        if k < 3 {
            continue;
        }
        let mat = if has_fm { m.face_material(fi) } else { 0 };
        let c = m.face_center(f);
        let base = out.verts.len() as u32;
        for &i in f {
            out.verts.push(m.verts[i as usize]);
        }
        for &i in f {
            let p = m.verts[i as usize];
            let d = c - p;
            let len = d.length();
            let q = if len < 1e-9 { p } else { p + d * (thickness.min(len * 0.9) / len) };
            out.verts.push(q);
        }
        let k32 = k as u32;
        for i in 0..k32 {
            let j = if i + 1 < k32 { i + 1 } else { 0 };
            out.faces.push(vec![base + i, base + j, base + k32 + j, base + k32 + i]);
            if has_fm {
                out.face_materials.push(mat);
            }
        }
        if has_depth {
            let off = m.face_normal(f) * depth;
            let back = out.verts.len() as u32;
            for i in 0..2 * k {
                let p = out.verts[base as usize + i];
                out.verts.push(p - off);
            }
            for i in 0..k32 {
                let j = if i + 1 < k32 { i + 1 } else { 0 };
                out.faces.push(vec![back + i, back + k32 + i, back + k32 + j, back + j]);
                // Inner wall (the hole's side).
                out.faces.push(vec![base + k32 + i, back + k32 + i, back + k32 + j, base + k32 + j]);
                // Outer wall.
                out.faces.push(vec![base + i, base + j, back + j, back + i]);
                if has_fm {
                    out.face_materials.push(mat);
                    out.face_materials.push(mat);
                    out.face_materials.push(mat);
                }
            }
        }
    }
    out.compact_face_materials();
    out
}

// -------------------------------------------------------------------- skin

/// Give every edge a square tube of half-size `radius` and every vertex a
/// small cube: a quick way to build organic shapes from a stick figure
/// (pair it with Subdivision Surface).
pub fn skin(m: &Mesh, radius: f32) -> Mesh {
    let r = radius.max(1e-4);
    let edges = m.edges();
    let boxes = m.verts.len() + edges.len();
    let mut out = Mesh {
        verts: Vec::with_capacity(boxes * 8),
        faces: Vec::with_capacity(boxes * 6),
        smooth: false,
        ..Default::default()
    };
    let mut cube = |c: Vec3, hx: Vec3, hy: Vec3, hz: Vec3| {
        // Box with corners c ± hx ± hy ± hz.
        let base = out.verts.len() as u32;
        let p00 = c - hx - hy - hz;
        let p10 = c + hx - hy - hz;
        let p01 = c - hx + hy - hz;
        let p11 = c + hx + hy - hz;
        let p02 = c - hx - hy + hz;
        let p12 = c + hx - hy + hz;
        let p03 = c - hx + hy + hz;
        let p13 = c + hx + hy + hz;
        out.verts.extend_from_slice(&[p00, p10, p01, p11, p02, p12, p03, p13]);
        out.faces.push(vec![base, base + 2, base + 3, base + 1]);
        out.faces.push(vec![base + 4, base + 5, base + 7, base + 6]);
        out.faces.push(vec![base, base + 1, base + 5, base + 4]);
        out.faces.push(vec![base + 2, base + 6, base + 7, base + 3]);
        out.faces.push(vec![base, base + 4, base + 6, base + 2]);
        out.faces.push(vec![base + 1, base + 3, base + 7, base + 5]);
    };
    let vx = Vec3::X * r;
    let vy = Vec3::Y * r;
    let vz = Vec3::Z * r;
    for &v in &m.verts {
        cube(v, vx, vy, vz);
    }
    for &[a, b] in &edges {
        let (pa, pb) = (m.verts[a as usize], m.verts[b as usize]);
        let d = pb - pa;
        let len = d.length();
        if len < 1e-6 {
            continue;
        }
        let z = d / len;
        let x = z.any_orthonormal_vector();
        let y = z.cross(x);
        cube((pa + pb) * 0.5, x * r, y * r, d * 0.5);
    }
    out
}

// ------------------------------------------------------------------- bevel

/// Monotonic pseudo-angle in [-2, 2] matching the exact cyclic order of `atan2(y, x)`
/// without calling transcendental trig functions.
#[inline]
fn pseudo_angle(y: f32, x: f32) -> f32 {
    let ax = x.abs();
    let ay = y.abs();
    let s = ax + ay;
    if s == 0.0 {
        return 0.0;
    }
    if y >= 0.0 {
        if x >= 0.0 {
            y / s
        } else {
            1.0 + ax / s
        }
    } else if x <= 0.0 {
        -2.0 + ay / s
    } else {
        -1.0 + x / s
    }
}

/// Chamfer: cut every edge between two faces by `width`. Faces shrink, a
/// quad fills each edge and a polygon fills each fully surrounded vertex.
pub fn bevel(m: &Mesh, width: f32) -> Mesh {
    let nv = m.verts.len();
    let nf = m.faces.len();
    let total_corners: usize = m.faces.iter().map(Vec::len).sum();
    let has_fm = m.has_face_materials();
    let face_cap = nf + total_corners / 2 + nv;
    let mut out = Mesh {
        verts: Vec::with_capacity(total_corners),
        faces: Vec::with_capacity(face_cap),
        smooth: m.smooth,
        face_materials: if has_fm { Vec::with_capacity(face_cap) } else { Vec::new() },
        ..Default::default()
    };
    // Corner vertex index of face `fi`, corner `k` is simply `face_start[fi] + k`.
    let mut face_start: Vec<u32> = Vec::with_capacity(nf);
    for (fi, f) in m.faces.iter().enumerate() {
        let c = m.face_center(f);
        let start = out.verts.len() as u32;
        face_start.push(start);
        for &i in f {
            let p = m.verts[i as usize];
            let d = c - p;
            let len = d.length();
            let q = if len < 1e-9 { p } else { p + d * (width.min(len * 0.45) / len) };
            out.verts.push(q);
        }
        out.faces.push((start..start + f.len() as u32).collect());
        if has_fm {
            out.face_materials.push(m.face_material(fi));
        }
    }
    // Directed edge -> (face, corner) so the twin gives the neighbour.
    let mut dir: FastHashMap<(u32, u32), (u32, u32)> = fast_map_with_capacity(total_corners);
    for (fi, f) in m.faces.iter().enumerate() {
        let n = f.len();
        for k in 0..n {
            let next = if k + 1 < n { f[k + 1] } else { f[0] };
            dir.insert((f[k], next), (fi as u32, k as u32));
        }
    }
    let mut open = vec![false; nv];
    for (fi, f) in m.faces.iter().enumerate() {
        let n = f.len();
        let f_start = face_start[fi];
        for k in 0..n {
            let fn_ = if k + 1 < n { k + 1 } else { 0 };
            let (a, b) = (f[k], f[fn_]);
            match dir.get(&(b, a)) {
                Some(&(gi, gk)) => {
                    if a < b {
                        let gi = gi as usize;
                        let gk = gk as usize;
                        let g_len = m.faces[gi].len();
                        let gn = if gk + 1 < g_len { gk + 1 } else { 0 };
                        let g_start = face_start[gi];
                        // Opposite direction to both inset faces' own edges: outward normals, every edge used once each way.
                        out.faces.push(vec![
                            f_start + fn_ as u32,
                            f_start + k as u32,
                            g_start + gn as u32,
                            g_start + gk as u32,
                        ]);
                        if has_fm {
                            out.face_materials.push(m.face_material(fi.min(gi)));
                        }
                    }
                }
                None => {
                    open[a as usize] = true;
                    open[b as usize] = true;
                }
            }
        }
    }
    // Vertex polygons using flat CSR instead of per-vertex Vecs.
    let normals = m.vertex_normals();
    let mut offsets = vec![0u32; nv + 1];
    let mut vert_min_face = if has_fm { vec![usize::MAX; nv] } else { Vec::new() };
    for (fi, f) in m.faces.iter().enumerate() {
        for &i in f {
            let idx = i as usize;
            offsets[idx + 1] += 1;
            if has_fm && fi < vert_min_face[idx] {
                vert_min_face[idx] = fi;
            }
        }
    }
    for i in 0..nv {
        offsets[i + 1] += offsets[i];
    }
    let mut cursor = offsets[..nv].to_vec();
    let mut around = vec![0u32; total_corners];
    for (fi, f) in m.faces.iter().enumerate() {
        let f_start = face_start[fi];
        for (k, &i) in f.iter().enumerate() {
            let pos = cursor[i as usize] as usize;
            around[pos] = f_start + k as u32;
            cursor[i as usize] += 1;
        }
    }
    let mut keyed: Vec<(f32, u32)> = Vec::with_capacity(16);
    for vi in 0..nv {
        let start = offsets[vi] as usize;
        let end = offsets[vi + 1] as usize;
        if open[vi] || end - start < 3 {
            continue;
        }
        let n = normals[vi];
        let center = m.verts[vi];
        let x = n.any_orthonormal_vector();
        let y = n.cross(x);
        keyed.clear();
        for &id in &around[start..end] {
            let d = out.verts[id as usize] - center;
            keyed.push((pseudo_angle(d.dot(y), d.dot(x)), id));
        }
        keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.faces.push(keyed.iter().map(|k| k.1).collect());
        if has_fm {
            let fi = vert_min_face[vi];
            out.face_materials.push(if fi < nf { m.face_material(fi) } else { 0 });
        }
    }
    out.compact_face_materials();
    out
}

/// Multi-segment rounded bevel with profile shaping, overlap clamping, UV
/// interpolation, and per-face material propagation.
pub fn bevel_ex(m: &Mesh, params: BevelParams) -> Mesh {
    let mut out = m.clone();
    crate::mesh_tools::bevel_all_ex(&mut out, params);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    #[test]
    fn lattice_identity_and_move() {
        let cube = primitives::cube(1.0);
        let lat = Lattice::new([2, 2, 2]);
        let same = lattice_deform(&cube, Mat4::IDENTITY, &lat, Mat4::IDENTITY, 1.0);
        for (a, b) in cube.verts.iter().zip(&same.verts) {
            assert!(a.distance(*b) < 1e-5);
        }
        // Lift the top four points: the top of the cube rises, the bottom stays.
        let mut lat = lat;
        for i in 0..lat.points.len() {
            if lat.rest_of(i).z > 0.0 {
                lat.points[i].z += 1.0;
            }
        }
        let up = lattice_deform(&cube, Mat4::IDENTITY, &lat, Mat4::IDENTITY, 1.0);
        let (lo, hi) = up.bounds().unwrap();
        assert!((lo.z + 0.5).abs() < 1e-4 && (hi.z - 1.5).abs() < 1e-4);
        // Half strength.
        let half = lattice_deform(&cube, Mat4::IDENTITY, &lat, Mat4::IDENTITY, 0.5);
        assert!((half.bounds().unwrap().1.z - 1.0).abs() < 1e-4);
    }

    #[test]
    fn lattice_resample_keeps_shape() {
        let mut lat = Lattice::new([2, 2, 2]);
        for p in &mut lat.points {
            p.x += 0.25;
        }
        lat.set_res([4, 3, 5]);
        assert!(lat.is_valid());
        assert!(lat.points.iter().enumerate().all(|(i, p)| (p.x - lat.rest_of(i).x - 0.25).abs() < 1e-4));
    }

    #[test]
    fn shrinkwrap_nearest_lands_on_target() {
        let mut ball = primitives::cube(1.0);
        ball.transform(Mat4::from_translation(Vec3::new(0.0, 0.0, 3.0)));
        let floor = primitives::grid(2, 10.0); // plane at z = 0
        let r = shrinkwrap(&ball, Mat4::IDENTITY, &floor, Mat4::IDENTITY, ShrinkMode::Nearest, 0.0);
        assert!(r.verts.iter().all(|v| v.z.abs() < 1e-4));
        let r = shrinkwrap(&ball, Mat4::IDENTITY, &floor, Mat4::IDENTITY, ShrinkMode::Nearest, 0.5);
        assert!(r.verts.iter().all(|v| (v.z.abs() - 0.5).abs() < 1e-4));
    }

    #[test]
    fn shrinkwrap_project_follows_normals() {
        let mut plane = primitives::grid(2, 2.0);
        plane.transform(Mat4::from_translation(Vec3::new(0.0, 0.0, 2.0)));
        let floor = primitives::grid(2, 10.0);
        let r = shrinkwrap(&plane, Mat4::IDENTITY, &floor, Mat4::IDENTITY, ShrinkMode::Project, 0.0);
        assert!(r.verts.iter().all(|v| v.z.abs() < 1e-4));
    }

    #[test]
    fn hook_moves_nearby_vertices() {
        let cube = primitives::cube(2.0);
        let rest = Mat4::from_translation(Vec3::new(1.0, 1.0, 1.0));
        let moved = Mat4::from_translation(Vec3::new(1.0, 1.0, 3.0));
        let r = hook(&cube, Mat4::IDENTITY, moved, rest, 0.5, 1.0);
        let top = r.verts.iter().filter(|v| v.z > 1.5).count();
        assert_eq!(top, 1); // only the corner at (1, 1, 1) followed
        let all = hook(&cube, Mat4::IDENTITY, moved, rest, 0.0, 1.0);
        assert!((all.bounds().unwrap().0.z - 1.0).abs() < 1e-5);
    }

    #[test]
    fn cast_sphere_equalizes_distance() {
        let c = primitives::cube(2.0);
        let r = cast(&c, CastShape::Sphere, 1.0, 1.0);
        assert!(r.verts.iter().all(|v| (v.length() - 1.0).abs() < 1e-5));
        let half = cast(&c, CastShape::Sphere, 0.0, 1.0);
        assert_eq!(half.verts, c.verts);
    }

    #[test]
    fn screw_lathe_closes_ring() {
        let mut profile = Mesh { verts: vec![Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 1.0)], ..Default::default() };
        let r = screw(&profile, 360.0, 0.0, 8, 1);
        assert_eq!(r.verts.len(), 16);
        assert_eq!(r.faces.len(), 0); // no edges in the profile, no faces
        profile.faces = vec![vec![0, 1, 1]];
        let r = screw(&profile, 360.0, 0.0, 8, 1);
        assert_eq!(r.faces.len(), 8 * profile.edges().len());
        let open = screw(&profile, 90.0, 1.0, 4, 1);
        assert_eq!(open.verts.len(), 2 * 5);
    }

    #[test]
    fn wireframe_and_skin_and_bevel_counts() {
        let c = primitives::cube(2.0);
        let w = wireframe(&c, 0.1, 0.0);
        assert_eq!(w.faces.len(), 6 * 4);
        let w = wireframe(&c, 0.1, 0.1);
        assert_eq!(w.faces.len(), 6 * 4 * 4);
        let s = skin(&c, 0.05);
        assert_eq!(s.faces.len(), 6 * (8 + 12));
        let b = bevel(&c, 0.1);
        assert_eq!(b.faces.len(), 6 + 12 + 8);
        assert_eq!(b.verts.len(), 24);
    }

    #[test]
    fn shrinkwrap_bvh_matches_bruteforce_on_high_poly_target() {
        let target = primitives::uv_sphere(24, 16, 1.2);
        let t_world = Mat4::from_translation(Vec3::new(0.25, -0.1, 0.05));
        let src = primitives::grid(8, 1.6);
        let world = Mat4::from_translation(Vec3::new(0.0, 0.0, 2.2));
        let nearest0 = shrinkwrap(&src, world, &target, t_world, ShrinkMode::Nearest, 0.0);
        let nearest_off = shrinkwrap(&src, world, &target, t_world, ShrinkMode::Nearest, 0.05);
        // Brute-force check on every vertex of the grid.
        let t_verts: Vec<Vec3> = target.verts.iter().map(|&v| t_world.transform_point3(v)).collect();
        let tris: Vec<[Vec3; 3]> = target
            .triangles()
            .map(|t| [t_verts[t[0] as usize], t_verts[t[1] as usize], t_verts[t[2] as usize]])
            .collect();
        let inv = world.inverse();
        for (i, v_orig) in src.verts.iter().enumerate() {
            let p = world.transform_point3(*v_orig);
            let mut best_d2 = f32::MAX;
            let mut best_q = Vec3::ZERO;
            for t in &tris {
                let q = closest_on_tri(p, t[0], t[1], t[2]);
                let d2 = q.distance_squared(p);
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_q = q;
                }
            }
            let expected0 = inv.transform_point3(best_q);
            assert!(
                nearest0.verts[i].distance(expected0) < 1e-5,
                "BVH nearest(0) mismatch: {:?} vs {expected0:?}",
                nearest0.verts[i]
            );
            // With non-zero offset, adjacent triangles sharing a closest edge/vertex tie on d2
            // and may supply different face normals; verify exact offset distance from best_q.
            let got_world = world.transform_point3(nearest_off.verts[i]);
            assert!(
                (got_world.distance(best_q) - 0.05).abs() < 1e-4,
                "BVH nearest(0.05) offset distance mismatch: {}",
                got_world.distance(best_q)
            );
        }
        // Project mode: exact match against brute-force bidirectional raycast on every vertex.
        let proj = shrinkwrap(&src, world, &target, t_world, ShrinkMode::Project, 0.0);
        let normals = src.vertex_normals();
        let mut moved = 0usize;
        for (i, v_orig) in src.verts.iter().enumerate() {
            let p = world.transform_point3(*v_orig);
            let n = world.transform_vector3(normals[i]).normalize_or_zero();
            let mut best_d = f32::INFINITY;
            let mut best_q = None;
            for t in &tris {
                if let Some(st) = ray_tri_both(p, n, t[0], t[1], t[2]) {
                    let d = st.abs();
                    if d < best_d {
                        best_d = d;
                        best_q = Some(p + n * st);
                    }
                }
            }
            let expected = best_q.map_or(*v_orig, |q| inv.transform_point3(q));
            assert!(
                proj.verts[i].distance(expected) < 1e-4,
                "BVH project mismatch: {:?} vs {expected:?}",
                proj.verts[i]
            );
            if proj.verts[i].distance(*v_orig) > 0.1 {
                moved += 1;
            }
        }
        assert!(moved > 10, "BVH project should hit the sphere, moved {moved}");
    }

    #[test]
    fn bevel_ex_and_wireframe_preserve_face_materials() {
        let mut c = primitives::cube(2.0);
        c.unwrap_box(None);
        for fi in 0..c.faces.len() {
            c.set_face_material(fi, (fi % 3) as u16);
        }

        let b1 = bevel(&c, 0.1);
        assert_eq!(b1.face_materials.len(), b1.faces.len());
        for fi in 0..6 {
            assert_eq!(b1.face_material(fi), (fi % 3) as u16);
        }

        let b4 = bevel_ex(
            &c,
            BevelParams {
                width: 0.2,
                segments: 4,
                profile: 0.5,
                clamp_overlap: true,
            },
        );
        assert_eq!(b4.face_materials.len(), b4.faces.len());
        assert_eq!(b4.uvs.len(), b4.faces.len());
        for fi in 0..6 {
            assert_eq!(b4.face_material(fi), (fi % 3) as u16);
        }

        for depth in [0.0, 0.08] {
            let wf = wireframe(&c, 0.1, depth);
            assert_eq!(wf.face_materials.len(), wf.faces.len());
            assert_eq!(wf.material_slot_count(), 3);
        }
    }
}
