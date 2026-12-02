//! Wavefront OBJ: reads groups/objects, `vt` UVs and MTL materials with
//! texture maps; writes `vt` UVs plus an optional `.mtl` sidecar.

use super::{parse_i64_ascii, push_f32_fixed6, push_usize, y_up_to_z_up, z_up_to_y_up, ImportKind, ImportNode, Imported};
use crate::mesh::Mesh;
use crate::scene::Material;
use crate::texture::TextureSlot;
use glam::{Mat4, Vec2, Vec3};
use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;

/// One material from a `.mtl` file (only what ATLAS 3D uses).
#[derive(Clone, Debug, Default)]
pub struct MtlMat {
    pub color: [f32; 4],
    pub map_kd: Option<String>,
    pub map_bump: Option<String>,
    pub map_ke: Option<String>,
}

pub fn parse_mtl(text: &str) -> HashMap<String, MtlMat> {
    let mut mats: HashMap<String, MtlMat> = HashMap::new();
    let mut cur: Option<String> = None;
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("newmtl") => {
                let n = it.collect::<Vec<_>>().join(" ");
                cur = Some(n.clone());
                mats.entry(n).or_insert(MtlMat { color: [0.8, 0.8, 0.8, 1.0], ..Default::default() });
            }
            Some("Kd") => {
                if let Some(m) = cur.as_ref().and_then(|n| mats.get_mut(n)) {
                    let c: Vec<f32> = it.take(3).filter_map(|s| s.parse().ok()).collect();
                    if c.len() == 3 {
                        m.color[0] = c[0];
                        m.color[1] = c[1];
                        m.color[2] = c[2];
                    }
                }
            }
            Some("d") => {
                if let (Some(m), Some(v)) = (cur.as_ref().and_then(|n| mats.get_mut(n)), it.next().and_then(|s| s.parse::<f32>().ok())) {
                    m.color[3] = v.clamp(0.0, 1.0);
                }
            }
            Some("Tr") => {
                if let (Some(m), Some(v)) = (cur.as_ref().and_then(|n| mats.get_mut(n)), it.next().and_then(|s| s.parse::<f32>().ok())) {
                    m.color[3] = (1.0 - v).clamp(0.0, 1.0);
                }
            }
            Some("map_Kd" | "map_kd") => {
                if let Some(m) = cur.as_ref().and_then(|n| mats.get_mut(n)) {
                    m.map_kd = Some(map_path(it));
                }
            }
            Some("map_Bump" | "map_bump" | "bump" | "norm") => {
                if let Some(m) = cur.as_ref().and_then(|n| mats.get_mut(n)) {
                    m.map_bump = Some(map_path(it));
                }
            }
            Some("map_Ke" | "map_ke") => {
                if let Some(m) = cur.as_ref().and_then(|n| mats.get_mut(n)) {
                    m.map_ke = Some(map_path(it));
                }
            }
            _ => {}
        }
    }
    mats
}

/// The file a `map_*` line points at (skips `-o`/`-s` style options).
fn map_path<'a>(it: impl Iterator<Item = &'a str>) -> String {
    let parts: Vec<&str> = it.collect();
    if parts.first().is_some_and(|p| p.starts_with('-')) {
        parts.last().unwrap_or(&"").to_string()
    } else {
        parts.join(" ")
    }
}

fn resolve_tex(dir: Option<&Path>, path: &Option<String>) -> TextureSlot {
    let Some(rel) = path else { return TextureSlot::default() };
    if rel.is_empty() {
        return TextureSlot::default();
    }
    let mut slot = TextureSlot::default();
    let found = dir.map(|d| d.join(rel)).filter(|p| p.exists()).or_else(|| {
        let p = Path::new(rel);
        p.exists().then(|| p.to_path_buf())
    });
    match found {
        Some(p) => {
            slot.path = p.to_string_lossy().to_string();
            // Imports embed unconditionally: the bytes have no other home.
            if let Ok(bytes) = std::fs::read(&p) {
                slot.embed_force(&bytes, crate::texture::mime_for_path(rel));
            }
        }
        // Keep the unresolved name; the app may resolve it later.
        None => slot.path = rel.clone(),
    }
    slot
}

