//! Force fields: wind, vortex, turbulence and attractor.
//!
//! A field lives on an Empty (its position and Z axis place and aim it).
//! Fields push rigid bodies, soft bodies, fluid particles and effect
//! particles alike, as an acceleration (metres per second squared), so
//! heavy and light things move the same way, like gravity does.

use crate::scene::{ObjKind, Scene};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FieldKind {
    /// Constant push along the field's Z axis.
    #[default]
    Wind,
    /// Swirl around the field's Z axis (with a little pull inward).
    Vortex,
    /// Smooth random gusts that change with time.
    Turbulence,
    /// Pulls toward the field (negative strength pushes away).
    Attractor,
}

impl FieldKind {
    pub const ALL: [FieldKind; 4] = [FieldKind::Wind, FieldKind::Vortex, FieldKind::Turbulence, FieldKind::Attractor];

    /// English name (also the translation key).
    pub fn name(self) -> &'static str {
        match self {
            FieldKind::Wind => "Wind",
            FieldKind::Vortex => "Vortex",
            FieldKind::Turbulence => "Turbulence",
            FieldKind::Attractor => "Attractor",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ForceField {
    pub kind: FieldKind,
    /// Acceleration in m/s² (negative reverses it).
    pub strength: f32,
    /// Reach in metres; 0 = unlimited. The push fades out toward the edge.
    pub radius: f32,
    /// Size of the gusts of a turbulence field, in metres.
    pub scale: f32,
    pub enabled: bool,
}

impl ForceField {
    pub fn new(kind: FieldKind) -> Self {
        let (strength, radius) = match kind {
            FieldKind::Wind => (8.0, 0.0),
            FieldKind::Vortex => (10.0, 6.0),
            FieldKind::Turbulence => (12.0, 0.0),
            FieldKind::Attractor => (20.0, 8.0),
        };
        Self { kind, strength, radius, scale: 1.5, enabled: true }
    }
}

/// A field placed in the world.
#[derive(Clone, Debug)]
pub struct FieldSrc {
    pub pos: Vec3,
    /// Unit Z axis of the field.
    pub axis: Vec3,
    pub field: ForceField,
}

/// Every enabled, visible field of the scene as it is posed right now.
pub fn sources(scene: &Scene) -> Vec<FieldSrc> {
    scene
        .objects
        .iter()
        .filter(|o| o.visible && matches!(o.kind, ObjKind::Empty))
        .filter_map(|o| {
            let f = o.sim.field.as_ref().filter(|f| f.enabled)?;
            let w: Mat4 = scene.world_matrix(o.id);
            Some(FieldSrc { pos: w.w_axis.truncate(), axis: w.z_axis.truncate().normalize_or(Vec3::Z), field: f.clone() })
        })
        .collect()
}

/// Total acceleration at `p`, `t` seconds into the animation.
#[inline]
pub fn accel(fields: &[FieldSrc], p: Vec3, t: f32) -> Vec3 {
    let mut sum = Vec3::ZERO;
    for f in fields {
        sum += f.accel(p, t);
    }
    sum
}

#[inline]
fn hash3(x: i32, y: i32, z: i32, salt: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6b343) ^ (y as u32).wrapping_mul(0xd8163841) ^ (z as u32).wrapping_mul(0xcb1ab31f) ^ salt.wrapping_mul(0x9e3779b9);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a2d39);
    h ^= h >> 15;
    (h & 0xffff) as f32 * (1.0 / 32767.5) - 1.0
}

/// Smooth value noise in [-1, 1].
#[inline]
fn noise(p: Vec3, salt: u32) -> f32 {
    let f = p.floor();
    let t = p - f;
    let s = t * t * (Vec3::splat(3.0) - 2.0 * t);
    let (x, y, z) = (f.x as i32, f.y as i32, f.z as i32);
    let c = |dx: i32, dy: i32, dz: i32| hash3(x + dx, y + dy, z + dz, salt);
    let l = |a: f32, b: f32, k: f32| a + (b - a) * k;
    let x00 = l(c(0, 0, 0), c(1, 0, 0), s.x);
    let x10 = l(c(0, 1, 0), c(1, 1, 0), s.x);
    let x01 = l(c(0, 0, 1), c(1, 0, 1), s.x);
    let x11 = l(c(0, 1, 1), c(1, 1, 1), s.x);
    l(l(x00, x10, s.y), l(x01, x11, s.y), s.z)
}

