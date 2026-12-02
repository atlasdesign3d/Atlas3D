//! Explicit Unity SceneStore migration. Never used by the native scene loader.
use crate::anim::Interp;
use crate::{
    mesh::{Mesh, MeshRef},
    projects,
    scene::{ObjKind, Object, Scene},
};
use glam::{EulerRot, Mat3, Quat, Vec2, Vec3};
use serde_json::Value;
use std::{
    io::Read,
    path::{Component, Path, PathBuf},
};

const LIMIT: u64 = 64 * 1024 * 1024;
fn read(path: &Path) -> Result<Vec<u8>, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let cap = f.metadata().map(|m| m.len().min(LIMIT) as usize).unwrap_or(0);
    let mut bytes = Vec::with_capacity(cap);
    f.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("Unity file exceeds 64 MiB".into());
    }
    Ok(bytes)
}
fn safe(s: &str) -> Result<&Path, String> {
    let p = Path::new(s);
    if s.contains(['\\', ':'])
        || p.components().any(|c| !matches!(c, Component::Normal(_)))
        || s.is_empty()
    {
        return Err(format!("Unsafe Unity reference: {s}"));
    }
    Ok(p)
}
fn copy_file_bounded(src: &Path, dst: &Path, total: &mut u64, buf: &mut [u8]) -> Result<(), String> {
    use std::io::Write;
    let mut reader = std::fs::File::open(src).map_err(|e| e.to_string())?;
    if let Ok(meta) = reader.metadata() {
        if meta.len() > LIMIT {
            return Err("Unity file exceeds 64 MiB".into());
        }
        if total.saturating_add(meta.len()) > 512 * 1024 * 1024 {
            return Err("Unity project exceeds 512 MiB".into());
        }
    }
    let mut writer = std::fs::File::create(dst).map_err(|e| e.to_string())?;
    let mut file_bytes = 0u64;
    loop {
        let n = reader.read(buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        file_bytes += n as u64;
        if file_bytes > LIMIT {
            let _ = std::fs::remove_file(dst);
            return Err("Unity file exceeds 64 MiB".into());
        }
        *total += n as u64;
        if *total > 512 * 1024 * 1024 {
            let _ = std::fs::remove_file(dst);
            return Err("Unity project exceeds 512 MiB".into());
        }
        writer.write_all(&buf[..n]).map_err(|e| e.to_string())?;
    }
    Ok(())
}
fn copy_tree(
    src: &Path,
    dst: &Path,
    depth: usize,
    count: &mut usize,
    total: &mut u64,
) -> Result<(), String> {
    let mut buf = vec![0u8; 64 * 1024];
    copy_tree_with_buf(src, dst, depth, count, total, &mut buf)
}
fn copy_tree_with_buf(
    src: &Path,
    dst: &Path,
    depth: usize,
    count: &mut usize,
    total: &mut u64,
    buf: &mut [u8],
) -> Result<(), String> {
    if depth > 24 {
        return Err("Unity folder nesting limit".into());
    }
    std::fs::create_dir(dst).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        *count += 1;
        if *count > 10000 {
            return Err("Unity file count limit".into());
        }
        let ty = entry.file_type().map_err(|e| e.to_string())?;
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_tree_with_buf(&entry.path(), &target, depth + 1, count, total, buf)?;
        } else if ty.is_file() {
            copy_file_bounded(&entry.path(), &target, total, buf)?;
        } else {
            return Err("Unity project contains a symlink or special file".into());
        }
    }
    Ok(())
}
fn validate_numbers(v: &Value) -> Result<(), String> {
    match v {
        Value::Number(n) if n.as_f64().is_some_and(|x| !((x as f32).is_finite())) => {
            return Err("Unity number exceeds float range".into())
        }
        Value::Array(a) => {
            if a.len() > 10000 {
                return Err("Unity array limit".into());
            }
            for x in a {
                validate_numbers(x)?;
            }
        }
        Value::Object(o) => {
            for x in o.values() {
                validate_numbers(x)?;
            }
        }
        _ => {}
    }
    Ok(())
}
fn num(v: &Value, k: &str, d: f32) -> f32 {
    v[k].as_f64().map(|x| x as f32).unwrap_or(d)
}
fn vector(v: &Value, d: f32) -> Vec3 {
    Vec3::new(num(v, "x", d), num(v, "y", d), num(v, "z", d))
}
fn axes(v: Vec3) -> Vec3 {
    Vec3::new(v.x, v.z, v.y)
}
fn rotation(q: Quat) -> Quat {
    let b = Mat3::from_cols(Vec3::X, Vec3::Z, Vec3::Y);
    Quat::from_mat3(&(b * Mat3::from_quat(q) * b))
}
fn unsupported(v: &Value, supported: &[&str], prefix: &str, report: &mut Vec<String>) {
    if let Some(map) = v.as_object() {
        for k in map.keys() {
            if !supported.contains(&k.as_str()) {
                report.push(format!(
                    "{prefix}.{k}: preserved in unity-source; not converted"
                ));
            }
        }
    }
}
struct Binary<'a>(&'a [u8]);
impl Binary<'_> {
    fn word(&mut self) -> Result<u32, String> {
        let b = self.0.get(..4).ok_or("Truncated AMSH")?;
        let n = u32::from_le_bytes(b.try_into().unwrap());
        self.0 = &self.0[4..];
        Ok(n)
    }
    fn count(&mut self) -> Result<usize, String> {
        let n = self.word()? as usize;
        if n > 1_000_000 || n > self.0.len() / 4 {
            return Err("Invalid AMSH count".into());
        }
        Ok(n)
    }
    fn float(&mut self) -> Result<f32, String> {
        let f = f32::from_bits(self.word()?);
        if !f.is_finite() {
            return Err("Nonfinite AMSH value".into());
        }
        Ok(f)
    }
}
fn mesh(bytes: &[u8], report: &mut Vec<String>) -> Result<Mesh, String> {
    let mut b = Binary(bytes);
    if b.word()? != 0x48534d41 {
        return Err("Invalid AMSH magic".into());
    }
    let version = b.word()?;
    if !(1..=4).contains(&version) {
        return Err("Unsupported AMSH version".into());
    }
    let vcount = b.count()?;
    let mut m = Mesh { verts: Vec::with_capacity(vcount), ..Default::default() };
    for _ in 0..vcount {
        m.verts
            .push(axes(Vec3::new(b.float()?, b.float()?, b.float()?)));
    }
    let fcount = b.count()?;
    m.faces.reserve(fcount);
    m.uvs.reserve(fcount);
    for _ in 0..fcount {
        let n = b.count()?;
        if n < 3 {
            return Err("Invalid AMSH polygon".into());
        }
        let mut face = Vec::with_capacity(n);
        let mut uv = Vec::with_capacity(n);
        for _ in 0..n {
            let i = b.word()?;
            if i as usize >= m.verts.len() {
                return Err("AMSH vertex out of range".into());
            }
            face.push(i);
            uv.push(Vec2::new(b.float()?, b.float()?));
        }
        // Unity clockwise faces plus the reflected basis yield Rust CCW faces.
        m.faces.push(face);
        m.uvs.push(uv);
    }
    if version >= 2 {
        let _angle = b.float()?;
        let _subdiv = b.word()?;
        report.push("AMSH smoothAngle/subdivView: preserved, not applied".into());
    }
    if version >= 3 {
        for _ in 0..b.count()? {
            b.word()?;
            b.word()?;
        }
        report.push("AMSH seams: preserved, not converted".into());
    }
    if version >= 4 {
        for _ in 0..b.count()? {
            let mut len = 0usize;
            for shift in (0..35).step_by(7) {
                let x = *b.0.first().ok_or("Truncated AMSH string")?;
                b.0 = &b.0[1..];
                len |= ((x & 127) as usize) << shift;
                if x & 128 == 0 {
                    break;
                }
                if shift == 28 {
                    return Err("Invalid AMSH string length".into());
                }
            }
            let name = b.0.get(..len).ok_or("Truncated AMSH shape name")?;
            std::str::from_utf8(name).map_err(|e| e.to_string())?;
            b.0 = &b.0[len..];
            let count = b.count()?;
            if count != m.verts.len() {
                return Err("Invalid AMSH shape size".into());
            }
            for _ in 0..count {
                b.float()?;
                b.float()?;
                b.float()?;
            }
        }
        report.push("AMSH shape keys: preserved, not converted".into());
    }
    if !b.0.is_empty() {
        return Err("Unexpected AMSH data".into());
    }
    Ok(m)
}

