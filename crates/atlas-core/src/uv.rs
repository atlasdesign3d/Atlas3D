//! Per-face-corner UV coordinates and unwrap operators.
//!
//! `Mesh::uvs` runs parallel to `Mesh::faces`: `uvs[i][k]` is the texture
//! coordinate of corner `k` of face `i`. An empty `uvs` means "no UVs".
//! Every reader here is defensive: a ragged layer never panics, it just
//! yields `(0, 0)` for missing corners. V = 0 is the bottom (like Blender);
//! importers/exporters flip to their own convention.

use crate::mesh::Mesh;
use glam::{Vec2, Vec3};
use std::collections::{HashMap, HashSet};
use std::f32::consts::{PI, TAU};

mod advanced;

impl Mesh {
    /// True when every face has exactly one UV per corner.
    pub fn has_uvs(&self) -> bool {
        !self.faces.is_empty()
            && self.uvs.len() == self.faces.len()
            && self.uvs.iter().zip(&self.faces).all(|(u, f)| u.len() == f.len())
    }

    /// Enforce the layer invariant: drop it when empty, else pad/truncate
    /// every face to one UV per corner.
    pub fn fix_uvs(&mut self) {
        if self.uvs.iter().all(|u| u.is_empty()) {
            self.uvs.clear();
            return;
        }
        self.uvs.resize(self.faces.len(), Vec::new());
        for (u, f) in self.uvs.iter_mut().zip(&self.faces) {
            u.resize(f.len(), Vec2::ZERO);
            u.truncate(f.len());
        }
    }

    pub fn clear_uvs(&mut self) {
        self.uvs.clear();
    }

    /// Safe UV of one corner (missing data reads as (0, 0), never panics).
    pub fn uv_corner(&self, fi: usize, k: usize) -> Vec2 {
        self.uvs.get(fi).and_then(|u| u.get(k)).copied().unwrap_or(Vec2::ZERO)
    }

    /// UVs of one face (zero-padded when the layer is ragged).
    pub fn face_uvs(&self, fi: usize) -> Vec<Vec2> {
        let n = self.faces.get(fi).map(|f| f.len()).unwrap_or(0);
        (0..n).map(|k| self.uv_corner(fi, k)).collect()
    }

    pub fn set_face_uvs(&mut self, fi: usize, u: &[Vec2]) {
        if fi >= self.faces.len() {
            return;
        }
        if self.uvs.len() != self.faces.len() {
            self.uvs.resize(self.faces.len(), Vec::new());
        }
        let mut v = u.to_vec();
        v.resize(self.faces[fi].len(), Vec2::ZERO);
        v.truncate(self.faces[fi].len());
        self.uvs[fi] = v;
    }

    /// Reverse a face and its UVs together.
    pub fn flip_face(&mut self, fi: usize) {
        if let Some(f) = self.faces.get_mut(fi) {
            f.reverse();
        }
        if let Some(u) = self.uvs.get_mut(fi) {
            u.reverse();
        }
    }

    /// Keep only the faces flagged in `keep` (faces + UVs together).
    pub(crate) fn keep_faces(&mut self, keep: &[bool]) {
        let uvs = std::mem::take(&mut self.uvs);
        let mut nf = Vec::with_capacity(self.faces.len());
        let mut nu = Vec::with_capacity(uvs.len());
        for (i, f) in self.faces.drain(..).enumerate() {
            if keep.get(i).copied().unwrap_or(false) {
                nf.push(f);
                if !uvs.is_empty() {
                    nu.push(uvs.get(i).cloned().unwrap_or_default());
                }
            }
        }
        self.faces = nf;
        if !uvs.is_empty() {
            self.uvs = nu;
        }
    }

    /// Remove consecutive duplicate corners of one face (face + UVs together).
    pub(crate) fn dedup_face(&mut self, fi: usize) {
        let Some(f) = self.faces.get(fi).cloned() else { return };
        let has = !self.uvs.is_empty();
        let u = self.uvs.get(fi).cloned().unwrap_or_default();
        let mut nf = Vec::with_capacity(f.len());
        let mut nu = Vec::with_capacity(f.len());
        for (k, v) in f.iter().enumerate() {
            if nf.last() == Some(v) {
                continue;
            }
            nf.push(*v);
            if has {
                nu.push(u.get(k).copied().unwrap_or(Vec2::ZERO));
            }
        }
        if nf.len() > 1 && nf.first() == nf.last() {
            nf.pop();
            nu.pop();
        }
        self.faces[fi] = nf;
        if has {
            self.uvs.resize(self.faces.len(), Vec::new());
            self.uvs[fi] = nu;
        }
    }

