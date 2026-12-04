//! Mesh decimation / polygon reduction using Probabilistic Quadric Error Metrics
//! (Trettner & Kobbelt 2020) and Hoppe (1999) O(m) wedge appearance quadrics.
//!
//! Features:
//! - Area-weighted `ProbQuadric` optimal 3D placement via exact 3x3 Cholesky solve.
//! - Perpendicular feature penalty planes for open boundaries, UV seams, `sharp_edges`,
//!   and `face_materials` borders (allowing smooth simplification along contours and
//!   creases instead of hard-locking vertices).
//! - Per-wedge `WedgeQuadric` Schur-complement optimization for continuous UVs and
//!   RGBA vertex colors without cross-seam or cross-material bleeding.
//! - Exact manifold-with-boundary link condition, 3D normal-flip guard, and 2D UV
//!   winding foldover guard.
//! - Full preservation of `uvs`, `vcolors`, `face_materials`, `seams`, `sharp_edges`,
//!   `smooth`, `sculpt_mask`, and `vertex_groups`.

use crate::mesh::{ekey, fast_map_with_capacity, fast_set_with_capacity, FastHashMap, FastHashSet, Mesh};
use crate::mesh_ops::VertexGroup;
use crate::prob_quadric::{AttrWeights, ProbQuadric, WedgeQuadric};
use glam::{DVec2, DVec3, Vec2};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

const FEAT_BOUNDARY: u8 = 1 << 0;
const FEAT_MAT_BORDER: u8 = 1 << 1;
const FEAT_UV_SEAM: u8 = 1 << 2;
const FEAT_SHARP: u8 = 1 << 3;

const UV_SEAM_EPS_SQ: f32 = 1e-10;

/// Tunable parameters for probabilistic QEM decimation.
#[derive(Clone, Copy, Debug)]
pub struct DecimateConfig {
    /// Normal standard deviation $\sigma_n$ for Trettner & Kobbelt probabilistic quadrics.
    pub sigma_n: f64,
    /// Perpendicular penalty plane multiplier for open boundary edges.
    pub boundary_weight: f64,
    /// Perpendicular penalty plane multiplier for material-border edges.
    pub material_weight: f64,
    /// Perpendicular penalty plane multiplier for UV seam edges.
    pub seam_weight: f64,
    /// Perpendicular penalty plane multiplier for explicit `sharp_edges`.
    pub sharp_weight: f64,
    /// Relative weights of UV and vertex-color error in [`WedgeQuadric`].
    pub attr_weights: AttrWeights,
    /// Maximum allowed distance of $v^*$ from an edge's midpoint, in multiples of edge length.
    pub max_radius_scale: f64,
}

impl Default for DecimateConfig {
    fn default() -> Self {
        Self {
            sigma_n: 1e-3,
            boundary_weight: 25.0,
            material_weight: 20.0,
            seam_weight: 10.0,
            sharp_weight: 10.0,
            attr_weights: AttrWeights::default(),
            max_radius_scale: 2.0,
        }
    }
}

#[derive(Clone, Copy)]
struct EdgeInc {
    count: u32,
    f0: u32,
    f1: u32,
}

#[derive(Clone, Copy, Debug)]
struct WedgeState {
    quadric: WedgeQuadric,
    uv: Vec2,
    face_count: u32,
}

#[derive(Clone, Copy, PartialEq)]
struct EdgeCandidate {
    cost: f64,
    keep: u32,
    drop: u32,
    target_pos: DVec3,
    generation: [u32; 2],
    half_edge_snap: bool,
}

impl Eq for EdgeCandidate {}

impl PartialOrd for EdgeCandidate {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for EdgeCandidate {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // Min-heap: lower cost pops first.
        other
            .cost
            .total_cmp(&self.cost)
            .then_with(|| self.keep.cmp(&other.keep))
            .then_with(|| self.drop.cmp(&other.drop))
            .then_with(|| self.generation.cmp(&other.generation))
    }
}

struct EvalScratch {
    nu: Vec<u32>,
    nv: Vec<u32>,
    nb: Vec<u32>,
    /// Reusable small table `(other_vert, f0, f1, count)` for local feature detection.
    local_edges: Vec<(u32, u32, u32, u8)>,
    /// Reusable small map `(wedge_id, candidate_uv)` during candidate evaluation.
    cand_uvs: Vec<(u32, Vec2)>,
}

impl EvalScratch {
    fn new() -> Self {
        Self {
            nu: Vec::with_capacity(32),
            nv: Vec::with_capacity(32),
            nb: Vec::with_capacity(32),
            local_edges: Vec::with_capacity(32),
            cand_uvs: Vec::with_capacity(16),
        }
    }
}

/// Core mutable state of an active decimation pass.
struct Decimator<'a> {
    cfg: &'a DecimateConfig,
    has_uvs: bool,
    has_vcolors: bool,
    has_fm: bool,
    has_attrs: bool,
    verts_norm: Vec<DVec3>,
    vert_moved: Vec<bool>,
    tris: Vec<[u32; 3]>,
    tri_mats: Vec<u16>,
    deleted_tris: Vec<bool>,
    vert_faces: Vec<Vec<u32>>,
    hard_locked: Vec<bool>,
    vert_feat: Vec<u8>,
    vert_gen: Vec<u32>,
    /// Pure geometry quadrics used only when `!has_attrs`.
    geo_q: Vec<ProbQuadric>,
    /// Perpendicular feature penalty planes per vertex (never duplicated across wedges).
    penalty_q: Vec<ProbQuadric>,
    /// Per-wedge appearance + geometric quadrics (used when `has_attrs`).
    wedges: Vec<WedgeState>,
    vert_wedges: Vec<Vec<u32>>,
    tri_wedges: Vec<[u32; 3]>,
    vert_colors: Vec<[f32; 4]>,
    sculpt_mask: Vec<f32>,
    group_weights: Vec<FastHashMap<u32, f32>>,
    explicit_seams: FastHashSet<(u32, u32)>,
    /// True multi-face UV chart boundaries (excludes shattered 1-tri-per-island atlases).
    implicit_uv_seams: FastHashSet<(u32, u32)>,
    sharp_edges: FastHashSet<(u32, u32)>,
}

#[inline]
fn remove_face(list: &mut Vec<u32>, fi: u32) {
    if let Some(pos) = list.iter().position(|&x| x == fi) {
        list.swap_remove(pos);
    }
}

#[inline]
fn corner_of(t: [u32; 3], v: u32) -> usize {
    if t[0] == v {
        0
    } else if t[1] == v {
        1
    } else {
        2
    }
}

#[inline]
fn uv_signed_area2(a: Vec2, b: Vec2, c: Vec2) -> f64 {
    let abx = (b.x - a.x) as f64;
    let aby = (b.y - a.y) as f64;
    let acx = (c.x - a.x) as f64;
    let acy = (c.y - a.y) as f64;
    abx * acy - aby * acx
}

#[inline]
fn tri_normal_norm(verts: &[DVec3], t: [u32; 3]) -> DVec3 {
    let v0 = verts[t[0] as usize];
    let v1 = verts[t[1] as usize];
    let v2 = verts[t[2] as usize];
    let n = (v1 - v0).cross(v2 - v0);
    let len_sq = n.length_squared();
    if len_sq > 1e-30 {
        n / len_sq.sqrt()
    } else {
        DVec3::ZERO
    }
}

#[inline]
fn lookup_cand_uv(cand_uvs: &[(u32, Vec2)], wid: u32, wedges: &[WedgeState]) -> Vec2 {
    for &(id, uv) in cand_uvs {
        if id == wid {
            return uv;
        }
    }
    wedges[wid as usize].uv
}

impl<'a> Decimator<'a> {
    /// Recompute the feature bitmask (`BOUNDARY | MAT_BORDER | UV_SEAM | SHARP`) for `v`
    /// directly from its live incident faces and wedges.
    fn recompute_vert_feat(&mut self, v: u32, scratch: &mut EvalScratch) {
        let vi = v as usize;
        let faces = &self.vert_faces[vi];
        if faces.is_empty() {
            self.vert_feat[vi] = 0;
            return;
        }

        scratch.local_edges.clear();
        for &fi in faces {
            let t = self.tris[fi as usize];
            for &w in &t {
                if w == v {
                    continue;
                }
                if let Some(entry) = scratch.local_edges.iter_mut().find(|e| e.0 == w) {
                    if entry.3 == 1 {
                        entry.2 = fi;
                    }
                    entry.3 = entry.3.saturating_add(1);
                } else {
                    scratch.local_edges.push((w, fi, u32::MAX, 1));
                }
            }
        }

        let mut feat = 0u8;
        // A vertex is on a UV seam if it touches an explicit or multi-face chart seam,
        // or if it carries multiple UV wedges of which at least one belongs to a multi-face chart
        // (excluding shattered 1-tri-per-island atlases like `unwrap_smart`).
        if self.has_uvs
            && self.vert_wedges[vi].len() > 1
            && self.vert_wedges[vi]
                .iter()
                .any(|&wid| self.wedges[wid as usize].face_count > 1)
        {
            feat |= FEAT_UV_SEAM;
        }
        for &(w, f0, f1, count) in &scratch.local_edges {
            if count == 1 {
                feat |= FEAT_BOUNDARY;
            } else if count == 2 && self.has_fm && self.tri_mats[f0 as usize] != self.tri_mats[f1 as usize] {
                feat |= FEAT_MAT_BORDER;
            }
            let e = ekey(v, w);
            if (!self.explicit_seams.is_empty() && self.explicit_seams.contains(&e))
                || (!self.implicit_uv_seams.is_empty() && self.implicit_uv_seams.contains(&e))
            {
                feat |= FEAT_UV_SEAM;
            }
            if !self.sharp_edges.is_empty() && self.sharp_edges.contains(&e) {
                feat |= FEAT_SHARP;
            }
        }
        self.vert_feat[vi] = feat;
    }

