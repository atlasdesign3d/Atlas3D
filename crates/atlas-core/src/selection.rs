//! Advanced object selection: same kind / colour / name, isolate, saved
//! selection sets and "drop onto surface". Pure scene logic (no GUI), so it
//! is covered by unit tests and shared by menus, search and touch buttons.

use crate::mesh::{fast_set_with_capacity, ray_tri};
use crate::scene::{ObjId, ObjKind, Object, Scene};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::mem::discriminant;

/// A named group of objects saved in the project.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SelSet {
    pub name: String,
    pub ids: Vec<ObjId>,
}

/// Lights and cameras stay visible when isolating (as in the original app).
fn keeps_visible(k: &ObjKind) -> bool {
    matches!(k, ObjKind::Light(_) | ObjKind::Camera(_))
}

#[inline]
fn obj_pickable(scene: &Scene, o: &Object) -> bool {
    scene.is_obj_visible(o) && !o.locked
}

fn pickable(scene: &Scene, id: ObjId) -> bool {
    scene.get(id).is_some_and(|o| obj_pickable(scene, o))
}

/// Visible, unlocked objects of the same kind as `id` (lights: same light type).
pub fn same_kind(scene: &Scene, id: ObjId) -> Vec<ObjId> {
    let Some(r) = scene.get(id) else { return Vec::new() };
    let r_disc = discriminant(&r.kind);
    let r_name = r.kind_name();
    scene
        .objects
        .iter()
        .filter(|o| obj_pickable(scene, o) && discriminant(&o.kind) == r_disc && o.kind_name() == r_name)
        .map(|o| o.id)
        .collect()
}

/// Visible, unlocked objects with the same base colour (sum of channel
/// differences < 0.02) as `id`.
pub fn same_color(scene: &Scene, id: ObjId) -> Vec<ObjId> {
    let Some(r) = scene.get(id) else { return Vec::new() };
    let c = r.material.base_color;
    scene
        .objects
        .iter()
        .filter(|o| {
            obj_pickable(scene, o)
                && (o.material.base_color[0] - c[0]).abs()
                    + (o.material.base_color[1] - c[1]).abs()
                    + (o.material.base_color[2] - c[2]).abs()
                    < 0.02
        })
        .map(|o| o.id)
        .collect()
}

/// Objects whose name contains `query` (case-insensitive). Empty query: none.
pub fn by_name(scene: &Scene, query: &str) -> Vec<ObjId> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    scene
        .objects
        .iter()
        .filter(|o| obj_pickable(scene, o) && o.name.to_lowercase().contains(&q))
        .map(|o| o.id)
        .collect()
}

/// Isolate: hide everything except `keep` (lights and cameras stay). The ids
/// hidden are remembered so [`end_isolate`] restores exactly those. Returns
/// how many objects were hidden.
pub fn isolate(scene: &mut Scene, keep: &[ObjId]) -> usize {
    let keep_set = (keep.len() > 16).then(|| {
        let mut s = fast_set_with_capacity(keep.len());
        s.extend(keep.iter().copied());
        s
    });
    let mut hidden = Vec::new();
    for o in &mut scene.objects {
        let kept = match &keep_set {
            Some(s) => s.contains(&o.id),
            None => keep.contains(&o.id),
        };
        if o.visible && !kept && !keeps_visible(&o.kind) {
            o.visible = false;
            hidden.push(o.id);
        }
    }
    let n = hidden.len();
    scene.isolated_hidden = hidden;
    n
}

/// Bring back what [`isolate`] hid. Returns how many objects came back.
pub fn end_isolate(scene: &mut Scene) -> usize {
    let ids = std::mem::take(&mut scene.isolated_hidden);
    let mut n = 0;
    if ids.len() > 16 {
        let mut set = fast_set_with_capacity(ids.len());
        set.extend(ids);
        for o in &mut scene.objects {
            if !o.visible && set.contains(&o.id) {
                o.visible = true;
                n += 1;
            }
        }
    } else {
        for id in ids {
            if let Some(o) = scene.get_mut(id) {
                if !o.visible {
                    o.visible = true;
                    n += 1;
                }
            }
        }
    }
    n
}

/// Save (or replace by name) a selection set.
pub fn save_set(scene: &mut Scene, name: &str, ids: &[ObjId]) -> bool {
    let name = name.trim();
    if name.is_empty() || ids.is_empty() {
        return false;
    }
    scene.sel_sets.retain(|s| s.name != name);
    scene.sel_sets.push(SelSet { name: name.to_string(), ids: ids.to_vec() });
    true
}

