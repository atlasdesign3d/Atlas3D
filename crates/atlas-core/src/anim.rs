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
    /// Hand-edited Bezier handles. `None` = automatic (smooth, no overshoot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handles: Option<Handles>,
}

/// Bezier handles of a key, as offsets `[frames, value]` from the key.
/// `left` points back in time (`left[0] <= 0`), `right` forward.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Handles {
    pub left: [f32; 2],
    pub right: [f32; 2],
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FCurve {
    /// Sorted by frame.
    pub keys: Vec<Key>,
}

impl FCurve {
    pub fn insert(&mut self, frame: f32, value: f32, interp: Interp) {
        if frame.is_finite() {
            let len = self.keys.len();
            if len == 0 {
                self.keys.push(Key { frame, value, interp, handles: None });
                return;
            }
            let last_frame = self.keys[len - 1].frame;
            if frame >= last_frame + 0.5 {
                self.keys.push(Key { frame, value, interp, handles: None });
                return;
            }
            if (last_frame - frame).abs() < 0.5 && (len < 2 || (self.keys[len - 2].frame - frame).abs() >= 0.5) {
                let last = &mut self.keys[len - 1];
                last.value = value;
                last.interp = interp;
                return;
            }
            let i = self.keys.partition_point(|k| k.frame <= frame - 0.5);
            if let Some(k) = self.keys.get_mut(i) {
                if (k.frame - frame).abs() < 0.5 {
                    k.value = value;
                    k.interp = interp;
                    return;
                }
            }
            let pos = self.keys.partition_point(|k| k.frame.total_cmp(&frame) != std::cmp::Ordering::Greater);
            self.keys.insert(pos, Key { frame, value, interp, handles: None });
            return;
        }
        match self.keys.iter_mut().find(|k| (k.frame - frame).abs() < 0.5) {
            Some(k) => {
                k.value = value;
                k.interp = interp;
            }
            None => {
                self.keys.push(Key { frame, value, interp, handles: None });
                self.keys.sort_by(|a, b| a.frame.total_cmp(&b.frame));
            }
        }
    }

    pub fn remove_at(&mut self, frame: f32) -> bool {
        let n = self.keys.len();
        self.keys.retain(|k| (k.frame - frame).abs() >= 0.5);
        n != self.keys.len()
    }

