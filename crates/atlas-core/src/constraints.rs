//! "Look At" and "Follow" constraints plus the camera shake, applied on top
//! of an object's own transform when the scene builds its world matrix.
//! Nothing here changes the stored location, rotation or keys.
//!
//! Order: follow (position) -> look at (rotation) -> shake (small offset in
//! the object's own axes).

use crate::scene::{ObjId, ObjKind, Object, Scene};
use glam::{Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

/// Travel with another object, keeping a fixed world-space offset.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Follow {
    pub target: ObjId,
    #[serde(default)]
    pub offset: Vec3,
}

/// Which local axis turns toward the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aim {
    /// Cameras and lights look down their local -Z (Y stays up).
    NegZ,
    /// Other objects turn their front (-Y) toward it (Z stays up).
    Front,
}

pub fn aim_for(o: &Object) -> Aim {
    match o.kind {
        ObjKind::Camera(_) | ObjKind::Light(_) => Aim::NegZ,
        _ => Aim::Front,
    }
}

/// Rotation that makes `aim` point from `eye` toward `target`, keeping the
/// world Z axis up. `None` when the two points coincide.
pub fn look_rotation(eye: Vec3, target: Vec3, aim: Aim) -> Option<Quat> {
    let f = target - eye;
    if f.length_squared() < 1e-10 {
        return None;
    }
    let f = f.normalize();
    // Straight up or down: any "up" that is not parallel will do.
    let up = if f.cross(Vec3::Z).length_squared() < 1e-8 { Vec3::Y } else { Vec3::Z };
    let m = match aim {
        Aim::NegZ => {
            let z = -f;
            let x = up.cross(z).normalize();
            Mat3::from_cols(x, z.cross(x), z)
        }
        Aim::Front => {
            let y = -f;
            let x = y.cross(up).normalize();
            Mat3::from_cols(x, y, x.cross(y))
        }
    };
    Some(Quat::from_mat3(&m).normalize())
}

/// True if the object has anything that changes its evaluated transform.
pub fn has_rig(o: &Object) -> bool {
    o.look_at.is_some() || o.follow.is_some() || o.shake.is_on()
}

/// Ids an object depends on through its constraints.
pub fn targets(o: &Object) -> impl Iterator<Item = ObjId> {
    o.look_at.into_iter().chain(o.follow.map(|f| f.target))
}

/// Would `obj` depending on `target` create a loop (directly, through
/// parents or through other constraints)?
pub fn would_loop(scene: &Scene, obj: ObjId, target: ObjId) -> bool {
    let mut todo = vec![target];
    let mut seen = Vec::new();
    while let Some(id) = todo.pop() {
        if id == obj {
            return true;
        }
        if seen.contains(&id) || seen.len() > 4096 {
            continue;
        }
        seen.push(id);
        if let Some(o) = scene.get(id) {
            todo.extend(o.parent);
            todo.extend(targets(o));
        }
    }
    false
}

