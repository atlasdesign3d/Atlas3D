//! Touch helpers without GUI: placing objects with a tap, the size of the
//! mobile buttons for a given screen and the safe zone along the edges that
//! the system uses for its "back" gesture.

use glam::Vec3;

/// Point where a view ray meets the horizontal plane `z = height`.
/// `None` when the ray is parallel to it or the plane lies behind the eye.
pub fn ray_hit_plane_z(origin: Vec3, dir: Vec3, height: f32) -> Option<Vec3> {
    if dir.z.abs() < 1e-6 {
        return None;
    }
    let t = (height - origin.z) / dir.z;
    (t > 0.0).then(|| origin + dir * t)
}

/// Like [`ray_hit_plane_z`], but a ray that points at the sky (or is too flat)
/// still gives a usable point: the plane hit is limited to `max_dist` from the
/// eye so an almost horizontal tap does not throw the object to infinity.
pub fn ground_point(origin: Vec3, dir: Vec3, height: f32, max_dist: f32) -> Option<Vec3> {
    let hit = ray_hit_plane_z(origin, dir, height)?;
    let d = hit - origin;
    let len = d.length();
    Some(if len > max_dist { origin + d / len * max_dist } else { hit })
}

/// Sizes (in points) of the touch controls for a screen of this height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// Height of a button in the tool rail.
    pub rail_button: f32,
    /// Side of a square button in the top bar.
    pub bar_button: f32,
    /// Scale of the view navigation gizmo.
    pub gizmo_scale: f32,
}

/// Smaller controls on short (landscape phone) screens. `pref` is the touch
/// button size chosen in Preferences (40–64).
pub fn metrics(screen_height: f32, pref: f32) -> Metrics {
    let pref = pref.clamp(44.0, 64.0);
    // 1.0 at 720 pt and above; shrinks down to 0.72 on a 360 pt landscape phone.
    let k = (screen_height / 720.0).clamp(0.72, 1.0);
    Metrics {
        rail_button: ((pref + 6.0) * k).clamp(44.0, 64.0),
        bar_button: (pref * k).clamp(44.0, 52.0),
        gizmo_scale: (1.2 * k).clamp(0.85, 1.2),
    }
}

/// Space kept free along the left/right edge of the screen: swiping from the
/// very edge triggers the system "back" gesture, so no control goes there.
pub const EDGE_SAFE: f32 = 28.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ray_down_hits_the_ground() {
        let p = ray_hit_plane_z(Vec3::new(1.0, 2.0, 5.0), Vec3::new(0.0, 0.0, -1.0), 0.0).unwrap();
        assert!((p - Vec3::new(1.0, 2.0, 0.0)).length() < 1e-5);
    }

    #[test]
    fn ray_to_the_sky_or_flat_misses() {
        assert!(ray_hit_plane_z(Vec3::new(0.0, 0.0, 5.0), Vec3::Z, 0.0).is_none());
        assert!(ray_hit_plane_z(Vec3::new(0.0, 0.0, 5.0), Vec3::X, 0.0).is_none());
    }

    #[test]
    fn far_hits_are_limited() {
        let p = ground_point(Vec3::new(0.0, 0.0, 1.0), Vec3::new(1.0, 0.0, -0.001).normalize(), 0.0, 50.0).unwrap();
        assert!((p - Vec3::new(0.0, 0.0, 1.0)).length() <= 50.001);
    }

    #[test]
    fn short_screens_get_smaller_buttons() {
        let phone = metrics(360.0, 48.0);
        let tablet = metrics(1080.0, 48.0);
        assert!(phone.rail_button < tablet.rail_button);
        assert!(phone.bar_button < tablet.bar_button);
        assert!(phone.rail_button >= 40.0 && phone.bar_button >= 34.0);
    }
}

/// Available space is measured in logical points, after display scaling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutClass { Compact, Regular, Wide }

impl LayoutClass {
    pub fn classify(width: f32, height: f32, touch: bool) -> Self {
        if width < 1000.0 || height < 500.0 {
            Self::Compact
        } else if width < 1400.0 || touch {
            Self::Regular
        } else {
            Self::Wide
        }
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    #[test]
    fn landscape_and_scaled_phone_stay_compact() {
        for (w, h) in [(900.0, 412.0), (2400.0 / 2.75, 1080.0 / 2.75), (1600.0, 450.0)] {
            assert_eq!(LayoutClass::classify(w, h, false), LayoutClass::Compact);
        }
        assert_eq!(LayoutClass::classify(1200.0, 800.0, true), LayoutClass::Regular);
        assert_eq!(LayoutClass::classify(1920.0, 1080.0, false), LayoutClass::Wide);
        assert_eq!(LayoutClass::classify(1920.0, 1080.0, true), LayoutClass::Regular);
    }
    #[test]
    fn touch_targets_never_shrink_below_44_points() {
        for height in [320.0, 412.0, 800.0, 1080.0] {
            for pref in [40.0, 48.0, 64.0] {
                let m = metrics(height, pref);
                assert!(m.rail_button >= 44.0 && m.bar_button >= 44.0);
            }
        }
    }
}
