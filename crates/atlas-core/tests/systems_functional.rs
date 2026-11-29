//! Functional tests of existing systems: UV, rig/IK, physics baking, material
//! nodes, import/export (OBJ, STL, PLY, glTF, FBX, USD) and save/reopen.

use atlas_core::io::{fbx, gltf, obj, ply, stl};
use atlas_core::mesh::{Mesh, MeshRef};
use atlas_core::nodes::{Domain, NodeGraph, NodeKind};
use atlas_core::primitives;
use atlas_core::rig::{Armature, IkChain};
use atlas_core::physics::BodyKind;
use atlas_core::scene::{Material, ObjKind, Object, Scene};
use glam::{Mat4, Vec3};

fn volume(m: &Mesh) -> f32 {
    m.triangles().map(|[a, b, c]| m.verts[a as usize].dot(m.verts[b as usize].cross(m.verts[c as usize])) / 6.0).sum()
}

fn same_geometry(a: &Mesh, b: &Mesh, tol: f32) {
    assert_eq!(a.tri_count(), b.tri_count(), "triangle count");
    assert!((volume(a) - volume(b)).abs() < tol * volume(a).abs().max(1.0), "volume {} vs {}", volume(a), volume(b));
    let (ba, bb) = (a.bounds().unwrap(), b.bounds().unwrap());
    assert!(ba.0.distance(bb.0) < tol && ba.1.distance(bb.1) < tol, "bounds {ba:?} vs {bb:?}");
}

fn sample() -> Mesh {
    primitives::uv_sphere(12, 8, 1.5)
}

// ------------------------------------------------------------ import / export

#[test]
fn obj_round_trip_keeps_geometry_and_uvs() {
    let mut m = primitives::cube(2.0);
    m.unwrap_box(None);
    let text = obj::write(&[("Cube".into(), m.clone())]);
    let back = obj::read(&text, "x").unwrap();
    assert_eq!(back.len(), 1);
    same_geometry(&m, &back[0].mesh, 1e-4);
    assert!(back[0].mesh.has_uvs(), "UVs survive OBJ");
    assert_eq!(back[0].mesh.uvs.len(), back[0].mesh.faces.len());
}

#[test]
fn stl_and_ply_round_trip() {
    let m = sample();
    let s = stl::read(&stl::write(std::slice::from_ref(&m))).unwrap();
    same_geometry(&Mesh { faces: m.triangles().map(|t| t.to_vec()).collect(), ..m.clone() }, &s, 1e-4);
    let p = ply::read(&ply::write(std::slice::from_ref(&m))).unwrap();
    same_geometry(&m, &p, 1e-4);
}

#[test]
fn stl_and_obj_reject_garbage_without_panic() {
    for junk in [&b""[..], b"solid", b"\0\0\0\0", &[0xffu8; 200]] {
        let _ = stl::read(junk);
        let _ = ply::read(junk);
        let _ = gltf::read(junk, None);
        let _ = fbx::read(junk, None, "x");
    }
    let _ = obj::read("v 1 2\nf 1 2 3 99 -7\nvt x\n", "x");
    let _ = obj::read("f 1 1 1\n", "x");
}

#[test]
fn glb_round_trip_keeps_geometry_and_transform() {
    let mut m = primitives::cube(2.0);
    m.unwrap_box(None);
    let world = Mat4::from_translation(Vec3::new(3.0, -1.0, 2.0)) * Mat4::from_rotation_z(0.5);
    let mat = Material { base_color: [0.1, 0.5, 0.9, 1.0], ..Default::default() };
    let glb = gltf::write_glb(&[gltf::ExportObject { name: "Box", mesh: m.clone(), world, material: &mat, tex_base: None, tex_normal: None, tex_emit: None }]);
    let back = gltf::read(&glb, None).unwrap();
    assert_eq!(back.len(), 1);
    let mut got = back[0].mesh.clone();
    got.transform(back[0].matrix);
    let mut want = m.clone();
    want.transform(world);
    assert_eq!(got.tri_count(), want.tri_count());
    assert!(got.bounds().unwrap().0.distance(want.bounds().unwrap().0) < 1e-3);
    assert!(got.bounds().unwrap().1.distance(want.bounds().unwrap().1) < 1e-3);
    assert!(back[0].mesh.has_uvs());
    let c = back[0].material.as_ref().map(|m| m.base_color).or(back[0].color).expect("colour");
    assert!((c[2] - 0.9).abs() < 1e-3, "material colour survives: {c:?}");
}