/// Ids of a saved set that still exist and can be picked.
pub fn set_members(scene: &Scene, index: usize) -> Vec<ObjId> {
    scene.sel_sets.get(index).map(|s| s.ids.iter().copied().filter(|&i| pickable(scene, i)).collect()).unwrap_or_default()
}

/// World-space bounds of an object's mesh.
fn world_bounds(scene: &Scene, id: ObjId) -> Option<(Vec3, Vec3)> {
    let m = scene.get(id)?.mesh()?;
    let w = scene.world_matrix(id);
    let mut it = m.verts.iter().map(|&v| w.transform_point3(v));
    let first = it.next()?;
    Some(it.fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v))))
}

/// How far (world Z) `id` must move to rest on what is under it: the highest
/// surface of another visible mesh below the object's lowest point, else the
/// ground (z = 0) when the scene has one. `None`: nothing below.
pub fn drop_delta(scene: &Scene, id: ObjId, moving: &[ObjId]) -> Option<f32> {
    let (lo, hi) = world_bounds(scene, id)?;
    let origin = Vec3::new((lo.x + hi.x) * 0.5, (lo.y + hi.y) * 0.5, lo.z + 0.001);
    let down = Vec3::NEG_Z;
    let mut best = if scene.physics_ground { Some(0.0f32) } else { None };
    for o in &scene.objects {
        if moving.contains(&o.id) || !scene.is_obj_visible(o) {
            continue;
        }
        let Some(m) = o.mesh() else { continue };
        let Some((mlo, mhi)) = m.bounds() else { continue };
        let w = scene.world_matrix(o.id);
        // Quick world AABB reject using the 8 local-box corners before testing triangles.
        let mut wlo = Vec3::splat(f32::MAX);
        let mut whi = Vec3::splat(f32::MIN);
        for sx in [mlo.x, mhi.x] {
            for sy in [mlo.y, mhi.y] {
                for sz in [mlo.z, mhi.z] {
                    let c = w.transform_point3(Vec3::new(sx, sy, sz));
                    wlo = wlo.min(c);
                    whi = whi.max(c);
                }
            }
        }
        if origin.x < wlo.x - 1e-4
            || origin.x > whi.x + 1e-4
            || origin.y < wlo.y - 1e-4
            || origin.y > whi.y + 1e-4
            || wlo.z > origin.z
            || best.is_some_and(|b| whi.z <= b)
        {
            continue;
        }
        // Transform ray into mesh-local space once when matrix is well-conditioned.
        let det = w.determinant().abs();
        if det > 1e-9 && det < 1e9 {
            let inv = w.inverse();
            let lo_o = inv.transform_point3(origin);
            let lo_d = inv.transform_vector3(down);
            for f in &m.faces {
                if f.len() < 3 {
                    continue;
                }
                let a = m.verts[f[0] as usize];
                for k in 1..f.len() - 1 {
                    if let Some(t) = ray_tri(lo_o, lo_d, a, m.verts[f[k] as usize], m.verts[f[k + 1] as usize]) {
                        let z = origin.z - t;
                        if best.is_none_or(|b| z > b) {
                            best = Some(z);
                        }
                    }
                }
            }
        } else {
            for f in &m.faces {
                if f.len() < 3 {
                    continue;
                }
                let a = w.transform_point3(m.verts[f[0] as usize]);
                for k in 1..f.len() - 1 {
                    let b = w.transform_point3(m.verts[f[k] as usize]);
                    let c = w.transform_point3(m.verts[f[k + 1] as usize]);
                    if let Some(t) = ray_tri(origin, down, a, b, c) {
                        let z = origin.z - t;
                        if best.is_none_or(|b| z > b) {
                            best = Some(z);
                        }
                    }
                }
            }
        }
    }
    best.map(|z| z - lo.z)
}

