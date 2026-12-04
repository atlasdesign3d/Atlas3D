//! SLIM (Scalable Locally Injective Mappings) + Anderson Acceleration bijective
//! UV parameterization minimizing Symmetric Dirichlet distortion energy.
//!
//! Reference:
//! - Rabinovich, Poranne, Panozzo, Sorkine-Hornung (SIGGRAPH 2017),
//!   *Scalable Locally Injective Mappings*, `arXiv:1609.00057`.
//! - Peng, Deng, Zhang, Geng, Qin, Liu (SIGGRAPH 2018),
//!   *Anderson Acceleration for Geometry Optimization*, `arXiv:1805.05715`.
//! - Garanzha et al. (SIGGRAPH 2021), *Foldover-Free Maps in 50 Lines of Code*,
//!   `arXiv:2102.03069` (used for untangling existing inverted UVs in `relax_uv`).

use super::ldlt::{CscBuilder, LdltFactor, Ordering, SymbolicLdlt};
use super::pack;
use crate::mesh::{fast_map_with_capacity, FastHashMap, Mesh};
use glam::Vec2;
use std::f64::consts::TAU;

const NONE: usize = usize::MAX;

/// Configuration options for the SLIM UV optimizer.
#[derive(Clone, Copy, Debug)]
pub struct SlimConfig {
    /// Maximum SLIM local-global iterations per island.
    pub max_iters: usize,
    /// Relative energy convergence tolerance.
    pub rel_tol: f64,
    /// Anderson Acceleration history window (`0` disables AA; recommended `5`).
    pub anderson_m: usize,
    /// Proximal Tikhonov regularization factor (scaled by mean triangle area).
    pub proximal_mu: f64,
}

impl Default for SlimConfig {
    fn default() -> Self {
        Self {
            max_iters: 50,
            rel_tol: 1e-8,
            anderson_m: 5,
            proximal_mu: 1e-8,
        }
    }
}

/// Convergence report for a single island optimization.
#[derive(Clone, Copy, Debug)]
pub struct SlimStats {
    pub initial_energy: f64,
    pub final_energy: f64,
    pub iterations: usize,
    pub anderson_accepted: usize,
    pub flipped_triangles: usize,
}

#[derive(Clone, Copy, Debug)]
struct RefTri {
    v: [usize; 3],
    area: f64,
    /// Constant 2D gradient vectors `d_0, d_1, d_2` such that `J = sum_k u_k d_k^T`.
    d: [[f64; 2]; 3],
    /// LSCM complex conformal weights `(q2 - q1, -q2, q1) / sqrt(2 * area)`.
    lscm_w: [[f64; 2]; 3],
}

/// Extracted local triangle mesh for a single UV island.
struct IslandMesh {
    n: usize,
    pos: Vec<[f64; 3]>,
    tris: Vec<RefTri>,
    total_area: f64,
    local_map: FastHashMap<usize, usize>,
}

/// Exact analytic signed 2x2 SVD of `j = [[j00, j01], [j10, j11]]`.
/// Returns `(sigma1, sigma2, r_polar = U V^T, cos_phi, sin_phi)` where
/// `V = [[cos_phi, -sin_phi], [sin_phi, cos_phi]]` and `sigma1 >= |sigma2|`,
/// `sign(sigma2) = sign(det(j))`.
#[inline]
fn svd_2x2(j: [[f64; 2]; 2]) -> (f64, f64, [[f64; 2]; 2], f64, f64) {
    let j00 = j[0][0];
    let j01 = j[0][1];
    let j10 = j[1][0];
    let j11 = j[1][1];

    let e = 0.5 * (j00 + j11);
    let f = 0.5 * (j00 - j11);
    let g = 0.5 * (j10 + j01);
    let h = 0.5 * (j10 - j01);

    let q = e.hypot(h);
    let r = f.hypot(g);

    let s1 = q + r;
    let det = j00 * j11 - j01 * j10;
    // Cancellation-free second singular value when s2 << s1.
    let s2 = if s1 > 1e-15 { det / s1 } else { 0.0 };

    let r_polar = if q > 1e-15 {
        let inv_q = 1.0 / q;
        [[e * inv_q, -h * inv_q], [h * inv_q, e * inv_q]]
    } else {
        [[1.0, 0.0], [0.0, 1.0]]
    };

    let (cos_phi, sin_phi) = if r > 1e-15 {
        let a1 = h.atan2(e);
        let a2 = g.atan2(f);
        let phi = 0.5 * (a2 - a1);
        (phi.cos(), phi.sin())
    } else {
        (1.0, 0.0)
    };

    (s1, s2, r_polar, cos_phi, sin_phi)
}

#[inline]
fn tri_jacobian(t: &RefTri, u: &[f64], v: &[f64]) -> [[f64; 2]; 2] {
    let (i0, i1, i2) = (t.v[0], t.v[1], t.v[2]);
    let (u0, u1, u2) = (u[i0], u[i1], u[i2]);
    let (v0, v1, v2) = (v[i0], v[i1], v[i2]);
    let d = t.d;
    [
        [
            u0 * d[0][0] + u1 * d[1][0] + u2 * d[2][0],
            u0 * d[0][1] + u1 * d[1][1] + u2 * d[2][1],
        ],
        [
            v0 * d[0][0] + v1 * d[1][0] + v2 * d[2][0],
            v0 * d[0][1] + v1 * d[1][1] + v2 * d[2][1],
        ],
    ]
}

/// Evaluate total area-weighted Symmetric Dirichlet energy `sum A_t * Psi_SD(J_t)`.
/// Returns `None` if any triangle is flipped (`det <= 1e-16`) or non-finite.
fn eval_sd_energy(tris: &[RefTri], u: &[f64], v: &[f64]) -> Option<f64> {
    let mut sum = 0.0;
    for t in tris {
        let j = tri_jacobian(t, u, v);
        let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
        if !det.is_finite() || det <= 1e-16 {
            return None;
        }
        let frob2 = j[0][0] * j[0][0]
            + j[0][1] * j[0][1]
            + j[1][0] * j[1][0]
            + j[1][1] * j[1][1];
        let inv_frob2 = frob2 / (det * det);
        let psi = 0.5 * (frob2 + inv_frob2);
        if !psi.is_finite() {
            return None;
        }
        sum += t.area * psi;
    }
    if sum.is_finite() {
        Some(sum)
    } else {
        None
    }
}

/// Rescale `(u, v)` uniformly by the closed-form optimal scale `s* = (Q / P)^(1/4)`
/// that minimizes total Symmetric Dirichlet energy over all positive uniform scales.
fn rescale_to_optimal_sd(tris: &[RefTri], u: &mut [f64], v: &mut [f64]) {
    let mut p = 0.0;
    let mut q = 0.0;
    for t in tris {
        let j = tri_jacobian(t, u, v);
        let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
        if det <= 1e-18 || !det.is_finite() {
            return;
        }
        let frob2 = j[0][0] * j[0][0]
            + j[0][1] * j[0][1]
            + j[1][0] * j[1][0]
            + j[1][1] * j[1][1];
        p += t.area * frob2;
        q += t.area * (frob2 / (det * det));
    }
    if p > 1e-24 && q > 1e-24 {
        let s = (q / p).powf(0.25);
        if s.is_finite() && s > 1e-9 && s < 1e9 {
            for x in u.iter_mut() {
                *x *= s;
            }
            for y in v.iter_mut() {
                *y *= s;
            }
        }
    }
}

/// Count triangles with non-positive signed UV area (`det(J_t) <= 1e-14`).
fn count_flipped(tris: &[RefTri], u: &[f64], v: &[f64]) -> usize {
    tris.iter()
        .filter(|t| {
            let j = tri_jacobian(t, u, v);
            let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
            !det.is_finite() || det <= 1e-14
        })
        .count()
}

