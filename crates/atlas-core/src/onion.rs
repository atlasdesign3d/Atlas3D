//! Onion skinning: which other frames to show as ghosts, and where an
//! object is on those frames, without touching the scene.

use crate::glam::{EulerRot, Mat4, Quat};
use crate::scene::{ObjId, Object, Scene, KEY_LOC, KEY_ROT, KEY_SCALE};
use serde::{Deserialize, Serialize};

/// Warm tint for frames before the current one, cool for frames after.
pub const BEFORE_COLOR: [f32; 3] = [1.0, 0.42, 0.18];
pub const AFTER_COLOR: [f32; 3] = [0.22, 0.62, 1.0];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnionSettings {
    pub enabled: bool,
    /// Ghosts before the current frame.
    pub before: u32,
    /// Ghosts after the current frame.
    pub after: u32,
    /// Frames between ghosts (ignored with `keyframes`).
    pub step: u32,
    /// Ghosts on the neighbouring keyframes instead of every `step` frames.
    pub keyframes: bool,
    pub selected_only: bool,
    /// Opacity of the nearest ghost (0–1); farther ones fade out.
    pub opacity: f32,
}

impl Default for OnionSettings {
    fn default() -> Self {
        Self { enabled: false, before: 2, after: 2, step: 3, keyframes: false, selected_only: true, opacity: 0.35 }
    }
}

/// One ghost: `offset` < 0 before the current frame, > 0 after; `frame`
/// is the frame it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GhostFrame {
    pub offset: i32,
    pub frame: f32,
}

impl OnionSettings {
    /// Frames to show around `current`. `keys` (sorted) are used in
    /// keyframe mode.
    pub fn ghost_frames(&self, current: f32, keys: &[f32]) -> Vec<GhostFrame> {
        let mut v = Vec::with_capacity((self.before + self.after) as usize);
        if self.keyframes {
            let b_end = keys.partition_point(|&k| k < current - 0.5);
            let before = keys[..b_end].iter().rev();
            v.extend(before.take(self.before as usize).enumerate().map(|(i, &k)| GhostFrame { offset: -(i as i32 + 1), frame: k }));
            let a_start = keys.partition_point(|&k| k <= current + 0.5);
            let after = keys[a_start..].iter();
            v.extend(after.take(self.after as usize).enumerate().map(|(i, &k)| GhostFrame { offset: i as i32 + 1, frame: k }));
        } else {
            let step = self.step.max(1) as f32;
            v.extend((1..=self.before as i32).map(|i| GhostFrame { offset: -i, frame: current - step * i as f32 }));
            v.extend((1..=self.after as i32).map(|i| GhostFrame { offset: i, frame: current + step * i as f32 }));
        }
        v
    }

    /// Tint of a ghost: warm before, cool after, fading with distance.
    pub fn ghost_color(&self, offset: i32) -> [f32; 4] {
        let (rgb, n) = if offset < 0 { (BEFORE_COLOR, self.before) } else { (AFTER_COLOR, self.after) };
        let d = offset.unsigned_abs().saturating_sub(1) as f32 / n.max(1) as f32;
        [rgb[0], rgb[1], rgb[2], (self.opacity * (1.0 - 0.6 * d)).clamp(0.02, 1.0)]
    }
}

/// Local transform of `o` at `frame`, from its location/rotation/scale curves.
pub fn local_matrix_at(o: &Object, frame: f32) -> Mat4 {
    if o.action.curves.is_empty() {
        return o.local_matrix();
    }
    let mut loc = o.location;
    let mut rot = o.rotation;
    let mut scale = o.scale;
    for (i, p) in KEY_LOC.iter().enumerate() {
        if let Some(v) = o.action.curves.get(*p).and_then(|c| c.eval(frame)) {
            loc[i] = v;
        }
    }
    for (i, p) in KEY_ROT.iter().enumerate() {
        if let Some(v) = o.action.curves.get(*p).and_then(|c| c.eval(frame)) {
            rot[i] = v;
        }
    }
    for (i, p) in KEY_SCALE.iter().enumerate() {
        if let Some(v) = o.action.curves.get(*p).and_then(|c| c.eval(frame)) {
            scale[i] = v;
        }
    }
    let r = rot * (std::f32::consts::PI / 180.0);
    Mat4::from_scale_rotation_translation(scale, Quat::from_euler(EulerRot::ZYX, r.z, r.y, r.x), loc)
}

