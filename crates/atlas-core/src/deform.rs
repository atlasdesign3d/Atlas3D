//! Deformation and shape modifiers: Lattice, Shrinkwrap, Hook, Cast, Screw,
//! Wireframe, Skin and Bevel. Pure functions over meshes (no scene access);
//! `modifiers.rs` calls them with the data of the target objects.

use crate::mesh::{ray_tri, Mesh};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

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
    if !lat.is_valid() {
        return out;
    }
    let to_lat = lat_world.inverse() * world;
    let back = world.inverse() * lat_world;
    for v in &mut out.verts {
        let p = to_lat.transform_point3(*v);
        let d = lat.offset_at(p + Vec3::splat(0.5));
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

/// Skip shrinkwrap beyond this many vertex x triangle tests (keeps the UI alive).
const SHRINK_BUDGET: usize = 60_000_000;

pub fn shrinkwrap(m: &Mesh, world: Mat4, target: &Mesh, t_world: Mat4, mode: ShrinkMode, offset: f32) -> Mesh {
    let mut out = m.clone();
    let tris: Vec<[Vec3; 3]> = target
        .triangles()
        .map(|t| [t_world.transform_point3(target.verts[t[0] as usize]), t_world.transform_point3(target.verts[t[1] as usize]), t_world.transform_point3(target.verts[t[2] as usize])])
        .collect();
    if tris.is_empty() || tris.len().saturating_mul(m.verts.len()) > SHRINK_BUDGET {
        return out;
    }
    let normals = m.vertex_normals();
    let inv = world.inverse();
    for (i, v) in out.verts.iter_mut().enumerate() {
        let p = world.transform_point3(*v);
        let mut best: Option<(f32, Vec3, Vec3)> = None; // (distance, point, surface normal)
        match mode {
            ShrinkMode::Nearest => {
                for t in &tris {
                    let q = closest_on_tri(p, t[0], t[1], t[2]);
                    let d = q.distance_squared(p);
                    if best.is_none_or(|b| d < b.0) {
                        best = Some((d, q, (t[1] - t[0]).cross(t[2] - t[0])));
                    }
                }
            }
            ShrinkMode::Project => {
                let n = world.transform_vector3(normals[i]).normalize_or_zero();
                if n == Vec3::ZERO {
                    continue;
                }
                for t in &tris {
                    for dir in [n, -n] {
                        if let Some(d) = ray_tri(p, dir, t[0], t[1], t[2]) {
                            if best.is_none_or(|b| d < b.0) {
                                best = Some((d, p + dir * d, (t[1] - t[0]).cross(t[2] - t[0])));
                            }
                        }
                    }
                }
            }
        }
        if let Some((_, q, sn)) = best {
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
    let delta = target_world * rest.inverse();
    let center = rest.w_axis.truncate();
    let inv = world.inverse();
    for v in &mut out.verts {
        let p = world.transform_point3(*v);
        let w = if radius > 1e-6 {
            let t = (1.0 - p.distance(center) / radius).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        } else {
            1.0
        };
        if w > 0.0 {
            *v = v.lerp(inv.transform_point3(delta.transform_point3(p)), w * strength);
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
    let measure = |v: Vec3| match shape {
        CastShape::Sphere => v.length(),
        CastShape::Cylinder => v.truncate().length(),
        CastShape::Cube => v.abs().max_element(),
    };
    let r = if radius > 1e-6 {
        radius
    } else if m.verts.is_empty() {
        1.0
    } else {
        (m.verts.iter().map(|v| measure(*v)).sum::<f32>() / m.verts.len() as f32).max(1e-4)
    };
    for v in &mut out.verts {
        let target = match shape {
            CastShape::Sphere => v.normalize_or_zero() * r,
            CastShape::Cylinder => {
                let d = v.truncate().normalize_or_zero() * r;
                Vec3::new(d.x, d.y, v.z)
            }
            CastShape::Cube => {
                let k = v.abs().max_element();
                if k > 1e-9 {
                    *v * (r / k)
                } else {
                    *v
                }
            }
        };
        if measure(*v) > 1e-9 {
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
    let mut out = Mesh { smooth: m.smooth, ..Default::default() };
    for r in 0..rings {
        let t = r as f32 / steps as f32; // in units of one iteration
        let (s, c) = (angle_deg.to_radians() * t).sin_cos();
        for v in &m.verts {
            out.verts.push(Vec3::new(v.x * c - v.y * s, v.x * s + v.y * c, v.z + offset * t));
        }
    }
    for r in 0..total {
        let a = r * nv;
        let b = ((r + 1) % rings) * nv;
        for [i, j] in &edges {
            out.faces.push(vec![a + i, a + j, b + j, b + i]);
        }
    }
    out
}

// --------------------------------------------------------------- wireframe

/// Turn every face into a frame of the given thickness (optionally extruded
/// `depth` along the face normal).
pub fn wireframe(m: &Mesh, thickness: f32, depth: f32) -> Mesh {
    let mut out = Mesh::default();
    for f in &m.faces {
        let k = f.len();
        if k < 3 {
            continue;
        }
        let c = m.face_center(f);
        let n = m.face_normal(f);
        let base = out.verts.len() as u32;
        let inner = |p: Vec3| {
            let d = c - p;
            let len = d.length();
            if len < 1e-9 {
                p
            } else {
                p + d / len * thickness.min(len * 0.9)
            }
        };
        for &i in f {
            out.verts.push(m.verts[i as usize]);
        }
        for &i in f {
            out.verts.push(inner(m.verts[i as usize]));
        }
        let k32 = k as u32;
        for i in 0..k32 {
            let j = (i + 1) % k32;
            out.faces.push(vec![base + i, base + j, base + k32 + j, base + k32 + i]);
        }
        if depth.abs() > 1e-9 {
            let back = out.verts.len() as u32;
            for i in 0..2 * k {
                let p = out.verts[base as usize + i];
                out.verts.push(p - n * depth);
            }
            for i in 0..k32 {
                let j = (i + 1) % k32;
                out.faces.push(vec![back + i, back + k32 + i, back + k32 + j, back + j]);
                // Inner wall (the hole's side).
                out.faces.push(vec![base + k32 + i, back + k32 + i, back + k32 + j, base + k32 + j]);
                // Outer wall.
                out.faces.push(vec![base + i, base + j, back + j, back + i]);
            }
        }
    }
    out
}

// -------------------------------------------------------------------- skin

/// Give every edge a square tube of half-size `radius` and every vertex a
/// small cube: a quick way to build organic shapes from a stick figure
/// (pair it with Subdivision Surface).
pub fn skin(m: &Mesh, radius: f32) -> Mesh {
    let r = radius.max(1e-4);
    let mut out = Mesh { smooth: false, ..Default::default() };
    let mut cube = |c: Vec3, ax: Vec3, bx: Vec3, cx: Vec3, h: Vec3| {
        // Box with corners c ± ... built from three axes (ax,bx,cx) and half extents h.
        let base = out.verts.len() as u32;
        for k in [-1.0f32, 1.0] {
            for j in [-1.0f32, 1.0] {
                for i in [-1.0f32, 1.0] {
                    out.verts.push(c + ax * (i * h.x) + bx * (j * h.y) + cx * (k * h.z));
                }
            }
        }
        const F: [[u32; 4]; 6] = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        for f in F {
            out.faces.push(f.iter().map(|i| base + i).collect());
        }
    };
    for v in &m.verts {
        cube(*v, Vec3::X, Vec3::Y, Vec3::Z, Vec3::splat(r));
    }
    for [a, b] in m.edges() {
        let (pa, pb) = (m.verts[a as usize], m.verts[b as usize]);
        let d = pb - pa;
        let len = d.length();
        if len < 1e-6 {
            continue;
        }
        let z = d / len;
        let x = z.any_orthonormal_vector();
        let y = z.cross(x);
        cube((pa + pb) * 0.5, x, y, z, Vec3::new(r, r, len * 0.5));
    }
    out
}

// ------------------------------------------------------------------- bevel

/// Chamfer: cut every edge between two faces by `width`. Faces shrink, a
/// quad fills each edge and a polygon fills each fully surrounded vertex.
pub fn bevel(m: &Mesh, width: f32) -> Mesh {
    let mut out = Mesh { smooth: m.smooth, ..Default::default() };
    // corner[f][k] -> new vertex index
    let mut corner: Vec<Vec<u32>> = Vec::with_capacity(m.faces.len());
    for f in &m.faces {
        let c = m.face_center(f);
        let mut ids = Vec::with_capacity(f.len());
        for &i in f {
            let p = m.verts[i as usize];
            let d = c - p;
            let len = d.length();
            let q = if len < 1e-9 { p } else { p + d / len * width.min(len * 0.45) };
            ids.push(out.verts.len() as u32);
            out.verts.push(q);
        }
        out.faces.push(ids.clone());
        corner.push(ids);
    }
    // Directed edge -> (face, corner) so the twin gives the neighbour.
    let mut dir: HashMap<(u32, u32), (usize, usize)> = HashMap::new();
    for (fi, f) in m.faces.iter().enumerate() {
        for k in 0..f.len() {
            dir.insert((f[k], f[(k + 1) % f.len()]), (fi, k));
        }
    }
    let mut open = vec![false; m.verts.len()];
    for (fi, f) in m.faces.iter().enumerate() {
        for k in 0..f.len() {
            let (a, b) = (f[k], f[(k + 1) % f.len()]);
            match dir.get(&(b, a)) {
                Some(&(gi, gk)) => {
                    if a < b {
                        let g = &m.faces[gi];
                        let gn = (gk + 1) % g.len();
                        let fn_ = (k + 1) % f.len();
                        // Opposite direction to both inset faces' own edges: outward normals, every edge used once each way.
                        out.faces.push(vec![corner[fi][fn_], corner[fi][k], corner[gi][gn], corner[gi][gk]]);
                    }
                }
                None => {
                    open[a as usize] = true;
                    open[b as usize] = true;
                }
            }
        }
    }
    // Vertex polygons.
    let normals = m.vertex_normals();
    let mut around: Vec<Vec<u32>> = vec![Vec::new(); m.verts.len()];
    for (fi, f) in m.faces.iter().enumerate() {
        for (k, &i) in f.iter().enumerate() {
            around[i as usize].push(corner[fi][k]);
        }
    }
    for (vi, ids) in around.iter().enumerate() {
        if open[vi] || ids.len() < 3 {
            continue;
        }
        let n = normals[vi];
        let center = m.verts[vi];
        let x = n.any_orthonormal_vector();
        let y = n.cross(x);
        let mut keyed: Vec<(f32, u32)> = ids
            .iter()
            .map(|&id| {
                let d = out.verts[id as usize] - center;
                (d.dot(y).atan2(d.dot(x)), id)
            })
            .collect();
        keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.faces.push(keyed.into_iter().map(|k| k.1).collect());
    }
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
}
