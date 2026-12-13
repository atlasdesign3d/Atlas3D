//! Polygon mesh (n-gons) and the edit operations used by Edit Mode.
//!
//! Coordinates are Z-up like Blender. Faces are counter-clockwise when seen
//! from the outside.

use crate::mesh_ops::VertexGroup;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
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

static NEXT_MESH_REV: AtomicU64 = AtomicU64::new(1);

/// Monotonic revision stamp for `Mesh` contents so caches detect in-place
/// mutations when `Arc::make_mut` keeps the same heap pointer.
#[derive(Clone, Copy, Debug)]
pub struct MeshRev(pub u64);

impl MeshRev {
    #[inline]
    pub fn next() -> Self {
        Self(NEXT_MESH_REV.fetch_add(1, Ordering::Relaxed))
    }
}

impl Default for MeshRev {
    #[inline]
    fn default() -> Self {
        Self::next()
    }
}

impl PartialEq for MeshRev {
    #[inline]
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for MeshRev {}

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
    /// Non-serialized mutation counter incremented on every `MeshRef::make_mut`.
    #[serde(skip)]
    pub rev: MeshRev,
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
    pub fn new(mut m: Mesh) -> Self {
        m.rev = MeshRev::next();
        Self(Arc::new(m))
    }
    pub fn get(&self) -> &Mesh {
        &self.0
    }
    pub fn make_mut(&mut self) -> &mut Mesh {
        let m = Arc::make_mut(&mut self.0);
        m.rev = MeshRev::next();
        m
    }
    /// Pointer identity for linked-duplicate sharing checks.
    pub fn ptr(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
    /// Monotonic revision stamp bumped on every mutable borrow.
    #[inline]
    pub fn rev(&self) -> u64 {
        self.0.rev.0
    }
    /// Cache key combining heap identity and content revision (safe across in-place edits).
    #[inline]
    pub fn cache_key(&self) -> (usize, u64) {
        (self.ptr(), self.0.rev.0)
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

    /// Record the material slot for a face that was just pushed (no-op when
    /// no per-face material layer exists and `slot == 0`).
    pub(crate) fn push_face_material(&mut self, slot: u16) {
        if self.face_materials.is_empty() {
            if slot == 0 {
                return;
            }
            self.face_materials.resize(self.faces.len().saturating_sub(1), 0);
        } else if self.face_materials.len() + 1 < self.faces.len() {
            self.face_materials.resize(self.faces.len() - 1, 0);
        }
        self.face_materials.push(slot);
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

    /// Fast-path check for a quad's reflex corner; returns `Some(r)` when
    /// corner `r` in `{1, 3}` is reflex so we should split along `(1, 3)` instead
    /// of `(0, 2)`.
    #[inline]
    fn quad_reflex_split_13(&self, f: &[u32]) -> Option<usize> {
        let p0 = self.verts[f[0] as usize];
        let p1 = self.verts[f[1] as usize];
        let p2 = self.verts[f[2] as usize];
        let p3 = self.verts[f[3] as usize];
        let n = (p2 - p0).cross(p3 - p1);
        if !n.is_finite() || n.length_squared() <= 1e-24 {
            return None;
        }
        let c0 = (p0 - p3).cross(p1 - p0).dot(n);
        let c1 = (p1 - p0).cross(p2 - p1).dot(n);
        let c2 = (p2 - p1).cross(p3 - p2).dot(n);
        let c3 = (p3 - p2).cross(p0 - p3).dot(n);
        let min_13 = c1.min(c3);
        let min_02 = c0.min(c2);
        if min_13 < 0.0 && min_13 < min_02 {
            Some(if c1 <= c3 { 1 } else { 3 })
        } else {
            None
        }
    }

    /// Newell normal (unnormalized) for an n-gon (`f.len() >= 5`).
    #[inline]
    fn ngon_newell_raw(&self, f: &[u32]) -> Vec3 {
        let mut n = Vec3::ZERO;
        let mut a = self.verts[f[f.len() - 1] as usize];
        for &vi in f {
            let b = self.verts[vi as usize];
            n.x += (a.y - b.y) * (a.z + b.z);
            n.y += (a.z - b.z) * (a.x + b.x);
            n.z += (a.x - b.x) * (a.y + b.y);
            a = b;
        }
        n
    }

    /// True if every corner of an n-gon (`f.len() >= 5`) turns strictly left
    /// relative to `n` (zero-alloc convex fast path).
    #[inline]
    fn ngon_is_strictly_convex(&self, f: &[u32], n: Vec3) -> bool {
        let len = f.len();
        let mut prev = self.verts[f[len - 1] as usize];
        let mut curr = self.verts[f[0] as usize];
        for i in 0..len {
            let next = self.verts[f[if i + 1 < len { i + 1 } else { 0 }] as usize];
            let turn = (curr - prev).cross(next - curr).dot(n);
            if !turn.is_finite() || turn <= 0.0 {
                return false;
            }
            prev = curr;
            curr = next;
        }
        true
    }

    /// Ear-clipping for non-convex or collinear n-gons (`f.len() >= 5`),
    /// emitting local corner index triples `[i0, i1, i2]` into `emit`.
    fn ear_clip_ngon(&self, f: &[u32], n_unit: Vec3, mut emit: impl FnMut([usize; 3])) {
        let len = f.len();
        let u = n_unit.any_orthonormal_vector();
        let v = n_unit.cross(u);
        let origin = self.verts[f[0] as usize];
        if !origin.is_finite() || !u.is_finite() || !v.is_finite() {
            for i in 1..len - 1 {
                emit([0, i, i + 1]);
            }
            return;
        }
        let (ox, oy, oz) = (origin.x as f64, origin.y as f64, origin.z as f64);
        let (ux, uy, uz) = (u.x as f64, u.y as f64, u.z as f64);
        let (vx, vy, vz) = (v.x as f64, v.y as f64, v.z as f64);

        let mut pts: Vec<[f64; 2]> = Vec::with_capacity(len);
        let mut max_coord = 0.0f64;
        for &vi in f {
            let p = self.verts[vi as usize];
            if !p.is_finite() {
                for i in 1..len - 1 {
                    emit([0, i, i + 1]);
                }
                return;
            }
            let dx = p.x as f64 - ox;
            let dy = p.y as f64 - oy;
            let dz = p.z as f64 - oz;
            let x = dx * ux + dy * uy + dz * uz;
            let y = dx * vx + dy * vy + dz * vz;
            max_coord = max_coord.max(x.abs()).max(y.abs());
            pts.push([x, y]);
        }

        // Verify signed 2D area agrees with CCW orientation; degenerate zero-area
        // polygons fall back to fan so we still yield exactly `len - 2` tris.
        let mut area2_total = 0.0f64;
        for i in 0..len {
            let j = if i + 1 < len { i + 1 } else { 0 };
            area2_total += pts[i][0] * pts[j][1] - pts[j][0] * pts[i][1];
        }
        if !area2_total.is_finite() || area2_total <= 0.0 {
            for i in 1..len - 1 {
                emit([0, i, i + 1]);
            }
            return;
        }

        let scale = max_coord.max(1e-12);
        let area_eps = 1e-12 * scale * scale;
        let dist_eps_sq = 1e-24 * scale * scale;

        let mut ring: Vec<usize> = (0..len).collect();
        while ring.len() > 3 {
            let m = ring.len();
            let mut clipped = None;

            // Pass 1: strict convex ear with no other polygon vertex inside or on its edges.
            for idx in 0..m {
                let prev_pos = if idx == 0 { m - 1 } else { idx - 1 };
                let next_pos = if idx + 1 < m { idx + 1 } else { 0 };
                let ia = ring[prev_pos];
                let ib = ring[idx];
                let ic = ring[next_pos];
                let a = pts[ia];
                let b = pts[ib];
                let c = pts[ic];
                let area2 = cross2d(a, b, c);
                if area2 <= area_eps {
                    continue;
                }
                let tol = area2 * 1e-9 + area_eps * 0.5;
                let mut blocked = false;
                for (j, &ip) in ring.iter().enumerate() {
                    if j == prev_pos || j == idx || j == next_pos {
                        continue;
                    }
                    let p = pts[ip];
                    if dist_sq_2d(p, a) <= dist_eps_sq
                        || dist_sq_2d(p, b) <= dist_eps_sq
                        || dist_sq_2d(p, c) <= dist_eps_sq
                    {
                        continue;
                    }
                    if point_in_tri_2d(p, a, b, c, tol) {
                        blocked = true;
                        break;
                    }
                }
                if !blocked {
                    clipped = Some((idx, [ia, ib, ic]));
                    break;
                }
            }

            // Pass 2: collinear / degenerate ear fallback.
            if clipped.is_none() {
                for idx in 0..m {
                    let prev_pos = if idx == 0 { m - 1 } else { idx - 1 };
                    let next_pos = if idx + 1 < m { idx + 1 } else { 0 };
                    let ia = ring[prev_pos];
                    let ib = ring[idx];
                    let ic = ring[next_pos];
                    let area2 = cross2d(pts[ia], pts[ib], pts[ic]);
                    if area2.abs() <= area_eps {
                        clipped = Some((idx, [ia, ib, ic]));
                        break;
                    }
                }
            }

            // Pass 3: strict-interior-only convex ear (allows boundary-touching pinches).
            if clipped.is_none() {
                let mut best: Option<(usize, f64, usize, [usize; 3])> = None;
                for idx in 0..m {
                    let prev_pos = if idx == 0 { m - 1 } else { idx - 1 };
                    let next_pos = if idx + 1 < m { idx + 1 } else { 0 };
                    let ia = ring[prev_pos];
                    let ib = ring[idx];
                    let ic = ring[next_pos];
                    let a = pts[ia];
                    let b = pts[ib];
                    let c = pts[ic];
                    let area2 = cross2d(a, b, c);
                    if area2 <= 0.0 {
                        continue;
                    }
                    let tol = area2 * 1e-9;
                    let mut inside_cnt = 0usize;
                    for (j, &ip) in ring.iter().enumerate() {
                        if j == prev_pos || j == idx || j == next_pos {
                            continue;
                        }
                        let p = pts[ip];
                        if cross2d(a, b, p) > tol && cross2d(b, c, p) > tol && cross2d(c, a, p) > tol {
                            inside_cnt += 1;
                        }
                    }
                    if best.is_none_or(|(bc, ba, _, _)| inside_cnt < bc || (inside_cnt == bc && area2 > ba)) {
                        best = Some((inside_cnt, area2, idx, [ia, ib, ic]));
                    }
                }
                if let Some((_, _, idx, tri)) = best {
                    clipped = Some((idx, tri));
                }
            }

            // Pass 4: ultimate fallback (pick largest signed area to guarantee termination).
            let (remove_idx, tri) = clipped.unwrap_or_else(|| {
                let mut best_idx = 0usize;
                let mut best_area = f64::NEG_INFINITY;
                let mut best_tri = [ring[m - 1], ring[0], ring[1]];
                for idx in 0..m {
                    let prev_pos = if idx == 0 { m - 1 } else { idx - 1 };
                    let next_pos = if idx + 1 < m { idx + 1 } else { 0 };
                    let ia = ring[prev_pos];
                    let ib = ring[idx];
                    let ic = ring[next_pos];
                    let area2 = cross2d(pts[ia], pts[ib], pts[ic]);
                    if area2 > best_area {
                        best_area = area2;
                        best_idx = idx;
                        best_tri = [ia, ib, ic];
                    }
                }
                (best_idx, best_tri)
            });

            emit(tri);
            ring.remove(remove_idx);
        }

        if ring.len() == 3 {
            emit([ring[0], ring[1], ring[2]]);
        }
    }

    /// Zero-allocation triangulation callback emitting local corner index triples
    /// `[i0, i1, i2]` into `f`. Uses fast paths for tris, quads (with reflex
    /// diagonal split), and strictly convex n-gons, falling back to robust 2D
    /// ear-clipping for concave or collinear n-gons.
    #[inline]
    pub fn for_each_face_tri(&self, f: &[u32], mut emit: impl FnMut([usize; 3])) {
        let len = f.len();
        match len {
            0..=2 => {}
            3 => emit([0, 1, 2]),
            4 => {
                if let Some(r) = self.quad_reflex_split_13(f) {
                    emit([r, (r + 1) & 3, (r + 2) & 3]);
                    emit([r, (r + 2) & 3, (r + 3) & 3]);
                } else {
                    emit([0, 1, 2]);
                    emit([0, 2, 3]);
                }
            }
            _ => {
                let raw = self.ngon_newell_raw(f);
                let len2 = raw.length_squared();
                if !raw.is_finite() || len2 <= 1e-24 || self.ngon_is_strictly_convex(f, raw) {
                    for i in 1..len - 1 {
                        emit([0, i, i + 1]);
                    }
                } else {
                    let n_unit = raw / len2.sqrt();
                    self.ear_clip_ngon(f, n_unit, emit);
                }
            }
        }
    }

    /// Triangulate a single face into local corner index triples `[i0, i1, i2]`
    /// into `f`, handling concave quads and concave n-gons via ear-clipping.
    pub fn triangulate_face(&self, f: &[u32]) -> Vec<[usize; 3]> {
        let mut out = Vec::with_capacity(f.len().saturating_sub(2));
        self.for_each_face_tri(f, |tri| out.push(tri));
        out
    }

    #[inline]
    fn face_tri_iter<'a>(&self, f: &'a [u32]) -> FaceTriIter<'a> {
        let len = f.len();
        match len {
            0..=2 => FaceTriIter::Empty,
            3 => FaceTriIter::One([f[0], f[1], f[2]]),
            4 => {
                let tris = if let Some(r) = self.quad_reflex_split_13(f) {
                    [
                        [f[r], f[(r + 1) & 3], f[(r + 2) & 3]],
                        [f[r], f[(r + 2) & 3], f[(r + 3) & 3]],
                    ]
                } else {
                    [[f[0], f[1], f[2]], [f[0], f[2], f[3]]]
                };
                FaceTriIter::Two(tris, 0)
            }
            _ => {
                let raw = self.ngon_newell_raw(f);
                let len2 = raw.length_squared();
                if !raw.is_finite() || len2 <= 1e-24 || self.ngon_is_strictly_convex(f, raw) {
                    FaceTriIter::Fan { face: f, idx: 1 }
                } else {
                    let n_unit = raw / len2.sqrt();
                    let mut tris = Vec::with_capacity(len - 2);
                    self.ear_clip_ngon(f, n_unit, |[a, b, c]| {
                        tris.push([f[a], f[b], f[c]]);
                    });
                    FaceTriIter::Many { tris, idx: 0 }
                }
            }
        }
    }

    /// Ear-clipping triangulation (zero-alloc fast paths for tris, quads, and
    /// strictly convex n-gons; concave n-gons use robust 2D ear-clipping).
    pub fn triangles(&self) -> impl Iterator<Item = [u32; 3]> + '_ {
        self.faces.iter().flat_map(move |f| self.face_tri_iter(f))
    }

