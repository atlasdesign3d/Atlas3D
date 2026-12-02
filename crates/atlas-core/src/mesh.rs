//! Polygon mesh (n-gons) and the edit operations used by Edit Mode.
//!
//! Coordinates are Z-up like Blender. Faces are counter-clockwise when seen
//! from the outside.

use crate::mesh_ops::VertexGroup;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

/// Deterministic, fast non-cryptographic hasher (FxHash-style) for internal
/// geometry tables (edges, spatial hash cells, vertex maps).
#[derive(Default)]
pub(crate) struct FastHasher(u64);

const FX_K: u64 = 0x517cc1b727220a95;

impl Hasher for FastHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        let (chunks, rem) = bytes.as_chunks::<8>();
        for &c in chunks {
            let v = u64::from_ne_bytes(c);
            h = (h.rotate_left(5) ^ v).wrapping_mul(FX_K);
        }
        for &b in rem {
            h = (h.rotate_left(5) ^ b as u64).wrapping_mul(FX_K);
        }
        self.0 = h;
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(FX_K);
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(FX_K);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(FX_K);
    }

    #[inline]
    fn write_i32(&mut self, i: i32) {
        self.write_u32(i as u32);
    }

    #[inline]
    fn write_i64(&mut self, i: i64) {
        self.write_u64(i as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 33)
    }
}

pub(crate) type FastBuildHasher = BuildHasherDefault<FastHasher>;
pub(crate) type FastHashMap<K, V> = HashMap<K, V, FastBuildHasher>;
pub(crate) type FastHashSet<K> = HashSet<K, FastBuildHasher>;

#[inline]
pub(crate) fn fast_map_with_capacity<K, V>(cap: usize) -> FastHashMap<K, V> {
    HashMap::with_capacity_and_hasher(cap, FastBuildHasher::default())
}

