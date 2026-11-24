//! Wavefront OBJ: reads groups/objects, `vt` UVs and MTL materials with
//! texture maps; writes `vt` UVs plus an optional `.mtl` sidecar.

use super::{y_up_to_z_up, z_up_to_y_up, Imported};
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
            let mut it = line.split_whitespace();
            if it.next() == Some("mtllib") {
                for f in it {
                    if let Ok(t) = std::fs::read_to_string(dir.join(f)) {
                        mats.extend(parse_mtl(&t));
                    }
                }
            }
        }
    }
    let mut positions: Vec<Vec3> = Vec::new();
    let mut texcoords: Vec<Vec2> = Vec::new();
    let mut out: Vec<Imported> = Vec::new();
    let mut cur_name = default_name.to_string();
    let mut cur = Mesh::default();
    let mut cur_mtl: Option<String> = None;
    let mut remap: HashMap<usize, u32> = HashMap::new();
    let flush = |name: &str, m: &mut Mesh, remap: &mut HashMap<usize, u32>, mtl: &mut Option<String>, out: &mut Vec<Imported>| {
        if !m.faces.is_empty() {
            m.fix_uvs();
            let mut imp = Imported { name: name.to_string(), mesh: std::mem::take(m), matrix: Mat4::IDENTITY, color: None, material: None };
            if let Some(mm) = mtl.as_ref().and_then(|n| mats.get(n)) {
                imp.color = Some(mm.color);
                imp.material = Some(mtl_material(dir, mm));
            }
            out.push(imp);
        }
        *m = Mesh::default();
        remap.clear();
        *mtl = None;
    };
    for (ln, line) in text.lines().enumerate() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                let c: Vec<f32> = it.take(3).filter_map(|s| s.parse().ok()).collect();
                if c.len() < 3 {
                    return Err(format!("line {}: bad vertex", ln + 1));
                }
                positions.push(y_up_to_z_up(Vec3::new(c[0], c[1], c[2])));
            }
            Some("vt") => {
                let c: Vec<f32> = it.take(2).filter_map(|s| s.parse().ok()).collect();
                if c.len() == 2 {
                    texcoords.push(Vec2::new(c[0], c[1])); // OBJ V = 0 is the bottom, like us
                }
            }
            Some("o") | Some("g") => {
                let n = it.collect::<Vec<_>>().join(" ");
                flush(&cur_name, &mut cur, &mut remap, &mut cur_mtl, &mut out);
                if !n.is_empty() {
                    cur_name = n;
                }
            }
            Some("usemtl") => {
                let n = it.collect::<Vec<_>>().join(" ");
                if !cur.faces.is_empty() {
                    // New material: finish the current object so each part
                    // keeps its own (names are de-duplicated on import).
                    flush(&cur_name, &mut cur, &mut remap, &mut cur_mtl, &mut out);
                }
                cur_mtl = Some(n);
            }
            Some("f") => {
                let mut face = Vec::new();
                let mut fuv = Vec::new();
                let mut any_vt = false;
                for tok in it {
                    let mut parts = tok.split('/');
                    let idx: i64 = parts.next().and_then(|s| s.parse().ok()).ok_or(format!("line {}: bad face", ln + 1))?;
                    let vti: Option<i64> = parts.next().and_then(|s| if s.is_empty() { None } else { s.parse().ok() });
                    let gi = if idx < 0 { positions.len() as i64 + idx } else { idx - 1 };
                    if gi < 0 || gi as usize >= positions.len() {
                        return Err(format!("line {}: face index out of range", ln + 1));
                    }
                    let gi = gi as usize;
                    let li = *remap.entry(gi).or_insert_with(|| {
                        cur.verts.push(positions[gi]);
                        cur.verts.len() as u32 - 1
                    });
                    face.push(li);
                    // A bad/missing vt degrades to (0, 0) instead of failing the import.
                    let uv = vti
                        .map(|t| if t < 0 { texcoords.len() as i64 + t } else { t - 1 })
                        .and_then(|t| texcoords.get(t as usize).copied())
                        .unwrap_or(Vec2::ZERO);
                    any_vt |= vti.is_some();
                    fuv.push(uv);
                }
                if face.len() >= 3 {
                    cur.faces.push(face);
                    if any_vt && cur.uvs.is_empty() {
                        // First textured face: pad the earlier faces, then push.
                        cur.uvs = vec![Vec::new(); cur.faces.len() - 1];
                        cur.uvs.push(fuv);
                    } else {
                        cur.push_face_uv(fuv);
                    }
                }
            }
            Some("s") => cur.smooth = it.next().is_some_and(|s| s != "off" && s != "0"),
            _ => {}
        }
    }
    flush(&cur_name, &mut cur, &mut remap, &mut cur_mtl, &mut out);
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
    let mut s = String::from("# ATLAS 3D\n");
    if let Some(m) = mtl_file {
        let _ = writeln!(s, "mtllib {m}");
    }
    let mut base = 1;
    let mut tbase = 1;
    for (oi, o) in objects.iter().enumerate() {
        let _ = writeln!(s, "o {}", o.name.replace(char::is_whitespace, "_"));
        for v in &o.mesh.verts {
            let p = z_up_to_y_up(*v);
            let _ = writeln!(s, "v {:.6} {:.6} {:.6}", p.x, p.y, p.z);
        }
        let has_uv = o.mesh.has_uvs();
        if has_uv {
            for u in o.mesh.uvs.iter().flatten() {
                let _ = writeln!(s, "vt {:.6} {:.6}", u.x, u.y);
            }
        }
        let _ = writeln!(s, "s {}", if o.mesh.smooth { 1 } else { 0 });
        if o.material.is_some() {
            let _ = writeln!(s, "usemtl mat_{oi}");
        }
        let mut tc = 0;
        for f in &o.mesh.faces {
            s.push('f');
            for i in f {
                if has_uv {
                    let _ = write!(s, " {}/{}", *i as usize + base, tbase + tc);
                } else {
                    let _ = write!(s, " {}", *i as usize + base);
                }
                tc += usize::from(has_uv);
            }
            s.push('\n');
        }
        base += o.mesh.verts.len();
        if has_uv {
            tbase += tc;
        }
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
}
