//! glTF 2.0: read `.gltf`/`.glb` meshes (triangles), write `.glb`.

use super::y_to_z_matrix;
use super::Imported;
use crate::mesh::Mesh;
use crate::scene::Material;
use crate::texture::TextureSlot;
use glam::{Mat4, Quat, Vec2, Vec3};
use serde_json::{json, Value};
use std::collections::HashMap;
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
            let mut material = None;
            // COLOR_0 per vertex (None while no primitive carries colors).
            let mut vcols: Option<Vec<[f32; 4]>> = None;
            for prim in mdoc["primitives"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
                if prim["mode"].as_u64().unwrap_or(4) != 4 {
                    continue;
                }
                let Some(pa) = prim["attributes"]["POSITION"].as_u64() else { continue };
                let pos = read_accessor(&doc, &buffers, pa as usize)?;
                let base = mesh.verts.len() as u32;
                let col = prim["attributes"]["COLOR_0"].as_u64().and_then(|ca| read_colors(&doc, &buffers, ca as usize, pos.len() / 3));
                if let Some(col) = col {
                    let c = vcols.get_or_insert_with(Vec::new);
                    c.resize(base as usize, [1.0; 4]);
                    c.extend(col);
                }
                mesh.verts.extend(pos.chunks(3).map(|p| c.transform_point3(Vec3::new(p[0], p[1], p[2]))));
                let n = (pos.len() / 3) as u32;
                let idx: Vec<u32> = match prim["indices"].as_u64() {
                    Some(ia) => read_accessor(&doc, &buffers, ia as usize)?.into_iter().map(|v| v as u32).collect(),
                    None => (0..n).collect(),
                };
                if idx.iter().any(|&i| i >= n) {
                    return Err("glTF index out of range".into());
                }
                // TEXCOORD_0, flipped: glTF V = 0 is the top, ours is the bottom.
                let uvs: Option<Vec<f32>> = match prim["attributes"]["TEXCOORD_0"].as_u64() {
                    Some(ta) => read_accessor(&doc, &buffers, ta as usize).ok(),
                    None => None,
                };
                let ok_uv = uvs.as_ref().is_some_and(|u| u.len() == n as usize * 2);
                if ok_uv && mesh.uvs.is_empty() {
                    mesh.uvs = vec![Vec::new(); mesh.faces.len()];
                }
                for t in idx.as_chunks::<3>().0 {
                    mesh.faces.push(vec![base + t[0], base + t[1], base + t[2]]);
                    if ok_uv {
                        let u = uvs.as_ref().unwrap();
                        let corner = |i: u32| Vec2::new(u[i as usize * 2], 1.0 - u[i as usize * 2 + 1]);
                        mesh.uvs.push(vec![corner(t[0]), corner(t[1]), corner(t[2])]);
                    } else if !mesh.uvs.is_empty() {
                        mesh.uvs.push(vec![Vec2::ZERO; 3]);
                    }
                }
                if prim["attributes"]["NORMAL"].is_u64() {
                    mesh.smooth = true;
                }
                if material.is_none() {
                    if let Some(m) = prim["material"].as_u64() {
                        let (bc, mat) = read_material(&doc, &buffers, dir, m as usize);
                        color = bc;
                        material = mat;
                    }
                }
            }
            if let Some(mut c) = vcols {
                c.resize(mesh.verts.len(), [1.0; 4]);
                mesh.vcolors = c;
            }
            if !mesh.faces.is_empty() {
                // glTF meshes often come split per triangle corner: weld them
                // (per-corner UVs keep texture seams intact).
                mesh.merge_by_distance(1e-6);
                let name = node["name"].as_str().or(mdoc["name"].as_str()).unwrap_or("Mesh").to_string();
                out.push(Imported { name, mesh, matrix: c * world * ci, color, material });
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

/// COLOR_0 as RGBA 0..1 (VEC3 or VEC4; normalized ubyte/ushort or float).
fn read_colors(doc: &Value, buffers: &[Vec<u8>], i: usize, count: usize) -> Option<Vec<[f32; 4]>> {
    let a = &doc["accessors"][i];
    let comps = if a["type"].as_str() == Some("VEC3") { 3 } else { 4 };
    let raw = read_accessor(doc, buffers, i).ok()?;
    let scale = match a["componentType"].as_u64().unwrap_or(5126) {
        5121 => 1.0 / 255.0,
        5123 => 1.0 / 65535.0,
        _ => 1.0,
    };
    if raw.len() != count * comps {
        return None;
    }
    Some(raw.chunks(comps).map(|c| [c[0] * scale, c[1] * scale, c[2] * scale, if comps == 4 { c[3] * scale } else { 1.0 }]).collect())
}

fn floats(v: &Value) -> Vec<f32> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect()).unwrap_or_default()
}

