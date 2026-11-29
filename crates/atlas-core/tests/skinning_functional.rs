//! Functional tests for bone deformation: the rig comes from the same code
//! the app uses (standard humanoid skeleton + automatic weights), the mesh is
//! parented like "Parent to Armature" does, then the pose is changed.

use atlas_core::mesh::{Mesh, MeshRef};
use atlas_core::primitives;
use atlas_core::quickchar::human_armature;
use atlas_core::rig::Skin;
use atlas_core::scene::{ObjId, ObjKind, Object, Scene};
use glam::{Mat4, Vec3};

/// A crude humanoid made of primitives, T-pose, 1.75 tall, Z up.
fn dummy_human() -> Mesh {
    let mut m = Mesh::default();
    let mut part = |p: Mesh, t: Mat4| {
        let mut p = p;
        p.transform(t);
        m.append(&p);
    };
    part(primitives::cylinder(12, 0.16, 0.6), Mat4::from_translation(Vec3::new(0.0, 0.0, 1.2))); // torso
    part(primitives::uv_sphere(12, 8, 0.11), Mat4::from_translation(Vec3::new(0.0, 0.0, 1.65))); // head
    for sx in [-1.0f32, 1.0] {
        part(primitives::cylinder(8, 0.05, 0.8), Mat4::from_translation(Vec3::new(0.09 * sx, 0.0, 0.5))); // leg
        let arm = Mat4::from_translation(Vec3::new(0.45 * sx, 0.0, 1.38)) * Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2);
        part(primitives::cylinder(8, 0.04, 0.7), arm); // arm
    }
    m
}

struct Rig {
    scene: Scene,
    mesh: ObjId,
    arm: ObjId,
}

/// `arm_at` moves/rotates the armature object, `mesh_at` the mesh object,
/// both before parenting (as in the editor).
fn rig(arm_at: Mat4, mesh_at: Mat4) -> Rig {
    let mut scene = Scene::default();
    let mut a = Object::new(0, "Armature", ObjKind::Armature(human_armature()));
    a.set_local_matrix(arm_at);
    let arm = scene.add(a);
    let mut o = Object::new(0, "Body", ObjKind::Mesh(MeshRef::new(dummy_human())));
    o.set_local_matrix(mesh_at);
    let mesh = scene.add(o);
    // Same steps as App::parent_mesh_to_armature.
    let (mw, aw) = (scene.world_matrix(mesh), scene.world_matrix(arm));
    let weights = Skin::automatic(scene.get(mesh).unwrap().mesh().unwrap(), scene.get(arm).unwrap().armature().unwrap(), aw.inverse() * mw);
    scene.set_parent(mesh, Some(arm));
    scene.get_mut(mesh).unwrap().skin = Some(Skin { armature: arm, inverse_bind: Vec::new(), weights: weights.into() });
    Rig { scene, mesh, arm }
}

fn bone(r: &Rig, name: &str) -> usize {
    r.scene.get(r.arm).unwrap().armature().unwrap().find(name).unwrap()
}

fn pose(r: &mut Rig, name: &str, rot_deg: Vec3) {
    let i = bone(r, name);
    r.scene.get_mut(r.arm).unwrap().armature_mut().unwrap().bones[i].rot = rot_deg;
}

fn moved(r: &Rig, rest: &[Vec3]) -> (usize, f32) {
    let now = r.scene.evaluated(r.mesh, 1.0).unwrap().verts;
    assert_eq!(now.len(), rest.len());
    let n = now.iter().zip(rest).filter(|(a, b)| a.distance(**b) > 1e-3).count();
    let max = now.iter().zip(rest).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
    (n, max)
}

fn rest_world(r: &Rig) -> Vec<Vec3> {
    r.scene.get(r.mesh).unwrap().mesh().unwrap().verts.clone()
}

#[test]
fn rest_pose_does_not_move_the_mesh() {
    for (a, m) in [(Mat4::IDENTITY, Mat4::IDENTITY), (Mat4::from_translation(Vec3::new(3.0, 1.0, 0.0)), Mat4::from_translation(Vec3::new(3.0, 1.0, 0.0)))] {
        let r = rig(a, m);
        let rest = rest_world(&r);
        assert_eq!(moved(&r, &rest).0, 0, "rest pose must be the identity");
    }
}

#[test]
fn posing_an_arm_moves_arm_vertices_and_not_the_legs() {
    let mut r = rig(Mat4::IDENTITY, Mat4::IDENTITY);
    let rest = rest_world(&r);
    pose(&mut r, "UpperArm.L", Vec3::new(0.0, 0.0, 60.0));
    let now = r.scene.evaluated(r.mesh, 1.0).unwrap().verts;
    let (mut arm_moved, mut leg_moved) = (0, 0);
    for (a, b) in now.iter().zip(&rest) {
        if a.distance(*b) > 1e-3 {
            if b.x > 0.3 { arm_moved += 1 } else if b.z < 0.9 { leg_moved += 1 }
        }
    }
    assert!(arm_moved > 4, "the left arm should follow the bone, moved {arm_moved}");
    assert_eq!(leg_moved, 0, "the legs must stay still");
}