/// Drop every object of `ids` onto the surface below it. Returns how many moved.
pub fn drop_to_surface(scene: &mut Scene, ids: &[ObjId]) -> usize {
    let deltas: Vec<(ObjId, f32)> =
        ids.iter().filter_map(|&i| drop_delta(scene, i, ids).filter(|d| d.abs() > 1e-5).map(|d| (i, d))).collect();
    let mut n = 0;
    for (id, dz) in deltas {
        let parent = scene.get(id).and_then(|o| o.parent).filter(|p| scene.get(*p).is_some());
        let local = match parent {
            Some(p) => scene.world_matrix(p).inverse().transform_vector3(Vec3::new(0.0, 0.0, dz)),
            None => Vec3::new(0.0, 0.0, dz),
        };
        if let Some(o) = scene.get_mut(id) {
            o.location += local;
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::MeshRef;
    use crate::scene::Object;

    fn cube(scene: &mut Scene, name: &str, at: Vec3, color: [f32; 4]) -> ObjId {
        let mut o = Object::new(0, name, ObjKind::Mesh(MeshRef::new(crate::primitives::cube(1.0))));
        o.location = at;
        o.material.base_color = color;
        scene.add(o)
    }

    #[test]
    fn kind_color_and_name() {
        let mut s = Scene { physics_ground: false, ..Default::default() };
        let a = cube(&mut s, "Red Box", Vec3::ZERO, [1.0, 0.0, 0.0, 1.0]);
        let b = cube(&mut s, "Red Crate", Vec3::X * 3.0, [1.0, 0.01, 0.0, 1.0]);
        let c = cube(&mut s, "Blue", Vec3::X * 6.0, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(same_kind(&s, a), vec![a, b, c]);
        assert_eq!(same_color(&s, a), vec![a, b]);
        assert_eq!(by_name(&s, "  CRATE "), vec![b]);
        assert!(by_name(&s, "").is_empty());
        s.get_mut(c).unwrap().locked = true;
        assert_eq!(same_kind(&s, a), vec![a, b]);
    }

    #[test]
    fn isolate_restores_only_what_it_hid() {
        let mut s = Scene::default();
        let a = cube(&mut s, "A", Vec3::ZERO, [1.0; 4]);
        let b = cube(&mut s, "B", Vec3::X * 3.0, [1.0; 4]);
        let c = cube(&mut s, "C", Vec3::X * 6.0, [1.0; 4]);
        s.get_mut(c).unwrap().visible = false; // hidden by the user before
        assert_eq!(isolate(&mut s, &[a]), 1);
        assert!(!s.get(b).unwrap().visible);
        assert_eq!(end_isolate(&mut s), 1);
        assert!(s.get(b).unwrap().visible);
        assert!(!s.get(c).unwrap().visible, "user-hidden object stays hidden");
        assert_eq!(end_isolate(&mut s), 0);
    }

    #[test]
    fn sets_roundtrip_and_survive_json() {
        let mut s = Scene::default();
        let a = cube(&mut s, "A", Vec3::ZERO, [1.0; 4]);
        let b = cube(&mut s, "B", Vec3::X * 3.0, [1.0; 4]);
        assert!(!save_set(&mut s, "  ", &[a]));
        assert!(save_set(&mut s, "Pair", &[a, b]));
        assert!(save_set(&mut s, "Pair", &[a])); // replaced, not duplicated
        assert_eq!(s.sel_sets.len(), 1);
        let json = serde_json::to_string(&s).unwrap();
        let back: Scene = serde_json::from_str(&json).unwrap();
        assert_eq!(set_members(&back, 0), vec![a]);
        s.objects.retain(|o| o.id != a);
        assert!(set_members(&s, 0).is_empty(), "deleted objects are skipped");
    }

    #[test]
    fn drop_lands_on_other_object_and_ground() {
        let mut s = Scene::default();
        let base = cube(&mut s, "Base", Vec3::ZERO, [1.0; 4]); // top at z = 0.5
        let top = cube(&mut s, "Top", Vec3::new(0.0, 0.0, 5.0), [1.0; 4]);
        assert_eq!(drop_to_surface(&mut s, &[top]), 1);
        assert!((s.get(top).unwrap().location.z - 1.0).abs() < 1e-3);
        // Alone over nothing but the ground: rests on z = 0.
        s.objects.retain(|o| o.id != base);
        s.get_mut(top).unwrap().location.z = 4.0;
        drop_to_surface(&mut s, &[top]);
        assert!((s.get(top).unwrap().location.z - 0.5).abs() < 1e-3);
        // No ground, nothing below: stays.
        s.physics_ground = false;
        s.get_mut(top).unwrap().location.z = 4.0;
        assert_eq!(drop_to_surface(&mut s, &[top]), 0);
    }

    #[test]
    fn old_files_without_sets_open() {
        let json = serde_json::to_value(Scene::default()).unwrap();
        let mut v = json;
        v.as_object_mut().unwrap().remove("sel_sets");
        v.as_object_mut().unwrap().remove("isolated_hidden");
        let s: Scene = serde_json::from_value(v).unwrap();
        assert!(s.sel_sets.is_empty() && s.isolated_hidden.is_empty());
    }
}