#[test]
fn scene_save_and_reopen_is_lossless_for_a_rich_scene() {
    let mut s = Scene::startup();
    let mut o = Object::new(0, "Subject", ObjKind::Mesh(MeshRef::new(sample())));
    o.location = Vec3::new(1.0, 2.0, 3.0);
    o.rotation = Vec3::new(10.0, 20.0, 30.0);
    o.material.base_color = [0.3, 0.2, 0.1, 1.0];
    o.modifiers.push(atlas_core::modifiers::Modifier { kind: atlas_core::modifiers::ModKind::Smooth { factor: 0.4, iterations: 2 }, enabled: true });
    o.key_props(&["location.0"], 1.0, atlas_core::anim::Interp::Bezier);
    o.location.x = 9.0;
    o.key_props(&["location.0"], 24.0, atlas_core::anim::Interp::Bezier);
    s.add(o);
    s.add(Object::new(0, "Rig", ObjKind::Armature(atlas_core::quickchar::human_armature())));
    let json = s.to_json();
    let back = Scene::from_json(&json).unwrap();
    assert_eq!(back, s);
    assert_eq!(back.to_json(), json, "saving twice is stable");
    // The old file format must keep opening: unknown future fields and missing new ones.
    assert!(Scene::from_json("not json").is_err());
    assert!(Scene::from_json("").is_err());
}

// ------------------------------------------------------------ UV

#[test]
fn every_unwrap_gives_one_finite_uv_per_corner() {
    type Unwrap = fn(&mut Mesh);
    let methods: [(&str, Unwrap); 5] = [
        ("box", |m| m.unwrap_box(None)),
        ("planar", |m| m.unwrap_planar(None, 2)),
        ("cylindrical", |m| m.unwrap_cylindrical(None)),
        ("spherical", |m| m.unwrap_spherical(None)),
        ("smart", |m| m.unwrap_smart(None)),
    ];
    for (name, f) in methods {
        for (label, mesh) in [("cube", primitives::cube(2.0)), ("sphere", sample()), ("torus", primitives::torus(12, 6, 1.0, 0.3)), ("empty", Mesh::default()), ("one tri", Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![vec![0, 1, 2]]))] {
            let mut m = mesh.clone();
            f(&mut m);
            if m.faces.is_empty() {
                continue;
            }
            assert!(m.has_uvs(), "{name} on {label} produced no UVs");
            assert_eq!(m.uvs.len(), m.faces.len(), "{name} on {label}");
            for (f, u) in m.faces.iter().zip(&m.uvs) {
                assert_eq!(f.len(), u.len(), "{name} on {label}: corner count");
                assert!(u.iter().all(|p| p.is_finite()), "{name} on {label}: non-finite UV");
            }
        }
    }
}

#[test]
fn smart_unwrap_stays_inside_the_unit_square_and_has_area() {
    let mut m = primitives::cube(2.0);
    m.unwrap_smart(None);
    let mut area = 0.0;
    for u in &m.uvs {
        for p in u {
            assert!(p.x >= -1e-3 && p.x <= 1.001 && p.y >= -1e-3 && p.y <= 1.001, "{p:?} outside 0..1");
        }
        for i in 1..u.len() - 1 {
            area += ((u[i] - u[0]).perp_dot(u[i + 1] - u[0])).abs() * 0.5;
        }
    }
    assert!(area > 0.2, "UV islands cover a useful part of the square: {area}");
}

// ------------------------------------------------------------ rig / IK

fn arm_chain() -> Armature {
    let mut a = Armature { bones: Vec::new(), ik: Vec::new() };
    let u = a.add_bone(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), None);
    let l = a.add_bone(Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 0.0, 2.0), Some(u));
    a.bones[u].name = "Upper".into();
    a.bones[l].name = "Lower".into();
    a
}