    /// Evaluate whether collapsing edge `(u_in, v_in)` is topologically, geometrically,
    /// and parametrically valid, and compute its optimal placement and quadric cost.
    fn evaluate_edge(&self, u_in: u32, v_in: u32, scratch: &mut EvalScratch) -> Option<EdgeCandidate> {
        let ui_in = u_in as usize;
        let vi_in = v_in as usize;
        if u_in == v_in
            || self.hard_locked[ui_in]
            || self.hard_locked[vi_in]
            || self.vert_faces[ui_in].is_empty()
            || self.vert_faces[vi_in].is_empty()
        {
            return None;
        }

        // 1. Collect 1-ring of u_in and shared triangles incident to (u_in, v_in).
        scratch.nu.clear();
        let mut shared = [u32::MAX; 2];
        let mut shared_count = 0usize;
        for &fi in &self.vert_faces[ui_in] {
            let t = self.tris[fi as usize];
            let mut has_v = false;
            for w in t {
                if w == v_in {
                    has_v = true;
                }
                if w != u_in {
                    scratch.nu.push(w);
                }
            }
            if has_v {
                if shared_count >= 2 {
                    return None; // Non-manifold edge (>2 incident faces)
                }
                shared[shared_count] = fi;
                shared_count += 1;
            }
        }
        if shared_count == 0 {
            return None;
        }
        scratch.nu.sort_unstable();
        scratch.nu.dedup();

        // 2. Collect 1-ring of v_in.
        scratch.nv.clear();
        for &fi in &self.vert_faces[vi_in] {
            for w in self.tris[fi as usize] {
                if w != v_in {
                    scratch.nv.push(w);
                }
            }
        }
        scratch.nv.sort_unstable();
        scratch.nv.dedup();

        // Do not collapse a closed tetrahedron or an isolated single triangle.
        if (shared_count == 2 && scratch.nu.len() <= 3 && scratch.nv.len() <= 3)
            || (shared_count == 1 && scratch.nu.len() <= 2 && scratch.nv.len() <= 2)
        {
            return None;
        }

        // Exact manifold-with-boundary link condition: |N(u) ∩ N(v)| == shared_count.
        let (mut i, mut j, mut common) = (0usize, 0usize, 0usize);
        while i < scratch.nu.len() && j < scratch.nv.len() {
            match scratch.nu[i].cmp(&scratch.nv[j]) {
                std::cmp::Ordering::Equal => {
                    common += 1;
                    if common > shared_count {
                        return None;
                    }
                    i += 1;
                    j += 1;
                }
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
            }
        }
        if common != shared_count {
            return None;
        }

        // 3. Classify edge feature flags and enforce feature-topology rules.
        let e = ekey(u_in, v_in);
        let mut edge_feat = 0u8;
        if shared_count == 1 {
            edge_feat |= FEAT_BOUNDARY;
        } else if self.has_fm
            && self.tri_mats[shared[0] as usize] != self.tri_mats[shared[1] as usize]
        {
            edge_feat |= FEAT_MAT_BORDER;
        }
        if (!self.explicit_seams.is_empty() && self.explicit_seams.contains(&e))
            || (!self.implicit_uv_seams.is_empty() && self.implicit_uv_seams.contains(&e))
        {
            edge_feat |= FEAT_UV_SEAM;
        }
        if !self.sharp_edges.is_empty() && self.sharp_edges.contains(&e) {
            edge_feat |= FEAT_SHARP;
        }

        let fu_in = self.vert_feat[ui_in];
        let fv_in = self.vert_feat[vi_in];
        // Never pinch across a boundary, material border, UV seam, or sharp crease.
        if ((fu_in & fv_in) & !edge_feat) != 0 {
            return None;
        }

        // Determine collapse direction (`drop` collapses into `keep`) and whether
        // the collapse must snap onto `keep` (interior -> feature half-edge rule).
        let (u, v, half_edge_snap) = if fu_in == fv_in {
            if self.has_attrs && self.vert_wedges[vi_in].len() > self.vert_wedges[ui_in].len() {
                (v_in, u_in, false)
            } else {
                (u_in, v_in, false)
            }
        } else if (fv_in & !fu_in) == 0 {
            (u_in, v_in, true)
        } else if (fu_in & !fv_in) == 0 {
            (v_in, u_in, true)
        } else {
            return None;
        };

        let ui = u as usize;
        let vi = v as usize;

        // 4. Pair wedges across shared triangles and assemble the combined 3x3 ProbQuadric.
        let mut pairs = [(u32::MAX, u32::MAX); 2];
        let mut pair_count = 0usize;
        let mut merged_wq = [WedgeQuadric::ZERO; 2];

        let combined_q = if !self.has_attrs {
            self.geo_q[ui]
                .add(&self.geo_q[vi])
                .add(&self.penalty_q[ui])
                .add(&self.penalty_q[vi])
        } else {
            for &fi in &shared[..shared_count] {
                let f = fi as usize;
                let t = self.tris[f];
                let wu = self.tri_wedges[f][corner_of(t, u)];
                let wv = self.tri_wedges[f][corner_of(t, v)];
                if pair_count == 1 && pairs[0] == (wu, wv) {
                    continue;
                }
                pairs[pair_count] = (wu, wv);
                pair_count += 1;
            }

            // Reject if one wedge would have to merge with two distinct wedges across a seam/pole.
            if pair_count == 2 && (pairs[0].0 == pairs[1].0 || pairs[0].1 == pairs[1].1) {
                return None;
            }

            // On a strict half-edge snap into a feature vertex, `drop` must not carry
            // extra surviving seam/material wedges not paired across `(u, v)`.
            if half_edge_snap {
                for &wv in &self.vert_wedges[vi] {
                    let is_paired = pairs[..pair_count].iter().any(|&(_, b)| b == wv);
                    if !is_paired && self.wedges[wv as usize].face_count > 0 {
                        return None;
                    }
                }
            }

            let mut cq = self.penalty_q[ui].add(&self.penalty_q[vi]);
            for p in 0..pair_count {
                let (wu, wv) = pairs[p];
                merged_wq[p] = self.wedges[wu as usize]
                    .quadric
                    .add(&self.wedges[wv as usize].quadric);
                cq.add_assign(&merged_wq[p].effective_quadric());
            }
            for &wu in &self.vert_wedges[ui] {
                if !pairs[..pair_count].iter().any(|&(a, _)| a == wu) {
                    cq.add_assign(&self.wedges[wu as usize].quadric.effective_quadric());
                }
            }
            for &wv in &self.vert_wedges[vi] {
                if !pairs[..pair_count].iter().any(|&(_, b)| b == wv) {
                    cq.add_assign(&self.wedges[wv as usize].quadric.effective_quadric());
                }
            }
            cq
        };

        // 5. Build ordered candidate positions to verify against 3D & 2D flip guards.
        let pu = self.verts_norm[ui];
        let pv = self.verts_norm[vi];
        let mut cands = [DVec3::ZERO; 4];
        let mut cand_count;
        if half_edge_snap {
            cands[0] = pu;
            cand_count = 1;
        } else {
            let v_opt = combined_q.minimizer_clamped(pu, pv, self.cfg.max_radius_scale);
            cands[0] = v_opt;
            cand_count = 1;

            // Ordered segment/endpoint fallbacks in case `v_opt` triggers a local flip guard.
            let seg = combined_q.minimizer_on_segment(pu, pv);
            let mut fallbacks = [
                (combined_q.eval(seg), seg),
                (combined_q.eval(pu), pu),
                (combined_q.eval(pv), pv),
            ];
            fallbacks.sort_by(|a, b| a.0.total_cmp(&b.0));
            for &(_, pos) in &fallbacks {
                if cands[..cand_count]
                    .iter()
                    .all(|&prev| (prev - pos).length_squared() > 1e-20)
                {
                    cands[cand_count] = pos;
                    cand_count += 1;
                }
            }
        }

        // 6. Test candidates in cost order against 3D normal-flip and 2D UV-foldover guards.
        for &cand_pos in &cands[..cand_count] {
            if !cand_pos.is_finite() {
                continue;
            }

            // Compute candidate UVs for every wedge touching `u` or `v`.
            scratch.cand_uvs.clear();
            if self.has_uvs {
                if half_edge_snap {
                    for &(wu, wv) in &pairs[..pair_count] {
                        let uv_keep = self.wedges[wu as usize].uv;
                        scratch.cand_uvs.push((wu, uv_keep));
                        scratch.cand_uvs.push((wv, uv_keep));
                    }
                } else {
                    for p in 0..pair_count {
                        let (wu, wv) = pairs[p];
                        let fallback_uv =
                            (self.wedges[wu as usize].uv + self.wedges[wv as usize].uv) * 0.5;
                        let new_uv = merged_wq[p]
                            .optimal_uv(cand_pos)
                            .map(DVec2::as_vec2)
                            .unwrap_or(fallback_uv);
                        scratch.cand_uvs.push((wu, new_uv));
                        scratch.cand_uvs.push((wv, new_uv));
                    }
                    for &wu in &self.vert_wedges[ui] {
                        if !pairs[..pair_count].iter().any(|&(a, _)| a == wu) {
                            let new_uv = self.wedges[wu as usize]
                                .quadric
                                .optimal_uv(cand_pos)
                                .map(DVec2::as_vec2)
                                .unwrap_or(self.wedges[wu as usize].uv);
                            scratch.cand_uvs.push((wu, new_uv));
                        }
                    }
                    for &wv in &self.vert_wedges[vi] {
                        if !pairs[..pair_count].iter().any(|&(_, b)| b == wv) {
                            let new_uv = self.wedges[wv as usize]
                                .quadric
                                .optimal_uv(cand_pos)
                                .map(DVec2::as_vec2)
                                .unwrap_or(self.wedges[wv as usize].uv);
                            scratch.cand_uvs.push((wv, new_uv));
                        }
                    }
                }
            }

            if !self.check_collapse_guards(
                u,
                v,
                cand_pos,
                &shared[..shared_count],
                half_edge_snap,
                &scratch.cand_uvs,
            ) {
                continue;
            }

            let cost = if half_edge_snap && self.has_uvs {
                let mut c = self.penalty_q[ui].eval(cand_pos) + self.penalty_q[vi].eval(cand_pos);
                for p in 0..pair_count {
                    let (wu, _) = pairs[p];
                    c += merged_wq[p].eval_with_attrs(
                        cand_pos,
                        Some(self.wedges[wu as usize].uv.as_dvec2()),
                        None,
                    );
                }
                for &wu in &self.vert_wedges[ui] {
                    if !pairs[..pair_count].iter().any(|&(a, _)| a == wu) {
                        c += self.wedges[wu as usize].quadric.eval(cand_pos);
                    }
                }
                c
            } else {
                combined_q.eval(cand_pos)
            };

            if !cost.is_finite() {
                continue;
            }

            return Some(EdgeCandidate {
                cost,
                keep: u,
                drop: v,
                target_pos: cand_pos,
                generation: [self.vert_gen[ui], self.vert_gen[vi]],
                half_edge_snap,
            });
        }

        None
    }