fn resource(base: &Path, uri: &str, archive: &Path) -> Result<PathBuf, String> {
    let p = Path::new(uri);
    if uri.is_empty() || uri.contains(['\\', ':']) || p.is_absolute() {
        return Err(format!("Unsafe Unity resource: {uri}"));
    }
    let target = base.join(p).canonicalize().map_err(|e| e.to_string())?;
    if !target.starts_with(archive) || !target.is_file() {
        return Err(format!("Unity resource escapes copied project: {uri}"));
    }
    Ok(target)
}

fn validate_resources(
    v: &Value,
    base: &Path,
    archive: &Path,
    budget: &mut u64,
) -> Result<(), String> {
    match v {
        Value::Object(map) => {
            for (key, value) in map {
                if key == "uri" {
                    let uri = value.as_str().ok_or("Invalid resource URI")?;
                    if !uri.starts_with("data:") {
                        let bytes = read(&resource(base, uri, archive)?)?;
                        *budget += bytes.len() as u64;
                        if *budget > 512 * 1024 * 1024 {
                            return Err("Model resource budget exceeded".into());
                        }
                    }
                } else if ["byteOffset", "byteStride", "byteLength"].contains(&key.as_str())
                    && value.as_u64().is_some_and(|n| n > LIMIT)
                {
                    return Err("Model byte range limit exceeded".into());
                } else if key == "count" && value.as_u64().is_some_and(|n| n > 1_000_000) {
                    return Err("Model accessor limit exceeded".into());
                }
                validate_resources(value, base, archive, budget)?;
            }
        }
        Value::Array(a) => {
            if a.len() > 10000 {
                return Err("Model array limit exceeded".into());
            }
            for value in a {
                validate_resources(value, base, archive, budget)?;
            }
        }
        _ => {}
    }
    Ok(())
}
fn model(
    path: &Path,
    archive: &Path,
    tm: super::AnimTiming,
) -> Result<Vec<super::ImportNode>, String> {
    let bytes = read(path)?;
    let json = if bytes.starts_with(b"glTF") {
        let header = bytes.get(12..20).ok_or("Truncated GLB")?;
        if &header[4..] != b"JSON" {
            return Err("Missing GLB JSON chunk".into());
        }
        let n = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        bytes.get(20..20 + n).ok_or("Truncated GLB JSON")?
    } else {
        &bytes
    };
    let doc: Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    validate_numbers(&doc)?;
    let mut vertices = 0u64;
    for node in doc["nodes"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if let Some(mi) = node["mesh"].as_u64() {
            for prim in doc["meshes"][mi as usize]["primitives"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[])
            {
                let index = prim["attributes"]["POSITION"]
                    .as_u64()
                    .ok_or("Missing model positions")?;
                let accessor = &doc["accessors"][index as usize];
                if accessor["type"].as_str() != Some("VEC3") {
                    return Err("Model positions must be VEC3".into());
                }
                vertices = vertices.saturating_add(
                    accessor["count"]
                        .as_u64()
                        .ok_or("Missing model vertex count")?,
                );
                if vertices > 1_000_000 {
                    return Err("Model instance geometry budget exceeded".into());
                }
            }
        }
    }

    validate_resources(
        &doc,
        path.parent().ok_or("Missing model folder")?,
        archive,
        &mut 0,
    )?;
    super::gltf::read_nodes(&bytes, path.parent(), tm)
}

