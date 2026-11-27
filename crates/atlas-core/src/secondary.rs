//! Issue #22: bounded, start-frame replay; never carries state between samples.
use crate::{
    rig::Armature,
    scene::{ObjId, Scene},
    sim::{CacheKind, SimCache},
};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::Arc};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spring {
    pub stiffness: f32,
    pub damping: f32,
    pub gravity: f32,
}
impl Default for Spring {
    fn default() -> Self {
        Self {
            stiffness: 40.0,
            damping: 0.2,
            gravity: 1.0,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cloth {
    pub pins: Vec<usize>,
    pub stiffness: f32,
    pub damping: f32,
    pub gravity: f32,
}
impl Default for Cloth {
    fn default() -> Self {
        Self {
            pins: vec![0],
            stiffness: 0.9,
            damping: 0.1,
            gravity: 1.0,
        }
    }
}
/// Local-space segment; coincident ends make a sphere. Transforms follow animation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Capsule {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
}
impl Default for Capsule {
    fn default() -> Self {
        Self {
            a: Vec3::ZERO,
            b: Vec3::Z,
            radius: 0.5,
        }
    }
}
const MAX_VERTS: usize = 2000;
const MAX_STEPS: usize = 14400;
fn unit(x: f32, default: f32) -> f32 {
    if x.is_finite() {
        x.clamp(0.0, 1.0)
    } else {
        default
    }
}
fn collide(p: &mut Vec3, scene: &Scene) {
    for o in &scene.objects {
        if let Some(c) = &o.sim.secondary_collider {
            let w = scene.world_matrix(o.id);
            let a = w.transform_point3(c.a);
            let b = w.transform_point3(c.b);
            let r = c.radius.clamp(0.0, 100.0)
                * w.to_scale_rotation_translation().0.abs().max_element();
            let ab = b - a;
            let q = a + ab * ((*p - a).dot(ab) / ab.length_squared().max(1e-10)).clamp(0.0, 1.0);
            let d = *p - q;
            if d.length_squared() < r * r {
                *p = q + d.normalize_or(Vec3::X) * r;
            }
        }
    }
    if scene.physics_ground {
        p.z = p.z.max(0.0);
    }
}
fn schedule(scene: &Scene, frame: f32) -> Result<(usize, f32), String> {
    let fps = scene.fps.clamp(1, 240) as f32;
    let dt = 1.0 / (fps * (120.0 / fps).ceil());
    let seconds = (frame.clamp(
        scene.frame_start as f32,
        scene.frame_end.max(scene.frame_start) as f32,
    ) - scene.frame_start as f32)
        / fps;
    let steps = (seconds / dt).ceil() as usize;
    if steps > MAX_STEPS {
        return Err("Secondary simulation exceeds 14400 substeps".into());
    }
    Ok((steps, dt))
}
/// Animated targets are always derived from the unmodified source, including IK.
pub fn spring_pose(scene: &Scene, id: ObjId, frame: f32) -> Result<Armature, String> {
    let source = scene
        .get(id)
        .and_then(|o| o.armature())
        .ok_or("Select an armature")?;
    let (steps, dt) = schedule(scene, frame)?;
    if source.bones.len() > 256 {
        return Err("Spring bone limit is 256".into());
    }
    let mut posed = scene.clone();
    posed.apply_animation(scene.frame_start as f32);
    let initial = posed.get(id).unwrap().armature().unwrap();
    let w = posed.world_matrix(id);
    let mut tips: Vec<Vec3> = initial
        .solved_endpoints()
        .iter()
        .map(|(_, t)| w.transform_point3(*t))
        .collect();
    let mut prev = tips.clone();
    let mut result = initial.clone();
    // Depth order preserves chains even when parents follow children in storage.
    let mut order: Vec<usize> = (0..source.bones.len()).collect();
    order.sort_by_key(|&i| {
        (0..source.bones.len())
            .filter(|&p| source.is_ancestor(p, i))
            .count()
    });
    for step in 1..=steps {
        let f = (scene.frame_start as f32 + step as f32 * dt * scene.fps.clamp(1, 240) as f32)
            .min(frame);
        posed.apply_animation(f);
        let w = posed.world_matrix(id);
        result = posed.get(id).unwrap().armature().unwrap().clone();
        // Capture solved IK rotations before spring constraints.
        let solved = result.solved_globals();
        for &i in &order {
            let parent = result.bones[i]
                .parent
                .map(|p| solved[p])
                .unwrap_or(glam::Mat4::IDENTITY);
            result.bones[i].set_quat(
                (parent.inverse() * solved[i])
                    .to_scale_rotation_translation()
                    .1,
            );
        }
        result.ik.clear();
        for &i in &order {
            let Some(p) = source.bones[i].spring.as_ref() else {
                continue;
            };
            let g = result.pose_globals();
            let m = w * g[i];
            let head = m.transform_point3(Vec3::ZERO);
            let target = m.transform_point3(source.bones[i].tail - source.bones[i].head);
            let len = target.distance(head);
            let stiffness = if p.stiffness.is_finite() {
                p.stiffness.clamp(0.0, 200.0)
            } else {
                40.0
            };
            let gravity = if p.gravity.is_finite() {
                p.gravity.clamp(-10.0, 10.0)
            } else {
                1.0
            };
            let next = tips[i]
                + (tips[i] - prev[i]) * (1.0 - unit(p.damping, 0.2)).powf(dt * 60.0)
                + ((target - tips[i]) * stiffness + scene.gravity * gravity) * dt * dt;
            prev[i] = tips[i];
            tips[i] =
                head + (next - head).normalize_or((target - head).normalize_or(Vec3::Z)) * len;
            // Rotate about the existing head; loc, scale, rest and hierarchy stay intact.
            let local = m
                .inverse()
                .transform_vector3(tips[i] - head)
                .normalize_or(Vec3::Z);
            let rest = (source.bones[i].tail - source.bones[i].head).normalize_or(Vec3::Z);
            let q = result.bones[i].quat() * Quat::from_rotation_arc(rest, local);
            result.bones[i].set_quat(q);
        }
    }
    Ok(result)
}

pub fn cloth_vertices(scene: &Scene, id: ObjId, frame: f32) -> Result<Vec<Vec3>, String> {
    let o = scene.get(id).ok_or("Missing cloth")?;
    let p = o.sim.cloth.as_ref().ok_or("Select cloth")?;
    let mesh = o.mesh().ok_or("Cloth requires a mesh")?;
    if o.skin.is_some() || o.sim.soft.is_some() || o.sim.fluid.is_some() {
        return Err("Cloth requires a separate unskinned mesh without soft body or fluid".into());
    }
    if mesh.verts.len() > MAX_VERTS {
        return Err("Cloth limit is 2000 vertices".into());
    }
    let (steps, dt) = schedule(scene, frame)?;
    let mut posed = scene.clone();
    posed.apply_animation(scene.frame_start as f32);
    let world = posed.world_matrix(id);
    if !world.is_finite() || world.determinant().abs() < 1e-8 {
        return Err("Cloth transform must be invertible".into());
    }
    let rest: Vec<Vec3> = mesh
        .verts
        .iter()
        .map(|v| world.transform_point3(*v))
        .collect();
    let mut x = rest.clone();
    let mut prev = x.clone();
    let pins: BTreeSet<usize> = p.pins.iter().copied().filter(|&i| i < x.len()).collect();
    let mut edges = BTreeSet::new();
    for f in &mesh.faces {
        for i in 0..f.len() {
            for j in i + 1..f.len() {
                let (a, b) = crate::mesh::ekey(f[i], f[j]);
                if (b as usize) < x.len() {
                    edges.insert((a as usize, b as usize));
                }
            }
        }
    }
    let edges: Vec<_> = edges
        .into_iter()
        .map(|(a, b)| (a, b, rest[a].distance(rest[b])))
        .collect();
    for step in 1..=steps {
        let f = (scene.frame_start as f32 + step as f32 * dt * scene.fps.clamp(1, 240) as f32)
            .min(frame);
        posed.apply_animation(f);
        let w = posed.world_matrix(id);
        for i in 0..x.len() {
            let old = x[i];
            if pins.contains(&i) {
                x[i] = w.transform_point3(mesh.verts[i]);
            } else {
                x[i] = old
                    + (old - prev[i]) * (1.0 - unit(p.damping, 0.1)).powf(dt * 60.0)
                    + scene.gravity * p.gravity.clamp(-10.0, 10.0) * dt * dt;
            }
            prev[i] = old;
        }
        for _ in 0..8 {
            for &(a, b, len) in &edges {
                let d = x[b] - x[a];
                let l = d.length();
                let wa = if pins.contains(&a) { 0.0 } else { 1.0 };
                let wb = if pins.contains(&b) { 0.0 } else { 1.0 };
                if l > 1e-8 && wa + wb > 0.0 {
                    let c = d * ((l - len) / l * unit(p.stiffness, 0.9) / (wa + wb));
                    x[a] += c * wa;
                    x[b] -= c * wb;
                }
            }
            for (i, v) in x.iter_mut().enumerate() {
                if !pins.contains(&i) {
                    collide(v, &posed);
                }
            }
        }
    }
    let inv = posed.world_matrix(id).inverse();
    if x.iter().any(|v| !v.is_finite()) {
        return Err("Nonfinite cloth result".into());
    }
    Ok(x.into_iter().map(|v| inv.transform_point3(v)).collect())
}

/// Build all results before adding any copies. The source scene is never edited.
pub fn bake_copies(scene: &mut Scene) -> Result<Vec<ObjId>, String> {
    let count = scene.frame_end as i64 - scene.frame_start as i64 + 1;
    if !(1..=600).contains(&count) {
        return Err("Bake range must contain 1 to 600 frames".into());
    }
    let mut copies = Vec::new();
    for o in &scene.objects {
        let spring = o
            .armature()
            .is_some_and(|a| a.bones.iter().any(|b| b.spring.is_some()));
        if !spring && o.sim.cloth.is_none() {
            continue;
        }
        let mut copy = o.clone();
        copy.name = format!("{} · Secondary Bake", o.name);
        if spring {
            for f in scene.frame_start..=scene.frame_end {
                let a = spring_pose(scene, o.id, f as f32)?;
                for (i, b) in a.bones.iter().enumerate() {
                    for axis in 0..3 {
                        copy.action
                            .curves
                            .entry(format!("bone.{i}.rotation.{axis}"))
                            .or_default()
                            .insert(f as f32, b.rot[axis], crate::anim::Interp::Linear);
                    }
                }
            }
            for b in &mut copy.armature_mut().unwrap().bones {
                b.spring = None;
            }
            copy.armature_mut().unwrap().ik.clear();
        } else {
            let mut data = Vec::new();
            for f in scene.frame_start..=scene.frame_end {
                data.extend(
                    cloth_vertices(scene, o.id, f as f32)?
                        .into_iter()
                        .flat_map(|v| v.to_array()),
                );
            }
            copy.sim.cloth = None;
            copy.sim.cache = Some(SimCache {
                kind: CacheKind::Verts,
                start: scene.frame_start,
                n: o.mesh().unwrap().verts.len() as u32,
                size: 0.0,
                data: Arc::new(data),
            });
        }
        copies.push((o.id, copy));
    }
    if copies.is_empty() {
        return Err("No spring bones or cloth".into());
    }
    let mut ids = Vec::new();
    for (source, copy) in copies {
        let id = scene.add(copy);
        ids.push(id);
        let skins: Vec<_> = scene
            .objects
            .iter()
            .filter(|o| o.skin.as_ref().is_some_and(|s| s.armature == source))
            .cloned()
            .collect();
        for mut skin in skins {
            skin.name = format!("{} · Secondary Bake", skin.name);
            skin.skin.as_mut().unwrap().armature = id;
            ids.push(scene.add(skin));
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        mesh::{Mesh, MeshRef},
        rig::Bone,
        scene::{ObjKind, Object},
    };
    fn fixture() -> (Scene, ObjId, ObjId) {
        let mut s = Scene {
            frame_start: 3,
            frame_end: 15,
            ..Default::default()
        };
        let mesh = Mesh::new(
            vec![
                Vec3::new(-1.0, 0.0, 2.0),
                Vec3::new(1.0, 0.0, 2.0),
                Vec3::new(1.0, 0.0, 1.0),
                Vec3::new(-1.0, 0.0, 1.0),
            ],
            vec![vec![0, 1, 2, 3]],
        );
        let mut o = Object::new(0, "Cloth", ObjKind::Mesh(MeshRef::new(mesh)));
        o.sim.cloth = Some(Cloth {
            pins: vec![0, 1],
            ..Default::default()
        });
        let c = s.add(o);
        let mut a = Armature::new();
        a.bones[0].tail = Vec3::X;
        a.bones[0].spring = Some(Spring::default());
        let mut b = Bone::new("child", Vec3::X, Vec3::X * 2.0);
        b.parent = Some(0);
        b.spring = Some(Spring::default());
        a.bones.push(b);
        let mut o = Object::new(0, "Spring", ObjKind::Armature(a));
        o.location.z = 3.0;
        let r = s.add(o);
        (s, c, r)
    }
    #[test]
    fn replay_initial_interior_end_out_of_order_and_finite() {
        let (s, c, r) = fixture();
        let original = s.clone();
        for frame in [3.0, 9.0, 15.0, 6.5, 15.0, 3.0, 9.0] {
            let a = cloth_vertices(&s, c, frame).unwrap();
            let b = cloth_vertices(&s, c, frame).unwrap();
            assert_eq!(a, b);
            let mesh = s.get(c).unwrap().mesh().unwrap();
            assert_eq!(&a[..2], &mesh.verts[..2]);
            assert!(a.iter().all(|p| p.is_finite()));
            assert_eq!(s.evaluated(c, frame).unwrap().verts, a);
            assert_eq!(s.evaluated_mesh(c, frame).unwrap().verts, a);
            let arm = spring_pose(&s, r, frame).unwrap();
            assert_eq!(arm, spring_pose(&s, r, frame).unwrap());
            let ends = arm.posed_endpoints();
            assert!((ends[0].1 - ends[1].0).length() < 1e-5);
            for (h, t) in ends {
                assert!(h.is_finite() && t.is_finite());
                assert!((h.distance(t) - 1.0).abs() < 1e-4);
            }
        }
        assert_eq!(s, original);
        assert_eq!(
            cloth_vertices(&s, c, 3.0).unwrap(),
            s.get(c).unwrap().mesh().unwrap().verts
        );
    }
    #[test]
    fn spring_rest_and_long_run_stability() {
        let (mut s, _, r) = fixture();
        s.frame_end = 120;
        s.gravity = Vec3::ZERO;
        assert_eq!(
            spring_pose(&s, r, 120.0).unwrap().posed_endpoints(),
            s.get(r).unwrap().armature().unwrap().posed_endpoints()
        );
        s.gravity = Vec3::new(0.0, 0.0, -9.81);
        for f in [30.0, 60.0, 120.0] {
            for (h, t) in spring_pose(&s, r, f).unwrap().posed_endpoints() {
                assert!(t.is_finite());
                assert!((h.distance(t) - 1.0).abs() < 1e-4);
            }
        }
    }
    #[test]
    fn sphere_capsule_floor_and_pins() {
        let (mut s, c, _) = fixture();
        let mut obstacle = Object::new(0, "Collider", ObjKind::Empty);
        obstacle.sim.secondary_collider = Some(Capsule {
            a: Vec3::new(0.0, 0.0, 1.0),
            b: Vec3::new(0.0, 0.0, 1.0),
            radius: 1.0,
        });
        let id = s.add(obstacle);
        for capsule in [false, true] {
            if capsule {
                s.get_mut(id)
                    .unwrap()
                    .sim
                    .secondary_collider
                    .as_mut()
                    .unwrap()
                    .b
                    .z = 2.0;
            }
            let shape = s.get(id).unwrap().sim.secondary_collider.as_ref().unwrap();
            for frame in [6.0, 10.0, 15.0] {
                for p in cloth_vertices(&s, c, frame).unwrap().into_iter().skip(2) {
                    let ab = shape.b - shape.a;
                    let q = shape.a
                        + ab * ((p - shape.a).dot(ab) / ab.length_squared().max(1e-10))
                            .clamp(0.0, 1.0);
                    assert!(p.distance(q) >= shape.radius - 1e-5);
                    assert!(p.z >= 0.0);
                }
            }
        }
        let mut p = Vec3::new(10.0, 10.0, -5.0);
        collide(&mut p, &s);
        assert_eq!(p.z, 0.0);
        let mut p = s
            .get(id)
            .unwrap()
            .sim
            .secondary_collider
            .as_ref()
            .unwrap()
            .a;
        collide(&mut p, &s);
        assert!(p.is_finite());
    }
    #[test]
    fn bake_copies_source_equality_reopen_undo_and_sample_match() {
        let (mut s, c, r) = fixture();
        let before = s.clone();
        let mut h = crate::history::History::default();
        h.push(s.clone(), "Bake");
        let ids = bake_copies(&mut s).unwrap();
        assert_eq!(ids.len(), 2);
        assert_eq!(s.get(c), before.get(c));
        assert_eq!(s.get(r), before.get(r));
        let back = Scene::from_json(&s.to_json()).unwrap();
        assert_eq!(s, back);
        for f in [3.0, 8.0, 15.0] {
            assert_eq!(
                back.get(ids[0]).unwrap().soft_verts(f).unwrap(),
                cloth_vertices(&before, c, f).unwrap()
            );
            let mut posed = back.clone();
            posed.apply_animation(f);
            let a = posed.get(ids[1]).unwrap().armature().unwrap();
            let expected = spring_pose(&before, r, f).unwrap();
            for (actual, want) in a.posed_endpoints().iter().zip(expected.posed_endpoints()) {
                assert!(actual.1.distance(want.1) < 1e-4);
            }
        }
        assert_eq!(h.undo(&s).unwrap().0, before);
    }
    #[test]
    fn limits_and_old_defaults() {
        let (mut s, c, r) = fixture();
        s.frame_end = 100000;
        assert!(cloth_vertices(&s, c, 100000.0).is_err());
        assert!(spring_pose(&s, r, 100000.0).is_err());
        let before = s.clone();
        assert!(bake_copies(&mut s).is_err());
        assert_eq!(s, before);
        assert_eq!(
            serde_json::from_str::<Cloth>("{}").unwrap(),
            Cloth::default()
        );
        assert!(serde_json::from_str::<crate::sim::ObjSim>("{}")
            .unwrap()
            .cloth
            .is_none());
    }
}
