//! Sculpt mode brushes. Everything runs in mesh-local space; the app
//! converts the stroke (raycast hit, brush radius, grab motion) from world
//! space before calling [`Mesh::sculpt_dab`].

use crate::mesh::{ekey, fast_map_with_capacity, FastHashMap, Mesh};
use glam::Vec3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brush {
    Draw,
    Smooth,
    Grab,
    Inflate,
    Flatten,
    Mask,
    ClayStrips,
    Pinch,
    Crease,
    SnakeHook,
    Layer,
    Scrape,
    Stamp,
}

impl Brush {
    pub const ALL: [Brush; 13] = [Brush::Draw, Brush::Smooth, Brush::Grab, Brush::Inflate, Brush::Flatten, Brush::Mask, Brush::ClayStrips, Brush::Pinch, Brush::Crease, Brush::SnakeHook, Brush::Layer, Brush::Scrape, Brush::Stamp];

    /// English name (also the translation key).
    pub fn name(self) -> &'static str {
        match self {
            Brush::Draw => "Draw",
            Brush::Smooth => "Smooth",
            Brush::Grab => "Grab",
            Brush::Inflate => "Inflate",
            Brush::Flatten => "Flatten",
            Brush::ClayStrips => "Clay Strips",
            Brush::Pinch => "Pinch",
            Brush::Crease => "Crease",
            Brush::SnakeHook => "Snake Hook",
            Brush::Layer => "Layer",
            Brush::Scrape => "Scrape",
            Brush::Stamp => "Alpha Stamp",
            Brush::Mask => "Mask",
        }
    }

    /// English tooltip (also the translation key).
    pub fn tip(self) -> &'static str {
        match self {
            Brush::Draw => "Push the surface out (Shift: carve in)",
            Brush::Smooth => "Relax the surface (Shift: sharpen)",
            Brush::Grab => "Drag the surface with the pointer",
            Brush::Inflate => "Swell along each vertex normal (Shift: shrink)",
            Brush::Flatten => "Flatten toward the hit plane (Shift: raise)",
            Brush::ClayStrips => "Clay Strips",
            Brush::Pinch => "Pinch",
            Brush::Crease => "Crease",
            Brush::SnakeHook => "Snake Hook",
            Brush::Layer => "Layer",
            Brush::Scrape => "Scrape",
            Brush::Stamp => "Alpha Stamp",
            Brush::Mask => "Paint protection from other brushes (Shift: erase)",
        }
    }
}

/// One brush stamp in mesh-local space.
#[derive(Clone, Debug)]
pub struct Dab {
    pub center: Vec3,
    /// Surface normal at the hit (grab/smooth ignore it).
    pub normal: Vec3,
    pub radius: f32,
    /// 0..1, scaled by the falloff and the inverse mask.
    pub strength: f32,
    /// Grab only: local-space motion since the previous dab.
    pub delta: Vec3,
    /// Shift held: carve instead of draw, sharpen instead of smooth, and so on.
    pub invert: bool,
}

/// Smooth cosine falloff: 1 at the center, 0 at the rim.
fn falloff(d: f32, r: f32) -> f32 {
    if d >= r || r <= 0.0 {
        0.0
    } else {
        let t = d / r;
        0.5 + 0.5 * (t * std::f32::consts::PI).cos()
    }
}

impl Mesh {
    /// Mask value of one vertex (missing data reads as 0, never panics).
    pub fn mask_at(&self, v: usize) -> f32 {
        self.sculpt_mask.get(v).copied().unwrap_or(0.0).clamp(0.0, 1.0)
    }

    /// Make the mask cover every vertex (keeps already painted values).
    pub fn ensure_mask(&mut self) {
        self.sculpt_mask.resize(self.verts.len(), 0.0);
    }

    pub fn mask_clear(&mut self) {
        self.sculpt_mask.clear();
    }

    pub fn mask_invert(&mut self) {
        self.ensure_mask();
        for m in &mut self.sculpt_mask {
            *m = 1.0 - *m;
        }
    }

