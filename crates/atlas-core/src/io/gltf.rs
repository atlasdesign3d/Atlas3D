//! glTF 2.0: read `.gltf`/`.glb` meshes (triangles), write `.glb`.

use super::y_to_z_matrix;
use super::Imported;
use crate::mesh::Mesh;
use crate::scene::Material;
use glam::{Mat4, Quat, Vec3};
use serde_json::{json, Value};
use std::path::Path;

// ---------------------------------------------------------------- import

pub fn read(bytes: &[u8], dir: Option<&Path>) -> Result<Vec<Imported>, String> {
    let (doc, bin) = if bytes.starts_with(b"glTF") {
        parse_glb(bytes)?
    } else {
        (serde_json::from_slice::<Value>(bytes).map_err(|e| e.to_string())?, None)
    };
    let buffers: Vec<Vec<u8>> = doc["buffers"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .enumerate()
        .map(|(i, b)| match b["uri"].as_str() {
            None if i == 0 => bin.clone().ok_or_else(|| "missing GLB binary chunk".to_string()),
            None => Err("buffer without data".into()),
            Some(uri) if uri.starts_with("data:") => {
                let data = uri.split_once(",").map(|x| x.1).unwrap_or("");
                base64_decode(data).ok_or_else(|| "bad base64 buffer".into())
            }
            Some(uri) => {
                let p = dir.map(|d| d.join(uri)).ok_or("external buffer needs a folder")?;
                std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))
            }
        })
        .collect::<Result<_, _>>()?;

    let c = y_to_z_matrix();
    let ci = c.inverse();
    let mut out = Vec::new();
    let scene_nodes: Vec<usize> = doc["scenes"][doc["scene"].as_u64().unwrap_or(0) as usize]["nodes"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_u64().map(|x| x as usize)).collect())
        .unwrap_or_else(|| (0..doc["nodes"].as_array().map_or(0, |a| a.len())).collect());
    let mut stack: Vec<(usize, Mat4, u32)> = scene_nodes.into_iter().map(|n| (n, Mat4::IDENTITY, 0)).collect();
    while let Some((ni, parent, depth)) = stack.pop() {
        if depth > 64 {
            continue;
        }
        let node = &doc["nodes"][ni];
        let world = parent * node_matrix(node);
        if let Some(mi) = node["mesh"].as_u64() {
            let mdoc = &doc["meshes"][mi as usize];
            let mut mesh = Mesh::default();
            let mut color = None;
            for prim in mdoc["primitives"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
                if prim["mode"].as_u64().unwrap_or(4) != 4 {
                    continue;
                }
                let Some(pa) = prim["attributes"]["POSITION"].as_u64() else { continue };
                let pos = read_accessor(&doc, &buffers, pa as usize)?;
                let base = mesh.verts.len() as u32;
                mesh.verts.extend(pos.chunks(3).map(|p| c.transform_point3(Vec3::new(p[0], p[1], p[2]))));
                let n = (pos.len() / 3) as u32;
                let idx: Vec<u32> = match prim["indices"].as_u64() {
                    Some(ia) => read_accessor(&doc, &buffers, ia as usize)?.into_iter().map(|v| v as u32).collect(),
                    None => (0..n).collect(),
                };
                if idx.iter().any(|&i| i >= n) {
                    return Err("glTF index out of range".into());
                }
                mesh.faces.extend(idx.as_chunks::<3>().0.iter().map(|t| vec![base + t[0], base + t[1], base + t[2]]));
                if prim["attributes"]["NORMAL"].is_u64() {
                    mesh.smooth = true;
                }
                if color.is_none() {
                    if let Some(m) = prim["material"].as_u64() {
                        if let Some(f) = doc["materials"][m as usize]["pbrMetallicRoughness"]["baseColorFactor"].as_array() {
                            let v: Vec<f32> = f.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect();
                            if v.len() == 4 {
                                color = Some([v[0], v[1], v[2], v[3]]);
                            }
                        }
                    }
                }
            }
            if !mesh.faces.is_empty() {
                // glTF meshes often come split per triangle corner: weld them.
                mesh.merge_by_distance(1e-6);
                let name = node["name"].as_str().or(mdoc["name"].as_str()).unwrap_or("Mesh").to_string();
                out.push(Imported { name, mesh, matrix: c * world * ci, color });
            }
        }
        for ch in node["children"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            if let Some(ch) = ch.as_u64() {
                stack.push((ch as usize, world, depth + 1));
            }
        }
    }
    Ok(out)
}

