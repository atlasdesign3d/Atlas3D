//! Mesh decimation / polygon reduction using Quadric Error Metrics (QEM).
//!
//! Iterative edge collapses with topology and normal checks. Boundary and UV
//! seam vertices stay fixed; the requested ratio is a best-effort target.
//! Lightweight and non-recursive for responsive execution on mobile devices.

use crate::mesh::{ekey, fast_map_with_capacity, FastHashMap, Mesh};
use glam::{Vec2, Vec3};
use std::collections::BinaryHeap;

#[derive(Clone, Copy, Debug, Default)]
struct SymMat {
    pub m: [f64; 10],
}

impl SymMat {
    #[inline]
    pub fn plane(n: Vec3, d: f32) -> Self {
        let x = n.x as f64;
        let y = n.y as f64;
        let z = n.z as f64;
        let w = d as f64;
        Self {
            m: [
                x * x,
                x * y,
                x * z,
                x * w,
                y * y,
                y * z,
                y * w,
                z * z,
                z * w,
                w * w,
            ],
        }
    }

    #[inline]
    pub fn add(&mut self, o: &SymMat) {
        for i in 0..10 {
            self.m[i] += o.m[i];
        }
    }

    #[inline]
    pub fn evaluate(&self, p: Vec3) -> f64 {
        let x = p.x as f64;
        let y = p.y as f64;
        let z = p.z as f64;
        let m = &self.m;
        m[0] * x * x
            + 2.0 * m[1] * x * y
            + 2.0 * m[2] * x * z
            + 2.0 * m[3] * x
            + m[4] * y * y
            + 2.0 * m[5] * y * z
            + 2.0 * m[6] * y
            + m[7] * z * z
            + 2.0 * m[8] * z
            + m[9]
    }
}

#[derive(Clone, Copy, PartialEq)]
struct EdgeCandidate {
    cost: f32,
    u: u32,
    v: u32,
    target_pos: Vec3,
    generation: [u32; 2],
}

impl Eq for EdgeCandidate {}

impl PartialOrd for EdgeCandidate {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for EdgeCandidate {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // Min-heap: lower cost has higher priority
        other
            .cost
            .total_cmp(&self.cost)
            .then_with(|| self.u.cmp(&other.u))
            .then_with(|| self.v.cmp(&other.v))
            .then_with(|| self.generation.cmp(&other.generation))
    }
}

#[inline]
fn remove_face(list: &mut Vec<u32>, fi: u32) {
    if let Some(pos) = list.iter().position(|&x| x == fi) {
        list.swap_remove(pos);
    }
}

struct EvalScratch {
    nu: Vec<u32>,
    nv: Vec<u32>,
    nb: Vec<u32>,
}

