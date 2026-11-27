//! File formats. Files are Y-up (OBJ, glTF, PLY, STL as most tools write
//! them); the scene is Z-up like Blender, so we convert on the way in/out.

pub mod gif;
pub mod hdr;
pub mod blend;
pub mod blockbench;
pub mod fbx;
pub mod fbx_export;
pub mod gltf;
pub mod obj;
pub mod pcf;
pub mod ply;
pub mod prisma;
pub mod rigged;
pub mod source_mdl;
pub mod scene_export;
pub mod stl;
pub mod threeds;
pub mod usd;

use crate::anim::Action;
use crate::mesh::{Mesh, MeshRef};
use crate::scene::{Camera, Light, Material, ObjId, ObjKind, Object, Scene};
use glam::{Mat4, Vec3};

/// One mesh read from a file.
pub struct Imported {
    pub name: String,
    pub mesh: Mesh,
    /// Placement in Z-up scene space.
    pub matrix: Mat4,
    pub color: Option<[f32; 4]>,
    /// Full material when the file carries one (colors + textures).
    pub material: Option<Material>,
}

/// What an imported node becomes in the scene. Short-lived (one per
/// imported object), so the big mesh variant is not boxed.
#[allow(clippy::large_enum_variant)]
pub enum ImportKind {
    Mesh { mesh: Mesh, color: Option<[f32; 4]>, material: Option<Material> },
    Camera(Camera),
    Light(Light),
    Empty,
}

/// One object read from a file, with its parent and animation.
pub struct ImportNode {
    pub name: String,
    pub kind: ImportKind,
    /// Index of the parent in the same list (always earlier in it).
    pub parent: Option<usize>,
    /// Local placement in Z-up scene space (relative to the parent).
    pub matrix: Mat4,
    /// Location / rotation / scale F-curves (scene frames).
    pub action: Action,
}

impl From<Imported> for ImportNode {
    fn from(i: Imported) -> Self {
        ImportNode {
            name: i.name,
            kind: ImportKind::Mesh { mesh: i.mesh, color: i.color, material: i.material },
            parent: None,
            matrix: i.matrix,
            action: Action::default(),
        }
    }
}

/// A named take with actions addressed by object index, independent of names.
pub struct ExchangeClip {
    pub name: String,
    pub actions: Vec<(usize, Action)>,
}

/// Additive exchange result. Static import APIs remain available separately.
pub struct ExchangeScene {
    pub objects: Vec<Object>,
    pub node_ids: Vec<usize>,
    pub clips: Vec<ExchangeClip>,
}

impl ExchangeScene {
    /// Append a copy, remapping parents and skin references; originals stay intact.
    pub fn append(self, scene: &mut Scene, offset: Vec3) -> Vec<ObjId> {
        let mut ids = Vec::with_capacity(self.objects.len());
        let mut links = Vec::new();
        for mut object in self.objects {
            links.push((object.parent, object.skin.as_ref().map(|s| s.armature)));
            if object.parent.is_none() { object.location += offset; }
            object.parent = None;
            ids.push(scene.add(object));
        }
        for (i, (parent, arm)) in links.into_iter().enumerate() {
            let object = scene.get_mut(ids[i]).unwrap();
            object.parent = parent.and_then(|p| ids.get(p as usize).copied());
            if let (Some(skin), Some(arm)) = (&mut object.skin, arm) { skin.armature = ids[arm as usize]; }
        }
        for (clip_index, clip) in self.clips.into_iter().enumerate() {
            for (i, mut animation) in clip.actions {
                let object = scene.get(ids[i]).unwrap();
                if object.parent.is_none() {
                    for (axis, path) in crate::scene::KEY_LOC.iter().enumerate() {
                        if let Some(curve) = animation.curves.get_mut(*path) { for key in &mut curve.keys { key.value += offset[axis]; } }
                    }
                }
                let last = animation.key_frames().last().copied().unwrap_or(1.);
                let bone_names = object.armature().map(|a| a.bones.iter().map(|b| b.name.clone()).collect()).unwrap_or_default();
                let shape_names = object.shape_keys.keys.iter().map(|k| k.name.clone()).collect();
                let name = format!("{} / {}", clip.name, object.name);
                scene.frame_end = scene.frame_end.max(last.ceil() as i32);
                scene.actions.push(crate::anim::NamedAction { target: Some(ids[i]), clip: Some(clip.name.clone()), name, animation: animation.clone(), length: last.max(1.), bone_names, shape_names });
                if clip_index == 0 { scene.get_mut(ids[i]).unwrap().action = animation; }
            }
        }
        ids
    }
}

pub(crate) fn insert_transform(action: &mut crate::anim::Action, prefix: &str, frame: f32, matrix: Mat4) {
    let mut object = crate::scene::Object::new(0, "", crate::scene::ObjKind::Empty);
    for k in 0..3 {
        object.rotation[k] = action.curves.get(&format!("{prefix}rotation.{k}")).and_then(|c| c.keys.last()).map_or(0., |key| key.value);
    }
    object.set_local_matrix(matrix);
    for (group, values) in [("location", object.location), ("rotation", object.rotation), ("scale", object.scale)] {
        for k in 0..3 { action.curves.entry(format!("{prefix}{group}.{k}")).or_default().insert(frame, values[k], crate::anim::Interp::Linear); }
    }
}

/// How file time maps to scene frames: `frame = frame_start + seconds × fps`.
#[derive(Clone, Copy, Debug)]
pub struct AnimTiming {
    pub fps: f32,
    pub frame_start: f32,
}