    /// Record UVs for a face that was just pushed (no-op without a layer).
    pub(crate) fn push_face_uv(&mut self, mut u: Vec<Vec2>) {
        if self.uvs.is_empty() {
            return;
        }
        while self.uvs.len() + 1 < self.faces.len() {
            self.uvs.push(Vec::new());
        }
        let want = self.faces.last().map(|f| f.len()).unwrap_or(0);
        u.resize(want, Vec2::ZERO);
        u.truncate(want);
        self.uvs.push(u);
    }

    /// Extend the layer after `append` (`prev_faces` = own face count before;
    /// `self.faces` already holds both meshes' faces).
    pub(crate) fn append_uvs(&mut self, other: &Mesh, prev_faces: usize) {
        if self.uvs.is_empty() && other.uvs.is_empty() {
            return;
        }
        let mut head: Vec<Vec<Vec2>> = (0..prev_faces).map(|i| self.uvs.get(i).cloned().unwrap_or_default()).collect();
        for (u, f) in head.iter_mut().zip(self.faces.iter().take(prev_faces)) {
            u.resize(f.len(), Vec2::ZERO);
            u.truncate(f.len());
        }
        self.uvs = head;
        for (k, f) in other.faces.iter().enumerate() {
            let mut u = other.uvs.get(k).cloned().unwrap_or_default();
            u.resize(f.len(), Vec2::ZERO);
            u.truncate(f.len());
            self.uvs.push(u);
        }
    }

    /// Corner UVs of ordered edges `(a, b) -> (uv_a, uv_b)` for the given faces.
    pub(crate) fn ordered_edge_uvs(&self, faces: &[usize]) -> HashMap<(u32, u32), (Vec2, Vec2)> {
        let mut m = HashMap::new();
        for &fi in faces {
            let (Some(f), Some(u)) = (self.faces.get(fi), self.uvs.get(fi)) else { continue };
            if u.len() != f.len() {
                continue;
            }
            for k in 0..f.len() {
                m.insert((f[k], f[(k + 1) % f.len()]), (u[k], u[(k + 1) % u.len()]));
            }
        }
        m
    }

    /// Sensible UVs for a brand-new face: project its corners on the face's
    /// own dominant plane and normalize to 0..1.
    pub(crate) fn planar_face_uv(&self, face: &[u32]) -> Vec<Vec2> {
        let pts: Vec<Vec3> = face.iter().map(|&v| self.verts.get(v as usize).copied().unwrap_or(Vec3::ZERO)).collect();
        if pts.len() < 3 {
            return vec![Vec2::ZERO; pts.len()];
        }
        let n = (pts[1] - pts[0]).cross(pts[2] - pts[0]).abs();
        let (ai, bi) = if n.x >= n.y && n.x >= n.z { (1, 2) } else if n.y >= n.z { (0, 2) } else { (0, 1) };
        let raw: Vec<Vec2> = pts.iter().map(|p| Vec2::new(p[ai], p[bi])).collect();
        let (lo, size) = bbox(&raw);
        raw.iter().map(|q| (*q - lo) / size).collect()
    }

    /// Duplicate whole faces (verts + UVs). Returns the new verts.
    pub fn duplicate_faces(&mut self, faces: &[usize]) -> HashSet<u32> {
        let mut map = HashMap::new();
        let mut new_faces = Vec::new();
        let mut new_uvs = Vec::new();
        for &fi in faces {
            let (Some(f), u) = (self.faces.get(fi).cloned(), self.face_uvs(fi)) else { continue };
            let nf: Vec<u32> = f
                .iter()
                .map(|&v| {
                    *map.entry(v).or_insert_with(|| {
                        self.verts.push(self.verts[v as usize]);
                        self.verts.len() as u32 - 1
                    })
                })
                .collect();
            new_faces.push(nf);
            new_uvs.push(u);
        }
        let had = !self.uvs.is_empty();
        self.faces.extend(new_faces);
        if had {
            while self.uvs.len() + new_uvs.len() < self.faces.len() {
                self.uvs.push(Vec::new());
            }
            self.uvs.truncate(self.faces.len() - new_uvs.len());
            self.uvs.extend(new_uvs);
        }
        map.values().copied().collect()
    }

