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
use glam::{EulerRot, Mat4, Vec3};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::{BuildHasherDefault, Hasher};

/// Fast non-cryptographic hasher for internal short-lived I/O lookup maps
/// (vertex deduplication, edge tables, index remapping).
#[derive(Default)]
pub(crate) struct FastHasher(u64);

impl Hasher for FastHasher {
    #[inline]
    fn finish(&self) -> u64 {
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^ (h >> 33)
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x517c_c1b7_2722_0a95;
        let mut h = self.0;
        let mut rest = bytes;
        while rest.len() >= 8 {
            let w = u64::from_ne_bytes([rest[0], rest[1], rest[2], rest[3], rest[4], rest[5], rest[6], rest[7]]);
            h = (h.rotate_left(5) ^ w).wrapping_mul(K);
            rest = &rest[8..];
        }
        if rest.len() >= 4 {
            let w = u32::from_ne_bytes([rest[0], rest[1], rest[2], rest[3]]) as u64;
            h = (h.rotate_left(5) ^ w).wrapping_mul(K);
            rest = &rest[4..];
        }
        for &b in rest {
            h = (h.rotate_left(5) ^ (b as u64)).wrapping_mul(K);
        }
        self.0 = h;
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.0 = (self.0.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn write_i64(&mut self, i: i64) {
        self.write_u64(i as u64);
    }
}

pub(crate) type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

/// Canonicalizes a finite `f32` bit pattern so `-0.0` matches `+0.0`.
#[inline]
pub(crate) fn canon_f32_bits(v: f32) -> u32 {
    if v == 0.0 { 0 } else { v.to_bits() }
}

/// Canonical vertex key for exact bit-identical deduplication (returns `None` on NaN).
#[inline]
pub(crate) fn exact_vert_key(v: Vec3) -> Option<[u32; 3]> {
    if v.x.is_nan() || v.y.is_nan() || v.z.is_nan() {
        None
    } else {
        Some([canon_f32_bits(v.x), canon_f32_bits(v.y), canon_f32_bits(v.z)])
    }
}

/// Fast ASCII decimal `usize` formatting directly into `out`.
#[inline]
pub(crate) fn push_usize(out: &mut String, mut n: usize) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    // SAFETY: `buf[i..]` contains only ASCII digits.
    out.push_str(std::str::from_utf8(&buf[i..]).unwrap());
}

/// Fast `{v:.6}` formatting directly into `out` (falls back to `core::fmt` for huge/non-finite values).
#[inline]
pub(crate) fn push_f32_fixed6(out: &mut String, v: f32) {
    if !v.is_finite() || v.abs() >= 1e9 {
        let _ = write!(out, "{v:.6}");
        return;
    }
    if v.is_sign_negative() {
        out.push('-');
    }
    let scaled = ((v as f64).abs() * 1_000_000.0).round_ties_even() as u64;
    let int_part = scaled / 1_000_000;
    let mut frac = scaled % 1_000_000;
    let mut buf = [0u8; 24];
    let mut i = buf.len();
    for _ in 0..6 {
        i -= 1;
        buf[i] = b'0' + (frac % 10) as u8;
        frac /= 10;
    }
    i -= 1;
    buf[i] = b'.';
    let mut ip = int_part;
    loop {
        i -= 1;
        buf[i] = b'0' + (ip % 10) as u8;
        ip /= 10;
        if ip == 0 {
            break;
        }
    }
    out.push_str(std::str::from_utf8(&buf[i..]).unwrap());
}

/// Fast `{v:.6}` with trailing decimal zeros and `.` stripped (`-0` normalized to `0`), for USD output.
#[inline]
pub(crate) fn push_f32_trimmed6(out: &mut String, v: f32) {
    if !v.is_finite() || v.abs() >= 1e9 {
        let t = format!("{v:.6}");
        let t = t.trim_end_matches('0').trim_end_matches('.');
        if t.is_empty() || t == "-" || t == "-0" {
            out.push('0');
        } else {
            out.push_str(t);
        }
        return;
    }
    let scaled = ((v as f64).abs() * 1_000_000.0).round_ties_even() as u64;
    if scaled == 0 {
        out.push('0');
        return;
    }
    if v.is_sign_negative() {
        out.push('-');
    }
    let int_part = scaled / 1_000_000;
    let mut frac = scaled % 1_000_000;
    let mut buf = [0u8; 24];
    let mut end = buf.len();
    let mut i = end;
    if frac != 0 {
        let mut trim = true;
        for _ in 0..6 {
            let d = (frac % 10) as u8;
            frac /= 10;
            if trim && d == 0 {
                continue;
            }
            trim = false;
            i -= 1;
            buf[i] = b'0' + d;
        }
        end = buf.len();
        i -= 1;
        buf[i] = b'.';
    }
    let mut ip = int_part;
    loop {
        i -= 1;
        buf[i] = b'0' + (ip % 10) as u8;
        ip /= 10;
        if ip == 0 {
            break;
        }
    }
    out.push_str(std::str::from_utf8(&buf[i..end]).unwrap());
}

/// Fast ASCII signed integer parser (used in OBJ/PLY hot paths).
#[inline]
pub(crate) fn parse_i64_ascii(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.is_empty() {
        return None;
    }
    let (neg, digits) = match b[0] {
        b'-' => (true, &b[1..]),
        b'+' => (false, &b[1..]),
        _ => (false, b),
    };
    if digits.is_empty() || digits.len() > 18 {
        return s.parse().ok();
    }
    let mut n = 0i64;
    for &c in digits {
        let d = c.wrapping_sub(b'0');
        if d > 9 {
            return None;
        }
        n = n * 10 + d as i64;
    }
    Some(if neg { -n } else { n })
}

/// O(1) keyframe append when frames arrive strictly monotonically (>= +0.5 apart);
/// falls back to `FCurve::insert` otherwise so semantics are identical.
#[inline]
pub(crate) fn push_key_ordered(curve: &mut crate::anim::FCurve, frame: f32, value: f32, interp: crate::anim::Interp) {
    if curve.keys.last().is_none_or(|k| frame - k.frame >= 0.5) {
        curve.keys.push(crate::anim::Key { frame, value, interp, handles: None });
    } else {
        curve.insert(frame, value, interp);
    }
}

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
    Mesh {
        mesh: Mesh,
        color: Option<[f32; 4]>,
        material: Option<Material>,
        extra_materials: Vec<Material>,
    },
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
            kind: ImportKind::Mesh {
                mesh: i.mesh,
                color: i.color,
                material: i.material,
                extra_materials: Vec::new(),
            },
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
            for event in &mut object.attachments {
                event.target = event.target.and_then(|t| ids.get(t as usize).copied());
            }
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
                if clip_index == 0 {
                    scene.actions.push(crate::anim::NamedAction { target: Some(ids[i]), clip: Some(clip.name.clone()), name, animation: animation.clone(), length: last.max(1.), bone_names, shape_names });
                    scene.get_mut(ids[i]).unwrap().action = animation;
                } else {
                    scene.actions.push(crate::anim::NamedAction { target: Some(ids[i]), clip: Some(clip.name.clone()), name, animation, length: last.max(1.), bone_names, shape_names });
                }
            }
        }
        ids
    }
}

