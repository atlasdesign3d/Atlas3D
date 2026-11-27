//! Sculpt mode brushes. Everything runs in mesh-local space; the app
//! converts the stroke (raycast hit, brush radius, grab motion) from world
//! space before calling [`Mesh::sculpt_dab`].

use crate::mesh::Mesh;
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
        let nb = crate::mesh_tools::neighbors(self);
        for _ in 0..passes.max(1) {
            let old = self.sculpt_mask.clone();
            for (i, m) in self.sculpt_mask.iter_mut().enumerate() {
                let Some(n) = nb.get(&(i as u32)).filter(|n| !n.is_empty()) else { continue };
                let sum: f32 = old[i] + n.iter().map(|&j| old[j as usize]).sum::<f32>();
                *m = (sum / (n.len() + 1) as f32).clamp(0.0, 1.0);
            }
        }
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
        let mut centers = Vec::new();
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
        if brush == Brush::Mask {
            self.ensure_mask();
            for (i, v) in self.verts.iter().enumerate() {
                let v = base.map_or(v, |b| &b[i]);
                let w = curve.weight(v.distance(dab.center), dab.radius) * dab.strength;
                if w > 0.0 {
                    let m = &mut self.sculpt_mask[i];
                    *m = (*m + if dab.invert { -w } else { w }).clamp(0.0, 1.0);
                }
            }
            return;
        }
        // Verts under the brush and their weight (falloff x strength x unmasked).
        let mut hits: Vec<(usize, f32)> = Vec::new();
        for (i, v) in self.verts.iter().enumerate() {
            let v = base.map_or(v, |b| &b[i]);
            let w = curve.weight(v.distance(dab.center), dab.radius) * dab.strength * (1.0 - self.mask_at(i));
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
                for (i, w) in hits {
                    self.verts[i] += n * (dab.radius * w * s);
                }
            }
            Brush::Inflate => {
                let vn = self.vertex_normals();
                for (i, w) in hits {
                    self.verts[i] += vn[i] * (dab.radius * w * s);
                }
            }
            Brush::Grab | Brush::SnakeHook => {
                for (i, w) in hits {
                    self.verts[i] += dab.delta * w * s;
                }
            }
            Brush::Flatten => {
                for (i, w) in hits {
                    let d = (self.verts[i] - dab.center).dot(n);
                    self.verts[i] -= n * (d * w.clamp(0.0, 1.0) * s);
                }
            }
            Brush::Smooth => {
                let mut nb: Vec<Vec<u32>> = vec![Vec::new(); self.verts.len()];
                for [a, b] in self.edges() {
                    nb[a as usize].push(b);
                    nb[b as usize].push(a);
                }
                let prev = self.verts.clone();
                for (i, w) in hits {
                    if nb[i].is_empty() {
                        continue;
                    }
                    let avg = nb[i].iter().map(|&j| prev[j as usize]).sum::<Vec3>() / nb[i].len() as f32;
                    let k = w.clamp(0.0, 1.0) * s;
                    // Invert sharpens (pushes away from the average).
                    self.verts[i] = prev[i].lerp(avg, k);
                }
            }
            Brush::ClayStrips | Brush::Layer | Brush::Scrape | Brush::Stamp => {
                let tangent = n.any_orthonormal_vector();
                let bitangent = n.cross(tangent);
                for (i,w) in hits {
                    let rel = self.verts[i]-dab.center;
                    let height = rel.dot(n);
                    let target = match brush {
                        Brush::Scrape => 0.0,
                        Brush::Layer => dab.radius * 0.1 * s,
                        Brush::ClayStrips => dab.radius * 0.15 * s,
                        _ => dab.radius * 0.2 * s,
                    };
                    let alpha = if brush == Brush::Stamp {
                        // Built-in ridged alpha, projected in the hit tangent plane.
                        ((rel.dot(tangent)/dab.radius*12.0).cos() * (rel.dot(bitangent)/dab.radius*12.0).cos()).max(0.0)
                    } else { 1.0 };
                    if brush != Brush::Scrape || height*s > 0.0 {
                        self.verts[i] += n * ((target-height)*w.clamp(0.0,1.0)*alpha);
                    }
                }
            }
            Brush::Pinch | Brush::Crease => {
                for (i,w) in hits {
                    let rel = dab.center-self.verts[i];
                    self.verts[i] += (rel-n*rel.dot(n))*w*s*0.5;
                    if brush == Brush::Crease { self.verts[i] -= n*dab.radius*w*s*0.2; }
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
        if self.verts.len() > 100_000 || detail <= 0.0 { return; }
        let mut splits = std::collections::HashMap::new();
        self.ensure_mask();
        for [a,b] in self.edges() {
            let p = self.verts[a as usize]; let q = self.verts[b as usize];
            if p.distance(q) <= detail || !centers.iter().any(|c| ((p+q)*0.5).distance(*c) < radius) { continue; }
            let i = self.verts.len() as u32;
            self.verts.push((p+q)*0.5);
            self.sculpt_mask.push((self.mask_at(a as usize)+self.mask_at(b as usize))*0.5);
            splits.insert(crate::mesh::ekey(a,b),i);
        }
        if splits.is_empty() { return; }
        let mut faces = Vec::new();
        for face in &self.faces {
            let mut ring = Vec::new(); let mut changed = false;
            for k in 0..face.len() {
                let a = face[k]; let b = face[(k+1)%face.len()]; ring.push(a);
                if let Some(&mid) = splits.get(&crate::mesh::ekey(a,b)) { ring.push(mid); changed = true; }
            }
            if changed {
                let center = ring.iter().map(|&i| self.verts[i as usize]).sum::<Vec3>()/ring.len() as f32;
                let id = self.verts.len() as u32; self.verts.push(center);
                self.sculpt_mask.push(ring.iter().map(|&i| self.mask_at(i as usize)).sum::<f32>()/ring.len() as f32);
                for k in 0..ring.len() { faces.push(vec![ring[k],ring[(k+1)%ring.len()],id]); }
            } else { faces.push(ring); }
        }
        self.faces = faces; self.uvs.clear();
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
}