    /// Smooth the mask: each vertex becomes the average of itself and its
    /// edge neighbours, `passes` times (softens hard mask borders).
    pub fn mask_smooth(&mut self, passes: u32) {
        self.ensure_mask();
        let nv = self.verts.len();
        if nv == 0 {
            return;
        }
        let edges = self.edges();
        let mut offsets = vec![0u32; nv + 1];
        for &[a, b] in &edges {
            offsets[a as usize + 1] += 1;
            offsets[b as usize + 1] += 1;
        }
        for i in 0..nv {
            offsets[i + 1] += offsets[i];
        }
        let mut cursor = offsets[..nv].to_vec();
        let mut adj = vec![0u32; edges.len() * 2];
        for &[a, b] in &edges {
            let pa = cursor[a as usize] as usize;
            adj[pa] = b;
            cursor[a as usize] += 1;
            let pb = cursor[b as usize] as usize;
            adj[pb] = a;
            cursor[b as usize] += 1;
        }
        let mut cur = std::mem::take(&mut self.sculpt_mask);
        let mut next = vec![0.0f32; nv];
        for _ in 0..passes.max(1) {
            for i in 0..nv {
                let start = offsets[i] as usize;
                let end = offsets[i + 1] as usize;
                if start == end {
                    next[i] = cur[i];
                    continue;
                }
                let mut sum = cur[i];
                for &j in &adj[start..end] {
                    sum += cur[j as usize];
                }
                next[i] = (sum / (end - start + 1) as f32).clamp(0.0, 1.0);
            }
            std::mem::swap(&mut cur, &mut next);
        }
        self.sculpt_mask = cur;
    }

    pub fn mask_any(&self) -> bool {
        self.sculpt_mask.iter().any(|&m| m > 0.01)
    }

    /// Drop mask values of removed verts (parallel to `compact`).
    pub(crate) fn compact_mask(&mut self, keep: &[bool]) {
        if self.sculpt_mask.is_empty() {
            return;
        }
        if self.sculpt_mask.len() != keep.len() {
            self.sculpt_mask.clear(); // inconsistent: drop rather than misalign
            return;
        }
        let mut nm = Vec::new();
        for (on, m) in keep.iter().zip(self.sculpt_mask.iter()) {
            if *on {
                nm.push(*m);
            }
        }
        self.sculpt_mask = nm;
    }

    /// Repair layer lengths after loading (never fails, never panics).
    pub fn fix_layers(&mut self) {
        self.fix_uvs();
        if !self.sculpt_mask.is_empty() && self.sculpt_mask.len() != self.verts.len() {
            self.sculpt_mask.clear();
        }
        if !self.vcolors.is_empty() && self.vcolors.len() != self.verts.len() {
            self.vcolors.clear();
        }
    }

    /// Apply one brush stamp, optionally mirrored on X (local space).
    pub fn sculpt_dab(&mut self, brush: Brush, dab: &Dab, mirror_x: bool) {
        self.apply_dab(brush, dab);
        if mirror_x {
            let mut m = dab.clone();
            m.center.x = -m.center.x;
            m.normal.x = -m.normal.x;
            m.delta.x = -m.delta.x;
            self.apply_dab(brush, &m);
        }
    }

    /// All combinations of local-axis reflections; stamps on a symmetry plane
    /// are applied once, so the center does not receive twice the strength.
    pub fn sculpt_dab_axes(&mut self, brush: Brush, dab: &Dab, axes: [bool; 3], curve: Falloff) {
        if !axes[0] && !axes[1] && !axes[2] {
            self.apply_dab_curve(brush, dab, curve, None);
            return;
        }
        let mut centers = Vec::with_capacity(8);
        // Weights come from the pre-stroke positions so mirrored dabs stay symmetric.
        let base = self.verts.clone();
        for bits in 0..8 {
            if (0..3).any(|a| bits & (1<<a) != 0 && !axes[a]) { continue; }
            let sign = Vec3::new(if bits&1 == 0 {1.0} else {-1.0}, if bits&2 == 0 {1.0} else {-1.0}, if bits&4 == 0 {1.0} else {-1.0});
            let mut d = dab.clone(); d.center *= sign; d.normal *= sign; d.delta *= sign;
            if centers.iter().any(|p: &Vec3| p.distance_squared(d.center) < 1e-12) { continue; }
            centers.push(d.center);
            self.apply_dab_curve(brush, &d, curve, Some(&base));
        }
    }

