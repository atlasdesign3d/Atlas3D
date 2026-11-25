//! Procedural camera shake: handheld wobble, walking bob, earthquakes and
//! blasts. It never touches the stored keys or the object's transform: the
//! scene adds it when it builds world matrices for the current frame (see
//! `Scene::world_matrix`), so the viewport, renders and exports all see the
//! same motion, and it is identical every time the same frame is shown.
//!
//! Intensity and speed are plain properties (`shake.intensity`,
//! `shake.speed`), so they can be keyframed like any other value.

use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

/// The kind of motion. Each style has its own amplitudes and rhythm; the
/// intensity and speed sliders scale them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ShakeStyle {
    /// Slow, small drift of a camera held in the hands.
    #[default]
    Handheld,
    /// Head bob and side sway of someone walking with the camera.
    Walking,
    /// Strong, fast, never-ending rumble.
    Earthquake,
    /// A violent jolt at the blast frame that dies out in about two seconds.
    Explosion,
}

impl ShakeStyle {
    pub const ALL: [ShakeStyle; 4] = [ShakeStyle::Handheld, ShakeStyle::Walking, ShakeStyle::Earthquake, ShakeStyle::Explosion];

    pub fn name(self) -> &'static str {
        match self {
            ShakeStyle::Handheld => "Handheld",
            ShakeStyle::Walking => "Walking",
            ShakeStyle::Earthquake => "Earthquake",
            ShakeStyle::Explosion => "Explosion",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            ShakeStyle::Handheld => "Soft drift, like a camera held in the hands",
            ShakeStyle::Walking => "Steps: the view bobs up and down and sways",
            ShakeStyle::Earthquake => "Strong rumble that never stops",
            ShakeStyle::Explosion => "A big jolt at the blast frame that fades out",
        }
    }

    /// Translation amplitude (metres, camera right/up/back), rotation
    /// amplitude (degrees, pitch/yaw/roll), base frequency (Hz), octaves.
    fn params(self) -> (Vec3, Vec3, f32, u32) {
        match self {
            ShakeStyle::Handheld => (Vec3::new(0.012, 0.012, 0.006), Vec3::new(0.7, 0.7, 0.35), 0.55, 2),
            ShakeStyle::Walking => (Vec3::new(0.004, 0.004, 0.002), Vec3::new(0.25, 0.25, 0.15), 0.5, 2),
            ShakeStyle::Earthquake => (Vec3::new(0.05, 0.05, 0.025), Vec3::new(1.1, 1.1, 1.8), 4.5, 3),
            ShakeStyle::Explosion => (Vec3::new(0.16, 0.16, 0.08), Vec3::new(3.5, 3.5, 4.5), 8.0, 3),
        }
    }
}

fn one() -> f32 {
    1.0
}

/// Shake settings stored on an object. `intensity == 0` means off.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shake {
    #[serde(default)]
    pub style: ShakeStyle,
    /// 0 = off, 1 = the style's normal strength (up to 3).
    #[serde(default)]
    pub intensity: f32,
    /// Time multiplier: 1 = the style's normal rhythm.
    #[serde(default = "one")]
    pub speed: f32,
    /// Change it to get a different (but still repeatable) motion.
    #[serde(default)]
    pub seed: u32,
    /// Explosion only: the frame of the blast.
    #[serde(default = "one")]
    pub start: f32,
}

impl Default for Shake {
    fn default() -> Self {
        Self { style: ShakeStyle::Handheld, intensity: 0.0, speed: 1.0, seed: 0, start: 1.0 }
    }
}

impl Shake {
    pub fn preset(style: ShakeStyle, frame: f32) -> Self {
        Self { style, intensity: 1.0, speed: 1.0, seed: 0, start: frame }
    }

    pub fn is_on(&self) -> bool {
        self.intensity.abs() > 1e-4
    }

    /// Offset at `frame`, in the object's own axes: (translation in metres,
    /// rotation). `salt` decorrelates objects that share a seed.
    pub fn offset(&self, frame: f32, fps: f32, salt: u64) -> (Vec3, Quat) {
        if !self.is_on() || !frame.is_finite() {
            return (Vec3::ZERO, Quat::IDENTITY);
        }
        let fps = fps.max(1.0);
        let seed = self.seed ^ (salt as u32).wrapping_mul(0x9E37_79B9) ^ ((salt >> 32) as u32);
        let (pos_amp, rot_amp, freq, oct) = self.style.params();
        let speed = self.speed.clamp(0.0, 20.0);
        let k = self.intensity.clamp(-10.0, 10.0);
        let (mut env, mut x) = (1.0, frame / fps * speed * freq);
        if self.style == ShakeStyle::Explosion {
            let dt = (frame - self.start) / fps;
            if dt < 0.0 {
                return (Vec3::ZERO, Quat::IDENTITY);
            }
            // Sharp attack (a frame or two), then an exponential decay.
            env = (dt * 40.0).min(1.0) * (-dt * 2.5 * speed.max(0.1)).exp();
            x = dt * speed * freq;
        }
        let n = |ch: u32| fbm(seed, ch, x, oct);
        let mut pos = Vec3::new(n(0), n(1), n(2)) * pos_amp;
        let mut rot = Vec3::new(n(3), n(4), n(5)) * rot_amp;
        if self.style == ShakeStyle::Walking {
            // About two steps per second: the head rises between steps and
            // sways toward the foot carrying the weight.
            let ph = frame / fps * speed * 1.9 * std::f32::consts::PI;
            let (side, bob) = (ph.sin(), ph.cos().abs());
            pos += Vec3::new(side * 0.035, (bob - 0.5) * -0.06, 0.0);
            rot += Vec3::new((bob - 0.5) * 1.4, side * 0.5, -side * 1.6);
        }
        pos *= k * env;
        rot *= k * env;
        let r = rot * (std::f32::consts::PI / 180.0);
        (pos, Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z))
    }
}