    #[inline]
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
            Interp::Bezier if a.handles.is_some() || b.handles.is_some() => {
                let (_, r) = self.handles_at(i);
                let (l, _) = self.handles_at(i + 1);
                bezier_segment([a.frame, a.value], r, l, [b.frame, b.value], f)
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

impl FCurve {
    /// Slope of the automatic handles at key `j` (value per frame): flat at
    /// the ends and at peaks/valleys, Catmull-Rom elsewhere.
    pub fn auto_slope(&self, j: usize) -> f32 {
        let ks = &self.keys;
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
    }

    /// Automatic handles of key `j` (a third of the way to each neighbour),
    /// the same curve `eval` draws when no handle was edited.
    pub fn auto_handles(&self, j: usize) -> Handles {
        let ks = &self.keys;
        let s = self.auto_slope(j);
        let back = if j > 0 { (ks[j].frame - ks[j - 1].frame) / 3.0 } else { 0.0 };
        let fwd = if j + 1 < ks.len() { (ks[j + 1].frame - ks[j].frame) / 3.0 } else { 0.0 };
        // End keys mirror the side they have, so their handle is still visible.
        let (back, fwd) = match (back > 0.0, fwd > 0.0) {
            (false, false) => (2.0, 2.0),
            (false, true) => (fwd, fwd),
            (true, false) => (back, back),
            _ => (back, fwd),
        };
        Handles { left: [-back, -s * back], right: [fwd, s * fwd] }
    }

    /// Handles used by key `j`: the edited ones or the automatic ones.
    pub fn handles_at(&self, j: usize) -> ([f32; 2], [f32; 2]) {
        let h = self.keys[j].handles.unwrap_or_else(|| self.auto_handles(j));
        (h.left, h.right)
    }

    /// Sort keys by frame after editing; returns `new_index[old_index]`.
    pub fn sort_keys(&mut self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.keys.len()).collect();
        order.sort_by(|&a, &b| self.keys[a].frame.total_cmp(&self.keys[b].frame));
        let keys = order.iter().map(|&i| self.keys[i]).collect();
        self.keys = keys;
        let mut map = vec![0; order.len()];
        for (new, &old) in order.iter().enumerate() {
            map[old] = new;
        }
        map
    }

    /// Lowest and highest value the curve reaches between its first and
    /// last key (sampled, includes handle overshoot).
    pub fn value_range(&self) -> Option<(f32, f32)> {
        let (a, b) = (self.keys.first()?.frame, self.keys.last()?.frame);
        let n = (((b - a) * 2.0) as usize).clamp(1, 2000);
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for i in 0..=n {
            let v = self.eval(a + (b - a) * i as f32 / n as f32).unwrap_or(0.0);
            lo = lo.min(v);
            hi = hi.max(v);
        }
        for k in &self.keys {
            lo = lo.min(k.value);
            hi = hi.max(k.value);
        }
        Some((lo, hi))
    }
}

/// One cubic Bezier segment from `p0` to `p3` with handle offsets `r`
/// (from `p0`) and `l` (from `p3`), evaluated at frame `f`. Handles that
/// reach past each other in time are shortened, so the curve never loops.
fn bezier_segment(p0: [f32; 2], r: [f32; 2], l: [f32; 2], p3: [f32; 2], f: f32) -> f32 {
    let span = (p3[0] - p0[0]).max(1e-6);
    let (rx, lx) = (r[0].max(0.0), (-l[0]).max(0.0));
    let k = if rx + lx > span { span / (rx + lx) } else { 1.0 };
    let p1x = p0[0] + rx * k;
    let p1y = p0[1] + r[1] * k;
    let p2x = p3[0] - lx * k;
    let p2y = p3[1] + l[1] * k;
    let cx = 3.0 * (p1x - p0[0]);
    let bx = 3.0 * (p2x - p1x) - cx;
    let ax = p3[0] - p0[0] - cx - bx;
    // x(t) is monotonic with these handles: safeguarded Newton-Raphson with
    // bisection fallback finds t to full f32 precision in ~3-4 iterations.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    let mut t = ((f - p0[0]) / span).clamp(0.0, 1.0);
    let tol = 1e-6 * span;
    for _ in 0..16 {
        let err = ((ax * t + bx) * t + cx) * t + p0[0] - f;
        if err.abs() <= tol {
            break;
        }
        if err < 0.0 {
            lo = t;
        } else {
            hi = t;
        }
        if hi - lo <= 1e-6 {
            t = 0.5 * (lo + hi);
            break;
        }
        let deriv = (3.0 * ax * t + 2.0 * bx) * t + cx;
        let next = if deriv > 1e-12 { t - err / deriv } else { -1.0 };
        t = if next > lo && next < hi { next } else { 0.5 * (lo + hi) };
    }
    let cy = 3.0 * (p1y - p0[1]);
    let by = 3.0 * (p2y - p1y) - cy;
    let ay = p3[1] - p0[1] - cy - by;
    ((ay * t + by) * t + cy) * t + p0[1]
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
                if let Some(n) = c.keys.iter_mut().find(|n| (n.frame - to).abs() < 0.5) {
                    n.handles = k.handles;
                }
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

    fn three_keys() -> FCurve {
        let mut c = FCurve::default();
        c.insert(0.0, 0.0, Interp::Bezier);
        c.insert(10.0, 4.0, Interp::Bezier);
        c.insert(30.0, 10.0, Interp::Bezier);
        c
    }

    #[test]
    fn explicit_auto_handles_match_automatic_curve() {
        let auto = three_keys();
        let mut manual = auto.clone();
        for j in 0..manual.keys.len() {
            manual.keys[j].handles = Some(auto.auto_handles(j));
        }
        for f in 0..=30 {
            let (a, m) = (auto.eval(f as f32).unwrap(), manual.eval(f as f32).unwrap());
            assert!((a - m).abs() < 1e-3, "frame {f}: {a} vs {m}");
        }
    }

    #[test]
    fn handles_shape_the_curve() {
        let mut c = FCurve::default();
        c.insert(0.0, 0.0, Interp::Bezier);
        c.insert(10.0, 0.0, Interp::Bezier);
        // Both handles pulled up: the middle rises, the ends stay put.
        c.keys[0].handles = Some(Handles { left: [-3.0, 0.0], right: [3.0, 3.0] });
        c.keys[1].handles = Some(Handles { left: [-3.0, 3.0], right: [3.0, 0.0] });
        assert!(c.eval(5.0).unwrap() > 1.5);
        assert!(c.eval(0.0).unwrap().abs() < 1e-4);
        assert!(c.eval(10.0).unwrap().abs() < 1e-4);
        // Handles reaching past each other are shortened: still a function of time.
        c.keys[0].handles = Some(Handles { left: [-3.0, 0.0], right: [40.0, 5.0] });
        let v: Vec<f32> = (0..=10).map(|f| c.eval(f as f32).unwrap()).collect();
        assert!(v.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn old_keys_load_without_handles_and_moves_keep_them() {
        let k: Key = serde_json::from_str(r#"{"frame":1.0,"value":2.0}"#).unwrap();
        assert_eq!(k.handles, None);
        assert_eq!(k.interp, Interp::Bezier);
        let mut a = Action::default();
        let mut c = three_keys();
        c.keys[1].handles = Some(Handles { left: [-1.0, 1.0], right: [1.0, -1.0] });
        a.curves.insert("location.0".into(), c);
        a.move_frame(10.0, 12.0);
        let k = a.curves["location.0"].keys[1];
        assert_eq!(k.frame, 12.0);
        assert!(k.handles.is_some());
    }

    #[test]
    fn sort_keys_reports_new_positions() {
        let mut c = three_keys();
        c.keys[0].frame = 20.0;
        let map = c.sort_keys();
        assert_eq!(map, vec![1, 0, 2]);
        assert_eq!(c.keys[1].frame, 20.0);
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

/// A project action keeps the existing property paths and interpolation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NamedAction {
    #[serde(default)]
    pub target: Option<crate::scene::ObjId>,
    #[serde(default)]
    pub clip: Option<String>,
    pub name: String,
    pub animation: Action,
    pub length: f32,
    #[serde(default)]
    pub bone_names: Vec<String>,
    #[serde(default)]
    pub shape_names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NlaStrip {
    pub action: String,
    pub start: f32,
    pub repeat: u32,
    pub speed: f32,
    pub blend_in: f32,
    pub blend_out: f32,
    pub influence: f32,
    pub mute: bool,
    pub additive: bool,
}
impl Default for NlaStrip {
    fn default() -> Self {
        Self { action: String::new(), start: 1., repeat: 1, speed: 1., blend_in: 0., blend_out: 0., influence: 1., mute: false, additive: false }
    }
}
impl NlaStrip {
    pub fn duration(&self, action: &NamedAction) -> f32 {
        action.length.max(1.) * self.repeat.clamp(1, 10000) as f32 / self.speed.clamp(0.05, 100.)
    }
    pub fn sample(&self, action: &NamedAction, frame: f32) -> Option<(f32, f32)> {
        let local = frame - self.start;
        let duration = self.duration(action);
        if self.mute || !local.is_finite() || !(0. ..=duration).contains(&local) { return None; }
        let mut weight = self.influence.clamp(0., 1.);
        if self.blend_in > 0. { weight *= (local / self.blend_in).min(1.); }
        if self.blend_out > 0. { weight *= ((duration - local) / self.blend_out).min(1.); }
        let length = action.length.max(1.);
        let time = if local >= duration { length } else { (local * self.speed.clamp(0.05, 100.)).rem_euclid(length) };
        Some((time, weight))
    }
}
