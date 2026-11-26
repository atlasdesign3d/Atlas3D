//! Metaballs: spheres whose fields add up, so close balls melt into one
//! surface. The surface is extracted with marching tetrahedra on a grid.

use crate::mesh::Mesh;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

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

fn field(balls: &[Ball], p: Vec3) -> f32 {
    let mut f = 0.0;
    for b in balls {
        let big = b.radius * REACH;
        let d2 = p.distance_squared(b.center);
        if d2 < big * big {
            let t = 1.0 - d2 / (big * big);
            f += b.stiffness * t * t * t;
        }
    }
    f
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
    let origin = lo - Vec3::splat(cell * 0.5);
    let pos = |i: usize, j: usize, k: usize| origin + Vec3::new(i as f32, j as f32, k as f32) * cell;
    let idx = |i: usize, j: usize, k: usize| i + n[0] * (j + n[1] * k);
    let mut vals = vec![0.0f32; n[0] * n[1] * n[2]];
    for k in 0..n[2] {
        for j in 0..n[1] {
            for i in 0..n[0] {
                vals[idx(i, j, k)] = field(&balls, pos(i, j, k));
            }
        }
    }
    let thr = threshold();
    let mut out = Mesh { smooth: true, ..Default::default() };
    let mut cache: HashMap<(usize, usize), u32> = HashMap::new();
    const CORNER: [[usize; 3]; 8] = [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0], [0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1]];
    const TETS: [[usize; 4]; 6] = [[0, 5, 1, 6], [0, 1, 2, 6], [0, 2, 3, 6], [0, 3, 7, 6], [0, 7, 4, 6], [0, 4, 5, 6]];
    for k in 0..n[2] - 1 {
        for j in 0..n[1] - 1 {
            for i in 0..n[0] - 1 {
                let mut cv = [0.0f32; 8];
                let mut ci = [0usize; 8];
                let mut any_in = false;
                let mut any_out = false;
                for (c, o) in CORNER.iter().enumerate() {
                    ci[c] = idx(i + o[0], j + o[1], k + o[2]);
                    cv[c] = vals[ci[c]];
                    if cv[c] >= thr {
                        any_in = true;
                    } else {
                        any_out = true;
                    }
                }
                if !(any_in && any_out) {
                    continue;
                }
                for t in TETS {
                    let ins: Vec<usize> = t.iter().copied().filter(|&c| cv[c] >= thr).collect();
                    let outs: Vec<usize> = t.iter().copied().filter(|&c| cv[c] < thr).collect();
                    if ins.is_empty() || outs.is_empty() {
                        continue;
                    }
                    let corner_pos = |c: usize| pos(i + CORNER[c][0], j + CORNER[c][1], k + CORNER[c][2]);
                    let mut edge = |a: usize, b: usize, out: &mut Mesh| -> u32 {
                        let key = (ci[a].min(ci[b]), ci[a].max(ci[b]));
                        *cache.entry(key).or_insert_with(|| {
                            let (pa, pb) = (corner_pos(a), corner_pos(b));
                            let (fa, fb) = (cv[a], cv[b]);
                            let s = if (fb - fa).abs() < 1e-9 { 0.5 } else { ((thr - fa) / (fb - fa)).clamp(0.0, 1.0) };
                            out.verts.push(pa.lerp(pb, s));
                            (out.verts.len() - 1) as u32
                        })
                    };
                    let mut tris: Vec<[u32; 3]> = Vec::new();
                    if ins.len() == 1 || outs.len() == 1 {
                        let (lone, others) = if ins.len() == 1 { (ins[0], &outs) } else { (outs[0], &ins) };
                        let v: Vec<u32> = others.iter().map(|&o| edge(lone, o, &mut out)).collect();
                        tris.push([v[0], v[1], v[2]]);
                    } else {
                        let (a, b, c, d) = (ins[0], ins[1], outs[0], outs[1]);
                        let (ac, ad, bc, bd) = (edge(a, c, &mut out), edge(a, d, &mut out), edge(b, c, &mut out), edge(b, d, &mut out));
                        tris.push([ac, ad, bd]);
                        tris.push([ac, bd, bc]);
                    }
                    // Face outward: toward the outside corners.
                    let cen = |s: &[usize]| s.iter().map(|&c| corner_pos(c)).sum::<Vec3>() / s.len() as f32;
                    let outward = cen(&outs) - cen(&ins);
                    for tri in tris {
                        let [a, b, c] = tri.map(|i| out.verts[i as usize]);
                        let nrm = (b - a).cross(c - a);
                        if nrm.length_squared() < 1e-14 {
                            continue;
                        }
                        if nrm.dot(outward) >= 0.0 {
                            out.faces.push(tri.to_vec());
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
