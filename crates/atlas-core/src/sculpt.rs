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
}

impl Brush {
    pub const ALL: [Brush; 6] = [Brush::Draw, Brush::Smooth, Brush::Grab, Brush::Inflate, Brush::Flatten, Brush::Mask];

    /// English name (also the translation key).
    pub fn name(self) -> &'static str {
        match self {
            Brush::Draw => "Draw",
            Brush::Smooth => "Smooth",
            Brush::Grab => "Grab",
            Brush::Inflate => "Inflate",
            Brush::Flatten => "Flatten",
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

    fn apply_dab(&mut self, brush: Brush, dab: &Dab) {
        if dab.radius <= 0.0 || dab.strength <= 0.0 || self.verts.is_empty() {
            return;
        }
        if brush == Brush::Mask {
            self.ensure_mask();
            for (i, v) in self.verts.iter().enumerate() {
                let w = falloff(v.distance(dab.center), dab.radius) * dab.strength;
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
            let w = falloff(v.distance(dab.center), dab.radius) * dab.strength * (1.0 - self.mask_at(i));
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
            Brush::Grab => {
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
