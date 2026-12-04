//! Metaballs: spheres whose fields add up, so close balls melt into one
//! surface. The surface is extracted with marching tetrahedra on a grid.

use crate::mesh::{fast_map_with_capacity, FastHashMap, Mesh};
use glam::Vec3;
use serde::{Deserialize, Serialize};

/// One metaball object. All metaballs whose names share the same base
/// (`Ball`, `Ball.001`, ...) fuse together; the first one shows the surface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Metaball {
    pub radius: f32,
    /// Bigger values make the ball grow and merge more strongly.
    pub stiffness: f32,
    /// Grid cell size used to build the surface (smaller = finer, slower).
    pub resolution: f32,
}

impl Default for Metaball {
    fn default() -> Self {
        Self { radius: 1.0, stiffness: 1.0, resolution: 0.12 }
    }
}

/// Ball placed in the family's space.
#[derive(Clone, Copy, Debug)]
pub struct Ball {
    pub center: Vec3,
    pub radius: f32,
    pub stiffness: f32,
}

/// Field reaches this many radii out.
const REACH: f32 = 1.5;
/// A lone ball of stiffness 1 has its surface exactly at `radius`.
fn threshold() -> f32 {
    let x = 1.0 / (REACH * REACH);
    (1.0 - x).powi(3)
}

/// Largest grid per axis, so a phone does not run out of memory.
const MAX_AXIS: usize = 110;