/// Exact smallest positive root `alpha* > 0` where any triangle's signed UV area hits 0.
/// Guaranteed exact flip prevention bound from Smith & Schaefer (2015) / Rabinovich et al. (2017).
fn max_flip_free_step(
    tris: &[RefTri],
    u: &[f64],
    v: &[f64],
    du: &[f64],
    dv: &[f64],
) -> f64 {
    let mut alpha_max = f64::INFINITY;
    for t in tris {
        let (i0, i1, i2) = (t.v[0], t.v[1], t.v[2]);
        let e1x = u[i1] - u[i0];
        let e1y = v[i1] - v[i0];
        let e2x = u[i2] - u[i0];
        let e2y = v[i2] - v[i0];

        let d1x = du[i1] - du[i0];
        let d1y = dv[i1] - dv[i0];
        let d2x = du[i2] - du[i0];
        let d2y = dv[i2] - dv[i0];

        // 2 * Area(alpha) = a * alpha^2 + b * alpha + c, with c > 0
        let c = e1x * e2y - e1y * e2x;
        let b = (e1x * d2y - e1y * d2x) + (d1x * e2y - d1y * e2x);
        let a = d1x * d2y - d1y * d2x;

        if c <= 0.0 {
            return 0.0;
        }

        let root = if a.abs() <= 1e-18 * (b.abs() + c) {
            if b < 0.0 {
                -c / b
            } else {
                f64::INFINITY
            }
        } else {
            let disc = b * b - 4.0 * a * c;
            if disc < 0.0 {
                f64::INFINITY
            } else {
                let s = disc.sqrt();
                if a > 0.0 {
                    if b < 0.0 {
                        // Cancellation-free smaller positive root.
                        (2.0 * c) / (-b + s)
                    } else {
                        f64::INFINITY
                    }
                } else {
                    // a < 0, c > 0 -> exactly one positive root.
                    if b >= 0.0 {
                        (-b - s) / (2.0 * a)
                    } else {
                        (2.0 * c) / (-b + s)
                    }
                }
            }
        };

        if root > 0.0 && root < alpha_max {
            alpha_max = root;
        }
    }
    alpha_max
}

impl IslandMesh {
    /// Extract local triangle mesh and 2D reference frames for a single UV island.
    fn extract(mesh: &Mesh, isl: &[usize], nodes: &[Vec<usize>]) -> Option<Self> {
        let mut local_map: FastHashMap<usize, usize> =
            fast_map_with_capacity(isl.len().saturating_mul(2));
        for &fi in isl {
            for &nd in &nodes[fi] {
                let next = local_map.len();
                local_map.entry(nd).or_insert(next);
            }
        }
        let n = local_map.len();
        if !(3..=100_000).contains(&n) {
            return None;
        }

        let mut pos = vec![[0.0f64; 3]; n];
        let mut tris = Vec::with_capacity(isl.len() * 2);
        let mut total_area = 0.0f64;

        for &fi in isl {
            let f = &mesh.faces[fi];
            if f.len() < 3 {
                return None;
            }
            for (k, &vi) in f.iter().enumerate() {
                let &p = mesh.verts.get(vi as usize)?;
                if !p.is_finite() {
                    return None;
                }
                let a = local_map[&nodes[fi][k]];
                pos[a] = [p.x as f64, p.y as f64, p.z as f64];
            }

            let mut ok = true;
            mesh.for_each_face_tri(f, |[i0, i1, i2]| {
                if !ok {
                    return;
                }
                let ids = [
                    local_map[&nodes[fi][i0]],
                    local_map[&nodes[fi][i1]],
                    local_map[&nodes[fi][i2]],
                ];
                let p0 = pos[ids[0]];
                let p1 = pos[ids[1]];
                let p2 = pos[ids[2]];
                let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
                let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
                let cx = e1[1] * e2[2] - e1[2] * e2[1];
                let cy = e1[2] * e2[0] - e1[0] * e2[2];
                let cz = e1[0] * e2[1] - e1[1] * e2[0];
                let double_area = (cx * cx + cy * cy + cz * cz).sqrt();
                if !double_area.is_finite() || double_area < 1e-12 {
                    ok = false;
                    return;
                }
                let l1 = (e1[0] * e1[0] + e1[1] * e1[1] + e1[2] * e1[2]).sqrt();
                if l1 < 1e-12 {
                    ok = false;
                    return;
                }
                let inv_l1 = 1.0 / l1;
                let x2 = (e2[0] * e1[0] + e2[1] * e1[1] + e2[2] * e1[2]) * inv_l1;
                let y2 = double_area * inv_l1;
                let inv_y2 = 1.0 / y2;

                // D_m^{-1} rows:
                // d1 = (1/L1, -x2/(L1*y2)), d2 = (0, 1/y2), d0 = -d1 - d2.
                let d1 = [inv_l1, -x2 * inv_l1 * inv_y2];
                let d2 = [0.0, inv_y2];
                let d0 = [-d1[0] - d2[0], -d1[1] - d2[1]];

                let inv_sqrt_2a = 1.0 / double_area.sqrt();
                let lscm_w = [
                    [(x2 - l1) * inv_sqrt_2a, y2 * inv_sqrt_2a],
                    [-x2 * inv_sqrt_2a, -y2 * inv_sqrt_2a],
                    [l1 * inv_sqrt_2a, 0.0],
                ];

                let area = 0.5 * double_area;
                total_area += area;
                tris.push(RefTri {
                    v: ids,
                    area,
                    d: [d0, d1, d2],
                    lscm_w,
                });
            });
            if !ok {
                return None;
            }
        }

        if tris.is_empty() || total_area <= 1e-12 {
            return None;
        }

        Some(Self {
            n,
            pos,
            tris,
            total_area,
            local_map,
        })
    }

    /// Collect directed boundary half-edges `(a, b)` (appearing once with no opposite `(b, a)`).
    fn boundary_half_edges(&self) -> Vec<(usize, usize)> {
        let mut counts: FastHashMap<(usize, usize), usize> =
            fast_map_with_capacity(self.tris.len() * 3);
        for t in &self.tris {
            for k in 0..3 {
                let a = t.v[k];
                let b = t.v[(k + 1) % 3];
                *counts.entry((a, b)).or_default() += 1;
            }
        }
        let mut out = Vec::new();
        for (&(a, b), &c) in &counts {
            if c == 1 && !counts.contains_key(&(b, a)) {
                out.push((a, b));
            }
        }
        // Sort deterministically so results do not depend on hash iteration order.
        out.sort_unstable();
        out
    }

    /// Attempt a Tutte convex-boundary disk embedding using sparse `LDL^T`.
    /// Returns `Some((u, v))` guaranteed flip-free (`det > 0` for all tris) if
    /// the island is a single-boundary topological disk.
    fn tutte_embed(&self) -> Option<(Vec<f64>, Vec<f64>)> {
        let bnd_edges = self.boundary_half_edges();
        if bnd_edges.len() < 3 {
            return None;
        }

        // Verify every boundary vertex has exact out-degree 1 and in-degree 1.
        let mut next_v = vec![NONE; self.n];
        let mut in_deg = vec![0usize; self.n];
        for &(a, b) in &bnd_edges {
            if next_v[a] != NONE {
                return None; // pinch / non-manifold boundary vertex
            }
            next_v[a] = b;
            in_deg[b] += 1;
        }
        for &(a, _) in &bnd_edges {
            if in_deg[a] != 1 {
                return None;
            }
        }

        // Trace the unique closed boundary loop.
        let start = bnd_edges[0].0;
        let mut loop_verts = Vec::with_capacity(bnd_edges.len());
        let mut cur = start;
        for _ in 0..bnd_edges.len() {
            loop_verts.push(cur);
            cur = next_v[cur];
            if cur == NONE {
                return None;
            }
        }
        if cur != start || loop_verts.len() != bnd_edges.len() {
            return None; // multiple boundary loops (e.g., annulus / hole)
        }

        // Map boundary loop CCW onto a circle parameterized by 3D arc length.
        let mut seg_lens = Vec::with_capacity(loop_verts.len());
        let mut perimeter = 0.0f64;
        for i in 0..loop_verts.len() {
            let a = self.pos[loop_verts[i]];
            let b = self.pos[loop_verts[(i + 1) % loop_verts.len()]];
            let d = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt();
            let d = d.max(1e-9);
            seg_lens.push(d);
            perimeter += d;
        }
        if perimeter <= 1e-12 {
            return None;
        }

        let radius = perimeter / TAU;
        let mut u = vec![0.0f64; self.n];
        let mut v = vec![0.0f64; self.n];
        let mut is_bnd = vec![false; self.n];
        let mut accum = 0.0f64;
        for (i, &vi) in loop_verts.iter().enumerate() {
            let theta = TAU * (accum / perimeter);
            u[vi] = radius * theta.cos();
            v[vi] = radius * theta.sin();
            is_bnd[vi] = true;
            accum += seg_lens[i];
        }

        // Assign compact indices to interior vertices.
        let mut int_idx = vec![NONE; self.n];
        let mut int_verts = Vec::new();
        for i in 0..self.n {
            if !is_bnd[i] {
                int_idx[i] = int_verts.len();
                int_verts.push(i);
            }
        }

        if !int_verts.is_empty() {
            let m = int_verts.len();
            // Collect unique undirected mesh edges for symmetric positive uniform Laplacian.
            let mut undirected: Vec<(usize, usize)> = Vec::with_capacity(self.tris.len() * 3);
            for t in &self.tris {
                for k in 0..3 {
                    let a = t.v[k];
                    let b = t.v[(k + 1) % 3];
                    if a != b {
                        undirected.push((a.min(b), a.max(b)));
                    }
                }
            }
            undirected.sort_unstable();
            undirected.dedup();

            let mut bld = CscBuilder::with_capacity(m, undirected.len() * 2 + m);
            let mut rhs_u = vec![0.0f64; m];
            let mut rhs_v = vec![0.0f64; m];

            for (a, b) in undirected {
                let ia = int_idx[a];
                let ib = int_idx[b];
                match (ia != NONE, ib != NONE) {
                    (true, true) => {
                        bld.add_sym(ia, ia, 1.0);
                        bld.add_sym(ib, ib, 1.0);
                        bld.add_sym(ia, ib, -1.0);
                    }
                    (true, false) => {
                        bld.add_sym(ia, ia, 1.0);
                        rhs_u[ia] += u[b];
                        rhs_v[ia] += v[b];
                    }
                    (false, true) => {
                        bld.add_sym(ib, ib, 1.0);
                        rhs_u[ib] += u[a];
                        rhs_v[ib] += v[a];
                    }
                    (false, false) => {}
                }
            }

            let csc = bld.build();
            let factor = LdltFactor::factorize(&csc);
            let sol_u = factor.solve(&rhs_u);
            let sol_v = factor.solve(&rhs_v);

            for (row, &vi) in int_verts.iter().enumerate() {
                if !sol_u[row].is_finite() || !sol_v[row].is_finite() {
                    return None;
                }
                u[vi] = sol_u[row];
                v[vi] = sol_v[row];
            }
        }

        if count_flipped(&self.tris, &u, &v) > 0 {
            return None;
        }
        rescale_to_optimal_sd(&self.tris, &mut u, &mut v);
        eval_sd_energy(&self.tris, &u, &v)?;
        Some((u, v))
    }