fn mtl_material(dir: Option<&Path>, m: &MtlMat) -> Material {
    Material {
        base_color: m.color,
        base_tex: resolve_tex(dir, &m.map_kd),
        normal_tex: resolve_tex(dir, &m.map_bump),
        emit_tex: resolve_tex(dir, &m.map_ke),
        ..Default::default()
    }
}

pub fn read(text: &str, default_name: &str) -> Result<Vec<Imported>, String> {
    read_with_dir(text, default_name, None)
}

/// Read OBJ text, resolving `mtllib` files inside `dir` (textures embedded).
pub fn read_with_dir(text: &str, default_name: &str, dir: Option<&Path>) -> Result<Vec<Imported>, String> {
    let mut mats: HashMap<String, MtlMat> = HashMap::new();
    if let Some(dir) = dir {
        for line in text.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("mtllib") {
                let mut it = trimmed.split_ascii_whitespace();
                if it.next() == Some("mtllib") {
                    for f in it {
                        if let Ok(t) = std::fs::read_to_string(dir.join(f)) {
                            mats.extend(parse_mtl(&t));
                        }
                    }
                }
            }
        }
    }
    let mut mat_cache: HashMap<String, Material> = HashMap::new();
    let est = text.len() / 80;
    let mut positions: Vec<Vec3> = Vec::with_capacity(est);
    let mut texcoords: Vec<Vec2> = Vec::with_capacity(est);
    let mut out: Vec<Imported> = Vec::new();
    let mut cur_name = default_name.to_string();
    let mut cur = Mesh::default();
    let mut cur_mtl: Option<String> = None;
    let mut remap: Vec<u32> = Vec::new();
    let mut touched: Vec<usize> = Vec::new();
    let mut flush = |name: &str,
                     m: &mut Mesh,
                     remap: &mut [u32],
                     touched: &mut Vec<usize>,
                     mtl: &mut Option<String>,
                     out: &mut Vec<Imported>| {
        if !m.faces.is_empty() {
            m.fix_uvs();
            let mut imp = Imported { name: name.to_string(), mesh: std::mem::take(m), matrix: Mat4::IDENTITY, color: None, material: None };
            if let Some(mn) = mtl.as_ref() {
                if let Some(mm) = mats.get(mn) {
                    imp.color = Some(mm.color);
                    let resolved = mat_cache.entry(mn.clone()).or_insert_with(|| mtl_material(dir, mm));
                    imp.material = Some(resolved.clone());
                }
            }
            out.push(imp);
        }
        *m = Mesh::default();
        for &gi in touched.iter() {
            remap[gi] = u32::MAX;
        }
        touched.clear();
        *mtl = None;
    };
    for (ln, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut it = trimmed.split_ascii_whitespace();
        match it.next() {
            Some("v") => {
                let mut c = [0.0f32; 3];
                let mut k = 0usize;
                for tok in it.take(3) {
                    if let Ok(v) = tok.parse::<f32>() {
                        c[k] = v;
                        k += 1;
                    }
                }
                if k < 3 {
                    return Err(format!("line {}: bad vertex", ln + 1));
                }
                positions.push(y_up_to_z_up(Vec3::new(c[0], c[1], c[2])));
            }
            Some("vt") => {
                let mut c = [0.0f32; 2];
                let mut k = 0usize;
                for tok in it.take(2) {
                    if let Ok(v) = tok.parse::<f32>() {
                        c[k] = v;
                        k += 1;
                    }
                }
                if k == 2 {
                    texcoords.push(Vec2::new(c[0], c[1])); // OBJ V = 0 is the bottom, like us
                }
            }
            Some("o") | Some("g") => {
                let n = it.collect::<Vec<_>>().join(" ");
                flush(&cur_name, &mut cur, &mut remap, &mut touched, &mut cur_mtl, &mut out);
                if !n.is_empty() {
                    cur_name = n;
                }
            }
            Some("usemtl") => {
                let n = it.collect::<Vec<_>>().join(" ");
                if !cur.faces.is_empty() {
                    // New material: finish the current object so each part
                    // keeps its own (names are de-duplicated on import).
                    flush(&cur_name, &mut cur, &mut remap, &mut touched, &mut cur_mtl, &mut out);
                }
                cur_mtl = Some(n);
            }
            Some("f") => {
                if remap.len() < positions.len() {
                    remap.resize(positions.len(), u32::MAX);
                }
                let mut face = Vec::with_capacity(4);
                let mut fuv: Vec<Vec2> = if !cur.uvs.is_empty() || !texcoords.is_empty() {
                    Vec::with_capacity(4)
                } else {
                    Vec::new()
                };
                let mut any_vt = false;
                for tok in it {
                    let (v_str, vt_str) = match tok.find('/') {
                        None => (tok, None),
                        Some(s1) => {
                            let rest = &tok[s1 + 1..];
                            let vt = match rest.find('/') {
                                Some(s2) => &rest[..s2],
                                None => rest,
                            };
                            (&tok[..s1], if vt.is_empty() { None } else { Some(vt) })
                        }
                    };
                    let idx: i64 = parse_i64_ascii(v_str).ok_or_else(|| format!("line {}: bad face", ln + 1))?;
                    let vti: Option<i64> = vt_str.and_then(parse_i64_ascii);
                    let gi = if idx < 0 { positions.len() as i64 + idx } else { idx - 1 };
                    if gi < 0 || gi as usize >= positions.len() {
                        return Err(format!("line {}: face index out of range", ln + 1));
                    }
                    let gi = gi as usize;
                    let mut li = remap[gi];
                    if li == u32::MAX {
                        li = cur.verts.len() as u32;
                        cur.verts.push(positions[gi]);
                        remap[gi] = li;
                        touched.push(gi);
                    }
                    face.push(li);
                    if !cur.uvs.is_empty() || !texcoords.is_empty() || vti.is_some() {
                        // A bad/missing vt degrades to (0, 0) instead of failing the import.
                        let uv = vti
                            .map(|t| if t < 0 { texcoords.len() as i64 + t } else { t - 1 })
                            .and_then(|t| if t >= 0 { texcoords.get(t as usize).copied() } else { None })
                            .unwrap_or(Vec2::ZERO);
                        if vti.is_some() && !any_vt && fuv.len() < face.len() - 1 {
                            fuv.resize(face.len() - 1, Vec2::ZERO);
                        }
                        any_vt |= vti.is_some();
                        fuv.push(uv);
                    }
                }
                if face.len() >= 3 {
                    cur.faces.push(face);
                    if any_vt && cur.uvs.is_empty() {
                        // First textured face: pad the earlier faces, then push.
                        cur.uvs = vec![Vec::new(); cur.faces.len() - 1];
                        cur.uvs.push(fuv);
                    } else if !cur.uvs.is_empty() {
                        cur.push_face_uv(fuv);
                    }
                }
            }
            Some("s") => cur.smooth = it.next().is_some_and(|s| s != "off" && s != "0"),
            _ => {}
        }
    }
    flush(&cur_name, &mut cur, &mut remap, &mut touched, &mut cur_mtl, &mut out);
    Ok(out)
}