pub fn polygonize(balls: &[Ball], cell: f32) -> Mesh {
    let balls: Vec<Ball> = balls.iter().copied().filter(|b| b.radius > 1e-4 && b.stiffness > 0.0).collect();
    if balls.is_empty() {
        return Mesh { smooth: true, ..Default::default() };
    }
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for b in &balls {
        let r = Vec3::splat(b.radius * REACH);
        lo = lo.min(b.center - r);
        hi = hi.max(b.center + r);
    }
    let size = hi - lo;
    let mut cell = cell.max(0.01);
    cell = cell.max(size.max_element() / (MAX_AXIS - 2) as f32);
    let n = [0, 1, 2].map(|a| (size[a] / cell).ceil() as usize + 2);
    let [nx, ny, nz] = n;
    let sy = nx;
    let sz = nx * ny;
    let origin = lo - Vec3::splat(cell * 0.5);
    let inv_cell = 1.0 / cell;

    // Accumulate each ball only over the voxels inside its support AABB.
    let mut vals = vec![0.0f32; nx * ny * nz];
    for b in &balls {
        let big = b.radius * REACH;
        let big2 = big * big;
        let inv_big2 = 1.0 / big2;
        let rel_lo = (b.center - Vec3::splat(big) - origin) * inv_cell;
        let rel_hi = (b.center + Vec3::splat(big) - origin) * inv_cell;
        let i0 = rel_lo.x.floor().max(0.0) as usize;
        let i1 = (rel_hi.x.ceil().max(0.0) as usize).min(nx - 1);
        let j0 = rel_lo.y.floor().max(0.0) as usize;
        let j1 = (rel_hi.y.ceil().max(0.0) as usize).min(ny - 1);
        let k0 = rel_lo.z.floor().max(0.0) as usize;
        let k1 = (rel_hi.z.ceil().max(0.0) as usize).min(nz - 1);
        if i0 > i1 || j0 > j1 || k0 > k1 {
            continue;
        }
        for k in k0..=k1 {
            let dz = origin.z + k as f32 * cell - b.center.z;
            let dz2 = dz * dz;
            if dz2 >= big2 {
                continue;
            }
            let zb = k * sz;
            for j in j0..=j1 {
                let dy = origin.y + j as f32 * cell - b.center.y;
                let dyz2 = dy * dy + dz2;
                if dyz2 >= big2 {
                    continue;
                }
                let yb = zb + j * sy;
                for i in i0..=i1 {
                    let dx = origin.x + i as f32 * cell - b.center.x;
                    let d2 = dx * dx + dyz2;
                    if d2 < big2 {
                        let t = 1.0 - d2 * inv_big2;
                        vals[yb + i] += b.stiffness * t * t * t;
                    }
                }
            }
        }
    }

    let thr = threshold();
    let mut out = Mesh { smooth: true, ..Default::default() };
    let mut cache: FastHashMap<(usize, usize), u32> = fast_map_with_capacity((nx * ny).max(64));
    const TETS: [[usize; 4]; 6] = [[0, 5, 1, 6], [0, 1, 2, 6], [0, 2, 3, 6], [0, 3, 7, 6], [0, 7, 4, 6], [0, 4, 5, 6]];
    for k in 0..nz - 1 {
        let zb = k * sz;
        let pz = origin.z + k as f32 * cell;
        for j in 0..ny - 1 {
            let yb = zb + j * sy;
            let py = origin.y + j as f32 * cell;
            for i in 0..nx - 1 {
                let base = yb + i;
                let ci = [
                    base,
                    base + 1,
                    base + 1 + sy,
                    base + sy,
                    base + sz,
                    base + 1 + sz,
                    base + 1 + sy + sz,
                    base + sy + sz,
                ];
                let cv = [
                    vals[ci[0]],
                    vals[ci[1]],
                    vals[ci[2]],
                    vals[ci[3]],
                    vals[ci[4]],
                    vals[ci[5]],
                    vals[ci[6]],
                    vals[ci[7]],
                ];
                let mut mask = 0u8;
                for (c, &v) in cv.iter().enumerate() {
                    if v >= thr {
                        mask |= 1 << c;
                    }
                }
                if mask == 0 || mask == 255 {
                    continue;
                }
                let px = origin.x + i as f32 * cell;
                let cp = [
                    Vec3::new(px, py, pz),
                    Vec3::new(px + cell, py, pz),
                    Vec3::new(px + cell, py + cell, pz),
                    Vec3::new(px, py + cell, pz),
                    Vec3::new(px, py, pz + cell),
                    Vec3::new(px + cell, py, pz + cell),
                    Vec3::new(px + cell, py + cell, pz + cell),
                    Vec3::new(px, py + cell, pz + cell),
                ];
                for t in TETS {
                    let mut ins = [0usize; 4];
                    let mut outs = [0usize; 4];
                    let (mut ins_n, mut outs_n) = (0usize, 0usize);
                    for c in t {
                        if cv[c] >= thr {
                            ins[ins_n] = c;
                            ins_n += 1;
                        } else {
                            outs[outs_n] = c;
                            outs_n += 1;
                        }
                    }
                    if ins_n == 0 || outs_n == 0 {
                        continue;
                    }
                    let mut edge = |a: usize, b: usize, out: &mut Mesh| -> u32 {
                        let key = (ci[a].min(ci[b]), ci[a].max(ci[b]));
                        *cache.entry(key).or_insert_with(|| {
                            let (fa, fb) = (cv[a], cv[b]);
                            let s = if (fb - fa).abs() < 1e-9 { 0.5 } else { ((thr - fa) / (fb - fa)).clamp(0.0, 1.0) };
                            out.verts.push(cp[a].lerp(cp[b], s));
                            (out.verts.len() - 1) as u32
                        })
                    };
                    let mut tris = [[0u32; 3]; 2];
                    let tris_n = if ins_n == 1 || outs_n == 1 {
                        let (lone, others) = if ins_n == 1 { (ins[0], &outs[..3]) } else { (outs[0], &ins[..3]) };
                        tris[0] = [
                            edge(lone, others[0], &mut out),
                            edge(lone, others[1], &mut out),
                            edge(lone, others[2], &mut out),
                        ];
                        1
                    } else {
                        let (a, b, c, d) = (ins[0], ins[1], outs[0], outs[1]);
                        let (ac, ad, bc, bd) = (
                            edge(a, c, &mut out),
                            edge(a, d, &mut out),
                            edge(b, c, &mut out),
                            edge(b, d, &mut out),
                        );
                        tris[0] = [ac, ad, bd];
                        tris[1] = [ac, bd, bc];
                        2
                    };
                    // Face outward: toward the outside corners.
                    let mut out_cen = Vec3::ZERO;
                    for &c in &outs[..outs_n] {
                        out_cen += cp[c];
                    }
                    let mut in_cen = Vec3::ZERO;
                    for &c in &ins[..ins_n] {
                        in_cen += cp[c];
                    }
                    let outward = out_cen / outs_n as f32 - in_cen / ins_n as f32;
                    for &tri in &tris[..tris_n] {
                        let [a, b, c] = tri.map(|idx| out.verts[idx as usize]);
                        let nrm = (b - a).cross(c - a);
                        if nrm.length_squared() < 1e-14 {
                            continue;
                        }
                        if nrm.dot(outward) >= 0.0 {
                            out.faces.push(vec![tri[0], tri[1], tri[2]]);
                        } else {
                            out.faces.push(vec![tri[0], tri[2], tri[1]]);
                        }
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_ball_has_requested_radius() {
        let m = polygonize(&[Ball { center: Vec3::ZERO, radius: 1.0, stiffness: 1.0 }], 0.1);
        assert!(!m.faces.is_empty());
        for v in &m.verts {
            assert!((v.length() - 1.0).abs() < 0.08, "{}", v.length());
        }
        // Outward-facing triangles.
        let n = m.vertex_normals();
        assert!(m.verts.iter().zip(n).all(|(v, n)| v.normalize().dot(n) > 0.5));
    }

    #[test]
    fn close_balls_fuse_into_one_blob() {
        let a = Ball { center: Vec3::new(-0.6, 0.0, 0.0), radius: 0.8, stiffness: 1.0 };
        let b = Ball { center: Vec3::new(0.6, 0.0, 0.0), radius: 0.8, stiffness: 1.0 };
        let m = polygonize(&[a, b], 0.1);
        // The surface reaches the bridge: vertices near x = 0 exist and the
        // bridge is wider than nothing.
        assert!(m.verts.iter().any(|v| v.x.abs() < 0.05 && v.truncate().length() > 0.2));
        // Far apart balls leave nothing in the middle.
        let far = polygonize(&[Ball { center: Vec3::new(-3.0, 0.0, 0.0), ..a }, Ball { center: Vec3::new(3.0, 0.0, 0.0), ..b }], 0.1);
        assert!(!far.verts.iter().any(|v| v.x.abs() < 0.5));
    }

    #[test]
    fn empty_and_huge_inputs_are_safe() {
        assert!(polygonize(&[], 0.1).faces.is_empty());
        let m = polygonize(&[Ball { center: Vec3::ZERO, radius: 500.0, stiffness: 1.0 }], 0.001);
        assert!(m.verts.len() < 2_000_000);
    }
}