    /// Direct sparse `LDL^T` Least Squares Conformal Maps (LSCM) embedding.
    /// Returns `Some((u, v))` with strictly positive orientation (`det > 0` for all tris).
    fn lscm_embed(&self) -> Option<(Vec<f64>, Vec<f64>)> {
        let bnd_edges = self.boundary_half_edges();
        if bnd_edges.is_empty() {
            return None;
        }
        let mut boundary: Vec<usize> = bnd_edges.iter().flat_map(|&(a, b)| [a, b]).collect();
        boundary.sort_unstable();
        boundary.dedup();
        if boundary.len() < 2 {
            return None;
        }

        // Two-pass diameter heuristic on boundary vertices to pick pinned pair (a, b).
        let dist2 = |i: usize, j: usize| {
            let p = self.pos[i];
            let q = self.pos[j];
            (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)
        };
        let mut pin_a = boundary[0];
        let mut pin_b = pin_a;
        for pass in 0..2 {
            let from = if pass == 0 { pin_a } else { pin_b };
            let far = *boundary
                .iter()
                .max_by(|&&i, &&j| dist2(i, from).total_cmp(&dist2(j, from)))
                .unwrap();
            if pass == 0 {
                pin_b = far;
            } else {
                pin_a = far;
            }
        }
        let dist = dist2(pin_a, pin_b).sqrt();
        if !dist.is_finite() || dist < 1e-9 || pin_a == pin_b {
            return None;
        }

        // Map free vertices (all except pin_a and pin_b) to 2*row, 2*row + 1.
        let mut dof_u = vec![NONE; self.n];
        let mut free_verts = Vec::with_capacity(self.n.saturating_sub(2));
        for (i, slot) in dof_u.iter_mut().enumerate() {
            if i != pin_a && i != pin_b {
                *slot = 2 * free_verts.len();
                free_verts.push(i);
            }
        }
        let m = 2 * free_verts.len();
        if m == 0 {
            return None;
        }

        let mut bld = CscBuilder::with_capacity(m, self.tris.len() * 24);
        let mut rhs = vec![0.0f64; m];

        // Pinned coordinates: pin_a = (0, 0), pin_b = (dist, 0).
        let pin_val = |vi: usize| -> (f64, f64) {
            if vi == pin_b {
                (dist, 0.0)
            } else {
                (0.0, 0.0)
            }
        };

        for t in &self.tris {
            // For each triangle:
            // re = sum_k (c_k * u_k - d_k * v_k)
            // im = sum_k (d_k * u_k + c_k * v_k)
            // E_t = re^2 + im^2
            // Gather the 6 local terms (dof_or_NONE, coef_re, coef_im, pinned_val)
            let mut terms = [(NONE, 0.0f64, 0.0f64, 0.0f64); 6];
            for k in 0..3 {
                let vi = t.v[k];
                let [c, d] = t.lscm_w[k];
                let base = dof_u[vi];
                let (pu, pv) = pin_val(vi);
                terms[2 * k] = (base, c, d, pu);
                terms[2 * k + 1] = (if base != NONE { base + 1 } else { NONE }, -d, c, pv);
            }

            let mut pin_re = 0.0;
            let mut pin_im = 0.0;
            for &(dof, cr, ci, pv) in &terms {
                if dof == NONE {
                    pin_re += cr * pv;
                    pin_im += ci * pv;
                }
            }

            for i in 0..6 {
                let (di, cri, cii, _) = terms[i];
                if di == NONE {
                    continue;
                }
                rhs[di] -= cri * pin_re + cii * pin_im;
                for &(dj, crj, cij, _) in &terms[i..6] {
                    if dj == NONE {
                        continue;
                    }
                    let val = cri * crj + cii * cij;
                    if val != 0.0 {
                        bld.add_sym(di, dj, val);
                    }
                }
            }
        }

        // Tiny Tikhonov stabilizer for near-singular boundary configurations.
        for i in 0..m {
            bld.add_sym(i, i, 1e-12);
        }

        let csc = bld.build();
        let factor = LdltFactor::factorize(&csc);
        let sol = factor.solve(&rhs);
        if sol.iter().any(|x| !x.is_finite() || x.abs() > 1e15) {
            return None;
        }

        let mut u = vec![0.0f64; self.n];
        let mut v = vec![0.0f64; self.n];
        u[pin_b] = dist;
        for (row, &vi) in free_verts.iter().enumerate() {
            u[vi] = sol[2 * row];
            v[vi] = sol[2 * row + 1];
        }

        // Check consistent orientation; flip V if every triangle is consistently negative.
        let mut pos_cnt = 0usize;
        let mut neg_cnt = 0usize;
        for t in &self.tris {
            let j = tri_jacobian(t, &u, &v);
            let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
            if !det.is_finite() || det.abs() < 1e-12 {
                return None;
            }
            if det > 0.0 {
                pos_cnt += 1;
            } else {
                neg_cnt += 1;
            }
        }
        if pos_cnt > 0 && neg_cnt > 0 {
            return None; // mixed flips
        }
        if neg_cnt > 0 {
            for y in &mut v {
                *y = -*y;
            }
        }

        rescale_to_optimal_sd(&self.tris, &mut u, &mut v);
        eval_sd_energy(&self.tris, &u, &v)?;
        Some((u, v))
    }