    pub fn append(&mut self, other: &Mesh) {
        let base = self.verts.len() as u32;
        self.verts.extend_from_slice(&other.verts);
        let nf = self.faces.len();
        self.faces.reserve(other.faces.len());
        self.faces
            .extend(other.faces.iter().map(|f| f.iter().map(|i| i + base).collect()));
        self.append_uvs(other, nf);
        self.append_face_materials(other, nf, 0);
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
        // stored with the face winding and source face slot so side walls face
        // outward and inherit the cap face's material slot.
        let mut count: FastHashMap<(u32, u32), (u32, [u32; 2], u16)> =
            fast_map_with_capacity(faces.len().saturating_mul(2));
        for &fi in &faces {
            let f = &self.faces[fi];
            let mat = self.face_material(fi);
            let n = f.len();
            for i in 0..n {
                let (a, b) = (f[i], f[if i + 1 < n { i + 1 } else { 0 }]);
                let e = count.entry(ekey(a, b)).or_insert((0, [a, b], mat));
                e.0 += 1;
            }
        }
        let has_uv = !self.uvs.is_empty();
        let has_fm = self.has_face_materials();
        // A loose sheet (a plane, a grid, a lid cut off): every border edge of
        // the region is also an open edge of the whole mesh. Extruding it must
        // give a closed solid, so the original faces stay as the bottom,
        // facing the other way (otherwise one side is left as a hole).
        let keep_bottom = {
            let mut used: FastHashMap<(u32, u32), u32> = fast_map_with_capacity(self.faces.len().saturating_mul(2));
            for f in &self.faces {
                let n = f.len();
                for i in 0..n {
                    *used.entry(ekey(f[i], f[if i + 1 < n { i + 1 } else { 0 }])).or_insert(0) += 1;
                }
            }
            let mut any = false;
            let mut all_open = true;
            for (k, (n, _, _)) in &count {
                if *n == 1 {
                    any = true;
                    if used.get(k).copied().unwrap_or(0) != 1 {
                        all_open = false;
                    }
                }
            }
            any && all_open
        };
        let bottoms: Vec<(Vec<u32>, Option<Vec<Vec2>>, u16)> = if keep_bottom {
            faces
                .iter()
                .map(|&fi| {
                    let mut f = self.faces[fi].clone();
                    f.reverse();
                    let uv = if has_uv {
                        self.uvs.get(fi).filter(|u| u.len() == f.len()).map(|u| u.iter().rev().copied().collect())
                    } else {
                        None
                    };
                    (f, uv, self.face_material(fi))
                })
                .collect()
        } else {
            Vec::new()
        };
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
        for (_, (n, [a, b], mat)) in count {
            if n == 1 {
                self.faces.push(vec![a, b, map[&b], map[&a]]);
                if let Some(ref euv) = edge_uv {
                    let w = euv.get(&(a, b)).copied().unwrap_or((Vec2::ZERO, Vec2::ZERO));
                    self.push_face_uv(vec![w.0, w.1, w.1, w.0]);
                }
                if has_fm {
                    self.push_face_material(mat);
                }
            }
        }
        for (f, uv, mat) in bottoms {
            self.faces.push(f);
            if has_uv {
                self.push_face_uv(uv.unwrap_or_default());
            }
            if has_fm {
                self.push_face_material(mat);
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
        let has_fm = self.has_face_materials();
        let mut seen: FastHashSet<(u32, u32)> = fast_set_with_capacity(sel.len() * 2);
        let nf = self.faces.len();
        for fi in 0..nf {
            let mat = self.face_material(fi);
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
                        if has_fm {
                            self.push_face_material(mat);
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
        let has_fm = self.has_face_materials();
        let amt = amount.clamp(0.0, 0.99);
        for fi in faces {
            let f = self.faces[fi].clone();
            let mat = self.face_material(fi);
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
                if has_fm {
                    self.push_face_material(mat);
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
        if self.has_face_materials() {
            self.push_face_material(0);
        }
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
                if f.is_empty() {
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
            rev: MeshRev::next(),
        }
    }

    /// Ray hit against all triangles (using concave ear-clipping triangulation).
    /// Returns (distance, face index).
    pub fn raycast(&self, origin: Vec3, dir: Vec3) -> Option<(f32, usize)> {
        if self.faces.is_empty() || !origin.is_finite() || !dir.is_finite() || dir.length_squared() == 0.0 {
            return None;
        }
        if self.faces.len() > 32 {
            if let Some((lo, hi)) = self.bounds() {
                if lo.is_finite() && hi.is_finite() {
                    let inv_dir = Vec3::new(1.0 / dir.x, 1.0 / dir.y, 1.0 / dir.z);
                    ray_aabb_slab(origin, inv_dir, lo, hi, 1e-5, f32::INFINITY)?;
                }
            }
        }
        let mut best: Option<(f32, usize)> = None;
        for (fi, f) in self.faces.iter().enumerate() {
            if f.len() < 3 {
                continue;
            }
            self.for_each_face_tri(f, |[i0, i1, i2]| {
                let a = self.verts[f[i0] as usize];
                let b = self.verts[f[i1] as usize];
                let c = self.verts[f[i2] as usize];
                if let Some(t) = ray_tri(origin, dir, a, b, c) {
                    if best.is_none_or(|(bt, _)| t < bt) {
                        best = Some((t, fi));
                    }
                }
            });
        }
        best
    }
}

// ---------------------------------------------------------------------------
// Flat cache-friendly AABB BVH over ear-clipped mesh triangles
// ---------------------------------------------------------------------------

const BVH_LEAF_SIZE: usize = 4;
const BVH_SLAB_PAD: f32 = 1.0 + 1e-5;

#[derive(Clone, Copy, Debug)]
struct BvhNode {
    min: Vec3,
    max: Vec3,
    /// When `count > 0`, leaf covering `tris[first..first + count]`.
    /// When `count == 0`, interior node whose children are `first` and `first + 1`.
    first: u32,
    count: u32,
}

#[derive(Clone, Copy, Debug)]
struct BvhTri {
    a: Vec3,
    e1: Vec3,
    e2: Vec3,
    face: u32,
}

#[derive(Clone, Copy)]
struct BvhBuildItem {
    a: Vec3,
    b: Vec3,
    c: Vec3,
    centroid: Vec3,
    min: Vec3,
    max: Vec3,
    face: u32,
}

/// Reusable, flat, cache-friendly AABB Bounding Volume Hierarchy built over a
/// mesh's ear-clipped triangles for $O(\log T)$ raycasts, occlusion checks,
/// and sphere-face queries.
#[derive(Clone, Debug, Default)]
pub struct MeshBvh {
    nodes: Vec<BvhNode>,
    tris: Vec<BvhTri>,
}

impl MeshBvh {
    /// Build a median-split AABB BVH over every ear-clipped triangle in `mesh`.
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
                let min = a.min(b).min(c);
                let max = a.max(b).max(c);
                let centroid = (a + b + c) * (1.0 / 3.0);
                items.push(BvhBuildItem { a, b, c, centroid, min, max, face: fi as u32 });
            });
        }
        let n = items.len();
        if n == 0 {
            return Self::default();
        }
        let mut nodes = Vec::with_capacity((n / (BVH_LEAF_SIZE / 2)).max(1) + 1);
        nodes.push(BvhNode { min: Vec3::ZERO, max: Vec3::ZERO, first: 0, count: n as u32 });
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
            for item in &slice[1..] {
                bmin = bmin.min(item.min);
                bmax = bmax.max(item.max);
                cmin = cmin.min(item.centroid);
                cmax = cmax.max(item.centroid);
            }
            nodes[ni].min = bmin;
            nodes[ni].max = bmax;

            if count <= BVH_LEAF_SIZE || depth >= 60 {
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
            nodes.push(BvhNode {
                min: Vec3::ZERO,
                max: Vec3::ZERO,
                first: first as u32,
                count: mid as u32,
            });
            nodes.push(BvhNode {
                min: Vec3::ZERO,
                max: Vec3::ZERO,
                first: (first + mid) as u32,
                count: (count - mid) as u32,
            });
            // Process left child first for depth-first cache locality.
            stack.push((left_idx + 1, depth + 1));
            stack.push((left_idx, depth + 1));
        }

        let tris = items
            .into_iter()
            .map(|it| BvhTri { a: it.a, e1: it.b - it.a, e2: it.c - it.a, face: it.face })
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

    /// World/local AABB of all indexed triangles, or `None` if empty.
    #[inline]
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.nodes.first().map(|n| (n.min, n.max))
    }

    /// Closest double-sided ray hit (`t > 1e-5`) via near-child-first slab
    /// traversal. Returns `(distance, face_index)`.
    pub fn raycast(&self, origin: Vec3, dir: Vec3) -> Option<(f32, usize)> {
        if self.nodes.is_empty() || !origin.is_finite() || !dir.is_finite() || dir.length_squared() == 0.0 {
            return None;
        }
        let inv_dir = Vec3::new(1.0 / dir.x, 1.0 / dir.y, 1.0 / dir.z);
        let root = &self.nodes[0];
        ray_aabb_slab(origin, inv_dir, root.min, root.max, 1e-5, f32::INFINITY)?;

        let mut stack = [(0u32, 0.0f32); 64];
        let mut sp = 0usize;
        let mut best_t = f32::INFINITY;
        let mut best_face = usize::MAX;
        let mut node_idx = 0usize;

        loop {
            let node = &self.nodes[node_idx];
            if node.count > 0 {
                let start = node.first as usize;
                let end = start + node.count as usize;
                for tri in &self.tris[start..end] {
                    if let Some(t) = ray_tri_edges(origin, dir, tri.a, tri.e1, tri.e2) {
                        let fi = tri.face as usize;
                        if t < best_t || (t == best_t && fi < best_face) {
                            best_t = t;
                            best_face = fi;
                        }
                    }
                }
            } else {
                let left_idx = node.first as usize;
                let right_idx = left_idx + 1;
                let left = &self.nodes[left_idx];
                let right = &self.nodes[right_idx];
                let t_left = ray_aabb_slab(origin, inv_dir, left.min, left.max, 1e-5, best_t);
                let t_right = ray_aabb_slab(origin, inv_dir, right.min, right.max, 1e-5, best_t);
                match (t_left, t_right) {
                    (Some(tl), Some(tr)) => {
                        if tl <= tr {
                            stack[sp] = (right_idx as u32, tr);
                            sp += 1;
                            node_idx = left_idx;
                        } else {
                            stack[sp] = (left_idx as u32, tl);
                            sp += 1;
                            node_idx = right_idx;
                        }
                        continue;
                    }
                    (Some(_), None) => {
                        node_idx = left_idx;
                        continue;
                    }
                    (None, Some(_)) => {
                        node_idx = right_idx;
                        continue;
                    }
                    (None, None) => {}
                }
            }

            let mut found = false;
            while sp > 0 {
                sp -= 1;
                let (ni, dist) = stack[sp];
                if dist <= best_t * BVH_SLAB_PAD + 1e-7 {
                    node_idx = ni as usize;
                    found = true;
                    break;
                }
            }
            if !found {
                break;
            }
        }

        (best_face != usize::MAX).then_some((best_t, best_face))
    }

    /// Fast early-exit occlusion test: returns `true` as soon as any triangle
    /// is hit at `1e-5 < t <= max_t`.
    pub fn raycast_any_within(&self, origin: Vec3, dir: Vec3, max_t: f32) -> bool {
        if self.nodes.is_empty()
            || !max_t.is_finite()
            || max_t <= 1e-5
            || !origin.is_finite()
            || !dir.is_finite()
            || dir.length_squared() == 0.0
        {
            return false;
        }
        let inv_dir = Vec3::new(1.0 / dir.x, 1.0 / dir.y, 1.0 / dir.z);
        let root = &self.nodes[0];
        if ray_aabb_slab(origin, inv_dir, root.min, root.max, 1e-5, max_t).is_none() {
            return false;
        }

        let mut stack = [0u32; 64];
        let mut sp = 0usize;
        let mut node_idx = 0usize;

        loop {
            let node = &self.nodes[node_idx];
            if node.count > 0 {
                let start = node.first as usize;
                let end = start + node.count as usize;
                for tri in &self.tris[start..end] {
                    if let Some(t) = ray_tri_edges(origin, dir, tri.a, tri.e1, tri.e2) {
                        if t <= max_t {
                            return true;
                        }
                    }
                }
            } else {
                let left_idx = node.first as usize;
                let right_idx = left_idx + 1;
                let left = &self.nodes[left_idx];
                let right = &self.nodes[right_idx];
                let t_left = ray_aabb_slab(origin, inv_dir, left.min, left.max, 1e-5, max_t);
                let t_right = ray_aabb_slab(origin, inv_dir, right.min, right.max, 1e-5, max_t);
                match (t_left, t_right) {
                    (Some(tl), Some(tr)) => {
                        if tl <= tr {
                            stack[sp] = right_idx as u32;
                            sp += 1;
                            node_idx = left_idx;
                        } else {
                            stack[sp] = left_idx as u32;
                            sp += 1;
                            node_idx = right_idx;
                        }
                        continue;
                    }
                    (Some(_), None) => {
                        node_idx = left_idx;
                        continue;
                    }
                    (None, Some(_)) => {
                        node_idx = right_idx;
                        continue;
                    }
                    (None, None) => {}
                }
            }

            if sp == 0 {
                return false;
            }
            sp -= 1;
            node_idx = stack[sp] as usize;
        }
    }

    /// Populate `out` (cleared first) with sorted, deduplicated face indices
    /// whose triangulated surface intersects the sphere `(center, radius)`.
    pub fn query_sphere_faces(&self, center: Vec3, radius: f32, out: &mut Vec<usize>) {
        out.clear();
        if self.nodes.is_empty() || !center.is_finite() || !radius.is_finite() || radius < 0.0 {
            return;
        }
        let r2 = radius * radius;
        let root = &self.nodes[0];
        if !sphere_intersects_aabb(center, r2, root.min, root.max) {
            return;
        }

        let mut stack = [0u32; 64];
        let mut sp = 0usize;
        let mut node_idx = 0usize;

        loop {
            let node = &self.nodes[node_idx];
            if node.count > 0 {
                let start = node.first as usize;
                let end = start + node.count as usize;
                for tri in &self.tris[start..end] {
                    if point_tri_dist_sq(center, tri.a, tri.e1, tri.e2) <= r2 {
                        out.push(tri.face as usize);
                    }
                }
            } else {
                let left_idx = node.first as usize;
                let right_idx = left_idx + 1;
                let hit_left = sphere_intersects_aabb(center, r2, self.nodes[left_idx].min, self.nodes[left_idx].max);
                let hit_right = sphere_intersects_aabb(center, r2, self.nodes[right_idx].min, self.nodes[right_idx].max);
                match (hit_left, hit_right) {
                    (true, true) => {
                        stack[sp] = right_idx as u32;
                        sp += 1;
                        node_idx = left_idx;
                        continue;
                    }
                    (true, false) => {
                        node_idx = left_idx;
                        continue;
                    }
                    (false, true) => {
                        node_idx = right_idx;
                        continue;
                    }
                    (false, false) => {}
                }
            }

            if sp == 0 {
                break;
            }
            sp -= 1;
            node_idx = stack[sp] as usize;
        }

        out.sort_unstable();
        out.dedup();
    }
}

#[inline]
fn ray_aabb_slab(origin: Vec3, inv_dir: Vec3, lo: Vec3, hi: Vec3, t_min: f32, t_max: f32) -> Option<f32> {
    let mut tmin = t_min;
    let mut tmax = t_max;

    if inv_dir.x.is_finite() {
        let t0 = (lo.x - origin.x) * inv_dir.x;
        let t1 = (hi.x - origin.x) * inv_dir.x;
        let (a, b) = if inv_dir.x >= 0.0 { (t0, t1) } else { (t1, t0) };
        tmin = tmin.max(a);
        tmax = tmax.min(b);
    } else if origin.x < lo.x || origin.x > hi.x {
        return None;
    }

    if inv_dir.y.is_finite() {
        let t0 = (lo.y - origin.y) * inv_dir.y;
        let t1 = (hi.y - origin.y) * inv_dir.y;
        let (a, b) = if inv_dir.y >= 0.0 { (t0, t1) } else { (t1, t0) };
        tmin = tmin.max(a);
        tmax = tmax.min(b);
    } else if origin.y < lo.y || origin.y > hi.y {
        return None;
    }

    if inv_dir.z.is_finite() {
        let t0 = (lo.z - origin.z) * inv_dir.z;
        let t1 = (hi.z - origin.z) * inv_dir.z;
        let (a, b) = if inv_dir.z >= 0.0 { (t0, t1) } else { (t1, t0) };
        tmin = tmin.max(a);
        tmax = tmax.min(b);
    } else if origin.z < lo.z || origin.z > hi.z {
        return None;
    }

    if tmax >= 0.0 && tmin <= tmax * BVH_SLAB_PAD + 1e-7 {
        Some(tmin)
    } else {
        None
    }
}

#[inline]
fn sphere_intersects_aabb(center: Vec3, r2: f32, lo: Vec3, hi: Vec3) -> bool {
    let closest = center.max(lo).min(hi);
    (closest - center).length_squared() <= r2
}

#[inline]
fn ray_tri_edges(o: Vec3, d: Vec3, a: Vec3, e1: Vec3, e2: Vec3) -> Option<f32> {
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

#[inline]
fn point_tri_dist_sq(p: Vec3, a: Vec3, e1: Vec3, e2: Vec3) -> f32 {
    let ap = p - a;
    let d1 = e1.dot(ap);
    let d2 = e2.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return ap.length_squared();
    }
    let bp = ap - e1;
    let d3 = e1.dot(bp);
    let d4 = e2.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return bp.length_squared();
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (ap - e1 * v).length_squared();
    }
    let cp = ap - e2;
    let d5 = e1.dot(cp);
    let d6 = e2.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return cp.length_squared();
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (ap - e2 * w).length_squared();
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (bp - (e2 - e1) * w).length_squared();
    }
    let sum = va + vb + vc;
    if sum <= 1e-20 {
        return ap.length_squared().min(bp.length_squared()).min(cp.length_squared());
    }
    let denom = 1.0 / sum;
    let v = vb * denom;
    let w = vc * denom;
    (ap - e1 * v - e2 * w).length_squared()
}