/// Read OBJ text into `ImportNode`s where each `o`/`g` group remains a single
/// mesh with multi-`usemtl` materials preserved in `Mesh::face_materials` and
/// `ImportKind::Mesh::extra_materials`.
pub fn read_nodes(text: &str, default_name: &str, dir: Option<&Path>) -> Result<Vec<ImportNode>, String> {
    read_nodes_with_mtl(text, default_name, dir, None)
}

/// Like [`read_nodes`], with optional inline `.mtl` text (merged with any
/// `mtllib` files resolved inside `dir`).
pub fn read_nodes_with_mtl(
    text: &str,
    default_name: &str,
    dir: Option<&Path>,
    mtl_text: Option<&str>,
) -> Result<Vec<ImportNode>, String> {
    let mut mats: HashMap<String, MtlMat> = HashMap::new();
    if let Some(dir) = dir {
        for line in text.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("mtllib") {
                let mut it = trimmed.split_ascii_whitespace();
                if it.next() == Some("mtllib") {
                    for f in it {
                        if let Ok(t) = std::fs::read_to_string(dir.join(f)) {
                            mats.extend(parse_mtl(&t));
                        }
                    }
                }
            }
        }
    }
    if let Some(inline) = mtl_text {
        mats.extend(parse_mtl(inline));
    }
    let mut mat_cache: HashMap<String, Material> = HashMap::new();
    let est = text.len() / 80;
    let mut positions: Vec<Vec3> = Vec::with_capacity(est);
    let mut texcoords: Vec<Vec2> = Vec::with_capacity(est);
    let mut out: Vec<ImportNode> = Vec::new();
    let mut cur_name = default_name.to_string();
    let mut cur = Mesh::default();
    let mut cur_mtl: Option<String> = None;
    let mut slot_names: Vec<(Option<String>, u16)> = Vec::new();
    let mut slot_mats: Vec<(Option<[f32; 4]>, Option<Material>)> = Vec::new();
    let mut face_mats: Vec<u16> = Vec::new();
    let mut remap: Vec<u32> = Vec::new();
    let mut touched: Vec<usize> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    let flush = |name: &str,
                 m: &mut Mesh,
                 remap: &mut [u32],
                 touched: &mut Vec<usize>,
                 slot_names: &mut Vec<(Option<String>, u16)>,
                 slot_mats: &mut Vec<(Option<[f32; 4]>, Option<Material>)>,
                 face_mats: &mut Vec<u16>,
                 out: &mut Vec<ImportNode>| {
        if !m.faces.is_empty() {
            m.fix_uvs();
            if slot_mats.len() > 1 {
                m.face_materials = std::mem::take(face_mats);
                m.compact_face_materials();
            } else {
                face_mats.clear();
            }
            let mut iter = slot_mats.drain(..);
            let (color, material) = iter.next().unwrap_or((None, None));
            let extra_materials: Vec<Material> = iter
                .map(|(bc, mat)| {
                    mat.unwrap_or_else(|| Material {
                        base_color: bc.unwrap_or_else(|| Material::default().base_color),
                        ..Default::default()
                    })
                })
                .collect();
            out.push(ImportNode {
                name: name.to_string(),
                kind: ImportKind::Mesh {
                    mesh: std::mem::take(m),
                    color,
                    material,
                    extra_materials,
                },
                parent: None,
                matrix: Mat4::IDENTITY,
                action: Default::default(),
            });
        }
        *m = Mesh::default();
        for &gi in touched.iter() {
            remap[gi] = u32::MAX;
        }
        touched.clear();
        slot_names.clear();
        slot_mats.clear();
        face_mats.clear();
    };

    for (ln, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut it = trimmed.split_ascii_whitespace();
        match it.next() {
            Some("v") => {
                let mut c = [0.0f32; 3];
                let mut k = 0usize;
                for tok in it.take(3) {
                    if let Ok(v) = tok.parse::<f32>() {
                        c[k] = v;
                        k += 1;
                    }
                }
                if k < 3 {
                    return Err(format!("line {}: bad vertex", ln + 1));
                }
                positions.push(y_up_to_z_up(Vec3::new(c[0], c[1], c[2])));
            }
            Some("vt") => {
                let mut c = [0.0f32; 2];
                let mut k = 0usize;
                for tok in it.take(2) {
                    if let Ok(v) = tok.parse::<f32>() {
                        c[k] = v;
                        k += 1;
                    }
                }
                if k == 2 {
                    texcoords.push(Vec2::new(c[0], c[1]));
                }
            }
            Some("o") | Some("g") => {
                let n = it.collect::<Vec<_>>().join(" ");
                flush(&cur_name, &mut cur, &mut remap, &mut touched, &mut slot_names, &mut slot_mats, &mut face_mats, &mut out);
                cur_mtl = None;
                if !n.is_empty() {
                    cur_name = n;
                }
            }
            Some("usemtl") => {
                let n = it.collect::<Vec<_>>().join(" ");
                cur_mtl = if n.is_empty() { None } else { Some(n) };
            }
            Some("f") => {
                if remap.len() < positions.len() {
                    remap.resize(positions.len(), u32::MAX);
                }
                let mut face = Vec::with_capacity(4);
                let mut fuv: Vec<Vec2> = if !cur.uvs.is_empty() || !texcoords.is_empty() {
                    Vec::with_capacity(4)
                } else {
                    Vec::new()
                };
                let mut any_vt = false;
                for tok in it {
                    let (v_str, vt_str) = match tok.find('/') {
                        None => (tok, None),
                        Some(s1) => {
                            let rest = &tok[s1 + 1..];
                            let vt = match rest.find('/') {
                                Some(s2) => &rest[..s2],
                                None => rest,
                            };
                            (&tok[..s1], if vt.is_empty() { None } else { Some(vt) })
                        }
                    };
                    let idx: i64 = parse_i64_ascii(v_str).ok_or_else(|| format!("line {}: bad face", ln + 1))?;
                    let vti: Option<i64> = vt_str.and_then(parse_i64_ascii);
                    let gi = if idx < 0 { positions.len() as i64 + idx } else { idx - 1 };
                    if gi < 0 || gi as usize >= positions.len() {
                        return Err(format!("line {}: face index out of range", ln + 1));
                    }
                    let gi = gi as usize;
                    let mut li = remap[gi];
                    if li == u32::MAX {
                        li = cur.verts.len() as u32;
                        cur.verts.push(positions[gi]);
                        remap[gi] = li;
                        touched.push(gi);
                    }
                    face.push(li);
                    if !cur.uvs.is_empty() || !texcoords.is_empty() || vti.is_some() {
                        let uv = vti
                            .map(|t| if t < 0 { texcoords.len() as i64 + t } else { t - 1 })
                            .and_then(|t| if t >= 0 { texcoords.get(t as usize).copied() } else { None })
                            .unwrap_or(Vec2::ZERO);
                        if vti.is_some() && !any_vt && fuv.len() < face.len() - 1 {
                            fuv.resize(face.len() - 1, Vec2::ZERO);
                        }
                        any_vt |= vti.is_some();
                        fuv.push(uv);
                    }
                }
                if face.len() >= 3 {
                    cur.faces.push(face);
                    if any_vt && cur.uvs.is_empty() {
                        cur.uvs = vec![Vec::new(); cur.faces.len() - 1];
                        cur.uvs.push(fuv);
                    } else if !cur.uvs.is_empty() {
                        cur.push_face_uv(fuv);
                    }
                    let slot = if let Some(&(_, s)) = slot_names.iter().find(|(k, _)| *k == cur_mtl) {
                        s
                    } else {
                        let s = slot_mats.len().min(u16::MAX as usize) as u16;
                        let entry = match cur_mtl.as_ref() {
                            Some(mn) => match mats.get(mn) {
                                Some(mm) => {
                                    let resolved = mat_cache.entry(mn.clone()).or_insert_with(|| mtl_material(dir, mm));
                                    (Some(mm.color), Some(resolved.clone()))
                                }
                                None => (None, None),
                            },
                            None => (None, None),
                        };
                        slot_mats.push(entry);
                        slot_names.push((cur_mtl.clone(), s));
                        s
                    };
                    face_mats.push(slot);
                }
            }
            Some("s") => cur.smooth = it.next().is_some_and(|s| s != "off" && s != "0"),
            _ => {}
        }
    }
    flush(&cur_name, &mut cur, &mut remap, &mut touched, &mut slot_names, &mut slot_mats, &mut face_mats, &mut out);
    Ok(out)
}