    /// Verify 3D normal preservation and 2D UV winding preservation across all
    /// surviving triangles incident to `u` and `v`.
    fn check_collapse_guards(
        &self,
        u: u32,
        v: u32,
        cand_pos: DVec3,
        shared: &[u32],
        half_edge_snap: bool,
        cand_uvs: &[(u32, Vec2)],
    ) -> bool {
        let check_face = |fi: u32| -> bool {
            if shared.contains(&fi) {
                return true;
            }
            let f = fi as usize;
            let t = self.tris[f];
            let h0 = t[0] == u || t[0] == v;
            let h1 = t[1] == u || t[1] == v;
            let h2 = t[2] == u || t[2] == v;

            // 3D normal-flip & degeneracy check.
            let v0 = self.verts_norm[t[0] as usize];
            let v1 = self.verts_norm[t[1] as usize];
            let v2 = self.verts_norm[t[2] as usize];
            let p0 = if h0 { cand_pos } else { v0 };
            let p1 = if h1 { cand_pos } else { v1 };
            let p2 = if h2 { cand_pos } else { v2 };
            let orig_n = (v1 - v0).cross(v2 - v0);
            let new_n = (p1 - p0).cross(p2 - p0);
            let new_len2 = new_n.length_squared();
            if !new_len2.is_finite() || new_len2 <= 1e-20 {
                return false;
            }
            let orig_len2 = orig_n.length_squared();
            if orig_len2 > 1e-20 && orig_n.dot(new_n) <= 0.05 * (orig_len2 * new_len2).sqrt() {
                return false;
            }

            // 2D UV winding foldover guard (supports both CCW and mirrored CW islands).
            if self.has_uvs {
                let tw = self.tri_wedges[f];
                let ou0 = self.wedges[tw[0] as usize].uv;
                let ou1 = self.wedges[tw[1] as usize].uv;
                let ou2 = self.wedges[tw[2] as usize].uv;
                let nu0 = if h0 { lookup_cand_uv(cand_uvs, tw[0], &self.wedges) } else { ou0 };
                let nu1 = if h1 { lookup_cand_uv(cand_uvs, tw[1], &self.wedges) } else { ou1 };
                let nu2 = if h2 { lookup_cand_uv(cand_uvs, tw[2], &self.wedges) } else { ou2 };
                if !nu0.is_finite() || !nu1.is_finite() || !nu2.is_finite() {
                    return false;
                }
                let old_area2 = uv_signed_area2(ou0, ou1, ou2);
                let old_abs = old_area2.abs();
                if old_abs > 1e-14 {
                    let new_area2 = uv_signed_area2(nu0, nu1, nu2);
                    let signed_new = if old_area2 > 0.0 { new_area2 } else { -new_area2 };
                    if signed_new <= (old_abs * 1e-6).max(1e-14) {
                        return false;
                    }
                }
            }

            true
        };

        // On a half-edge snap `v -> u`, triangles incident only to `u` are untouched.
        if !half_edge_snap {
            for &fi in &self.vert_faces[u as usize] {
                if !check_face(fi) {
                    return false;
                }
            }
        }
        for &fi in &self.vert_faces[v as usize] {
            if !check_face(fi) {
                return false;
            }
        }
        true
    }

    /// Commit a validated collapse of `v = cand.drop` into `u = cand.keep`.
    /// Returns the number of triangles deleted (1 for boundary edge, 2 for interior edge).
    fn apply_collapse(&mut self, cand: EdgeCandidate, scratch: &mut EvalScratch) -> usize {
        let u = cand.keep;
        let v = cand.drop;
        let ui = u as usize;
        let vi = v as usize;

        let pu = self.verts_norm[ui];
        let pv = self.verts_norm[vi];
        let d = pv - pu;
        let d2 = d.length_squared();
        let interp_t = if cand.half_edge_snap || d2 <= 1e-24 {
            0.0f32
        } else {
            ((cand.target_pos - pu).dot(d) / d2).clamp(0.0, 1.0) as f32
        };

        // Identify shared triangles and wedge pairs BEFORE mutating topology.
        let mut shared = [u32::MAX; 2];
        let mut shared_count = 0usize;
        let mut opp_verts = [u32::MAX; 2];
        let mut opp_count = 0usize;
        for &fi in &self.vert_faces[vi] {
            let t = self.tris[fi as usize];
            if t[0] == u || t[1] == u || t[2] == u {
                if shared_count < 2 {
                    shared[shared_count] = fi;
                    shared_count += 1;
                }
                for w in t {
                    if w != u && w != v && !opp_verts[..opp_count].contains(&w) && opp_count < 2 {
                        opp_verts[opp_count] = w;
                        opp_count += 1;
                    }
                }
            }
        }

        let mut pairs = [(u32::MAX, u32::MAX); 2];
        let mut pair_count = 0usize;
        if self.has_attrs {
            for &fi in &shared[..shared_count] {
                let f = fi as usize;
                let t = self.tris[f];
                let wu = self.tri_wedges[f][corner_of(t, u)];
                let wv = self.tri_wedges[f][corner_of(t, v)];
                if pair_count == 1 && pairs[0] == (wu, wv) {
                    continue;
                }
                if pair_count < 2 {
                    pairs[pair_count] = (wu, wv);
                    pair_count += 1;
                }
            }
        }

        // 1. Update vertex position, movement flag, and geometric/penalty quadrics.
        self.verts_norm[ui] = cand.target_pos;
        if !cand.half_edge_snap {
            self.vert_moved[ui] = true;
        }
        let pq_v = self.penalty_q[vi];
        self.penalty_q[ui].add_assign(&pq_v);
        if !self.has_attrs {
            let gq_v = self.geo_q[vi];
            self.geo_q[ui].add_assign(&gq_v);
        }

        // 2. Update explicit seam, implicit UV chart seam, & sharp edge sets across `v`'s 1-ring.
        if !self.explicit_seams.is_empty()
            || !self.implicit_uv_seams.is_empty()
            || !self.sharp_edges.is_empty()
        {
            scratch.nb.clear();
            for &fi in &self.vert_faces[vi] {
                for &w in &self.tris[fi as usize] {
                    if w != v {
                        scratch.nb.push(w);
                    }
                }
            }
            scratch.nb.sort_unstable();
            scratch.nb.dedup();
            for &w in &scratch.nb {
                let old_e = ekey(v, w);
                if w == u {
                    self.explicit_seams.remove(&old_e);
                    self.implicit_uv_seams.remove(&old_e);
                    self.sharp_edges.remove(&old_e);
                } else {
                    let new_e = ekey(u, w);
                    if self.explicit_seams.remove(&old_e) {
                        self.explicit_seams.insert(new_e);
                    }
                    if self.implicit_uv_seams.remove(&old_e) {
                        self.implicit_uv_seams.insert(new_e);
                    }
                    if self.sharp_edges.remove(&old_e) {
                        self.sharp_edges.insert(new_e);
                    }
                }
            }
        }

        // 3. Interpolate sculpt mask and vertex groups.
        if !self.sculpt_mask.is_empty() {
            self.sculpt_mask[ui] =
                (self.sculpt_mask[ui] * (1.0 - interp_t) + self.sculpt_mask[vi] * interp_t)
                    .clamp(0.0, 1.0);
        }
        if !self.group_weights.is_empty() {
            for gw in &mut self.group_weights {
                let wu = gw.get(&u).copied().unwrap_or(0.0);
                let wv = gw.remove(&v).unwrap_or(0.0);
                if wu > 0.0 || wv > 0.0 {
                    let w_new = (wu * (1.0 - interp_t) + wv * interp_t).clamp(0.0, 1.0);
                    if w_new > 1e-6 {
                        gw.insert(u, w_new);
                    } else {
                        gw.remove(&u);
                    }
                }
            }
        }

        // 4. Update triangle topology, delete degenerate shared tris, and update wedge counts.
        let v_faces = std::mem::take(&mut self.vert_faces[vi]);
        let mut deleted_now = 0usize;
        for fi in v_faces {
            let f = fi as usize;
            if self.deleted_tris[f] {
                continue;
            }
            let old = self.tris[f];
            let t = &mut self.tris[f];
            for idx in t.iter_mut() {
                if *idx == v {
                    *idx = u;
                }
            }
            if t[0] == t[1] || t[1] == t[2] || t[2] == t[0] {
                self.deleted_tris[f] = true;
                deleted_now += 1;
                remove_face(&mut self.vert_faces[ui], fi);
                for w in old {
                    if w != u && w != v {
                        remove_face(&mut self.vert_faces[w as usize], fi);
                    }
                }
                if self.has_attrs {
                    for &wid in &self.tri_wedges[f] {
                        self.wedges[wid as usize].face_count =
                            self.wedges[wid as usize].face_count.saturating_sub(1);
                    }
                }
            } else {
                if self.has_attrs {
                    let tw = &mut self.tri_wedges[f];
                    for k in 0..3 {
                        if old[k] == v {
                            let wv = tw[k];
                            for &(wu, pv_w) in &pairs[..pair_count] {
                                if pv_w == wv {
                                    tw[k] = wu;
                                    break;
                                }
                            }
                        }
                    }
                }
                if !self.vert_faces[ui].contains(&fi) {
                    self.vert_faces[ui].push(fi);
                }
            }
        }

        // 5. Merge paired wedges, transfer unpaired surviving wedges, prune dead wedges,
        //    and update optimal UVs and vertex colors.
        if self.has_attrs {
            for &(wu, wv) in &pairs[..pair_count] {
                let wv_q = self.wedges[wv as usize].quadric;
                let wv_fc = self.wedges[wv as usize].face_count;
                self.wedges[wu as usize].quadric.add_assign(&wv_q);
                self.wedges[wu as usize].face_count += wv_fc;
                self.wedges[wv as usize].face_count = 0;
            }
            let v_wedges = std::mem::take(&mut self.vert_wedges[vi]);
            for wv in v_wedges {
                let is_paired = pairs[..pair_count].iter().any(|&(_, b)| b == wv);
                if !is_paired && self.wedges[wv as usize].face_count > 0 {
                    self.vert_wedges[ui].push(wv);
                }
            }
            self.vert_wedges[ui].retain(|&wid| self.wedges[wid as usize].face_count > 0);
            for &opp in &opp_verts[..opp_count] {
                self.vert_wedges[opp as usize]
                    .retain(|&wid| self.wedges[wid as usize].face_count > 0);
            }

            if self.has_uvs && !cand.half_edge_snap {
                for &wid in &self.vert_wedges[ui] {
                    if let Some(opt_uv) = self.wedges[wid as usize].quadric.optimal_uv(cand.target_pos)
                    {
                        self.wedges[wid as usize].uv = opt_uv.as_vec2();
                    }
                }
            }

            if self.has_vcolors && !cand.half_edge_snap {
                if let Some(opt_col) = WedgeQuadric::combine_vcolor_channels(
                    self.vert_wedges[ui]
                        .iter()
                        .map(|&wid| &self.wedges[wid as usize].quadric),
                    cand.target_pos,
                ) {
                    self.vert_colors[ui] = opt_col;
                } else {
                    let cu = self.vert_colors[ui];
                    let cv = self.vert_colors[vi];
                    let s = 1.0 - interp_t;
                    self.vert_colors[ui] = [
                        (cu[0] * s + cv[0] * interp_t).clamp(0.0, 1.0),
                        (cu[1] * s + cv[1] * interp_t).clamp(0.0, 1.0),
                        (cu[2] * s + cv[2] * interp_t).clamp(0.0, 1.0),
                        (cu[3] * s + cv[3] * interp_t).clamp(0.0, 1.0),
                    ];
                }
            }
        }

        // 6. Advance generations and refresh live feature flags on affected vertices.
        self.vert_gen[ui] += 1;
        self.vert_gen[vi] += 1;
        self.recompute_vert_feat(u, scratch);
        for &opp in &opp_verts[..opp_count] {
            self.recompute_vert_feat(opp, scratch);
        }

        deleted_now
    }
}

