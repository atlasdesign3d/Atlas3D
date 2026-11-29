//! Polygon mesh (n-gons) and the edit operations used by Edit Mode.
//!
//! Coordinates are Z-up like Blender. Faces are counter-clockwise when seen
//! from the outside.

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use crate::mesh_ops::VertexGroup;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mesh {
    pub verts: Vec<Vec3>,
    pub faces: Vec<Vec<u32>>,
    /// Smooth shading (averaged normals) instead of flat faces.
    #[serde(default)]
    pub smooth: bool,
    /// Per-face-corner UVs, parallel to `faces` (`uvs[i][k]` is the UV of
    /// corner `k` of face `i`). Empty means "no UVs". See `uv.rs`.
    #[serde(default)]
    pub uvs: Vec<Vec<glam::Vec2>>,
    /// Sculpt mask per vertex (0 = free, 1 = locked). Empty means "no mask".
    #[serde(default)]
    pub sculpt_mask: Vec<f32>,
    /// UV seam edges (sorted vertex pairs), see `mesh_ops.rs`.
    #[serde(default)]
    pub seams: BTreeSet<(u32, u32)>,
    /// Sharp edges (sorted vertex pairs).
    #[serde(default)]
    pub sharp_edges: BTreeSet<(u32, u32)>,
    /// Named vertex groups with per-vertex weights.
    #[serde(default)]
    pub vertex_groups: Vec<VertexGroup>,
    /// Vertex colors (RGBA, 0..1, display values like a texture). Empty
    /// means "no colors" (white). See `paint.rs`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vcolors: Vec<[f32; 4]>,
}

/// Shared, copy-on-write mesh. Cloning a scene (undo history) is cheap.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MeshRef(pub Arc<Mesh>);

impl PartialEq for MeshRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
    }
}

impl MeshRef {
    pub fn new(m: Mesh) -> Self {
        Self(Arc::new(m))
    }
    pub fn get(&self) -> &Mesh {
        &self.0
    }
    pub fn make_mut(&mut self) -> &mut Mesh {
        Arc::make_mut(&mut self.0)
    }
    /// Stable identity while this exact data is alive (used for GPU caches).
    pub fn ptr(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
}

#[inline]
pub(crate) fn ekey(a: u32, b: u32) -> (u32, u32) {
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}

impl Mesh {
    pub fn new(verts: Vec<Vec3>, faces: Vec<Vec<u32>>) -> Self {
        Self { verts, faces, smooth: false, uvs: Vec::new(), sculpt_mask: Vec::new(), vcolors: Vec::new(), ..Default::default() }
    }

    pub fn tri_count(&self) -> usize {
        self.faces.iter().map(|f| f.len().saturating_sub(2)).sum()
    }

    pub fn face_normal(&self, f: &[u32]) -> Vec3 {
        // Newell's method: robust for n-gons.
        let mut n = Vec3::ZERO;
        for i in 0..f.len() {
            let a = self.verts[f[i] as usize];
            let b = self.verts[f[(i + 1) % f.len()] as usize];
            n.x += (a.y - b.y) * (a.z + b.z);
            n.y += (a.z - b.z) * (a.x + b.x);
            n.z += (a.x - b.x) * (a.y + b.y);
        }
        n.normalize_or_zero()
    }

    pub fn face_center(&self, f: &[u32]) -> Vec3 {
        f.iter().map(|&i| self.verts[i as usize]).sum::<Vec3>() / f.len().max(1) as f32
    }

    pub fn vertex_normals(&self) -> Vec<Vec3> {
        let mut n = vec![Vec3::ZERO; self.verts.len()];
        for f in &self.faces {
            let fnrm = self.face_normal(f);
            for &i in f {
                n[i as usize] += fnrm;
            }
        }
        n.iter_mut().for_each(|v| *v = v.normalize_or(Vec3::Z));
        n
    }