/// Simplify `mesh` down to `ratio` of its original triangle count (0.01 to 1.0).
/// A ratio >= 0.999 returns the mesh unchanged.
pub fn decimate(m: &Mesh, ratio: f32) -> Mesh {
    if !ratio.is_finite() || ratio >= 0.999 || m.faces.len() < 8 {
        return m.clone();
    }
    let ratio = ratio.clamp(0.01, 1.0);

    // 1. Flatten all faces to triangles (using ear-clipping for concave faces)
    let est_tris = m.tri_count();
    let mut tris: Vec<[u32; 3]> = Vec::with_capacity(est_tris);
    let has_uvs = !m.uvs.is_empty();
    let has_fm = m.has_face_materials();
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
            tris.push([f[i0], f[i1], f[i2]]);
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

    let mut verts = m.verts.clone();
    let num_verts = verts.len();
    // Keep seams fixed rather than averaging unrelated UV islands.
    let mut locked = vec![false; num_verts];
    let mut vert_uvs: Vec<Option<Vec2>> = if has_uvs { vec![None; num_verts] } else { Vec::new() };
    if has_uvs {
        for (t, uv) in tris.iter().zip(&tri_uvs) {
            for k in 0..3 {
                let v = t[k] as usize;
                if vert_uvs[v].is_some_and(|old| old.distance_squared(uv[k]) > 1e-10) {
                    locked[v] = true;
                }
                vert_uvs[v].get_or_insert(uv[k]);
            }
        }
    }

    // 2. Vertex incident faces (compact Vec<u32> per vertex instead of HashSet<usize>)
    let mut deg = vec![0u32; num_verts];
    for t in &tris {
        for &vi in t {
            if (vi as usize) < num_verts {
                deg[vi as usize] += 1;
            }
        }
    }
    let mut vert_faces: Vec<Vec<u32>> = deg.iter().map(|&d| Vec::with_capacity(d as usize)).collect();
    for (ti, t) in tris.iter().enumerate() {
        let ti32 = ti as u32;
        for &vi in t {
            let idx = vi as usize;
            if idx < num_verts && vert_faces[idx].last() != Some(&ti32) {
                vert_faces[idx].push(ti32);
            }
        }
    }

    // 3. Compute initial quadrics per vertex
    let mut quadrics = vec![SymMat::default(); num_verts];
    for t in &tris {
        let va = verts[t[0] as usize];
        let vb = verts[t[1] as usize];
        let vc = verts[t[2] as usize];
        let n = (vb - va).cross(vc - va);
        let len = n.length();
        if len > 1e-12 {
            let norm = n / len;
            let d = -norm.dot(va);
            let q = SymMat::plane(norm, d);
            for &vi in t {
                quadrics[vi as usize].add(&q);
            }
        }
    }

    // 4. Count edges once (used for both boundary penalties and initial heap)
    let est_edges = tris.len() * 3 / 2 + 16;
    let mut edge_counts: FastHashMap<(u32, u32), (u32, u32)> = fast_map_with_capacity(est_edges);
    let mut unique_edges: Vec<(u32, u32)> = Vec::with_capacity(est_edges);
    for (ti, t) in tris.iter().enumerate() {
        let ti32 = ti as u32;
        for [a, b] in [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]] {
            let edge = ekey(a, b);
            let entry = edge_counts.entry(edge).or_insert_with(|| {
                unique_edges.push(edge);
                (0, ti32)
            });
            entry.0 += 1;
        }
    }
    for &(a, b) in &unique_edges {
        let (count, fi) = edge_counts[&(a, b)];
        if count == 1 {
            locked[a as usize] = true;
            locked[b as usize] = true;
            let va = verts[a as usize];
            let vb = verts[b as usize];
            let edge_dir = (vb - va).normalize_or_zero();
            if edge_dir.length_squared() > 0.5 {
                let t = tris[fi as usize];
                let fnorm = (verts[t[1] as usize] - verts[t[0] as usize])
                    .cross(verts[t[2] as usize] - verts[t[0] as usize])
                    .normalize_or_zero();
                let fnorm = if fnorm.length_squared() > 0.5 { fnorm } else { Vec3::Z };
                let border_norm = edge_dir.cross(fnorm).normalize_or_zero();
                if border_norm.length_squared() > 0.5 {
                    let d = -border_norm.dot(va);
                    let mut bq = SymMat::plane(border_norm, d);
                    for val in &mut bq.m {
                        *val *= 1000.0;
                    }
                    quadrics[a as usize].add(&bq);
                    quadrics[b as usize].add(&bq);
                }
            }
        }
    }

    // 5. Build candidate collapses
    let mut vert_gen = vec![0u32; num_verts];
    let mut heap = BinaryHeap::with_capacity(unique_edges.len());
    let mut scratch = EvalScratch {
        nu: Vec::with_capacity(32),
        nv: Vec::with_capacity(32),
        nb: Vec::with_capacity(32),
    };

    #[allow(clippy::too_many_arguments)]
    fn evaluate_edge(
        u: u32,
        v: u32,
        verts: &[Vec3],
        locked: &[bool],
        quadrics: &[SymMat],
        vert_faces: &[Vec<u32>],
        tris: &[[u32; 3]],
        vert_gen: &[u32],
        scratch: &mut EvalScratch,
    ) -> Option<EdgeCandidate> {
        let ui = u as usize;
        let vi = v as usize;
        if u == v
            || locked[ui]
            || locked[vi]
            || vert_faces[ui].is_empty()
            || vert_faces[vi].is_empty()
        {
            return None;
        }
        // Link condition: collapsing an edge must not pinch the surface or
        // create duplicate faces (including a tetrahedron's last four faces).
        scratch.nu.clear();
        let mut shared_faces = 0u32;
        for &fi in &vert_faces[ui] {
            let t = tris[fi as usize];
            let mut has_v = false;
            for w in t {
                if w == v {
                    has_v = true;
                }
                if w != u {
                    scratch.nu.push(w);
                }
            }
            if has_v {
                shared_faces += 1;
            }
        }
        if shared_faces != 2 {
            return None;
        }
        scratch.nu.sort_unstable();
        scratch.nu.dedup();

        scratch.nv.clear();
        for &fi in &vert_faces[vi] {
            for w in tris[fi as usize] {
                if w != v {
                    scratch.nv.push(w);
                }
            }
        }
        scratch.nv.sort_unstable();
        scratch.nv.dedup();
        if scratch.nu.len() <= 3 && scratch.nv.len() <= 3 {
            return None;
        }

        // Count common neighbours via two-pointer scan on sorted slices.
        let (mut i, mut j, mut common) = (0usize, 0usize, 0u32);
        while i < scratch.nu.len() && j < scratch.nv.len() {
            match scratch.nu[i].cmp(&scratch.nv[j]) {
                std::cmp::Ordering::Equal => {
                    common += 1;
                    if common > 2 {
                        return None;
                    }
                    i += 1;
                    j += 1;
                }
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
            }
        }
        if common != 2 {
            return None;
        }

        let pu = verts[ui];
        let pv = verts[vi];
        let mut q = quadrics[ui];
        q.add(&quadrics[vi]);

        // Candidate positions: u, v, midpoint
        let p_mid = (pu + pv) * 0.5;
        let cands = [pu, pv, p_mid];
        let mut best_p = p_mid;
        let mut best_cost = f64::MAX;
        for cand in cands {
            let cost = q.evaluate(cand);
            if cost < best_cost {
                best_cost = cost;
                best_p = cand;
            }
        }

        // Check if collapse would flip any adjacent triangle (skipping the 2 shared ones).
        for &fi in vert_faces[ui].iter().chain(vert_faces[vi].iter()) {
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
            let p0 = if h0 { best_p } else { v0 };
            let p1 = if h1 { best_p } else { v1 };
            let p2 = if h2 { best_p } else { v2 };
            let orig_n = (v1 - v0).cross(v2 - v0);
            let new_n = (p1 - p0).cross(p2 - p0);
            if new_n.length_squared() < 1e-16 || orig_n.dot(new_n) <= 0.0 {
                return None;
            }
        }

        Some(EdgeCandidate {
            cost: best_cost as f32,
            u,
            v,
            target_pos: best_p,
            generation: [vert_gen[ui], vert_gen[vi]],
        })
    }

    for &(a, b) in &unique_edges {
        if let Some(cand) = evaluate_edge(
            a,
            b,
            &verts,
            &locked,
            &quadrics,
            &vert_faces,
            &tris,
            &vert_gen,
            &mut scratch,
        ) {
            heap.push(cand);
        }
    }

    let mut current_tris = tris.len();
    let mut deleted_tris = vec![false; tris.len()];

    // 6. Iterative edge collapses
    while current_tris > target_tris {
        let Some(cand) = heap.pop() else {
            break;
        };

        let u = cand.u;
        let v = cand.v;
        if u == v {
            continue;
        }

        if cand.generation != [vert_gen[u as usize], vert_gen[v as usize]] {
            // Outdated edge candidate, re-evaluate
            if let Some(new_cand) = evaluate_edge(
                u,
                v,
                &verts,
                &locked,
                &quadrics,
                &vert_faces,
                &tris,
                &vert_gen,
                &mut scratch,
            ) {
                heap.push(new_cand);
            }
            continue;
        }

        // Re-check inversion with current state
        let Some(valid_cand) = evaluate_edge(
            u,
            v,
            &verts,
            &locked,
            &quadrics,
            &vert_faces,
            &tris,
            &vert_gen,
            &mut scratch,
        ) else {
            continue;
        };

        // Collapse v into u
        verts[u as usize] = valid_cand.target_pos;
        let q = quadrics[v as usize];
        quadrics[u as usize].add(&q);
        vert_gen[u as usize] += 1;
        vert_gen[v as usize] += 1;

        if has_uvs {
            vert_uvs[u as usize] =
                Some((vert_uvs[u as usize].unwrap() + vert_uvs[v as usize].unwrap()) * 0.5);
        }

        let v_faces = std::mem::take(&mut vert_faces[v as usize]);
        for fi32 in v_faces {
            let fi = fi32 as usize;
            if deleted_tris[fi] {
                continue;
            }
            let old = tris[fi];
            let t = &mut tris[fi];
            for index in t.iter_mut() {
                if *index == v {
                    *index = u;
                }
            }
            if t[0] == t[1] || t[1] == t[2] || t[2] == t[0] {
                deleted_tris[fi] = true;
                current_tris = current_tris.saturating_sub(1);
                remove_face(&mut vert_faces[u as usize], fi32);
                for w in old {
                    if w != u && w != v {
                        remove_face(&mut vert_faces[w as usize], fi32);
                    }
                }
            } else if !vert_faces[u as usize].contains(&fi32) {
                vert_faces[u as usize].push(fi32);
            }
        }

        // Re-insert neighbour edges into heap
        scratch.nb.clear();
        for &fi32 in &vert_faces[u as usize] {
            if !deleted_tris[fi32 as usize] {
                for &w in &tris[fi32 as usize] {
                    if w != u {
                        scratch.nb.push(w);
                    }
                }
            }
        }
        scratch.nb.sort_unstable();
        scratch.nb.dedup();
        let nb_len = scratch.nb.len();
        for k in 0..nb_len {
            let w = scratch.nb[k];
            let edge = ekey(u, w);
            if let Some(new_cand) = evaluate_edge(
                edge.0,
                edge.1,
                &verts,
                &locked,
                &quadrics,
                &vert_faces,
                &tris,
                &vert_gen,
                &mut scratch,
            ) {
                heap.push(new_cand);
            }
        }
    }

    // 7. Rebuild final mesh (flat vertex remap array, zero loose vertices)
    let mut final_verts = Vec::with_capacity(num_verts.min(current_tris * 2));
    let mut final_faces = Vec::with_capacity(current_tris);
    let mut final_uvs = if has_uvs { Vec::with_capacity(current_tris) } else { Vec::new() };
    let mut final_mats = if has_fm { Vec::with_capacity(current_tris) } else { Vec::new() };
    let mut vert_map = vec![u32::MAX; num_verts];

    for (fi, t) in tris.iter().enumerate() {
        if deleted_tris[fi] {
            continue;
        }
        let [a, b, c] = *t;
        if a == b || b == c || c == a {
            continue;
        }
        let mut map_v = |vi: u32| -> u32 {
            let slot = &mut vert_map[vi as usize];
            if *slot == u32::MAX {
                let id = final_verts.len() as u32;
                final_verts.push(verts[vi as usize]);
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
            let mut uv = tri_uvs[fi];
            for k in 0..3 {
                if !locked[t[k] as usize] {
                    uv[k] = vert_uvs[t[k] as usize].unwrap();
                }
            }
            final_uvs.push(uv.to_vec());
        }
        if has_fm {
            final_mats.push(tri_mats[fi]);
        }
    }

    let mut out = Mesh {
        verts: final_verts,
        faces: final_faces,
        smooth: m.smooth,
        uvs: final_uvs,
        sculpt_mask: Vec::new(),
        face_materials: final_mats,
        ..Default::default()
    };
    out.compact_face_materials();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;
    use std::collections::HashMap;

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
        // Verify no degenerate faces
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
}