// ------------------------------------------------------------------ export

/// One object for OBJ export with its material and texture file names.
pub struct ObjExport<'a> {
    pub name: &'a str,
    pub mesh: &'a Mesh,
    pub material: Option<&'a Material>,
    /// Texture file names written to the `.mtl` (base, normal, emission).
    pub tex_files: [Option<&'a str>; 3],
}

/// Write meshes already in world space (Z-up) to OBJ text (Y-up).
/// Meshes with a full UV layer also get `vt` + `v/vt` faces.
pub fn write(objects: &[(String, Mesh)]) -> String {
    let refs: Vec<ObjExport> =
        objects.iter().map(|(n, m)| ObjExport { name: n, mesh: m, material: None, tex_files: [None, None, None] }).collect();
    write_obj(&refs, None)
}

pub fn write_obj(objects: &[ObjExport], mtl_file: Option<&str>) -> String {
    let est_bytes: usize = 64
        + objects
            .iter()
            .map(|o| {
                let corners: usize = o.mesh.faces.iter().map(Vec::len).sum();
                let uv_count: usize = if o.mesh.has_uvs() { corners } else { 0 };
                o.mesh.verts.len() * 36 + uv_count * 24 + corners * 16 + o.mesh.faces.len() * 4 + 64
            })
            .sum::<usize>();
    let mut s = String::with_capacity(est_bytes);
    s.push_str("# ATLAS 3D\n");
    if let Some(m) = mtl_file {
        s.push_str("mtllib ");
        s.push_str(m);
        s.push('\n');
    }
    let mut base = 1;
    let mut tbase = 1;
    for (oi, o) in objects.iter().enumerate() {
        s.push_str("o ");
        for c in o.name.chars() {
            s.push(if c.is_whitespace() { '_' } else { c });
        }
        s.push('\n');
        for v in &o.mesh.verts {
            let p = z_up_to_y_up(*v);
            s.push_str("v ");
            push_f32_fixed6(&mut s, p.x);
            s.push(' ');
            push_f32_fixed6(&mut s, p.y);
            s.push(' ');
            push_f32_fixed6(&mut s, p.z);
            s.push('\n');
        }
        let has_uv = o.mesh.has_uvs();
        if has_uv {
            for u in o.mesh.uvs.iter().flatten() {
                s.push_str("vt ");
                push_f32_fixed6(&mut s, u.x);
                s.push(' ');
                push_f32_fixed6(&mut s, u.y);
                s.push('\n');
            }
        }
        s.push_str(if o.mesh.smooth { "s 1\n" } else { "s 0\n" });
        let per_face_mats = o.mesh.has_face_materials();
        if !per_face_mats && o.material.is_some() {
            s.push_str("usemtl mat_");
            push_usize(&mut s, oi);
            s.push('\n');
        }
        let mut cur_slot: Option<u16> = None;
        let mut tc = 0;
        if has_uv {
            for (fi, f) in o.mesh.faces.iter().enumerate() {
                if per_face_mats {
                    let slot = o.mesh.face_material(fi);
                    if cur_slot != Some(slot) {
                        s.push_str("usemtl mat_");
                        push_usize(&mut s, oi);
                        if slot > 0 {
                            s.push('_');
                            push_usize(&mut s, slot as usize);
                        }
                        s.push('\n');
                        cur_slot = Some(slot);
                    }
                }
                s.push('f');
                for &i in f {
                    s.push(' ');
                    push_usize(&mut s, i as usize + base);
                    s.push('/');
                    push_usize(&mut s, tbase + tc);
                    tc += 1;
                }
                s.push('\n');
            }
            tbase += tc;
        } else {
            for (fi, f) in o.mesh.faces.iter().enumerate() {
                if per_face_mats {
                    let slot = o.mesh.face_material(fi);
                    if cur_slot != Some(slot) {
                        s.push_str("usemtl mat_");
                        push_usize(&mut s, oi);
                        if slot > 0 {
                            s.push('_');
                            push_usize(&mut s, slot as usize);
                        }
                        s.push('\n');
                        cur_slot = Some(slot);
                    }
                }
                s.push('f');
                for &i in f {
                    s.push(' ');
                    push_usize(&mut s, i as usize + base);
                }
                s.push('\n');
            }
        }
        base += o.mesh.verts.len();
    }
    s
}