fn parse_glb(b: &[u8]) -> Result<(Value, Option<Vec<u8>>), String> {
    let u32_at = |o: usize| b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap()));
    let mut o = 12;
    let mut json = None;
    let mut bin = None;
    while let (Some(len), Some(ty)) = (u32_at(o), u32_at(o + 4)) {
        let data = b.get(o + 8..o + 8 + len as usize).ok_or("GLB truncated")?;
        match ty {
            0x4E4F534A => json = Some(serde_json::from_slice(data).map_err(|e| e.to_string())?),
            0x004E4942 => bin = Some(data.to_vec()),
            _ => {}
        }
        o += 8 + len as usize;
    }
    Ok((json.ok_or("GLB without JSON")?, bin))
}

fn node_matrix(n: &Value) -> Mat4 {
    let f = |v: &Value| -> Vec<f32> {
        v.as_array().map(|a| a.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect()).unwrap_or_default()
    };
    let m = f(&n["matrix"]);
    if m.len() == 16 {
        return Mat4::from_cols_slice(&m);
    }
    let t = f(&n["translation"]);
    let r = f(&n["rotation"]);
    let s = f(&n["scale"]);
    Mat4::from_scale_rotation_translation(
        if s.len() == 3 { Vec3::from_slice(&s) } else { Vec3::ONE },
        if r.len() == 4 { Quat::from_xyzw(r[0], r[1], r[2], r[3]).normalize() } else { Quat::IDENTITY },
        if t.len() == 3 { Vec3::from_slice(&t) } else { Vec3::ZERO },
    )
}

fn read_accessor(doc: &Value, buffers: &[Vec<u8>], i: usize) -> Result<Vec<f32>, String> {
    let a = &doc["accessors"][i];
    let count = a["count"].as_u64().ok_or("accessor without count")? as usize;
    let comps = match a["type"].as_str() {
        Some("SCALAR") => 1,
        Some("VEC2") => 2,
        Some("VEC3") => 3,
        Some("VEC4") => 4,
        _ => return Err("unsupported accessor type".into()),
    };
    let ct = a["componentType"].as_u64().unwrap_or(5126);
    let csize = match ct {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        _ => 4,
    };
    let Some(bv) = a["bufferView"].as_u64() else { return Ok(vec![0.0; count * comps]) };
    let view = &doc["bufferViews"][bv as usize];
    let buf = buffers.get(view["buffer"].as_u64().unwrap_or(0) as usize).ok_or("missing buffer")?;
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize + a["byteOffset"].as_u64().unwrap_or(0) as usize;
    let stride = view["byteStride"].as_u64().map(|s| s as usize).unwrap_or(comps * csize);
    let mut out = Vec::with_capacity(count * comps);
    for e in 0..count {
        for c in 0..comps {
            let o = start + e * stride + c * csize;
            let s = buf.get(o..o + csize).ok_or("accessor out of bounds")?;
            out.push(match ct {
                5120 => s[0] as i8 as f32,
                5121 => s[0] as f32,
                5122 => i16::from_le_bytes([s[0], s[1]]) as f32,
                5123 => u16::from_le_bytes([s[0], s[1]]) as f32,
                5125 => u32::from_le_bytes(s.try_into().unwrap()) as f32,
                _ => f32::from_le_bytes(s.try_into().unwrap()),
            });
        }
    }
    Ok(out)
}

pub(crate) fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let clean: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

// ---------------------------------------------------------------- export

pub struct ExportObject<'a> {
    pub name: &'a str,
    /// Mesh in object space (modifiers applied).
    pub mesh: Mesh,
    /// World matrix in Z-up scene space.
    pub world: Mat4,
    pub material: &'a Material,
}