enum FaceTriIter<'a> {
    Empty,
    One([u32; 3]),
    Two([[u32; 3]; 2], u8),
    Fan { face: &'a [u32], idx: usize },
    Many { tris: Vec<[u32; 3]>, idx: usize },
}

impl Iterator for FaceTriIter<'_> {
    type Item = [u32; 3];

    #[inline]
    fn next(&mut self) -> Option<[u32; 3]> {
        match self {
            FaceTriIter::Empty => None,
            FaceTriIter::One(t) => {
                let out = *t;
                *self = FaceTriIter::Empty;
                Some(out)
            }
            FaceTriIter::Two(tris, i) => {
                let idx = *i as usize;
                if idx < 2 {
                    *i += 1;
                    Some(tris[idx])
                } else {
                    None
                }
            }
            FaceTriIter::Fan { face, idx } => {
                let i = *idx;
                if i + 1 < face.len() {
                    *idx = i + 1;
                    Some([face[0], face[i], face[i + 1]])
                } else {
                    None
                }
            }
            FaceTriIter::Many { tris, idx } => {
                let i = *idx;
                if i < tris.len() {
                    *idx = i + 1;
                    Some(tris[i])
                } else {
                    None
                }
            }
        }
    }
}

#[inline]
fn cross2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

#[inline]
fn dist_sq_2d(a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    dx * dx + dy * dy
}

