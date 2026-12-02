//! Fast Winding Numbers for triangle soups (Barill et al., SIGGRAPH 2018).
//!
//! Provides an $O(\log T)$ hierarchical dipole + quadrupole winding number
//! oracle that classifies inside/outside cleanly even on non-watertight meshes
//! with open holes, missing faces, or self-intersections. The underlying flat
//! AABB BVH also serves exact closest-point, AABB, and segment-intersection
//! queries for sparse SDF construction, Manifold Dual Contouring, and CSG.

use crate::mesh::Mesh;
use glam::{DVec3, Vec3};

const FWN_LEAF_SIZE: usize = 8;
const INV_4PI: f64 = 1.0 / (4.0 * std::f64::consts::PI);

/// Default Barnes-Hut accuracy parameter $\beta$ (Barill et al., 2018).
/// Higher values trade speed for tighter far-field accuracy.
pub const DEFAULT_BETA: f32 = 2.0;

#[derive(Clone, Copy, Debug)]
struct FwnNode {
    min: Vec3,
    max: Vec3,
    /// Area-weighted centroid of all triangles in this subtree.
    centroid: Vec3,
    /// 0th-order dipole: $\sum A_t n_t$.
    area_normal: Vec3,
    /// 1st-order quadrupole diagonal: $M_{ii} = \sum A_t (n_t)_i (c_t - \bar{x})_i$.
    quad_diag: Vec3,
    /// 1st-order quadrupole symmetrized off-diagonals: $(M_{xy}+M_{yx}, M_{xz}+M_{zx}, M_{yz}+M_{zy})$.
    quad_off: Vec3,
    /// 2nd-order trace vector: $-1.5 \cdot (2 \sum_i C_{iik} + \sum_j C_{kjj})$.
    oct_lin: Vec3,
    /// 2nd-order fully symmetrized cubic coefficients for $\sum C_{ijk} r_i r_j r_k$:
    /// `[xxx, yyy, zzz, xxy, xxz, yyx, yyz, zzx, zzy, xyz]`.
    oct_sym: [f32; 10],
    /// Conservative upper bound on $\max_{v \in \text{node}} \|v - \bar{x}\|$.
    radius: f32,
    /// When `count > 0`, leaf covering `tris[first..first + count]`.
    /// When `count == 0`, interior node whose children are `first` and `first + 1`.
    first: u32,
    count: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FwnTri {
    pub a: Vec3,
    pub b: Vec3,
    pub c: Vec3,
    pub normal: Vec3,
    pub face: u32,
}

#[derive(Clone, Copy)]
struct BuildTri {
    a: Vec3,
    b: Vec3,
    c: Vec3,
    centroid: Vec3,
    min: Vec3,
    max: Vec3,
    normal: Vec3,
    area: f64,
    face: u32,
}

/// Closest point query result on a [`FwnTree`].
#[derive(Clone, Copy, Debug)]
pub struct ClosestPoint {
    pub point: Vec3,
    pub dist_sq: f32,
    pub normal: Vec3,
    pub face: u32,
}

/// Hierarchical Fast Winding Number tree (Barill et al., SIGGRAPH 2018).
///
/// Stores a flat AABB BVH with per-node dipole and quadrupole multipole moments
/// for $O(\log T)$ generalized winding number evaluation on closed or open
/// triangle soups.
#[derive(Clone, Debug, Default)]
pub struct FwnTree {
    nodes: Vec<FwnNode>,
    tris: Vec<FwnTri>,
}

/// Exact signed solid angle $\Omega(q, a, b, c) \in [-2\pi, 2\pi]$ subtended
/// by triangle `(a, b, c)` at query `q` (Van Oosterom & Strackee, 1983).
///
/// Right-handed outward CCW triangles produce positive solid angle when `q` is
/// on the interior (back) side of the triangle.
#[inline]
pub fn tri_solid_angle(q: Vec3, a: Vec3, b: Vec3, c: Vec3) -> f32 {
    tri_solid_angle_f64(q.as_dvec3(), a.as_dvec3(), b.as_dvec3(), c.as_dvec3()) as f32
}

/// Exact winding number contribution $\Omega(q, a, b, c) / (4\pi) \in [-0.5, 0.5]$
/// of a single triangle `(a, b, c)` at query `q`.
#[inline]
pub fn tri_winding_number(q: Vec3, a: Vec3, b: Vec3, c: Vec3) -> f32 {
    (tri_solid_angle_f64(q.as_dvec3(), a.as_dvec3(), b.as_dvec3(), c.as_dvec3()) * INV_4PI) as f32
}

#[inline]
fn tri_solid_angle_f64(q: DVec3, a: DVec3, b: DVec3, c: DVec3) -> f64 {
    let va = a - q;
    let vb = b - q;
    let vc = c - q;
    let la = va.length();
    let lb = vb.length();
    let lc = vc.length();
    if la <= 1e-12 || lb <= 1e-12 || lc <= 1e-12 {
        return 0.0;
    }
    let ah = va / la;
    let bh = vb / lb;
    let ch = vc / lc;
    let num = ah.dot(bh.cross(ch));
    let den = 1.0 + ah.dot(bh) + bh.dot(ch) + ch.dot(ah);
    2.0 * num.atan2(den)
}

#[inline]
fn eval_node_far(node: &FwnNode, q: DVec3) -> f64 {
    let r = node.centroid.as_dvec3() - q;
    let d2 = r.length_squared();
    if d2 <= 1e-24 {
        return 0.0;
    }
    let inv_d = d2.sqrt().recip();
    let inv_d2 = inv_d * inv_d;
    let inv_d3 = inv_d2 * inv_d;
    let inv_d5 = inv_d3 * inv_d2;
    let inv_d7 = inv_d5 * inv_d2;

    // 0th-order dipole: (a · r) / d^3
    let a = node.area_normal.as_dvec3();
    let dipole = a.dot(r) * inv_d3;

    // 1st-order quadrupole: (tr(M) * d^2 - 3 * r^T M r) / d^5
    let md = node.quad_diag.as_dvec3();
    let mo = node.quad_off.as_dvec3();
    let tr_m = md.x + md.y + md.z;
    let rx2 = r.x * r.x;
    let ry2 = r.y * r.y;
    let rz2 = r.z * r.z;
    let r_m_r = rx2 * md.x
        + ry2 * md.y
        + rz2 * md.z
        + r.x * r.y * mo.x
        + r.x * r.z * mo.y
        + r.y * r.z * mo.z;
    let quad = (tr_m * d2 - 3.0 * r_m_r) * inv_d5;

    // 2nd-order octupole: (oct_lin · r) / d^5 + 7.5 * (sum C_ijk r_i r_j r_k) / d^7
    let oct_l = node.oct_lin.as_dvec3().dot(r) * inv_d5;
    let c = &node.oct_sym;
    let cubic = rx2 * r.x * c[0] as f64
        + ry2 * r.y * c[1] as f64
        + rz2 * r.z * c[2] as f64
        + rx2 * r.y * c[3] as f64
        + rx2 * r.z * c[4] as f64
        + ry2 * r.x * c[5] as f64
        + ry2 * r.z * c[6] as f64
        + rz2 * r.x * c[7] as f64
        + rz2 * r.y * c[8] as f64
        + r.x * r.y * r.z * c[9] as f64;
    let oct = oct_l + 7.5 * cubic * inv_d7;

    (dipole + quad + oct) * INV_4PI
}

#[inline]
fn aabb_max_dist_from(p: Vec3, lo: Vec3, hi: Vec3) -> f32 {
    let dx = (p.x - lo.x).abs().max((hi.x - p.x).abs());
    let dy = (p.y - lo.y).abs().max((hi.y - p.y).abs());
    let dz = (p.z - lo.z).abs().max((hi.z - p.z).abs());
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[inline]
fn point_aabb_dist_sq(p: Vec3, lo: Vec3, hi: Vec3) -> f32 {
    let clamped = p.clamp(lo, hi);
    (p - clamped).length_squared()
}

#[inline]
fn aabb_overlaps(a_lo: Vec3, a_hi: Vec3, b_lo: Vec3, b_hi: Vec3) -> bool {
    a_lo.x <= b_hi.x
        && a_hi.x >= b_lo.x
        && a_lo.y <= b_hi.y
        && a_hi.y >= b_lo.y
        && a_lo.z <= b_hi.z
        && a_hi.z >= b_lo.z
}

/// Exact closest point on triangle `(a, b, c)` to query `p` (Ericson §5.1.5).
/// Returns `(closest_point, squared_distance)`.
#[inline]
pub(crate) fn closest_point_on_tri(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (Vec3, f32) {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, ap.length_squared());
    }

    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, bp.length_squared());
    }

    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        let q = a + ab * v;
        return (q, (p - q).length_squared());
    }

    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, cp.length_squared());
    }

    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        let q = a + ac * w;
        return (q, (p - q).length_squared());
    }

    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        let q = b + (c - b) * w;
        return (q, (p - q).length_squared());
    }

    let sum = va + vb + vc;
    if sum <= 1e-20 {
        let da = ap.length_squared();
        let db = bp.length_squared();
        let dc = cp.length_squared();
        if da <= db && da <= dc {
            return (a, da);
        } else if db <= dc {
            return (b, db);
        } else {
            return (c, dc);
        }
    }
    let denom = 1.0 / sum;
    let v = vb * denom;
    let w = vc * denom;
    let q = a + ab * v + ac * w;
    (q, (p - q).length_squared())
}