    /// Unique edges.
    pub fn edges(&self) -> Vec<[u32; 2]> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for f in &self.faces {
            for i in 0..f.len() {
                let k = ekey(f[i], f[(i + 1) % f.len()]);
                if seen.insert(k) {
                    out.push([k.0, k.1]);
                }
            }
        }
        out
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let mut it = self.verts.iter();
        let first = *it.next()?;
        Some(it.fold((first, first), |(lo, hi), &v| (lo.min(v), hi.max(v))))
    }

    /// Fan triangulation (good for the convex faces the tools create).
    pub fn triangles(&self) -> impl Iterator<Item = [u32; 3]> + '_ {
        self.faces
            .iter()
            .flat_map(|f| (1..f.len().saturating_sub(1)).map(move |i| [f[0], f[i], f[i + 1]]))
    }

    pub fn append(&mut self, other: &Mesh) {
        let base = self.verts.len() as u32;
        self.verts.extend_from_slice(&other.verts);
        let nf = self.faces.len();
        self.faces
            .extend(other.faces.iter().map(|f| f.iter().map(|i| i + base).collect()));
        self.append_uvs(other, nf);
    }

    pub fn transform(&mut self, m: glam::Mat4) {
        for v in &mut self.verts {
            *v = m.transform_point3(*v);
        }
        if m.determinant() < 0.0 {
            self.flip_all();
        }
    }

    pub fn flip_all(&mut self) {
        for i in 0..self.faces.len() {
            self.flip_face(i);
        }
    }

    // ---------------------------------------------------------------
    // Edit Mode operations. `sel` holds selected vertex indices; a face is
    // selected when all its vertices are.
    // ---------------------------------------------------------------

    pub fn selected_faces(&self, sel: &HashSet<u32>) -> Vec<usize> {
        (0..self.faces.len())
            .filter(|&i| !self.faces[i].is_empty() && self.faces[i].iter().all(|v| sel.contains(v)))
            .collect()
    }

    /// Extrude the selected region. Returns the new selection (the moved cap).
    pub fn extrude(&mut self, sel: &HashSet<u32>) -> HashSet<u32> {
        let faces = self.selected_faces(sel);
        if faces.is_empty() {
            return self.extrude_verts(sel);
        }
        // Boundary edges of the region: edges used by exactly one selected face,
        // stored with the face winding so the side walls face outward.
        let mut count: HashMap<(u32, u32), (u32, [u32; 2])> = HashMap::new();
        for &fi in &faces {
            let f = &self.faces[fi];
            for i in 0..f.len() {
                let (a, b) = (f[i], f[(i + 1) % f.len()]);
                let e = count.entry(ekey(a, b)).or_insert((0, [a, b]));
                e.0 += 1;
            }
        }
        let mut map: HashMap<u32, u32> = HashMap::new();
        // Corner UVs of the region boundary, before the cap faces are remapped.
        let edge_uv = self.ordered_edge_uvs(&faces);
        for &fi in &faces {
            for &v in &self.faces[fi] {
                map.entry(v).or_insert_with(|| {
                    self.verts.push(self.verts[v as usize]);
                    (self.verts.len() - 1) as u32
                });
            }
        }
        for &fi in &faces {
            for v in self.faces[fi].iter_mut() {
                *v = map[v];
            }
        }
        for (_, (n, [a, b])) in count {
            if n == 1 {
                self.faces.push(vec![a, b, map[&b], map[&a]]);
                let w = edge_uv.get(&(a, b)).copied().unwrap_or((Vec2::ZERO, Vec2::ZERO));
                self.push_face_uv(vec![w.0, w.1, w.1, w.0]);
            }
        }
        map.values().copied().collect()
    }

    /// Extrude loose vertices/edges (no full face selected): duplicates them
    /// and connects selected edges with quads.
    fn extrude_verts(&mut self, sel: &HashSet<u32>) -> HashSet<u32> {
        let mut map = HashMap::new();
        for &v in sel {
            self.verts.push(self.verts[v as usize]);
            map.insert(v, (self.verts.len() - 1) as u32);
        }
        for [a, b] in self.edges() {
            if sel.contains(&a) && sel.contains(&b) {
                self.faces.push(vec![a, b, map[&b], map[&a]]);
                self.push_face_uv(Vec::new());
            }
        }
        map.values().copied().collect()
    }

    /// Inset each selected face individually. Returns the inner faces' verts.
    pub fn inset(&mut self, sel: &HashSet<u32>, amount: f32) -> HashSet<u32> {
        let faces = self.selected_faces(sel);
        let mut out = HashSet::new();
        let has_uv = !self.uvs.is_empty();
        for fi in faces {
            let f = self.faces[fi].clone();
            let fuv = self.face_uvs(fi);
            let uc = fuv.iter().sum::<Vec2>() / f.len().max(1) as f32;
            let inner_uv: Vec<Vec2> = fuv.iter().map(|u| u.lerp(uc, amount.clamp(0.0, 0.99))).collect();
            let c = self.face_center(&f);
            let start = self.verts.len() as u32;
            for &v in &f {
                let p = self.verts[v as usize];
                self.verts.push(p.lerp(c, amount.clamp(0.0, 0.99)));
            }
            let n = f.len() as u32;
            for i in 0..n {
                let j = (i + 1) % n;
                self.faces.push(vec![f[i as usize], f[j as usize], start + j, start + i]);
                let (a, b) = (i as usize, j as usize);
                self.push_face_uv(vec![fuv[a], fuv[b], inner_uv[b], inner_uv[a]]);
            }
            self.faces[fi] = (start..start + n).collect();
            if has_uv {
                self.set_face_uvs(fi, &inner_uv);
            }
            out.extend(start..start + n);
        }
        out
    }

    /// Delete selected vertices and every face that uses them.
    pub fn delete_verts(&mut self, sel: &HashSet<u32>) {
        let keep: Vec<bool> = self.faces.iter().map(|f| !f.iter().any(|v| sel.contains(v))).collect();
        self.keep_faces(&keep);
        let keep: Vec<bool> = (0..self.verts.len() as u32).map(|i| !sel.contains(&i)).collect();
        self.compact(&keep);
    }

    /// Delete only the selected faces (vertices that become loose are removed).
    pub fn delete_faces(&mut self, sel: &HashSet<u32>) {
        let faces: HashSet<usize> = self.selected_faces(sel).into_iter().collect();
        let keep: Vec<bool> = (0..self.faces.len()).map(|i| !faces.contains(&i)).collect();
        self.keep_faces(&keep);
        self.remove_loose();
    }

    pub fn remove_loose(&mut self) {
        let mut used = vec![false; self.verts.len()];
        for f in &self.faces {
            for &v in f {
                used[v as usize] = true;
            }
        }
        self.compact(&used);
    }

    pub(crate) fn compact(&mut self, keep: &[bool]) {
        let mut remap = vec![u32::MAX; self.verts.len()];
        let mut nv = Vec::new();
        for (i, v) in self.verts.iter().enumerate() {
            if keep[i] {
                remap[i] = nv.len() as u32;
                nv.push(*v);
            }
        }
        self.verts = nv;
        self.compact_mask(keep);
        self.remap_marks(&remap);
        self.compact_vcolors(keep);
        for f in &mut self.faces {
            for v in f.iter_mut() {
                *v = remap[*v as usize];
            }
        }
    }

    /// Merge the selected vertices into one at their center.
    pub fn merge_at_center(&mut self, sel: &HashSet<u32>) -> Option<u32> {
        let target = *sel.iter().min()?;
        let c = sel.iter().map(|&i| self.verts[i as usize]).sum::<Vec3>() / sel.len() as f32;
        self.verts[target as usize] = c;
        for f in &mut self.faces {
            for v in f.iter_mut() {
                if sel.contains(v) {
                    *v = target;
                }
            }
        }
        for fi in 0..self.faces.len() {
            self.dedup_face(fi);
        }
        let keep: Vec<bool> = self.faces.iter().map(|f| f.len() >= 3).collect();
        self.keep_faces(&keep);
        self.remove_loose();
        Some(target.min(self.verts.len().saturating_sub(1) as u32))
    }

    /// Merge vertices closer than `dist` ("Merge by Distance").
    pub fn merge_by_distance(&mut self, dist: f32) -> usize {
        let cell = dist.max(1e-6);
        let mut grid: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::new();
        let mut remap: Vec<u32> = (0..self.verts.len() as u32).collect();
        #[allow(clippy::needless_range_loop)]
        for i in 0..self.verts.len() {
            let p = self.verts[i];
            let k = ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64, (p.z / cell).floor() as i64);
            let mut found = None;
            'search: for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if let Some(list) = grid.get(&(k.0 + dx, k.1 + dy, k.2 + dz)) {
                            for &j in list {
                                if self.verts[j as usize].distance(p) <= dist {
                                    found = Some(j);
                                    break 'search;
                                }
                            }
                        }
                    }
                }
            }
            match found {
                Some(j) => remap[i] = j,
                None => grid.entry(k).or_default().push(i as u32),
            }
        }
        let before = self.verts.len();
        for f in &mut self.faces {
            for v in f.iter_mut() {
                *v = remap[*v as usize];
            }
        }
        for fi in 0..self.faces.len() {
            self.dedup_face(fi);
        }
        let keep: Vec<bool> = self.faces.iter().map(|f| f.len() >= 3).collect();
        self.keep_faces(&keep);
        self.remove_loose();
        before - self.verts.len()
    }

    pub fn flip_faces(&mut self, sel: &HashSet<u32>) {
        for fi in self.selected_faces(sel) {
            self.flip_face(fi);
        }
    }

    /// Make a face from 3+ selected vertices (order by angle around center).
    pub fn fill(&mut self, sel: &HashSet<u32>) -> bool {
        if sel.len() < 3 {
            return false;
        }
        let ids: Vec<u32> = sel.iter().copied().collect();
        let c = ids.iter().map(|&i| self.verts[i as usize]).sum::<Vec3>() / ids.len() as f32;
        // Plane normal from the first non-degenerate pair.
        let mut n = Vec3::ZERO;
        for i in 0..ids.len() {
            let a = self.verts[ids[i] as usize] - c;
            let b = self.verts[ids[(i + 1) % ids.len()] as usize] - c;
            n += a.cross(b);
        }
        let n = n.normalize_or(Vec3::Z);
        let u = n.any_orthonormal_vector();
        let w = n.cross(u);
        let mut sorted = ids;
        sorted.sort_by(|&a, &b| {
            let pa = self.verts[a as usize] - c;
            let pb = self.verts[b as usize] - c;
            let aa = pa.dot(w).atan2(pa.dot(u));
            let ab = pb.dot(w).atan2(pb.dot(u));
            aa.total_cmp(&ab)
        });
        let u = self.planar_face_uv(&sorted);
        self.faces.push(sorted);
        self.push_face_uv(u);
        true
    }

    /// Catmull-Clark subdivision. With `smooth = false` it only splits faces
    /// (simple subdivide), keeping the shape.
    pub fn subdivide(&self, smooth: bool) -> Mesh {
        let nv = self.verts.len();
        let face_pts: Vec<Vec3> = self.faces.iter().map(|f| self.face_center(f)).collect();
        // Edge -> (index, adjacent faces)
        let mut edge_idx: HashMap<(u32, u32), usize> = HashMap::new();
        let mut edge_faces: Vec<Vec<usize>> = Vec::new();
        let mut edge_verts: Vec<(u32, u32)> = Vec::new();
        for (fi, f) in self.faces.iter().enumerate() {
            for i in 0..f.len() {
                let k = ekey(f[i], f[(i + 1) % f.len()]);
                let id = *edge_idx.entry(k).or_insert_with(|| {
                    edge_faces.push(Vec::new());
                    edge_verts.push(k);
                    edge_verts.len() - 1
                });
                edge_faces[id].push(fi);
            }
        }
        let edge_pts: Vec<Vec3> = edge_verts
            .iter()
            .enumerate()
            .map(|(i, &(a, b))| {
                let mid = (self.verts[a as usize] + self.verts[b as usize]) * 0.5;
                if smooth && edge_faces[i].len() == 2 && !self.sharp_edges.contains(&(a, b)) {
                    (mid * 2.0 + face_pts[edge_faces[i][0]] + face_pts[edge_faces[i][1]]) * 0.25
                } else {
                    mid
                }
            })
            .collect();
        let mut verts = self.verts.clone();
        if smooth {
            let mut v_faces: Vec<Vec<usize>> = vec![Vec::new(); nv];
            for (fi, f) in self.faces.iter().enumerate() {
                for &v in f {
                    v_faces[v as usize].push(fi);
                }
            }
            let mut v_edges: Vec<Vec<usize>> = vec![Vec::new(); nv];
            for (ei, &(a, b)) in edge_verts.iter().enumerate() {
                v_edges[a as usize].push(ei);
                v_edges[b as usize].push(ei);
            }
            for v in 0..nv {
                let p = self.verts[v];
                // Border edges and marked (sharp) edges are creases: the
                // surface keeps a crisp line along them.
                let boundary: Vec<usize> = v_edges[v]
                    .iter()
                    .copied()
                    .filter(|&e| edge_faces[e].len() == 1 || self.sharp_edges.contains(&edge_verts[e]))
                    .collect();
                if !boundary.is_empty() && (boundary.len() >= 2 || edge_faces[boundary[0]].len() == 1) {
                    if boundary.len() == 2 {
                        let other = |e: usize| {
                            let (a, b) = edge_verts[e];
                            self.verts[if a as usize == v { b } else { a } as usize]
                        };
                        verts[v] = p * 0.75 + (other(boundary[0]) + other(boundary[1])) * 0.125;
                    }
                    continue;
                }
                let n = v_faces[v].len() as f32;
                if n < 3.0 {
                    continue;
                }
                let f_avg = v_faces[v].iter().map(|&f| face_pts[f]).sum::<Vec3>() / n;
                let r_avg = v_edges[v]
                    .iter()
                    .map(|&e| (self.verts[edge_verts[e].0 as usize] + self.verts[edge_verts[e].1 as usize]) * 0.5)
                    .sum::<Vec3>()
                    / v_edges[v].len() as f32;
                verts[v] = (f_avg + r_avg * 2.0 + p * (n - 3.0)) / n;
            }
        }
        let e_base = verts.len() as u32;
        verts.extend_from_slice(&edge_pts);
        let f_base = verts.len() as u32;
        verts.extend_from_slice(&face_pts);
        let mut faces = Vec::with_capacity(self.faces.len() * 4);
        for (fi, f) in self.faces.iter().enumerate() {
            let n = f.len();
            for i in 0..n {
                let prev = f[(i + n - 1) % n];
                let cur = f[i];
                let next = f[(i + 1) % n];
                faces.push(vec![
                    cur,
                    e_base + edge_idx[&ekey(cur, next)] as u32,
                    f_base + fi as u32,
                    e_base + edge_idx[&ekey(prev, cur)] as u32,
                ]);
            }
        }
        let uvs = self.subdiv_uvs();
        // Original verts keep their mask; new edge/face points start at 0.
        let sculpt_mask = if self.sculpt_mask.len() == nv {
            let mut m = vec![0.0; verts.len()];
            m[..nv].copy_from_slice(&self.sculpt_mask);
            m
        } else {
            Vec::new()
        };
        // New edge/face points take the average color of their neighbours.
        let vcolors = if self.vcolors.len() == nv {
            let avg = |ids: &[u32]| {
                let mut c = [0.0f32; 4];
                for &i in ids {
                    for (k, c) in c.iter_mut().enumerate() {
                        *c += self.vcolors[i as usize][k] / ids.len() as f32;
                    }
                }
                c
            };
            let mut c = self.vcolors.clone();
            c.extend(edge_verts.iter().map(|&(a, b)| avg(&[a, b])));
            c.extend(self.faces.iter().map(|f| avg(f)));
            c.resize(verts.len(), [1.0; 4]);
            c
        } else {
            Vec::new()
        };
        // Marked edges, UV seams and vertex groups survive: each marked edge
        // becomes two marked half edges; new points average their parents.
        let split = |set: &BTreeSet<(u32, u32)>| {
            let mut out = BTreeSet::new();
            for &(a, b) in set {
                if let Some(&e) = edge_idx.get(&(a, b)) {
                    let m = e_base + e as u32;
                    out.insert(ekey(a, m));
                    out.insert(ekey(m, b));
                }
            }
            out
        };
        let vertex_groups = self
            .vertex_groups
            .iter()
            .map(|g| {
                let mut ng = VertexGroup::new(g.name.clone());
                ng.weights = g.weights.clone();
                let w = |v: u32| g.weights.get(&v).copied().unwrap_or(0.0);
                for (e, &(a, b)) in edge_verts.iter().enumerate() {
                    let x = (w(a) + w(b)) * 0.5;
                    if x > 0.0 {
                        ng.weights.insert(e_base + e as u32, x);
                    }
                }
                for (fi, f) in self.faces.iter().enumerate() {
                    let x = f.iter().map(|&v| w(v)).sum::<f32>() / f.len().max(1) as f32;
                    if x > 0.0 {
                        ng.weights.insert(f_base + fi as u32, x);
                    }
                }
                ng
            })
            .collect();
        Mesh {
            verts,
            faces,
            smooth: self.smooth,
            uvs,
            sculpt_mask,
            vcolors,
            seams: split(&self.seams),
            sharp_edges: split(&self.sharp_edges),
            vertex_groups,
        }
    }

    /// Ray hit against all triangles. Returns (distance, face index).
    pub fn raycast(&self, origin: Vec3, dir: Vec3) -> Option<(f32, usize)> {
        let mut best: Option<(f32, usize)> = None;
        for (fi, f) in self.faces.iter().enumerate() {
            for i in 1..f.len().saturating_sub(1) {
                let a = self.verts[f[0] as usize];
                let b = self.verts[f[i] as usize];
                let c = self.verts[f[i + 1] as usize];
                if let Some(t) = ray_tri(origin, dir, a, b, c) {
                    if best.is_none_or(|(bt, _)| t < bt) {
                        best = Some((t, fi));
                    }
                }
            }
        }
        best
    }
}