/// Material + textures of `materials[mi]`. Images are embedded so the scene
/// stays portable; external files also keep their (absolute) path.
fn read_material(doc: &Value, buffers: &[Vec<u8>], dir: Option<&Path>, mi: usize) -> (Option<[f32; 4]>, Option<Material>) {
    let mdoc = &doc["materials"][mi];
    if mdoc.is_null() {
        return (None, None);
    }
    let pbr = &mdoc["pbrMetallicRoughness"];
    let mut mat = Material::default();
    let bc = floats(&pbr["baseColorFactor"]);
    if bc.len() == 4 {
        mat.base_color = [bc[0], bc[1], bc[2], bc[3]];
    }
    mat.metallic = pbr["metallicFactor"].as_f64().unwrap_or(1.0) as f32;
    mat.roughness = pbr["roughnessFactor"].as_f64().unwrap_or(1.0) as f32;
    let e = floats(&mdoc["emissiveFactor"]);
    if e.len() == 3 {
        mat.emission = e[0].max(e[1]).max(e[2]);
    }
    mat.base_tex = read_texture(doc, buffers, dir, &pbr["baseColorTexture"]["index"]);
    mat.normal_tex = read_texture(doc, buffers, dir, &mdoc["normalTexture"]["index"]);
    mat.emit_tex = read_texture(doc, buffers, dir, &mdoc["emissiveTexture"]["index"]);
    (Some(mat.base_color), Some(mat))
}

fn read_texture(doc: &Value, buffers: &[Vec<u8>], dir: Option<&Path>, idx: &Value) -> TextureSlot {
    let Some(ti) = idx.as_u64() else { return TextureSlot::default() };
    let Some(si) = doc["textures"][ti as usize]["source"].as_u64() else { return TextureSlot::default() };
    let img = &doc["images"][si as usize];
    if let Some(uri) = img["uri"].as_str() {
        if uri.starts_with("data:") {
            let data = uri.split_once(",").map(|x| x.1).unwrap_or("");
            if let Some(bytes) = base64_decode(data) {
                let mime = uri.split(';').next().unwrap_or("").trim_start_matches("data:");
                let mut s = TextureSlot::default();
                s.embed_force(&bytes, mime);
                return s;
            }
            return TextureSlot::default();
        }
        let mut s = TextureSlot::from_path(uri.to_string());
        if let Some(dir) = dir {
            let p = dir.join(uri);
            if let Ok(bytes) = std::fs::read(&p) {
                s.path = p.to_string_lossy().to_string();
                s.embed_force(&bytes, crate::texture::mime_for_path(uri));
            }
        }
        return s;
    }
    if let Some(bv) = img["bufferView"].as_u64() {
        let view = &doc["bufferViews"][bv as usize];
        let buf = buffers.get(view["buffer"].as_u64().unwrap_or(0) as usize);
        let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
        let len = view["byteLength"].as_u64().unwrap_or(0) as usize;
        if let Some(bytes) = buf.and_then(|b| b.get(start..start.saturating_add(len))) {
            let mut s = TextureSlot::default();
            s.embed_force(bytes, img["mimeType"].as_str().unwrap_or("image/png"));
            return s;
        }
    }
    TextureSlot::default()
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

/// Raw image bytes for export (PNG or JPEG, as stored in the slot).
#[derive(Clone, Copy)]
pub struct ExportTex<'a> {
    pub bytes: &'a [u8],
    pub mime: &'a str,
}