#[inline]
fn segment_aabb_intersects(p0: Vec3, inv_d: Vec3, lo: Vec3, hi: Vec3) -> bool {
    let mut tmin = -1e-5f32;
    let mut tmax = 1.0 + 1e-5f32;

    if inv_d.x.is_finite() {
        let t0 = (lo.x - p0.x) * inv_d.x;
        let t1 = (hi.x - p0.x) * inv_d.x;
        let (a, b) = if inv_d.x >= 0.0 { (t0, t1) } else { (t1, t0) };
        tmin = tmin.max(a);
        tmax = tmax.min(b);
    } else if p0.x < lo.x - 1e-5 || p0.x > hi.x + 1e-5 {
        return false;
    }

    if inv_d.y.is_finite() {
        let t0 = (lo.y - p0.y) * inv_d.y;
        let t1 = (hi.y - p0.y) * inv_d.y;
        let (a, b) = if inv_d.y >= 0.0 { (t0, t1) } else { (t1, t0) };
        tmin = tmin.max(a);
        tmax = tmax.min(b);
    } else if p0.y < lo.y - 1e-5 || p0.y > hi.y + 1e-5 {
        return false;
    }

    if inv_d.z.is_finite() {
        let t0 = (lo.z - p0.z) * inv_d.z;
        let t1 = (hi.z - p0.z) * inv_d.z;
        let (a, b) = if inv_d.z >= 0.0 { (t0, t1) } else { (t1, t0) };
        tmin = tmin.max(a);
        tmax = tmax.min(b);
    } else if p0.z < lo.z - 1e-5 || p0.z > hi.z + 1e-5 {
        return false;
    }

    tmin <= tmax
}