/// Returns a new project directory and the complete conversion report.
pub fn import_project(source: &Path, root: &Path) -> Result<(PathBuf, Vec<String>), String> {
    let source = source.canonicalize().map_err(|e| e.to_string())?;
    let candidate = if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(root)
    };
    if candidate.starts_with(&source) {
        return Err("Destination must be outside Unity source".into());
    }
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    if root.starts_with(&source) {
        return Err("Destination must be outside Unity source".into());
    }
    let name = source
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Unity");
    let name = projects::unique_project_name(&root, &format!("{name} Rust"));
    let final_dir = root.join(&name);
    let dst = root.join(format!(".{name}.unity-import"));
    // Reserve atomically; retries cannot reuse an existing project.
    std::fs::create_dir(&dst).map_err(|e| e.to_string())?;
    let result = (|| {
        let archive = dst.join("unity-source");
        copy_tree(&source, &archive, 0, &mut 0, &mut 0)?;
        let v: Value = serde_json::from_slice(&read(&archive.join("scene.json"))?)
            .map_err(|e| e.to_string())?;
        if v["version"].as_u64().unwrap_or(1) != 1 {
            return Err("Unsupported Unity SceneData version".into());
        }
        validate_numbers(&v)?;
        let items = v["items"].as_array().ok_or("Unity items missing")?;
        if items.len() > 10000 {
            return Err("Too many Unity items".into());
        }
        let mut report = vec!["Unity snapshots/versiones and backups retained as raw source, not Rust history. Units unchanged (metres); (x,y,z) → (x,z,y). SceneStore stores world transforms, no parent links.".into()];
        unsupported(
            &v,
            &["version", "items", "fps", "startFrame", "endFrame"],
            "scene",
            &mut report,
        );
        let mut scene = Scene {
            fps: v["fps"].as_u64().unwrap_or(24).clamp(1, 240) as u32,
            frame_start: v["startFrame"]
                .as_i64()
                .unwrap_or(0)
                .clamp(-1_000_000, 1_000_000) as i32,
            frame_end: v["endFrame"]
                .as_i64()
                .unwrap_or(120)
                .clamp(-1_000_000, 1_000_000) as i32,
            ..Default::default()
        };
        for (index, it) in items.iter().enumerate() {
            let label = format!("item[{index}]");
            let mut kind = ObjKind::Empty;
            if let Some(file) = it["meshFile"].as_str().filter(|s| !s.is_empty()) {
                let path = archive.join("meshes").join(safe(file)?);
                kind = ObjKind::Mesh(MeshRef::new(mesh(&read(&path)?, &mut report)?));
            } else {
                report.push(format!(
                    "{label}.kind/modelFile: placeholder; geometry not converted"
                ));
            }
            let mut o = Object::new(0, it["name"].as_str().unwrap_or("Unity object"), kind);
            o.location = axes(vector(&it["position"], 0.));
            o.scale = axes(vector(&it["scale"], 1.));
            let r = vector(&it["rotation"], 0.) * std::f32::consts::PI / 180.;
            o.set_quat(rotation(Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z)));
            o.visible = it["visible"].as_bool().unwrap_or(true);
            o.locked = it["locked"].as_bool().unwrap_or(false);
            o.group = it["group"].as_str().unwrap_or("").into();
            o.material.base_color = [
                num(&it["color"], "r", 1.),
                num(&it["color"], "g", 1.),
                num(&it["color"], "b", 1.),
                num(&it["color"], "a", 1.),
            ];
            o.material.metallic = num(it, "metallic", 0.);
            o.material.roughness = 1. - num(it, "smoothness", 0.45);
            o.material.emission = num(it, "emission", 0.);
            o.opacity = num(it, "opacity", 1.);
            for (field, slot) in [
                ("texture", &mut o.material.base_tex),
                ("normalMap", &mut o.material.normal_tex),
                ("emissionMap", &mut o.material.emit_tex),
            ] {
                if let Some(s) = it[field].as_str().filter(|s| !s.is_empty()) {
                    let rel = Path::new("unity-source/textures").join(safe(s)?);
                    if !dst.join(&rel).is_file() {
                        return Err(format!("Missing texture: {s}"));
                    }
                    slot.path = rel.to_string_lossy().into_owned();
                }
            }
            if let Some(keys) = it["keys"].as_array() {
                for (ki, k) in keys.iter().enumerate() {
                    let skip = k["skip"].as_u64().unwrap_or(0);
                    let frame = num(k, "frame", 0.);
                    let interpolation = match k["interp"].as_str().unwrap_or("") {
                        "linear" => Interp::Linear,
                        "constant" => Interp::Constant,
                        other => {
                            report.push(format!(
                                "{label}.keys[{ki}].interp {other:?}: approximated as linear"
                            ));
                            Interp::Linear
                        }
                    };
                    let pos = axes(vector(&k["position"], 0.));
                    let scale = axes(vector(&k["scale"], 1.));
                    let q = Quat::from_xyzw(
                        num(&k["rotation"], "x", 0.),
                        num(&k["rotation"], "y", 0.),
                        num(&k["rotation"], "z", 0.),
                        num(&k["rotation"], "w", 1.),
                    );
                    if q.length_squared() < 0.00001 {
                        return Err("Invalid Unity key quaternion".into());
                    }
                    let mut ko = Object::new(0, "key", ObjKind::Empty);
                    ko.set_quat(rotation(q.normalize()));
                    for (bit, values, paths) in [
                        (1, pos, crate::scene::KEY_LOC),
                        (2, ko.rotation, crate::scene::KEY_ROT),
                        (4, scale, crate::scene::KEY_SCALE),
                    ] {
                        if skip & bit == 0 {
                            for axis in 0..3 {
                                o.action
                                    .curves
                                    .entry(paths[axis].into())
                                    .or_default()
                                    .insert(frame, values[axis], interpolation);
                            }
                        }
                    }
                    unsupported(
                        k,
                        &["skip", "frame", "position", "rotation", "scale", "interp"],
                        &format!("{label}.keys[{ki}]"),
                        &mut report,
                    );
                }
                report.push(format!("{label}.keys.rotation: Euler interpolation approximates Unity quaternion interpolation"));
            }
            unsupported(
                it,
                &[
                    "keys",
                    "name",
                    "position",
                    "rotation",
                    "scale",
                    "visible",
                    "locked",
                    "group",
                    "color",
                    "metallic",
                    "smoothness",
                    "emission",
                    "opacity",
                    "texture",
                    "normalMap",
                    "emissionMap",
                    "meshFile",
                ],
                &label,
                &mut report,
            );
            let holder = scene.add(o);
            if it["meshFile"].as_str().unwrap_or("").is_empty() {
                if let Some(file) = it["modelFile"].as_str().filter(|s| !s.is_empty()) {
                    let path = archive.join("models").join(safe(file)?);
                    if !path.is_file() {
                        return Err(format!("Missing model: {file}"));
                    }
                    if matches!(
                        path.extension().and_then(|s| s.to_str()),
                        Some("glb" | "gltf")
                    ) {
                        let nodes = model(&path, &archive, super::AnimTiming::of(&scene))?;
                        let ids = super::add_to_scene(&mut scene, nodes, Vec3::ZERO);
                        // glTFast reflects X; compose that with Unity Y-up → Rust Z-up.
                        let basis = glam::Mat4::from_scale(Vec3::new(-1., -1., 1.));
                        for id in ids {
                            let obj = scene.get_mut(id).ok_or("Missing imported node")?;
                            if obj.parent.is_none() {
                                obj.set_local_matrix(basis * obj.local_matrix());
                                obj.parent = Some(holder);
                            }
                            for slot in [
                                &mut obj.material.base_tex,
                                &mut obj.material.normal_tex,
                                &mut obj.material.emit_tex,
                            ] {
                                if !slot.path.is_empty() {
                                    slot.path =
                                        resource(path.parent().unwrap(), &slot.path, &archive)?
                                            .strip_prefix(&dst)
                                            .map_err(|e| e.to_string())?
                                            .to_string_lossy()
                                            .into_owned();
                                }
                            }
                        }
                        report.push(format!("{label}.modelFile: glTF nodes/materials imported; primitive material merging and rig limitations follow existing Rust importer; Unity mats overrides not applied"));
                    } else {
                        report.push(format!(
                            "{label}.modelFile {file}: format retained, not converted"
                        ));
                    }
                }
            }
        }
        projects::save_project_scene(&dst, &scene.to_json())?;
        std::fs::write(dst.join("unity-import-report.txt"), report.join("\n"))
            .map_err(|e| e.to_string())?;
        // Publish only a complete conversion. Reserve final name without replacing it.
        std::fs::create_dir(&final_dir).map_err(|e| e.to_string())?;
        let publish = (|| -> Result<(), String> {
            // Move into our exclusively reserved directory on every platform.
            // scene.atlas is published last, after all of its resources.
            for entry in std::fs::read_dir(&dst).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                if entry.file_name() != "scene.atlas" {
                    std::fs::rename(entry.path(), final_dir.join(entry.file_name()))
                        .map_err(|e| e.to_string())?;
                }
            }
            std::fs::rename(dst.join("scene.atlas"), final_dir.join("scene.atlas"))
                .map_err(|e| e.to_string())?;
            std::fs::remove_dir(&dst).map_err(|e| e.to_string())
        })();
        if let Err(e) = publish {
            let _ = std::fs::remove_dir_all(&final_dir);
            return Err(e);
        }
        Ok((final_dir.clone(), report))
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&dst);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fixture() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "atlas-unity-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(path.join("source/meshes")).unwrap();
        path
    }
    fn geometry() -> Vec<u8> {
        let mut b = Vec::new();
        for n in [0x48534d41u32, 4, 3] {
            b.extend(n.to_le_bytes());
        }
        for p in [[0f32, 0., 0.], [1., 0., 0.], [0., 1., 0.]] {
            for f in p {
                b.extend(f.to_le_bytes());
            }
        }
        for n in [1u32, 3] {
            b.extend(n.to_le_bytes());
        }
        for (i, uv) in [(0u32, [0f32, 0.]), (1, [1., 0.]), (2, [0., 1.])] {
            b.extend(i.to_le_bytes());
            for f in uv {
                b.extend(f.to_le_bytes());
            }
        }
        b.extend(60f32.to_le_bytes());
        for n in [0u32, 0, 0] {
            b.extend(n.to_le_bytes());
        }
        b
    }
    #[test]
    fn portable_copy_reopens_and_preserves_source() {
        let p = fixture();
        let src = p.join("source");
        let binary = geometry();
        std::fs::write(src.join("meshes/a.amsh"), &binary).unwrap();
        std::fs::create_dir(src.join("textures")).unwrap();
        std::fs::write(src.join("textures/a.png"), b"synthetic texture").unwrap();
        std::fs::create_dir(src.join("versiones")).unwrap();
        std::fs::write(src.join("versiones/20260101_010000.json"), b"raw snapshot").unwrap();
        let json = json!({"version":1,"fps":24,"items":[{"id":"one","kind":"cube","name":"test","v":3,"meshFile":"a.amsh","position":{"x":1,"y":2,"z":3},"group":"selection","texture":"a.png","keys":[{"frame":5,"position":{"x":2,"y":3,"z":4},"skip":6,"interp":"linear"}]}]}).to_string();
        std::fs::write(src.join("scene.json"), &json).unwrap();
        let (dst, report) = import_project(&src, &p.join("projects")).unwrap();
        let (saved, _) = projects::load_project_scene(&dst).unwrap();
        let scene = Scene::from_json(&saved).unwrap();
        let o = &scene.objects[0];
        assert_eq!(o.location, Vec3::new(1., 3., 2.));
        assert_eq!(o.group, "selection");
        assert_eq!(o.mesh().unwrap().verts[2], Vec3::Z);
        assert_eq!(o.mesh().unwrap().uvs[0][1], Vec2::X);
        assert_eq!(o.action.curves["location.2"].eval(5.), Some(3.));
        assert_eq!(
            std::fs::read(dst.join(&o.material.base_tex.path)).unwrap(),
            b"synthetic texture"
        );
        assert!(report.iter().any(|s| s.contains("raw source")));
        assert_eq!(
            std::fs::read(src.join("scene.json")).unwrap(),
            json.as_bytes()
        );
        assert_eq!(std::fs::read(src.join("meshes/a.amsh")).unwrap(), binary);
        let (second, _) = import_project(&src, &p.join("projects")).unwrap();
        assert_ne!(dst, second);
        std::fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn gltf_parent_resources_hierarchy_and_escape() {
        let p = fixture();
        let src = p.join("source");
        std::fs::create_dir_all(src.join("models/sub")).unwrap();
        let mut bytes = Vec::new();
        for v in [[0f32, 0., 0.], [1., 0., 0.], [0., 1., 0.]] {
            for f in v {
                bytes.extend(f.to_le_bytes());
            }
        }
        std::fs::write(src.join("models/geometry.bin"), bytes).unwrap();
        let doc = json!({"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
            "nodes":[{"name":"parent","mesh":0,"children":[1],"translation":[1,2,3]},{"name":"child","mesh":0,"translation":[0,1,0]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
            "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[0.2,0.3,0.4,1]}}],
            "buffers":[{"uri":"../geometry.bin","byteLength":36}],"bufferViews":[{"buffer":0,"byteLength":36}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}]});
        std::fs::write(src.join("models/sub/model.gltf"), doc.to_string()).unwrap();
        std::fs::write(
            src.join("scene.json"),
            json!({"version":1,"items":[{"name":"holder","modelFile":"sub/model.gltf"}]})
                .to_string(),
        )
        .unwrap();
        let (dst, _) = import_project(&src, &p.join("projects")).unwrap();
        let (saved, _) = projects::load_project_scene(&dst).unwrap();
        let scene = Scene::from_json(&saved).unwrap();
        assert_eq!(scene.objects.len(), 3);
        assert_eq!(scene.objects[2].parent, Some(scene.objects[1].id));
        assert_eq!(scene.objects[1].parent, Some(scene.objects[0].id));
        assert_eq!(scene.objects[1].material.base_color, [0.2, 0.3, 0.4, 1.]);
        assert!(
            (scene
                .world_matrix(scene.objects[1].id)
                .transform_point3(Vec3::ZERO)
                - Vec3::new(-1., 3., 2.))
            .length()
                < 1e-5
        );
        let archive = dst.join("unity-source");
        assert!(resource(&archive.join("models/sub"), "../geometry.bin", &archive).is_ok());
        std::fs::write(p.join("outside.bin"), b"outside").unwrap();
        assert!(resource(&archive, "../../../outside.bin", &archive).is_err());
        std::fs::remove_dir_all(p).unwrap();
    }

    #[test]
    fn malformed_missing_and_unsafe_leave_no_project() {
        let p = fixture();
        let src = p.join("source");
        let root = p.join("projects");
        for input in [
            "{}".to_string(),
            "bad json".into(),
            json!({"items":[{"meshFile":"../escape"}]}).to_string(),
            json!({"items":[{"meshFile":"missing.amsh"}]}).to_string(),
            json!({"version":999,"items":[]}).to_string(),
        ] {
            std::fs::write(src.join("scene.json"), input).unwrap();
            assert!(import_project(&src, &root).is_err());
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        }
        for n in 0..geometry().len() {
            assert!(mesh(&geometry()[..n], &mut vec![]).is_err());
        }
        for path in ["/tmp/a", "../a", "a/../../b", "C:/a", "a\\b"] {
            assert!(safe(path).is_err());
        }
        assert!(import_project(&src, &src.join("nested")).is_err());
        std::fs::remove_dir_all(p).unwrap();
    }
}
