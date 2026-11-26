//! Mesh decimation / polygon reduction using Quadric Error Metrics (QEM).
//!
//! Iterative edge collapses with topology and normal checks. Boundary and UV
//! seam vertices stay fixed; the requested ratio is a best-effort target.
//! Lightweight and non-recursive for responsive execution on mobile devices.

use crate::mesh::Mesh;
use glam::{Vec2, Vec3};
use std::collections::{BinaryHeap, HashMap, HashSet};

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

/// Simplify `mesh` down to `ratio` of its original triangle count (0.01 to 1.0).
/// A ratio >= 0.999 returns the mesh unchanged.
pub fn decimate(m: &Mesh, ratio: f32) -> Mesh {
    if !ratio.is_finite() || ratio >= 0.999 || m.faces.len() < 8 {
        return m.clone();
    }
    let ratio = ratio.clamp(0.01, 1.0);

    // 1. Flatten all faces to triangles
    let mut tris: Vec<[u32; 3]> = Vec::new();
    let mut tri_uvs: Vec<[Vec2; 3]> = Vec::new();
    let has_uvs = !m.uvs.is_empty();

    for (fi, f) in m.faces.iter().enumerate() {
        if f.len() < 3 {
            continue;
        }
        for k in 1..f.len().saturating_sub(1) {
            tris.push([f[0], f[k], f[k + 1]]);
            if has_uvs {
                tri_uvs.push([
                    m.uv_corner(fi, 0),
                    m.uv_corner(fi, k),
                    m.uv_corner(fi, k + 1),
                ]);
            }
        }
    }

    if tris.len() < 4 {
        return m.clone();
    }

    let target_tris = ((tris.len() as f32 * ratio).round() as usize).max(4);
    if tris.len() <= target_tris {
        return m.clone();
    }

    let mut verts = m.verts.clone();
    // Keep seams fixed rather than averaging unrelated UV islands.
    let mut locked = vec![false; verts.len()];
    let mut vert_uvs: Vec<Option<Vec2>> = vec![None; verts.len()];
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

    // 2. Vertex incident faces
    let num_verts = verts.len();
    let mut vert_faces: Vec<HashSet<usize>> = vec![HashSet::new(); num_verts];
    for (ti, t) in tris.iter().enumerate() {
        for &vi in t {
            if (vi as usize) < num_verts {
                vert_faces[vi as usize].insert(ti);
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

    // 4. Boundary penalty quadrics to preserve mesh borders
    let mut edge_counts: HashMap<(u32, u32), usize> = HashMap::new();
    for t in &tris {
        for i in 0..3 {
            let a = t[i];
            let b = t[(i + 1) % 3];
            *edge_counts.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    for (&(a, b), &count) in &edge_counts {
        if count == 1 {
            locked[a as usize] = true;
            locked[b as usize] = true;
            let va = verts[a as usize];
            let vb = verts[b as usize];
            let edge_dir = (vb - va).normalize_or_zero();
            if edge_dir.length_squared() > 0.5 {
                // Find face normal for this boundary edge
                let mut fnorm = Vec3::Z;
                for &fi in &vert_faces[a as usize] {
                    if vert_faces[b as usize].contains(&fi) {
                        let t = tris[fi];
                        let fn_cand = (verts[t[1] as usize] - verts[t[0] as usize])
                            .cross(verts[t[2] as usize] - verts[t[0] as usize])
                            .normalize_or_zero();
                        if fn_cand.length_squared() > 0.5 {
                            fnorm = fn_cand;
                            break;
                        }
                    }
                }
                let border_norm = edge_dir.cross(fnorm).normalize_or_zero();
                if border_norm.length_squared() > 0.5 {
                    let d = -border_norm.dot(va);
                    let mut bq = SymMat::plane(border_norm, d);
                    // Weight boundary preservation heavily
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
    let mut heap = BinaryHeap::new();

    let evaluate_edge = |u: u32,
                         v: u32,
                         verts: &[Vec3],
                         quadrics: &[SymMat],
                         vert_faces: &[HashSet<usize>],
                         tris: &[[u32; 3]],
                         vert_gen: &[u32]|
     -> Option<EdgeCandidate> {
        if u == v
            || locked[u as usize]
            || locked[v as usize]
            || vert_faces[u as usize].is_empty()
            || vert_faces[v as usize].is_empty()
        {
            return None;
        }
        // Link condition: collapsing an edge must not pinch the surface or
        // create duplicate faces (including a tetrahedron’s last four faces).
        let neighbours = |v: u32| -> HashSet<u32> {
            vert_faces[v as usize]
                .iter()
                .flat_map(|&fi| tris[fi])
                .filter(|&w| w != v)
                .collect()
        };
        let nu = neighbours(u);
        let nv = neighbours(v);
        let shared: Vec<_> = vert_faces[u as usize]
            .intersection(&vert_faces[v as usize])
            .copied()
            .collect();
        if shared.len() != 2 || nu.intersection(&nv).count() != 2 {
            return None;
        }
        if nu.len() <= 3 && nv.len() <= 3 {
            return None;
        }
        let pu = verts[u as usize];
        let pv = verts[v as usize];
        let mut q = quadrics[u as usize];
        q.add(&quadrics[v as usize]);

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

        // Check if collapse would flip any adjacent triangle
        for &fi in vert_faces[u as usize].union(&vert_faces[v as usize]) {
            let t = tris[fi];
            if (t[0] == u || t[0] == v) && (t[1] == u || t[1] == v)
                || (t[1] == u || t[1] == v) && (t[2] == u || t[2] == v)
                || (t[2] == u || t[2] == v) && (t[0] == u || t[0] == v)
            {
                // Triangle will become degenerate (removed), ignore
                continue;
            }
            let p0 = if t[0] == u || t[0] == v {
                best_p
            } else {
                verts[t[0] as usize]
            };
            let p1 = if t[1] == u || t[1] == v {
                best_p
            } else {
                verts[t[1] as usize]
            };
            let p2 = if t[2] == u || t[2] == v {
                best_p
            } else {
                verts[t[2] as usize]
            };
            let orig_n = (verts[t[1] as usize] - verts[t[0] as usize])
                .cross(verts[t[2] as usize] - verts[t[0] as usize]);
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
            generation: [vert_gen[u as usize], vert_gen[v as usize]],
        })
    };

    let mut seen_edges = HashSet::new();
    for t in &tris {
        for i in 0..3 {
            let a = t[i];
            let b = t[(i + 1) % 3];
            let edge = (a.min(b), a.max(b));
            if seen_edges.insert(edge) {
                if let Some(cand) = evaluate_edge(
                    edge.0,
                    edge.1,
                    &verts,
                    &quadrics,
                    &vert_faces,
                    &tris,
                    &vert_gen,
                ) {
                    heap.push(cand);
                }
            }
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
            if let Some(new_cand) =
                evaluate_edge(u, v, &verts, &quadrics, &vert_faces, &tris, &vert_gen)
            {
                heap.push(new_cand);
            }
            continue;
        }

        // Re-check inversion with current state
        let Some(valid_cand) =
            evaluate_edge(u, v, &verts, &quadrics, &vert_faces, &tris, &vert_gen)
        else {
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
        for fi in v_faces {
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
                vert_faces[u as usize].remove(&fi);
                for w in old {
                    vert_faces[w as usize].remove(&fi);
                }
            } else {
                vert_faces[u as usize].insert(fi);
            }
        }

        // Re-insert neighbour edges into heap
        let mut neighbours = HashSet::new();
        for &fi in &vert_faces[u as usize] {
            if !deleted_tris[fi] {
                for &w in &tris[fi] {
                    if w != u {
                        neighbours.insert(w);
                    }
                }
            }
        }
        for w in neighbours {
            let edge = (u.min(w), u.max(w));
            if let Some(new_cand) = evaluate_edge(
                edge.0,
                edge.1,
                &verts,
                &quadrics,
                &vert_faces,
                &tris,
                &vert_gen,
            ) {
                heap.push(new_cand);
            }
        }
    }

    // 7. Rebuild final mesh
    let mut final_verts = Vec::new();
    let mut final_faces = Vec::new();
    let mut final_uvs = Vec::new();
    let mut vert_map: HashMap<u32, u32> = HashMap::new();

    let get_or_map = |vi: u32,
                      final_verts: &mut Vec<Vec3>,
                      vert_map: &mut HashMap<u32, u32>,
                      verts: &[Vec3]|
     -> u32 {
        *vert_map.entry(vi).or_insert_with(|| {
            let new_id = final_verts.len() as u32;
            final_verts.push(verts[vi as usize]);
            new_id
        })
    };

    for (_fi, t) in tris.iter().enumerate() {
        if deleted_tris[_fi] {
            continue;
        }
        let a = t[0];
        let b = t[1];
        let c = t[2];
        if a == b || b == c || c == a {
            continue;
        }
        let fa = get_or_map(a, &mut final_verts, &mut vert_map, &verts);
        let fb = get_or_map(b, &mut final_verts, &mut vert_map, &verts);
        let fc = get_or_map(c, &mut final_verts, &mut vert_map, &verts);
        final_faces.push(vec![fa, fb, fc]);
        if has_uvs {
            let mut uv = tri_uvs[_fi];
            for k in 0..3 {
                if !locked[t[k] as usize] {
                    uv[k] = vert_uvs[t[k] as usize].unwrap();
                }
            }
            final_uvs.push(uv.to_vec());
        }
    }

    let mut out = Mesh {
        verts: final_verts,
        faces: final_faces,
        smooth: m.smooth,
        uvs: final_uvs,
        sculpt_mask: Vec::new(),
        ..Default::default()
    };
    out.remove_loose();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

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