/// The `.mtl` sidecar: diffuse color/opacity plus texture file names.
pub fn write_mtl(objects: &[ObjExport]) -> String {
    let mut s = String::from("# ATLAS 3D\n");
    for (oi, o) in objects.iter().enumerate() {
        let Some(mat) = o.material else { continue };
        let c = mat.base_color;
        let _ = writeln!(s, "newmtl mat_{oi}\nKd {:.6} {:.6} {:.6}\nd {:.6}", c[0], c[1], c[2], c[3]);
        for (slot, kind) in o.tex_files.iter().zip(["map_Kd", "map_Bump", "map_Ke"]) {
            if let Some(f) = slot {
                let _ = writeln!(s, "{kind} {f}");
            }
        }
    }
    s
}

/// One object with multiple material slots for multi-material OBJ+MTL export.
pub struct ObjMultiExport<'a> {
    pub name: &'a str,
    pub mesh: &'a Mesh,
    /// Materials indexed by slot (`0` = primary, `i >= 1` = extra slot `i - 1`),
    /// each paired with optional texture file names `[base, normal, emission]`.
    pub materials: Vec<(&'a Material, [Option<&'a str>; 3])>,
}

/// Write OBJ text and `.mtl` sidecar preserving per-face material slots.
/// Returns `(obj_text, mtl_text)`.
pub fn write_obj_with_materials(objects: &[ObjMultiExport], mtl_file: Option<&str>) -> (String, String) {
    let mut obj = String::from("# ATLAS 3D\n");
    if let Some(m) = mtl_file {
        obj.push_str("mtllib ");
        obj.push_str(m);
        obj.push('\n');
    }
    let mut mtl = String::from("# ATLAS 3D\n");
    let mut base = 1usize;
    let mut tbase = 1usize;
    for (oi, o) in objects.iter().enumerate() {
        obj.push_str("o ");
        for c in o.name.chars() {
            obj.push(if c.is_whitespace() { '_' } else { c });
        }
        obj.push('\n');
        for v in &o.mesh.verts {
            let p = z_up_to_y_up(*v);
            obj.push_str("v ");
            push_f32_fixed6(&mut obj, p.x);
            obj.push(' ');
            push_f32_fixed6(&mut obj, p.y);
            obj.push(' ');
            push_f32_fixed6(&mut obj, p.z);
            obj.push('\n');
        }
        let has_uv = o.mesh.has_uvs();
        if has_uv {
            for u in o.mesh.uvs.iter().flatten() {
                obj.push_str("vt ");
                push_f32_fixed6(&mut obj, u.x);
                obj.push(' ');
                push_f32_fixed6(&mut obj, u.y);
                obj.push('\n');
            }
        }
        obj.push_str(if o.mesh.smooth { "s 1\n" } else { "s 0\n" });

        for (si, (mat, tex_files)) in o.materials.iter().enumerate() {
            let c = mat.base_color;
            if si == 0 {
                let _ = writeln!(mtl, "newmtl mat_{oi}\nKd {:.6} {:.6} {:.6}\nd {:.6}", c[0], c[1], c[2], c[3]);
            } else {
                let _ = writeln!(mtl, "newmtl mat_{oi}_{si}\nKd {:.6} {:.6} {:.6}\nd {:.6}", c[0], c[1], c[2], c[3]);
            }
            for (slot, kind) in tex_files.iter().zip(["map_Kd", "map_Bump", "map_Ke"]) {
                if let Some(f) = slot {
                    let _ = writeln!(mtl, "{kind} {f}");
                }
            }
        }

        let mut cur_slot: Option<usize> = None;
        let mut tc = 0usize;
        for (fi, f) in o.mesh.faces.iter().enumerate() {
            if !o.materials.is_empty() {
                let raw = o.mesh.face_material(fi) as usize;
                let slot = if raw < o.materials.len() { raw } else { 0 };
                if cur_slot != Some(slot) {
                    obj.push_str("usemtl mat_");
                    push_usize(&mut obj, oi);
                    if slot > 0 {
                        obj.push('_');
                        push_usize(&mut obj, slot);
                    }
                    obj.push('\n');
                    cur_slot = Some(slot);
                }
            }
            obj.push('f');
            if has_uv {
                for &i in f {
                    obj.push(' ');
                    push_usize(&mut obj, i as usize + base);
                    obj.push('/');
                    push_usize(&mut obj, tbase + tc);
                    tc += 1;
                }
            } else {
                for &i in f {
                    obj.push(' ');
                    push_usize(&mut obj, i as usize + base);
                }
            }
            obj.push('\n');
        }
        if has_uv {
            tbase += tc;
        }
        base += o.mesh.verts.len();
    }
    (obj, mtl)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let cube = crate::primitives::cube(2.0);
        let txt = write(&[("Cube".into(), cube.clone())]);
        let back = read(&txt, "x").unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].name, "Cube");
        let m = &back[0].mesh;
        assert_eq!(m.faces.len(), cube.faces.len());
        for (fa, fb) in m.faces.iter().zip(&cube.faces) {
            for (a, b) in fa.iter().zip(fb) {
                assert!(m.verts[*a as usize].distance(cube.verts[*b as usize]) < 1e-5);
            }
        }
    }

    #[test]
    fn uv_roundtrip() {
        let cube = crate::primitives::cube(2.0);
        assert!(cube.has_uvs());
        let txt = write(&[("Cube".into(), cube.clone())]);
        assert!(txt.contains("vt "));
        let m = &read(&txt, "x").unwrap()[0].mesh;
        assert!(m.has_uvs());
        for (fi, f) in cube.faces.iter().enumerate() {
            for (k, _) in f.iter().enumerate() {
                let (a, b) = (m.uv_corner(fi, k), cube.uv_corner(fi, k));
                assert!((a - b).length() < 1e-4, "corner {fi}:{k} drifted: {a} vs {b}");
            }
        }
    }

    #[test]
    fn mtl_maps_parse() {
        let m = parse_mtl("newmtl wall\nKd 0.9 0.1 0.2\nd 0.5\nmap_Kd -s 1 1 1 brick.png\nmap_Bump brick_n.png\n");
        let w = &m["wall"];
        assert_eq!(w.color, [0.9, 0.1, 0.2, 0.5]);
        assert_eq!(w.map_kd.as_deref(), Some("brick.png"));
        assert_eq!(w.map_bump.as_deref(), Some("brick_n.png"));
        let obj = "mtllib wall.mtl\no Box\nusemtl wall\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
        let back = read(obj, "x").unwrap();
        assert_eq!(back[0].material, None, "no dir given: mtllib cannot load, so no material");
    }

    #[test]
    fn usemtl_splits_objects() {
        let obj = "o Box\nv 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nusemtl a\nf 1 2 3\nusemtl b\nf 1 3 4\n";
        let back = read(obj, "x").unwrap();
        assert_eq!(back.len(), 2, "each usemtl part becomes its own object");
        assert!(back.iter().all(|o| o.mesh.faces.len() == 1));
    }

    #[test]
    fn mtl_sidecar_names() {
        let cube = crate::primitives::cube(2.0);
        let mat = Material::default();
        let refs = [ObjExport { name: "Cube", mesh: &cube, material: Some(&mat), tex_files: [Some("cube_albedo.png"), None, None] }];
        let obj = write_obj(&refs, Some("scene.mtl"));
        assert!(obj.contains("mtllib scene.mtl") && obj.contains("usemtl mat_0"));
        let mtl = write_mtl(&refs);
        assert!(mtl.contains("newmtl mat_0") && mtl.contains("map_Kd cube_albedo.png"));
    }

    #[test]
    fn multi_material_obj_mtl_roundtrip_preserves_face_slots() {
        let mut cube = crate::primitives::cube(2.0);
        cube.assign_material_to_faces(&[2, 3], 1);
        cube.assign_material_to_faces(&[4, 5], 2);
        let red = Material { base_color: [1.0, 0.0, 0.0, 1.0], ..Default::default() };
        let green = Material { base_color: [0.0, 1.0, 0.0, 1.0], ..Default::default() };
        let blue = Material { base_color: [0.0, 0.0, 1.0, 0.5], ..Default::default() };

        // `write_obj` also emits per-slot usemtl groups when `face_materials` is present.
        let basic = write_obj(&[ObjExport { name: "Cube", mesh: &cube, material: Some(&red), tex_files: [None, None, None] }], None);
        assert!(basic.contains("usemtl mat_0\n") && basic.contains("usemtl mat_0_1\n") && basic.contains("usemtl mat_0_2\n"));

        // Full multi-material export + single-mesh node re-import round-trip.
        let (obj_txt, mtl_txt) = write_obj_with_materials(
            &[ObjMultiExport {
                name: "Cube",
                mesh: &cube,
                materials: vec![(&red, [None, None, None]), (&green, [None, None, None]), (&blue, [None, None, None])],
            }],
            Some("cube.mtl"),
        );
        assert!(mtl_txt.contains("newmtl mat_0\n"));
        assert!(mtl_txt.contains("newmtl mat_0_1\n"));
        assert!(mtl_txt.contains("newmtl mat_0_2\n"));

        let nodes = read_nodes_with_mtl(&obj_txt, "x", None, Some(&mtl_txt)).unwrap();
        assert_eq!(nodes.len(), 1);
        let mut scene = crate::scene::Scene::default();
        let ids = crate::io::add_to_scene(&mut scene, nodes, Vec3::ZERO);
        let obj = scene.get(ids[0]).unwrap();
        assert_eq!(obj.material_slot_count(), 3);
        assert!((obj.material_at(0).base_color[0] - 1.0).abs() < 1e-4);
        assert!((obj.material_at(1).base_color[1] - 1.0).abs() < 1e-4);
        assert!((obj.material_at(2).base_color[2] - 1.0).abs() < 1e-4);
        assert!((obj.material_at(2).base_color[3] - 0.5).abs() < 1e-4);
        assert_eq!(obj.mesh().unwrap().face_materials, vec![0, 0, 1, 1, 2, 2]);
        assert_eq!(obj.mesh().unwrap().verts.len(), 8);
    }
}