impl AnimTiming {
    pub fn of(s: &Scene) -> Self {
        Self { fps: s.fps.max(1) as f32, frame_start: s.frame_start as f32 }
    }
}

/// Like [`import_path`] but keeps hierarchy, cameras, lights and
/// animation where the format has them (glTF/GLB).
pub fn import_nodes_path(path: &std::path::Path, tm: AnimTiming) -> Result<Vec<ImportNode>, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let out = match ext.as_str() {
        "gltf" | "glb" => gltf::read_nodes(&std::fs::read(path).map_err(|e| e.to_string())?, path.parent(), tm)?,
        _ => return Ok(import_path(path)?.into_iter().map(ImportNode::from).collect()),
    };
    if out.is_empty() {
        return Err("the file has no objects".into());
    }
    Ok(out)
}

/// Add imported nodes to `scene` (roots moved by `offset`, animation
/// included) and return the new ids in order. Stretches the scene's frame
/// range when the animation is longer.
pub fn add_to_scene(scene: &mut Scene, nodes: Vec<ImportNode>, offset: Vec3) -> Vec<ObjId> {
    let mut ids: Vec<ObjId> = Vec::with_capacity(nodes.len());
    let mut last_key = f32::MIN;
    for n in nodes {
        let mut mat = None;
        let kind = match n.kind {
            ImportKind::Mesh { mesh, color, material } => {
                mat = material.or_else(|| {
                    color.map(|c| Material { base_color: c, ..Default::default() })
                });
                ObjKind::Mesh(MeshRef::new(mesh))
            }
            ImportKind::Camera(c) => ObjKind::Camera(c),
            ImportKind::Light(l) => ObjKind::Light(l),
            ImportKind::Empty => ObjKind::Empty,
        };
        let is_cam = matches!(kind, ObjKind::Camera(_));
        let mut o = Object::new(0, n.name, kind);
        if let Some(m) = mat {
            o.material = m;
        }
        o.set_local_matrix(n.matrix);
        o.parent = n.parent.and_then(|p| ids.get(p).copied());
        o.action = n.action;
        if o.parent.is_none() && offset != Vec3::ZERO {
            o.location += offset;
            for (k, path) in crate::scene::KEY_LOC.iter().enumerate() {
                if let Some(c) = o.action.curves.get_mut(*path) {
                    c.keys.iter_mut().for_each(|key| key.value += offset[k]);
                }
            }
        }
        if let Some(&f) = o.action.key_frames().last() {
            last_key = last_key.max(f);
        }
        let id = scene.add(o);
        if is_cam && scene.active_camera.is_none() {
            scene.active_camera = Some(id);
        }
        ids.push(id);
    }
    if last_key > scene.frame_end as f32 {
        scene.frame_end = last_key.ceil() as i32;
    }
    ids
}

#[inline]
pub fn y_up_to_z_up(v: Vec3) -> Vec3 {
    Vec3::new(v.x, -v.z, v.y)
}

#[inline]
pub fn z_up_to_y_up(v: Vec3) -> Vec3 {
    Vec3::new(v.x, v.z, -v.y)
}

/// Matrix that converts Y-up space to Z-up space.
pub fn y_to_z_matrix() -> Mat4 {
    Mat4::from_cols_array(&[1., 0., 0., 0., 0., 0., 1., 0., 0., -1., 0., 0., 0., 0., 0., 1.])
}

/// Files under `dir` (same folder first, then subfolders), bounded so a
/// huge folder cannot stall an import. Used to find textures and sibling
/// files next to the imported model.
pub(crate) fn files_below(dir: &std::path::Path, max: usize) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    let mut guard = 0;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut subs = Vec::new();
        for e in rd.flatten() {
            guard += 1;
            if guard > max * 4 || out.len() >= max {
                return out;
            }
            let p = e.path();
            if p.is_dir() {
                subs.push(p);
            } else {
                out.push(p);
            }
        }
        stack.extend(subs);
    }
    out
}

pub const IMPORT_EXTS: [&str; 17] =
    ["obj", "stl", "ply", "gltf", "glb", "atlas", "bbmodel", "json", "fbx", "mdl", "gma", "blend", "prisma", "proj", "pobject", "pcf", "3ds"];

/// Read any supported model file.
pub fn import_path(path: &std::path::Path) -> Result<Vec<Imported>, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Imported").to_string();
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let out = match ext.as_str() {
        "obj" => obj::read_with_dir(&String::from_utf8_lossy(&bytes), &name, path.parent()),
        "stl" => stl::read(&bytes).map(|m| vec![Imported { name, mesh: m, matrix: Mat4::IDENTITY, color: None, material: None }]),
        "ply" => ply::read(&bytes).map(|m| vec![Imported { name, mesh: m, matrix: Mat4::IDENTITY, color: None, material: None }]),
        "gltf" | "glb" => gltf::read(&bytes, path.parent()),
        "bbmodel" | "json" => blockbench::read(&bytes, path.parent(), &name),
        "fbx" => fbx::read(&bytes, path.parent(), &name),
        "mdl" | "gma" => source_mdl::read(&bytes, path.parent(), &name),
        "blend" => blend::read(&bytes, path.parent(), &name),
        "prisma" | "proj" | "pobject" => prisma::read(&bytes, path.parent(), &name),
        "3ds" => threeds::read(&bytes, path.parent(), &name),
        _ => Err(format!("unsupported format: .{ext}")),
    }?;
    if out.is_empty() {
        return Err("the file has no meshes".into());
    }
    Ok(out)
}

pub mod unity;