impl FieldSrc {
    #[inline]
    pub fn accel(&self, p: Vec3, t: f32) -> Vec3 {
        let f = &self.field;
        let d = p - self.pos;
        let mut d2 = -1.0f32;
        let mut dist = -1.0f32;
        // Fade to nothing at the edge of the reach (avoid sqrt when radius == 0).
        let fade = if f.radius > 0.0 {
            d2 = d.length_squared();
            if d2 >= f.radius * f.radius {
                return Vec3::ZERO;
            }
            dist = d2.sqrt();
            let k = 1.0 - dist / f.radius;
            k * k * (3.0 - 2.0 * k)
        } else {
            1.0
        };
        match f.kind {
            FieldKind::Wind => self.axis * (f.strength * fade),
            FieldKind::Vortex => {
                let along = self.axis * d.dot(self.axis);
                let radial = d - along;
                let rl2 = radial.length_squared();
                if rl2 < 1e-8 {
                    return Vec3::ZERO;
                }
                let rn = radial * rl2.sqrt().recip();
                let tangent = self.axis.cross(rn);
                (tangent - rn * 0.25) * (f.strength * fade)
            }
            FieldKind::Turbulence => {
                let q = p * (1.0 / f.scale.max(0.05)) + Vec3::splat(t * 0.7);
                Vec3::new(noise(q, 1), noise(q + Vec3::splat(31.4), 2), noise(q + Vec3::splat(77.7), 3)) * (f.strength * fade)
            }
            FieldKind::Attractor => {
                if d2 < 0.0 {
                    d2 = d.length_squared();
                }
                if d2 < 1e-6 {
                    return Vec3::ZERO;
                }
                if dist < 0.0 {
                    dist = d2.sqrt();
                }
                let falloff = if f.radius > 0.0 { 1.0 } else { 1.0 / (1.0 + d2) };
                d * (-f.strength * fade * falloff / dist)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(kind: FieldKind) -> FieldSrc {
        FieldSrc { pos: Vec3::ZERO, axis: Vec3::Z, field: ForceField::new(kind) }
    }

    #[test]
    fn wind_pushes_along_its_axis() {
        let a = src(FieldKind::Wind).accel(Vec3::new(1.0, 2.0, 3.0), 0.0);
        assert!(a.z > 7.9 && a.x == 0.0 && a.y == 0.0);
    }

    #[test]
    fn reach_limits_the_field() {
        let mut f = src(FieldKind::Wind);
        f.field.radius = 2.0;
        assert_eq!(f.accel(Vec3::new(3.0, 0.0, 0.0), 0.0), Vec3::ZERO);
        assert!(f.accel(Vec3::new(0.5, 0.0, 0.0), 0.0).length() > 1.0);
    }

    #[test]
    fn vortex_swirls_around_z() {
        let a = src(FieldKind::Vortex).accel(Vec3::new(2.0, 0.0, 0.0), 0.0);
        assert!(a.y > 1.0, "counter-clockwise swirl at +X: {a}");
        assert!(a.x < 0.0, "pulls inward a little: {a}");
    }

    #[test]
    fn attractor_pulls_and_negative_repels() {
        let p = Vec3::new(3.0, 0.0, 0.0);
        assert!(src(FieldKind::Attractor).accel(p, 0.0).x < 0.0);
        let mut f = src(FieldKind::Attractor);
        f.field.strength = -20.0;
        assert!(f.accel(p, 0.0).x > 0.0);
    }

    #[test]
    fn turbulence_is_deterministic_and_changes_in_time() {
        let f = src(FieldKind::Turbulence);
        let p = Vec3::new(0.3, 1.1, 0.7);
        assert_eq!(f.accel(p, 1.0), f.accel(p, 1.0));
        assert_ne!(f.accel(p, 1.0), f.accel(p, 2.0));
        assert!(f.accel(p, 1.0).length() < 12.0 * 1.8);
    }
}