#[inline]
pub(crate) fn fast_set_with_capacity<K>(cap: usize) -> FastHashSet<K> {
    HashSet::with_capacity_and_hasher(cap, FastBuildHasher::default())
}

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
    /// Material slot index per face, parallel to `faces` (0 = object's primary
    /// `material`, `i >= 1` = `Object::extra_materials[i - 1]`). Empty means
    /// all faces use slot 0.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub face_materials: Vec<u16>,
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

    #[inline]
    pub fn has_face_materials(&self) -> bool {
        !self.face_materials.is_empty()
    }

    #[inline]
    pub fn face_material(&self, face_idx: usize) -> u16 {
        self.face_materials.get(face_idx).copied().unwrap_or(0)
    }

    pub fn set_face_material(&mut self, face_idx: usize, slot: u16) {
        if face_idx >= self.faces.len() {
            return;
        }
        if self.face_materials.is_empty() {
            if slot == 0 {
                return;
            }
            self.face_materials.resize(self.faces.len(), 0);
        } else if self.face_materials.len() < self.faces.len() {
            self.face_materials.resize(self.faces.len(), 0);
        }
        self.face_materials[face_idx] = slot;
    }

    pub fn assign_material_to_faces(&mut self, face_indices: &[usize], slot: u16) {
        if face_indices.is_empty() || (slot == 0 && self.face_materials.is_empty()) {
            return;
        }
        if self.face_materials.len() < self.faces.len() {
            self.face_materials.resize(self.faces.len(), 0);
        }
        for &fi in face_indices {
            if fi < self.face_materials.len() {
                self.face_materials[fi] = slot;
            }
        }
        if slot == 0 {
            self.compact_face_materials();
        }
    }

    pub fn material_slot_count(&self) -> usize {
        self.face_materials.iter().copied().max().map_or(1, |m| m as usize + 1)
    }

    pub fn compact_face_materials(&mut self) {
        if self.face_materials.iter().all(|&s| s == 0) {
            self.face_materials.clear();
        }
    }

    pub fn append_face_materials(&mut self, other: &Mesh, old_face_count: usize, slot_offset: u16) {
        if !self.has_face_materials() && !other.has_face_materials() && slot_offset == 0 {
            return;
        }
        self.face_materials.resize(old_face_count, 0);
        self.face_materials.reserve(other.faces.len());
        for fi in 0..other.faces.len() {
            let s = other.face_material(fi).saturating_add(slot_offset);
            self.face_materials.push(s);
        }
        self.compact_face_materials();
    }

    pub fn retain_face_materials(&mut self, keep: &[bool]) {
        if self.face_materials.is_empty() {
            return;
        }
        let mut out = Vec::with_capacity(self.face_materials.len());
        for (i, &k) in keep.iter().enumerate() {
            if k {
                out.push(self.face_material(i));
            }
        }
        self.face_materials = out;
        self.compact_face_materials();
    }

    #[inline]
    pub fn face_normal(&self, f: &[u32]) -> Vec3 {
        match f.len() {
            0..=2 => Vec3::ZERO,
            3 => {
                let a = self.verts[f[0] as usize];
                let b = self.verts[f[1] as usize];
                let c = self.verts[f[2] as usize];
                (b - a).cross(c - a).normalize_or_zero()
            }
            4 => {
                // Exact Newell normal for a quad equals (p2 - p0) x (p3 - p1).
                let a = self.verts[f[0] as usize];
                let b = self.verts[f[1] as usize];
                let c = self.verts[f[2] as usize];
                let d = self.verts[f[3] as usize];
                (c - a).cross(d - b).normalize_or_zero()
            }
            _ => {
                // Newell's method: robust for general n-gons (without modulo).
                let mut n = Vec3::ZERO;
                let mut a = self.verts[*f.last().unwrap() as usize];
                for &vi in f {
                    let b = self.verts[vi as usize];
                    n.x += (a.y - b.y) * (a.z + b.z);
                    n.y += (a.z - b.z) * (a.x + b.x);
                    n.z += (a.x - b.x) * (a.y + b.y);
                    a = b;
                }
                n.normalize_or_zero()
            }
        }
    }

    #[inline]
    pub fn face_center(&self, f: &[u32]) -> Vec3 {
        let len = f.len();
        if len == 0 {
            return Vec3::ZERO;
        }
        let mut sum = Vec3::ZERO;
        for &i in f {
            sum += self.verts[i as usize];
        }
        sum / len as f32
    }

    pub fn vertex_normals(&self) -> Vec<Vec3> {
        let mut n = vec![Vec3::ZERO; self.verts.len()];
        for f in &self.faces {
            let fnrm = self.face_normal(f);
            for &i in f {
                n[i as usize] += fnrm;
            }
        }
        for v in &mut n {
            *v = v.normalize_or(Vec3::Z);
        }
        n
    }

    /// Unique edges.
    pub fn edges(&self) -> Vec<[u32; 2]> {
        let est = self.faces.len().saturating_mul(2).max(self.verts.len());
        let mut seen = fast_set_with_capacity(est);
        let mut out = Vec::with_capacity(est);
        for f in &self.faces {
            let len = f.len();
            if len == 0 {
                continue;
            }
            for w in f.windows(2) {
                let k = ekey(w[0], w[1]);
                if seen.insert(k) {
                    out.push([k.0, k.1]);
                }
            }
            let k = ekey(f[len - 1], f[0]);
            if seen.insert(k) {
                out.push([k.0, k.1]);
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
        self.faces.reserve(other.faces.len());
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
        let mut count: FastHashMap<(u32, u32), (u32, [u32; 2])> =
            fast_map_with_capacity(faces.len().saturating_mul(2));
        for &fi in &faces {
            let f = &self.faces[fi];
            let n = f.len();
            for i in 0..n {
                let (a, b) = (f[i], f[if i + 1 < n { i + 1 } else { 0 }]);
                let e = count.entry(ekey(a, b)).or_insert((0, [a, b]));
                e.0 += 1;
            }
        }
        let has_uv = !self.uvs.is_empty();
        let mut map: FastHashMap<u32, u32> = fast_map_with_capacity(sel.len());
        // Corner UVs of the region boundary, before the cap faces are remapped.
        let edge_uv = if has_uv { Some(self.ordered_edge_uvs(&faces)) } else { None };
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
                if let Some(ref euv) = edge_uv {
                    let w = euv.get(&(a, b)).copied().unwrap_or((Vec2::ZERO, Vec2::ZERO));
                    self.push_face_uv(vec![w.0, w.1, w.1, w.0]);
                }
            }
        }
        map.values().copied().collect()
    }

    /// Extrude loose vertices/edges (no full face selected): duplicates them
    /// and connects selected edges with quads.
    fn extrude_verts(&mut self, sel: &HashSet<u32>) -> HashSet<u32> {
        let mut map: FastHashMap<u32, u32> = fast_map_with_capacity(sel.len());
        self.verts.reserve(sel.len());
        for &v in sel {
            self.verts.push(self.verts[v as usize]);
            map.insert(v, (self.verts.len() - 1) as u32);
        }
        let has_uv = !self.uvs.is_empty();
        let mut seen: FastHashSet<(u32, u32)> = fast_set_with_capacity(sel.len() * 2);
        let nf = self.faces.len();
        for fi in 0..nf {
            let n = self.faces[fi].len();
            for i in 0..n {
                let a = self.faces[fi][i];
                let b = self.faces[fi][if i + 1 < n { i + 1 } else { 0 }];
                if sel.contains(&a) && sel.contains(&b) {
                    let k = ekey(a, b);
                    if seen.insert(k) {
                        self.faces.push(vec![k.0, k.1, map[&k.1], map[&k.0]]);
                        if has_uv {
                            self.push_face_uv(Vec::new());
                        }
                    }
                }
            }
        }
        map.values().copied().collect()
    }

    /// Inset each selected face individually. Returns the inner faces' verts.
    pub fn inset(&mut self, sel: &HashSet<u32>, amount: f32) -> HashSet<u32> {
        let faces = self.selected_faces(sel);
        let mut out = HashSet::new();
        let has_uv = !self.uvs.is_empty();
        let amt = amount.clamp(0.0, 0.99);
        for fi in faces {
            let f = self.faces[fi].clone();
            let n = f.len();
            let c = self.face_center(&f);
            let start = self.verts.len() as u32;
            self.verts.reserve(n);
            for &v in &f {
                let p = self.verts[v as usize];
                self.verts.push(p.lerp(c, amt));
            }
            let (fuv, inner_uv) = if has_uv {
                let fuv = self.face_uvs(fi);
                let uc = fuv.iter().sum::<Vec2>() / n.max(1) as f32;
                let inner_uv: Vec<Vec2> = fuv.iter().map(|u| u.lerp(uc, amt)).collect();
                (fuv, inner_uv)
            } else {
                (Vec::new(), Vec::new())
            };
            let n32 = n as u32;
            self.faces.reserve(n);
            for i in 0..n32 {
                let j = if i + 1 < n32 { i + 1 } else { 0 };
                self.faces.push(vec![f[i as usize], f[j as usize], start + j, start + i]);
                if has_uv {
                    let (a, b) = (i as usize, j as usize);
                    self.push_face_uv(vec![fuv[a], fuv[b], inner_uv[b], inner_uv[a]]);
                }
            }
            self.faces[fi] = (start..start + n32).collect();
            if has_uv {
                self.set_face_uvs_owned(fi, inner_uv);
            }
            out.extend(start..start + n32);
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
        let keep: Vec<bool> = self
            .faces
            .iter()
            .map(|f| f.is_empty() || !f.iter().all(|v| sel.contains(v)))
            .collect();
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
        if keep.len() == self.verts.len() && keep.iter().all(|&k| k) {
            return;
        }
        let mut remap = vec![u32::MAX; self.verts.len()];
        let mut nv = Vec::with_capacity(self.verts.len());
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
        let nv = self.verts.len();
        if nv == 0 {
            return 0;
        }
        let cell = dist.max(1e-6);
        let inv = 1.0 / cell;
        let dist_sq = if dist.is_finite() && dist > 1e-15 && dist < 1e18 {
            Some(dist * dist)
        } else {
            None
        };
        let mut head: FastHashMap<(i64, i64, i64), u32> = fast_map_with_capacity(nv);
        let mut next = vec![u32::MAX; nv];
        let mut remap: Vec<u32> = Vec::with_capacity(nv);
        let mut any_merged = false;

        for i in 0..nv {
            let p = self.verts[i];
            let k = (
                ((p.x * inv).floor() as i64).clamp(i64::MIN + 1, i64::MAX - 1),
                ((p.y * inv).floor() as i64).clamp(i64::MIN + 1, i64::MAX - 1),
                ((p.z * inv).floor() as i64).clamp(i64::MIN + 1, i64::MAX - 1),
            );
            let mut found = None;
            // Check home cell first (most exact duplicates hit immediately).
            if let Some(&h) = head.get(&k) {
                let mut cur = h;
                while cur != u32::MAX {
                    let q = self.verts[cur as usize];
                    let hit = match dist_sq {
                        Some(d2) => q.distance_squared(p) <= d2,
                        None => q.distance(p) <= dist,
                    };
                    if hit {
                        found = Some(cur);
                        break;
                    }
                    cur = next[cur as usize];
                }
            }
            if found.is_none() {
                'search: for dx in -1..=1 {
                    for dy in -1..=1 {
                        for dz in -1..=1 {
                            if dx == 0 && dy == 0 && dz == 0 {
                                continue;
                            }
                            if let Some(&h) = head.get(&(k.0 + dx, k.1 + dy, k.2 + dz)) {
                                let mut cur = h;
                                while cur != u32::MAX {
                                    let q = self.verts[cur as usize];
                                    let hit = match dist_sq {
                                        Some(d2) => q.distance_squared(p) <= d2,
                                        None => q.distance(p) <= dist,
                                    };
                                    if hit {
                                        found = Some(cur);
                                        break 'search;
                                    }
                                    cur = next[cur as usize];
                                }
                            }
                        }
                    }
                }
            }
            match found {
                Some(j) => {
                    remap.push(j);
                    any_merged = true;
                }
                None => {
                    let iu = i as u32;
                    remap.push(iu);
                    if let Some(prev) = head.insert(k, iu) {
                        next[i] = prev;
                    }
                }
            }
        }
        let before = self.verts.len();
        if any_merged {
            for f in &mut self.faces {
                for v in f.iter_mut() {
                    *v = remap[*v as usize];
                }
            }
        }
        for fi in 0..self.faces.len() {
            self.dedup_face(fi);
        }
        if self.faces.iter().any(|f| f.len() < 3) {
            let keep: Vec<bool> = self.faces.iter().map(|f| f.len() >= 3).collect();
            self.keep_faces(&keep);
        }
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
        struct EdgeInfo {
            a: u32,
            b: u32,
            f0: u32,
            f1: u32,
            count: u32,
        }

        let nv = self.verts.len();
        let nf = self.faces.len();
        let mut total_corners = 0usize;
        let mut face_pts = Vec::with_capacity(nf);
        for f in &self.faces {
            total_corners += f.len();
            face_pts.push(self.face_center(f));
        }

        let est_edges = (total_corners / 2).max(nv);
        let mut edge_idx: FastHashMap<(u32, u32), u32> = fast_map_with_capacity(est_edges);
        let mut edges: Vec<EdgeInfo> = Vec::with_capacity(est_edges);
        let mut face_edge_ids: Vec<u32> = Vec::with_capacity(total_corners);

        for (fi, f) in self.faces.iter().enumerate() {
            let n = f.len();
            if n == 0 {
                continue;
            }
            for i in 0..n {
                let next = if i + 1 < n { f[i + 1] } else { f[0] };
                let k = ekey(f[i], next);
                let id = *edge_idx.entry(k).or_insert_with(|| {
                    let idx = edges.len() as u32;
                    edges.push(EdgeInfo { a: k.0, b: k.1, f0: fi as u32, f1: 0, count: 0 });
                    idx
                });
                let info = &mut edges[id as usize];
                if info.count == 0 {
                    info.f0 = fi as u32;
                } else if info.count == 1 {
                    info.f1 = fi as u32;
                }
                info.count += 1;
                face_edge_ids.push(id);
            }
        }

        let ne = edges.len();
        let has_sharp = !self.sharp_edges.is_empty();
        let mut verts = Vec::with_capacity(nv + ne + nf);
        verts.extend_from_slice(&self.verts);

        if smooth {
            #[derive(Clone, Copy, Default)]
            struct VertAccum {
                face_sum: Vec3,
                edge_mid_sum: Vec3,
                boundary_other_sum: Vec3,
                face_count: u32,
                edge_count: u32,
                boundary_count: u32,
                has_open: bool,
            }

            let mut acc = vec![VertAccum::default(); nv];
            for (fi, f) in self.faces.iter().enumerate() {
                let fp = face_pts[fi];
                for &v in f {
                    let a = &mut acc[v as usize];
                    a.face_sum += fp;
                    a.face_count += 1;
                }
            }
            for e in &edges {
                let pa = self.verts[e.a as usize];
                let pb = self.verts[e.b as usize];
                let mid = (pa + pb) * 0.5;
                let is_open = e.count == 1;
                let is_sharp = has_sharp && self.sharp_edges.contains(&(e.a, e.b));
                let is_crease = is_open || is_sharp;
                // Border edges and marked (sharp) edges are creases: the
                // surface keeps a crisp line along them.
                {
                    let va = &mut acc[e.a as usize];
                    va.edge_mid_sum += mid;
                    va.edge_count += 1;
                    if is_crease {
                        va.boundary_count += 1;
                        if va.boundary_count <= 2 {
                            va.boundary_other_sum += pb;
                        }
                        if is_open {
                            va.has_open = true;
                        }
                    }
                }
                {
                    let vb = &mut acc[e.b as usize];
                    vb.edge_mid_sum += mid;
                    vb.edge_count += 1;
                    if is_crease {
                        vb.boundary_count += 1;
                        if vb.boundary_count <= 2 {
                            vb.boundary_other_sum += pa;
                        }
                        if is_open {
                            vb.has_open = true;
                        }
                    }
                }
                let pt = if e.count == 2 && !is_sharp {
                    (mid * 2.0 + face_pts[e.f0 as usize] + face_pts[e.f1 as usize]) * 0.25
                } else {
                    mid
                };
                verts.push(pt);
            }
            for (v, a) in acc.iter().enumerate() {
                let p = self.verts[v];
                if a.boundary_count >= 2 || a.has_open {
                    if a.boundary_count == 2 {
                        verts[v] = p * 0.75 + a.boundary_other_sum * 0.125;
                    }
                    continue;
                }
                let n = a.face_count as f32;
                if n < 3.0 {
                    continue;
                }
                let f_avg = a.face_sum / n;
                let r_avg = a.edge_mid_sum / a.edge_count as f32;
                verts[v] = (f_avg + r_avg * 2.0 + p * (n - 3.0)) / n;
            }
        } else {
            for e in &edges {
                verts.push((self.verts[e.a as usize] + self.verts[e.b as usize]) * 0.5);
            }
        }

        let e_base = nv as u32;
        let f_base = (nv + ne) as u32;
        verts.extend_from_slice(&face_pts);

        let mut faces = Vec::with_capacity(total_corners);
        let mut corner_base = 0usize;
        for (fi, f) in self.faces.iter().enumerate() {
            let n = f.len();
            if n == 0 {
                continue;
            }
            let f_id = f_base + fi as u32;
            let mut prev_e = face_edge_ids[corner_base + n - 1];
            for (i, &cur) in f.iter().enumerate() {
                let next_e = face_edge_ids[corner_base + i];
                faces.push(vec![cur, e_base + next_e, f_id, e_base + prev_e]);
                prev_e = next_e;
            }
            corner_base += n;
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
                let inv = 1.0 / ids.len().max(1) as f32;
                for &i in ids {
                    let vc = self.vcolors[i as usize];
                    for k in 0..4 {
                        c[k] += vc[k] * inv;
                    }
                }
                c
            };
            let mut c = Vec::with_capacity(verts.len());
            c.extend_from_slice(&self.vcolors);
            for e in &edges {
                let ca = self.vcolors[e.a as usize];
                let cb = self.vcolors[e.b as usize];
                c.push([
                    (ca[0] + cb[0]) * 0.5,
                    (ca[1] + cb[1]) * 0.5,
                    (ca[2] + cb[2]) * 0.5,
                    (ca[3] + cb[3]) * 0.5,
                ]);
            }
            for f in &self.faces {
                c.push(avg(f));
            }
            c.resize(verts.len(), [1.0; 4]);
            c
        } else {
            Vec::new()
        };
        // Marked edges, UV seams and vertex groups survive: each marked edge
        // becomes two marked half edges; new points average their parents.
        let split = |set: &BTreeSet<(u32, u32)>| {
            let mut out = BTreeSet::new();
            if set.is_empty() {
                return out;
            }
            for &(a, b) in set {
                if let Some(&e) = edge_idx.get(&(a, b)) {
                    let m = e_base + e;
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
                for (e, info) in edges.iter().enumerate() {
                    let x = (w(info.a) + w(info.b)) * 0.5;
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
        let face_materials = if self.has_face_materials() {
            let mut fm = Vec::with_capacity(faces.len());
            for (fi, f) in self.faces.iter().enumerate() {
                if f.len() < 3 {
                    continue;
                }
                let mat = self.face_material(fi);
                for _ in 0..f.len() {
                    fm.push(mat);
                }
            }
            fm
        } else {
            Vec::new()
        };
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
            face_materials,
        }
    }

    /// Ray hit against all triangles. Returns (distance, face index).
    pub fn raycast(&self, origin: Vec3, dir: Vec3) -> Option<(f32, usize)> {
        let mut best: Option<(f32, usize)> = None;
        for (fi, f) in self.faces.iter().enumerate() {
            if f.len() < 3 {
                continue;
            }
            let a = self.verts[f[0] as usize];
            for i in 1..f.len() - 1 {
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
#[inline]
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