    /// Attempt to untangle inverted existing UVs using Garanzha et al. (2021)
    /// regularized foldover-free energy `Psi_eps(J) = ||J||_F^2 / (2 * chi_eps(det J))`.
    fn garanzha_untangle(&self, u: &mut [f64], v: &mut [f64]) -> bool {
        let mut gu = vec![0.0f64; self.n];
        let mut gv = vec![0.0f64; self.n];
        let mut tu = vec![0.0f64; self.n];
        let mut tv = vec![0.0f64; self.n];

        let eval_reg = |u: &[f64], v: &[f64], eps: f64| -> f64 {
            let mut sum = 0.0;
            for t in &self.tris {
                let j = tri_jacobian(t, u, v);
                let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
                let frob2 = j[0][0] * j[0][0]
                    + j[0][1] * j[0][1]
                    + j[1][0] * j[1][0]
                    + j[1][1] * j[1][1];
                let chi = 0.5 * (det + det.hypot(eps));
                if chi <= 1e-24 || !chi.is_finite() {
                    return f64::INFINITY;
                }
                sum += t.area * (frob2 / (2.0 * chi));
            }
            sum
        };

        let mut eps = 0.25f64;
        for iter in 0..24 {
            if count_flipped(&self.tris, u, v) == 0 {
                rescale_to_optimal_sd(&self.tris, u, v);
                return eval_sd_energy(&self.tris, u, v).is_some();
            }

            let e0 = eval_reg(u, v, eps);
            if !e0.is_finite() {
                return false;
            }

            gu.fill(0.0);
            gv.fill(0.0);
            for t in &self.tris {
                let j = tri_jacobian(t, u, v);
                let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
                let frob2 = j[0][0] * j[0][0]
                    + j[0][1] * j[0][1]
                    + j[1][0] * j[1][0]
                    + j[1][1] * j[1][1];
                let hyp = det.hypot(eps);
                let chi = 0.5 * (det + hyp);
                let inv_chi = 1.0 / chi.max(1e-24);
                let c_cof = frob2 / (2.0 * hyp.max(1e-24));
                // grad_J = (1/chi) * (J - c_cof * cof(J))
                let g00 = inv_chi * (j[0][0] - c_cof * j[1][1]);
                let g01 = inv_chi * (j[0][1] + c_cof * j[1][0]);
                let g10 = inv_chi * (j[1][0] + c_cof * j[0][1]);
                let g11 = inv_chi * (j[1][1] - c_cof * j[0][0]);

                for a in 0..3 {
                    let va = t.v[a];
                    let da = t.d[a];
                    gu[va] += t.area * (g00 * da[0] + g01 * da[1]);
                    gv[va] += t.area * (g10 * da[0] + g11 * da[1]);
                }
            }

            let gnorm2: f64 = gu.iter().chain(&gv).map(|x| x * x).sum();
            if gnorm2 <= 1e-20 {
                break;
            }

            // Backtracking line search.
            let mut step = 0.5 / gnorm2.sqrt().max(1.0);
            let mut accepted = false;
            for _ in 0..16 {
                for i in 0..self.n {
                    tu[i] = u[i] - step * gu[i];
                    tv[i] = v[i] - step * gv[i];
                }
                let e1 = eval_reg(&tu, &tv, eps);
                if e1 < e0 - 1e-4 * step * gnorm2 {
                    u.copy_from_slice(&tu);
                    v.copy_from_slice(&tv);
                    accepted = true;
                    break;
                }
                step *= 0.5;
            }
            if !accepted {
                eps *= 0.5;
                if eps < 1e-6 {
                    break;
                }
            } else if iter % 4 == 3 {
                eps = (eps * 0.5).max(1e-5);
            }
        }

        if count_flipped(&self.tris, u, v) == 0 {
            rescale_to_optimal_sd(&self.tris, u, v);
            eval_sd_energy(&self.tris, u, v).is_some()
        } else {
            false
        }
    }

    /// Run SLIM + Safeguarded Anderson Acceleration starting from a valid
    /// flip-free initialization `(u, v)`. Guarantees zero flipped triangles and
    /// monotone decrease of Symmetric Dirichlet energy.
    fn slim_optimize(
        &self,
        u: &mut [f64],
        v: &mut [f64],
        cfg: SlimConfig,
    ) -> Option<SlimStats> {
        let n = self.n;
        rescale_to_optimal_sd(&self.tris, u, v);
        let initial_energy = eval_sd_energy(&self.tris, u, v)?;

        // Translate so pinned vertex 0 sits at the origin (translation-invariant energy).
        let pin = 0usize;
        let shift_u = u[pin];
        let shift_v = v[pin];
        for i in 0..n {
            u[i] -= shift_u;
            v[i] -= shift_v;
        }

        // Build invariant V x V upper-triangular sparsity pattern ONCE.
        let mut bld = CscBuilder::with_capacity(n, self.tris.len() * 6 + n);
        for i in 0..n {
            bld.add_sym(i, i, 1.0);
        }
        for t in &self.tris {
            for a in 0..3 {
                let va = t.v[a];
                if va == pin {
                    continue;
                }
                for &vb in &t.v[a..] {
                    if vb == pin {
                        continue;
                    }
                    bld.add_sym(va, vb, 0.0);
                }
            }
        }
        let pattern_csc = bld.build();

        // Precompute direct value-array slots per triangle pair for zero-search assembly.
        let mut tri_slots: Vec<[usize; 6]> = Vec::with_capacity(self.tris.len());
        for t in &self.tris {
            let pairs = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
            let mut slots = [NONE; 6];
            for (idx, &(a, b)) in pairs.iter().enumerate() {
                let va = t.v[a];
                let vb = t.v[b];
                if va != pin && vb != pin {
                    slots[idx] = pattern_csc.find_slot(va, vb).unwrap();
                }
            }
            tri_slots.push(slots);
        }
        let diag_slots: Vec<usize> = (0..n)
            .map(|i| pattern_csc.find_slot(i, i).unwrap())
            .collect();

        // Symbolic LDL^T analysis once; reused across all SLIM iterations!
        let symbolic = SymbolicLdlt::analyze(&pattern_csc, Ordering::NestedDissection);
        let mut factor = LdltFactor::factorize_symbolic(symbolic, &pattern_csc);

        let mut a_vals = vec![0.0f64; pattern_csc.nnz()];
        let mut rhs_u = vec![0.0f64; n];
        let mut rhs_v = vec![0.0f64; n];
        let mut cand_u = vec![0.0f64; n];
        let mut cand_v = vec![0.0f64; n];
        let mut du = vec![0.0f64; n];
        let mut dv = vec![0.0f64; n];
        let mut gu = vec![0.0f64; n];
        let mut gv = vec![0.0f64; n];
        let mut work = vec![0.0f64; n];
        let mut trial_u = vec![0.0f64; n];
        let mut trial_v = vec![0.0f64; n];

        let mean_area = (self.total_area / self.tris.len() as f64).max(1e-12);
        let mu = cfg.proximal_mu * mean_area;

        let mut aa = AndersonAccelerator::new(2 * n, cfg.anderson_m);
        let mut cur_energy = initial_energy;
        let mut iterations = 0usize;
        let mut anderson_accepted = 0usize;

        for iter in 0..cfg.max_iters {
            if cur_energy / self.total_area <= 2.0 + 1e-7 {
                break;
            }
            iterations = iter + 1;

            a_vals.fill(0.0);
            rhs_u.fill(0.0);
            rhs_v.fill(0.0);
            gu.fill(0.0);
            gv.fill(0.0);

            // Local step + global matrix/RHS assembly.
            for (t, slots) in self.tris.iter().zip(&tri_slots) {
                let j = tri_jacobian(t, u, v);
                let (s1_raw, s2_raw, r_polar, cp, sp) = svd_2x2(j);
                let s1 = s1_raw.max(1e-8);
                let s2 = s2_raw.max(1e-8);

                // Singularity-free Symmetric Dirichlet proxy weights:
                // w_i^2 = (s_i - s_i^-3) / (2 * (s_i - 1)) = (s_i^2 + 1)(s_i + 1) / (2 s_i^3)
                let w1_sq = ((s1 * s1 + 1.0) * (s1 + 1.0)) / (2.0 * s1 * s1 * s1);
                let w2_sq = ((s2 * s2 + 1.0) * (s2 + 1.0)) / (2.0 * s2 * s2 * s2);

                // Right-multiplied isotropic weight tensor M = V * diag(w1^2, w2^2) * V^T
                let m00 = w1_sq * cp * cp + w2_sq * sp * sp;
                let m01 = (w1_sq - w2_sq) * cp * sp;
                let m11 = w1_sq * sp * sp + w2_sq * cp * cp;

                let r0 = r_polar[0];
                let r1 = r_polar[1];
                let mr0 = [m00 * r0[0] + m01 * r0[1], m01 * r0[0] + m11 * r0[1]];
                let mr1 = [m00 * r1[0] + m01 * r1[1], m01 * r1[0] + m11 * r1[1]];

                let diff_u = [j[0][0] - r0[0], j[0][1] - r0[1]];
                let diff_v = [j[1][0] - r1[0], j[1][1] - r1[1]];
                let mdu = [
                    m00 * diff_u[0] + m01 * diff_u[1],
                    m01 * diff_u[0] + m11 * diff_u[1],
                ];
                let mdv = [
                    m00 * diff_v[0] + m01 * diff_v[1],
                    m01 * diff_v[0] + m11 * diff_v[1],
                ];

                let area = t.area;
                let mut m_d = [[0.0f64; 2]; 3];
                for a in 0..3 {
                    let da = t.d[a];
                    m_d[a] = [m00 * da[0] + m01 * da[1], m01 * da[0] + m11 * da[1]];
                    let va = t.v[a];
                    if va != pin {
                        rhs_u[va] += area * (da[0] * mr0[0] + da[1] * mr0[1]);
                        rhs_v[va] += area * (da[0] * mr1[0] + da[1] * mr1[1]);
                        gu[va] += 2.0 * area * (da[0] * mdu[0] + da[1] * mdu[1]);
                        gv[va] += 2.0 * area * (da[0] * mdv[0] + da[1] * mdv[1]);
                    }
                }

                // Accumulate the 6 symmetric local pairs: (0,0),(0,1),(0,2),(1,1),(1,2),(2,2)
                let pairs = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
                for (idx, &(a, b)) in pairs.iter().enumerate() {
                    let slot = slots[idx];
                    if slot != NONE {
                        let k_ab = area * (m_d[a][0] * t.d[b][0] + m_d[a][1] * t.d[b][1]);
                        a_vals[slot] += k_ab;
                    }
                }
            }

            // Apply proximal regularization and exact Dirichlet pin at vertex 0.
            for i in 0..n {
                if i == pin {
                    a_vals[diag_slots[i]] = 1.0;
                    rhs_u[i] = 0.0;
                    rhs_v[i] = 0.0;
                } else {
                    a_vals[diag_slots[i]] += mu;
                    rhs_u[i] += mu * u[i];
                    rhs_v[i] += mu * v[i];
                }
            }

            // Global step: zero-alloc numeric refactorization + two backsolves.
            factor.refactorize_values(&a_vals);
            factor.solve_into(&rhs_u, &mut cand_u, &mut work);
            factor.solve_into(&rhs_v, &mut cand_v, &mut work);

            let mut grad_dot_d = 0.0;
            let mut max_step = 0.0f64;
            for i in 0..n {
                if i == pin {
                    du[i] = 0.0;
                    dv[i] = 0.0;
                } else {
                    du[i] = cand_u[i] - u[i];
                    dv[i] = cand_v[i] - v[i];
                    grad_dot_d += gu[i] * du[i] + gv[i] * dv[i];
                    max_step = max_step.max(du[i].abs()).max(dv[i].abs());
                }
            }

            if !grad_dot_d.is_finite() || grad_dot_d >= 0.0 || max_step < 1e-11 {
                break;
            }

            // Flip-preventing exact quadratic step bound + Armijo backtracking.
            let alpha_max = max_flip_free_step(&self.tris, u, v, &du, &dv);
            if alpha_max <= 1e-15 {
                break;
            }
            let mut alpha = (0.8 * alpha_max).min(1.0);
            let mut slim_energy = cur_energy;
            let mut step_ok = false;

            for _ in 0..32 {
                for i in 0..n {
                    trial_u[i] = u[i] + alpha * du[i];
                    trial_v[i] = v[i] + alpha * dv[i];
                }
                if let Some(e_new) = eval_sd_energy(&self.tris, &trial_u, &trial_v) {
                    if e_new <= cur_energy + 1e-4 * alpha * grad_dot_d || e_new < cur_energy {
                        slim_energy = e_new;
                        step_ok = true;
                        break;
                    }
                }
                alpha *= 0.5;
                if alpha < 1e-12 {
                    break;
                }
            }

            if !step_ok {
                break;
            }

            // Safeguarded Anderson Acceleration (m = cfg.anderson_m):
            // accept extrapolated iterate ONLY if flip-free AND strictly lower energy.
            let mut next_energy = slim_energy;
            let mut used_aa = false;
            if cfg.anderson_m >= 2 {
                if let Some((aa_u, aa_v)) = aa.step(u, v, &trial_u, &trial_v) {
                    if let Some(e_aa) = eval_sd_energy(&self.tris, aa_u, aa_v) {
                        if e_aa < slim_energy {
                            u.copy_from_slice(aa_u);
                            v.copy_from_slice(aa_v);
                            next_energy = e_aa;
                            anderson_accepted += 1;
                            used_aa = true;
                        }
                    } else {
                        // Extrapolation crossed the injective boundary; reset AA history.
                        aa.reset();
                    }
                }
            }
            if !used_aa {
                u.copy_from_slice(&trial_u);
                v.copy_from_slice(&trial_v);
            }

            let rel_drop = (cur_energy - next_energy) / cur_energy.max(1.0);
            cur_energy = next_energy;
            if rel_drop < cfg.rel_tol && !used_aa {
                break;
            }
        }

        let flipped = count_flipped(&self.tris, u, v);
        if flipped > 0 {
            return None;
        }
        Some(SlimStats {
            initial_energy: initial_energy / self.total_area,
            final_energy: cur_energy / self.total_area,
            iterations,
            anderson_accepted,
            flipped_triangles: flipped,
        })
    }
}

