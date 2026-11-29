//! One-click animations and physics presets.
//!
//! Quick animations write ordinary keyframes relative to the object's
//! current pose, so they can be edited in the timeline and graph editor like
//! hand-made keys. Physics presets only set the body's material numbers.

use crate::anim::Interp;
use crate::physics::BodyKind;
use crate::scene::{Object, KEY_LOC, KEY_ROT, KEY_SCALE};
use glam::Vec3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickAnim {
    Bounce,
    Spin,
    Pulse,
    Float,
    Wobble,
    PopIn,
}

impl QuickAnim {
    pub const ALL: [QuickAnim; 6] =
        [QuickAnim::Bounce, QuickAnim::Spin, QuickAnim::Pulse, QuickAnim::Float, QuickAnim::Wobble, QuickAnim::PopIn];

    /// English name (also the translation key).
    pub fn name(self) -> &'static str {
        match self {
            QuickAnim::Bounce => "Quick Animation: Bounce",
            QuickAnim::Spin => "Quick Animation: Spin",
            QuickAnim::Pulse => "Quick Animation: Pulse",
            QuickAnim::Float => "Quick Animation: Float",
            QuickAnim::Wobble => "Quick Animation: Wobble",
            QuickAnim::PopIn => "Quick Animation: Pop In",
        }
    }

    /// Length in frames at the default speed.
    pub fn length(self) -> f32 {
        match self {
            QuickAnim::Bounce | QuickAnim::Float => 24.0,
            QuickAnim::Spin => 48.0,
            QuickAnim::Pulse | QuickAnim::Wobble => 24.0,
            QuickAnim::PopIn => 12.0,
        }
    }
}

/// Keys `anim` on `o` starting at `start`; the last key returns to the
/// starting pose (except Pop In, which ends at the normal size), so the
/// motion loops. Returns the last frame written.
pub fn apply(o: &mut Object, anim: QuickAnim, start: f32) -> f32 {
    let (loc, rot, scale) = (o.location, o.rotation, o.scale);
    let len = anim.length();
    let end = start + len;
    let at = |t: f32| start + len * t;
    // `set` assigns the pose, then keys the given channels.
    fn key(o: &mut Object, props: &[&str], frame: f32, i: Interp) {
        o.key_props(props, frame, i);
    }
    match anim {
        QuickAnim::Bounce => {
            for (t, dz, i) in [(0.0, 0.0, Interp::EaseOut), (0.5, 1.0, Interp::EaseIn), (1.0, 0.0, Interp::EaseOut)] {
                o.location = loc + Vec3::Z * dz;
                key(o, &KEY_LOC, at(t), i);
            }
            // Squash on landing.
            for (t, s) in [(0.0, Vec3::new(1.15, 1.15, 0.8)), (0.15, Vec3::ONE), (0.5, Vec3::ONE), (0.9, Vec3::ONE), (1.0, Vec3::new(1.15, 1.15, 0.8))] {
                o.scale = scale * s;
                key(o, &KEY_SCALE, at(t), Interp::Bezier);
            }
            o.scale = scale;
            key(o, &KEY_SCALE, end + 4.0, Interp::Bezier);
            o.location = loc;
        }
        QuickAnim::Spin => {
            for (t, a) in [(0.0, 0.0), (1.0, 360.0)] {
                o.rotation = rot + Vec3::Z * a;
                key(o, &KEY_ROT, at(t), Interp::Linear);
            }
            o.rotation = rot;
        }
        QuickAnim::Pulse => {
            for (t, k) in [(0.0, 1.0), (0.5, 1.2), (1.0, 1.0)] {
                o.scale = scale * k;
                key(o, &KEY_SCALE, at(t), Interp::Bezier);
            }
            o.scale = scale;
        }
        QuickAnim::Float => {
            for (t, dz) in [(0.0, 0.0), (0.5, 0.4), (1.0, 0.0)] {
                o.location = loc + Vec3::Z * dz;
                key(o, &KEY_LOC, at(t), Interp::Bezier);
            }
            o.location = loc;
        }
        QuickAnim::Wobble => {
            for (t, a) in [(0.0, 0.0), (0.25, 12.0), (0.75, -12.0), (1.0, 0.0)] {
                o.rotation = rot + Vec3::Y * a;
                key(o, &KEY_ROT, at(t), Interp::Bezier);
            }
            o.rotation = rot;
        }
        QuickAnim::PopIn => {
            for (t, k, i) in [(0.0, 0.0, Interp::Bezier), (0.7, 1.15, Interp::Bezier), (1.0, 1.0, Interp::Bezier)] {
                o.scale = scale * k;
                key(o, &KEY_SCALE, at(t), i);
            }
            o.scale = scale;
        }
    }
    end
}

