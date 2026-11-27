//! Dope sheet, markers, preview range and motion paths (logic without GUI).

use crate::anim::FCurve;
use crate::glam::Vec3;
use crate::onion::world_matrix_at;
use crate::scene::{ObjId, ObjKind, Scene};
use serde::{Deserialize, Serialize};

/// A named flag on the timeline. It can switch the active camera.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub frame: i32,
    pub name: String,
    /// Camera that becomes the active one from this marker on.
    #[serde(default)]
    pub camera: Option<ObjId>,
}

pub fn default_speed() -> f32 {
    1.0
}

/// Playback speeds offered in the timeline.
pub const SPEEDS: [f32; 7] = [0.1, 0.25, 0.5, 1.0, 1.5, 2.0, 4.0];

impl Scene {
    /// Frames played in a loop: the preview range when it is on, else the scene range.
    pub fn playback_range(&self) -> (i32, i32) {
        match self.preview_range {
            Some([a, b]) => (a.min(b), a.max(b)),
            None => (self.frame_start, self.frame_end.max(self.frame_start)),
        }
    }

    /// Camera chosen by the markers at `frame`: the last marker at or before
    /// it that has a camera (which must still exist).
    pub fn marker_camera(&self, frame: f32) -> Option<ObjId> {
        let f = frame.round() as i32;
        self.markers
            .iter()
            .filter(|m| m.frame <= f)
            .filter(|m| m.camera.is_some_and(|c| self.get(c).is_some_and(|o| matches!(o.kind, ObjKind::Camera(_)))))
            .max_by_key(|m| m.frame)
            .and_then(|m| m.camera)
    }

    /// Add a marker at `frame` (or select the one already there); returns its index.
    pub fn add_marker(&mut self, frame: i32) -> usize {
        if let Some(i) = self.markers.iter().position(|m| m.frame == frame) {
            return i;
        }
        let name = format!("F_{frame:02}");
        self.markers.push(Marker { frame, name, camera: None });
        self.markers.len() - 1
    }

    /// Nearest marker frame after (`next`) or before `frame`.
    pub fn marker_jump(&self, frame: f32, next: bool) -> Option<i32> {
        let f = frame.round() as i32;
        let it = self.markers.iter().map(|m| m.frame);
        if next { it.filter(|&m| m > f).min() } else { it.filter(|&m| m < f).max() }
    }
}

/// Where the keys selected in `sel` go: `pivot + (frame - pivot) * scale + offset`,
/// snapped to whole frames. Keys are re-sorted; an unselected key under a
/// moved one is replaced. Returns the new indices of the selected keys.
pub fn transform_keys(c: &mut FCurve, sel: &[usize], pivot: f32, scale: f32, offset: f32) -> Vec<usize> {
    let mut selected = vec![false; c.keys.len()];
    for &i in sel {
        if let Some(s) = selected.get_mut(i) {
            *s = true;
            let k = &mut c.keys[i];
            k.frame = (pivot + (k.frame - pivot) * scale + offset).round();
        }
    }
    let map = c.sort_keys();
    let mut sorted = vec![false; selected.len()];
    for (old, &new) in map.iter().enumerate() {
        sorted[new] = selected[old];
    }
    // Drop unselected keys sharing a frame with a selected one (and extra selected twins).
    let mut keep = vec![true; sorted.len()];
    for i in 0..sorted.len() {
        let mut j = i + 1;
        while j < sorted.len() && (c.keys[j].frame - c.keys[i].frame).abs() < 0.5 {
            if sorted[i] && !sorted[j] {
                keep[j] = false;
            } else if !sorted[i] && sorted[j] {
                keep[i] = false;
            } else {
                keep[j] = false;
            }
            j += 1;
        }
    }
    let mut out = Vec::new();
    let mut n = 0;
    let keys = std::mem::take(&mut c.keys);
    for (i, k) in keys.into_iter().enumerate() {
        if keep[i] {
            if sorted[i] {
                out.push(n);
            }
            c.keys.push(k);
            n += 1;
        }
    }
    out
}

/// Append copies of the keys in `sel` (same frames) and return their indices.
/// Move them afterwards with [`transform_keys`].
pub fn duplicate_keys(c: &mut FCurve, sel: &[usize]) -> Vec<usize> {
    let copies: Vec<_> = sel.iter().filter_map(|&i| c.keys.get(i).copied()).collect();
    let start = c.keys.len();
    c.keys.extend(copies);
    (start..c.keys.len()).collect()
}