/// Applies follow, look-at and shake to `base` (the object's world matrix
/// from its own transform and parents). `target_world` resolves another
/// object's evaluated world matrix, or `None` if it is missing or would loop.
pub fn apply(o: &Object, base: Mat4, frame: f32, fps: f32, mut target_world: impl FnMut(ObjId) -> Option<Mat4>) -> Mat4 {
    let (scale, mut rot, mut pos) = base.to_scale_rotation_translation();
    if let Some(f) = o.follow {
        if let Some(t) = target_world(f.target) {
            pos = t.w_axis.truncate() + f.offset;
        }
    }
    if let Some(id) = o.look_at {
        if let Some(t) = target_world(id) {
            if let Some(q) = look_rotation(pos, t.w_axis.truncate(), aim_for(o)) {
                rot = q;
            }
        }
    }
    if o.shake.is_on() {
        let (dp, dq) = o.shake.offset(frame, fps, o.id);
        pos += rot * dp;
        rot = (rot * dq).normalize();
    }
    Mat4::from_scale_rotation_translation(scale, rot, pos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_fx::{Shake, ShakeStyle};
    use crate::scene::Camera;

    fn cam_scene() -> (Scene, ObjId, ObjId) {
        let mut s = Scene::default();
        let target = s.add(Object::new(0, "Target", ObjKind::Empty));
        let cam = s.add(Object::new(0, "Cam", ObjKind::Camera(Camera { fov_deg: 40.0, near: 0.1, far: 100.0, dof: Default::default() })));
        (s, cam, target)
    }

    #[test]
    fn camera_looks_down_neg_z_at_target() {
        let eye = Vec3::new(3.0, -4.0, 2.0);
        let target = Vec3::new(-1.0, 2.0, 0.5);
        let q = look_rotation(eye, target, Aim::NegZ).unwrap();
        let dir = q * Vec3::NEG_Z;
        assert!(dir.abs_diff_eq((target - eye).normalize(), 1e-5));
        // No roll: the camera's right axis stays level.
        assert!((q * Vec3::X).z.abs() < 1e-5);
        assert!((q * Vec3::Y).z > 0.0, "up stays up");
    }

    #[test]
    fn objects_turn_their_front() {
        let q = look_rotation(Vec3::ZERO, Vec3::new(5.0, 0.0, 0.0), Aim::Front).unwrap();
        assert!((q * Vec3::NEG_Y).abs_diff_eq(Vec3::X, 1e-5));
        assert!((q * Vec3::Z).abs_diff_eq(Vec3::Z, 1e-5));
    }

    #[test]
    fn straight_down_and_same_point() {
        let q = look_rotation(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Aim::NegZ).unwrap();
        assert!((q * Vec3::NEG_Z).abs_diff_eq(Vec3::NEG_Z, 1e-5));
        assert!(look_rotation(Vec3::ONE, Vec3::ONE, Aim::NegZ).is_none());
    }

    #[test]
    fn scene_world_matrix_uses_look_at_and_follow() {
        let (mut s, cam, target) = cam_scene();
        s.get_mut(target).unwrap().location = Vec3::new(2.0, 3.0, 1.0);
        let c = s.get_mut(cam).unwrap();
        c.location = Vec3::new(10.0, 0.0, 0.0);
        c.look_at = Some(target);
        let w = s.world_matrix(cam);
        let dir = w.transform_vector3(Vec3::NEG_Z).normalize();
        assert!(dir.abs_diff_eq((Vec3::new(2.0, 3.0, 1.0) - Vec3::new(10.0, 0.0, 0.0)).normalize(), 1e-4));

        s.get_mut(cam).unwrap().follow = Some(Follow { target, offset: Vec3::new(0.0, -6.0, 2.0) });
        let w = s.world_matrix(cam);
        assert!(w.w_axis.truncate().abs_diff_eq(Vec3::new(2.0, -3.0, 3.0), 1e-4));
        // The stored transform is untouched.
        assert_eq!(s.get(cam).unwrap().location, Vec3::new(10.0, 0.0, 0.0));
        assert_eq!(s.get(cam).unwrap().rotation, Vec3::ZERO);
    }

    #[test]
    fn follow_tracks_animated_target() {
        let (mut s, cam, target) = cam_scene();
        let t = s.get_mut(target).unwrap();
        t.key_props(&crate::scene::KEY_LOC, 1.0, crate::anim::Interp::Linear);
        t.location = Vec3::new(10.0, 0.0, 0.0);
        t.key_props(&crate::scene::KEY_LOC, 11.0, crate::anim::Interp::Linear);
        s.get_mut(cam).unwrap().follow = Some(Follow { target, offset: Vec3::new(0.0, 0.0, 1.0) });
        s.apply_animation(6.0);
        assert!(s.world_matrix(cam).w_axis.truncate().abs_diff_eq(Vec3::new(5.0, 0.0, 1.0), 1e-4));
    }

    #[test]
    fn loops_are_refused_and_harmless() {
        let (mut s, cam, target) = cam_scene();
        s.get_mut(cam).unwrap().look_at = Some(target);
        assert!(would_loop(&s, target, cam));
        assert!(!would_loop(&s, cam, target));
        // Even if a file has a loop, evaluation finishes.
        s.get_mut(target).unwrap().follow = Some(Follow { target: cam, offset: Vec3::ONE });
        let _ = s.world_matrix(cam);
        let _ = s.world_matrix(target);
        s.get_mut(cam).unwrap().look_at = Some(cam);
        assert!(s.world_matrix(cam).is_finite());
    }

    #[test]
    fn children_ride_along_with_shake() {
        let (mut s, cam, target) = cam_scene();
        s.get_mut(target).unwrap().parent = Some(cam);
        s.get_mut(target).unwrap().location = Vec3::new(0.0, 0.0, -2.0);
        s.get_mut(cam).unwrap().shake = Shake::preset(ShakeStyle::Earthquake, 1.0);
        s.apply_animation(17.0);
        let cw = s.world_matrix(cam);
        let tw = s.world_matrix(target);
        assert!(tw.abs_diff_eq(cw * Mat4::from_translation(Vec3::new(0.0, 0.0, -2.0)), 1e-4));
        assert!(!cw.abs_diff_eq(Mat4::IDENTITY, 1e-5), "the shake moved the camera");
        assert_eq!(s.get(cam).unwrap().location, Vec3::ZERO);
    }

    #[test]
    fn moving_a_shaken_object_does_not_bake_the_shake() {
        let (mut s, cam, _) = cam_scene();
        s.get_mut(cam).unwrap().shake = Shake::preset(ShakeStyle::Earthquake, 1.0);
        s.apply_animation(9.0);
        let w = s.world_matrix(cam);
        s.set_world_matrix(cam, Mat4::from_translation(Vec3::X) * w);
        let o = s.get(cam).unwrap();
        assert!(o.location.abs_diff_eq(Vec3::X, 1e-4), "{}", o.location);
        assert!(o.rotation.abs_diff_eq(Vec3::ZERO, 1e-3), "{}", o.rotation);
    }

    #[test]
    fn shake_is_keyable() {
        let (mut s, cam, _) = cam_scene();
        let c = s.get_mut(cam).unwrap();
        c.shake = Shake::preset(ShakeStyle::Handheld, 1.0);
        c.set_prop(crate::camera_fx::KEY_SHAKE_INTENSITY, 0.0);
        c.key_props(&[crate::camera_fx::KEY_SHAKE_INTENSITY], 1.0, crate::anim::Interp::Linear);
        c.set_prop(crate::camera_fx::KEY_SHAKE_INTENSITY, 2.0);
        c.key_props(&[crate::camera_fx::KEY_SHAKE_INTENSITY], 11.0, crate::anim::Interp::Linear);
        s.apply_animation(6.0);
        assert!((s.get(cam).unwrap().shake.intensity - 1.0).abs() < 1e-5);
        assert_eq!(s.get(cam).unwrap().get_prop(crate::camera_fx::KEY_SHAKE_SPEED), Some(1.0));
    }

    #[test]
    fn old_files_open_without_rigs() {
        let mut s = Scene::startup();
        let mut v: serde_json::Value = serde_json::from_str(&s.to_json()).unwrap();
        for o in v["objects"].as_array_mut().unwrap() {
            let m = o.as_object_mut().unwrap();
            m.remove("shake");
            m.remove("look_at");
            m.remove("follow");
        }
        let back = Scene::from_json(&v.to_string()).unwrap();
        assert!(back.objects.iter().all(|o| !has_rig(o)));
        s.objects[2].follow = Some(Follow { target: 1, offset: Vec3::ONE });
        assert_eq!(Scene::from_json(&s.to_json()).unwrap(), s);
    }
}
