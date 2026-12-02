//! Deciding what the view really needs to draw: objects outside the screen
//! are skipped, tiny ones too, and while the camera moves the heaviest
//! objects can be drawn as boxes so a modest graphics chip keeps up.
//!
//! Only the editing view uses this. Renders always draw everything.

use glam::{Mat4, Vec3};

/// Is a box (`lo`..`hi` in object space, placed by `model`) at least partly
/// inside the view of `view_proj`? Works for perspective and orthographic
/// views. Conservative: when unsure it says yes.
pub fn box_visible(view_proj: &Mat4, model: &Mat4, lo: Vec3, hi: Vec3) -> bool {
    let m = *view_proj * *model;
    let c0 = m * lo.extend(1.0);
    let dx = m.x_axis * (hi.x - lo.x);
    let dy = m.y_axis * (hi.y - lo.y);
    let dz = m.z_axis * (hi.z - lo.z);
    let corners = [
        c0,
        c0 + dx,
        c0 + dy,
        c0 + dx + dy,
        c0 + dz,
        c0 + dx + dz,
        c0 + dy + dz,
        c0 + dx + dy + dz,
    ];
    // Bitmask of clip planes that ALL corners tested so far lie outside of.
    let mut all_out = 0b11_1111u8;
    for c in corners {
        let mut mask = 0u8;
        if c.w + c.x < 0.0 { mask |= 1 << 0; }
        if c.w - c.x < 0.0 { mask |= 1 << 1; }
        if c.w + c.y < 0.0 { mask |= 1 << 2; }
        if c.w - c.y < 0.0 { mask |= 1 << 3; }
        if c.w + c.z < 0.0 { mask |= 1 << 4; }
        if c.w - c.z < 0.0 { mask |= 1 << 5; }
        all_out &= mask;
        if all_out == 0 {
            return true;
        }
    }
    false
}

/// About how many pixels tall the box looks on screen (`viewport_h` pixels
/// high). Boxes that cross the camera plane count as large.
pub fn box_size_px(view_proj: &Mat4, model: &Mat4, lo: Vec3, hi: Vec3, viewport_h: f32) -> f32 {
    let m = *view_proj * *model;
    let c0 = m * lo.extend(1.0);
    let dx = m.x_axis * (hi.x - lo.x);
    let dy = m.y_axis * (hi.y - lo.y);
    let dz = m.z_axis * (hi.z - lo.z);
    let corners = [
        c0,
        c0 + dx,
        c0 + dy,
        c0 + dx + dy,
        c0 + dz,
        c0 + dx + dz,
        c0 + dy + dz,
        c0 + dx + dy + dz,
    ];
    let (mut min, mut max) = (glam::Vec2::splat(f32::INFINITY), glam::Vec2::splat(f32::NEG_INFINITY));
    for c in corners {
        if c.w <= 1e-6 {
            return f32::INFINITY;
        }
        let inv_w = 1.0 / c.w;
        let n = glam::Vec2::new(c.x * inv_w, c.y * inv_w);
        min = min.min(n);
        max = max.max(n);
    }
    let d = max - min;
    d.x.max(d.y) * 0.5 * viewport_h
}

/// One object for [`plan_moving_lod`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodItem {
    pub tris: u32,
    /// Size on screen in pixels (see [`box_size_px`]).
    pub px: f32,
    /// Selected objects keep their full shape.
    pub keep: bool,
}