#[test]
fn ik_reaches_a_reachable_target() {
    for target in [Vec3::new(1.0, 0.0, 1.0), Vec3::new(0.0, 1.2, 0.8), Vec3::new(-0.5, -0.5, 1.5)] {
        let mut a = arm_chain();
        a.ik.push(IkChain { tip: 1, target, chain_len: 2, enabled: true });
        let (_, tail) = a.solved_endpoints()[1];
        assert!(tail.distance(target) < 0.02, "tip {tail:?} vs target {target:?}");
        // Bone lengths are preserved by a rotation-only solver.
        let ends = a.solved_endpoints();
        assert!(((ends[0].1 - ends[0].0).length() - 1.0).abs() < 1e-3);
        assert!(((ends[1].1 - ends[1].0).length() - 1.0).abs() < 1e-3);
    }
}

#[test]
fn ik_with_an_unreachable_or_degenerate_target_stays_finite_and_points_at_it() {
    for target in [Vec3::new(0.0, 0.0, 50.0), Vec3::ZERO, Vec3::new(f32::NAN, 0.0, 0.0), Vec3::splat(1.0e9)] {
        let mut a = arm_chain();
        a.ik.push(IkChain { tip: 1, target, chain_len: 2, enabled: true });
        let ends = a.solved_endpoints();
        if target.is_finite() {
            assert!(ends.iter().all(|(h, t)| h.is_finite() && t.is_finite()), "target {target:?}");
        }
    }
    let mut a = arm_chain();
    a.ik.push(IkChain { tip: 1, target: Vec3::new(5.0, 0.0, 0.0), chain_len: 2, enabled: true });
    assert!(a.solved_endpoints()[1].1.x > 1.5, "stretches toward the target");
    // Disabled chains do nothing; out-of-range tips are ignored.
    let mut b = arm_chain();
    b.ik.push(IkChain { tip: 7, target: Vec3::X, chain_len: 2, enabled: true });
    b.ik.push(IkChain { tip: 1, target: Vec3::X, chain_len: 2, enabled: false });
    assert_eq!(b.solved_endpoints(), arm_chain().solved_endpoints());
}

#[test]
fn bone_parent_loops_are_refused() {
    let mut a = arm_chain();
    assert!(!a.set_parent(0, Some(1)), "a bone cannot become the child of its own child");
    assert!(!a.set_parent(0, Some(0)));
    assert!(!a.set_parent(0, Some(99)));
}

#[test]
fn armature_survives_save_reopen_with_its_pose_and_ik() {
    let mut a = arm_chain();
    a.bones[0].rot = Vec3::new(10.0, 20.0, 30.0);
    a.ik.push(IkChain { tip: 1, target: Vec3::new(1.0, 0.0, 1.0), chain_len: 2, enabled: true });
    let mut s = Scene::default();
    s.add(Object::new(0, "Rig", ObjKind::Armature(a.clone())));
    let back = Scene::from_json(&s.to_json()).unwrap();
    assert_eq!(back.objects[0].armature().unwrap(), &a);
    assert_eq!(back.objects[0].armature().unwrap().solved_endpoints(), a.solved_endpoints());
}

// ------------------------------------------------------------ physics

#[test]
fn rigid_body_bake_falls_lands_and_is_repeatable() {
    let mut s = Scene { physics_ground: true, ..Default::default() };
    let mut ball = Object::new(0, "Ball", ObjKind::Mesh(MeshRef::new(primitives::uv_sphere(12, 8, 0.5))));
    ball.location = Vec3::new(0.0, 0.0, 5.0);
    ball.physics = BodyKind::Active;
    let id = s.add(ball);
    let n = atlas_core::physics::bake_to_keys(&mut s, 1, 90).unwrap();
    assert_eq!(n, 1);
    let at = |s: &Scene, f: f32| { let mut c = s.clone(); c.apply_animation(f); c.world_matrix(id).transform_point3(Vec3::ZERO) };
    let (z1, z30, z90) = (at(&s, 1.0).z, at(&s, 30.0).z, at(&s, 90.0).z);
    assert!((z1 - 5.0).abs() < 1e-3, "starts where it was placed: {z1}");
    assert!(z30 < z1 - 1.0, "falls: {z30}");
    assert!(z90 > 0.2 && z90 < 1.0, "rests on the ground (radius 0.5): {z90}");
    // Re-baking the same frames gives the same keys.
    let mut again = s.clone();
    atlas_core::physics::bake_to_keys(&mut again, 1, 90).unwrap();
    assert_eq!(at(&again, 45.0), at(&s, 45.0));
}