/// World transform of object `id` at `frame` (parents animate too).
pub fn world_matrix_at(scene: &Scene, id: ObjId, frame: f32) -> Mat4 {
    let mut m = Mat4::IDENTITY;
    let mut cur = scene.get(id);
    let mut guard = 0;
    while let Some(o) = cur {
        m = local_matrix_at(o, frame) * m;
        cur = o.parent.and_then(|p| scene.get(p));
        guard += 1;
        if guard > 64 {
            break;
        }
    }
    m
}

/// Does the object (or a parent) move over time?
pub fn moves(scene: &Scene, id: ObjId) -> bool {
    let mut cur = scene.get(id);
    let mut guard = 0;
    while let Some(o) = cur {
        if KEY_LOC.iter().chain(&KEY_ROT).chain(&KEY_SCALE).any(|p| o.action.curves.get(*p).is_some_and(|c| c.keys.len() > 1)) {
            return true;
        }
        cur = o.parent.and_then(|p| scene.get(p));
        guard += 1;
        if guard > 64 {
            break;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::Interp;
    use crate::glam::Vec3;
    use crate::scene::ObjKind;

    #[test]
    fn frames_every_step() {
        let s = OnionSettings { before: 2, after: 3, step: 5, ..Default::default() };
        let f: Vec<(i32, f32)> = s.ghost_frames(20.0, &[]).iter().map(|g| (g.offset, g.frame)).collect();
        assert_eq!(f, vec![(-1, 15.0), (-2, 10.0), (1, 25.0), (2, 30.0), (3, 35.0)]);
    }

    #[test]
    fn frames_on_keyframes() {
        let s = OnionSettings { before: 1, after: 2, keyframes: true, ..Default::default() };
        let keys = [1.0, 10.0, 20.0, 30.0, 40.0];
        let f: Vec<(i32, f32)> = s.ghost_frames(20.0, &keys).iter().map(|g| (g.offset, g.frame)).collect();
        assert_eq!(f, vec![(-1, 10.0), (1, 30.0), (2, 40.0)]);
        // Fewer keys than asked for: only the ones that exist.
        assert_eq!(s.ghost_frames(1.0, &keys).iter().filter(|g| g.offset < 0).count(), 0);
    }

    #[test]
    fn colors_warm_before_cool_after_and_fade() {
        let s = OnionSettings { before: 3, after: 3, opacity: 0.5, ..Default::default() };
        let (b1, b3, a1) = (s.ghost_color(-1), s.ghost_color(-3), s.ghost_color(1));
        assert!(b1[0] > b1[2] && a1[2] > a1[0]);
        assert!(b3[3] < b1[3]);
        assert!((b1[3] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn evaluates_other_frames_without_mutating() {
        let mut scene = Scene::default();
        let parent = scene.add(Object::new(0, "P", ObjKind::Empty));
        let mut child = Object::new(0, "C", ObjKind::Empty);
        child.parent = Some(parent);
        child.location = Vec3::new(1.0, 0.0, 0.0);
        let child = scene.add(child);
        let p = scene.get_mut(parent).unwrap();
        p.key_props(&KEY_LOC, 0.0, Interp::Linear);
        p.location.z = 10.0;
        p.key_props(&KEY_LOC, 10.0, Interp::Linear);
        p.location.z = 3.0; // current (unkeyed) value stays untouched
        let before = scene.clone();
        let w = world_matrix_at(&scene, child, 5.0).w_axis.truncate();
        assert!((w - Vec3::new(1.0, 0.0, 5.0)).length() < 1e-4, "{w}");
        assert!(moves(&scene, child));
        assert_eq!(scene, before);
    }
}