/// Compact safeguarded Anderson Acceleration (Type-II) for fixed-point maps
/// `z_{k+1} = g(z_k)` with rolling window `m`.
struct AndersonAccelerator {
    dim: usize,
    m: usize,
    // Ring buffers storing recent f_k = g(z_k) - z_k and g_k = g(z_k).
    prev_f: Vec<f64>,
    prev_g: Vec<f64>,
    has_prev: bool,
    df: Vec<Vec<f64>>,
    dg: Vec<Vec<f64>>,
    out_u: Vec<f64>,
    out_v: Vec<f64>,
}

impl AndersonAccelerator {
    fn new(dim: usize, m: usize) -> Self {
        let half = dim / 2;
        Self {
            dim,
            m,
            prev_f: vec![0.0; dim],
            prev_g: vec![0.0; dim],
            has_prev: false,
            df: Vec::with_capacity(m),
            dg: Vec::with_capacity(m),
            out_u: vec![0.0; half],
            out_v: vec![0.0; half],
        }
    }

    fn reset(&mut self) {
        self.has_prev = false;
        self.df.clear();
        self.dg.clear();
    }

    fn step(
        &mut self,
        u: &[f64],
        v: &[f64],
        gu: &[f64],
        gv: &[f64],
    ) -> Option<(&[f64], &[f64])> {
        if self.m < 2 {
            return None;
        }
        let half = self.dim / 2;
        debug_assert_eq!(u.len(), half);

        let mut f_cur = vec![0.0f64; self.dim];
        let mut g_cur = vec![0.0f64; self.dim];
        for i in 0..half {
            f_cur[i] = gu[i] - u[i];
            f_cur[half + i] = gv[i] - v[i];
            g_cur[i] = gu[i];
            g_cur[half + i] = gv[i];
        }

        if !self.has_prev {
            self.prev_f = f_cur;
            self.prev_g = g_cur;
            self.has_prev = true;
            return None;
        }

        let mut delta_f = vec![0.0f64; self.dim];
        let mut delta_g = vec![0.0f64; self.dim];
        for i in 0..self.dim {
            delta_f[i] = f_cur[i] - self.prev_f[i];
            delta_g[i] = g_cur[i] - self.prev_g[i];
        }
        self.prev_f.copy_from_slice(&f_cur);
        self.prev_g.copy_from_slice(&g_cur);

        if self.df.len() == self.m {
            self.df.remove(0);
            self.dg.remove(0);
        }
        self.df.push(delta_f);
        self.dg.push(delta_g);

        let k = self.df.len();
        if k == 0 {
            return None;
        }

        // Solve (DF^T DF + lambda I) gamma = DF^T f_cur for tiny k x k (k <= m).
        let mut gram = vec![0.0f64; k * k];
        let mut rhs = vec![0.0f64; k];
        let mut max_diag = 0.0f64;
        for a in 0..k {
            let mut r = 0.0;
            for i in 0..self.dim {
                r += self.df[a][i] * f_cur[i];
            }
            rhs[a] = r;
            for b in a..k {
                let mut dot = 0.0;
                for i in 0..self.dim {
                    dot += self.df[a][i] * self.df[b][i];
                }
                gram[a * k + b] = dot;
                gram[b * k + a] = dot;
                if a == b {
                    max_diag = max_diag.max(dot);
                }
            }
        }

        let reg = (1e-10 * max_diag).max(1e-18);
        for a in 0..k {
            gram[a * k + a] += reg;
        }

        let gamma = solve_small_dense_spd(&mut gram, &mut rhs, k)?;
        if gamma.iter().any(|x| !x.is_finite() || x.abs() > 1e4) {
            return None;
        }

        for i in 0..half {
            let mut xu = g_cur[i];
            let mut xv = g_cur[half + i];
            for j in 0..k {
                xu -= gamma[j] * self.dg[j][i];
                xv -= gamma[j] * self.dg[j][half + i];
            }
            self.out_u[i] = xu;
            self.out_v[i] = xv;
        }
        Some((&self.out_u, &self.out_v))
    }
}

/// Solve tiny `k x k` dense SPD system via Cholesky (`k <= 10`).
fn solve_small_dense_spd(a: &mut [f64], b: &mut [f64], k: usize) -> Option<Vec<f64>> {
    // In-place Cholesky L in lower triangle of `a`.
    for i in 0..k {
        for j in 0..=i {
            let mut s = a[i * k + j];
            for p in 0..j {
                s -= a[i * k + p] * a[j * k + p];
            }
            if i == j {
                if !s.is_finite() || s <= 1e-24 {
                    return None;
                }
                a[i * k + j] = s.sqrt();
            } else {
                a[i * k + j] = s / a[j * k + j];
            }
        }
    }
    // Forward solve L y = b
    for i in 0..k {
        let mut s = b[i];
        for p in 0..i {
            s -= a[i * k + p] * b[p];
        }
        b[i] = s / a[i * k + i];
    }
    // Backward solve L^T x = y
    let mut x = vec![0.0; k];
    for i in (0..k).rev() {
        let mut s = b[i];
        for p in (i + 1)..k {
            s -= a[p * k + i] * x[p];
        }
        x[i] = s / a[i * k + i];
    }
    Some(x)
}