    /// Interpolated UVs for `subdivide`: corners keep theirs, edge points get
    /// the midpoint of their edge corners, face points the face average.
    pub(crate) fn subdiv_uvs(
        &self,
        edge_idx: &HashMap<(u32, u32), usize>,
        edge_corners: &[Vec<(usize, usize, usize)>],
    ) -> Vec<Vec<Vec2>> {
        if self.uvs.is_empty() {
            return Vec::new();
        }
        let edge_uv: Vec<Vec2> = edge_corners
            .iter()
            .map(|list| {
                if list.is_empty() {
                    return Vec2::ZERO;
                }
                let s: Vec2 = list.iter().map(|&(fi, a, b)| (self.uv_corner(fi, a) + self.uv_corner(fi, b)) * 0.5).sum();
                s / list.len() as f32
            })
            .collect();
        let face_uv: Vec<Vec2> = (0..self.faces.len())
            .map(|fi| {
                let u = self.face_uvs(fi);
                if u.is_empty() {
                    Vec2::ZERO
                } else {
                    u.iter().sum::<Vec2>() / u.len() as f32
                }
            })
            .collect();
        let mut out = Vec::new();
        for (fi, f) in self.faces.iter().enumerate() {
            let n = f.len();
            for i in 0..n {
                let (cur, next, prev) = (f[i], f[(i + 1) % n], f[(i + n - 1) % n]);
                let e1 = edge_idx.get(&crate::mesh::ekey(cur, next)).copied().unwrap_or(0);
                let e0 = edge_idx.get(&crate::mesh::ekey(prev, cur)).copied().unwrap_or(0);
                out.push(vec![self.uv_corner(fi, i), edge_uv.get(e1).copied().unwrap_or(Vec2::ZERO), face_uv[fi], edge_uv.get(e0).copied().unwrap_or(Vec2::ZERO)]);
            }
        }
        out
    }

    // ------------------------------------------------------------ unwrapping

    fn target_faces(&self, faces: Option<&[usize]>) -> Vec<usize> {
        match faces {
            Some(list) => list.iter().copied().filter(|&fi| fi < self.faces.len()).collect(),
            None => (0..self.faces.len()).collect(),
        }
    }

    /// Dominant axis (0/1/2) of the average normal of `faces` (None = all).
    pub fn dominant_axis(&self, faces: Option<&[usize]>) -> usize {
        let list = self.target_faces(faces);
        let n: Vec3 = list.iter().map(|&fi| self.face_normal(&self.faces[fi])).sum();
        let a = n.abs();
        if a.x >= a.y && a.x >= a.z {
            0
        } else if a.y >= a.z {
            1
        } else {
            2
        }
    }

    /// Project the faces on one plane (single island over the whole selection).
    /// `axis`: 0 = YZ plane, 1 = XZ, 2 = XY.
    pub fn unwrap_planar(&mut self, faces: Option<&[usize]>, axis: usize) {
        let list = self.target_faces(faces);
        if list.is_empty() {
            return;
        }
        let (ai, bi) = match axis % 3 {
            0 => (1, 2),
            1 => (0, 2),
            _ => (0, 1),
        };
        let mut raw: Vec<(usize, Vec<Vec2>)> = Vec::new();
        let mut lo = Vec2::splat(f32::MAX);
        let mut hi = Vec2::splat(f32::MIN);
        for &fi in &list {
            let f = &self.faces[fi];
            let pts: Vec<Vec2> =
                f.iter().map(|&v| {
                    let p = self.verts[v as usize];
                    Vec2::new(p[ai], p[bi])
                }).collect();
            for q in &pts {
                lo = lo.min(*q);
                hi = hi.max(*q);
            }
            raw.push((fi, pts));
        }
        let size = (hi - lo).max(Vec2::splat(1e-6));
        for (fi, pts) in raw {
            let u: Vec<Vec2> = pts.iter().map(|q| (*q - lo) / size).collect();
            self.set_face_uvs(fi, &u);
        }
    }