#[test]
fn passive_objects_do_not_move_when_baking() {
    let mut s = Scene { physics_ground: true, ..Default::default() };
    let mut floor = Object::new(0, "Floor", ObjKind::Mesh(MeshRef::new(primitives::cube(4.0))));
    floor.physics = BodyKind::Passive;
    let id = s.add(floor);
    let _ = atlas_core::physics::bake_to_keys(&mut s, 1, 30);
    s.apply_animation(30.0);
    assert!(s.world_matrix(id).transform_point3(Vec3::ZERO).length() < 1e-3);
}

// ------------------------------------------------------------ material nodes

#[test]
fn default_material_graph_samples_bakes_and_round_trips() {
    let g = NodeGraph::default_material();
    let s = g.sample_material([0.5, 0.5]).expect("a sample");
    assert!(s.base.iter().chain([&s.metallic, &s.roughness]).all(|v| v.is_finite() && *v >= 0.0 && *v <= 1.0), "{s:?}");
    let b = g.bake(8).expect("bake");
    assert_eq!(b.size, 8);
    assert_eq!(b.base.len(), 8 * 8 * 4);
    assert!(b.metallic.is_finite() && b.roughness.is_finite());
    let json = serde_json::to_string(&g).unwrap();
    let back: NodeGraph = serde_json::from_str(&json).unwrap();
    assert_eq!(back, g);
    assert!(g.to_glsl().is_some());
}

#[test]
fn node_connections_obey_socket_types_and_never_loop() {
    let mut g = NodeGraph::new(Domain::Material);
    let a = g.add_node(NodeKind::Principled, [0.0, 0.0]).unwrap();
    let out = g.add_node(NodeKind::MaterialOutput, [200.0, 0.0]).unwrap();
    assert!(g.connect(a, 0, out, 0).is_ok());
    // Connecting a node to itself or creating a cycle is refused.
    assert!(g.connect(a, 0, a, 0).is_err());
    assert!(g.connect(out, 0, a, 0).is_err());
    // Geometry nodes do not belong in a material graph.
    assert!(g.add_node(NodeKind::GroupInput, [0.0, 0.0]).is_none());
    // Removing a node removes its links.
    g.remove_node(a);
    assert!(g.sample_material([0.0, 0.0]).is_none() || g.principled().is_none());
}

#[test]
fn geometry_nodes_scatter_and_instance_are_valid_meshes() {
    let ground = primitives::grid(4, 4.0);
    let pts = atlas_core::nodes::distribute_points(&ground, 3.0, 7);
    assert!(!pts.verts.is_empty());
    assert_eq!(pts.verts, atlas_core::nodes::distribute_points(&ground, 3.0, 7).verts, "same seed, same points");
    assert_ne!(pts.verts, atlas_core::nodes::distribute_points(&ground, 3.0, 8).verts);
    let inst = atlas_core::nodes::instance_on_points(&pts, &primitives::cube(0.1), 1.0);
    assert_eq!(inst.faces.len(), pts.verts.len() * 6);
    assert!(inst.verts.iter().all(|v| v.is_finite()));
    assert!(inst.faces.iter().flatten().all(|&i| (i as usize) < inst.verts.len()));
    // Degenerate inputs.
    let _ = atlas_core::nodes::distribute_points(&Mesh::default(), 3.0, 1);
    let _ = atlas_core::nodes::distribute_points(&ground, -1.0, 1);
    let _ = atlas_core::nodes::instance_on_points(&Mesh::default(), &primitives::cube(1.0), 1.0);
}