/// Möller-Trumbore segment-triangle intersection for `p(t) = p0 + t * d`,
/// accepting small boundary tolerances so edge/corner grazes are captured.
#[inline]
fn segment_tri_intersect(p0: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = p0 - a;
    let u = s.dot(p) * inv;
    const UV_EPS: f32 = 1e-5;
    if !(-UV_EPS..=1.0 + UV_EPS).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < -UV_EPS || u + v > 1.0 + UV_EPS {
        return None;
    }
    let t = e2.dot(q) * inv;
    if (-1e-5..=1.0 + 1e-5).contains(&t) {
        Some(t.clamp(0.0, 1.0))
    } else {
        None
    }
}

/// Full moment accumulator for $O(T)$ bottom-up tree assembly:
/// - 0th order: `area_normal[i]` $= \int n_i\,dA$
/// - 1st order: `m[i][j]` $= \int n_i (x_j - \bar{x}_j)\,dA$
/// - 2nd order: `c[i][j][k]` $= \int n_i (x_j - \bar{x}_j)(x_k - \bar{x}_k)\,dA$
#[derive(Clone, Copy, Default)]
struct MomentAcc {
    area: f64,
    centroid: DVec3,
    area_normal: DVec3,
    m: [[f64; 3]; 3],
    c: [[[f64; 3]; 3]; 3],
}

fn pack_moments(node: &mut FwnNode, acc: &MomentAcc) {
    let m = &acc.m;
    let c = &acc.c;
    node.centroid = acc.centroid.as_vec3();
    node.area_normal = acc.area_normal.as_vec3();
    node.quad_diag = Vec3::new(m[0][0] as f32, m[1][1] as f32, m[2][2] as f32);
    node.quad_off = Vec3::new(
        (m[0][1] + m[1][0]) as f32,
        (m[0][2] + m[2][0]) as f32,
        (m[1][2] + m[2][1]) as f32,
    );
    let mut oct_lin = [0.0f32; 3];
    for k in 0..3 {
        let sum_iik = c[0][0][k] + c[1][1][k] + c[2][2][k];
        let sum_kjj = c[k][0][0] + c[k][1][1] + c[k][2][2];
        oct_lin[k] = (-1.5 * (2.0 * sum_iik + sum_kjj)) as f32;
    }
    node.oct_lin = Vec3::from_array(oct_lin);
    node.oct_sym = [
        c[0][0][0] as f32,
        c[1][1][1] as f32,
        c[2][2][2] as f32,
        (c[0][0][1] + c[0][1][0] + c[1][0][0]) as f32,
        (c[0][0][2] + c[0][2][0] + c[2][0][0]) as f32,
        (c[1][1][0] + c[1][0][1] + c[0][1][1]) as f32,
        (c[1][1][2] + c[1][2][1] + c[2][1][1]) as f32,
        (c[2][2][0] + c[2][0][2] + c[0][2][2]) as f32,
        (c[2][2][1] + c[2][1][2] + c[1][2][2]) as f32,
        (c[0][1][2] + c[0][2][1] + c[1][0][2] + c[1][2][0] + c[2][0][1] + c[2][1][0]) as f32,
    ];
}