pub(crate) fn insert_transform(action: &mut crate::anim::Action, prefix: &str, frame: f32, matrix: Mat4) {
    let (scale, q, location) = matrix.to_scale_rotation_translation();
    let (z, y, x) = q.to_euler(EulerRot::ZYX);
    let mut rotation = Vec3::new(x, y, z) * (180.0 / std::f32::consts::PI);

    if prefix.is_empty() {
        for (k, path) in crate::scene::KEY_ROT.iter().enumerate() {
            let prev = action.curves.get(*path).and_then(|c| c.keys.last()).map_or(0.0, |key| key.value);
            while rotation[k] - prev > 180.0 {
                rotation[k] -= 360.0;
            }
            while prev - rotation[k] > 180.0 {
                rotation[k] += 360.0;
            }
        }
        for (paths, values) in [
            (&crate::scene::KEY_LOC, location),
            (&crate::scene::KEY_ROT, rotation),
            (&crate::scene::KEY_SCALE, scale),
        ] {
            for (k, &path) in paths.iter().enumerate() {
                if let Some(curve) = action.curves.get_mut(path) {
                    push_key_ordered(curve, frame, values[k], crate::anim::Interp::Linear);
                } else {
                    let mut curve = crate::anim::FCurve::default();
                    push_key_ordered(&mut curve, frame, values[k], crate::anim::Interp::Linear);
                    action.curves.insert(path.to_string(), curve);
                }
            }
        }
    } else {
        let mut key = String::with_capacity(prefix.len() + 12);
        for k in 0..3 {
            key.clear();
            key.push_str(prefix);
            key.push_str("rotation.");
            key.push((b'0' + k as u8) as char);
            let prev = action.curves.get(key.as_str()).and_then(|c| c.keys.last()).map_or(0.0, |ky| ky.value);
            while rotation[k] - prev > 180.0 {
                rotation[k] -= 360.0;
            }
            while prev - rotation[k] > 180.0 {
                rotation[k] += 360.0;
            }
        }
        for (group, values) in [("location.", location), ("rotation.", rotation), ("scale.", scale)] {
            for k in 0..3 {
                key.clear();
                key.push_str(prefix);
                key.push_str(group);
                key.push((b'0' + k as u8) as char);
                if let Some(curve) = action.curves.get_mut(key.as_str()) {
                    push_key_ordered(curve, frame, values[k], crate::anim::Interp::Linear);
                } else {
                    let mut curve = crate::anim::FCurve::default();
                    push_key_ordered(&mut curve, frame, values[k], crate::anim::Interp::Linear);
                    action.curves.insert(key.clone(), curve);
                }
            }
        }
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

/// Like [`import_path`] but keeps hierarchy, cameras, lights, multi-material
/// slots and animation where the format has them (glTF/GLB, OBJ, FBX, .blend).
pub fn import_nodes_path(path: &std::path::Path, tm: AnimTiming) -> Result<Vec<ImportNode>, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Imported").to_string();
    let out = match ext.as_str() {
        "gltf" | "glb" => gltf::read_nodes(&std::fs::read(path).map_err(|e| e.to_string())?, path.parent(), tm)?,
        "obj" => {
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            obj::read_nodes(&String::from_utf8_lossy(&bytes), &name, path.parent())?
        }
        "fbx" => fbx::read_nodes(&std::fs::read(path).map_err(|e| e.to_string())?, path.parent(), &name)?,
        "blend" => blend::read_nodes(&std::fs::read(path).map_err(|e| e.to_string())?, path.parent(), &name)?,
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
        let mut extra_mats = Vec::new();
        let kind = match n.kind {
            ImportKind::Mesh { mesh, color, material, extra_materials } => {
                mat = material.or_else(|| {
                    color.map(|c| Material { base_color: c, ..Default::default() })
                });
                extra_mats = extra_materials;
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
        o.extra_materials = extra_mats;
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
            let is_dir = match e.file_type() {
                Ok(ft) if ft.is_dir() => true,
                Ok(ft) if ft.is_symlink() => p.is_dir(),
                Ok(_) => false,
                Err(_) => p.is_dir(),
            };
            if is_dir {
                subs.push(p);
            } else {
                out.push(p);
            }
        }
        stack.extend(subs);
    }
    out
}

pub const IMPORT_EXTS: [&str; 18] =
    ["obj", "zip", "stl", "ply", "gltf", "glb", "atlas", "bbmodel", "json", "fbx", "mdl", "gma", "blend", "prisma", "proj", "pobject", "pcf", "3ds"];

/// Read any supported model file.
pub fn import_path(path: &std::path::Path) -> Result<Vec<Imported>, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Imported").to_string();
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if ext == "zip" {
        // A packed model: unpack next to the zip and read the model inside.
        let dir = path.parent().unwrap_or(std::path::Path::new("."));
        let main = crate::model_zip::unpack(&bytes, dir, &name)?;
        return import_path(&main);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_format_and_parse_helpers_match_std() {
        let vals = [
            0.0f32, -0.0, 1.0, -1.0, 0.125, -0.5, 12345.678, -98765.43,
            1e-7, -1e-7, 0.9999999, -0.9999999, 1e10, f32::NAN, f32::INFINITY,
        ];
        for v in vals {
            let mut s = String::new();
            push_f32_fixed6(&mut s, v);
            assert_eq!(s, format!("{v:.6}"), "fixed6 mismatch for {v:?}");

            let mut t = String::new();
            push_f32_trimmed6(&mut t, v);
            let ref_f = format!("{v:.6}");
            let ref_t = ref_f.trim_end_matches('0').trim_end_matches('.');
            let ref_t = if ref_t.is_empty() || ref_t == "-" || ref_t == "-0" { "0" } else { ref_t };
            assert_eq!(t, ref_t, "trimmed6 mismatch for {v:?}");
        }
        for s in ["0", "-0", "1", "+42", "-999999", "123456789012345678", "", "abc", "12a", "99999999999999999999"] {
            assert_eq!(parse_i64_ascii(s), s.parse::<i64>().ok(), "parse_i64_ascii({s:?})");
        }
        let mut a = crate::anim::FCurve::default();
        let mut b = crate::anim::FCurve::default();
        for (f, v) in [(1.0, 10.0), (2.0, 20.0), (3.0, 30.0), (2.1, 25.0), (0.0, 5.0), (5.0, 50.0)] {
            a.insert(f, v, crate::anim::Interp::Linear);
            push_key_ordered(&mut b, f, v, crate::anim::Interp::Linear);
        }
        assert_eq!(a.keys.len(), b.keys.len());
        for (ka, kb) in a.keys.iter().zip(&b.keys) {
            assert_eq!((ka.frame, ka.value), (kb.frame, kb.value));
        }
    }
}