/// Partition incident faces of vertex `v` into continuous UV / material / seam wedges.
#[allow(clippy::too_many_arguments)]
fn build_wedges_for_vertex(
    v: u32,
    faces: &[u32],
    tris: &[[u32; 3]],
    tri_uvs: &[[Vec2; 3]],
    tri_mats: &[u16],
    has_uvs: bool,
    has_fm: bool,
    explicit_seams: &FastHashSet<(u32, u32)>,
    wedges: &mut Vec<WedgeState>,
    vert_wedges: &mut Vec<u32>,
    tri_wedges: &mut [[u32; 3]],
) {
    if faces.is_empty() {
        return;
    }

    // Fast path: single continuous wedge (95%+ of interior vertices).
    let first_f = faces[0] as usize;
    let first_k = corner_of(tris[first_f], v);
    let first_uv = if has_uvs { tri_uvs[first_f][first_k] } else { Vec2::ZERO };
    let first_mat = if has_fm { tri_mats[first_f] } else { 0 };
    let mut single_wedge = true;

    for &fi in faces {
        let f = fi as usize;
        if has_fm && tri_mats[f] != first_mat {
            single_wedge = false;
            break;
        }
        if has_uvs {
            let k = corner_of(tris[f], v);
            if tri_uvs[f][k].distance_squared(first_uv) > UV_SEAM_EPS_SQ {
                single_wedge = false;
                break;
            }
        }
        if !explicit_seams.is_empty() {
            for &w in &tris[f] {
                if w != v && explicit_seams.contains(&ekey(v, w)) {
                    single_wedge = false;
                    break;
                }
            }
            if !single_wedge {
                break;
            }
        }
    }

    if single_wedge {
        let wid = wedges.len() as u32;
        wedges.push(WedgeState {
            quadric: WedgeQuadric::ZERO,
            uv: first_uv,
            face_count: faces.len() as u32,
        });
        vert_wedges.push(wid);
        for &fi in faces {
            let f = fi as usize;
            let k = corner_of(tris[f], v);
            tri_wedges[f][k] = wid;
        }
        return;
    }

    // General path: connected components over faces incident to `v` that share an
    // edge `(v, w)` not crossing an explicit seam, material border, or UV jump.
    let n = faces.len();
    let mut visited = vec![false; n];
    let mut queue = Vec::with_capacity(n);

    // Precompute each incident face's corner UV, material, and two other vertices.
    let mut f_info: Vec<(usize, Vec2, u16, [u32; 2])> = Vec::with_capacity(n);
    for &fi in faces {
        let f = fi as usize;
        let t = tris[f];
        let k = corner_of(t, v);
        let other = [t[(k + 1) % 3], t[(k + 2) % 3]];
        let uv = if has_uvs { tri_uvs[f][k] } else { Vec2::ZERO };
        let mat = if has_fm { tri_mats[f] } else { 0 };
        f_info.push((k, uv, mat, other));
    }

    for start in 0..n {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        queue.clear();
        queue.push(start);
        let mut head = 0usize;
        let base_uv = f_info[start].1;
        let base_mat = f_info[start].2;

        while head < queue.len() {
            let cur = queue[head];
            head += 1;
            let cur_others = f_info[cur].3;

            for next in 0..n {
                if visited[next] {
                    continue;
                }
                if has_fm && f_info[next].2 != base_mat {
                    continue;
                }
                if has_uvs && f_info[next].1.distance_squared(base_uv) > UV_SEAM_EPS_SQ {
                    continue;
                }
                let next_others = f_info[next].3;
                let shared_w = if cur_others[0] == next_others[0] || cur_others[0] == next_others[1]
                {
                    Some(cur_others[0])
                } else if cur_others[1] == next_others[0] || cur_others[1] == next_others[1] {
                    Some(cur_others[1])
                } else {
                    None
                };
                if let Some(w) = shared_w {
                    if !explicit_seams.is_empty() && explicit_seams.contains(&ekey(v, w)) {
                        continue;
                    }
                    visited[next] = true;
                    queue.push(next);
                }
            }
        }

        let wid = wedges.len() as u32;
        wedges.push(WedgeState {
            quadric: WedgeQuadric::ZERO,
            uv: base_uv,
            face_count: queue.len() as u32,
        });
        vert_wedges.push(wid);
        for &idx in &queue {
            let f = faces[idx] as usize;
            tri_wedges[f][f_info[idx].0] = wid;
        }
    }
}

/// Simplify `m` down to `ratio` of its original triangle count (`0.01..=1.0`).
/// A ratio `>= 0.999` returns the mesh unchanged.
pub fn decimate(m: &Mesh, ratio: f32) -> Mesh {
    decimate_with_config(m, ratio, &DecimateConfig::default())
}