#[inline]
fn empty_node(first: u32, count: u32) -> FwnNode {
    FwnNode {
        min: Vec3::ZERO,
        max: Vec3::ZERO,
        centroid: Vec3::ZERO,
        area_normal: Vec3::ZERO,
        quad_diag: Vec3::ZERO,
        quad_off: Vec3::ZERO,
        oct_lin: Vec3::ZERO,
        oct_sym: [0.0; 10],
        radius: 0.0,
        first,
        count,
    }
}

impl FwnTree {
    /// Build a Fast Winding Number BVH over all triangulated faces of `mesh`.
    pub fn build(mesh: &Mesh) -> Self {
        let tc = mesh.tri_count();
        if tc == 0 {
            return Self::default();
        }
        let mut items = Vec::with_capacity(tc);
        for (fi, f) in mesh.faces.iter().enumerate() {
            if f.len() < 3 {
                continue;
            }
            mesh.for_each_face_tri(f, |[i0, i1, i2]| {
                let a = mesh.verts[f[i0] as usize];
                let b = mesh.verts[f[i1] as usize];
                let c = mesh.verts[f[i2] as usize];
                if !a.is_finite() || !b.is_finite() || !c.is_finite() {
                    return;
                }
                let cross = (b.as_dvec3() - a.as_dvec3()).cross(c.as_dvec3() - a.as_dvec3());
                let cross_len = cross.length();
                if cross_len <= 1e-18 {
                    return;
                }
                let area = 0.5 * cross_len;
                let normal = (cross / cross_len).as_vec3();
                let min = a.min(b).min(c);
                let max = a.max(b).max(c);
                let centroid = (a + b + c) * (1.0 / 3.0);
                items.push(BuildTri {
                    a,
                    b,
                    c,
                    centroid,
                    min,
                    max,
                    normal,
                    area,
                    face: fi as u32,
                });
            });
        }
        let n = items.len();
        if n == 0 {
            return Self::default();
        }

        let mut nodes = Vec::with_capacity((n / (FWN_LEAF_SIZE / 2)).max(1) * 2 + 1);
        nodes.push(empty_node(0, n as u32));

        let mut stack: Vec<(usize, u32)> = Vec::with_capacity(64);
        stack.push((0, 0));

        while let Some((ni, depth)) = stack.pop() {
            let first = nodes[ni].first as usize;
            let count = nodes[ni].count as usize;
            let slice = &mut items[first..first + count];
            let mut bmin = slice[0].min;
            let mut bmax = slice[0].max;
            let mut cmin = slice[0].centroid;
            let mut cmax = slice[0].centroid;
            for it in &slice[1..] {
                bmin = bmin.min(it.min);
                bmax = bmax.max(it.max);
                cmin = cmin.min(it.centroid);
                cmax = cmax.max(it.centroid);
            }
            nodes[ni].min = bmin;
            nodes[ni].max = bmax;

            if count <= FWN_LEAF_SIZE || depth >= 60 {
                continue;
            }

            let mut extent = cmax - cmin;
            if extent.max_element() <= 1e-12 {
                extent = bmax - bmin;
            }
            let axis = if extent.x >= extent.y && extent.x >= extent.z {
                0
            } else if extent.y >= extent.z {
                1
            } else {
                2
            };

            let mid = count / 2;
            slice.select_nth_unstable_by(mid, |x, y| x.centroid[axis].total_cmp(&y.centroid[axis]));

            let left_idx = nodes.len();
            nodes[ni].first = left_idx as u32;
            nodes[ni].count = 0;
            nodes.push(empty_node(first as u32, mid as u32));
            nodes.push(empty_node((first + mid) as u32, (count - mid) as u32));
            stack.push((left_idx + 1, depth + 1));
            stack.push((left_idx, depth + 1));
        }

        // Bottom-up O(T) multipole assembly (dipole + quadrupole + octupole).
        let mut accs = vec![MomentAcc::default(); nodes.len()];
        for ni in (0..nodes.len()).rev() {
            let count = nodes[ni].count as usize;
            if count > 0 {
                let first = nodes[ni].first as usize;
                let slice = &items[first..first + count];
                let mut total_area = 0.0f64;
                let mut weighted_c = DVec3::ZERO;
                let mut area_normal = DVec3::ZERO;
                for it in slice {
                    let c = it.centroid.as_dvec3();
                    let n_vec = it.normal.as_dvec3();
                    total_area += it.area;
                    weighted_c += c * it.area;
                    area_normal += n_vec * it.area;
                }
                let centroid = if total_area > 1e-24 {
                    weighted_c / total_area
                } else {
                    (nodes[ni].min.as_dvec3() + nodes[ni].max.as_dvec3()) * 0.5
                };
                let mut m = [[0.0f64; 3]; 3];
                let mut c_ten = [[[0.0f64; 3]; 3]; 3];
                let mut max_r2 = 0.0f64;
                for it in slice {
                    let pa = it.a.as_dvec3() - centroid;
                    let pb = it.b.as_dvec3() - centroid;
                    let pc = it.c.as_dvec3() - centroid;
                    let dc = (pa + pb + pc) * (1.0 / 3.0);
                    let an = it.normal.as_dvec3() * it.area;
                    let an_arr = an.to_array();
                    let dc_arr = dc.to_array();
                    for i in 0..3 {
                        for j in 0..3 {
                            m[i][j] += an_arr[i] * dc_arr[j];
                        }
                    }
                    // Exact degree-2 triangle quadrature using the 3 edge midpoints.
                    let m0 = (pb + pc) * 0.5;
                    let m1 = (pc + pa) * 0.5;
                    let m2 = (pa + pb) * 0.5;
                    let w_an = (it.normal.as_dvec3() * (it.area / 3.0)).to_array();
                    for mp in [m0.to_array(), m1.to_array(), m2.to_array()] {
                        for i in 0..3 {
                            let wi = w_an[i];
                            for j in 0..3 {
                                let wij = wi * mp[j];
                                for k in 0..3 {
                                    c_ten[i][j][k] += wij * mp[k];
                                }
                            }
                        }
                    }
                    for p in [pa, pb, pc] {
                        let d2 = p.length_squared();
                        if d2 > max_r2 {
                            max_r2 = d2;
                        }
                    }
                }
                let acc = MomentAcc { area: total_area, centroid, area_normal, m, c: c_ten };
                pack_moments(&mut nodes[ni], &acc);
                nodes[ni].radius = max_r2.sqrt() as f32;
                accs[ni] = acc;
            } else {
                let l_idx = nodes[ni].first as usize;
                let r_idx = l_idx + 1;
                let la = accs[l_idx];
                let ra = accs[r_idx];
                let total_area = la.area + ra.area;
                let centroid = if total_area > 1e-24 {
                    (la.centroid * la.area + ra.centroid * ra.area) / total_area
                } else {
                    (nodes[ni].min.as_dvec3() + nodes[ni].max.as_dvec3()) * 0.5
                };
                let area_normal = la.area_normal + ra.area_normal;
                let dl = (la.centroid - centroid).to_array();
                let dr = (ra.centroid - centroid).to_array();
                let lan = la.area_normal.to_array();
                let ran = ra.area_normal.to_array();
                let mut m = [[0.0f64; 3]; 3];
                let mut c_ten = [[[0.0f64; 3]; 3]; 3];
                for i in 0..3 {
                    for j in 0..3 {
                        m[i][j] = la.m[i][j]
                            + ra.m[i][j]
                            + lan[i] * dl[j]
                            + ran[i] * dr[j];
                        for k in 0..3 {
                            c_ten[i][j][k] = la.c[i][j][k]
                                + la.m[i][j] * dl[k]
                                + la.m[i][k] * dl[j]
                                + lan[i] * dl[j] * dl[k]
                                + ra.c[i][j][k]
                                + ra.m[i][j] * dr[k]
                                + ra.m[i][k] * dr[j]
                                + ran[i] * dr[j] * dr[k];
                        }
                    }
                }
                let acc = MomentAcc { area: total_area, centroid, area_normal, m, c: c_ten };
                pack_moments(&mut nodes[ni], &acc);
                let child_r = (nodes[l_idx].radius + (la.centroid - centroid).length() as f32)
                    .max(nodes[r_idx].radius + (ra.centroid - centroid).length() as f32);
                let aabb_r = aabb_max_dist_from(nodes[ni].centroid, nodes[ni].min, nodes[ni].max);
                nodes[ni].radius = child_r.min(aabb_r);
                accs[ni] = acc;
            }
        }

        let tris = items
            .into_iter()
            .map(|it| FwnTri { a: it.a, b: it.b, c: it.c, normal: it.normal, face: it.face })
            .collect();
        Self { nodes, tris }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }

    #[inline]
    pub fn tri_count(&self) -> usize {
        self.tris.len()
    }

    #[inline]
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.nodes.first().map(|n| (n.min, n.max))
    }

    #[inline]
    pub(crate) fn tris(&self) -> &[FwnTri] {
        &self.tris
    }

    /// Approximate generalized winding number at `q` using default accuracy
    /// parameter [`DEFAULT_BETA`] ($\beta = 2.0$).
    #[inline]
    pub fn winding_number(&self, q: Vec3) -> f32 {
        self.winding_number_with_beta(q, DEFAULT_BETA)
    }

    /// Approximate generalized winding number at `q` with custom Barnes-Hut
    /// acceptance ratio `beta` (larger `beta` is more accurate; `beta = 2.0`
    /// typically yields error $< 10^{-3}$).
    pub fn winding_number_with_beta(&self, q: Vec3, beta: f32) -> f32 {
        if self.nodes.is_empty() || !q.is_finite() {
            return 0.0;
        }
        let q64 = q.as_dvec3();
        let beta64 = beta.max(0.0) as f64;
        let beta2 = beta64 * beta64;
        let mut stack = [0u32; 128];
        let mut sp = 1usize;
        let mut sum = 0.0f64;

        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            let r = node.centroid.as_dvec3() - q64;
            let d2 = r.length_squared();
            let rad = node.radius as f64;
            if d2 > beta2 * rad * rad {
                sum += eval_node_far(node, q64);
                continue;
            }
            if node.count > 0 {
                let start = node.first as usize;
                let end = start + node.count as usize;
                let mut leaf_omega = 0.0f64;
                for tri in &self.tris[start..end] {
                    leaf_omega += tri_solid_angle_f64(
                        q64,
                        tri.a.as_dvec3(),
                        tri.b.as_dvec3(),
                        tri.c.as_dvec3(),
                    );
                }
                sum += leaf_omega * INV_4PI;
            } else {
                let left = node.first;
                stack[sp] = left + 1;
                stack[sp + 1] = left;
                sp += 2;
            }
        }

        sum as f32
    }

    /// Exact $O(T)$ generalized winding number summed directly over all
    /// triangles (reference ground truth for validation and small meshes).
    pub fn winding_number_exact(&self, q: Vec3) -> f32 {
        if self.tris.is_empty() || !q.is_finite() {
            return 0.0;
        }
        let q64 = q.as_dvec3();
        let mut omega = 0.0f64;
        for tri in &self.tris {
            omega += tri_solid_angle_f64(
                q64,
                tri.a.as_dvec3(),
                tri.b.as_dvec3(),
                tri.c.as_dvec3(),
            );
        }
        (omega * INV_4PI) as f32
    }

    /// Defect-tolerant inside/outside oracle: returns `true` iff the generalized
    /// winding number exceeds `0.5`.
    #[inline]
    pub fn is_inside(&self, q: Vec3) -> bool {
        self.winding_number(q) > 0.5
    }

    /// Exact unsigned closest point on the mesh surface to `q` via near-child-first
    /// BVH traversal.
    #[inline]
    pub fn closest_point(&self, q: Vec3) -> Option<ClosestPoint> {
        self.closest_point_within(q, f32::INFINITY)
    }

    /// Exact unsigned closest point on the mesh surface to `q` within squared
    /// distance `max_dist_sq`.
    pub fn closest_point_within(&self, q: Vec3, max_dist_sq: f32) -> Option<ClosestPoint> {
        if self.nodes.is_empty() || !q.is_finite() || max_dist_sq < 0.0 {
            return None;
        }
        let root = &self.nodes[0];
        let root_d2 = point_aabb_dist_sq(q, root.min, root.max);
        if root_d2 > max_dist_sq {
            return None;
        }

        let mut stack = [(0u32, 0.0f32); 128];
        let mut sp = 0usize;
        let mut node_idx = 0usize;
        let mut best_d2 = max_dist_sq;
        let mut best: Option<ClosestPoint> = None;

        loop {
            let node = &self.nodes[node_idx];
            if node.count > 0 {
                let start = node.first as usize;
                let end = start + node.count as usize;
                for tri in &self.tris[start..end] {
                    let (pt, d2) = closest_point_on_tri(q, tri.a, tri.b, tri.c);
                    if d2 <= best_d2 {
                        best_d2 = d2;
                        best = Some(ClosestPoint {
                            point: pt,
                            dist_sq: d2,
                            normal: tri.normal,
                            face: tri.face,
                        });
                    }
                }
            } else {
                let l_idx = node.first as usize;
                let r_idx = l_idx + 1;
                let dl = point_aabb_dist_sq(q, self.nodes[l_idx].min, self.nodes[l_idx].max);
                let dr = point_aabb_dist_sq(q, self.nodes[r_idx].min, self.nodes[r_idx].max);
                let hl = dl <= best_d2;
                let hr = dr <= best_d2;
                match (hl, hr) {
                    (true, true) => {
                        if dl <= dr {
                            stack[sp] = (r_idx as u32, dr);
                            sp += 1;
                            node_idx = l_idx;
                        } else {
                            stack[sp] = (l_idx as u32, dl);
                            sp += 1;
                            node_idx = r_idx;
                        }
                        continue;
                    }
                    (true, false) => {
                        node_idx = l_idx;
                        continue;
                    }
                    (false, true) => {
                        node_idx = r_idx;
                        continue;
                    }
                    (false, false) => {}
                }
            }

            let mut popped = false;
            while sp > 0 {
                sp -= 1;
                let (ni, d2) = stack[sp];
                if d2 <= best_d2 {
                    node_idx = ni as usize;
                    popped = true;
                    break;
                }
            }
            if !popped {
                break;
            }
        }

        best
    }

    /// Defect-tolerant signed distance at `q` (negative inside, positive outside).
    pub fn signed_distance(&self, q: Vec3) -> Option<f32> {
        let hit = self.closest_point(q)?;
        let d = hit.dist_sq.sqrt();
        Some(if self.is_inside(q) { -d } else { d })
    }

    /// Find the intersection of segment `[p0, p1]` with the mesh whose parameter
    /// `t ∈ [0, 1]` is closest to `prefer_t`. Returns `(t, hit_point, tri_normal)`.
    pub(crate) fn segment_closest_hit(
        &self,
        p0: Vec3,
        p1: Vec3,
        prefer_t: f32,
    ) -> Option<(f32, Vec3, Vec3)> {
        if self.nodes.is_empty() || !p0.is_finite() || !p1.is_finite() {
            return None;
        }
        let d = p1 - p0;
        if d.length_squared() <= 1e-24 {
            return None;
        }
        let inv_d = Vec3::new(1.0 / d.x, 1.0 / d.y, 1.0 / d.z);
        let root = &self.nodes[0];
        if !segment_aabb_intersects(p0, inv_d, root.min, root.max) {
            return None;
        }

        let mut stack = [0u32; 128];
        let mut sp = 1usize;
        let mut best_err = f32::INFINITY;
        let mut best: Option<(f32, Vec3, Vec3)> = None;

        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            if node.count > 0 {
                let start = node.first as usize;
                let end = start + node.count as usize;
                for tri in &self.tris[start..end] {
                    if let Some(t) = segment_tri_intersect(p0, d, tri.a, tri.b, tri.c) {
                        let err = (t - prefer_t).abs();
                        if err < best_err {
                            best_err = err;
                            best = Some((t, p0 + d * t, tri.normal));
                        }
                    }
                }
            } else {
                let l_idx = node.first as usize;
                let r_idx = l_idx + 1;
                if segment_aabb_intersects(p0, inv_d, self.nodes[r_idx].min, self.nodes[r_idx].max)
                {
                    stack[sp] = r_idx as u32;
                    sp += 1;
                }
                if segment_aabb_intersects(p0, inv_d, self.nodes[l_idx].min, self.nodes[l_idx].max)
                {
                    stack[sp] = l_idx as u32;
                    sp += 1;
                }
            }
        }

        best
    }

    /// Populate `out` (cleared first) with indices into `self.tris()` whose
    /// triangle AABB overlaps `[lo, hi]`.
    pub(crate) fn query_aabb_tris(&self, lo: Vec3, hi: Vec3, out: &mut Vec<usize>) {
        out.clear();
        if self.nodes.is_empty() {
            return;
        }
        let root = &self.nodes[0];
        if !aabb_overlaps(lo, hi, root.min, root.max) {
            return;
        }
        let mut stack = [0u32; 128];
        let mut sp = 1usize;
        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            if node.count > 0 {
                let start = node.first as usize;
                let end = start + node.count as usize;
                for (offset, tri) in self.tris[start..end].iter().enumerate() {
                    let t_lo = tri.a.min(tri.b).min(tri.c);
                    let t_hi = tri.a.max(tri.b).max(tri.c);
                    if aabb_overlaps(lo, hi, t_lo, t_hi) {
                        out.push(start + offset);
                    }
                }
            } else {
                let l_idx = node.first as usize;
                let r_idx = l_idx + 1;
                if aabb_overlaps(lo, hi, self.nodes[r_idx].min, self.nodes[r_idx].max) {
                    stack[sp] = r_idx as u32;
                    sp += 1;
                }
                if aabb_overlaps(lo, hi, self.nodes[l_idx].min, self.nodes[l_idx].max) {
                    stack[sp] = l_idx as u32;
                    sp += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;
    use std::time::Instant;

    #[test]
    fn exact_vs_fast_winding_number_on_cube_and_sphere() {
        let cube = primitives::cube(2.0); // [-1, 1]^3
        let fwn_cube = FwnTree::build(&cube);
        assert_eq!(fwn_cube.tri_count(), 12);

        let sphere = primitives::uv_sphere(32, 24, 1.0); // ~1472 tris
        let fwn_sphere = FwnTree::build(&sphere);
        assert!(fwn_sphere.tri_count() > 1000);

        let probes = [
            (Vec3::new(0.0, 0.0, 0.0), true),
            (Vec3::new(0.4, -0.3, 0.2), true),
            (Vec3::new(-0.5, 0.5, -0.4), true),
            (Vec3::new(0.1, 0.1, 0.75), true),
            (Vec3::new(1.5, 0.0, 0.0), false),
            (Vec3::new(-2.0, 1.3, -1.7), false),
            (Vec3::new(0.0, 0.0, 3.0), false),
            (Vec3::new(0.95, 0.95, 0.95), false), // outside unit sphere, inside cube
        ];

        let mut max_err_cube = 0.0f32;
        for &(p, _) in &probes {
            let exact = fwn_cube.winding_number_exact(p);
            let fast = fwn_cube.winding_number(p);
            let err = (exact - fast).abs();
            max_err_cube = max_err_cube.max(err);
            assert!(err < 1e-2, "cube err={err} at {p:?} (exact={exact}, fast={fast})");
            let expected_inside = p.abs().max_element() < 1.0;
            assert_eq!(fwn_cube.is_inside(p), expected_inside, "cube inside at {p:?}");
        }

        let mut max_err_sphere = 0.0f32;
        for &(p, expected_inside) in &probes {
            let exact = fwn_sphere.winding_number_exact(p);
            let fast = fwn_sphere.winding_number(p);
            let err = (exact - fast).abs();
            max_err_sphere = max_err_sphere.max(err);
            assert!(err < 1e-2, "sphere err={err} at {p:?} (exact={exact}, fast={fast})");
            assert_eq!(fwn_sphere.is_inside(p), expected_inside, "sphere inside at {p:?}");
        }
        eprintln!(
            "FWN accuracy: cube max_err={max_err_cube:.2e}, sphere max_err={max_err_sphere:.2e}"
        );
    }

    #[test]
    fn open_cube_with_missing_face_classifies_inside_and_outside() {
        // Remove the +Z top face from a 2x2x2 cube [-1, 1]^3.
        let mut open_cube = primitives::cube(2.0);
        let top_idx = open_cube
            .faces
            .iter()
            .position(|f| open_cube.face_normal(f).z > 0.9)
            .expect("cube has +Z face");
        open_cube.faces.remove(top_idx);
        assert_eq!(open_cube.faces.len(), 5);

        let fwn = FwnTree::build(&open_cube);

        // Deep inside the open box: solid angle of 5 of 6 faces > 5/6 > 0.5.
        for p in [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, -0.5),
            Vec3::new(0.4, -0.4, -0.2),
            Vec3::new(-0.5, 0.5, 0.2),
        ] {
            let w = fwn.winding_number(p);
            assert!(
                fwn.is_inside(p),
                "expected inside open cube at {p:?}, got w={w}"
            );
        }

        // Outside the open box (including directly ABOVE the missing +Z face!).
        for p in [
            Vec3::new(0.0, 0.0, 1.5),
            Vec3::new(0.0, 0.0, 3.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(-1.8, -1.8, -0.5),
            Vec3::new(0.0, 0.0, -1.5),
        ] {
            let w = fwn.winding_number(p);
            assert!(
                !fwn.is_inside(p),
                "expected outside open cube at {p:?}, got w={w}"
            );
        }
    }

    #[test]
    fn fast_winding_number_speed_and_accuracy_on_high_poly_mesh() {
        let sphere = primitives::uv_sphere(48, 32, 1.0); // ~2976 tris
        let t_build = Instant::now();
        let fwn = FwnTree::build(&sphere);
        let build_ms = t_build.elapsed().as_secs_f64() * 1e3;
        assert!(fwn.tri_count() >= 2500);

        let mut queries = Vec::with_capacity(512);
        for ix in 0..8 {
            for iy in 0..8 {
                for iz in 0..8 {
                    let p = Vec3::new(
                        -1.6 + ix as f32 * 0.45,
                        -1.6 + iy as f32 * 0.45,
                        -1.6 + iz as f32 * 0.45,
                    );
                    queries.push(p);
                }
            }
        }

        let t_fast = Instant::now();
        let mut fast_vals = Vec::with_capacity(queries.len());
        for &q in &queries {
            fast_vals.push(fwn.winding_number(q));
        }
        let fast_ms = t_fast.elapsed().as_secs_f64() * 1e3;

        let t_exact = Instant::now();
        let mut max_err = 0.0f32;
        for (&q, &fv) in queries.iter().zip(&fast_vals) {
            let ev = fwn.winding_number_exact(q);
            max_err = max_err.max((ev - fv).abs());
        }
        let exact_ms = t_exact.elapsed().as_secs_f64() * 1e3;

        eprintln!(
            "FWN 2.9k tris: build={build_ms:.2}ms, 512 fast={fast_ms:.2}ms vs exact={exact_ms:.2}ms (max_err={max_err:.2e})"
        );
        assert!(max_err < 1e-2, "max_err={max_err} exceeded 1e-2");
        assert!(fast_ms < 500.0, "fast FWN too slow: {fast_ms:.2}ms");
    }

    #[test]
    fn closest_point_and_signed_distance_match_sphere() {
        let cube = primitives::cube(2.0);
        let fwn = FwnTree::build(&cube);
        let sd_in = fwn.signed_distance(Vec3::new(0.0, 0.0, 0.0)).unwrap();
        let sd_out = fwn.signed_distance(Vec3::new(2.5, 0.0, 0.0)).unwrap();
        assert!((sd_in - (-1.0)).abs() < 1e-4, "sd_in={sd_in}");
        assert!((sd_out - 1.5).abs() < 1e-4, "sd_out={sd_out}");
    }
}