/// Write local island coordinates `(u, v)` back to `mesh.uvs` for all faces in `isl`.
fn write_island_uvs(
    mesh: &mut Mesh,
    isl: &[usize],
    nodes: &[Vec<usize>],
    local_map: &FastHashMap<usize, usize>,
    u: &[f64],
    v: &[f64],
) {
    for &fi in isl {
        let uv: Vec<Vec2> = nodes[fi]
            .iter()
            .map(|nd| {
                let i = local_map[nd];
                Vec2::new(u[i] as f32, v[i] as f32)
            })
            .collect();
        mesh.set_face_uvs_owned(fi, uv);
    }
}

impl Mesh {
    /// Solve a single UV island with direct sparse `LDL^T` LSCM.
    pub(crate) fn solve_lscm_direct(&mut self, isl: &[usize], nodes: &[Vec<usize>]) -> bool {
        let Some(island) = IslandMesh::extract(self, isl, nodes) else {
            return false;
        };
        let Some((u, v)) = island.lscm_embed() else {
            return false;
        };
        write_island_uvs(self, isl, nodes, &island.local_map, &u, &v);
        true
    }

    /// Solve a single UV island with SLIM + Anderson Acceleration.
    ///
    /// - When `use_existing_uvs` is `true` (used by `relax_uv`), starts from the
    ///   island's current UVs (untangling foldovers via Garanzha et al. 2021 if
    ///   needed, or falling back to Tutte / LSCM).
    /// - When `use_existing_uvs` is `false` (used by `unwrap_slim` / `unwrap_seams`),
    ///   initializes via Tutte convex-boundary embedding (guaranteed bijective on
    ///   topological disks) with Direct LSCM comparison/fallback.
    pub(crate) fn solve_slim_island(
        &mut self,
        isl: &[usize],
        nodes: &[Vec<usize>],
        use_existing_uvs: bool,
        cfg: SlimConfig,
    ) -> Option<SlimStats> {
        let island = IslandMesh::extract(self, isl, nodes)?;
        let bnd_edges = island.boundary_half_edges();
        if bnd_edges.is_empty() {
            return None; // Closed surface cannot be flattened without seams.
        }

        let mut flip_v_back = false;
        let init: Option<(Vec<f64>, Vec<f64>)> = if use_existing_uvs && self.has_uvs() {
            let mut u = vec![0.0f64; island.n];
            let mut v = vec![0.0f64; island.n];
            let mut all_finite = true;
            for &fi in isl {
                for (k, &nd) in nodes[fi].iter().enumerate() {
                    let q = self.uv_corner(fi, k);
                    if !q.is_finite() {
                        all_finite = false;
                        break;
                    }
                    let idx = island.local_map[&nd];
                    u[idx] = q.x as f64;
                    v[idx] = q.y as f64;
                }
                if !all_finite {
                    break;
                }
            }
            if all_finite {
                // Check total signed area; if predominantly negative, reflect V during solve.
                let signed_sum: f64 = island
                    .tris
                    .iter()
                    .map(|t| {
                        let j = tri_jacobian(t, &u, &v);
                        t.area * (j[0][0] * j[1][1] - j[0][1] * j[1][0])
                    })
                    .sum();
                if signed_sum < 0.0 {
                    for y in &mut v {
                        *y = -*y;
                    }
                    flip_v_back = true;
                }
                let valid_or_untangled = (count_flipped(&island.tris, &u, &v) == 0
                    && eval_sd_energy(&island.tris, &u, &v).is_some())
                    || island.garanzha_untangle(&mut u, &mut v);
                if valid_or_untangled {
                    Some((u, v))
                } else {
                    flip_v_back = false;
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let (mut u, mut v) = if let Some(uv) = init {
            uv
        } else {
            // Fresh unwrap initialization: Tutte guarantees bijectivity on every
            // topological disk; when Tutte fails or has high initial distortion
            // (e.g. elongated developable strips/cylinders), also evaluate
            // flip-checked Direct LSCM and start SLIM from the better valid map.
            let tutte = island.tutte_embed();
            let tutte_energy = tutte
                .as_ref()
                .and_then(|(tu, tv)| eval_sd_energy(&island.tris, tu, tv))
                .map(|e| e / island.total_area)
                .unwrap_or(f64::INFINITY);
            let lscm = if tutte.is_none() || tutte_energy > 2.5 || bnd_edges.len() == island.n {
                island.lscm_embed()
            } else {
                None
            };

            match (tutte, lscm) {
                (Some((tu, tv)), Some((lu, lv))) => {
                    let el = eval_sd_energy(&island.tris, &lu, &lv)
                        .map(|e| e / island.total_area)
                        .unwrap_or(f64::INFINITY);
                    if el < tutte_energy {
                        (lu, lv)
                    } else {
                        (tu, tv)
                    }
                }
                (Some(uv), None) | (None, Some(uv)) => uv,
                (None, None) => return None,
            }
        };

        let stats = island.slim_optimize(&mut u, &mut v, cfg)?;

        if flip_v_back {
            for y in &mut v {
                *y = -*y;
            }
        }
        write_island_uvs(self, isl, nodes, &island.local_map, &u, &v);
        Some(stats)
    }

    /// Bijective SLIM UV unwrap minimizing Symmetric Dirichlet distortion,
    /// followed by Skyline + Rotating Calipers packing into `[0, 1]^2`.
    ///
    /// Returns `true` if `faces` was non-empty and every island converged with
    /// SLIM (zero fallbacks and zero flipped triangles). Islands that are closed
    /// or degenerate fall back gracefully to per-face planar UVs and are still
    /// packed cleanly into `[0, 1]^2`.
    pub fn unwrap_slim(&mut self, faces: Option<&[usize]>, margin: f32) -> bool {
        let (islands, nodes) = self.uv_topology(faces, true);
        if islands.is_empty() {
            return false;
        }
        let cfg = SlimConfig::default();
        let mut packed = Vec::with_capacity(islands.len());
        let mut fallbacks = 0usize;

        for isl in islands {
            if self.solve_slim_island(&isl, &nodes, false, cfg).is_some() {
                packed.push(isl);
            } else {
                fallbacks += 1;
                for fi in isl {
                    let uv = self.planar_face_uv(&self.faces[fi]);
                    self.set_face_uvs_owned(fi, uv);
                    packed.push(vec![fi]);
                }
            }
        }
        pack::pack_mesh_islands(self, &packed, margin);
        fallbacks == 0
    }

    /// Conformal UV unwrap using Direct Sparse `LDL^T` LSCM + Skyline packing.
    /// Returns the number of islands that required per-face planar fallback.
    pub fn unwrap_conformal(&mut self, faces: Option<&[usize]>, margin: f32) -> usize {
        let (islands, nodes) = self.uv_topology(faces, true);
        let mut packed = Vec::with_capacity(islands.len());
        let mut fallbacks = 0usize;

        for isl in islands {
            if self.solve_lscm_direct(&isl, &nodes) {
                packed.push(isl);
            } else {
                fallbacks += 1;
                for fi in isl {
                    let uv = self.planar_face_uv(&self.faces[fi]);
                    self.set_face_uvs_owned(fi, uv);
                    packed.push(vec![fi]);
                }
            }
        }
        pack::pack_mesh_islands(self, &packed, margin);
        fallbacks
    }

    /// Scale-invariant, area-weighted Symmetric Dirichlet distortion energy over
    /// `faces` (`None` = all faces).
    ///
    /// Minimum possible value is `2.0` (exact global similarity / zero angle &
    /// area distortion). Returns `f64::INFINITY` if UVs are missing, non-finite,
    /// or any triangle is flipped or collapsed (`det(J_t) <= 0`).
    pub fn symmetric_dirichlet_energy(&self, faces: Option<&[usize]>) -> f64 {
        if !self.has_uvs() {
            return f64::INFINITY;
        }
        let list = self.target_faces(faces);
        if list.is_empty() {
            return 2.0;
        }

        let mut p_sum = 0.0f64;
        let mut q_sum = 0.0f64;
        let mut total_area = 0.0f64;
        let mut flipped = false;

        for fi in list {
            let f = &self.faces[fi];
            if f.len() < 3 {
                continue;
            }
            self.for_each_face_tri(f, |[i0, i1, i2]| {
                if flipped {
                    return;
                }
                let p0 = self.verts[f[i0] as usize];
                let p1 = self.verts[f[i1] as usize];
                let p2 = self.verts[f[i2] as usize];
                let e1 = [
                    (p1.x - p0.x) as f64,
                    (p1.y - p0.y) as f64,
                    (p1.z - p0.z) as f64,
                ];
                let e2 = [
                    (p2.x - p0.x) as f64,
                    (p2.y - p0.y) as f64,
                    (p2.z - p0.z) as f64,
                ];
                let cx = e1[1] * e2[2] - e1[2] * e2[1];
                let cy = e1[2] * e2[0] - e1[0] * e2[2];
                let cz = e1[0] * e2[1] - e1[1] * e2[0];
                let double_area = (cx * cx + cy * cy + cz * cz).sqrt();
                if double_area < 1e-12 {
                    return;
                }
                let l1 = (e1[0] * e1[0] + e1[1] * e1[1] + e1[2] * e1[2]).sqrt();
                if l1 < 1e-12 {
                    return;
                }
                let inv_l1 = 1.0 / l1;
                let x2 = (e2[0] * e1[0] + e2[1] * e1[1] + e2[2] * e1[2]) * inv_l1;
                let y2 = double_area * inv_l1;
                let inv_y2 = 1.0 / y2;

                let u0 = self.uv_corner(fi, i0);
                let u1 = self.uv_corner(fi, i1);
                let u2 = self.uv_corner(fi, i2);
                if !u0.is_finite() || !u1.is_finite() || !u2.is_finite() {
                    flipped = true;
                    return;
                }

                let du1 = [(u1.x - u0.x) as f64, (u1.y - u0.y) as f64];
                let du2 = [(u2.x - u0.x) as f64, (u2.y - u0.y) as f64];

                // J = [du1, du2] * [[1/L1, -x2/(L1*y2)], [0, 1/y2]]
                let j00 = du1[0] * inv_l1;
                let j01 = (-x2 * du1[0] * inv_l1 + du2[0]) * inv_y2;
                let j10 = du1[1] * inv_l1;
                let j11 = (-x2 * du1[1] * inv_l1 + du2[1]) * inv_y2;

                let det = j00 * j11 - j01 * j10;
                if !det.is_finite() || det <= 1e-18 {
                    flipped = true;
                    return;
                }
                let frob2 = j00 * j00 + j01 * j01 + j10 * j10 + j11 * j11;
                let area = 0.5 * double_area;
                p_sum += area * frob2;
                q_sum += area * (frob2 / (det * det));
                total_area += area;
            });
            if flipped {
                return f64::INFINITY;
            }
        }

        if total_area <= 1e-12 {
            2.0
        } else {
            (p_sum * q_sum).sqrt() / total_area
        }
    }

    /// Count triangles in `faces` (`None` = all faces) whose 2D UV signed area
    /// is non-positive (`<= 0.0`) or non-finite.
    pub fn flipped_uv_triangles(&self, faces: Option<&[usize]>) -> usize {
        if !self.has_uvs() {
            return self.tri_count();
        }
        let list = self.target_faces(faces);
        let mut flipped = 0usize;
        for fi in list {
            let f = &self.faces[fi];
            if f.len() < 3 {
                continue;
            }
            self.for_each_face_tri(f, |[i0, i1, i2]| {
                let u0 = self.uv_corner(fi, i0);
                let u1 = self.uv_corner(fi, i1);
                let u2 = self.uv_corner(fi, i2);
                if !u0.is_finite() || !u1.is_finite() || !u2.is_finite() {
                    flipped += 1;
                    return;
                }
                let det = ((u1.x - u0.x) as f64) * ((u2.y - u0.y) as f64)
                    - ((u1.y - u0.y) as f64) * ((u2.x - u0.x) as f64);
                if !det.is_finite() || det <= 0.0 {
                    flipped += 1;
                }
            });
        }
        flipped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;
    use std::f32::consts::{PI, TAU as TAU_F32};

    /// Build a curved open hemisphere (topological disk with strong Gaussian curvature).
    fn hemisphere_mesh(rings: usize, segs: usize) -> Mesh {
        let mut verts = Vec::new();
        let mut faces = Vec::new();
        // Pole vertex 0
        verts.push(Vec3::new(0.0, 0.0, 1.0));
        for r in 1..=rings {
            let phi = (r as f32 / rings as f32) * (0.48 * PI);
            let z = phi.cos();
            let rad = phi.sin();
            for s in 0..segs {
                let th = (s as f32 / segs as f32) * TAU_F32;
                verts.push(Vec3::new(rad * th.cos(), rad * th.sin(), z));
            }
        }
        // Cap triangles around pole
        for s in 0..segs {
            let s1 = (s + 1) % segs;
            faces.push(vec![0, (1 + s) as u32, (1 + s1) as u32]);
        }
        // Quad rings
        for r in 1..rings {
            let row0 = 1 + (r - 1) * segs;
            let row1 = 1 + r * segs;
            for s in 0..segs {
                let s1 = (s + 1) % segs;
                faces.push(vec![
                    (row0 + s) as u32,
                    (row1 + s) as u32,
                    (row1 + s1) as u32,
                    (row0 + s1) as u32,
                ]);
            }
        }
        Mesh::new(verts, faces)
    }

    /// Build an organic bumpy dome (non-uniform height & radial distortion).
    fn organic_dome_mesh(n: usize) -> Mesh {
        let mut verts = Vec::with_capacity((n + 1) * (n + 1));
        let mut faces = Vec::with_capacity(n * n);
        for iy in 0..=n {
            for ix in 0..=n {
                let u = (ix as f32 / n as f32) * 2.0 - 1.0;
                let v = (iy as f32 / n as f32) * 2.0 - 1.0;
                let r2 = u * u + v * v;
                let z = 1.6 * (-1.3 * r2).exp() + 0.25 * (3.0 * u).sin() * (2.5 * v).cos();
                verts.push(Vec3::new(u * 1.4, v * 1.1, z));
            }
        }
        for iy in 0..n {
            for ix in 0..n {
                let i0 = (iy * (n + 1) + ix) as u32;
                let i1 = i0 + 1;
                let i2 = i0 + (n + 1) as u32 + 1;
                let i3 = i0 + (n + 1) as u32;
                faces.push(vec![i0, i1, i2, i3]);
            }
        }
        Mesh::new(verts, faces)
    }

    /// Build a multi-ring slit open cylinder (curved developable surface with interior vertices).
    fn multi_ring_slit_cylinder(segs: u32, rings: u32) -> Mesh {
        let mut m = Mesh::default();
        for r in 0..=rings {
            let z = 3.0 * (r as f32 / rings as f32);
            for s in 0..segs {
                let t = s as f32 * TAU_F32 / segs as f32;
                m.verts.push(Vec3::new(t.cos(), t.sin(), z));
            }
        }
        for r in 0..rings {
            for s in 0..segs {
                let s1 = (s + 1) % segs;
                let a = r * segs + s;
                let b = r * segs + s1;
                let c = (r + 1) * segs + s1;
                let d = (r + 1) * segs + s;
                m.faces.push(vec![a, b, c, d]);
            }
            // Longitudinal slit seam along s = 0
            let v0 = r * segs;
            let v1 = (r + 1) * segs;
            m.seams.insert((v0.min(v1), v0.max(v1)));
        }
        m
    }

    /// Build a strongly distorted/warped quad patch.
    fn distorted_quad_mesh(n: usize) -> Mesh {
        let mut verts = Vec::with_capacity((n + 1) * (n + 1));
        let mut faces = Vec::with_capacity(n * n);
        for iy in 0..=n {
            for ix in 0..=n {
                let s = ix as f32 / n as f32;
                let t = iy as f32 / n as f32;
                // Strong non-linear pinching + saddle curvature
                let x = s * s * 3.0 + 0.4 * (t * PI).sin();
                let y = t.sqrt() * 2.5 + 0.3 * (s * PI).sin();
                let z = 0.9 * (s - 0.5) * (t - 0.5) * 4.0 + 0.5 * ((s * 2.0 * PI).sin());
                verts.push(Vec3::new(x, y, z));
            }
        }
        for iy in 0..n {
            for ix in 0..n {
                let i0 = (iy * (n + 1) + ix) as u32;
                let i1 = i0 + 1;
                let i2 = i0 + (n + 1) as u32 + 1;
                let i3 = i0 + (n + 1) as u32;
                faces.push(vec![i0, i1, i2, i3]);
            }
        }
        Mesh::new(verts, faces)
    }

    #[test]
    fn analytic_2x2_svd_reconstructs_matrix_and_polar_factor() {
        let cases = [
            [[2.5, 0.7], [-0.4, 1.3]],
            [[0.01, 3.0], [-0.002, 0.5]],
            [[1.0, 0.0], [0.0, 1.0]],
            [[3.0, -4.0], [4.0, 3.0]],
            [[1e3, 1.0], [0.0, 1e-3]],
        ];
        for j in cases {
            let (s1, s2, r_polar, cp, sp) = svd_2x2(j);
            let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
            assert!(s1 >= s2.abs() - 1e-12);
            assert!((s1 * s2 - det).abs() < 1e-9 * det.abs().max(1.0));
            // Check R is orthogonal with det +1
            let det_r = r_polar[0][0] * r_polar[1][1] - r_polar[0][1] * r_polar[1][0];
            assert!((det_r - 1.0).abs() < 1e-12);
            // Reconstruct J = R * V * Sigma * V^T
            let v = [[cp, -sp], [sp, cp]];
            // M = V * diag(s1, s2) * V^T
            let m00 = s1 * v[0][0] * v[0][0] + s2 * v[0][1] * v[0][1];
            let m01 = s1 * v[0][0] * v[1][0] + s2 * v[0][1] * v[1][1];
            let m11 = s1 * v[1][0] * v[1][0] + s2 * v[1][1] * v[1][1];
            let rec = [
                [
                    r_polar[0][0] * m00 + r_polar[0][1] * m01,
                    r_polar[0][0] * m01 + r_polar[0][1] * m11,
                ],
                [
                    r_polar[1][0] * m00 + r_polar[1][1] * m01,
                    r_polar[1][0] * m01 + r_polar[1][1] * m11,
                ],
            ];
            for r in 0..2 {
                for c in 0..2 {
                    assert!(
                        (rec[r][c] - j[r][c]).abs() < 1e-9,
                        "SVD reconstruction mismatch for {j:?}: got {rec:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn slim_bijective_and_beats_tutte_and_lscm_on_curved_meshes() {
        let meshes = [
            ("hemisphere", hemisphere_mesh(10, 24)),
            ("organic_dome", organic_dome_mesh(14)),
            ("distorted_quad", distorted_quad_mesh(12)),
        ];

        for (name, base) in meshes {
            // 1. Tutte baseline energy
            let (islands, nodes) = base.uv_topology(None, true);
            assert_eq!(islands.len(), 1, "{name} should be a single island");
            let island = IslandMesh::extract(&base, &islands[0], &nodes).unwrap();
            let (tu, tv) = island.tutte_embed().expect("Tutte must succeed on disk");
            assert_eq!(count_flipped(&island.tris, &tu, &tv), 0);
            let e_tutte = eval_sd_energy(&island.tris, &tu, &tv).unwrap() / island.total_area;

            // 2. Direct LSCM baseline energy
            let mut m_lscm = base.clone();
            assert_eq!(m_lscm.unwrap_conformal(None, 0.02), 0, "{name} LSCM failed");
            let e_lscm = m_lscm.symmetric_dirichlet_energy(None);

            // 3. SLIM unwrap
            let mut m_slim = base.clone();
            assert!(m_slim.unwrap_slim(None, 0.02), "{name} SLIM should succeed");
            assert!(m_slim.has_uvs());
            assert_eq!(
                m_slim.flipped_uv_triangles(None),
                0,
                "{name}: SLIM must have 0 flipped triangles"
            );
            for uv in m_slim.uvs.iter().flatten() {
                assert!(
                    uv.is_finite()
                        && uv.x >= 0.0199
                        && uv.x <= 0.9801
                        && uv.y >= 0.0199
                        && uv.y <= 0.9801,
                    "{name}: UV out of [0.02, 0.98]: {uv:?}"
                );
            }
            let e_slim = m_slim.symmetric_dirichlet_energy(None);
            assert!(
                e_slim < e_tutte,
                "{name}: SLIM ({e_slim:.6}) must beat Tutte ({e_tutte:.6})"
            );
            assert!(
                e_slim < e_lscm,
                "{name}: SLIM ({e_slim:.6}) must beat LSCM ({e_lscm:.6})"
            );
            assert!(
                e_slim >= 2.0 - 1e-6,
                "{name}: Symmetric Dirichlet energy must be >= 2.0, got {e_slim}"
            );
        }
    }

    #[test]
    fn slim_on_open_slit_cylinder_is_near_isometric_and_flip_free() {
        let mut m = multi_ring_slit_cylinder(20, 6);
        assert!(m.unwrap_slim(None, 0.02));
        assert_eq!(m.flipped_uv_triangles(None), 0);
        let e_sd = m.symmetric_dirichlet_energy(None);
        assert!(
            (e_sd - 2.0).abs() < 1e-3,
            "developable cylinder should converge to isometric E_SD ~ 2.0, got {e_sd:.6}"
        );
        for uv in m.uvs.iter().flatten() {
            assert!(
                uv.is_finite() && uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0,
                "cylinder UV out of [0,1]: {uv:?}"
            );
        }
    }

    #[test]
    fn anderson_acceleration_is_safeguarded_and_accelerates_convergence() {
        let base = hemisphere_mesh(10, 24);
        let (islands, nodes) = base.uv_topology(None, true);
        let island = IslandMesh::extract(&base, &islands[0], &nodes).unwrap();
        let (tu, tv) = island.tutte_embed().unwrap();

        let (mut u_plain, mut v_plain) = (tu.clone(), tv.clone());
        let stats_plain = island
            .slim_optimize(
                &mut u_plain,
                &mut v_plain,
                SlimConfig {
                    max_iters: 12,
                    anderson_m: 0,
                    ..SlimConfig::default()
                },
            )
            .unwrap();

        let (mut u_aa, mut v_aa) = (tu, tv);
        let stats_aa = island
            .slim_optimize(
                &mut u_aa,
                &mut v_aa,
                SlimConfig {
                    max_iters: 12,
                    anderson_m: 5,
                    ..SlimConfig::default()
                },
            )
            .unwrap();

        assert_eq!(stats_plain.flipped_triangles, 0);
        assert_eq!(stats_aa.flipped_triangles, 0);
        assert!(
            stats_aa.anderson_accepted > 0,
            "Anderson Acceleration should accept at least one safeguarded step"
        );
        assert!(
            stats_aa.final_energy <= stats_plain.final_energy + 1e-6,
            "AA energy ({}) should be <= plain SLIM energy ({})",
            stats_aa.final_energy,
            stats_plain.final_energy
        );
    }

    #[test]
    fn concave_ngon_and_multi_island_slim_unwrap() {
        // Concave L-shaped 6-gon face (would fold under naive 0..k..k+1 fan triangulation)
        let mut l_mesh = Mesh::new(
            vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(3.0, 0.0, 0.0),
                Vec3::new(3.0, 1.0, 0.0),
                Vec3::new(1.0, 1.0, 0.0),
                Vec3::new(1.0, 3.0, 0.0),
                Vec3::new(0.0, 3.0, 0.0),
            ],
            vec![vec![0, 1, 2, 3, 4, 5]],
        );
        assert!(l_mesh.unwrap_slim(None, 0.02));
        assert_eq!(l_mesh.flipped_uv_triangles(None), 0);
        assert!((l_mesh.symmetric_dirichlet_energy(None) - 2.0).abs() < 1e-4);

        // Multi-island curved mesh: hemisphere + organic dome + slit cylinder combined.
        let mut combined = hemisphere_mesh(6, 16);
        let mut dome = organic_dome_mesh(8);
        for p in &mut dome.verts {
            *p += Vec3::new(5.0, 0.0, 0.0);
        }
        combined.append(&dome);
        assert!(combined.unwrap_slim(None, 0.015));
        assert_eq!(combined.flipped_uv_triangles(None), 0);
        for uv in combined.uvs.iter().flatten() {
            assert!(
                uv.is_finite()
                    && uv.x >= 0.0149
                    && uv.x <= 0.9851
                    && uv.y >= 0.0149
                    && uv.y <= 0.9851,
                "multi-island UV out of range: {uv:?}"
            );
        }
    }

    #[test]
    fn relax_uv_untangles_inverted_uvs_and_reduces_distortion() {
        let mut m = organic_dome_mesh(8);
        m.unwrap_planar(None, 2);
        let (islands, nodes) = m.uv_topology(None, false);
        assert_eq!(islands.len(), 1);
        // Shift an interior node across its neighbor ring to create genuine foldovers.
        let target_node = nodes[3 * 8 + 3][0];
        for (fi, f_nodes) in nodes.iter().enumerate() {
            for (k, &nd) in f_nodes.iter().enumerate() {
                if nd == target_node {
                    m.uvs[fi][k] += Vec2::new(0.45, 0.45);
                }
            }
        }
        assert!(
            m.flipped_uv_triangles(None) > 0,
            "test setup must introduce flipped UV triangles"
        );
        assert_eq!(m.relax_uv(None), 0);
        assert_eq!(
            m.flipped_uv_triangles(None),
            0,
            "relax_uv must eliminate all flipped triangles"
        );
        let e_after = m.symmetric_dirichlet_energy(None);
        assert!(e_after < 2.25, "relaxed dome energy should be low: {e_after}");
    }
}