/// Simplify `m` down to `ratio` of its original triangle count using custom [`DecimateConfig`].
pub fn decimate_with_config(m: &Mesh, ratio: f32, cfg: &DecimateConfig) -> Mesh {
    if !ratio.is_finite() || ratio >= 0.999 || m.faces.is_empty() {
        return m.clone();
    }
    let est_tris = m.tri_count();
    if est_tris < 8 {
        return m.clone();
    }
    let ratio = ratio.clamp(0.01, 1.0);

    // 1. Triangulate polygons (ear-clipping for concave n-gons) and gather attributes.
    let num_verts = m.verts.len();
    let has_uvs = !m.uvs.is_empty();
    let has_fm = m.has_face_materials();
    let has_vcolors = !m.vcolors.is_empty() && m.vcolors.len() == num_verts;
    let has_mask = !m.sculpt_mask.is_empty() && m.sculpt_mask.len() == num_verts;
    let has_attrs = has_uvs || has_vcolors;

    let mut tris: Vec<[u32; 3]> = Vec::with_capacity(est_tris);
    let mut tri_uvs: Vec<[Vec2; 3]> = if has_uvs { Vec::with_capacity(est_tris) } else { Vec::new() };
    let mut tri_mats: Vec<u16> = if has_fm { Vec::with_capacity(est_tris) } else { Vec::new() };

    for (fi, f) in m.faces.iter().enumerate() {
        if f.len() < 3 {
            continue;
        }
        let mat = if has_fm { m.face_material(fi) } else { 0 };
        let u_slice = if has_uvs {
            m.uvs.get(fi).filter(|u| u.len() == f.len()).map(Vec::as_slice)
        } else {
            None
        };
        m.for_each_face_tri(f, |[i0, i1, i2]| {
            let [a, b, c] = [f[i0], f[i1], f[i2]];
            if a == b || b == c || c == a {
                return;
            }
            if (a as usize) >= num_verts || (b as usize) >= num_verts || (c as usize) >= num_verts {
                return;
            }
            tris.push([a, b, c]);
            if has_uvs {
                if let Some(u) = u_slice {
                    tri_uvs.push([u[i0], u[i1], u[i2]]);
                } else {
                    tri_uvs.push([m.uv_corner(fi, i0), m.uv_corner(fi, i1), m.uv_corner(fi, i2)]);
                }
            }
            if has_fm {
                tri_mats.push(mat);
            }
        });
    }

    if tris.len() < 4 {
        return m.clone();
    }
    let target_tris = ((tris.len() as f32 * ratio).round() as usize).max(4);
    if tris.len() <= target_tris {
        return m.clone();
    }

    // 2. Normalize vertex coordinates into a centered unit-diagonal box in f64
    //    for scale/translation invariance and balanced geometric vs UV/vcolor weights.
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    for t in &tris {
        for &vi in t {
            let p = m.verts[vi as usize].as_dvec3();
            lo = lo.min(p);
            hi = hi.max(p);
        }
    }
    let center = if lo.is_finite() && hi.is_finite() {
        0.5 * (lo + hi)
    } else {
        DVec3::ZERO
    };
    let raw_scale = (hi - lo).length();
    let scale = if raw_scale.is_finite() && raw_scale > 1e-12 {
        raw_scale
    } else {
        1.0
    };
    let inv_scale = 1.0 / scale;
    let verts_norm: Vec<DVec3> = m
        .verts
        .iter()
        .map(|v| (v.as_dvec3() - center) * inv_scale)
        .collect();

    // 3. Build vertex -> incident triangle lists and undirected edge incidence table.
    let mut deg = vec![0u32; num_verts];
    for t in &tris {
        for &vi in t {
            deg[vi as usize] += 1;
        }
    }
    let mut vert_faces: Vec<Vec<u32>> = deg.iter().map(|&d| Vec::with_capacity(d as usize)).collect();
    for (ti, t) in tris.iter().enumerate() {
        let ti32 = ti as u32;
        for &vi in t {
            let idx = vi as usize;
            if vert_faces[idx].last() != Some(&ti32) {
                vert_faces[idx].push(ti32);
            }
        }
    }

    let est_edges = tris.len() * 3 / 2 + 16;
    let mut edge_inc: FastHashMap<(u32, u32), EdgeInc> = fast_map_with_capacity(est_edges);
    let mut unique_edges: Vec<(u32, u32)> = Vec::with_capacity(est_edges);
    for (ti, t) in tris.iter().enumerate() {
        let ti32 = ti as u32;
        for [a, b] in [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]] {
            let e = ekey(a, b);
            let entry = edge_inc.entry(e).or_insert_with(|| {
                unique_edges.push(e);
                EdgeInc {
                    count: 0,
                    f0: ti32,
                    f1: u32::MAX,
                }
            });
            if entry.count == 1 {
                entry.f1 = ti32;
            }
            entry.count += 1;
        }
    }

    // Track only explicit seams and sharp edges that exist in the triangulated mesh.
    let mut explicit_seams: FastHashSet<(u32, u32)> = fast_set_with_capacity(m.seams.len());
    for &(a, b) in &m.seams {
        let e = ekey(a, b);
        if edge_inc.contains_key(&e) {
            explicit_seams.insert(e);
        }
    }
    let mut sharp_edges: FastHashSet<(u32, u32)> = fast_set_with_capacity(m.sharp_edges.len());
    for &(a, b) in &m.sharp_edges {
        let e = ekey(a, b);
        if edge_inc.contains_key(&e) {
            sharp_edges.insert(e);
        }
    }

    // Only hard-lock vertices incident to pre-existing non-manifold topology
    // (edges with >2 faces or bowtie vertices with >2 boundary edges).
    let mut hard_locked = vec![false; num_verts];
    let mut boundary_deg = vec![0u32; num_verts];
    for &e in &unique_edges {
        let inc = edge_inc[&e];
        if inc.count > 2 {
            hard_locked[e.0 as usize] = true;
            hard_locked[e.1 as usize] = true;
        } else if inc.count == 1 {
            boundary_deg[e.0 as usize] += 1;
            boundary_deg[e.1 as usize] += 1;
        }
    }
    for v in 0..num_verts {
        if boundary_deg[v] > 2 {
            hard_locked[v] = true;
        }
    }

    // 4. Construct wedges (when UVs or vertex colors exist) and accumulate triangle quadrics.
    let vert_colors = if has_vcolors { m.vcolors.clone() } else { Vec::new() };
    let mut wedges: Vec<WedgeState> = Vec::new();
    let mut vert_wedges: Vec<Vec<u32>> = Vec::new();
    let mut tri_wedges: Vec<[u32; 3]> = Vec::new();
    let mut geo_q: Vec<ProbQuadric> = Vec::new();

    if has_attrs {
        wedges.reserve(num_verts + num_verts / 4);
        vert_wedges = (0..num_verts).map(|_| Vec::with_capacity(2)).collect();
        tri_wedges = vec![[0u32; 3]; tris.len()];
        for v in 0..num_verts {
            build_wedges_for_vertex(
                v as u32,
                &vert_faces[v],
                &tris,
                &tri_uvs,
                &tri_mats,
                has_uvs,
                has_fm,
                &explicit_seams,
                &mut wedges,
                &mut vert_wedges[v],
                &mut tri_wedges,
            );
        }

        for (fi, &t) in tris.iter().enumerate() {
            let p0 = verts_norm[t[0] as usize];
            let p1 = verts_norm[t[1] as usize];
            let p2 = verts_norm[t[2] as usize];
            let uvs_d = has_uvs.then(|| {
                let u = tri_uvs[fi];
                [u[0].as_dvec2(), u[1].as_dvec2(), u[2].as_dvec2()]
            });
            let vcs_d = has_vcolors.then(|| {
                let to_f64 = |c: [f32; 4]| [c[0] as f64, c[1] as f64, c[2] as f64, c[3] as f64];
                [
                    to_f64(vert_colors[t[0] as usize]),
                    to_f64(vert_colors[t[1] as usize]),
                    to_f64(vert_colors[t[2] as usize]),
                ]
            });
            let mut tq = WedgeQuadric::ZERO;
            tq.add_triangle(p0, p1, p2, 0.0, cfg.sigma_n, uvs_d, vcs_d, cfg.attr_weights);
            let tw = tri_wedges[fi];
            for k in 0..3 {
                wedges[tw[k] as usize].quadric.add_assign(&tq);
            }
        }
    } else {
        geo_q = vec![ProbQuadric::ZERO; num_verts];
        for &t in &tris {
            let q = ProbQuadric::from_triangle(
                verts_norm[t[0] as usize],
                verts_norm[t[1] as usize],
                verts_norm[t[2] as usize],
                0.0,
                cfg.sigma_n,
            );
            for &vi in &t {
                geo_q[vi as usize].add_assign(&q);
            }
        }
    }

    // 5. Add perpendicular penalty planes for boundaries, material borders, UV seams, and sharp edges.
    let mut penalty_q = vec![ProbQuadric::ZERO; num_verts];
    let mut implicit_uv_seams: FastHashSet<(u32, u32)> = fast_set_with_capacity(if has_uvs {
        unique_edges.len() / 8
    } else {
        0
    });
    for &e in &unique_edges {
        let inc = edge_inc[&e];
        if inc.count == 0 || inc.count > 2 {
            continue;
        }
        let mut lambda = 0.0f64;
        if inc.count == 1 {
            lambda = lambda.max(cfg.boundary_weight);
        } else {
            let f0 = inc.f0 as usize;
            let f1 = inc.f1 as usize;
            if has_fm && tri_mats[f0] != tri_mats[f1] {
                lambda = lambda.max(cfg.material_weight);
            }
            if explicit_seams.contains(&e) {
                lambda = lambda.max(cfg.seam_weight);
            } else if has_uvs {
                let wa0 = tri_wedges[f0][corner_of(tris[f0], e.0)];
                let wa1 = tri_wedges[f1][corner_of(tris[f1], e.0)];
                let wb0 = tri_wedges[f0][corner_of(tris[f0], e.1)];
                let wb1 = tri_wedges[f1][corner_of(tris[f1], e.1)];
                // Distinguish real multi-face UV chart seams from shattered per-face atlases
                // (`unwrap_smart`) where every single triangle is its own 1-face UV island.
                if wa0 != wa1
                    && wb0 != wb1
                    && (wedges[wa0 as usize].face_count > 1
                        || wedges[wa1 as usize].face_count > 1
                        || wedges[wb0 as usize].face_count > 1
                        || wedges[wb1 as usize].face_count > 1)
                {
                    implicit_uv_seams.insert(e);
                    lambda = lambda.max(cfg.seam_weight);
                }
            }
            if sharp_edges.contains(&e) {
                lambda = lambda.max(cfg.sharp_weight);
            }
        }

        if lambda <= 0.0 {
            continue;
        }
        let pa = verts_norm[e.0 as usize];
        let pb = verts_norm[e.1 as usize];
        let edge_vec = pb - pa;
        let edge_len_sq = edge_vec.length_squared();
        if edge_len_sq <= 1e-24 {
            continue;
        }
        let edge_dir = edge_vec / edge_len_sq.sqrt();
        let mid = 0.5 * (pa + pb);

        if inc.count == 1 {
            let fn0 = tri_normal_norm(&verts_norm, tris[inc.f0 as usize]);
            let perp = edge_dir.cross(fn0);
            if perp.length_squared() > 1e-24 {
                let bq = ProbQuadric::from_plane(mid, perp).scale(lambda * edge_len_sq);
                penalty_q[e.0 as usize].add_assign(&bq);
                penalty_q[e.1 as usize].add_assign(&bq);
            }
        } else {
            let half_w = 0.5 * lambda * edge_len_sq;
            for fi in [inc.f0, inc.f1] {
                let fn_k = tri_normal_norm(&verts_norm, tris[fi as usize]);
                let perp = edge_dir.cross(fn_k);
                if perp.length_squared() > 1e-24 {
                    let bq = ProbQuadric::from_plane(mid, perp).scale(half_w);
                    penalty_q[e.0 as usize].add_assign(&bq);
                    penalty_q[e.1 as usize].add_assign(&bq);
                }
            }
        }
    }

    // Prepare vertex group lookup maps (zero work when no vertex groups exist).
    let group_weights: Vec<FastHashMap<u32, f32>> = m
        .vertex_groups
        .iter()
        .map(|g| {
            let mut map = fast_map_with_capacity(g.weights.len());
            for (&vi, &w) in &g.weights {
                if (vi as usize) < num_verts && w > 0.0 {
                    map.insert(vi, w);
                }
            }
            map
        })
        .collect();

    let sculpt_mask = if has_mask { m.sculpt_mask.clone() } else { Vec::new() };

    let mut dec = Decimator {
        cfg,
        has_uvs,
        has_vcolors,
        has_fm,
        has_attrs,
        verts_norm,
        vert_moved: vec![false; num_verts],
        tris,
        tri_mats,
        deleted_tris: vec![false; est_tris.max(1)],
        vert_faces,
        hard_locked,
        vert_feat: vec![0u8; num_verts],
        vert_gen: vec![0u32; num_verts],
        geo_q,
        penalty_q,
        wedges,
        vert_wedges,
        tri_wedges,
        vert_colors,
        sculpt_mask,
        group_weights,
        explicit_seams,
        implicit_uv_seams,
        sharp_edges,
    };
    dec.deleted_tris.resize(dec.tris.len(), false);

    let mut scratch = EvalScratch::new();
    for v in 0..num_verts {
        dec.recompute_vert_feat(v as u32, &mut scratch);
    }

    // 6. Seed priority queue with all valid initial edge collapses.
    let mut heap = BinaryHeap::with_capacity(unique_edges.len());
    for &(a, b) in &unique_edges {
        if let Some(cand) = dec.evaluate_edge(a, b, &mut scratch) {
            heap.push(cand);
        }
    }

    // 7. Iterative optimal edge collapses.
    let mut current_tris = dec.tris.len();
    while current_tris > target_tris {
        let Some(cand) = heap.pop() else {
            break;
        };
        let u = cand.keep;
        let v = cand.drop;
        if u == v
            || dec.vert_faces[u as usize].is_empty()
            || dec.vert_faces[v as usize].is_empty()
        {
            continue;
        }

        if cand.generation != [dec.vert_gen[u as usize], dec.vert_gen[v as usize]] {
            if let Some(new_cand) = dec.evaluate_edge(u, v, &mut scratch) {
                heap.push(new_cand);
            }
            continue;
        }

        // Re-validate against latest neighbor positions/UVs (2-hop changes).
        let Some(valid) = dec.evaluate_edge(u, v, &mut scratch) else {
            continue;
        };
        if valid.cost > cand.cost * 1.05 + 1e-9 && !heap.is_empty() {
            heap.push(valid);
            continue;
        }

        let kept = valid.keep;
        let deleted = dec.apply_collapse(valid, &mut scratch);
        current_tris = current_tris.saturating_sub(deleted);

        // Re-evaluate 1-ring edges incident to the surviving vertex.
        scratch.nb.clear();
        for &fi in &dec.vert_faces[kept as usize] {
            if !dec.deleted_tris[fi as usize] {
                for &w in &dec.tris[fi as usize] {
                    if w != kept {
                        scratch.nb.push(w);
                    }
                }
            }
        }
        scratch.nb.sort_unstable();
        scratch.nb.dedup();
        let nb_len = scratch.nb.len();
        for idx in 0..nb_len {
            let w = scratch.nb[idx];
            let edge = ekey(kept, w);
            if let Some(new_cand) = dec.evaluate_edge(edge.0, edge.1, &mut scratch) {
                heap.push(new_cand);
            }
        }
    }

    // 8. Rebuild compacted output mesh with all attributes preserved.
    let mut final_verts = Vec::with_capacity(num_verts.min(current_tris * 2));
    let mut final_faces = Vec::with_capacity(current_tris);
    let mut final_uvs = if has_uvs { Vec::with_capacity(current_tris) } else { Vec::new() };
    let mut final_mats = if has_fm { Vec::with_capacity(current_tris) } else { Vec::new() };
    let mut final_vcolors = if has_vcolors { Vec::with_capacity(num_verts) } else { Vec::new() };
    let mut final_mask = if has_mask { Vec::with_capacity(num_verts) } else { Vec::new() };
    let mut final_seams: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut final_sharp: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut vert_map = vec![u32::MAX; num_verts];

    let track_seams = !dec.explicit_seams.is_empty();
    let track_sharp = !dec.sharp_edges.is_empty();

    for (fi, &t) in dec.tris.iter().enumerate() {
        if dec.deleted_tris[fi] {
            continue;
        }
        let [a, b, c] = t;
        if a == b || b == c || c == a {
            continue;
        }

        let mut map_v = |vi: u32| -> u32 {
            let slot = &mut vert_map[vi as usize];
            if *slot == u32::MAX {
                let id = final_verts.len() as u32;
                let idx = vi as usize;
                let pos = if dec.vert_moved[idx] {
                    (dec.verts_norm[idx] * scale + center).as_vec3()
                } else {
                    m.verts[idx]
                };
                final_verts.push(pos);
                if has_vcolors {
                    final_vcolors.push(dec.vert_colors[idx]);
                }
                if has_mask {
                    final_mask.push(dec.sculpt_mask[idx]);
                }
                *slot = id;
                id
            } else {
                *slot
            }
        };

        let fa = map_v(a);
        let fb = map_v(b);
        let fc = map_v(c);
        final_faces.push(vec![fa, fb, fc]);

        if has_uvs {
            let tw = dec.tri_wedges[fi];
            final_uvs.push(vec![
                dec.wedges[tw[0] as usize].uv,
                dec.wedges[tw[1] as usize].uv,
                dec.wedges[tw[2] as usize].uv,
            ]);
        }
        if has_fm {
            final_mats.push(dec.tri_mats[fi]);
        }
        if track_seams || track_sharp {
            for [(oa, ob), (na, nb)] in [
                [(a, b), (fa, fb)],
                [(b, c), (fb, fc)],
                [(c, a), (fc, fa)],
            ] {
                let oe = ekey(oa, ob);
                if track_seams && dec.explicit_seams.contains(&oe) {
                    final_seams.insert(ekey(na, nb));
                }
                if track_sharp && dec.sharp_edges.contains(&oe) {
                    final_sharp.insert(ekey(na, nb));
                }
            }
        }
    }

    let final_groups: Vec<VertexGroup> = m
        .vertex_groups
        .iter()
        .zip(&dec.group_weights)
        .map(|(orig, gw)| {
            let mut weights = BTreeMap::new();
            for (&old_v, &w) in gw {
                let nv = vert_map[old_v as usize];
                if nv != u32::MAX && w > 0.0 {
                    weights.insert(nv, w);
                }
            }
            VertexGroup {
                name: orig.name.clone(),
                weights,
            }
        })
        .collect();

    let mut out = Mesh {
        verts: final_verts,
        faces: final_faces,
        smooth: m.smooth,
        uvs: final_uvs,
        sculpt_mask: final_mask,
        seams: final_seams,
        sharp_edges: final_sharp,
        vertex_groups: final_groups,
        vcolors: final_vcolors,
        face_materials: final_mats,
        rev: crate::mesh::MeshRev::next(),
    };
    out.compact_face_materials();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;
    use glam::Vec3;
    use std::collections::HashMap;
    use std::time::Instant;

    fn assert_no_uv_foldovers(orig: &Mesh, dec: &Mesh) {
        assert_eq!(dec.uvs.len(), dec.faces.len(), "uvs len must equal faces len");
        // Verify original orientation per material/mesh or check every triangle has non-zero UV area.
        let orig_has_pos = orig
            .faces
            .iter()
            .enumerate()
            .any(|(fi, f)| f.len() >= 3 && uv_signed_area2(orig.uv_corner(fi, 0), orig.uv_corner(fi, 1), orig.uv_corner(fi, 2)) > 1e-10);
        let orig_has_neg = orig
            .faces
            .iter()
            .enumerate()
            .any(|(fi, f)| f.len() >= 3 && uv_signed_area2(orig.uv_corner(fi, 0), orig.uv_corner(fi, 1), orig.uv_corner(fi, 2)) < -1e-10);
        for (fi, uv) in dec.uvs.iter().enumerate() {
            assert_eq!(uv.len(), 3, "face {fi} must have 3 UVs");
            for c in uv {
                assert!(c.is_finite(), "non-finite UV on face {fi}");
            }
            let a2 = uv_signed_area2(uv[0], uv[1], uv[2]);
            if orig_has_pos && !orig_has_neg {
                assert!(
                    a2 > 1e-12,
                    "UV foldover or degenerate UV on face {fi}: area2={a2}, uvs={uv:?}"
                );
            } else if orig_has_neg && !orig_has_pos {
                assert!(
                    a2 < -1e-12,
                    "UV foldover on mirrored island face {fi}: area2={a2}"
                );
            }
        }
    }

    /// Distance from point `p` to the surface of the cube `[-h, h]^3`.
    fn dist_to_cube_surface(p: Vec3, half: f32) -> f32 {
        let a = p.abs();
        let outside = (a - Vec3::splat(half)).max(Vec3::ZERO).length();
        let inside = (half - a.max_element()).max(0.0);
        if outside > 0.0 { outside } else { inside }
    }

    /// Distance from point `p` to a closed cylinder of radius `r` and z in `[-h, h]`.
    fn dist_to_cylinder_surface(p: Vec3, r: f32, half_h: f32) -> f32 {
        let radial = Vec2::new(p.x, p.y).length();
        let dr = radial - r;
        let dz = p.z.abs() - half_h;
        if dr > 0.0 || dz > 0.0 {
            Vec2::new(dr.max(0.0), dz.max(0.0)).length()
        } else {
            (-dr).min(-dz)
        }
    }

    #[test]
    fn decimate_reduces_triangles() {
        let sphere = primitives::uv_sphere(16, 16, 1.0);
        let initial_tris = sphere.tri_count();
        assert!(initial_tris > 100);

        let reduced = decimate(&sphere, 0.5);
        let reduced_tris = reduced.tri_count();

        assert!(
            reduced_tris < initial_tris,
            "reduced tris ({reduced_tris}) should be less than initial ({initial_tris})"
        );
        assert!(
            reduced_tris <= (initial_tris as f32 * 0.65) as usize,
            "expected roughly 50% reduction, got {reduced_tris} from {initial_tris}"
        );
        assert!(reduced.verts.len() < sphere.verts.len());
    }

    #[test]
    fn decimate_keeps_manifold() {
        let sphere = primitives::uv_sphere(12, 12, 1.0);
        let reduced = decimate(&sphere, 0.4);
        assert!(!reduced.faces.is_empty());
        assert!(!reduced.verts.is_empty());
        let mut edges = HashMap::new();
        for f in &reduced.faces {
            for i in 0..3 {
                let a = f[i];
                let b = f[(i + 1) % 3];
                *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
            }
        }
        assert!(
            edges.values().all(|&n| n == 2),
            "every edge must have two incident faces"
        );
        for f in &reduced.faces {
            assert_eq!(f.len(), 3);
            assert_ne!(f[0], f[1]);
            assert_ne!(f[1], f[2]);
            assert_ne!(f[2], f[0]);
        }
    }

    #[test]
    fn ratio_one_returns_same() {
        let cube = primitives::cube(1.0);
        let decimated = decimate(&cube, 1.0);
        assert_eq!(decimated.faces.len(), cube.faces.len());
        assert_eq!(decimated.verts.len(), cube.verts.len());
    }

    #[test]
    fn sharp_subdivided_cube_preserves_exact_corners_and_edges() {
        // 3x linear subdivision of cube(2.0): 6 * 64 = 384 quads = 768 triangles.
        let mut m = primitives::cube(2.0);
        for _ in 0..3 {
            m = m.subdivide(false);
        }
        let before = m.tri_count();
        assert_eq!(before, 768);

        let out = decimate(&m, 0.05);
        assert!(
            out.tri_count() <= 48,
            "subdivided cube should simplify aggressively along edges too, got {} tris",
            out.tri_count()
        );

        // Surface error on every vertex must be virtually zero!
        let max_err = out
            .verts
            .iter()
            .map(|&p| dist_to_cube_surface(p, 1.0))
            .fold(0.0f32, f32::max);
        assert!(
            max_err < 1e-3,
            "sharp cube surface error too large: {max_err}"
        );

        // All 8 exact cube corners (+-1, +-1, +-1) must survive!
        for sx in [-1.0f32, 1.0] {
            for sy in [-1.0f32, 1.0] {
                for sz in [-1.0f32, 1.0] {
                    let corner = Vec3::new(sx, sy, sz);
                    let d = out
                        .verts
                        .iter()
                        .map(|&v| v.distance(corner))
                        .fold(f32::INFINITY, f32::min);
                    assert!(d < 1e-3, "missing cube corner {corner:?}, nearest dist={d}");
                }
            }
        }
        assert_no_uv_foldovers(&m, &out);
    }

    #[test]
    fn beveled_box_and_subdivided_cylinder_preserve_silhouette_better_than_midpoint() {
        // 1. Real beveled cube (bevel_all) decimated down to a 12-tri sharp cube:
        //    When triangles are too few to keep chamfers, ProbQuadric solves exact 3-plane
        //    intersection corners (+-1, +-1, +-1), unlike midpoint placement which cuts corners off!
        let mut bev_cube = primitives::cube(2.0);
        bev_cube.uvs.clear();
        crate::mesh_tools::bevel_all(&mut bev_cube, 0.15);
        let bev_sub = bev_cube.subdivide(false);
        let target_ratio = 12.0 / bev_sub.tri_count() as f32;
        let bev_out = decimate(&bev_sub, target_ratio);
        let bev_mid = midpoint_only_decimate(&bev_sub, target_ratio);
        assert!(
            bev_out.tri_count() <= 14,
            "beveled box should simplify to ~12-tri box, got {} tris from {}",
            bev_out.tri_count(),
            bev_sub.tri_count()
        );
        let max_corner_gap_of = |mesh: &Mesh| -> f32 {
            let mut worst = 0.0f32;
            for sx in [-1.0f32, 1.0] {
                for sy in [-1.0f32, 1.0] {
                    for sz in [-1.0f32, 1.0] {
                        let corner = Vec3::new(sx, sy, sz);
                        let d = mesh
                            .verts
                            .iter()
                            .map(|&v| v.distance(corner))
                            .fold(f32::INFINITY, f32::min);
                        worst = worst.max(d);
                    }
                }
            }
            worst
        };
        let prob_corner_gap = max_corner_gap_of(&bev_out);
        let mid_corner_gap = max_corner_gap_of(&bev_mid);
        let prob_cube_mean: f32 = bev_out
            .verts
            .iter()
            .map(|&p| dist_to_cube_surface(p, 1.0))
            .sum::<f32>()
            / bev_out.verts.len() as f32;
        let mid_cube_mean: f32 = bev_mid
            .verts
            .iter()
            .map(|&p| dist_to_cube_surface(p, 1.0))
            .sum::<f32>()
            / bev_mid.verts.len() as f32;
        println!(
            "[BEVEL vs MIDPOINT] corner gap: ProbQuadric={prob_corner_gap:.4} vs midpoint={mid_corner_gap:.4} | cube surface mean err: ProbQuadric={prob_cube_mean:.4} vs midpoint={mid_cube_mean:.4}"
        );
        assert!(
            prob_corner_gap * 3.0 < mid_corner_gap,
            "ProbQuadric corner gap ({prob_corner_gap:.4}) should be >3x smaller than midpoint ({mid_corner_gap:.4})"
        );
        assert!(
            prob_cube_mean * 2.5 < mid_cube_mean,
            "ProbQuadric cube surface error ({prob_cube_mean:.4}) should be >2.5x lower than midpoint ({mid_cube_mean:.4})"
        );

        // 2. Compare ProbQuadric vs midpoint placement on a curved sphere:
        //    Midpoint collapses shrink vertices AND triangle interiors inward (high face-center
        //    surface error and volume loss), while ProbQuadric straddles the true sphere surface!
        let mut sphere = primitives::uv_sphere(32, 16, 1.0);
        sphere.uvs.clear();
        let prob_out = decimate(&sphere, 0.20);
        let mid_out = midpoint_only_decimate(&sphere, 0.20);
        let mean_face_centroid_err = |mesh: &Mesh| -> f64 {
            let mut sum = 0.0;
            for f in &mesh.faces {
                let c = (mesh.verts[f[0] as usize]
                    + mesh.verts[f[1] as usize]
                    + mesh.verts[f[2] as usize])
                    * (1.0 / 3.0);
                sum += (c.length() as f64 - 1.0).abs();
            }
            sum / mesh.faces.len().max(1) as f64
        };
        let prob_face_err = mean_face_centroid_err(&prob_out);
        let mid_face_err = mean_face_centroid_err(&mid_out);
        println!(
            "[SPHERE vs MIDPOINT] face-centroid err: ProbQuadric={prob_face_err:.5} vs midpoint={mid_face_err:.5} ({:.1}x lower)",
            mid_face_err / prob_face_err.max(1e-9)
        );
        assert!(
            prob_face_err * 2.0 < mid_face_err,
            "ProbQuadric sphere face-centroid error ({prob_face_err:.5}) should be >2x lower than midpoint ({mid_face_err:.5})"
        );

        // 3. Subdivided cylinder: 32 radial segments x 4 height subdivisions.
        let mut cyl = primitives::cylinder(32, 1.0, 2.0);
        cyl = cyl.subdivide(false).subdivide(false);
        let cyl_before = cyl.tri_count();
        let cyl_out = decimate(&cyl, 0.25);
        assert!(
            cyl_out.tri_count() <= (cyl_before as f32 * 0.35) as usize,
            "cylinder failed to simplify: {} -> {}",
            cyl_before,
            cyl_out.tri_count()
        );
        let mean_err: f32 = cyl_out
            .verts
            .iter()
            .map(|&p| dist_to_cylinder_surface(p, 1.0, 1.0))
            .sum::<f32>()
            / cyl_out.verts.len() as f32;
        let max_err = cyl_out
            .verts
            .iter()
            .map(|&p| dist_to_cylinder_surface(p, 1.0, 1.0))
            .fold(0.0f32, f32::max);
        assert!(
            mean_err < 0.015 && max_err < 0.05,
            "subdivided cylinder surface error too high: mean={mean_err}, max={max_err}"
        );
    }

    /// Minimal midpoint-only QEM baseline (used solely in unit tests to verify ProbQuadric's
    /// superior surface preservation over discrete midpoint placement).
    fn midpoint_only_decimate(m: &Mesh, ratio: f32) -> Mesh {
        let mut tris: Vec<[u32; 3]> = Vec::new();
        for f in &m.faces {
            m.for_each_face_tri(f, |[a, b, c]| tris.push([f[a], f[b], f[c]]));
        }
        let target = ((tris.len() as f32 * ratio).round() as usize).max(4);
        let mut verts: Vec<DVec3> = m.verts.iter().map(|v| v.as_dvec3()).collect();
        let mut q: Vec<ProbQuadric> = vec![ProbQuadric::ZERO; verts.len()];
        for &t in &tris {
            let tq = ProbQuadric::from_triangle(
                verts[t[0] as usize],
                verts[t[1] as usize],
                verts[t[2] as usize],
                0.0,
                0.0,
            );
            for &vi in &t {
                q[vi as usize].add_assign(&tq);
            }
        }
        let mut vfaces: Vec<Vec<u32>> = vec![Vec::new(); verts.len()];
        for (fi, &t) in tris.iter().enumerate() {
            for &vi in &t {
                vfaces[vi as usize].push(fi as u32);
            }
        }
        let mut deleted = vec![false; tris.len()];
        let mut alive = tris.len();
        let mut gen = vec![0u32; verts.len()];
        let mut heap: BinaryHeap<EdgeCandidate> = BinaryHeap::new();
        let eval_mid = |u: u32,
                        v: u32,
                        verts: &[DVec3],
                        q: &[ProbQuadric],
                        vfaces: &[Vec<u32>],
                        tris: &[[u32; 3]],
                        gen: &[u32]|
         -> Option<EdgeCandidate> {
            if u == v || vfaces[u as usize].is_empty() || vfaces[v as usize].is_empty() {
                return None;
            }
            let mut nu: Vec<u32> = Vec::new();
            let mut sh = 0usize;
            for &fi in &vfaces[u as usize] {
                let t = tris[fi as usize];
                if t.contains(&v) {
                    sh += 1;
                }
                for w in t {
                    if w != u {
                        nu.push(w);
                    }
                }
            }
            if sh != 2 {
                return None;
            }
            nu.sort_unstable();
            nu.dedup();
            let mut nv: Vec<u32> = Vec::new();
            for &fi in &vfaces[v as usize] {
                for w in tris[fi as usize] {
                    if w != v {
                        nv.push(w);
                    }
                }
            }
            nv.sort_unstable();
            nv.dedup();
            let common = nu.iter().filter(|w| nv.binary_search(w).is_ok()).count();
            if common != 2 || (nu.len() <= 3 && nv.len() <= 3) {
                return None;
            }
            let mid = 0.5 * (verts[u as usize] + verts[v as usize]);
            for &fi in vfaces[u as usize].iter().chain(vfaces[v as usize].iter()) {
                let t = tris[fi as usize];
                let h0 = t[0] == u || t[0] == v;
                let h1 = t[1] == u || t[1] == v;
                let h2 = t[2] == u || t[2] == v;
                if (h0 as u8 + h1 as u8 + h2 as u8) >= 2 {
                    continue;
                }
                let v0 = verts[t[0] as usize];
                let v1 = verts[t[1] as usize];
                let v2 = verts[t[2] as usize];
                let p0 = if h0 { mid } else { v0 };
                let p1 = if h1 { mid } else { v1 };
                let p2 = if h2 { mid } else { v2 };
                let orig_n = (v1 - v0).cross(v2 - v0);
                let new_n = (p1 - p0).cross(p2 - p0);
                if new_n.length_squared() <= 1e-20 || orig_n.dot(new_n) <= 0.0 {
                    return None;
                }
            }
            let cq = q[u as usize].add(&q[v as usize]);
            Some(EdgeCandidate {
                cost: cq.eval(mid),
                keep: u,
                drop: v,
                target_pos: mid,
                generation: [gen[u as usize], gen[v as usize]],
                half_edge_snap: false,
            })
        };
        let mut seen = fast_set_with_capacity(tris.len() * 3 / 2);
        for &t in &tris {
            for [a, b] in [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]] {
                let e = ekey(a, b);
                if seen.insert(e) {
                    if let Some(c) = eval_mid(e.0, e.1, &verts, &q, &vfaces, &tris, &gen) {
                        heap.push(c);
                    }
                }
            }
        }
        while alive > target {
            let Some(c) = heap.pop() else { break };
            if c.generation != [gen[c.keep as usize], gen[c.drop as usize]] {
                if let Some(nc) = eval_mid(c.keep, c.drop, &verts, &q, &vfaces, &tris, &gen) {
                    heap.push(nc);
                }
                continue;
            }
            let Some(vc) = eval_mid(c.keep, c.drop, &verts, &q, &vfaces, &tris, &gen) else {
                continue;
            };
            let (u, v) = (vc.keep, vc.drop);
            verts[u as usize] = vc.target_pos;
            let qv = q[v as usize];
            q[u as usize].add_assign(&qv);
            gen[u as usize] += 1;
            gen[v as usize] += 1;
            let vf = std::mem::take(&mut vfaces[v as usize]);
            for fi in vf {
                let f = fi as usize;
                if deleted[f] {
                    continue;
                }
                let old = tris[f];
                for x in &mut tris[f] {
                    if *x == v {
                        *x = u;
                    }
                }
                if tris[f][0] == tris[f][1] || tris[f][1] == tris[f][2] || tris[f][2] == tris[f][0] {
                    deleted[f] = true;
                    alive -= 1;
                    remove_face(&mut vfaces[u as usize], fi);
                    for w in old {
                        if w != u && w != v {
                            remove_face(&mut vfaces[w as usize], fi);
                        }
                    }
                } else if !vfaces[u as usize].contains(&fi) {
                    vfaces[u as usize].push(fi);
                }
            }
            let mut nbs: Vec<u32> = Vec::new();
            for &fi in &vfaces[u as usize] {
                for &w in &tris[fi as usize] {
                    if w != u {
                        nbs.push(w);
                    }
                }
            }
            nbs.sort_unstable();
            nbs.dedup();
            for w in nbs {
                let e = ekey(u, w);
                if let Some(nc) = eval_mid(e.0, e.1, &verts, &q, &vfaces, &tris, &gen) {
                    heap.push(nc);
                }
            }
        }
        let mut out_verts = Vec::new();
        let mut out_faces = Vec::new();
        let mut vmap = vec![u32::MAX; verts.len()];
        for (fi, &t) in tris.iter().enumerate() {
            if deleted[fi] {
                continue;
            }
            let mut map = |vi: u32| {
                let slot = &mut vmap[vi as usize];
                if *slot == u32::MAX {
                    let id = out_verts.len() as u32;
                    out_verts.push(verts[vi as usize].as_vec3());
                    *slot = id;
                    id
                } else {
                    *slot
                }
            };
            let a = map(t[0]);
            let b = map(t[1]);
            let c = map(t[2]);
            out_faces.push(vec![a, b, c]);
        }
        Mesh::new(out_verts, out_faces)
    }

    #[test]
    fn open_grid_simplifies_boundary_smoothly_preserving_outline() {
        let grid = primitives::grid(10, 2.0); // 100 quads = 200 tris, 40 boundary edges
        let before_tris = grid.tri_count();
        assert_eq!(before_tris, 200);

        let out = decimate(&grid, 0.1);
        // Old decimator froze all 40 boundary vertices, leaving >= 40+ boundary edges/tris.
        assert!(
            out.tri_count() <= 26,
            "open grid boundary should simplify cleanly, got {} tris from {before_tris}",
            out.tri_count()
        );

        // Count boundary edges & verify exact square outline [-1, 1] x [-1, 1], z = 0.
        let mut edge_counts: HashMap<(u32, u32), u32> = HashMap::new();
        for f in &out.faces {
            for k in 0..3 {
                *edge_counts.entry(ekey(f[k], f[(k + 1) % 3])).or_insert(0) += 1;
            }
        }
        assert!(
            edge_counts.values().all(|&c| c == 1 || c == 2),
            "open grid must remain strictly 2-manifold with boundary"
        );
        let boundary_edges: Vec<(u32, u32)> = edge_counts
            .iter()
            .filter_map(|(&e, &c)| (c == 1).then_some(e))
            .collect();
        assert!(
            boundary_edges.len() < 20,
            "boundary edge count should simplify far below original 40, got {}",
            boundary_edges.len()
        );

        // Every vertex stays on z = 0 and inside [-1, 1]^2; every boundary vertex lies on |x|=1 or |y|=1.
        for &p in &out.verts {
            assert!(p.z.abs() < 1e-4, "flat grid vertex left z=0: {p}");
            assert!(p.x.abs() <= 1.0 + 1e-4 && p.y.abs() <= 1.0 + 1e-4);
        }
        for &(a, b) in &boundary_edges {
            for vi in [a, b] {
                let p = out.verts[vi as usize];
                let on_border = (p.x.abs() - 1.0).abs() < 1e-3 || (p.y.abs() - 1.0).abs() < 1e-3;
                assert!(on_border, "boundary vertex drifted off square outline: {p}");
            }
        }
        // All 4 square corners preserved!
        for sx in [-1.0f32, 1.0] {
            for sy in [-1.0f32, 1.0] {
                let corner = Vec3::new(sx, sy, 0.0);
                let d = out
                    .verts
                    .iter()
                    .map(|&v| v.distance(corner))
                    .fold(f32::INFINITY, f32::min);
                assert!(d < 1e-3, "grid corner {corner:?} drifted by {d}");
            }
        }
        assert_no_uv_foldovers(&grid, &out);
    }

    #[test]
    fn uv_vcolors_seams_materials_sharp_groups_preserved() {
        // Build an 8x8 open grid split into 2 materials (x < 0 -> slot 0, x >= 0 -> slot 1),
        // with a UV seam down x = 0 (left UV u in [0, 0.4], right UV u in [0.6, 1.0]),
        // explicit seams + sharp edges along x = 0, smooth vertex colors, and a vertex group.
        let mut m = primitives::grid(8, 2.0);
        m.smooth = true;
        let nv = m.verts.len();
        m.vcolors = m
            .verts
            .iter()
            .map(|p| {
                [
                    ((p.x + 1.0) * 0.5).clamp(0.0, 1.0),
                    ((p.y + 1.0) * 0.5).clamp(0.0, 1.0),
                    0.25,
                    1.0,
                ]
            })
            .collect();

        // Assign material slot 0 for left half (x < 0) and slot 1 for right half (x >= 0),
        // and separate UV islands with a gap [0.4, 0.6] so any cross-seam bleed is instantly detectable!
        let mut left_faces = Vec::new();
        let mut right_faces = Vec::new();
        for (fi, f) in m.faces.iter().enumerate() {
            let cx: f32 = f.iter().map(|&vi| m.verts[vi as usize].x).sum::<f32>() / f.len() as f32;
            let is_right = cx > 0.0;
            if is_right {
                right_faces.push(fi);
            } else {
                left_faces.push(fi);
            }
            for (k, &vi) in f.iter().enumerate() {
                let p = m.verts[vi as usize];
                let u_raw = (p.x + 1.0) * 0.5; // 0..1
                let u = if is_right {
                    0.6 + (u_raw - 0.5) * 0.8 // [0.6, 1.0]
                } else {
                    u_raw * 0.8 // [0.0, 0.4]
                };
                let v = (p.y + 1.0) * 0.5;
                m.uvs[fi][k] = Vec2::new(u, v);
            }
        }
        m.assign_material_to_faces(&right_faces, 1);

        // Mark centerline edges (x == 0) as both explicit seam and sharp edge.
        for f in &m.faces {
            for k in 0..f.len() {
                let a = f[k];
                let b = f[(k + 1) % f.len()];
                if m.verts[a as usize].x.abs() < 1e-4 && m.verts[b as usize].x.abs() < 1e-4 {
                    m.seams.insert(ekey(a, b));
                    m.sharp_edges.insert(ekey(a, b));
                }
            }
        }

        // Add a vertex group covering the top half (y >= 0).
        let gi = m.add_vertex_group("TopHalf");
        let top_verts: std::collections::HashSet<u32> = (0..nv as u32)
            .filter(|&vi| m.verts[vi as usize].y >= -1e-4)
            .collect();
        m.group_assign(gi, &top_verts, 0.75);

        let before = m.tri_count();
        let out = decimate(&m, 0.35);

        assert!(out.tri_count() < before, "mesh should simplify");
        assert!(out.smooth, "smooth flag must be preserved");
        assert_eq!(out.uvs.len(), out.faces.len());
        assert_eq!(out.vcolors.len(), out.verts.len());
        assert_eq!(out.face_materials.len(), out.faces.len());
        assert!(!out.seams.is_empty(), "explicit seams must survive decimation");
        assert!(!out.sharp_edges.is_empty(), "sharp edges must survive decimation");
        assert_eq!(out.vertex_groups.len(), 1);
        assert_eq!(out.vertex_groups[0].name, "TopHalf");
        assert!(!out.vertex_groups[0].weights.is_empty());
        assert!(out
            .vertex_groups[0]
            .weights
            .keys()
            .all(|&vi| (vi as usize) < out.verts.len()));

        // Zero UV foldovers.
        assert_no_uv_foldovers(&m, &out);

        // Zero material bleed and zero UV cross-seam bleed!
        let mut count_mat0 = 0usize;
        let mut count_mat1 = 0usize;
        for (fi, f) in out.faces.iter().enumerate() {
            let mat = out.face_material(fi);
            let cx: f32 = f.iter().map(|&vi| out.verts[vi as usize].x).sum::<f32>() / 3.0;
            if mat == 0 {
                count_mat0 += 1;
                assert!(cx <= 1e-3, "mat 0 face crossed x=0 border: cx={cx}");
                for &uv in &out.uvs[fi] {
                    assert!(
                        uv.x <= 0.4 + 1e-3,
                        "UV bleed into left island on face {fi}: uv={uv:?}"
                    );
                }
            } else {
                assert_eq!(mat, 1);
                count_mat1 += 1;
                assert!(cx >= -1e-3, "mat 1 face crossed x=0 border: cx={cx}");
                for &uv in &out.uvs[fi] {
                    assert!(
                        uv.x >= 0.6 - 1e-3,
                        "UV bleed into right island on face {fi}: uv={uv:?}"
                    );
                }
            }
        }
        assert!(count_mat0 > 0 && count_mat1 > 0);

        // Vertex colors match linear ramp accurately.
        for (vi, &p) in out.verts.iter().enumerate() {
            let c = out.vcolors[vi];
            let exp_r = ((p.x + 1.0) * 0.5).clamp(0.0, 1.0);
            let exp_g = ((p.y + 1.0) * 0.5).clamp(0.0, 1.0);
            assert!(
                (c[0] - exp_r).abs() < 0.02 && (c[1] - exp_g).abs() < 0.02,
                "vcolor drifted at {p}: got {c:?}, expected ({exp_r}, {exp_g})"
            );
        }

        // All surviving seam & sharp edges lie along x = 0 and reference valid vertex indices.
        for &(a, b) in &out.seams {
            assert!((a as usize) < out.verts.len() && (b as usize) < out.verts.len());
            assert!(out.verts[a as usize].x.abs() < 1e-3 && out.verts[b as usize].x.abs() < 1e-3);
        }
        for &(a, b) in &out.sharp_edges {
            assert!((a as usize) < out.verts.len() && (b as usize) < out.verts.len());
            assert!(out.verts[a as usize].x.abs() < 1e-3 && out.verts[b as usize].x.abs() < 1e-3);
        }
    }

    #[test]
    fn vcolors_only_and_large_world_translation_invariance() {
        // Test vcolors without UVs + mesh translated far from origin (10000, -25000, 5000).
        let mut m = primitives::uv_sphere(20, 12, 1.0);
        m.uvs.clear();
        m.vcolors = m
            .verts
            .iter()
            .map(|p| [(p.z * 0.5 + 0.5).clamp(0.0, 1.0), 0.2, 0.8, 1.0])
            .collect();
        let offset = Vec3::new(10_000.0, -25_000.0, 5_000.0);
        for v in &mut m.verts {
            *v += offset;
        }
        let out = decimate(&m, 0.4);
        assert!(out.uvs.is_empty());
        assert_eq!(out.vcolors.len(), out.verts.len());
        let mean_err: f32 = out
            .verts
            .iter()
            .map(|&p| ((p - offset).length() - 1.0).abs())
            .sum::<f32>()
            / out.verts.len() as f32;
        assert!(mean_err < 0.01, "far-translated sphere error too large: {mean_err}");
        for (vi, &p) in out.verts.iter().enumerate() {
            let exp_r = (((p - offset).z) * 0.5 + 0.5).clamp(0.0, 1.0);
            assert!((out.vcolors[vi][0] - exp_r).abs() < 0.05);
        }
    }

    #[test]
    fn benchmark_5k_sphere_and_cylinder_speed_and_error() {
        // 1. 5,040-tri UV sphere (72 x 36)
        let sphere = primitives::uv_sphere(72, 36, 1.0);
        let s_before = sphere.tri_count();
        assert!(s_before >= 5000, "expected >= 5000 tris, got {s_before}");

        let t0 = Instant::now();
        let s_out = decimate(&sphere, 0.25);
        let s_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let s_mean_err: f64 = s_out
            .verts
            .iter()
            .map(|v| (v.length() as f64 - 1.0).abs())
            .sum::<f64>()
            / s_out.verts.len() as f64;
        let s_max_err: f64 = s_out
            .verts
            .iter()
            .map(|v| (v.length() as f64 - 1.0).abs())
            .fold(0.0f64, f64::max);

        // 2. 5,120-tri ico_sphere (subdiv 4, per-face smart UVs)
        let ico = primitives::ico_sphere(4, 1.0);
        let i_before = ico.tri_count();
        assert_eq!(i_before, 5120);
        let t1 = Instant::now();
        let i_out = decimate(&ico, 0.25);
        let i_ms = t1.elapsed().as_secs_f64() * 1000.0;
        let i_mean_err: f64 = i_out
            .verts
            .iter()
            .map(|v| (v.length() as f64 - 1.0).abs())
            .sum::<f64>()
            / i_out.verts.len() as f64;
        let i_max_err: f64 = i_out
            .verts
            .iter()
            .map(|v| (v.length() as f64 - 1.0).abs())
            .fold(0.0f64, f64::max);

        // 3. 5,184-tri subdivided cylinder (108 segments, 2x linear subdivide)
        let cyl = primitives::cylinder(108, 1.0, 2.0)
            .subdivide(false)
            .subdivide(false);
        let c_before = cyl.tri_count();
        assert!(c_before >= 5000, "expected >= 5000 tris for cylinder, got {c_before}");
        let t2 = Instant::now();
        let c_out = decimate(&cyl, 0.25);
        let c_ms = t2.elapsed().as_secs_f64() * 1000.0;
        let c_mean_err: f64 = c_out
            .verts
            .iter()
            .map(|&v| dist_to_cylinder_surface(v, 1.0, 1.0) as f64)
            .sum::<f64>()
            / c_out.verts.len() as f64;
        let c_max_err: f64 = c_out
            .verts
            .iter()
            .map(|&v| dist_to_cylinder_surface(v, 1.0, 1.0) as f64)
            .fold(0.0f64, f64::max);

        println!(
            "[BENCH] uv_sphere:  {s_before} -> {} tris in {s_ms:.1} ms | err mean={s_mean_err:.5}, max={s_max_err:.5}",
            s_out.tri_count()
        );
        println!(
            "[BENCH] ico_sphere: {i_before} -> {} tris in {i_ms:.1} ms | err mean={i_mean_err:.5}, max={i_max_err:.5}",
            i_out.tri_count()
        );
        println!(
            "[BENCH] cylinder:   {c_before} -> {} tris in {c_ms:.1} ms | err mean={c_mean_err:.5}, max={c_max_err:.5}",
            c_out.tri_count()
        );

        assert!(s_out.tri_count() <= (s_before as f32 * 0.30) as usize);
        assert!(i_out.tri_count() <= (i_before as f32 * 0.30) as usize);
        assert!(c_out.tri_count() <= (c_before as f32 * 0.30) as usize);
        assert!(s_mean_err < 0.01 && s_max_err < 0.03, "sphere radial error too high");
        assert!(i_mean_err < 0.01 && i_max_err < 0.03, "ico sphere radial error too high");
        assert!(c_mean_err < 0.01 && c_max_err < 0.03, "cylinder surface error too high");
        assert!(s_ms < 2000.0 && i_ms < 2000.0 && c_ms < 2000.0, "5k decimation too slow");
        assert_no_uv_foldovers(&sphere, &s_out);
        assert_eq!(i_out.uvs.len(), i_out.faces.len());
        assert_eq!(c_out.uvs.len(), c_out.faces.len());
    }
}
