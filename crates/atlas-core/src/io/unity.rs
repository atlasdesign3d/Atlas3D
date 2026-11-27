//! Explicit Unity SceneStore migration. Never used by the native scene loader.
use crate::{mesh::{Mesh, MeshRef}, projects, scene::{ObjKind, Object, Scene}};
use glam::{EulerRot, Mat3, Quat, Vec2, Vec3};
use crate::anim::Interp;
use serde_json::Value;
use std::{io::Read, path::{Component, Path, PathBuf}};

const LIMIT: u64 = 64 * 1024 * 1024;
fn read(path: &Path) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path).map_err(|e| e.to_string())?.take(LIMIT + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT { return Err("Unity file exceeds 64 MiB".into()); }
    Ok(bytes)
}
fn safe(s: &str) -> Result<&Path, String> {
    let p = Path::new(s);
    if s.contains(['\\', ':']) || p.components().any(|c| !matches!(c, Component::Normal(_))) || s.is_empty() {
        return Err(format!("Unsafe Unity reference: {s}"));
    }
    Ok(p)
}
fn copy_tree(src: &Path, dst: &Path, depth: usize, count: &mut usize, total: &mut u64) -> Result<(), String> {
    if depth > 24 { return Err("Unity folder nesting limit".into()); }
    std::fs::create_dir(dst).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        *count += 1;
        if *count > 10000 { return Err("Unity file count limit".into()); }
        let ty = entry.file_type().map_err(|e| e.to_string())?;
        let target = dst.join(entry.file_name());
        if ty.is_dir() { copy_tree(&entry.path(), &target, depth + 1, count, total)?; }
        else if ty.is_file() {
            let bytes = read(&entry.path())?;
            *total += bytes.len() as u64;
            if *total > 512 * 1024 * 1024 { return Err("Unity project exceeds 512 MiB".into()); }
            std::fs::write(target, bytes).map_err(|e| e.to_string())?;
        } else { return Err("Unity project contains a symlink or special file".into()); }
    }
    Ok(())
}
fn num(v: &Value, k: &str, d: f32) -> f32 { v[k].as_f64().map(|x| x as f32).unwrap_or(d) }
fn vector(v: &Value, d: f32) -> Vec3 { Vec3::new(num(v,"x",d), num(v,"y",d), num(v,"z",d)) }
fn axes(v: Vec3) -> Vec3 { Vec3::new(v.x, v.z, v.y) }
fn rotation(q: Quat) -> Quat {
    let b = Mat3::from_cols(Vec3::X, Vec3::Z, Vec3::Y);
    Quat::from_mat3(&(b * Mat3::from_quat(q) * b))
}
fn unsupported(v: &Value, supported: &[&str], prefix: &str, report: &mut Vec<String>) {
    if let Some(map) = v.as_object() { for k in map.keys() {
        if !supported.contains(&k.as_str()) { report.push(format!("{prefix}.{k}: preserved in unity-source; not converted")); }
    }}
}
struct Binary<'a>(&'a [u8]);
impl Binary<'_> {
    fn word(&mut self) -> Result<u32,String> {
        let b = self.0.get(..4).ok_or("Truncated AMSH")?;
        let n = u32::from_le_bytes(b.try_into().unwrap()); self.0 = &self.0[4..]; Ok(n)
    }
    fn count(&mut self) -> Result<usize,String> {
        let n = self.word()? as usize;
        if n > 1_000_000 || n > self.0.len()/4 { return Err("Invalid AMSH count".into()); } Ok(n)
    }
    fn float(&mut self) -> Result<f32,String> {
        let f = f32::from_bits(self.word()?); if !f.is_finite() { return Err("Nonfinite AMSH value".into()); } Ok(f)
    }
}
fn mesh(bytes: &[u8], report: &mut Vec<String>) -> Result<Mesh,String> {
    let mut b = Binary(bytes);
    if b.word()? != 0x48534d41 { return Err("Invalid AMSH magic".into()); }
    let version = b.word()?;
    if !(1..=4).contains(&version) { return Err("Unsupported AMSH version".into()); }
    let mut m = Mesh::default();
    for _ in 0..b.count()? { m.verts.push(axes(Vec3::new(b.float()?,b.float()?,b.float()?))); }
    for _ in 0..b.count()? {
        let n = b.count()?; if n < 3 { return Err("Invalid AMSH polygon".into()); }
        let mut face = Vec::new(); let mut uv = Vec::new();
        for _ in 0..n {
            let i = b.word()?; if i as usize >= m.verts.len() { return Err("AMSH vertex out of range".into()); }
            face.push(i); uv.push(Vec2::new(b.float()?, b.float()?));
        }
        // Unity clockwise faces plus the reflected basis yield Rust CCW faces.
        m.faces.push(face); m.uvs.push(uv);
    }
    if version >= 2 { let _angle = b.float()?; let _subdiv = b.word()?;
        report.push("AMSH smoothAngle/subdivView: preserved, not applied".into()); }
    if version >= 3 { for _ in 0..b.count()? { b.word()?; b.word()?; }
        report.push("AMSH seams: preserved, not converted".into()); }
    if version >= 4 {
        for _ in 0..b.count()? {
            let mut len = 0usize;
            for shift in (0..35).step_by(7) {
                let x = *b.0.first().ok_or("Truncated AMSH string")?;
                b.0 = &b.0[1..]; len |= ((x & 127) as usize) << shift;
                if x & 128 == 0 { break; }
                if shift == 28 { return Err("Invalid AMSH string length".into()); }
            }
            let name = b.0.get(..len).ok_or("Truncated AMSH shape name")?;
            std::str::from_utf8(name).map_err(|e| e.to_string())?;
            b.0 = &b.0[len..];
            let count = b.count()?;
            if count != m.verts.len() { return Err("Invalid AMSH shape size".into()); }
            for _ in 0..count { b.float()?; b.float()?; b.float()?; }
        }
        report.push("AMSH shape keys: preserved, not converted".into());
    }
    if !b.0.is_empty() { return Err("Unexpected AMSH data".into()); }
    Ok(m)
}

