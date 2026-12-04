//! What the scene exporters (FBX, USD) share: the options the user picks,
//! and a flat, already-converted copy of the scene (hierarchy, meshes,
//! materials and baked transform animation) built from a [`Scene`].
//!
//! All transforms in an [`ExScene`] are in the *file's* axes: when the file
//! is Y-up the conversion and the user scale are folded into the root nodes,
//! so a writer only has to emit what it finds.

use super::z_up_to_y_up;
use crate::mesh::Mesh;
use crate::scene::{Camera, Light, ObjId, ObjKind, Scene};
use crate::texture::TextureSlot;
use glam::{EulerRot, Mat4, Quat, Vec3};
use std::collections::HashMap;

/// Longest baked animation per object (frames), so a huge range stays light.
const MAX_BAKED_FRAMES: i64 = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpAxis {
    Y,
    Z,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExportOptions {
    /// Only the selected objects (everything visible when nothing is selected).
    pub selection_only: bool,
    /// Bake the modifier stack into the exported meshes.
    pub apply_modifiers: bool,
    /// Multiplies every length (1.0 = one scene unit is one metre).
    pub scale: f32,
    pub up: UpAxis,
    /// Write the object animation (transforms).
    pub animation: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self { selection_only: false, apply_modifiers: true, scale: 1.0, up: UpAxis::Y, animation: true }
    }
}

/// A texture image ready to embed or write next to the model.
#[derive(Clone, Debug, PartialEq)]
pub struct ExTexture {
    pub bytes: Vec<u8>,
    /// `"png"` or `"jpg"`.
    pub ext: &'static str,
}

#[derive(Clone, Debug)]
pub struct ExMaterial {
    pub name: String,
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emission: f32,
    pub base_tex: Option<ExTexture>,
    pub normal_tex: Option<ExTexture>,
    pub emit_tex: Option<ExTexture>,
}

#[allow(clippy::large_enum_variant)]
pub enum ExKind {
    Empty,
    Mesh {
        mesh: Mesh,
        /// Primary material index in `ExScene::materials` (slot 0).
        material: usize,
        /// Additional material indices in `ExScene::materials` (`slot >= 1` -> `extra_materials[slot - 1]`).
        extra_materials: Vec<usize>,
    },
    Light(Light),
    Camera(Camera),
}

/// Local matrix of a node at one frame.
#[derive(Clone, Copy, Debug)]
pub struct ExKey {
    pub frame: f32,
    pub local: Mat4,
}

pub struct ExNode {
    pub name: String,
    pub parent: Option<usize>,
    pub kind: ExKind,
    /// Local matrix at the current frame (file axes).
    pub local: Mat4,
    /// One key per frame when the node moves, else empty.
    pub anim: Vec<ExKey>,
}

pub struct ExScene {
    /// Parents always come before their children.
    pub nodes: Vec<ExNode>,
    pub materials: Vec<ExMaterial>,
    pub up: UpAxis,
    pub fps: f32,
    pub frame_start: i32,
    pub frame_end: i32,
    /// Render aspect ratio (width / height), for cameras.
    pub aspect: f32,
}

/// Translation, Euler XYZ degrees (matrix = Rz·Ry·Rx) and scale of a matrix.
pub fn decompose(m: Mat4) -> (Vec3, Vec3, Vec3) {
    let (s, q, t) = m.to_scale_rotation_translation();
    let (z, y, x) = q.to_euler(EulerRot::ZYX);
    (t, Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees()), s)
}

/// Makes each key's Euler angles continuous with the previous one (no 360°
/// flips between frames).
pub fn unwrap_degrees(rots: &mut [Vec3]) {
    for i in 1..rots.len() {
        let before = rots[i - 1];
        for (a, &prev) in before.to_array().iter().enumerate() {
            let mut v = rots[i][a];
            while v - prev > 180.0 {
                v -= 360.0;
            }
            while v - prev < -180.0 {
                v += 360.0;
            }
            rots[i][a] = v;
        }
    }
}