#[test]
fn moved_and_rotated_armature_still_deforms() {
    let t = Mat4::from_translation(Vec3::new(5.0, -2.0, 1.0)) * Mat4::from_rotation_z(0.7) * Mat4::from_scale(Vec3::splat(1.5));
    let mut r = rig(t, t);
    let rest = rest_world(&r);
    assert_eq!(moved(&r, &rest).0, 0);
    pose(&mut r, "UpperLeg.R", Vec3::new(40.0, 0.0, 0.0));
    assert!(moved(&r, &rest).0 > 4);
}

#[test]
fn deformation_survives_save_and_reload() {
    let mut r = rig(Mat4::IDENTITY, Mat4::IDENTITY);
    pose(&mut r, "Head", Vec3::new(0.0, 0.0, 45.0));
    let back = Scene::from_json(&r.scene.to_json()).unwrap();
    let a = r.scene.evaluated(r.mesh, 1.0).unwrap().verts;
    let b = back.evaluated(r.mesh, 1.0).unwrap().verts;
    assert_eq!(a, b);
}

#[test]
fn animation_keys_drive_the_deformation() {
    let mut r = rig(Mat4::IDENTITY, Mat4::IDENTITY);
    let i = bone(&r, "LowerArm.R");
    let o = r.scene.get_mut(r.arm).unwrap();
    let path = format!("bone.{i}.rotation.2");
    o.key_props(&[path.as_str()], 1.0, atlas_core::anim::Interp::Linear);
    o.set_prop(&path, 80.0);
    o.key_props(&[path.as_str()], 10.0, atlas_core::anim::Interp::Linear);
    let rest = rest_world(&r);
    r.scene.apply_animation(1.0);
    let m1 = r.scene.evaluated(r.mesh, 1.0).unwrap().verts;
    r.scene.apply_animation(10.0);
    let m10 = r.scene.evaluated(r.mesh, 10.0).unwrap().verts;
    assert_ne!(m1, m10, "frame 1 and 10 must differ");
    assert!(m1.iter().zip(&rest).any(|(a, b)| a.distance(*b) > 1e-3) || m10.iter().zip(&rest).any(|(a, b)| a.distance(*b) > 1e-3));
}

#[test]
fn vertices_added_after_binding_still_follow_the_bones() {
    // Regression: weights are made at binding time; a mesh edited afterwards
    // (extrude, subdivide, applied modifier) has more vertices than weight
    // rows, and the new ones used to stay frozen while the body moved.
    let mut r = rig(Mat4::IDENTITY, Mat4::IDENTITY);
    let extra = {
        let o = r.scene.get_mut(r.mesh).unwrap();
        let ObjKind::Mesh(m) = &mut o.kind else { unreachable!() };
        let m = m.make_mut();
        let first_new = m.verts.len();
        // A loose triangle on the left hand.
        m.verts.extend([Vec3::new(0.7, 0.0, 1.38), Vec3::new(0.7, 0.05, 1.38), Vec3::new(0.7, 0.0, 1.43)]);
        m.faces.push(vec![first_new as u32, first_new as u32 + 1, first_new as u32 + 2]);
        first_new
    };
    let rest = rest_world(&r);
    pose(&mut r, "UpperArm.L", Vec3::new(0.0, 0.0, 60.0));
    let now = r.scene.evaluated(r.mesh, 1.0).unwrap().verts;
    assert!(now[extra].distance(rest[extra]) > 0.1, "new vertex stayed frozen");
}

#[test]
fn every_bone_pose_change_is_visible_in_some_vertex() {
    // For each bone of the standard skeleton, a 30 degree twist on X moves at
    // least one vertex of the rigged dummy, except bones with nothing near
    // them (fingers/toes, which the dummy has no geometry for).
    let r0 = rig(Mat4::IDENTITY, Mat4::IDENTITY);
    let names: Vec<String> = r0.scene.get(r0.arm).unwrap().armature().unwrap().bones.iter().map(|b| b.name.clone()).collect();
    let mut dead = Vec::new();
    for n in &names {
        let mut r = rig(Mat4::IDENTITY, Mat4::IDENTITY);
        let rest = rest_world(&r);
        pose(&mut r, n, Vec3::new(30.0, 0.0, 30.0));
        if moved(&r, &rest).0 == 0 {
            dead.push(n.clone());
        }
    }
    let ok = |n: &str| ["Thumb", "Index", "Middle", "Ring", "Pinky", "Toe", "Hand", "Foot"].iter().any(|p| n.starts_with(p));
    let bad: Vec<_> = dead.iter().filter(|n| !ok(n)).collect();
    assert!(bad.is_empty(), "bones that move nothing: {bad:?}");
}