#[inline]
fn point_in_tri_2d(p: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2], tol: f64) -> bool {
    cross2d(a, b, p) >= -tol && cross2d(b, c, p) >= -tol && cross2d(c, a, p) >= -tol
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
        // Top, four walls and the kept bottom: a closed box, no hole.
        assert_eq!(p.faces.len(), 6);
        assert_eq!(p.verts.len(), 8);
        let mut used: HashMap<(u32, u32), u32> = HashMap::new();
        for f in &p.faces {
            for i in 0..f.len() {
                *used.entry(ekey(f[i], f[(i + 1) % f.len()])).or_insert(0) += 1;
            }
        }
        assert!(used.values().all(|&n| n == 2), "extruded plane must be closed");
        // The bottom faces down, the top up.
        let down = p.faces.iter().filter(|f| p.face_normal(f).z < -0.9).count();
        let up = p.faces.iter().filter(|f| p.face_normal(f).z > 0.9).count();
        assert_eq!((down, up), (1, 1));
    }

    #[test]
    fn extrude_face_of_closed_mesh_adds_no_bottom() {
        // A face of a cube is not a loose sheet: only the walls are added.
        let mut c = primitives::cube(1.0);
        let f0 = c.faces[0].clone();
        let sel: HashSet<u32> = f0.iter().copied().collect();
        let before = c.faces.len();
        c.extrude(&sel);
        assert_eq!(c.faces.len(), before + f0.len());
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

    fn tri_area_and_normal(m: &Mesh, tri: [u32; 3]) -> (f32, Vec3) {
        let a = m.verts[tri[0] as usize];
        let b = m.verts[tri[1] as usize];
        let c = m.verts[tri[2] as usize];
        let cr = (b - a).cross(c - a);
        let len = cr.length();
        (0.5 * len, if len > 1e-12 { cr / len } else { Vec3::ZERO })
    }

    #[test]
    fn triangulate_l_shaped_concave_ngon_all_rotations_and_planes() {
        // L-shape in XY: [0,2]x[0,2] minus notch [1,2]x[1,2], exact area = 3.0.
        let base_pts = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(2.0, 1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(1.0, 2.0, 0.0),
            Vec3::new(0.0, 2.0, 0.0),
        ];
        // Test every cyclic rotation of the polygon.
        for rot in 0..base_pts.len() {
            let mut verts: Vec<Vec3> = base_pts.to_vec();
            verts.rotate_left(rot);
            let m = Mesh::new(verts, vec![vec![0, 1, 2, 3, 4, 5]]);
            let tris = m.triangulate_face(&m.faces[0]);
            assert_eq!(tris.len(), 4, "rot {rot}");
            let mut area_sum = 0.0f32;
            for [i0, i1, i2] in tris {
                let (a, n) = tri_area_and_normal(&m, [i0 as u32, i1 as u32, i2 as u32]);
                assert!(a > 1e-4, "rot {rot}: zero-area tri");
                assert!(n.z > 0.99, "rot {rot}: inverted tri normal {n:?}");
                area_sum += a;
            }
            assert!((area_sum - 3.0).abs() < 1e-4, "rot {rot}: area {area_sum}");
            // Ray through the open notch (1.5, 1.5) MUST miss.
            assert!(
                m.raycast(Vec3::new(1.5, 1.5, 5.0), -Vec3::Z).is_none(),
                "rot {rot}: false hit inside concave L-notch"
            );
            // Rays onto both solid arms MUST hit.
            assert!(m.raycast(Vec3::new(0.5, 1.5, 5.0), -Vec3::Z).is_some());
            assert!(m.raycast(Vec3::new(1.5, 0.5, 5.0), -Vec3::Z).is_some());
        }

        // Also test a tilted 3D L-shape.
        let rot3 = glam::Mat4::from_rotation_x(0.7) * glam::Mat4::from_rotation_y(-0.5);
        let verts: Vec<Vec3> = base_pts.iter().map(|&p| rot3.transform_point3(p)).collect();
        let want_n = rot3.transform_vector3(Vec3::Z).normalize();
        let m = Mesh::new(verts, vec![vec![0, 1, 2, 3, 4, 5]]);
        let area_sum: f32 = m
            .triangles()
            .map(|t| {
                let (a, n) = tri_area_and_normal(&m, t);
                assert!(n.dot(want_n) > 0.99);
                a
            })
            .sum();
        assert!((area_sum - 3.0).abs() < 1e-4);
    }

    #[test]
    fn triangulate_u_shaped_concave_ngon_and_notch_raycast() {
        // U-shape: [0,3]x[0,3] minus notch [1,2]x[1,3], exact area = 7.0.
        let base_pts = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(3.0, 0.0, 0.0),
            Vec3::new(3.0, 3.0, 0.0),
            Vec3::new(2.0, 3.0, 0.0),
            Vec3::new(2.0, 1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(1.0, 3.0, 0.0),
            Vec3::new(0.0, 3.0, 0.0),
        ];
        for rot in 0..base_pts.len() {
            let mut verts = base_pts.to_vec();
            verts.rotate_left(rot);
            let m = Mesh::new(verts, vec![(0..8u32).collect()]);
            let tris: Vec<[u32; 3]> = m.triangles().collect();
            assert_eq!(tris.len(), 6);
            let mut area_sum = 0.0;
            for t in tris {
                let (a, n) = tri_area_and_normal(&m, t);
                assert!(a > 1e-4 && n.z > 0.99, "rot {rot}: bad tri {a}, {n:?}");
                area_sum += a;
            }
            assert!((area_sum - 7.0).abs() < 1e-4, "rot {rot}: area {area_sum}");
            assert!(
                m.raycast(Vec3::new(1.5, 2.0, 5.0), -Vec3::Z).is_none(),
                "rot {rot}: ray through U-notch must miss"
            );
            assert!(m.raycast(Vec3::new(0.5, 2.0, 5.0), -Vec3::Z).is_some());
            assert!(m.raycast(Vec3::new(2.5, 2.0, 5.0), -Vec3::Z).is_some());
            assert!(m.raycast(Vec3::new(1.5, 0.5, 5.0), -Vec3::Z).is_some());
        }
    }

    #[test]
    fn triangulate_concave_dart_quad_all_rotations() {
        // Dart/chevron quad with reflex corner at (0.5, 0.5); exact area = 1.0.
        let base_pts = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(0.5, 0.5, 0.0),
            Vec3::new(0.0, 2.0, 0.0),
        ];
        for rot in 0..4 {
            let mut verts = base_pts.to_vec();
            verts.rotate_left(rot);
            let m = Mesh::new(verts, vec![vec![0, 1, 2, 3]]);
            let tris = m.triangulate_face(&m.faces[0]);
            assert_eq!(tris.len(), 2);
            let mut area_sum = 0.0;
            for [i0, i1, i2] in tris {
                let (a, n) = tri_area_and_normal(&m, [i0 as u32, i1 as u32, i2 as u32]);
                assert!((a - 0.5).abs() < 1e-4, "rot {rot}: expected 0.5, got {a}");
                assert!(n.z > 0.99, "rot {rot}: inverted quad tri {n:?}");
                area_sum += a;
            }
            assert!((area_sum - 1.0).abs() < 1e-4);
            // Ray through the open dart notch (1.2, 1.2) must miss!
            assert!(
                m.raycast(Vec3::new(1.2, 1.2, 5.0), -Vec3::Z).is_none(),
                "rot {rot}: ray through dart notch must miss"
            );
            assert!(m.raycast(Vec3::new(0.25, 0.25, 5.0), -Vec3::Z).is_some());
        }
    }

    #[test]
    fn triangulate_star_and_collinear_polygons() {
        // 5-pointed simple star (10 vertices, alternating r_out=2.0 and r_in=0.8).
        let (r_out, r_in) = (2.0f32, 0.8f32);
        let mut verts = Vec::with_capacity(10);
        for i in 0..10 {
            let ang = i as f32 * std::f32::consts::TAU / 10.0;
            let r = if i % 2 == 0 { r_out } else { r_in };
            verts.push(Vec3::new(r * ang.cos(), r * ang.sin(), 0.0));
        }
        let star = Mesh::new(verts, vec![(0..10u32).collect()]);
        let tris: Vec<[u32; 3]> = star.triangles().collect();
        assert_eq!(tris.len(), 8);
        let expected_area = 5.0 * r_out * r_in * (std::f32::consts::PI / 5.0).sin();
        let mut area_sum = 0.0;
        for t in tris {
            let (a, n) = tri_area_and_normal(&star, t);
            assert!(a > 1e-4 && n.z > 0.99, "star tri bad: {a}, {n:?}");
            area_sum += a;
        }
        assert!((area_sum - expected_area).abs() < 1e-3, "star area {area_sum} vs {expected_area}");
        // Ray between two star tips (outside star, inside convex hull) must miss.
        let mid_ang = std::f32::consts::TAU / 10.0;
        let notch_p = Vec3::new(1.3 * mid_ang.cos(), 1.3 * mid_ang.sin(), 5.0);
        assert!(star.raycast(notch_p, -Vec3::Z).is_none());

        // L-shape with collinear vertices along edges (9 verts -> 7 tris, area 3.0).
        let col_l = Mesh::new(
            vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(2.0, 0.0, 0.0),
                Vec3::new(2.0, 1.0, 0.0),
                Vec3::new(1.0, 1.0, 0.0),
                Vec3::new(1.0, 1.5, 0.0),
                Vec3::new(1.0, 2.0, 0.0),
                Vec3::new(0.0, 2.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
            ],
            vec![(0..9u32).collect()],
        );
        let col_tris: Vec<[u32; 3]> = col_l.triangles().collect();
        assert_eq!(col_tris.len(), 7);
        let col_area: f32 = col_tris
            .iter()
            .map(|&t| {
                let (a, n) = tri_area_and_normal(&col_l, t);
                assert!(n.z >= -1e-4, "collinear L inverted: {n:?}");
                a
            })
            .sum();
        assert!((col_area - 3.0).abs() < 1e-4);

        // Completely collinear 5-gon must yield 3 finite tris without panicking.
        let flat = Mesh::new(
            (0..5).map(|i| Vec3::new(i as f32, 0.0, 0.0)).collect(),
            vec![vec![0, 1, 2, 3, 4]],
        );
        assert_eq!(flat.triangulate_face(&flat.faces[0]).len(), 3);
        assert!(flat.triangulate_face(&[0, 1]).is_empty());
    }

    #[test]
    fn face_materials_survive_mesh_edit_ops() {
        let mut cube = primitives::cube(2.0);
        for fi in 0..cube.faces.len() {
            cube.set_face_material(fi, (fi % 3) as u16);
        }
        assert!(cube.has_face_materials());

        // append
        let mut b = primitives::cube(1.0);
        b.set_face_material(0, 4);
        let mut combined = cube.clone();
        combined.append(&b);
        assert_eq!(combined.face_materials.len(), 12);
        assert_eq!(combined.face_material(6), 4);
        assert_eq!(combined.face_material(2), 2);

        // extrude
        let mut ex = cube.clone();
        let top_fi = 1usize;
        let top_slot = ex.face_material(top_fi);
        assert_ne!(top_slot, 0);
        let sel: HashSet<u32> = ex.faces[top_fi].iter().copied().collect();
        ex.extrude(&sel);
        assert_eq!(ex.face_materials.len(), ex.faces.len());
        assert_eq!(ex.face_material(top_fi), top_slot);
        // The 4 new side walls inherit the extruded cap's slot.
        for fi in 6..ex.faces.len() {
            assert_eq!(ex.face_material(fi), top_slot);
        }

        // inset
        let mut ins = cube.clone();
        let f2_slot = ins.face_material(2);
        let sel2: HashSet<u32> = ins.faces[2].iter().copied().collect();
        ins.inset(&sel2, 0.25);
        assert_eq!(ins.face_materials.len(), ins.faces.len());
        assert_eq!(ins.face_material(2), f2_slot);
        for fi in 6..ins.faces.len() {
            assert_eq!(ins.face_material(fi), f2_slot);
        }

        // delete_faces
        let mut del = cube.clone();
        let del_sel: HashSet<u32> = del.faces[0].iter().copied().collect();
        del.delete_faces(&del_sel);
        assert_eq!(del.faces.len(), 5);
        assert_eq!(del.face_materials.len(), 5);
        assert_eq!(del.face_material(0), cube.face_material(1));
        assert_eq!(del.face_material(1), cube.face_material(2));

        // merge_by_distance (collapsing a degenerate face preserves remaining slots)
        let mut mg = cube.clone();
        let dup = mg.clone();
        mg.append(&dup);
        mg.merge_by_distance(1e-3);
        assert_eq!(mg.face_materials.len(), mg.faces.len());
        assert_eq!(mg.face_material(2), 2);

        // subdivide
        let sub = cube.subdivide(true);
        assert_eq!(sub.face_materials.len(), sub.faces.len());
        for fi in 0..6 {
            let expected = cube.face_material(fi);
            for c in 0..4 {
                assert_eq!(sub.face_material(fi * 4 + c), expected);
            }
        }

        // flip_all & flip_faces preserve slots
        let mut fl = cube.clone();
        fl.flip_all();
        assert_eq!(fl.face_materials, cube.face_materials);

        // duplicate_faces
        let mut dp = cube.clone();
        dp.duplicate_faces(&[1, 2]);
        assert_eq!(dp.face_materials.len(), 8);
        assert_eq!(dp.face_material(6), cube.face_material(1));
        assert_eq!(dp.face_material(7), cube.face_material(2));
    }

    #[test]
    fn bvh_raycast_matches_bruteforce_on_spheres_ngons_and_misses() {
        // Empty mesh safety
        let empty = Mesh::default();
        let empty_bvh = MeshBvh::build(&empty);
        assert!(empty_bvh.is_empty());
        assert_eq!(empty_bvh.bounds(), None);
        assert_eq!(empty_bvh.raycast(Vec3::Z * 5.0, -Vec3::Z), None);
        assert!(!empty_bvh.raycast_any_within(Vec3::Z * 5.0, -Vec3::Z, 10.0));
        let mut q = vec![99];
        empty_bvh.query_sphere_faces(Vec3::ZERO, 1.0, &mut q);
        assert!(q.is_empty());

        // UV sphere: hits, grazing rays, axis-aligned boundary rays, misses
        let sphere = primitives::uv_sphere(32, 20, 1.5);
        let bvh = MeshBvh::build(&sphere);
        assert_eq!(bvh.tri_count(), sphere.tri_count());
        let (blo, bhi) = bvh.bounds().unwrap();
        let (mlo, mhi) = sphere.bounds().unwrap();
        assert!(blo.distance(mlo) < 1e-5 && bhi.distance(mhi) < 1e-5);

        let mut rays = Vec::new();
        for i in 0..120 {
            let fi = i as f32;
            let theta = fi * 0.6180339 * std::f32::consts::TAU;
            let phi = ((fi / 120.0) * 2.0 - 1.0) * 1.4;
            let origin = Vec3::new(theta.cos() * phi.cos(), theta.sin() * phi.cos(), phi.sin()) * 4.0;
            let offset = Vec3::new((fi * 1.7).sin(), (fi * 2.3).cos(), (fi * 0.9).sin()) * 1.8;
            let dir = (offset - origin).normalize();
            rays.push((origin, dir));
        }
        // Include axis-aligned rays (dir components == 0.0) and exact misses.
        rays.extend([
            (Vec3::new(0.0, 0.0, 5.0), -Vec3::Z),
            (Vec3::new(1.5, 0.0, 5.0), -Vec3::Z),
            (Vec3::new(-1.5, 0.0, 5.0), -Vec3::Z),
            (Vec3::new(0.0, 5.0, 0.0), -Vec3::Y),
            (Vec3::new(5.0, 0.0, 0.0), -Vec3::X),
            (Vec3::new(0.0, 0.0, 5.0), Vec3::Z),   // pointing away
            (Vec3::new(3.0, 3.0, 5.0), -Vec3::Z),  // clear miss
            (Vec3::new(0.0, 0.0, 0.0), Vec3::X),   // inside sphere
        ]);

        let mut hit_count = 0usize;
        let mut miss_count = 0usize;
        for &(origin, dir) in &rays {
            let expected = sphere.raycast(origin, dir);
            let got = bvh.raycast(origin, dir);
            match (expected, got) {
                (Some((et, ef)), Some((gt, gf))) => {
                    hit_count += 1;
                    assert!((et - gt).abs() < 1e-5, "t mismatch: brute={et} bvh={gt} ray=({origin:?}, {dir:?})");
                    assert_eq!(ef, gf, "face mismatch at t={et}: brute={ef} bvh={gf}");
                    assert!(bvh.raycast_any_within(origin, dir, gt + 1e-3));
                    if gt > 0.02 {
                        assert!(!bvh.raycast_any_within(origin, dir, gt - 0.01));
                    }
                }
                (None, None) => {
                    miss_count += 1;
                    assert!(!bvh.raycast_any_within(origin, dir, 100.0));
                }
                _ => panic!("hit/miss mismatch: expected={expected:?} got={got:?} ray=({origin:?}, {dir:?})"),
            }
        }
        assert!(hit_count > 30 && miss_count > 10, "hits={hit_count} misses={miss_count}");

        // Concave L-shape n-gon: solid arms hit, concave notch misses identically.
        let l_ngon = Mesh::new(
            vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(2.0, 0.0, 0.0),
                Vec3::new(2.0, 1.0, 0.0),
                Vec3::new(1.0, 1.0, 0.0),
                Vec3::new(1.0, 2.0, 0.0),
                Vec3::new(0.0, 2.0, 0.0),
            ],
            vec![vec![0, 1, 2, 3, 4, 5]],
        );
        let l_bvh = MeshBvh::build(&l_ngon);
        for &(x, y) in &[(0.5, 0.5), (1.5, 0.5), (0.5, 1.5), (1.5, 1.5), (2.5, 0.5), (0.0, 0.0)] {
            let o = Vec3::new(x, y, 5.0);
            let d = -Vec3::Z;
            assert_eq!(l_bvh.raycast(o, d), l_ngon.raycast(o, d), "L-ngon mismatch at ({x}, {y})");
        }
    }

    #[test]
    fn bvh_query_sphere_faces_matches_bruteforce() {
        let sphere = primitives::uv_sphere(24, 16, 1.0);
        let bvh = MeshBvh::build(&sphere);
        let mut got = vec![12345]; // pre-filled to confirm clear()

        for &(center, radius) in &[
            (Vec3::new(0.0, 0.0, 1.0), 0.35),
            (Vec3::new(1.0, 0.0, 0.0), 0.5),
            (Vec3::new(5.0, 5.0, 5.0), 0.5),
            (Vec3::ZERO, 2.0),
        ] {
            bvh.query_sphere_faces(center, radius, &mut got);
            let r2 = radius * radius;
            let mut expected = Vec::new();
            for (fi, f) in sphere.faces.iter().enumerate() {
                let mut hit = false;
                sphere.for_each_face_tri(f, |[i0, i1, i2]| {
                    let a = sphere.verts[f[i0] as usize];
                    let b = sphere.verts[f[i1] as usize];
                    let c = sphere.verts[f[i2] as usize];
                    if point_tri_dist_sq(center, a, b - a, c - a) <= r2 {
                        hit = true;
                    }
                });
                if hit {
                    expected.push(fi);
                }
            }
            assert_eq!(got, expected, "sphere query mismatch for center={center:?}, r={radius}");
        }
    }

    #[test]
    fn bvh_5k_sphere_benchmark_and_parity() {
        // 64 x 41 UV sphere = 5,120 triangles.
        let sphere = primitives::uv_sphere(64, 41, 1.0);
        assert!(sphere.tri_count() >= 5000, "tri_count={}", sphere.tri_count());

        let t_build = std::time::Instant::now();
        let bvh = MeshBvh::build(&sphere);
        let build_us = t_build.elapsed().as_micros();

        // 400 deterministic rays (mix of hits and misses).
        let rays: Vec<(Vec3, Vec3)> = (0..400)
            .map(|i| {
                let f = i as f32;
                let a = f * 0.73;
                let b = ((f * 0.37).sin()) * 1.2;
                let origin = Vec3::new(a.cos() * 3.0, a.sin() * 3.0, b * 2.0);
                let target = Vec3::new((f * 1.1).sin() * 1.2, (f * 1.9).cos() * 1.2, (f * 0.5).sin() * 1.2);
                (origin, (target - origin).normalize())
            })
            .collect();

        let t_brute = std::time::Instant::now();
        let brute_res: Vec<Option<(f32, usize)>> = rays.iter().map(|&(o, d)| sphere.raycast(o, d)).collect();
        let brute_elapsed = t_brute.elapsed();

        let t_bvh = std::time::Instant::now();
        let bvh_res: Vec<Option<(f32, usize)>> = rays.iter().map(|&(o, d)| bvh.raycast(o, d)).collect();
        let bvh_elapsed = t_bvh.elapsed();

        assert_eq!(brute_res.len(), bvh_res.len());
        for (i, (br, bv)) in brute_res.iter().zip(&bvh_res).enumerate() {
            match (br, bv) {
                (Some((bt, bf)), Some((vt, vf))) => {
                    assert!((bt - vt).abs() < 1e-5 && bf == vf, "ray {i}: brute={br:?} bvh={bv:?}");
                }
                (None, None) => {}
                _ => panic!("ray {i}: brute={br:?} bvh={bv:?}"),
            }
        }

        let speedup = brute_elapsed.as_secs_f64() / bvh_elapsed.as_secs_f64().max(1e-9);
        eprintln!(
            "[bench MeshBvh 5k sphere ({} tris, {} rays)] build={}us, brute={:?}, bvh={:?}, speedup={:.1}x",
            sphere.tri_count(),
            rays.len(),
            build_us,
            brute_elapsed,
            bvh_elapsed,
            speedup
        );
        assert!(
            speedup > 2.0,
            "expected MeshBvh to beat brute-force by >2x on 5k tris (got {:.2}x: brute={:?}, bvh={:?})",
            speedup,
            brute_elapsed,
            bvh_elapsed
        );
    }

    #[test]
    fn make_mut_increments_rev_even_when_uniquely_owned() {
        let mut mr = MeshRef::new(crate::primitives::cube(2.0));
        assert_eq!(Arc::strong_count(&mr.0), 1);
        assert_eq!(Arc::weak_count(&mr.0), 0);
        let k0 = mr.cache_key();
        let before = mr.get().clone();

        mr.make_mut().verts[0].x += 0.25;
        let k1 = mr.cache_key();
        assert_eq!(k0.0, k1.0, "uniquely-owned Arc::make_mut mutates in place");
        assert_ne!(k0.1, k1.1, "rev must advance on first in-place mutation");
        assert_ne!(k0, k1);

        mr.make_mut().verts[0].x -= 0.25;
        let k2 = mr.cache_key();
        assert_eq!(k1.0, k2.0);
        assert_ne!(k1.1, k2.1, "rev must advance on second in-place mutation");
        assert_ne!(k1, k2);

        // Mesh equality ignores MeshRev.
        assert_eq!(*mr.get(), before);
    }
}