/// The matrix of a node from its decomposed parts (inverse of [`decompose`]).
pub fn compose(t: Vec3, r_deg: Vec3, s: Vec3) -> Mat4 {
    let q = Quat::from_euler(EulerRot::ZYX, r_deg.z.to_radians(), r_deg.y.to_radians(), r_deg.x.to_radians());
    Mat4::from_scale_rotation_translation(s, q, t)
}

fn has_transform_curves(o: &crate::scene::Object) -> bool {
    o.action.curves.iter().any(|(k, c)| !c.keys.is_empty() && (k.starts_with("location") || k.starts_with("rotation") || k.starts_with("scale")))
}

/// Collects what to export. `tex` turns a texture slot into image bytes.
pub fn build(
    scene: &Scene,
    selection: &[ObjId],
    opts: &ExportOptions,
    frame: f32,
    tex: &dyn Fn(&TextureSlot) -> Option<ExTexture>,
) -> ExScene {
    let scale = if opts.scale.is_finite() && opts.scale > 0.0 { opts.scale } else { 1.0 };
    let conv = match opts.up {
        UpAxis::Z => Mat4::from_scale(Vec3::splat(scale)),
        UpAxis::Y => {
            let c = Mat4::from_cols(
                z_up_to_y_up(Vec3::X).extend(0.0),
                z_up_to_y_up(Vec3::Y).extend(0.0),
                z_up_to_y_up(Vec3::Z).extend(0.0),
                glam::Vec4::W,
            );
            Mat4::from_scale(Vec3::splat(scale)) * c
        }
    };
    let only: std::collections::HashSet<ObjId> = if opts.selection_only { selection.iter().copied().collect() } else { Default::default() };
    let by_id: HashMap<ObjId, usize> = scene.objects.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
    let obj_of = |id: ObjId| -> Option<&crate::scene::Object> { by_id.get(&id).map(|&i| &scene.objects[i]) };
    let included = |o: &crate::scene::Object| -> bool {
        if matches!(o.kind, ObjKind::Emitter(_)) {
            return false;
        }
        if opts.selection_only && !only.is_empty() {
            only.contains(&o.id)
        } else {
            o.visible
        }
    };
    // Parents first: order by hierarchy depth, keeping scene order inside.
    let depth = |id: ObjId| -> usize {
        let mut d = 0;
        let mut cur = obj_of(id).and_then(|o| o.parent);
        while let Some(p) = cur {
            d += 1;
            if d > 64 {
                break;
            }
            cur = obj_of(p).and_then(|o| o.parent);
        }
        d
    };
    let mut ids: Vec<ObjId> = scene.objects.iter().filter(|o| included(o)).map(|o| o.id).collect();
    ids.sort_by_cached_key(|&id| depth(id));
    let index: HashMap<ObjId, usize> = ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();

    // Nearest exported ancestor, and the objects skipped on the way up.
    let parent_info = |id: ObjId| -> (Option<usize>, Vec<ObjId>) {
        let mut skipped = Vec::new();
        let mut cur = obj_of(id).and_then(|o| o.parent);
        let mut guard = 0;
        while let Some(p) = cur {
            if let Some(&i) = index.get(&p) {
                return (Some(i), skipped);
            }
            skipped.push(p);
            guard += 1;
            if guard > 64 {
                break;
            }
            cur = obj_of(p).and_then(|o| o.parent);
        }
        (None, skipped)
    };

    // World matrices of the exported objects at a frame.
    let at_frame = |f: f32| scene.sample_animation(f);
    let local_in = |s: &Scene, id: ObjId, parent: Option<usize>| -> Mat4 {
        let w = s.world_matrix(id);
        match parent {
            Some(pi) => s.world_matrix(ids[pi]).inverse() * w,
            None => conv * w,
        }
    };

    let current = at_frame(frame);
    let mut materials: Vec<ExMaterial> = Vec::new();
    let mut nodes: Vec<ExNode> = Vec::with_capacity(ids.len());
    let mut anim_plan: Vec<(usize, ObjId, Option<usize>, i64, i64)> = Vec::new();
    let evaluated_motion = scene.objects.iter().any(|o| !o.attachments.is_empty() || !o.strips.is_empty() || !o.constraints.is_empty() || !o.drivers.is_empty() || o.follow.is_some());
    for (ni, &id) in ids.iter().enumerate() {
        let o = obj_of(id).unwrap();
        let (parent, skipped) = parent_info(id);
        let local = local_in(&current, id, parent);
        let kind = match &o.kind {
            ObjKind::Mesh(m) => {
                let mesh = if opts.apply_modifiers { o.evaluated_mesh_q(frame, crate::modifiers::SubdivQuality::RENDER).unwrap_or_else(|| m.get().clone()) } else { m.get().clone() };
                let make_mat = |name: String, mat: &crate::scene::Material| ExMaterial {
                    name,
                    base_color: mat.base_color,
                    metallic: mat.metallic,
                    roughness: mat.roughness,
                    emission: mat.emission,
                    base_tex: tex(&mat.base_tex),
                    normal_tex: tex(&mat.normal_tex),
                    emit_tex: tex(&mat.emit_tex),
                };
                let base_name = if o.name.is_empty() { "Material".to_string() } else { format!("{}_mat", o.name) };
                materials.push(make_mat(base_name.clone(), &o.material));
                let material = materials.len() - 1;
                let mut extra_materials = Vec::with_capacity(o.extra_materials.len());
                for (ei, extra) in o.extra_materials.iter().enumerate() {
                    materials.push(make_mat(format!("{base_name}_{}", ei + 1), extra));
                    extra_materials.push(materials.len() - 1);
                }
                ExKind::Mesh { mesh, material, extra_materials }
            }
            ObjKind::Light(l) => ExKind::Light(l.clone()),
            ObjKind::Camera(c) => ExKind::Camera(c.clone()),
            _ => ExKind::Empty,
        };
        nodes.push(ExNode { name: o.name.clone(), parent, kind, local, anim: Vec::new() });
        if opts.animation {
            if evaluated_motion {
                let lo = scene.frame_start as i64;
                let hi = scene.frame_end as i64;
                if lo < hi { anim_plan.push((ni, id, parent, lo, hi)); }
            } else {
                let (mut lo, mut hi) = (i64::MAX, i64::MIN);
                let mut any_curve = false;
                for c in std::iter::once(o).chain(skipped.iter().filter_map(|&p| obj_of(p))) {
                    if !has_transform_curves(c) {
                        continue;
                    }
                    any_curve = true;
                    for (k, cu) in &c.action.curves {
                        if !(k.starts_with("location") || k.starts_with("rotation") || k.starts_with("scale")) {
                            continue;
                        }
                        for key in &cu.keys {
                            lo = lo.min(key.frame.floor() as i64);
                            hi = hi.max(key.frame.ceil() as i64);
                        }
                    }
                }
                if any_curve && lo < hi {
                    anim_plan.push((ni, id, parent, lo, hi));
                }
            }
        }
    }
    // A parent's own motion moves its children without any keys of their
    // own, which is already inside the parent's keys, so only nodes with
    // curves (or skipped ancestors with curves) get baked keys.
    if !anim_plan.is_empty() {
        let (lo, hi) = anim_plan.iter().fold((i64::MAX, i64::MIN), |a, p| (a.0.min(p.3), a.1.max(p.4)));
        let step = ((hi - lo) / MAX_BAKED_FRAMES + 1).max(1);
        let mut f = lo;
        while f <= hi {
            let s = at_frame(f as f32);
            for &(ni, id, parent, a, b) in &anim_plan {
                if f < a || f > b {
                    continue;
                }
                nodes[ni].anim.push(ExKey { frame: f as f32, local: local_in(&s, id, parent) });
            }
            f += step;
        }
    }
    for node in &mut nodes {
        if let Some(first) = node.anim.first() {
            node.local = first.local;
            if node.anim.iter().all(|key| key.local.abs_diff_eq(first.local, 1e-6)) { node.anim.clear(); }
        }
    }
    ExScene {
        nodes,
        materials,
        up: opts.up,
        fps: scene.fps.max(1) as f32,
        frame_start: scene.frame_start,
        frame_end: scene.frame_end,
        aspect: scene.render_format().aspect(),
    }
}