/// Returns a new project directory and the complete conversion report.
pub fn import_project(source: &Path, root: &Path) -> Result<(PathBuf, Vec<String>), String> {
    let source = source.canonicalize().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    if root.starts_with(&source) { return Err("Destination must be outside Unity source".into()); }
    let name = source.file_name().and_then(|s| s.to_str()).unwrap_or("Unity");
    let name = projects::unique_project_name(&root, &format!("{name} Rust"));
    let dst = root.join(name);
    // Reserve atomically; retries cannot reuse an existing project.
    std::fs::create_dir(&dst).map_err(|e| e.to_string())?;
    let result = (|| {
        let archive = dst.join("unity-source");
        copy_tree(&source, &archive, 0, &mut 0, &mut 0)?;
        let v: Value = serde_json::from_slice(&read(&archive.join("scene.json"))?).map_err(|e| e.to_string())?;
        if v["version"].as_u64().unwrap_or(1) != 1 { return Err("Unsupported Unity SceneData version".into()); }
        let items = v["items"].as_array().ok_or("Unity items missing")?;
        if items.len() > 10000 { return Err("Too many Unity items".into()); }
        let mut report = vec!["Unity snapshots/versiones and backups retained as raw source, not Rust history. Units unchanged (metres); (x,y,z) → (x,z,y). SceneStore stores world transforms, no parent links.".into()];
        unsupported(&v, &["version","items","fps","startFrame","endFrame"], "scene", &mut report);
        let mut scene = Scene { fps: v["fps"].as_u64().unwrap_or(24).clamp(1,240) as u32, frame_start: v["startFrame"].as_i64().unwrap_or(0).clamp(-1_000_000,1_000_000) as i32, frame_end: v["endFrame"].as_i64().unwrap_or(120).clamp(-1_000_000,1_000_000) as i32, ..Default::default() };
        for (index,it) in items.iter().enumerate() {
            let label = format!("item[{index}]");
            let mut kind = ObjKind::Empty;
            if let Some(file) = it["meshFile"].as_str().filter(|s| !s.is_empty()) {
                let path = archive.join("meshes").join(safe(file)?);
                kind = ObjKind::Mesh(MeshRef::new(mesh(&read(&path)?, &mut report)?));
            } else { report.push(format!("{label}.kind/modelFile: placeholder; geometry not converted")); }
            let mut o = Object::new(0, it["name"].as_str().unwrap_or("Unity object"), kind);
            o.location = axes(vector(&it["position"],0.));
            o.scale = axes(vector(&it["scale"],1.));
            let r = vector(&it["rotation"],0.) * std::f32::consts::PI/180.;
            o.set_quat(rotation(Quat::from_euler(EulerRot::YXZ,r.y,r.x,r.z)));
            o.visible = it["visible"].as_bool().unwrap_or(true); o.locked = it["locked"].as_bool().unwrap_or(false);
            o.group = it["group"].as_str().unwrap_or("").into();
            o.material.base_color = [num(&it["color"],"r",1.),num(&it["color"],"g",1.),num(&it["color"],"b",1.),num(&it["color"],"a",1.)];
            o.material.metallic = num(it,"metallic",0.); o.material.roughness = 1.-num(it,"smoothness",0.45); o.material.emission = num(it,"emission",0.); o.opacity = num(it,"opacity",1.);
            for (field,slot) in [("texture",&mut o.material.base_tex),("normalMap",&mut o.material.normal_tex),("emissionMap",&mut o.material.emit_tex)] {
                if let Some(s) = it[field].as_str().filter(|s| !s.is_empty()) {
                    let rel = Path::new("unity-source/textures").join(safe(s)?);
                    if !dst.join(&rel).is_file() { return Err(format!("Missing texture: {s}")); }
                    slot.path = rel.to_string_lossy().into_owned();
                }
            }
            if let Some(keys) = it["keys"].as_array() {
                for (ki,k) in keys.iter().enumerate() {
                    let skip = k["skip"].as_u64().unwrap_or(0);
                    let frame = num(k,"frame",0.);
                    let interpolation = match k["interp"].as_str().unwrap_or("") {
                        "linear" => Interp::Linear,
                        "constant" => Interp::Constant,
                        other => { report.push(format!("{label}.keys[{ki}].interp {other:?}: approximated as linear")); Interp::Linear }
                    };
                    let pos = axes(vector(&k["position"],0.));
                    let scale = axes(vector(&k["scale"],1.));
                    let q = Quat::from_xyzw(num(&k["rotation"],"x",0.),num(&k["rotation"],"y",0.),num(&k["rotation"],"z",0.),num(&k["rotation"],"w",1.));
                    if q.length_squared() < 0.00001 { return Err("Invalid Unity key quaternion".into()); }
                    let mut ko = Object::new(0,"key",ObjKind::Empty); ko.set_quat(rotation(q.normalize()));
                    for (bit,values,paths) in [(1,pos,crate::scene::KEY_LOC),(2,ko.rotation,crate::scene::KEY_ROT),(4,scale,crate::scene::KEY_SCALE)] {
                        if skip & bit == 0 { for axis in 0..3 {
                            o.action.curves.entry(paths[axis].into()).or_default().insert(frame,values[axis],interpolation);
                        }}
                    }
                    unsupported(k,&["skip","frame","position","rotation","scale","interp"],&format!("{label}.keys[{ki}]"),&mut report);
                }
                report.push(format!("{label}.keys.rotation: Euler interpolation approximates Unity quaternion interpolation"));
            }
            unsupported(it,&["keys","name","position","rotation","scale","visible","locked","group","color","metallic","smoothness","emission","opacity","texture","normalMap","emissionMap","meshFile"],&label,&mut report);
            scene.add(o);
        }
        projects::save_project_scene(&dst,&scene.to_json())?;
        std::fs::write(dst.join("unity-import-report.txt"),report.join("\n")).map_err(|e| e.to_string())?;
        Ok((dst.clone(),report))
    })();
    if result.is_err() { let _ = std::fs::remove_dir_all(&dst); }
    result
}