    /// Dominant-axis projection of one face in world units (mirrored on
    /// negative sides so text reads correctly).
    fn box_project(&self, fi: usize) -> Vec<Vec2> {
        let f = &self.faces[fi];
        if f.len() < 3 {
            return vec![Vec2::ZERO; f.len()];
        }
        let nrm = self.face_normal(f);
        let n = nrm.abs();
        let (di, ai, bi) = if n.x >= n.y && n.x >= n.z { (0, 1, 2) } else if n.y >= n.z { (1, 0, 2) } else { (2, 0, 1) };
        let mut pts: Vec<Vec2> =
            f.iter().map(|&v| {
                let p = self.verts[v as usize];
                Vec2::new(p[ai], p[bi])
            }).collect();
        if nrm[di] < 0.0 {
            let c = pts.iter().sum::<Vec2>() / pts.len() as f32;
            for q in &mut pts {
                q.x = 2.0 * c.x - q.x;
            }
        }
        pts
    }

    /// Box projection: every face fills 0..1 (overlapping islands, good for
    /// tiling/grid textures).
    pub fn unwrap_box(&mut self, faces: Option<&[usize]>) {
        let list = self.target_faces(faces);
        for &fi in &list {
            let pts = self.box_project(fi);
            let (lo, size) = bbox(&pts);
            let u: Vec<Vec2> = pts.iter().map(|q| (*q - lo) / size).collect();
            self.set_face_uvs(fi, &u);
        }
    }

    /// Smart projection: box projection with shared world scale, packed into
    /// 0..1 without overlaps (good for painting and baking).
    pub fn unwrap_smart(&mut self, faces: Option<&[usize]>) {
        let list = self.target_faces(faces);
        let islands: Vec<(usize, Vec<Vec2>)> = list.iter().map(|&fi| (fi, self.box_project(fi))).collect();
        self.pack_islands(&islands);
    }

    /// Cylindrical projection around Z, packed into 0..1.
    pub fn unwrap_cylindrical(&mut self, faces: Option<&[usize]>) {
        let list = self.target_faces(faces);
        if list.is_empty() {
            return;
        }
        let mut islands = Vec::new();
        for &fi in &list {
            let f = &self.faces[fi];
            if f.len() < 3 {
                islands.push((fi, vec![Vec2::ZERO; f.len()]));
                continue;
            }
            let pts: Vec<Vec3> = f.iter().map(|&v| self.verts[v as usize]).collect();
            let r = (pts.iter().map(|p| (p.x * p.x + p.y * p.y).sqrt()).sum::<f32>() / pts.len() as f32).max(1e-6);
            let mut th: Vec<f32> = pts.iter().map(|p| p.y.atan2(p.x)).collect();
            unwrap_angles(&mut th);
            let raw: Vec<Vec2> = pts.iter().zip(&th).map(|(p, &t)| Vec2::new(t * r, p.z)).collect();
            islands.push((fi, raw));
        }
        self.pack_islands(&islands);
    }

    /// Spherical projection around the selection center, packed into 0..1.
    pub fn unwrap_spherical(&mut self, faces: Option<&[usize]>) {
        let list = self.target_faces(faces);
        if list.is_empty() {
            return;
        }
        let mut c = Vec3::ZERO;
        let mut n = 0;
        for &fi in &list {
            for &v in &self.faces[fi].clone() {
                c += self.verts[v as usize];
                n += 1;
            }
        }
        c /= n.max(1) as f32;
        let mut islands = Vec::new();
        for &fi in &list {
            let f = &self.faces[fi];
            if f.len() < 3 {
                islands.push((fi, vec![Vec2::ZERO; f.len()]));
                continue;
            }
            let pts: Vec<Vec3> = f.iter().map(|&v| self.verts[v as usize]).collect();
            let r = (pts.iter().map(|p| (*p - c).length()).sum::<f32>() / pts.len() as f32).max(1e-6);
            let mut th: Vec<f32> = pts.iter().map(|p| (p.y - c.y).atan2(p.x - c.x)).collect();
            unwrap_angles(&mut th);
            let raw: Vec<Vec2> = pts
                .iter()
                .zip(&th)
                .map(|(p, &t)| {
                    let ph = ((p.z - c.z) / r).clamp(-1.0, 1.0).acos();
                    Vec2::new(t * r, ph * r)
                })
                .collect();
            islands.push((fi, raw));
        }
        self.pack_islands(&islands);
    }