/// A name every format accepts: letters, digits and underscores, never
/// empty or starting with a digit; repeated names get a numeric suffix.
pub fn unique_ident(name: &str, used: &mut std::collections::HashSet<String>) -> String {
    let mut s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
        s.insert(0, '_');
    }
    let base = s.clone();
    let mut n = 1;
    while !used.insert(s.clone()) {
        s = format!("{base}_{n}");
        n += 1;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::Interp;
    use crate::mesh::MeshRef;
    use crate::scene::Object;

    fn no_tex(_: &TextureSlot) -> Option<ExTexture> {
        None
    }

    fn two_cubes() -> (Scene, ObjId, ObjId) {
        let mut s = Scene::default();
        let a = s.add(Object::new(0, "A", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(2.0)))));
        let mut b = Object::new(0, "B", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(1.0))));
        b.parent = Some(a);
        b.location = Vec3::new(1.0, 0.0, 0.0);
        let b = s.add(b);
        (s, a, b)
    }

    #[test]
    fn selection_only_reparents_to_nearest_exported_ancestor() {
        let (mut s, a, b) = two_cubes();
        s.get_mut(a).unwrap().location = Vec3::new(0.0, 0.0, 5.0);
        let opts = ExportOptions { selection_only: true, up: UpAxis::Z, ..Default::default() };
        let ex = build(&s, &[b], &opts, 1.0, &no_tex);
        assert_eq!(ex.nodes.len(), 1);
        assert_eq!(ex.nodes[0].parent, None);
        // Parent not exported: the child keeps its world position.
        assert!((ex.nodes[0].local.w_axis.truncate() - Vec3::new(1.0, 0.0, 5.0)).length() < 1e-5);
    }

    #[test]
    fn y_up_and_scale_fold_into_roots() {
        let (mut s, a, _) = two_cubes();
        s.get_mut(a).unwrap().location = Vec3::new(1.0, 2.0, 3.0);
        let opts = ExportOptions { scale: 2.0, up: UpAxis::Y, ..Default::default() };
        let ex = build(&s, &[], &opts, 1.0, &no_tex);
        assert_eq!(ex.nodes.len(), 2);
        assert_eq!(ex.nodes[1].parent, Some(0));
        // Scene (1, 2, 3) -> Y-up (1, 3, -2), doubled.
        assert!((ex.nodes[0].local.w_axis.truncate() - Vec3::new(2.0, 6.0, -4.0)).length() < 1e-5);
    }

    #[test]
    fn animation_is_baked_per_frame() {
        let (mut s, a, _) = two_cubes();
        let o = s.get_mut(a).unwrap();
        o.location.x = 0.0;
        o.key_props(&["location.0"], 1.0, Interp::Linear);
        o.location.x = 4.0;
        o.key_props(&["location.0"], 5.0, Interp::Linear);
        let opts = ExportOptions { up: UpAxis::Z, ..Default::default() };
        let ex = build(&s, &[], &opts, 1.0, &no_tex);
        let anim = &ex.nodes[0].anim;
        assert_eq!(anim.len(), 5);
        assert!((anim[2].local.w_axis.x - 2.0).abs() < 1e-4);
        assert!(ex.nodes[1].anim.is_empty());
        let off = ExportOptions { animation: false, ..opts };
        assert!(build(&s, &[], &off, 1.0, &no_tex).nodes[0].anim.is_empty());
    }

    #[test]
    fn strip_only_omitted_parent_and_driver_are_sampled_without_mutation() {
        let (mut scene, parent, child) = two_cubes();
        scene.frame_start = 1; scene.frame_end = 11;
        let mut animation = crate::anim::Action::default();
        animation.curves.entry("location.0".into()).or_default().insert(0., 0., Interp::Linear);
        animation.curves.get_mut("location.0").unwrap().insert(10., 4., Interp::Linear);
        scene.actions.push(crate::anim::NamedAction { target: None, clip: None, name: "Move".into(), animation, length: 10., bone_names: Vec::new(), shape_names: Vec::new() });
        scene.add_strip(parent, 0, 1.);
        scene.get_mut(child).unwrap().drivers.push(crate::constraints::Driver { prop: "location.2".into(), source: Some(parent), source_prop: "location.0".into(), expr: "x * 2".into(), ..Default::default() });
        let json = scene.to_json();
        let options = ExportOptions { selection_only: true, up: UpAxis::Z, ..Default::default() };
        let export = build(&scene, &[child], &options, 6., &no_tex);
        assert_eq!(export.nodes.len(), 1);
        assert_eq!(export.nodes[0].anim.len(), 11);
        let mut max_error = 0f32;
        for key in &export.nodes[0].anim {
            let expected = scene.sample_animation(key.frame).world_matrix(child);
            for (a, b) in key.local.to_cols_array().iter().zip(expected.to_cols_array()) { max_error = max_error.max((a-b).abs()); }
        }
        println!("shared FBX/USD sampling: samples=11 max_matrix_error={max_error:e}");
        assert!(max_error < 1e-6);
        assert_eq!(scene.to_json(), json);
    }

    #[test]
    fn temporal_release_export_parity() {
        let (mut scene,parent,child) = two_cubes();
        scene.frame_start=1; scene.frame_end=11;
        let parent_object = scene.get_mut(parent).unwrap();
        parent_object.action.curves.entry("location.0".into()).or_default().insert(1.,0.,Interp::Linear);
        parent_object.action.curves.get_mut("location.0").unwrap().insert(11.,10.,Interp::Linear);
        scene.anchor_event(child,Some(parent),None,1.).unwrap();
        scene.anchor_event(child,None,None,6.).unwrap();
        let json=scene.to_json();
        let options=ExportOptions { selection_only:true,up:UpAxis::Z,..Default::default() };
        let export=build(&scene,&[child],&options,1.,&no_tex);
        for key in &export.nodes[0].anim { assert!(key.local.abs_diff_eq(scene.sample_animation(key.frame).world_matrix(child),1e-5)); }
        assert_eq!(scene.to_json(),json);
    }

    #[test]
    fn decompose_roundtrip_and_idents() {
        let m = compose(Vec3::new(1.0, 2.0, 3.0), Vec3::new(30.0, 40.0, 50.0), Vec3::new(1.0, 2.0, 3.0));
        let (t, r, sc) = decompose(m);
        assert!(compose(t, r, sc).abs_diff_eq(m, 1e-4));
        let mut used = Default::default();
        assert_eq!(unique_ident("a b", &mut used), "a_b");
        assert_eq!(unique_ident("a_b", &mut used), "a_b_1");
        assert_eq!(unique_ident("1x", &mut used), "_1x");
    }

    #[test]
    fn build_carries_extra_materials_in_slot_order() {
        let mut s = Scene::default();
        let mut cube = crate::primitives::cube(2.0);
        cube.assign_material_to_faces(&[2, 3], 1);
        cube.assign_material_to_faces(&[4, 5], 2);
        let mut obj = Object::new(0, "Painted", ObjKind::Mesh(MeshRef::new(cube)));
        obj.material.base_color = [1.0, 0.0, 0.0, 1.0];
        let g = crate::scene::Material { base_color: [0.0, 1.0, 0.0, 1.0], ..Default::default() };
        let b = crate::scene::Material { base_color: [0.0, 0.0, 1.0, 1.0], ..Default::default() };
        obj.add_material_slot(g);
        obj.add_material_slot(b);
        s.add(obj);

        let ex = build(&s, &[], &ExportOptions::default(), 1.0, &no_tex);
        assert_eq!(ex.materials.len(), 3);
        assert_eq!(ex.materials[0].name, "Painted_mat");
        assert_eq!(ex.materials[1].name, "Painted_mat_1");
        assert_eq!(ex.materials[2].name, "Painted_mat_2");
        match &ex.nodes[0].kind {
            ExKind::Mesh { mesh, material, extra_materials } => {
                assert_eq!(*material, 0);
                assert_eq!(extra_materials, &vec![1, 2]);
                assert_eq!(mesh.face_materials, vec![0, 0, 1, 1, 2, 2]);
            }
            _ => panic!("expected mesh node"),
        }
    }
}