/// Integer hash to [-1, 1].
fn hash(seed: u32, ch: u32, i: i32) -> f32 {
    let mut h = seed ^ ch.wrapping_mul(0x85EB_CA6B) ^ (i as u32).wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    (h as f32 / u32::MAX as f32) * 2.0 - 1.0
}

/// Smooth 1D value noise in [-1, 1] (C1-continuous: no sudden jumps).
pub fn noise1(seed: u32, ch: u32, x: f32) -> f32 {
    let i = x.floor();
    let f = x - i;
    let i = i as i32;
    let (a, b) = (hash(seed, ch, i), hash(seed, ch, i.wrapping_add(1)));
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    a + (b - a) * u
}

/// A few octaves of `noise1`, normalized back to [-1, 1].
fn fbm(seed: u32, ch: u32, x: f32, octaves: u32) -> f32 {
    let (mut sum, mut amp, mut norm, mut fx) = (0.0, 1.0, 0.0, x);
    for o in 0..octaves.max(1) {
        sum += noise1(seed.wrapping_add(o.wrapping_mul(7919)), ch, fx) * amp;
        norm += amp;
        amp *= 0.5;
        fx *= 2.03;
    }
    sum / norm
}

/// Animatable property paths of the shake.
pub const KEY_SHAKE_INTENSITY: &str = "shake.intensity";
pub const KEY_SHAKE_SPEED: &str = "shake.speed";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_frame_same_shake() {
        for style in ShakeStyle::ALL {
            let s = Shake::preset(style, 1.0);
            for f in [1.0, 7.5, 33.0, 240.0] {
                let a = s.offset(f, 24.0, 42);
                let b = s.offset(f, 24.0, 42);
                assert_eq!(a, b, "{style:?} at {f}");
            }
        }
    }

    #[test]
    fn off_means_nothing() {
        let s = Shake::default();
        assert_eq!(s.offset(12.0, 24.0, 1), (Vec3::ZERO, Quat::IDENTITY));
    }

    #[test]
    fn seed_and_object_change_the_motion() {
        let s = Shake::preset(ShakeStyle::Handheld, 1.0);
        let t = Shake { seed: 5, ..s };
        assert_ne!(s.offset(30.0, 24.0, 1).0, t.offset(30.0, 24.0, 1).0);
        assert_ne!(s.offset(30.0, 24.0, 1).0, s.offset(30.0, 24.0, 2).0);
    }

    #[test]
    fn shake_is_smooth_and_bounded() {
        for style in ShakeStyle::ALL {
            let s = Shake::preset(style, 10.0);
            let mut prev = s.offset(0.0, 24.0, 3).0;
            for i in 1..2000 {
                let f = i as f32 * 0.1;
                let (p, q) = s.offset(f, 24.0, 3);
                assert!(p.length() < 0.6, "{style:?} too far: {p}");
                assert!(q.angle_between(Quat::IDENTITY).to_degrees() < 15.0, "{style:?} turns too much");
                // A tenth of a frame never jumps more than a few centimetres.
                assert!((p - prev).length() < 0.05, "{style:?} jumps at {f}");
                prev = p;
            }
        }
    }

    #[test]
    fn intensity_scales_and_explosion_waits_then_fades() {
        let s = Shake::preset(ShakeStyle::Earthquake, 1.0);
        let h = Shake { intensity: 0.5, ..s };
        let (a, b) = (s.offset(20.0, 24.0, 0).0, h.offset(20.0, 24.0, 0).0);
        assert!((a * 0.5 - b).length() < 1e-5);

        let e = Shake::preset(ShakeStyle::Explosion, 50.0);
        assert_eq!(e.offset(49.0, 24.0, 0).0, Vec3::ZERO, "nothing before the blast");
        let peak = (50..56).map(|f| e.offset(f as f32, 24.0, 0).0.length()).fold(0.0, f32::max);
        let late = (150..160).map(|f| e.offset(f as f32, 24.0, 0).0.length()).fold(0.0, f32::max);
        assert!(peak > 0.02 && late < peak * 0.05, "peak {peak} late {late}");
    }

    #[test]
    fn noise_stays_in_range() {
        for i in 0..5000 {
            let v = noise1(9, 2, i as f32 * 0.037 - 50.0);
            assert!((-1.0..=1.0).contains(&v));
        }
    }
}