    /// Pack world-scale islands into 0..1 (shelf packing, shared density).
    fn pack_islands(&mut self, islands: &[(usize, Vec<Vec2>)]) {
        if islands.is_empty() {
            return;
        }
        let margin = 0.015;
        let mut items: Vec<(usize, Vec<Vec2>, f32, f32)> = Vec::with_capacity(islands.len());
        let mut max_side = 1e-6f32;
        for (fi, pts) in islands {
            let (lo, hi) = (pts.iter().fold(Vec2::splat(f32::MAX), |a, q| a.min(*q)), pts.iter().fold(Vec2::splat(f32::MIN), |a, q| a.max(*q)));
            let s = (hi - lo).max(Vec2::splat(0.0));
            max_side = max_side.max(s.x.max(s.y));
            items.push((*fi, pts.iter().map(|q| *q - lo).collect(), s.x, s.y));
        }
        for (_, pts, w, h) in &mut items {
            for q in pts.iter_mut() {
                *q /= max_side;
            }
            *w /= max_side;
            *h /= max_side;
        }
        items.sort_by(|a, b| b.3.total_cmp(&a.3));
        // Shelf width: about a square for the total area, so many equal
        // islands (a cube's faces) do not end up in one thin column.
        let area: f32 = items.iter().map(|(_, _, w, h)| (w + margin) * (h + margin)).sum();
        let shelf = (area.sqrt() * 1.1).max(items.iter().fold(0.0f32, |m, it| m.max(it.2)));
        let mut placed: Vec<(usize, Vec<Vec2>, f32, f32, f32, f32)> = Vec::with_capacity(items.len());
        let (mut x, mut y, mut row_h, mut used_w) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for (fi, pts, w, h) in items {
            let (w, h) = (w.max(1e-4), h.max(1e-4));
            if x + w > shelf && x > 0.0 {
                used_w = used_w.max(x);
                x = 0.0;
                y += row_h + margin;
                row_h = 0.0;
            }
            placed.push((fi, pts, w, h, x, y));
            x += w + margin;
            row_h = row_h.max(h);
        }
        used_w = used_w.max(x - margin).max(1e-6);
        let total_h = (y + row_h).max(1e-6);
        let s = 1.0 / used_w.max(total_h);
        for (fi, pts, _, _, px, py) in placed {
            let u: Vec<Vec2> = pts.iter().map(|q| Vec2::new((px + q.x) * s, (py + q.y) * s)).collect();
            self.set_face_uvs(fi, &u);
        }
    }
}

/// Bounding box as (min, size) with a guarded non-zero size.
fn bbox(pts: &[Vec2]) -> (Vec2, Vec2) {
    let lo = pts.iter().fold(Vec2::splat(f32::MAX), |a, q| a.min(*q));
    let hi = pts.iter().fold(Vec2::splat(f32::MIN), |a, q| a.max(*q));
    (lo, (hi - lo).max(Vec2::splat(1e-6)))
}