/// World position of an object at sampled frames: `(frame, position)`.
/// Samples every `step` frames from `start` to `end`, always ending on `end`.
pub fn motion_path(scene: &Scene, id: ObjId, start: i32, end: i32, step: i32) -> Vec<(f32, Vec3)> {
    if scene.get(id).is_none() || end < start {
        return Vec::new();
    }
    let step = step.max(1);
    let mut frames: Vec<i32> = (start..=end).step_by(step as usize).collect();
    if frames.last() != Some(&end) {
        frames.push(end);
    }
    frames.into_iter().map(|f| (f as f32, world_matrix_at(scene, id, f as f32).w_axis.truncate())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::Interp;

    fn curve() -> FCurve {
        let mut c = FCurve::default();
        for (f, v) in [(1.0, 0.0), (10.0, 1.0), (20.0, 2.0), (30.0, 3.0)] {
            c.insert(f, v, Interp::Linear);
        }
        c
    }

    #[test]
    fn move_keys_and_keep_order() {
        let mut c = curve();
        let sel = transform_keys(&mut c, &[0, 1], 0.0, 1.0, 25.0);
        let frames: Vec<f32> = c.keys.iter().map(|k| k.frame).collect();
        assert_eq!(frames, vec![20.0, 26.0, 30.0, 35.0]);
        assert_eq!(sel, vec![1, 3]);
    }

    #[test]
    fn moved_key_replaces_the_one_underneath() {
        let mut c = curve();
        let sel = transform_keys(&mut c, &[0], 0.0, 1.0, 9.0); // 1 -> 10
        assert_eq!(c.keys.len(), 3);
        assert_eq!(c.keys[0].frame, 10.0);
        assert_eq!(c.keys[0].value, 0.0, "the moved key wins");
        assert_eq!(sel, vec![0]);
    }

    #[test]
    fn scale_around_pivot() {
        let mut c = curve();
        transform_keys(&mut c, &[0, 1, 2, 3], 10.0, 2.0, 0.0);
        let frames: Vec<f32> = c.keys.iter().map(|k| k.frame).collect();
        assert_eq!(frames, vec![-8.0, 10.0, 30.0, 50.0]);
    }

    #[test]
    fn duplicate_then_move() {
        let mut c = curve();
        let copies = duplicate_keys(&mut c, &[1, 2]);
        assert_eq!(copies, vec![4, 5]);
        let sel = transform_keys(&mut c, &copies, 0.0, 1.0, 100.0);
        assert_eq!(c.keys.len(), 6);
        assert_eq!(sel, vec![4, 5]);
        assert_eq!(c.keys[4].frame, 110.0);
        assert_eq!(c.keys[1].frame, 10.0, "originals stay");
    }

    #[test]
    fn markers_choose_the_camera() {
        let mut s = Scene::startup();
        let cams: Vec<ObjId> = s.objects.iter().filter(|o| matches!(o.kind, ObjKind::Camera(_))).map(|o| o.id).collect();
        let cam = cams[0];
        let i = s.add_marker(10);
        s.markers[i].camera = Some(cam);
        s.add_marker(30);
        assert_eq!(s.add_marker(10), i, "one marker per frame");
        assert_eq!(s.marker_camera(5.0), None);
        assert_eq!(s.marker_camera(10.0), Some(cam));
        assert_eq!(s.marker_camera(99.0), Some(cam));
        assert_eq!(s.marker_jump(10.0, true), Some(30));
        assert_eq!(s.marker_jump(10.0, false), None);
        s.active_camera = None;
        s.apply_animation(12.0);
        assert_eq!(s.active_camera, Some(cam));
    }

    #[test]
    fn preview_range_and_old_files() {
        let mut s = Scene::default();
        assert_eq!(s.playback_range(), (1, 120));
        s.preview_range = Some([40, 20]);
        assert_eq!(s.playback_range(), (20, 40));
        let old = r#"{"version":1,"objects":[],"next_id":1,"frame_start":1,"frame_end":50,"fps":24,"active_camera":null}"#;
        let s: Scene = serde_json::from_str(old).unwrap();
        assert!(s.markers.is_empty() && s.preview_range.is_none() && s.play_speed == 1.0);
    }

    #[test]
    fn motion_path_follows_keys() {
        let mut s = Scene::default();
        let id = s.add(crate::scene::Object::new(0, "A", ObjKind::Empty));
        let o = s.get_mut(id).unwrap();
        o.action.curves.entry("location.0".into()).or_default().insert(1.0, 0.0, Interp::Linear);
        o.action.curves.get_mut("location.0").unwrap().insert(11.0, 10.0, Interp::Linear);
        let p = motion_path(&s, id, 1, 11, 5);
        assert_eq!(p.len(), 3);
        assert!((p[1].1.x - 5.0).abs() < 1e-4);
        assert!(motion_path(&s, 9999, 1, 5, 1).is_empty());
    }
}