pub struct ExportObject<'a> {
    pub name: &'a str,
    /// Mesh in object space (modifiers applied).
    pub mesh: Mesh,
    /// World matrix in Z-up scene space.
    pub world: Mat4,
    pub material: &'a Material,
    pub tex_base: Option<ExportTex<'a>>,
    pub tex_normal: Option<ExportTex<'a>>,
    pub tex_emit: Option<ExportTex<'a>>,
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
    let mut images = Vec::new();
    let mut textures = Vec::new();
    let push_view = |bin: &mut Vec<u8>, views: &mut Vec<Value>, data: &[u8], target: Option<u32>| -> usize {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let mut v = json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len()});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        views.push(v);
        bin.extend_from_slice(data);
        views.len() - 1
    };
    for o in objects.iter() {
        // Unweld for flat shading so each face gets its own normal, and for
        // split UVs (seams) so each corner keeps its own coordinate.
        let mut pos: Vec<f32> = Vec::new();
        let mut nrm: Vec<f32> = Vec::new();
        let mut tuv: Vec<f32> = Vec::new();
        let mut cols: Vec<f32> = Vec::new();
        let mut idx: Vec<u32> = Vec::new();
        let m = &o.mesh;
        let has_uv = m.has_uvs();
        let has_col = m.has_vcolors();
        // glTF V = 0 is the top: flip ours.
        let flip = |u: Vec2| [u.x, 1.0 - u.y];
        if m.smooth && (!has_uv || uvs_welded(m)) {
            let vn = m.vertex_normals();
            let mut vuv = vec![Vec2::ZERO; m.verts.len()];
            if has_uv {
                for (fi, f) in m.faces.iter().enumerate() {
                    for (k, &v) in f.iter().enumerate() {
                        if let Some(slot) = vuv.get_mut(v as usize) {
                            *slot = m.uv_corner(fi, k);
                        }
                    }
                }
            }
            for (vi, ((v, n), u)) in m.verts.iter().zip(&vn).zip(&vuv).enumerate() {
                if has_col {
                    cols.extend(m.vcolor_at(vi));
                }
                pos.extend(c.transform_point3(*v).to_array());
                nrm.extend(c.transform_vector3(*n).to_array());
                tuv.extend(flip(*u));
            }
            for t in m.triangles() {
                idx.extend(t);
            }
        } else {
            for (fi, f) in m.faces.iter().enumerate() {
                let n = c.transform_vector3(m.face_normal(f));
                let base = (pos.len() / 3) as u32;
                for (k, &v) in f.iter().enumerate() {
                    if has_col {
                        cols.extend(m.vcolor_at(v as usize));
                    }
                    pos.extend(c.transform_point3(m.verts[v as usize]).to_array());
                    nrm.extend(n.to_array());
                    tuv.extend(flip(m.uv_corner(fi, k)));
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
        let pv = push_view(&mut bin, &mut views, &as_bytes(&pos), Some(34962));
        let nv = push_view(&mut bin, &mut views, &as_bytes(&nrm), Some(34962));
        let iv = push_view(&mut bin, &mut views, &idx.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>(), Some(34963));
        let a0 = accessors.len();
        accessors.push(json!({"bufferView": pv, "componentType": 5126, "count": pos.len()/3, "type": "VEC3", "min": lo, "max": hi}));
        accessors.push(json!({"bufferView": nv, "componentType": 5126, "count": nrm.len()/3, "type": "VEC3"}));
        accessors.push(json!({"bufferView": iv, "componentType": 5125, "count": idx.len(), "type": "SCALAR"}));
        let mut attrs = json!({"POSITION": a0, "NORMAL": a0+1});
        if has_uv {
            let tv = push_view(&mut bin, &mut views, &as_bytes(&tuv), Some(34962));
            accessors.push(json!({"bufferView": tv, "componentType": 5126, "count": tuv.len()/2, "type": "VEC2"}));
            attrs["TEXCOORD_0"] = json!(a0 + 3);
        }
        if has_col {
            let cv = push_view(&mut bin, &mut views, &as_bytes(&cols), Some(34962));
            accessors.push(json!({"bufferView": cv, "componentType": 5126, "count": cols.len()/4, "type": "VEC4"}));
            attrs["COLOR_0"] = json!(accessors.len() - 1);
        }
        // Identical images (same bytes + mime) share one buffer view.
        let mut seen: HashMap<u64, usize> = HashMap::new();
        let mut push_image = |tex: ExportTex| -> usize {
            use std::collections::hash_map::DefaultHasher;
            use std::hash::{Hash, Hasher};
            let mut h = DefaultHasher::new();
            tex.mime.hash(&mut h);
            tex.bytes.hash(&mut h);
            let k = h.finish();
            if let Some(&ti) = seen.get(&k) {
                return ti;
            }
            let bv = push_view(&mut bin, &mut views, tex.bytes, None);
            images.push(json!({"bufferView": bv, "mimeType": tex.mime}));
            textures.push(json!({"source": images.len() - 1}));
            let ti = textures.len() - 1;
            seen.insert(k, ti);
            ti
        };
        let mat = o.material;
        let e = mat.emission.min(1.0);
        let bc = mat.base_color;
        let mut mat_j = json!({
            "name": format!("{}_mat", o.name),
            "pbrMetallicRoughness": {"baseColorFactor": bc, "metallicFactor": mat.metallic, "roughnessFactor": mat.roughness},
            "emissiveFactor": [bc[0]*e, bc[1]*e, bc[2]*e],
            "alphaMode": if bc[3] < 0.999 { "BLEND" } else { "OPAQUE" },
        });
        if let Some(t) = o.tex_base {
            mat_j["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": push_image(t)});
        }
        if let Some(t) = o.tex_normal {
            mat_j["normalTexture"] = json!({"index": push_image(t)});
        }
        if let Some(t) = o.tex_emit {
            mat_j["emissiveTexture"] = json!({"index": push_image(t)});
        }
        materials.push(mat_j);
        meshes.push(json!({"name": o.name, "primitives": [{"attributes": attrs, "indices": a0+2, "material": materials.len()-1}]}));
        let m = c * o.world * ci;
        nodes.push(json!({"name": o.name, "mesh": meshes.len()-1, "matrix": m.to_cols_array()}));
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
        "images": images, "textures": textures,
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

/// True when every vertex uses a single UV in all its corners (shared
/// verts can be exported as-is; otherwise the mesh must be unwelded).
fn uvs_welded(m: &Mesh) -> bool {
    let mut seen: Vec<Option<Vec2>> = vec![None; m.verts.len()];
    for (fi, f) in m.faces.iter().enumerate() {
        for (k, &v) in f.iter().enumerate() {
            let Some(slot) = seen.get_mut(v as usize) else { continue };
            let u = m.uv_corner(fi, k);
            match slot {
                Some(s) => {
                    if (*s - u).length() > 1e-5 {
                        return false;
                    }
                }
                s => *s = Some(u),
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain<'a>(name: &'a str, mesh: Mesh, world: Mat4, mat: &'a Material) -> ExportObject<'a> {
        ExportObject { name, mesh, world, material: mat, tex_base: None, tex_normal: None, tex_emit: None }
    }

    #[test]
    fn glb_roundtrip() {
        let mat = Material::default();
        let world = Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0));
        let glb = write_glb(&[plain("Cube", crate::primitives::cube(2.0), world, &mat)]);
        let back = read(&glb, None).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].mesh.verts.len(), 8);
        assert_eq!(back[0].mesh.faces.len(), 12);
        let t = back[0].matrix.w_axis.truncate();
        assert!(t.distance(Vec3::new(1.0, 2.0, 3.0)) < 1e-4, "{t}");
    }

    #[test]
    fn glb_uv_roundtrip() {
        let mat = Material::default();
        let cube = crate::primitives::cube(2.0);
        assert!(cube.has_uvs());
        let glb = write_glb(&[plain("Cube", cube.clone(), Mat4::IDENTITY, &mat)]);
        let m = &read(&glb, None).unwrap()[0].mesh;
        assert!(m.has_uvs(), "UVs must survive the trip ({} faces)", m.faces.len());
        // Every exported corner UV must match one of the cube's (faces are
        // triangulated on export, so compare as sets).
        let mut want: Vec<[i32; 2]> = cube.uvs.iter().flatten().map(|u| [(u.x * 1000.0) as i32, (u.y * 1000.0) as i32]).collect();
        want.sort();
        want.dedup();
        for u in m.uvs.iter().flatten() {
            let q = [(u.x * 1000.0) as i32, (u.y * 1000.0) as i32];
            assert!(want.contains(&q), "unexpected UV {u}");
        }
        // The cube has seams (split UVs): a smooth export must unweld them.
        assert!(!uvs_welded(&cube));
        let mut smooth = cube.clone();
        smooth.smooth = true;
        let glb2 = write_glb(&[plain("Smooth", smooth, Mat4::IDENTITY, &mat)]);
        let m2 = &read(&glb2, None).unwrap()[0].mesh;
        assert!(m2.has_uvs());
    }

    #[test]
    fn glb_vertex_colors_roundtrip() {
        let mat = Material::default();
        let mut cube = crate::primitives::cube(2.0);
        cube.fill_all_vertices([1.0, 0.0, 0.0, 1.0]);
        cube.vcolors[0] = [0.0, 0.0, 1.0, 1.0];
        for smooth in [false, true] {
            cube.smooth = smooth;
            let glb = write_glb(&[plain("Cube", cube.clone(), Mat4::IDENTITY, &mat)]);
            let m = &read(&glb, None).unwrap()[0].mesh;
            assert!(m.has_vcolors(), "colors must survive (smooth = {smooth})");
            assert!(m.vcolors.iter().any(|c| c[2] > 0.9 && c[0] < 0.1), "the blue vertex is kept");
            assert!(m.vcolors.iter().filter(|c| c[0] > 0.9).count() >= 6, "the red ones too");
        }
        let plain_glb = write_glb(&[plain("Cube", crate::primitives::cube(2.0), Mat4::IDENTITY, &mat)]);
        assert!(read(&plain_glb, None).unwrap()[0].mesh.vcolors.is_empty());
    }

    #[test]
    fn glb_texture_roundtrip() {
        let mat = Material::default();
        let png = vec![137u8, 80, 78, 71, 13, 10, 26, 10, 0, 1, 2, 3]; // fake but byte-exact
        let obj = ExportObject {
            name: "Cube",
            mesh: crate::primitives::cube(2.0),
            world: Mat4::IDENTITY,
            material: &mat,
            tex_base: Some(ExportTex { bytes: &png, mime: "image/png" }),
            tex_normal: None,
            tex_emit: None,
        };
        let back = read(&write_glb(&[obj]), None).unwrap();
        let m = back[0].material.as_ref().expect("material must roundtrip");
        assert_eq!(m.base_tex.embedded_bytes().unwrap(), png);
        assert_eq!(m.base_tex.embedded.as_ref().unwrap().mime, "image/png");
        assert!(m.normal_tex.empty());
    }

    #[test]
    fn base64() {
        assert_eq!(base64_decode("SGVsbG8=").unwrap(), b"Hello");
    }
}