/// Remove 2π jumps between consecutive angles (for cylindrical/spherical).
fn unwrap_angles(th: &mut [f32]) {
    for k in 1..th.len() {
        while th[k] - th[k - 1] > PI {
            th[k] -= TAU;
        }
        while th[k] - th[k - 1] < -PI {
            th[k] += TAU;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::Primitive;

    fn stays_valid(m: &Mesh) {
        assert!(m.has_uvs(), "UV layer broke: {} faces, {} uv faces", m.faces.len(), m.uvs.len());
    }

    #[test]
    fn primitives_have_uvs() {
        for p in Primitive::ALL {
            let m = p.build();
            assert!(m.has_uvs(), "{:?} has no UVs", p);
            for u in m.uvs.iter().flatten() {
                assert!(u.x >= -1e-4 && u.x <= 1.0001 && u.y >= -1e-4 && u.y <= 1.0001, "{:?} UV out of range: {u}", p);
            }
        }
    }

    #[test]
    fn box_unwrap_fills_unit_square() {
        let mut m = Primitive::Cube.build();
        m.clear_uvs();
        m.unwrap_box(None);
        stays_valid(&m);
        for (fi, f) in m.faces.iter().enumerate() {
            let u = m.face_uvs(fi);
            assert_eq!(u.len(), f.len());
            let (mut lo, mut hi) = (Vec2::splat(1.0), Vec2::splat(0.0));
            for q in &u {
                lo = lo.min(*q);
                hi = hi.max(*q);
            }
            assert!(lo.x < 0.01 && lo.y < 0.01 && hi.x > 0.99 && hi.y > 0.99, "face {fi} does not fill 0..1: {lo} {hi}");
        }
    }

    #[test]
    fn packed_unwraps_stay_in_range() {
        for (name, f) in [
            ("smart", Mesh::unwrap_smart as fn(&mut Mesh, Option<&[usize]>)),
            ("cyl", Mesh::unwrap_cylindrical as fn(&mut Mesh, Option<&[usize]>)),
            ("sph", Mesh::unwrap_spherical as fn(&mut Mesh, Option<&[usize]>)),
            ("planar", |m: &mut Mesh, s: Option<&[usize]>| m.unwrap_planar(s, 2)),
        ] {
            let mut m = Primitive::UvSphere.build();
            m.clear_uvs();
            f(&mut m, None);
            stays_valid(&m);
            for u in m.uvs.iter().flatten() {
                assert!(u.x >= -1e-3 && u.x <= 1.001 && u.y >= -1e-3 && u.y <= 1.001, "{name} out of range: {u}");
            }
        }
    }

    #[test]
    fn smart_unwrap_uses_the_square() {
        // Faces of equal size must not be stacked into one thin column.
        let mut m = Primitive::Cube.build();
        m.clear_uvs();
        m.unwrap_smart(None);
        let hi = m.uvs.iter().flatten().fold(Vec2::ZERO, |a, u| a.max(*u));
        let lo = m.uvs.iter().flatten().fold(Vec2::ONE, |a, u| a.min(*u));
        assert!(hi.x - lo.x > 0.6 && hi.y - lo.y > 0.6, "layout {lo:?}..{hi:?} is too thin");
    }

    #[test]
    fn edit_ops_keep_uvs() {
        use std::collections::HashSet;
        let mut m = Primitive::Cube.build();
        let sel: HashSet<u32> = [4, 5, 6, 7].into_iter().collect();
        let cap = m.extrude(&sel);
        stays_valid(&m);
        let inner = m.inset(&cap, 0.3);
        stays_valid(&m);
        let _ = m.merge_at_center(&inner);
        stays_valid(&m);
        let sub = m.subdivide(true);
        stays_valid(&sub);
        let mut q = Primitive::Plane.build();
        let all: HashSet<u32> = (0..4).collect();
        q.extrude(&all);
        stays_valid(&q);
        q.fill(&[0, 1, 2, 5].into_iter().collect());
        stays_valid(&q);
        q.flip_faces(&all);
        stays_valid(&q);
        q.merge_by_distance(10.0);
        assert!(q.uvs.len() == q.faces.len(), "merge_all must keep the layer parallel");
        let mut d = Primitive::Cube.build();
        d.delete_faces(&[0, 1, 2, 3].into_iter().collect());
        stays_valid(&d);
        d.delete_verts(&[0, 1].into_iter().collect());
        stays_valid(&d);
        let mut a = Primitive::Cube.build();
        a.append(&Primitive::Plane.build());
        stays_valid(&a);
        let mut n = Primitive::Cube.build();
        n.clear_uvs();
        n.append(&Primitive::Plane.build());
        assert!(n.has_uvs(), "append must adopt the other's layer");
    }

    #[test]
    fn old_files_load_without_uvs() {
        // A .atlas file saved before UVs existed has no uv/texture keys.
        let mut v: serde_json::Value = serde_json::from_str(&crate::scene::Scene::startup().to_json()).unwrap();
        fn strip(v: &mut serde_json::Value) {
            match v {
                serde_json::Value::Object(o) => {
                    for k in ["uvs", "sculpt_mask", "base_tex", "normal_tex", "emit_tex"] {
                        o.remove(k);
                    }
                    for v in o.values_mut() {
                        strip(v);
                    }
                }
                serde_json::Value::Array(a) => a.iter_mut().for_each(strip),
                _ => {}
            }
        }
        strip(&mut v);
        let s = crate::scene::Scene::from_json(&serde_json::to_string(&v).unwrap()).unwrap();
        let m = s.objects[0].mesh().unwrap();
        assert!(m.uvs.is_empty() && m.sculpt_mask.is_empty());
        assert!(s.objects[0].material.base_tex.empty());
    }
}