/// Which objects to draw as boxes so the rest fits in `budget` triangles:
/// the smallest on screen go first. Returns one flag per item (`true` = box).
/// With a budget of 0 nothing is boxed.
pub fn plan_moving_lod(items: &[LodItem], budget: u32) -> Vec<bool> {
    let mut boxed = vec![false; items.len()];
    if budget == 0 {
        return boxed;
    }
    let mut total: u64 = items.iter().map(|i| i.tris as u64).sum();
    if total <= budget as u64 {
        return boxed;
    }
    let mut order: Vec<usize> = (0..items.len()).filter(|&i| !items[i].keep && items[i].tris > 12).collect();
    // Few triangles per pixel of size are cheap to keep; many are not.
    order.sort_by(|&a, &b| {
        let score = |i: usize| items[i].px.max(1.0) / items[i].tris as f32;
        score(a).total_cmp(&score(b))
    });
    for i in order {
        if total <= budget as u64 {
            break;
        }
        boxed[i] = true;
        total -= items[i].tris as u64 - 12;
    }
    boxed
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec4;

    /// Camera 10 units in front of the origin (looking along +Y), OpenGL style.
    fn cam() -> Mat4 {
        let (eye, f, up) = (Vec3::new(0.0, -10.0, 0.0), Vec3::Y, Vec3::Z);
        let s = f.cross(up).normalize();
        let u = s.cross(f);
        let view = Mat4::from_cols(
            Vec4::new(s.x, u.x, -f.x, 0.0),
            Vec4::new(s.y, u.y, -f.y, 0.0),
            Vec4::new(s.z, u.z, -f.z, 0.0),
            Vec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
        );
        let (fov, near, far) = (1.0f32, 0.1f32, 100.0f32);
        let k = 1.0 / (fov * 0.5).tan();
        let nf = 1.0 / (near - far);
        let proj = Mat4::from_cols_array(&[k, 0., 0., 0., 0., k, 0., 0., 0., 0., (far + near) * nf, -1., 0., 0., 2. * far * near * nf, 0.]);
        proj * view
    }

    #[test]
    fn box_in_front_is_visible() {
        assert!(box_visible(&cam(), &Mat4::IDENTITY, Vec3::splat(-1.0), Vec3::splat(1.0)));
    }

    #[test]
    fn box_behind_or_far_to_the_side_is_culled() {
        let behind = Mat4::from_translation(Vec3::new(0.0, -30.0, 0.0));
        assert!(!box_visible(&cam(), &behind, Vec3::splat(-1.0), Vec3::splat(1.0)));
        let side = Mat4::from_translation(Vec3::new(80.0, 0.0, 0.0));
        assert!(!box_visible(&cam(), &side, Vec3::splat(-1.0), Vec3::splat(1.0)));
    }

    #[test]
    fn a_big_box_around_the_camera_is_visible() {
        assert!(box_visible(&cam(), &Mat4::IDENTITY, Vec3::splat(-500.0), Vec3::splat(500.0)));
    }

    #[test]
    fn size_shrinks_with_distance() {
        let near = box_size_px(&cam(), &Mat4::IDENTITY, Vec3::splat(-1.0), Vec3::splat(1.0), 800.0);
        let far = box_size_px(&cam(), &Mat4::from_translation(Vec3::new(0.0, 40.0, 0.0)), Vec3::splat(-1.0), Vec3::splat(1.0), 800.0);
        assert!(near > far * 2.0);
        assert!(far > 0.0);
    }

    #[test]
    fn nothing_is_boxed_within_the_budget_or_without_one() {
        let items = [LodItem { tris: 1000, px: 50.0, keep: false }, LodItem { tris: 1000, px: 5.0, keep: false }];
        assert_eq!(plan_moving_lod(&items, 0), vec![false, false]);
        assert_eq!(plan_moving_lod(&items, 5000), vec![false, false]);
    }

    #[test]
    fn the_smallest_heavy_objects_go_first_and_selection_stays() {
        let items = [
            LodItem { tris: 100_000, px: 400.0, keep: false },
            LodItem { tris: 100_000, px: 20.0, keep: false },
            LodItem { tris: 100_000, px: 10.0, keep: true },
        ];
        let b = plan_moving_lod(&items, 210_000);
        assert_eq!(b, vec![false, true, false]);
        let b = plan_moving_lod(&items, 150_000);
        assert_eq!(b, vec![true, true, false]);
    }
}