/// Physics material presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicsPreset {
    BouncyBall,
    HeavyCrate,
    Ice,
    Rubber,
    Feather,
}

impl PhysicsPreset {
    pub const ALL: [PhysicsPreset; 5] =
        [PhysicsPreset::BouncyBall, PhysicsPreset::HeavyCrate, PhysicsPreset::Ice, PhysicsPreset::Rubber, PhysicsPreset::Feather];

    pub fn name(self) -> &'static str {
        match self {
            PhysicsPreset::BouncyBall => "Physics Preset: Bouncy Ball",
            PhysicsPreset::HeavyCrate => "Physics Preset: Heavy Crate",
            PhysicsPreset::Ice => "Physics Preset: Ice",
            PhysicsPreset::Rubber => "Physics Preset: Rubber",
            PhysicsPreset::Feather => "Physics Preset: Feather",
        }
    }

    /// (mass kg, bounciness, friction)
    pub fn values(self) -> (f32, f32, f32) {
        match self {
            PhysicsPreset::BouncyBall => (0.5, 0.85, 0.4),
            PhysicsPreset::HeavyCrate => (40.0, 0.05, 0.9),
            PhysicsPreset::Ice => (5.0, 0.1, 0.02),
            PhysicsPreset::Rubber => (2.0, 0.6, 1.5),
            PhysicsPreset::Feather => (0.1, 0.1, 0.6),
        }
    }

    /// Makes `o` an active body with this material.
    pub fn apply(self, o: &mut Object) {
        let (m, b, f) = self.values();
        o.physics = BodyKind::Active;
        o.mass = m;
        o.bounciness = b;
        o.friction = f;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{ObjKind, Scene};

    fn cube() -> Object {
        let mut o = Object::new(0, "C", ObjKind::Mesh(crate::mesh::MeshRef::new(crate::primitives::cube(1.0))));
        o.location = Vec3::new(1.0, 2.0, 3.0);
        o
    }

    #[test]
    fn every_quick_animation_keys_and_keeps_the_pose() {
        for a in QuickAnim::ALL {
            let mut o = cube();
            let end = apply(&mut o, a, 10.0);
            assert!(!o.action.is_empty(), "{a:?}");
            assert!(end > 10.0);
            assert_eq!(o.location, Vec3::new(1.0, 2.0, 3.0), "{a:?} left the pose changed");
            assert_eq!(o.scale, Vec3::ONE);
            let first = o.action.key_frames().first().copied().unwrap();
            assert!((first - 10.0).abs() < 1e-4, "{a:?} must start at the current frame");
        }
    }

    #[test]
    fn bounce_goes_up_and_comes_back() {
        let mut o = cube();
        apply(&mut o, QuickAnim::Bounce, 1.0);
        let z = &o.action.curves["location.2"];
        assert!(z.eval(13.0).unwrap() > 3.9);
        assert!((z.eval(25.0).unwrap() - 3.0).abs() < 1e-4);
    }

    #[test]
    fn spin_turns_a_full_circle_in_a_scene() {
        let mut s = Scene::default();
        let id = s.add(cube());
        apply(s.get_mut(id).unwrap(), QuickAnim::Spin, 1.0);
        s.apply_animation(25.0);
        let r = s.get(id).unwrap().rotation.z;
        assert!((r - 180.0).abs() < 1.0, "{r}");
    }

    #[test]
    fn physics_presets_make_active_bodies() {
        for p in PhysicsPreset::ALL {
            let mut o = cube();
            p.apply(&mut o);
            assert_eq!(o.physics, BodyKind::Active);
            let (m, b, f) = p.values();
            assert_eq!((o.mass, o.bounciness, o.friction), (m, b, f));
        }
        assert!(PhysicsPreset::BouncyBall.values().1 > PhysicsPreset::HeavyCrate.values().1);
        assert!(PhysicsPreset::Ice.values().2 < PhysicsPreset::Rubber.values().2);
    }
}