/// Möller–Trumbore, double-sided.
pub fn ray_tri(o: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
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
    (t > 1e-5).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    #[test]
    fn subdivide_cube() {
        let c = primitives::cube(2.0);
        let s = c.subdivide(true);
        assert_eq!(s.faces.len(), 24);
        assert_eq!(s.verts.len(), 8 + 12 + 6);
        // Smoothed cube shrinks toward a sphere.
        assert!(s.verts[0].length() < c.verts[0].length());
    }

    #[test]
    fn extrude_face_adds_walls() {
        let mut p = primitives::plane(2.0);
        let sel: HashSet<u32> = (0..4).collect();
        let new_sel = p.extrude(&sel);
        assert_eq!(new_sel.len(), 4);
        assert_eq!(p.faces.len(), 5);
        assert_eq!(p.verts.len(), 8);
    }

    #[test]
    fn merge_by_distance_welds() {
        let mut m = primitives::cube(1.0);
        let copy = m.clone();
        m.append(&copy);
        let removed = m.merge_by_distance(0.001);
        assert_eq!(removed, 8);
    }

    #[test]
    fn ray_hits_plane() {
        let p = primitives::plane(2.0);
        let hit = p.raycast(Vec3::new(0.0, 0.0, 5.0), -Vec3::Z);
        assert!((hit.unwrap().0 - 5.0).abs() < 1e-4);
    }
}