/// Write a binary glTF (`.glb`). Y-up as the format requires.
pub fn write_glb(objects: &[ExportObject]) -> Vec<u8> {
    let c = y_to_z_matrix().inverse(); // Z-up -> Y-up
    let ci = c.inverse();
    let mut bin: Vec<u8> = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut meshes = Vec::new();
    let mut nodes = Vec::new();
    let mut materials = Vec::new();
    let push_view = |bin: &mut Vec<u8>, views: &mut Vec<Value>, data: &[u8], target: u32| -> usize {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len(), "target": target}));
        bin.extend_from_slice(data);
        views.len() - 1
    };
    for (i, o) in objects.iter().enumerate() {
        // Unweld for flat shading so each face gets its own normal.
        let mut pos: Vec<f32> = Vec::new();
        let mut nrm: Vec<f32> = Vec::new();
        let mut idx: Vec<u32> = Vec::new();
        let m = &o.mesh;
        if m.smooth {
            let vn = m.vertex_normals();
            for (v, n) in m.verts.iter().zip(&vn) {
                pos.extend(c.transform_point3(*v).to_array());
                nrm.extend(c.transform_vector3(*n).to_array());
            }
            for t in m.triangles() {
                idx.extend(t);
            }
        } else {
            for f in &m.faces {
                let n = c.transform_vector3(m.face_normal(f));
                let base = (pos.len() / 3) as u32;
                for &v in f {
                    pos.extend(c.transform_point3(m.verts[v as usize]).to_array());
                    nrm.extend(n.to_array());
                }
                for k in 1..f.len().saturating_sub(1) as u32 {
                    idx.extend([base, base + k, base + k + 1]);
                }
            }
        }
        if idx.is_empty() {
            continue;
        }
        let (lo, hi) = pos.chunks(3).fold(([f32::MAX; 3], [f32::MIN; 3]), |(mut lo, mut hi), p| {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
            (lo, hi)
        });
        let as_bytes = |v: &[f32]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let pv = push_view(&mut bin, &mut views, &as_bytes(&pos), 34962);
        let nv = push_view(&mut bin, &mut views, &as_bytes(&nrm), 34962);
        let iv = push_view(&mut bin, &mut views, &idx.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>(), 34963);
        let a0 = accessors.len();
        accessors.push(json!({"bufferView": pv, "componentType": 5126, "count": pos.len()/3, "type": "VEC3", "min": lo, "max": hi}));
        accessors.push(json!({"bufferView": nv, "componentType": 5126, "count": nrm.len()/3, "type": "VEC3"}));
        accessors.push(json!({"bufferView": iv, "componentType": 5125, "count": idx.len(), "type": "SCALAR"}));
        let mat = o.material;
        let e = mat.emission.min(1.0);
        let bc = mat.base_color;
        materials.push(json!({
            "name": format!("{}_mat", o.name),
            "pbrMetallicRoughness": {"baseColorFactor": bc, "metallicFactor": mat.metallic, "roughnessFactor": mat.roughness},
            "emissiveFactor": [bc[0]*e, bc[1]*e, bc[2]*e],
            "alphaMode": if bc[3] < 0.999 { "BLEND" } else { "OPAQUE" },
        }));
        meshes.push(json!({"name": o.name, "primitives": [{"attributes": {"POSITION": a0, "NORMAL": a0+1}, "indices": a0+2, "material": materials.len()-1}]}));
        let m = c * o.world * ci;
        nodes.push(json!({"name": o.name, "mesh": meshes.len()-1, "matrix": m.to_cols_array()}));
        let _ = i;
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let doc = json!({
        "asset": {"version": "2.0", "generator": "ATLAS 3D (Rust)"},
        "scene": 0,
        "scenes": [{"nodes": (0..nodes.len()).collect::<Vec<_>>()}],
        "nodes": nodes, "meshes": meshes, "materials": materials,
        "accessors": accessors, "bufferViews": views,
        "buffers": [{"byteLength": bin.len()}],
    });
    let mut js = serde_json::to_vec(&doc).unwrap();
    while !js.len().is_multiple_of(4) {
        js.push(b' ');
    }
    let total = 12 + 8 + js.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(js.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    out.extend_from_slice(&js);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E4942u32.to_le_bytes());
    out.extend_from_slice(&bin);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glb_roundtrip() {
        let mat = Material::default();
        let world = Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0));
        let glb = write_glb(&[ExportObject { name: "Cube", mesh: crate::primitives::cube(2.0), world, material: &mat }]);
        let back = read(&glb, None).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].mesh.verts.len(), 8);
        assert_eq!(back[0].mesh.faces.len(), 12);
        let t = back[0].matrix.w_axis.truncate();
        assert!(t.distance(Vec3::new(1.0, 2.0, 3.0)) < 1e-4, "{t}");
    }

    #[test]
    fn base64() {
        assert_eq!(base64_decode("SGVsbG8=").unwrap(), b"Hello");
    }
}
