//! Keyframe animation: one F-Curve per animated property.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Interp {
    Constant,
    Linear,
    /// Smooth curve with automatic, overshoot-free handles (Blender default).
    #[default]
    Bezier,
    EaseIn,
    EaseOut,
    Bounce,
    Elastic,
}

impl Interp {
    pub const ALL: [Interp; 7] = [
        Interp::Constant,
        Interp::Linear,
        Interp::Bezier,
        Interp::EaseIn,
        Interp::EaseOut,
        Interp::Bounce,
        Interp::Elastic,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Interp::Constant => "Constant",
            Interp::Linear => "Linear",
            Interp::Bezier => "Bezier",
            Interp::EaseIn => "Ease In",
            Interp::EaseOut => "Ease Out",
            Interp::Bounce => "Bounce",
            Interp::Elastic => "Elastic",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub frame: f32,
    pub value: f32,
    #[serde(default)]
    pub interp: Interp,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FCurve {
    /// Sorted by frame.
    pub keys: Vec<Key>,
}

impl FCurve {
    pub fn insert(&mut self, frame: f32, value: f32, interp: Interp) {
        match self.keys.iter_mut().find(|k| (k.frame - frame).abs() < 0.5) {
            Some(k) => {
                k.value = value;
                k.interp = interp;
            }
            None => {
                self.keys.push(Key { frame, value, interp });
                self.keys.sort_by(|a, b| a.frame.total_cmp(&b.frame));
            }
        }
    }

    pub fn remove_at(&mut self, frame: f32) -> bool {
        let n = self.keys.len();
        self.keys.retain(|k| (k.frame - frame).abs() >= 0.5);
        n != self.keys.len()
    }

    pub fn eval(&self, f: f32) -> Option<f32> {
        let ks = &self.keys;
        let first = ks.first()?;
        if f <= first.frame || ks.len() == 1 {
            return Some(first.value);
        }
        let last = ks.last().unwrap();
        if f >= last.frame {
            return Some(last.value);
        }
        let i = ks.partition_point(|k| k.frame <= f) - 1;
        let (a, b) = (ks[i], ks[i + 1]);
        let span = (b.frame - a.frame).max(1e-6);
        let t = ((f - a.frame) / span).clamp(0.0, 1.0);
        let lerp = |t: f32| a.value + (b.value - a.value) * t;
        Some(match a.interp {
            Interp::Constant => a.value,
            Interp::Linear => lerp(t),
            Interp::EaseIn => lerp(t * t * t),
            Interp::EaseOut => lerp(1.0 - (1.0 - t).powi(3)),
            Interp::Bounce => lerp(bounce(t)),
            Interp::Elastic => {
                let e = if t == 0.0 || t == 1.0 {
                    t
                } else {
                    2f32.powf(-10.0 * t) * ((t * 10.0 - 0.75) * std::f32::consts::TAU / 3.0).sin() + 1.0
                };
                lerp(e)
            }
            Interp::Bezier => {
                // Cubic Hermite with Catmull-Rom slopes; flat at extremes so
                // the curve does not overshoot (like Blender's Auto Clamped).
                let slope = |j: usize| -> f32 {
                    if j == 0 || j + 1 >= ks.len() {
                        return 0.0;
                    }
                    let (p, n) = (ks[j - 1], ks[j + 1]);
                    let c = ks[j].value;
                    if (c - p.value) * (n.value - c) <= 0.0 {
                        0.0
                    } else {
                        (n.value - p.value) / (n.frame - p.frame).max(1e-6)
                    }
                };
                let (m0, m1) = (slope(i) * span, slope(i + 1) * span);
                let (t2, t3) = (t * t, t * t * t);
                (2.0 * t3 - 3.0 * t2 + 1.0) * a.value
                    + (t3 - 2.0 * t2 + t) * m0
                    + (-2.0 * t3 + 3.0 * t2) * b.value
                    + (t3 - t2) * m1
            }
        })
    }
}

fn bounce(t: f32) -> f32 {
    let (n, d) = (7.5625, 2.75);
    if t < 1.0 / d {
        n * t * t
    } else if t < 2.0 / d {
        let t = t - 1.5 / d;
        n * t * t + 0.75
    } else if t < 2.5 / d {
        let t = t - 2.25 / d;
        n * t * t + 0.9375
    } else {
        let t = t - 2.625 / d;
        n * t * t + 0.984375
    }
}

/// Animated property path -> curve, e.g. `"location.0"`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Action {
    pub curves: BTreeMap<String, FCurve>,
}

impl Action {
    pub fn is_empty(&self) -> bool {
        self.curves.values().all(|c| c.keys.is_empty())
    }

    /// All distinct keyed frames (for the timeline diamonds).
    pub fn key_frames(&self) -> Vec<f32> {
        let mut v: Vec<f32> = self.curves.values().flat_map(|c| c.keys.iter().map(|k| k.frame)).collect();
        v.sort_by(f32::total_cmp);
        v.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        v
    }

    pub fn remove_frame(&mut self, frame: f32) -> bool {
        let mut any = false;
        for c in self.curves.values_mut() {
            any |= c.remove_at(frame);
        }
        self.curves.retain(|_, c| !c.keys.is_empty());
        any
    }

    /// Move every key at `from` to `to` (dragging a diamond in the timeline).
    pub fn move_frame(&mut self, from: f32, to: f32) {
        for c in self.curves.values_mut() {
            if let Some(k) = c.keys.iter().find(|k| (k.frame - from).abs() < 0.5).copied() {
                c.remove_at(from);
                c.insert(to, k.value, k.interp);
            }
        }
    }

    pub fn set_interp_all(&mut self, interp: Interp) {
        for c in self.curves.values_mut() {
            c.keys.iter_mut().for_each(|k| k.interp = interp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_and_hold() {
        let mut c = FCurve::default();
        c.insert(0.0, 0.0, Interp::Linear);
        c.insert(10.0, 10.0, Interp::Linear);
        assert_eq!(c.eval(5.0), Some(5.0));
        assert_eq!(c.eval(-3.0), Some(0.0));
        assert_eq!(c.eval(30.0), Some(10.0));
    }

    #[test]
    fn bezier_no_overshoot() {
        let mut c = FCurve::default();
        c.insert(0.0, 0.0, Interp::Bezier);
        c.insert(10.0, 1.0, Interp::Bezier);
        c.insert(20.0, 0.0, Interp::Bezier);
        for f in 0..=20 {
            let v = c.eval(f as f32).unwrap();
            assert!((-1e-4..=1.0 + 1e-4).contains(&v), "{v}");
        }
    }
}