    fn apply_dab(&mut self, brush: Brush, dab: &Dab) { self.apply_dab_curve(brush, dab, Falloff::Smooth, None); }

    fn apply_dab_curve(&mut self, brush: Brush, dab: &Dab, curve: Falloff, base: Option<&[Vec3]>) {
        if dab.radius <= 0.0 || dab.strength <= 0.0 || self.verts.is_empty() {
            return;
        }
        let r2 = dab.radius * dab.radius;
        if brush == Brush::Mask {
            self.ensure_mask();
            let query_verts: &[Vec3] = base.unwrap_or(&self.verts);
            for (i, &v) in query_verts.iter().enumerate() {
                let d2 = v.distance_squared(dab.center);
                if d2 >= r2 {
                    continue;
                }
                let f = if curve == Falloff::Constant { 1.0 } else { curve.weight(d2.sqrt(), dab.radius) };
                let w = f * dab.strength;
                if w > 0.0 {
                    let m = &mut self.sculpt_mask[i];
                    *m = (*m + if dab.invert { -w } else { w }).clamp(0.0, 1.0);
                }
            }
            return;
        }
        // Verts under the brush and their weight (falloff x strength x unmasked).
        let query_verts: &[Vec3] = base.unwrap_or(&self.verts);
        let has_mask = !self.sculpt_mask.is_empty();
        let mut hits: Vec<(usize, f32)> = Vec::new();
        for (i, &v) in query_verts.iter().enumerate() {
            let d2 = v.distance_squared(dab.center);
            if d2 >= r2 {
                continue;
            }
            let unmasked = if has_mask { 1.0 - self.mask_at(i) } else { 1.0 };
            if unmasked <= 0.0 {
                continue;
            }
            let f = if curve == Falloff::Constant { 1.0 } else { curve.weight(d2.sqrt(), dab.radius) };
            let w = f * dab.strength * unmasked;
            if w > 0.0 {
                hits.push((i, w));
            }
        }
        if hits.is_empty() {
            return;
        }
        let n = dab.normal.normalize_or(Vec3::Z);
        let s = if dab.invert { -1.0 } else { 1.0 };
        match brush {
            Brush::Draw => {
                let step = n * (dab.radius * s);
                for (i, w) in hits {
                    self.verts[i] += step * w;
                }
            }
            Brush::Inflate => {
                // Compute vertex normals ONLY for vertices under the brush.
                let mut hit_slot = vec![u32::MAX; self.verts.len()];
                for (k, &(vi, _)) in hits.iter().enumerate() {
                    hit_slot[vi] = k as u32;
                }
                let mut vn = vec![Vec3::ZERO; hits.len()];
                for f in &self.faces {
                    if !f.iter().any(|&vi| hit_slot[vi as usize] != u32::MAX) {
                        continue;
                    }
                    let fnrm = self.face_normal(f);
                    for &vi in f {
                        let slot = hit_slot[vi as usize];
                        if slot != u32::MAX {
                            vn[slot as usize] += fnrm;
                        }
                    }
                }
                let scale = dab.radius * s;
                for ((i, w), nrm) in hits.into_iter().zip(vn) {
                    self.verts[i] += nrm.normalize_or(Vec3::Z) * (scale * w);
                }
            }
            Brush::Grab | Brush::SnakeHook => {
                let delta = dab.delta * s;
                for (i, w) in hits {
                    self.verts[i] += delta * w;
                }
            }
            Brush::Flatten => {
                for (i, w) in hits {
                    let d = (self.verts[i] - dab.center).dot(n);
                    self.verts[i] -= n * (d * w.clamp(0.0, 1.0) * s);
                }
            }
            Brush::Smooth => {
                // Build neighbours ONLY for vertices under the brush (avoids full-mesh edges() & clone()).
                let mut hit_slot = vec![u32::MAX; self.verts.len()];
                for (k, &(vi, _)) in hits.iter().enumerate() {
                    hit_slot[vi] = k as u32;
                }
                let mut nb: Vec<Vec<u32>> = vec![Vec::new(); hits.len()];
                for f in &self.faces {
                    let len = f.len();
                    if len == 0 {
                        continue;
                    }
                    for k in 0..len {
                        let a = f[k];
                        let b = f[if k + 1 < len { k + 1 } else { 0 }];
                        let sa = hit_slot[a as usize];
                        if sa != u32::MAX {
                            let list = &mut nb[sa as usize];
                            if !list.contains(&b) {
                                list.push(b);
                            }
                        }
                        let sb = hit_slot[b as usize];
                        if sb != u32::MAX {
                            let list = &mut nb[sb as usize];
                            if !list.contains(&a) {
                                list.push(a);
                            }
                        }
                    }
                }
                let mut updated = Vec::with_capacity(hits.len());
                for ((i, w), list) in hits.iter().zip(&nb) {
                    if list.is_empty() {
                        updated.push(self.verts[*i]);
                        continue;
                    }
                    let mut sum = Vec3::ZERO;
                    for &j in list {
                        sum += self.verts[j as usize];
                    }
                    let avg = sum / list.len() as f32;
                    let k = w.clamp(0.0, 1.0) * s;
                    // Invert sharpens (pushes away from the average).
                    updated.push(self.verts[*i].lerp(avg, k));
                }
                for ((i, _), p) in hits.into_iter().zip(updated) {
                    self.verts[i] = p;
                }
            }
            Brush::ClayStrips | Brush::Layer | Brush::Scrape | Brush::Stamp => {
                let tangent = n.any_orthonormal_vector();
                let bitangent = n.cross(tangent);
                let inv_r_12 = 12.0 / dab.radius;
                for (i, w) in hits {
                    let rel = self.verts[i] - dab.center;
                    let height = rel.dot(n);
                    let target = match brush {
                        Brush::Scrape => 0.0,
                        Brush::Layer => dab.radius * 0.1 * s,
                        Brush::ClayStrips => dab.radius * 0.15 * s,
                        _ => dab.radius * 0.2 * s,
                    };
                    let alpha = if brush == Brush::Stamp {
                        // Built-in ridged alpha, projected in the hit tangent plane.
                        ((rel.dot(tangent) * inv_r_12).cos() * (rel.dot(bitangent) * inv_r_12).cos()).max(0.0)
                    } else {
                        1.0
                    };
                    if brush != Brush::Scrape || height * s > 0.0 {
                        self.verts[i] += n * ((target - height) * w.clamp(0.0, 1.0) * alpha);
                    }
                }
            }
            Brush::Pinch | Brush::Crease => {
                for (i, w) in hits {
                    let rel = dab.center - self.verts[i];
                    self.verts[i] += (rel - n * rel.dot(n)) * w * s * 0.5;
                    if brush == Brush::Crease {
                        self.verts[i] -= n * dab.radius * w * s * 0.2;
                    }
                }
            }
            Brush::Mask => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    fn dab(center: Vec3) -> Dab {
        Dab { center, normal: Vec3::Z, radius: 2.0, strength: 0.5, delta: Vec3::ZERO, invert: false }
    }

    #[test]
    fn mask_smooth_softens_border_and_keeps_range() {
        let mut m = primitives::grid(4, 2.0);
        m.ensure_mask();
        m.sculpt_mask[0] = 1.0;
        let total: f32 = m.sculpt_mask.iter().sum();
        m.mask_smooth(1);
        assert!(m.sculpt_mask[0] < 1.0 && m.sculpt_mask[0] > 0.0);
        assert!(m.sculpt_mask.iter().filter(|&&v| v > 0.0).count() > 1, "spreads to neighbours");
        assert!(m.sculpt_mask.iter().all(|&v| (0.0..=1.0).contains(&v)));
        assert!(total > 0.0);
        let mut empty = primitives::grid(4, 2.0);
        empty.mask_smooth(2); // no mask yet: stays all zero, never panics
        assert!(!empty.mask_any());
    }

    #[test]
    fn draw_pushes_along_normal() {
        let mut m = primitives::grid(4, 2.0);
        m.sculpt_dab(Brush::Draw, &dab(Vec3::ZERO), false);
        assert!(m.verts.iter().all(|v| v.z >= -1e-6));
        assert!(m.verts.iter().any(|v| v.z > 0.05), "center must rise");
        let mut c = primitives::grid(4, 2.0);
        let mut carve = dab(Vec3::ZERO);
        carve.invert = true;
        c.sculpt_dab(Brush::Draw, &carve, false);
        assert!(c.verts.iter().any(|v| v.z < -0.05), "inverted draw must carve");
    }

    #[test]
    fn smooth_relaxes_a_spike() {
        let mut m = primitives::grid(4, 2.0);
        m.verts[12] = Vec3::new(0.0, 0.0, 2.0);
        m.sculpt_dab(Brush::Smooth, &dab(Vec3::new(0.0, 0.0, 2.0)), false);
        assert!(m.verts[12].z < 2.0 && m.verts[12].z > 0.5, "spike must shrink, got {}", m.verts[12].z);
    }

    #[test]
    fn grab_follows_delta() {
        let mut m = primitives::grid(4, 2.0);
        let mut d = dab(Vec3::ZERO);
        d.delta = Vec3::new(1.0, 0.0, 0.0);
        m.sculpt_dab(Brush::Grab, &d, false);
        assert!(m.verts.iter().any(|v| v.x > 0.2));
        assert!(m.verts.iter().all(|v| v.z.abs() < 1e-6));
    }

    #[test]
    fn inflate_and_flatten() {
        let mut m = primitives::grid(4, 2.0);
        m.sculpt_dab(Brush::Inflate, &dab(Vec3::ZERO), false);
        assert!(m.verts.iter().any(|v| v.z > 0.05));
        let mut f = primitives::grid(4, 2.0);
        f.verts[12] = Vec3::new(0.0, 0.0, 1.0);
        let mut d = dab(Vec3::ZERO);
        d.strength = 1.0;
        d.radius = 3.0;
        f.sculpt_dab(Brush::Flatten, &d, false);
        assert!(f.verts[12].z < 0.5, "flatten must pull toward the plane, got {}", f.verts[12].z);
    }

    #[test]
    fn mask_blocks_and_paints() {
        let mut m = primitives::grid(4, 2.0);
        let mut paint = dab(Vec3::ZERO);
        paint.strength = 1.0;
        m.sculpt_dab(Brush::Mask, &paint, false);
        assert!(m.mask_any());
        let painted: Vec<Vec3> = m.verts.clone();
        m.sculpt_dab(Brush::Draw, &dab(Vec3::ZERO), false);
        // Fully masked center verts must not move.
        for (i, (a, b)) in painted.iter().zip(&m.verts).enumerate() {
            if m.mask_at(i) > 0.99 {
                assert_eq!(a, b);
            }
        }
        assert!(m.verts.iter().zip(&painted).any(|(a, b)| a != b), "unmasked rim must move");
        m.mask_invert();
        assert!(m.mask_at(0) > 0.5, "corner was unmasked, must be masked now");
        m.mask_clear();
        assert!(!m.mask_any());
    }

    #[test]
    fn mirror_x_duplicates_the_stroke() {
        let mut m = primitives::grid(8, 4.0);
        let mut d = dab(Vec3::new(1.0, 0.0, 0.0));
        d.radius = 0.6;
        m.sculpt_dab(Brush::Draw, &d, true);
        let left = m.verts.iter().filter(|v| v.x < -0.5 && v.z > 0.01).count();
        let right = m.verts.iter().filter(|v| v.x > 0.5 && v.z > 0.01).count();
        assert!(left > 0 && right > 0, "both sides must rise ({left} / {right})");
    }
}

/// Brush curve presets, evaluated in normalized radius coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Falloff { #[default] Smooth, Linear, Sharp, Constant }
impl Falloff {
    pub fn weight(self, d: f32, r: f32) -> f32 {
        if r <= 0.0 || d >= r { return 0.0; }
        let t = 1.0-d/r;
        match self { Self::Smooth => falloff(d,r), Self::Linear => t, Self::Sharp => t*t, Self::Constant => 1.0 }
    }
}

impl Mesh {
    /// Conforming local refinement: split long edges under the brush, then
    /// insert the same midpoint in every incident face (no cracks/T-junctions).
    pub fn sculpt_refine(&mut self, centers: &[Vec3], radius: f32, detail: f32) {
        if self.verts.len() > 100_000 || detail <= 0.0 || radius <= 0.0 || centers.is_empty() {
            return;
        }
        let detail2 = detail * detail;
        let r2 = radius * radius;
        let mut splits: FastHashMap<(u32, u32), u32> = fast_map_with_capacity(64);
        self.ensure_mask();
        let verts = &mut self.verts;
        let mask = &mut self.sculpt_mask;
        for f in &self.faces {
            let len = f.len();
            if len == 0 {
                continue;
            }
            for k in 0..len {
                let a = f[k];
                let b = f[if k + 1 < len { k + 1 } else { 0 }];
                let p = verts[a as usize];
                let q = verts[b as usize];
                if p.distance_squared(q) <= detail2 {
                    continue;
                }
                let mid = (p + q) * 0.5;
                if !centers.iter().any(|c| mid.distance_squared(*c) < r2) {
                    continue;
                }
                let key = ekey(a, b);
                splits.entry(key).or_insert_with(|| {
                    let i = verts.len() as u32;
                    verts.push(mid);
                    let ma = mask.get(a as usize).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                    let mb = mask.get(b as usize).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                    mask.push((ma + mb) * 0.5);
                    i
                });
            }
        }
        if splits.is_empty() {
            return;
        }
        let old_faces = std::mem::take(&mut self.faces);
        let mut faces = Vec::with_capacity(old_faces.len() + splits.len() * 4);
        let mut ring = Vec::with_capacity(16);
        for face in old_faces {
            let len = face.len();
            let mut changed = false;
            for k in 0..len {
                let a = face[k];
                let b = face[if k + 1 < len { k + 1 } else { 0 }];
                if splits.contains_key(&ekey(a, b)) {
                    changed = true;
                    break;
                }
            }
            if !changed {
                faces.push(face);
                continue;
            }
            ring.clear();
            for k in 0..len {
                let a = face[k];
                let b = face[if k + 1 < len { k + 1 } else { 0 }];
                ring.push(a);
                if let Some(&mid) = splits.get(&ekey(a, b)) {
                    ring.push(mid);
                }
            }
            let rn = ring.len();
            let mut c_sum = Vec3::ZERO;
            let mut m_sum = 0.0f32;
            for &i in &ring {
                c_sum += self.verts[i as usize];
                m_sum += self.mask_at(i as usize);
            }
            let inv = 1.0 / rn as f32;
            let id = self.verts.len() as u32;
            self.verts.push(c_sum * inv);
            self.sculpt_mask.push(m_sum * inv);
            for k in 0..rn {
                let next = if k + 1 < rn { k + 1 } else { 0 };
                faces.push(vec![ring[k], ring[next], id]);
            }
        }
        self.faces = faces;
        self.uvs.clear();
    }
}

#[cfg(test)]
mod advanced_tests {
    use super::*;
    use crate::primitives;
    fn stamp(center: Vec3) -> Dab {
        Dab { center, normal: Vec3::Z, radius: 0.8, strength: 0.5, delta: Vec3::X*0.3, invert: false }
    }
    #[test]
    fn symmetry_all_axes_and_center_not_doubled() {
        let mut mesh = primitives::grid(16,4.0);
        mesh.sculpt_dab_axes(Brush::Draw,&stamp(Vec3::new(0.5,0.5,0.0)),[true,true,false],Falloff::Smooth);
        for v in &mesh.verts {
            let other = mesh.verts.iter().find(|p| (p.x+v.x).abs()<1e-5 && (p.y+v.y).abs()<1e-5).unwrap();
            assert!((other.z-v.z).abs()<1e-5);
        }
        let mut a = primitives::grid(8,2.0); let mut b = a.clone();
        a.sculpt_dab_axes(Brush::Draw,&stamp(Vec3::ZERO),[true,true,true],Falloff::Smooth);
        b.sculpt_dab_axes(Brush::Draw,&stamp(Vec3::ZERO),[false;3],Falloff::Smooth);
        assert_eq!(a,b);
    }
    #[test]
    fn brushes_respect_mask_and_falloff() {
        for brush in Brush::ALL {
            let mut mesh = primitives::grid(8,2.0);
            let before = mesh.verts.clone();
            mesh.sculpt_mask = vec![1.0;mesh.verts.len()];
            mesh.sculpt_dab_axes(brush,&stamp(Vec3::ZERO),[false;3],Falloff::Sharp);
            assert_eq!(before,mesh.verts,"{brush:?}");
        }
        for curve in [Falloff::Smooth,Falloff::Sharp,Falloff::Linear,Falloff::Constant] {
            assert_eq!(curve.weight(0.0,1.0),1.0); assert_eq!(curve.weight(1.0,1.0),0.0);
        }
    }
    #[test]
    fn refinement_is_local_conforming_and_preserves_mask() {
        let mut mesh = primitives::grid(8,4.0);
        mesh.sculpt_mask = vec![0.7;mesh.verts.len()];
        let original = mesh.clone();
        mesh.sculpt_refine(&[Vec3::ZERO],0.7,0.2);
        assert!(mesh.verts.len()>original.verts.len());
        assert!(mesh.faces.iter().any(|f| original.faces.contains(f)));
        assert!(mesh.sculpt_mask.iter().all(|m| (*m-0.7).abs()<1e-5));
        // Every midpoint on an original edge must occur in both incident faces.
        let edges = mesh.edges();
        for [a,b] in edges {
            let mid = (mesh.verts[a as usize]+mesh.verts[b as usize])*0.5;
            assert!(!mesh.verts.iter().any(|p| p.distance(mid)<1e-5));
        }
    }
    #[test]
    fn smooth_and_inflate_only_touch_brush_region() {
        let mut sphere = primitives::uv_sphere(24, 16, 1.0);
        let before = sphere.verts.clone();
        let d = Dab {
            center: Vec3::new(0.0, 0.0, 1.0),
            normal: Vec3::Z,
            radius: 0.45,
            strength: 0.6,
            delta: Vec3::ZERO,
            invert: false,
        };
        sphere.sculpt_dab(Brush::Inflate, &d, false);
        for (a, b) in sphere.verts.iter().zip(&before) {
            if b.distance(d.center) >= d.radius {
                assert_eq!(a, b, "vertex outside radius moved on Inflate");
            }
        }
        assert!(sphere.verts[0].z > before[0].z + 0.05);

        let before2 = sphere.verts.clone();
        sphere.sculpt_dab(Brush::Smooth, &d, false);
        for (a, b) in sphere.verts.iter().zip(&before2) {
            if b.distance(d.center) >= d.radius {
                assert_eq!(a, b, "vertex outside radius moved on Smooth");
            }
        }
        assert!(sphere.verts[0].z < before2[0].z);
    }
}
