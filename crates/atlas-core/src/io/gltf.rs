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
    let (doc, buffers) = load(bytes, dir)?;
    let c = y_to_z_matrix();
    let ci = c.inverse();
    let mut out = Vec::new();
    let mut stack: Vec<(usize, Mat4, u32)> = scene_roots(&doc).into_iter().map(|n| (n, Mat4::IDENTITY, 0)).collect();
    while let Some((ni, parent, depth)) = stack.pop() {
        if depth > 64 {
            continue;
        }
        let node = &doc["nodes"][ni];
        let world = parent * node_matrix(node);
        if let Some(nm) = read_node_mesh(&doc, &buffers, dir, node)? {
            out.push(Imported { name: nm.name, mesh: nm.mesh, matrix: c * world * ci, color: nm.color, material: nm.material });
        }
        for ch in node["children"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            if let Some(ch) = ch.as_u64() {
                stack.push((ch as usize, world, depth + 1));
            }
        }
    }
    Ok(out)
}

pub(crate) type LoadedGltf<'a> = (Value, Vec<std::borrow::Cow<'a, [u8]>>);

/// JSON document + decoded buffers of a `.gltf` / `.glb` file.
/// Borrows the GLB binary chunk directly without copying.
pub(crate) fn load<'a>(bytes: &'a [u8], dir: Option<&Path>) -> Result<LoadedGltf<'a>, String> {
    use std::borrow::Cow;
    let (doc, mut bin) = if bytes.starts_with(b"glTF") { parse_glb(bytes)? } else { (serde_json::from_slice::<Value>(bytes).map_err(|e| e.to_string())?, None) };
    let buffers: Vec<Cow<'a, [u8]>> = doc["buffers"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .enumerate()
        .map(|(i, b)| match b["uri"].as_str() {
            None if i == 0 => bin.take().map(Cow::Borrowed).ok_or_else(|| "missing GLB binary chunk".to_string()),
            None => Err("buffer without data".into()),
            Some(uri) if uri.starts_with("data:") => {
                let data = uri.split_once(",").map(|x| x.1).unwrap_or("");
                base64_decode(data).map(Cow::Owned).ok_or_else(|| "bad base64 buffer".into())
            }
            Some(uri) => {
                let p = dir.map(|d| d.join(uri)).ok_or("external buffer needs a folder")?;
                std::fs::read(&p).map(Cow::Owned).map_err(|e| format!("{}: {e}", p.display()))
            }
        })
        .collect::<Result<_, _>>()?;
    Ok((doc, buffers))
}

/// Root nodes of the default scene (all nodes when there is no scene).
pub(crate) fn scene_roots(doc: &Value) -> Vec<usize> {
    doc["scenes"][doc["scene"].as_u64().unwrap_or(0) as usize]["nodes"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_u64().map(|x| x as usize)).collect())
        .unwrap_or_else(|| (0..doc["nodes"].as_array().map_or(0, |a| a.len())).collect())
}

/// Mesh of one node, converted to Z-up (in the node's own space).
pub(crate) struct NodeMesh {
    pub name: String,
    pub mesh: Mesh,
    pub color: Option<[f32; 4]>,
    pub material: Option<Material>,
    pub extra_materials: Vec<Material>,
}

/// The node's triangle mesh (all primitives joined; distinct materials become
/// per-face material slots in `mesh.face_materials` + `extra_materials`).
pub(crate) fn read_node_mesh<B: AsRef<[u8]>>(doc: &Value, buffers: &[B], dir: Option<&Path>, node: &Value) -> Result<Option<NodeMesh>, String> {
    let Some(mi) = node["mesh"].as_u64() else { return Ok(None) };
    let mdoc = &doc["meshes"][mi as usize];
    let prims = mdoc["primitives"].as_array().map(|a| a.as_slice()).unwrap_or(&[]);
    let will_weld = !node["skin"].is_u64() && !prims.iter().any(|p| p["targets"].is_array());
    let mut mesh = Mesh::default();
    let mut slot_by_gltf_mat: Vec<(Option<usize>, u16)> = Vec::new();
    let mut slot_materials: Vec<(Option<[f32; 4]>, Option<Material>)> = Vec::new();
    let mut face_mats: Vec<u16> = Vec::new();
    // COLOR_0 per vertex (None while no primitive carries colors).
    let mut vcols: Option<Vec<[f32; 4]>> = None;
    let mut exact: super::FastMap<[u32; 3], u32> = super::FastMap::default();
    for prim in prims {
        if prim["mode"].as_u64().unwrap_or(4) != 4 {
            continue;
        }
        let Some(pa) = prim["attributes"]["POSITION"].as_u64() else { continue };
        if doc["accessors"][pa as usize]["type"] != "VEC3" { return Err("positions must be VEC3".into()); }
        let pos = read_accessor(doc, buffers, pa as usize)?;
        let n = (pos.len() / 3) as u32;
        let idx_opt: Option<Vec<u32>> = match prim["indices"].as_u64() {
            Some(ia) => {
                let idx = read_indices_u32(doc, buffers, ia as usize)?;
                if idx.iter().any(|&i| i >= n) {
                    return Err("glTF index out of range".into());
                }
                Some(idx)
            }
            None => None,
        };
        let tri_count = idx_opt.as_ref().map_or(n as usize, Vec::len) / 3;
        let face_start = mesh.faces.len();
        let col = prim["attributes"]["COLOR_0"].as_u64().and_then(|ca| read_colors(doc, buffers, ca as usize, n as usize));
        if col.is_some() {
            let c = vcols.get_or_insert_with(Vec::new);
            c.resize(mesh.verts.len(), [1.0; 4]);
        }
        let base = mesh.verts.len() as u32;
        // Pre-deduplicate exact positions when the primitive is unindexed or has
        // high vertex-to-triangle ratio (flat/unwelded meshes), avoiding extra
        // hashing on already-welded smooth meshes.
        let use_exact = will_weld && (idx_opt.is_none() || n as usize > tri_count || !exact.is_empty());
        let remap: Vec<u32> = if use_exact {
            exact.reserve(n as usize);
            let mut remap = Vec::with_capacity(n as usize);
            for (vi, p) in pos.as_chunks::<3>().0.iter().enumerate() {
                let v = super::y_up_to_z_up(Vec3::new(p[0], p[1], p[2]));
                let id = if let Some(key) = super::exact_vert_key(v) {
                    *exact.entry(key).or_insert_with(|| {
                        let id = mesh.verts.len() as u32;
                        mesh.verts.push(v);
                        if let Some(vc) = vcols.as_mut() {
                            vc.push(col.as_ref().map_or([1.0; 4], |c| c[vi]));
                        }
                        id
                    })
                } else {
                    let id = mesh.verts.len() as u32;
                    mesh.verts.push(v);
                    if let Some(vc) = vcols.as_mut() {
                        vc.push(col.as_ref().map_or([1.0; 4], |c| c[vi]));
                    }
                    id
                };
                remap.push(id);
            }
            remap
        } else {
            mesh.verts.reserve(n as usize);
            for p in pos.as_chunks::<3>().0 {
                mesh.verts.push(super::y_up_to_z_up(Vec3::new(p[0], p[1], p[2])));
            }
            if let Some(vc) = vcols.as_mut() {
                if let Some(col) = col {
                    vc.extend(col);
                } else {
                    vc.resize(mesh.verts.len(), [1.0; 4]);
                }
            }
            Vec::new()
        };
        // TEXCOORD_0, flipped: glTF V = 0 is the top, ours is the bottom.
        let uvs: Option<Vec<f32>> = match prim["attributes"]["TEXCOORD_0"].as_u64() {
            Some(ta) => read_accessor(doc, buffers, ta as usize).ok(),
            None => None,
        };
        let ok_uv = uvs.as_ref().is_some_and(|u| u.len() == n as usize * 2);
        if ok_uv && mesh.uvs.is_empty() {
            mesh.uvs = vec![Vec::new(); mesh.faces.len()];
        }
        mesh.faces.reserve(tri_count);
        let fill_uv = ok_uv || !mesh.uvs.is_empty();
        if fill_uv {
            mesh.uvs.reserve(tri_count);
        }
        let map_v = |i: u32| -> u32 { if use_exact { remap[i as usize] } else { base + i } };
        if let Some(ref idx) = idx_opt {
            if ok_uv {
                let u = uvs.as_deref().unwrap();
                for t in idx.as_chunks::<3>().0 {
                    mesh.faces.push(vec![map_v(t[0]), map_v(t[1]), map_v(t[2])]);
                    let (i0, i1, i2) = (t[0] as usize * 2, t[1] as usize * 2, t[2] as usize * 2);
                    mesh.uvs.push(vec![
                        Vec2::new(u[i0], 1.0 - u[i0 + 1]),
                        Vec2::new(u[i1], 1.0 - u[i1 + 1]),
                        Vec2::new(u[i2], 1.0 - u[i2 + 1]),
                    ]);
                }
            } else if fill_uv {
                for t in idx.as_chunks::<3>().0 {
                    mesh.faces.push(vec![map_v(t[0]), map_v(t[1]), map_v(t[2])]);
                    mesh.uvs.push(vec![Vec2::ZERO; 3]);
                }
            } else {
                for t in idx.as_chunks::<3>().0 {
                    mesh.faces.push(vec![map_v(t[0]), map_v(t[1]), map_v(t[2])]);
                }
            }
        } else if ok_uv {
            let u = uvs.as_deref().unwrap();
            for ti in 0..tri_count {
                let a = (ti * 3) as u32;
                mesh.faces.push(vec![map_v(a), map_v(a + 1), map_v(a + 2)]);
                let (i0, i1, i2) = (ti * 6, ti * 6 + 2, ti * 6 + 4);
                mesh.uvs.push(vec![
                    Vec2::new(u[i0], 1.0 - u[i0 + 1]),
                    Vec2::new(u[i1], 1.0 - u[i1 + 1]),
                    Vec2::new(u[i2], 1.0 - u[i2 + 1]),
                ]);
            }
        } else if fill_uv {
            for ti in 0..tri_count {
                let a = (ti * 3) as u32;
                mesh.faces.push(vec![map_v(a), map_v(a + 1), map_v(a + 2)]);
                mesh.uvs.push(vec![Vec2::ZERO; 3]);
            }
        } else {
            for ti in 0..tri_count {
                let a = (ti * 3) as u32;
                mesh.faces.push(vec![map_v(a), map_v(a + 1), map_v(a + 2)]);
            }
        }
        if prim["attributes"]["NORMAL"].is_u64() {
            mesh.smooth = true;
        }
        if mesh.faces.len() > face_start {
            let gltf_mi = prim["material"]
                .as_u64()
                .map(|m| m as usize)
                .filter(|&m| !doc["materials"][m].is_null());
            let slot = if let Some(&(_, s)) = slot_by_gltf_mat.iter().find(|&&(k, _)| k == gltf_mi) {
                s
            } else {
                let s = slot_materials.len().min(u16::MAX as usize) as u16;
                let mat_entry = match gltf_mi {
                    Some(m) => read_material(doc, buffers, dir, m),
                    None => (None, None),
                };
                slot_materials.push(mat_entry);
                slot_by_gltf_mat.push((gltf_mi, s));
                s
            };
            face_mats.resize(mesh.faces.len(), slot);
        }
    }
    if let Some(mut c) = vcols {
        c.resize(mesh.verts.len(), [1.0; 4]);
        mesh.vcolors = c;
    }
    if mesh.faces.is_empty() {
        return Ok(None);
    }
    if slot_materials.len() > 1 {
        mesh.face_materials = face_mats;
        mesh.compact_face_materials();
    }
    // glTF meshes often come split per triangle corner: weld them
    // (per-corner UVs keep texture seams intact).
    if will_weld {
        if mesh.has_face_materials() {
            // Drop any degenerate triangles before welding so `merge_by_distance`
            // never drops faces without updating `face_materials`.
            let tol_sq = (2e-6f32) * (2e-6f32);
            let has_degen = mesh.faces.iter().any(|f| {
                f.len() < 3
                    || (0..f.len()).any(|i| {
                        let a = f[i];
                        let b = f[(i + 1) % f.len()];
                        a == b || mesh.verts[a as usize].distance_squared(mesh.verts[b as usize]) <= tol_sq
                    })
            });
            if has_degen {
                let keep: Vec<bool> = mesh
                    .faces
                    .iter()
                    .map(|f| {
                        f.len() >= 3
                            && !(0..f.len()).any(|i| {
                                let a = f[i];
                                let b = f[(i + 1) % f.len()];
                                a == b || mesh.verts[a as usize].distance_squared(mesh.verts[b as usize]) <= tol_sq
                            })
                    })
                    .collect();
                mesh.keep_faces(&keep);
                mesh.retain_face_materials(&keep);
            }
            mesh.merge_by_distance(1e-6);
            if mesh.has_face_materials() && mesh.face_materials.len() != mesh.faces.len() {
                mesh.face_materials.resize(mesh.faces.len(), 0);
                mesh.compact_face_materials();
            }
        } else {
            mesh.merge_by_distance(1e-6);
        }
    }
    if mesh.faces.is_empty() {
        return Ok(None);
    }
    let mut slot_iter = slot_materials.into_iter();
    let (color, material) = slot_iter.next().unwrap_or((None, None));
    let extra_materials: Vec<Material> = slot_iter
        .map(|(bc, mat)| {
            mat.unwrap_or_else(|| Material {
                base_color: bc.unwrap_or_else(|| Material::default().base_color),
                ..Default::default()
            })
        })
        .collect();
    let name = node["name"].as_str().or(mdoc["name"].as_str()).unwrap_or("Mesh").to_string();
    Ok(Some(NodeMesh { name, mesh, color, material, extra_materials }))
}

fn parse_glb(b: &[u8]) -> Result<(Value, Option<&[u8]>), String> {
    let u32_at = |o: usize| b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap()));
    let mut o = 12;
    let mut json = None;
    let mut bin = None;
    while let (Some(len), Some(ty)) = (u32_at(o), u32_at(o + 4)) {
        let data = b.get(o + 8..o + 8 + len as usize).ok_or("GLB truncated")?;
        match ty {
            0x4E4F534A => json = Some(serde_json::from_slice(data).map_err(|e| e.to_string())?),
            0x004E4942 => bin = Some(data),
            _ => {}
        }
        o += 8 + len as usize;
    }
    Ok((json.ok_or("GLB without JSON")?, bin))
}

fn read_f32_arr<const N: usize>(v: &Value) -> Option<[f32; N]> {
    let a = v.as_array()?;
    let mut out = [0.0f32; N];
    let mut k = 0usize;
    for x in a {
        if let Some(f) = x.as_f64() {
            if k >= N {
                return None;
            }
            out[k] = f as f32;
            k += 1;
        }
    }
    (k == N).then_some(out)
}

pub(crate) fn node_matrix(n: &Value) -> Mat4 {
    if let Some(m) = read_f32_arr::<16>(&n["matrix"]) {
        return Mat4::from_cols_array(&m);
    }
    let t = read_f32_arr::<3>(&n["translation"]).map(Vec3::from_array).unwrap_or(Vec3::ZERO);
    let r = read_f32_arr::<4>(&n["rotation"]).map(|r| Quat::from_xyzw(r[0], r[1], r[2], r[3]).normalize()).unwrap_or(Quat::IDENTITY);
    let s = read_f32_arr::<3>(&n["scale"]).map(Vec3::from_array).unwrap_or(Vec3::ONE);
    Mat4::from_scale_rotation_translation(s, r, t)
}

struct ViewSpec {
    bv: usize,
    offset: usize,
    count: usize,
    comps: usize,
    ct: u64,
}

fn resolve_view<'a, B: AsRef<[u8]>>(doc: &Value, buffers: &'a [B], spec: &ViewSpec, csize: usize) -> Result<(&'a [u8], usize), String> {
    let view = doc["bufferViews"].get(spec.bv).ok_or("missing buffer view")?;
    let buf = buffers.get(view["buffer"].as_u64().unwrap_or(0) as usize).ok_or("missing buffer")?.as_ref();
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
    let size = view["byteLength"].as_u64().ok_or("missing view length")? as usize;
    let end = start.checked_add(size).ok_or("view overflow")?;
    let bytes = buf.get(start..end).ok_or("view out of bounds")?;
    let elem_bytes = spec.comps * csize;
    let stride = view["byteStride"].as_u64().map(|s| s as usize).unwrap_or(elem_bytes);
    if stride < elem_bytes {
        return Err("invalid accessor stride".into());
    }
    if spec.count == 0 {
        return Ok((&[], stride));
    }
    let last_end = (spec.count - 1)
        .checked_mul(stride)
        .and_then(|n| n.checked_add(spec.offset))
        .and_then(|n| n.checked_add(elem_bytes))
        .ok_or("accessor overflow")?;
    let slice = bytes.get(spec.offset..last_end).ok_or("accessor out of bounds")?;
    Ok((slice, stride))
}

fn read_view_floats<B: AsRef<[u8]>>(doc: &Value, buffers: &[B], spec: &ViewSpec, out: &mut [f32]) -> Result<(), String> {
    let csize = match spec.ct {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        5125 | 5126 => 4,
        _ => return Err("unsupported component type".into()),
    };
    let (slice, stride) = resolve_view(doc, buffers, spec, csize)?;
    if spec.count == 0 {
        return Ok(());
    }
    let elem_bytes = spec.comps * csize;
    if stride == elem_bytes {
        match spec.ct {
            5126 => {
                for (dst, b) in out.iter_mut().zip(slice.as_chunks::<4>().0) {
                    *dst = f32::from_le_bytes(*b);
                }
            }
            5123 => {
                for (dst, b) in out.iter_mut().zip(slice.as_chunks::<2>().0) {
                    *dst = u16::from_le_bytes(*b) as f32;
                }
            }
            5125 => {
                for (dst, b) in out.iter_mut().zip(slice.as_chunks::<4>().0) {
                    *dst = u32::from_le_bytes(*b) as f32;
                }
            }
            5121 => {
                for (dst, &b) in out.iter_mut().zip(slice) {
                    *dst = b as f32;
                }
            }
            5120 => {
                for (dst, &b) in out.iter_mut().zip(slice) {
                    *dst = b as i8 as f32;
                }
            }
            _ => {
                for (dst, b) in out.iter_mut().zip(slice.as_chunks::<2>().0) {
                    *dst = i16::from_le_bytes(*b) as f32;
                }
            }
        }
    } else {
        match spec.ct {
            5126 => {
                for e in 0..spec.count {
                    let row = &slice[e * stride..e * stride + elem_bytes];
                    for (c, b) in row.as_chunks::<4>().0.iter().enumerate() {
                        out[e * spec.comps + c] = f32::from_le_bytes(*b);
                    }
                }
            }
            5123 => {
                for e in 0..spec.count {
                    let row = &slice[e * stride..e * stride + elem_bytes];
                    for (c, b) in row.as_chunks::<2>().0.iter().enumerate() {
                        out[e * spec.comps + c] = u16::from_le_bytes(*b) as f32;
                    }
                }
            }
            5125 => {
                for e in 0..spec.count {
                    let row = &slice[e * stride..e * stride + elem_bytes];
                    for (c, b) in row.as_chunks::<4>().0.iter().enumerate() {
                        out[e * spec.comps + c] = u32::from_le_bytes(*b) as f32;
                    }
                }
            }
            5121 => {
                for e in 0..spec.count {
                    let row = &slice[e * stride..e * stride + elem_bytes];
                    for (c, &b) in row.iter().enumerate() {
                        out[e * spec.comps + c] = b as f32;
                    }
                }
            }
            5120 => {
                for e in 0..spec.count {
                    let row = &slice[e * stride..e * stride + elem_bytes];
                    for (c, &b) in row.iter().enumerate() {
                        out[e * spec.comps + c] = b as i8 as f32;
                    }
                }
            }
            _ => {
                for e in 0..spec.count {
                    let row = &slice[e * stride..e * stride + elem_bytes];
                    for (c, b) in row.as_chunks::<2>().0.iter().enumerate() {
                        out[e * spec.comps + c] = i16::from_le_bytes(*b) as f32;
                    }
                }
            }
        }
    }
    Ok(())
}

fn read_view_u32<B: AsRef<[u8]>>(doc: &Value, buffers: &[B], spec: &ViewSpec, out: &mut [u32]) -> Result<(), String> {
    let csize = match spec.ct {
        5121 => 1,
        5123 => 2,
        5125 => 4,
        _ => return Err("unsupported index component type".into()),
    };
    let (slice, stride) = resolve_view(doc, buffers, spec, csize)?;
    if spec.count == 0 {
        return Ok(());
    }
    if stride == csize {
        match spec.ct {
            5121 => {
                for (dst, &b) in out.iter_mut().zip(slice) {
                    *dst = b as u32;
                }
            }
            5123 => {
                for (dst, b) in out.iter_mut().zip(slice.as_chunks::<2>().0) {
                    *dst = u16::from_le_bytes(*b) as u32;
                }
            }
            _ => {
                for (dst, b) in out.iter_mut().zip(slice.as_chunks::<4>().0) {
                    *dst = u32::from_le_bytes(*b);
                }
            }
        }
    } else {
        match spec.ct {
            5121 => {
                for (e, dst) in out.iter_mut().enumerate() {
                    *dst = slice[e * stride] as u32;
                }
            }
            5123 => {
                for (e, dst) in out.iter_mut().enumerate() {
                    let o = e * stride;
                    *dst = u16::from_le_bytes(slice[o..o + 2].try_into().unwrap()) as u32;
                }
            }
            _ => {
                for (e, dst) in out.iter_mut().enumerate() {
                    let o = e * stride;
                    *dst = u32::from_le_bytes(slice[o..o + 4].try_into().unwrap());
                }
            }
        }
    }
    Ok(())
}

fn read_indices_u32<B: AsRef<[u8]>>(doc: &Value, buffers: &[B], i: usize) -> Result<Vec<u32>, String> {
    let a = doc["accessors"].get(i).ok_or("missing accessor")?;
    let ct = a["componentType"].as_u64().ok_or("missing component type")?;
    if a["type"].as_str() != Some("SCALAR") || !matches!(ct, 5121 | 5123 | 5125) {
        return Ok(read_accessor(doc, buffers, i)?.into_iter().map(|v| v as u32).collect());
    }
    let count = a["count"].as_u64().ok_or("accessor without count")? as usize;
    if count > 64_000_000 {
        return Err("accessor too large".into());
    }
    let mut out = vec![0u32; count];
    if let Some(bv) = a["bufferView"].as_u64() {
        let offset = a["byteOffset"].as_u64().unwrap_or(0) as usize;
        read_view_u32(doc, buffers, &ViewSpec { bv: bv as usize, offset, count, comps: 1, ct }, &mut out)?;
    }
    if let Some(sparse) = a.get("sparse") {
        let n = sparse["count"].as_u64().ok_or("missing sparse count")? as usize;
        if n > count {
            return Err("sparse count out of range".into());
        }
        let index_type = sparse["indices"]["componentType"].as_u64().ok_or("missing sparse index type")?;
        if !matches!(index_type, 5121 | 5123 | 5125) {
            return Err("invalid sparse index type".into());
        }
        let mut indices = vec![0u32; n];
        let mut values = vec![0u32; n];
        if let Some(ibv) = sparse["indices"]["bufferView"].as_u64() {
            let ioff = sparse["indices"]["byteOffset"].as_u64().unwrap_or(0) as usize;
            read_view_u32(doc, buffers, &ViewSpec { bv: ibv as usize, offset: ioff, count: n, comps: 1, ct: index_type }, &mut indices)?;
        }
        if let Some(vbv) = sparse["values"]["bufferView"].as_u64() {
            let voff = sparse["values"]["byteOffset"].as_u64().unwrap_or(0) as usize;
            read_view_u32(doc, buffers, &ViewSpec { bv: vbv as usize, offset: voff, count: n, comps: 1, ct }, &mut values)?;
        }
        let mut previous = None;
        for (j, &index) in indices.iter().enumerate() {
            let k = index as usize;
            if k >= count || previous.is_some_and(|p| k <= p) {
                return Err("invalid sparse index".into());
            }
            previous = Some(k);
            out[k] = values[j];
        }
    }
    Ok(out)
}

pub(crate) fn read_accessor<B: AsRef<[u8]>>(doc: &Value, buffers: &[B], i: usize) -> Result<Vec<f32>, String> {
    let a = doc["accessors"].get(i).ok_or("missing accessor")?;
    let count = a["count"].as_u64().ok_or("accessor without count")? as usize;
    let comps = match a["type"].as_str() {
        Some("SCALAR") => 1, Some("VEC2") => 2, Some("VEC3") => 3, Some("VEC4") => 4,
        Some("MAT4") => 16, _ => return Err("unsupported accessor type".into()),
    };
    let ct = a["componentType"].as_u64().ok_or("missing component type")?;
    if !matches!(ct, 5120 | 5121 | 5122 | 5123 | 5125 | 5126) {
        return Err("unsupported component type".into());
    }
    let len = count.checked_mul(comps).filter(|n| *n <= 64_000_000).ok_or("accessor too large")?;
    let mut out = vec![0.0f32; len];
    if let Some(bv) = a["bufferView"].as_u64() {
        let offset = a["byteOffset"].as_u64().unwrap_or(0) as usize;
        read_view_floats(doc, buffers, &ViewSpec { bv: bv as usize, offset, count, comps, ct }, &mut out)?;
    }
    if let Some(sparse) = a.get("sparse") {
        let n = sparse["count"].as_u64().ok_or("missing sparse count")? as usize;
        if n > count { return Err("sparse count out of range".into()); }
        let index_type = sparse["indices"]["componentType"].as_u64().ok_or("missing sparse index type")?;
        if !matches!(index_type, 5121 | 5123 | 5125) { return Err("invalid sparse index type".into()); }
        let mut indices = vec![0u32; n];
        let mut values = vec![0.0f32; n * comps];
        if let Some(ibv) = sparse["indices"]["bufferView"].as_u64() {
            let ioff = sparse["indices"]["byteOffset"].as_u64().unwrap_or(0) as usize;
            read_view_u32(doc, buffers, &ViewSpec { bv: ibv as usize, offset: ioff, count: n, comps: 1, ct: index_type }, &mut indices)?;
        }
        if let Some(vbv) = sparse["values"]["bufferView"].as_u64() {
            let voff = sparse["values"]["byteOffset"].as_u64().unwrap_or(0) as usize;
            read_view_floats(doc, buffers, &ViewSpec { bv: vbv as usize, offset: voff, count: n, comps, ct }, &mut values)?;
        }
        let mut previous = None;
        for (j, &index) in indices.iter().enumerate() {
            let k = index as usize;
            if k >= count || previous.is_some_and(|p| k <= p) { return Err("invalid sparse index".into()); }
            previous = Some(k);
            out[k * comps..(k + 1) * comps].copy_from_slice(&values[j * comps..(j + 1) * comps]);
        }
    }
    if out.iter().any(|v| !v.is_finite()) { return Err("non-finite accessor".into()); }
    Ok(out)
}

/// COLOR_0 as RGBA 0..1 (VEC3 or VEC4; normalized ubyte/ushort or float).
fn read_colors<B: AsRef<[u8]>>(doc: &Value, buffers: &[B], i: usize, count: usize) -> Option<Vec<[f32; 4]>> {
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

pub(crate) fn floats(v: &Value) -> Vec<f32> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect()).unwrap_or_default()
}

/// Material + textures of `materials[mi]`. Images are embedded so the scene
/// stays portable; external files also keep their (absolute) path.
fn read_material<B: AsRef<[u8]>>(doc: &Value, buffers: &[B], dir: Option<&Path>, mi: usize) -> (Option<[f32; 4]>, Option<Material>) {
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
    read_surface_extensions(&mdoc["extensions"], &mut mat.surface);
    mat.base_tex = read_texture(doc, buffers, dir, &pbr["baseColorTexture"]["index"]);
    mat.normal_tex = read_texture(doc, buffers, dir, &mdoc["normalTexture"]["index"]);
    // Normal map intensity (`normalTexture.scale`, 1 when missing).
    if !mat.normal_tex.empty() {
        mat.bump = mdoc["normalTexture"]["scale"].as_f64().map_or(1.0, |v| (v as f32).clamp(0.0, 8.0));
    }
    mat.emit_tex = read_texture(doc, buffers, dir, &mdoc["emissiveTexture"]["index"]);
    (Some(mat.base_color), Some(mat))
}

/// `KHR_materials_*` for the realistic surface layers (those that exist:
/// transmission, volume tint, IOR, clear coat, sheen, specular,
/// anisotropy). Subsurface has no ratified extension and is not written.
pub(crate) fn surface_extensions(s: &crate::surface::Surface) -> Option<Value> {
    use crate::surface::fx;
    let s = s.sanitized();
    let mut e = serde_json::Map::new();
    let mask = s.fx_mask();
    if mask & fx::TRANSMISSION != 0 {
        e.insert("KHR_materials_transmission".into(), json!({"transmissionFactor": s.transmission}));
        if s.glass_tint != [1.0; 3] {
            e.insert("KHR_materials_volume".into(), json!({"thicknessFactor": 0.1, "attenuationColor": s.glass_tint, "attenuationDistance": 0.5}));
        }
    }
    if (s.ior - 1.5).abs() > 1e-4 {
        e.insert("KHR_materials_ior".into(), json!({"ior": s.ior}));
    }
    if mask & fx::CLEARCOAT != 0 {
        e.insert("KHR_materials_clearcoat".into(), json!({"clearcoatFactor": s.clearcoat, "clearcoatRoughnessFactor": s.clearcoat_roughness}));
    }
    if mask & fx::SHEEN != 0 {
        e.insert("KHR_materials_sheen".into(), json!({"sheenColorFactor": [s.sheen, s.sheen, s.sheen], "sheenRoughnessFactor": 0.5}));
    }
    if (s.specular - 0.5).abs() > 1e-4 || s.specular_tint > 1e-4 {
        e.insert("KHR_materials_specular".into(), json!({"specularFactor": s.specular * 2.0}));
    }
    if mask & fx::ANISOTROPY != 0 {
        e.insert("KHR_materials_anisotropy".into(), json!({"anisotropyStrength": s.anisotropy.abs(), "anisotropyRotation": s.aniso_rotation * std::f32::consts::TAU}));
    }
    (!e.is_empty()).then_some(Value::Object(e))
}

/// Inverse of [`surface_extensions`] (missing extensions leave defaults).
pub(crate) fn read_surface_extensions(ext: &Value, s: &mut crate::surface::Surface) {
    if let Some(v) = ext["KHR_materials_transmission"]["transmissionFactor"].as_f64() {
        s.transmission = v as f32;
    }
    if let Some(v) = ext["KHR_materials_ior"]["ior"].as_f64() {
        s.ior = v as f32;
    }
    let tint = floats(&ext["KHR_materials_volume"]["attenuationColor"]);
    if tint.len() == 3 {
        s.glass_tint = [tint[0], tint[1], tint[2]];
    }
    let c = &ext["KHR_materials_clearcoat"];
    if let Some(v) = c["clearcoatFactor"].as_f64() {
        s.clearcoat = v as f32;
        s.clearcoat_roughness = c["clearcoatRoughnessFactor"].as_f64().unwrap_or(0.0) as f32;
    }
    let sheen = floats(&ext["KHR_materials_sheen"]["sheenColorFactor"]);
    if sheen.len() == 3 {
        s.sheen = sheen[0].max(sheen[1]).max(sheen[2]);
    }
    if let Some(v) = ext["KHR_materials_specular"]["specularFactor"].as_f64() {
        s.specular = v as f32 * 0.5;
    }
    let a = &ext["KHR_materials_anisotropy"];
    if let Some(v) = a["anisotropyStrength"].as_f64() {
        s.anisotropy = v as f32;
        s.aniso_rotation = (a["anisotropyRotation"].as_f64().unwrap_or(0.0) as f32 / std::f32::consts::TAU).rem_euclid(1.0);
    }
    *s = s.sanitized();
}

fn read_texture<B: AsRef<[u8]>>(doc: &Value, buffers: &[B], dir: Option<&Path>, idx: &Value) -> TextureSlot {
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
        let buf = buffers.get(view["buffer"].as_u64().unwrap_or(0) as usize).map(AsRef::as_ref);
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
    const SKIP: u8 = 0xFE;
    const BAD: u8 = 0xFF;
    const LUT: [u8; 256] = {
        let mut t = [BAD; 256];
        let mut i = 0usize;
        while i < 26 {
            t[b'A' as usize + i] = i as u8;
            t[b'a' as usize + i] = (i + 26) as u8;
            i += 1;
        }
        let mut d = 0usize;
        while d < 10 {
            t[b'0' as usize + d] = (d + 52) as u8;
            d += 1;
        }
        t[b'+' as usize] = 62;
        t[b'-' as usize] = 62;
        t[b'/' as usize] = 63;
        t[b'_' as usize] = 63;
        t[b'=' as usize] = SKIP;
        t[b' ' as usize] = SKIP;
        t[b'\t' as usize] = SKIP;
        t[b'\n' as usize] = SKIP;
        t[b'\r' as usize] = SKIP;
        t[0x0C] = SKIP;
        t
    };
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3 + 3);
    let mut i = 0usize;
    let mut acc = 0u32;
    let mut k = 0u32;
    while i + 4 <= bytes.len() {
        if k == 0 {
            let a = LUT[bytes[i] as usize];
            let b = LUT[bytes[i + 1] as usize];
            let c = LUT[bytes[i + 2] as usize];
            let d = LUT[bytes[i + 3] as usize];
            if (a | b | c | d) < 64 {
                let n = ((a as u32) << 18) | ((b as u32) << 12) | ((c as u32) << 6) | (d as u32);
                out.push((n >> 16) as u8);
                out.push((n >> 8) as u8);
                out.push(n as u8);
                i += 4;
                continue;
            }
        }
        let v = LUT[bytes[i] as usize];
        i += 1;
        if v == SKIP {
            continue;
        }
        if v == BAD {
            return None;
        }
        acc |= (v as u32) << (18 - 6 * k);
        k += 1;
        if k == 4 {
            out.push((acc >> 16) as u8);
            out.push((acc >> 8) as u8);
            out.push(acc as u8);
            acc = 0;
            k = 0;
        }
    }
    while i < bytes.len() {
        let v = LUT[bytes[i] as usize];
        i += 1;
        if v == SKIP {
            continue;
        }
        if v == BAD {
            return None;
        }
        acc |= (v as u32) << (18 - 6 * k);
        k += 1;
        if k == 4 {
            out.push((acc >> 16) as u8);
            out.push((acc >> 8) as u8);
            out.push(acc as u8);
            acc = 0;
            k = 0;
        }
    }
    if k > 0 {
        out.push((acc >> 16) as u8);
        if k > 2 {
            out.push((acc >> 8) as u8);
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

/// Write a binary glTF (`.glb`). Y-up as the format requires. Flat list of
/// mesh nodes; see [`export_scene`] for hierarchy,
/// cameras, lights and animation.
pub fn write_glb(objects: &[ExportObject]) -> Vec<u8> {
    let c = y_to_z_matrix().inverse(); // Z-up -> Y-up
    let ci = c.inverse();
    let mut g = GlbBuilder::default();
    let mut nodes = Vec::new();
    for o in objects {
        let Some(mesh) = g.add_mesh(o.name, &o.mesh, o.material, [o.tex_base, o.tex_normal, o.tex_emit]) else { continue };
        let m = c * o.world * ci;
        nodes.push(json!({"name": o.name, "mesh": mesh, "matrix": m.to_cols_array()}));
    }
    let roots: Vec<usize> = (0..nodes.len()).collect();
    g.finish(json!({"scene": 0, "scenes": [{"nodes": roots}], "nodes": nodes}))
}

/// Shared GLB writer: one binary buffer plus the glTF arrays that point
/// into it. Format-level pieces (meshes, materials, images, accessors) live
/// here so the scene exporter can add nodes, animations and, later, skins
/// (`JOINTS_0`/`WEIGHTS_0` + `inverseBindMatrices`) and morph targets
/// without touching the mesh code.
#[derive(Default)]
pub(crate) struct GlbBuilder {
    bin: Vec<u8>,
    views: Vec<Value>,
    pub accessors: Vec<Value>,
    pub meshes: Vec<Value>,
    /// Per glTF mesh -> per primitive -> source vertex index in the original `Mesh::verts`.
    mesh_prim_vertices: Vec<Vec<Vec<usize>>>,
    pub materials: Vec<Value>,
    images: Vec<Value>,
    textures: Vec<Value>,
    /// Identical images (same bytes + mime) share one texture.
    seen: HashMap<u64, usize>,
}

impl GlbBuilder {
    fn align4(&mut self) {
        let rem = self.bin.len() & 3;
        if rem != 0 {
            self.bin.resize(self.bin.len() + (4 - rem), 0);
        }
    }

    fn push_view(&mut self, data: &[u8], target: Option<u32>) -> usize {
        self.align4();
        let mut v = json!({"buffer": 0, "byteOffset": self.bin.len(), "byteLength": data.len()});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.views.push(v);
        self.bin.extend_from_slice(data);
        self.views.len() - 1
    }

    fn push_view_with(&mut self, byte_len: usize, target: Option<u32>, write: impl FnOnce(&mut Vec<u8>)) -> usize {
        self.align4();
        let offset = self.bin.len();
        let mut v = json!({"buffer": 0, "byteOffset": offset, "byteLength": byte_len});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.views.push(v);
        self.bin.reserve(byte_len);
        write(&mut self.bin);
        debug_assert_eq!(self.bin.len(), offset + byte_len);
        self.views.len() - 1
    }

    fn push_floats_opts(&mut self, data: &[f32], ty: &str, target: Option<u32>, with_bounds: bool) -> usize {
        let comps = match ty {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            _ => 16,
        };
        let byte_len = data.len() * 4;
        let bv = self.push_view_with(byte_len, target, |bin| {
            let start = bin.len();
            bin.resize(start + byte_len, 0);
            for (dst, &f) in bin[start..].as_chunks_mut::<4>().0.iter_mut().zip(data) {
                *dst = f.to_le_bytes();
            }
        });
        let mut a = json!({"bufferView": bv, "componentType": 5126, "count": data.len() / comps, "type": ty});
        if with_bounds && !data.is_empty() {
            let mut lo = [f32::MAX; 16];
            let mut hi = [f32::MIN; 16];
            for e in data.chunks_exact(comps) {
                for k in 0..comps {
                    lo[k] = lo[k].min(e[k]);
                    hi[k] = hi[k].max(e[k]);
                }
            }
            a["min"] = json!(&lo[..comps]);
            a["max"] = json!(&hi[..comps]);
        }
        self.accessors.push(a);
        self.accessors.len() - 1
    }

    /// Float accessor (`ty` = "SCALAR", "VEC3", "VEC4"…) with min/max, as
    /// animation inputs require. `target` is the buffer-view target
    /// (34962 for vertex data, `None` for animation data).
    pub fn push_floats(&mut self, data: &[f32], ty: &str, target: Option<u32>) -> usize {
        self.push_floats_opts(data, ty, target, true)
    }

    fn push_u32s(&mut self, data: &[u32], target: Option<u32>) -> usize {
        let byte_len = data.len() * 4;
        let bv = self.push_view_with(byte_len, target, |bin| {
            let start = bin.len();
            bin.resize(start + byte_len, 0);
            for (dst, &i) in bin[start..].as_chunks_mut::<4>().0.iter_mut().zip(data) {
                *dst = i.to_le_bytes();
            }
        });
        self.accessors.push(json!({"bufferView": bv, "componentType": 5125, "count": data.len(), "type": "SCALAR"}));
        self.accessors.len() - 1
    }

    fn push_image(&mut self, tex: ExportTex) -> usize {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut h = DefaultHasher::new();
        tex.mime.hash(&mut h);
        tex.bytes.hash(&mut h);
        let k = h.finish();
        if let Some(&ti) = self.seen.get(&k) {
            return ti;
        }
        let bv = self.push_view(tex.bytes, None);
        self.images.push(json!({"bufferView": bv, "mimeType": tex.mime}));
        self.textures.push(json!({"source": self.images.len() - 1}));
        let ti = self.textures.len() - 1;
        self.seen.insert(k, ti);
        ti
    }

    fn push_material(&mut self, name: String, mat: &Material, tex: [Option<ExportTex>; 3]) -> usize {
        let e = mat.emission.min(1.0);
        let bc = mat.base_color;
        let mut mat_j = json!({
            "name": name,
            "pbrMetallicRoughness": {"baseColorFactor": bc, "metallicFactor": mat.metallic, "roughnessFactor": mat.roughness},
            "emissiveFactor": [bc[0]*e, bc[1]*e, bc[2]*e],
            "alphaMode": if bc[3] < 0.999 { "BLEND" } else { "OPAQUE" },
        });
        if let Some(ext) = surface_extensions(&mat.surface) {
            mat_j["extensions"] = ext;
        }
        let [tb, tn, te] = tex;
        if let Some(t) = tb {
            mat_j["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": self.push_image(t)});
        }
        if let Some(t) = tn {
            mat_j["normalTexture"] = json!({"index": self.push_image(t)});
            if (mat.bump - 1.0).abs() > 1e-4 {
                mat_j["normalTexture"]["scale"] = json!(mat.bump);
            }
        }
        if let Some(t) = te {
            mat_j["emissiveTexture"] = json!({"index": self.push_image(t)});
        }
        self.materials.push(mat_j);
        self.materials.len() - 1
    }

    #[allow(clippy::too_many_arguments)]
    fn build_primitive(
        &mut self,
        m: &Mesh,
        face_ids: Option<&[usize]>,
        smooth_welded: bool,
        vn: Option<&[Vec3]>,
        vuv: Option<&[Vec2]>,
        has_uv: bool,
        has_col: bool,
        mat_idx: usize,
    ) -> Option<(Value, Vec<usize>)> {
        let flip = |u: Vec2| [u.x, 1.0 - u.y];
        let mut source_vertices: Vec<usize>;
        let mut pos: Vec<f32>;
        let mut nrm: Vec<f32>;
        let mut tuv: Vec<f32>;
        let mut cols: Vec<f32>;
        let mut idx: Vec<u32>;

        if smooth_welded {
            let vn = vn.unwrap();
            if let Some(fids) = face_ids {
                let tri_count: usize = fids.iter().map(|&fi| m.faces[fi].len().saturating_sub(2)).sum();
                if tri_count == 0 {
                    return None;
                }
                let mut remap = vec![u32::MAX; m.verts.len()];
                source_vertices = Vec::new();
                pos = Vec::new();
                nrm = Vec::new();
                tuv = Vec::new();
                cols = Vec::new();
                idx = Vec::with_capacity(tri_count * 3);
                for &fi in fids {
                    let f = &m.faces[fi];
                    if f.len() < 3 {
                        continue;
                    }
                    let mut local = |vi: u32| -> u32 {
                        let slot = &mut remap[vi as usize];
                        if *slot == u32::MAX {
                            let id = source_vertices.len() as u32;
                            *slot = id;
                            let uvi = vi as usize;
                            source_vertices.push(uvi);
                            if has_col {
                                cols.extend_from_slice(&m.vcolor_at(uvi));
                            }
                            pos.extend_from_slice(&super::z_up_to_y_up(m.verts[uvi]).to_array());
                            nrm.extend_from_slice(&super::z_up_to_y_up(vn[uvi]).to_array());
                            if has_uv {
                                tuv.extend_from_slice(&flip(vuv.unwrap()[uvi]));
                            }
                            id
                        } else {
                            *slot
                        }
                    };
                    let v0 = local(f[0]);
                    for k in 1..f.len() - 1 {
                        let v1 = local(f[k]);
                        let v2 = local(f[k + 1]);
                        idx.extend_from_slice(&[v0, v1, v2]);
                    }
                }
            } else {
                let tri_count: usize = m.faces.iter().map(|f| f.len().saturating_sub(2)).sum();
                if tri_count == 0 {
                    return None;
                }
                let vc = m.verts.len();
                source_vertices = Vec::with_capacity(vc);
                pos = Vec::with_capacity(vc * 3);
                nrm = Vec::with_capacity(vc * 3);
                tuv = if has_uv { Vec::with_capacity(vc * 2) } else { Vec::new() };
                cols = if has_col { Vec::with_capacity(vc * 4) } else { Vec::new() };
                idx = Vec::with_capacity(tri_count * 3);
                for (vi, (v, n)) in m.verts.iter().zip(vn).enumerate() {
                    source_vertices.push(vi);
                    if has_col {
                        cols.extend_from_slice(&m.vcolor_at(vi));
                    }
                    pos.extend_from_slice(&super::z_up_to_y_up(*v).to_array());
                    nrm.extend_from_slice(&super::z_up_to_y_up(*n).to_array());
                    if has_uv {
                        tuv.extend_from_slice(&flip(vuv.unwrap()[vi]));
                    }
                }
                for f in &m.faces {
                    for k in 1..f.len().saturating_sub(1) {
                        idx.extend_from_slice(&[f[0], f[k], f[k + 1]]);
                    }
                }
            }
        } else {
            let (tri_count, corner_count) = match face_ids {
                Some(fids) => (
                    fids.iter().map(|&fi| m.faces[fi].len().saturating_sub(2)).sum::<usize>(),
                    fids.iter().map(|&fi| m.faces[fi].len()).sum::<usize>(),
                ),
                None => (
                    m.faces.iter().map(|f| f.len().saturating_sub(2)).sum::<usize>(),
                    m.faces.iter().map(Vec::len).sum::<usize>(),
                ),
            };
            if tri_count == 0 {
                return None;
            }
            source_vertices = Vec::with_capacity(corner_count);
            pos = Vec::with_capacity(corner_count * 3);
            nrm = Vec::with_capacity(corner_count * 3);
            tuv = if has_uv { Vec::with_capacity(corner_count * 2) } else { Vec::new() };
            cols = if has_col { Vec::with_capacity(corner_count * 4) } else { Vec::new() };
            idx = Vec::with_capacity(tri_count * 3);
            let mut emit_face = |fi: usize| {
                let f = &m.faces[fi];
                if f.len() < 3 {
                    return;
                }
                let n = super::z_up_to_y_up(m.face_normal(f)).to_array();
                let base = (pos.len() / 3) as u32;
                for (k, &v) in f.iter().enumerate() {
                    let vi = v as usize;
                    source_vertices.push(vi);
                    if has_col {
                        cols.extend_from_slice(&m.vcolor_at(vi));
                    }
                    pos.extend_from_slice(&super::z_up_to_y_up(m.verts[vi]).to_array());
                    nrm.extend_from_slice(&n);
                    if has_uv {
                        tuv.extend_from_slice(&flip(m.uv_corner(fi, k)));
                    }
                }
                for k in 1..f.len().saturating_sub(1) as u32 {
                    idx.extend_from_slice(&[base, base + k, base + k + 1]);
                }
            };
            match face_ids {
                Some(fids) => {
                    for &fi in fids {
                        emit_face(fi);
                    }
                }
                None => {
                    for fi in 0..m.faces.len() {
                        emit_face(fi);
                    }
                }
            }
        }
        if idx.is_empty() {
            return None;
        }
        let pa = self.push_floats_opts(&pos, "VEC3", Some(34962), true);
        let na = self.push_floats_opts(&nrm, "VEC3", Some(34962), false);
        let ia = self.push_u32s(&idx, Some(34963));
        let mut attrs = json!({"POSITION": pa, "NORMAL": na});
        if has_uv {
            let ta = self.push_floats_opts(&tuv, "VEC2", Some(34962), false);
            attrs["TEXCOORD_0"] = json!(ta);
        }
        if has_col {
            let cv = self.push_floats_opts(&cols, "VEC4", Some(34962), false);
            attrs["COLOR_0"] = json!(cv);
        }
        Some((json!({"attributes": attrs, "indices": ia, "material": mat_idx}), source_vertices))
    }

    /// Add a mesh (object space, Z-up) with its material; returns the glTF
    /// mesh index, or `None` when it has no faces. `tex` = base, normal, emission.
    pub fn add_mesh(&mut self, name: &str, m: &Mesh, mat: &Material, tex: [Option<ExportTex>; 3]) -> Option<usize> {
        self.add_mesh_multi(name, m, &[(mat, tex)])
    }

    /// Add a mesh with multiple material slots: when `m.has_face_materials()`
    /// and more than one slot is provided, emits one glTF primitive per used
    /// material slot, each bound to its own glTF material entry.
    pub fn add_mesh_multi(&mut self, name: &str, m: &Mesh, mats: &[(&Material, [Option<ExportTex>; 3])]) -> Option<usize> {
        if mats.is_empty() || m.tri_count() == 0 {
            return None;
        }
        let has_uv = m.has_uvs();
        let has_col = m.has_vcolors();
        let smooth_welded = m.smooth && (!has_uv || uvs_welded(m));
        let vn = if smooth_welded { Some(m.vertex_normals()) } else { None };
        let vuv = if smooth_welded && has_uv {
            let mut v = vec![Vec2::ZERO; m.verts.len()];
            for (fi, f) in m.faces.iter().enumerate() {
                for (k, &vi) in f.iter().enumerate() {
                    if let Some(slot) = v.get_mut(vi as usize) {
                        *slot = m.uv_corner(fi, k);
                    }
                }
            }
            Some(v)
        } else {
            None
        };

        if !m.has_face_materials() || mats.len() == 1 {
            let mat_idx = self.push_material(format!("{name}_mat"), mats[0].0, mats[0].1);
            let (prim, verts) = self.build_primitive(m, None, smooth_welded, vn.as_deref(), vuv.as_deref(), has_uv, has_col, mat_idx)?;
            self.mesh_prim_vertices.push(vec![verts]);
            self.meshes.push(json!({"name": name, "primitives": [prim]}));
            return Some(self.meshes.len() - 1);
        }

        let mut by_slot: std::collections::BTreeMap<usize, Vec<usize>> = std::collections::BTreeMap::new();
        for (fi, f) in m.faces.iter().enumerate() {
            if f.len() < 3 {
                continue;
            }
            let raw = m.face_material(fi) as usize;
            let slot = if raw < mats.len() { raw } else { 0 };
            by_slot.entry(slot).or_default().push(fi);
        }
        let mut primitives = Vec::with_capacity(by_slot.len());
        let mut prim_verts = Vec::with_capacity(by_slot.len());
        for (slot, face_ids) in by_slot {
            let mat_name = if slot == 0 { format!("{name}_mat") } else { format!("{name}_mat_{slot}") };
            let (mat, tex) = mats[slot];
            let mat_idx = self.push_material(mat_name, mat, tex);
            if let Some((prim, verts)) =
                self.build_primitive(m, Some(&face_ids), smooth_welded, vn.as_deref(), vuv.as_deref(), has_uv, has_col, mat_idx)
            {
                primitives.push(prim);
                prim_verts.push(verts);
            }
        }
        if primitives.is_empty() {
            return None;
        }
        self.mesh_prim_vertices.push(prim_verts);
        self.meshes.push(json!({"name": name, "primitives": primitives}));
        Some(self.meshes.len() - 1)
    }

    /// Pack `doc` (nodes, scenes, animations, extensions…) plus the arrays
    /// gathered here into a GLB. Empty arrays are left out (the spec wants
    /// at least one item in any array that is present).
    pub fn finish(mut self, mut doc: Value) -> Vec<u8> {
        self.align4();
        doc["asset"] = json!({"version": "2.0", "generator": "ATLAS 3D (Rust)"});
        // Every KHR_materials_* extension a material uses must be declared.
        let mut used: Vec<String> = doc["extensionsUsed"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        for m in &self.materials {
            if let Some(e) = m["extensions"].as_object() {
                for k in e.keys() {
                    if !used.contains(k) {
                        used.push(k.clone());
                    }
                }
            }
        }
        if !used.is_empty() {
            doc["extensionsUsed"] = json!(used);
        }
        for (k, v) in [
            ("meshes", self.meshes),
            ("materials", self.materials),
            ("accessors", self.accessors),
            ("bufferViews", self.views),
            ("images", self.images),
            ("textures", self.textures),
        ] {
            if !v.is_empty() {
                doc[k] = Value::Array(v);
            }
        }
        if !self.bin.is_empty() {
            doc["buffers"] = json!([{"byteLength": self.bin.len()}]);
        }
        if let Some(o) = doc.as_object_mut() {
            o.retain(|_, v| !matches!(v, Value::Array(a) if a.is_empty()));
        }
        let mut js = serde_json::to_vec(&doc).unwrap();
        while !js.len().is_multiple_of(4) {
            js.push(b' ');
        }
        let bin = self.bin;
        let total = 12 + 8 + js.len() + if bin.is_empty() { 0 } else { 8 + bin.len() };
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(js.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
        out.extend_from_slice(&js);
        if !bin.is_empty() {
            out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
            out.extend_from_slice(&0x004E4942u32.to_le_bytes());
            out.extend_from_slice(&bin);
        }
        out
    }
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
                    if (*s - u).length_squared() > 1e-10 {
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
    fn normal_map_strength_roundtrips_as_normal_texture_scale() {
        let png = vec![137u8, 80, 78, 71, 13, 10, 26, 10, 0, 1, 2, 3];
        let mut mat = Material { bump: 0.4, ..Material::default() };
        let make = |mat: &Material| {
            let obj = ExportObject {
                name: "Cube",
                mesh: crate::primitives::cube(2.0),
                world: Mat4::IDENTITY,
                material: mat,
                tex_base: None,
                tex_normal: Some(ExportTex { bytes: &png, mime: "image/png" }),
                tex_emit: None,
            };
            read(&write_glb(&[obj]), None).unwrap()
        };
        let back = make(&mat);
        let m = back[0].material.as_ref().unwrap();
        assert!((m.bump - 0.4).abs() < 1e-5, "strength was {}", m.bump);
        // Full strength writes no `scale` (the glTF default) and reads back as 1.
        mat.bump = 1.0;
        assert!((make(&mat)[0].material.as_ref().unwrap().bump - 1.0).abs() < 1e-6);
        // The raw JSON carries the standard key.
        mat.bump = 2.5;
        let obj = ExportObject { name: "C", mesh: crate::primitives::cube(2.0), world: Mat4::IDENTITY, material: &mat, tex_base: None, tex_normal: Some(ExportTex { bytes: &png, mime: "image/png" }), tex_emit: None };
        let glb = write_glb(&[obj]);
        assert!(String::from_utf8_lossy(&glb).contains("\"scale\":2.5"));
    }

    #[test]
    fn base64() {
        assert_eq!(base64_decode("SGVsbG8=").unwrap(), b"Hello");
        assert_eq!(base64_decode("").unwrap(), b"");
        assert_eq!(base64_decode(" \n\tSGVs\r\nbG8=\n").unwrap(), b"Hello");
        assert_eq!(base64_decode("SGVsbG8").unwrap(), b"Hello");
        assert_eq!(base64_decode("fA==").unwrap(), b"|");
        assert_eq!(base64_decode("fHw=").unwrap(), b"||");
        // URL-safe alphabet (- and _)
        assert_eq!(base64_decode("-_-_").unwrap(), base64_decode("+/+/").unwrap());
        assert!(base64_decode("SGVs!G8=").is_none());
    }
}

// Scene exchange shares the mesh codec above.
pub use scene_exchange::{export_scene, try_export_scene, read_nodes, read_exchange, GlbOptions};

mod scene_exchange {
    //! glTF scene exchange: node hierarchy, cameras, lights
    //! (`KHR_lights_punctual`) and object animation (TRS channels), both ways.
    //!
    //! Axes: the scene is Z-up, glTF is Y-up. Every node's local matrix is
    //! conjugated by the axis change (`C·L·C⁻¹`), which keeps parent chains
    //! intact. Cameras and lights also get a fixed extra rotation: both look
    //! down their local -Z with +Y up, but ours do it in Z-up space.
    //!
    //! Animation is sampled at every frame of the chosen range and written as
    //! LINEAR samplers, so every interpolation the timeline offers (Bezier,
    //! bounce, elastic…) plays the same in any engine. Rotations are written
    //! as quaternions with sign continuity (no 360° spins between samples).
    //!
    use super as gltf;
    use super::{ExportTex, GlbBuilder};
    use crate::anim::{FCurve, Interp};
    use crate::io::{y_to_z_matrix, AnimTiming, ImportKind, ImportNode};
    use crate::scene::{Camera, Light, LightKind, ObjId, ObjKind, Object, Scene};
    use crate::texture::TextureSlot;
    use glam::{Mat4, Quat, Vec3};
    use serde_json::{json, Value};
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    use std::f32::consts::PI;
    use std::path::Path;

    /// Point/spot power (watts-like) → candela: 683 lm/W over 4π sr. Suns
    /// map 1:1 to lux.
    const W_TO_CD: f32 = 683.0 / (4.0 * PI);
    /// Longest animation written or read, in frames (guards huge ranges).
    const MAX_FRAMES: i64 = 100_000;

    /// Options of the GLB export dialog.
    #[derive(Clone, Debug, PartialEq)]
    pub struct GlbOptions {
        /// Only the selected objects (otherwise every visible object).
        pub selection_only: bool,
        /// Export meshes with the modifier stack applied.
        pub apply_modifiers: bool,
        /// Write object animation (location / rotation / scale).
        pub animation: bool,
        pub frame_start: i32,
        pub frame_end: i32,
    }

    impl GlbOptions {
        pub fn for_scene(s: &Scene) -> Self {
            Self { selection_only: false, apply_modifiers: true, animation: true, frame_start: s.frame_start, frame_end: s.frame_end }
        }
    }

    /// Raw image bytes + mime of a material slot, resolved by the caller (it
    /// knows the scene folder and its caches).
    pub type TexLookup<'a> = dyn Fn(&TextureSlot) -> Option<(Vec<u8>, String)> + 'a;

    /// Z-up → Y-up.
    fn to_y() -> Mat4 {
        y_to_z_matrix().inverse()
    }

    /// Extra rotation of camera and light nodes (see the module docs).
    fn view_fix(o: &ObjKind) -> Mat4 {
        match o {
            ObjKind::Camera(_) | ObjKind::Light(_) => to_y(),
            _ => Mat4::IDENTITY,
        }
    }

    /// The animated property of a glTF channel.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Channel {
        Translation,
        Rotation,
        Scale,
        Weights(usize),
    }

    impl Channel {
        fn path(self) -> &'static str {
            match self {
                Channel::Translation => "translation",
                Channel::Rotation => "rotation",
                Channel::Scale => "scale",
                Channel::Weights(_) => "weights",
            }
        }
    }

    // ---------------------------------------------------------------- export

    /// Checked application entry point: live deformations need stable vertex topology.
    pub fn try_export_scene(scene: &Scene, ids: &[ObjId], frame: f32, opts: &GlbOptions, tex: &TexLookup) -> Result<Vec<u8>, String> {
        for object in scene.objects.iter().filter(|o| ids.contains(&o.id)) {
            if object.skin.is_some() || !object.shape_keys.is_empty() {
                if opts.apply_modifiers && (!object.modifiers.is_empty() || object.reduction > 0. || object.soft_verts(frame).is_some()) {
                    return Err(format!("{}: live skin/morph export requires disabling Apply modifiers or baking a separate copy", object.name));
                }
                if let Some(skin) = &object.skin {
                    let arm = scene.get(skin.armature).and_then(Object::armature).ok_or("missing skin armature")?;
                    if arm.bones.len() > u16::MAX as usize { return Err("too many skin joints".into()); }
                }
            }
        }
        Ok(export_scene(scene, ids, frame, opts, tex))
    }

    /// Write `ids` (in scene order) as a GLB with their hierarchy. Objects
    /// whose parent is not exported hang from the nearest exported ancestor
    /// (their world placement, and its animation, is kept). `frame` is the
    /// current frame (used for modifiers and the rest pose).
    pub fn export_scene(scene: &Scene, ids: &[ObjId], frame: f32, opts: &GlbOptions, tex: &TexLookup) -> Vec<u8> {
        let c = to_y();
        let ci = c.inverse();
        let mut included_set: std::collections::HashSet<ObjId> = ids.iter().copied().collect();
        for id in ids {
            if let Some(skin) = scene.get(*id).and_then(|o| o.skin.as_ref()) {
                included_set.insert(skin.armature);
            }
        }
        let objs: Vec<&Object> = scene.objects.iter().filter(|o| included_set.contains(&o.id)).collect();
        let index: HashMap<ObjId, usize> = objs.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
        let parent: Vec<Option<usize>> = objs
            .iter()
            .map(|o| {
                let mut cur = o.parent;
                for _ in 0..64 {
                    let p = cur?;
                    if let Some(&i) = index.get(&p) {
                        return Some(i);
                    }
                    cur = scene.get(p).and_then(|q| q.parent);
                }
                None
            })
            .collect();
        let fix: Vec<Mat4> = objs.iter().map(|o| view_fix(&o.kind)).collect();
        let local = |sample: &Scene, i: usize| -> Mat4 {
            let w = sample.world_matrix(objs[i].id);
            let rel = match parent[i] {
                Some(p) => sample.world_matrix(objs[p].id).inverse() * w,
                None => w,
            };
            let kp = parent[i].map_or(Mat4::IDENTITY, |p| fix[p]);
            kp.inverse() * c * rel * ci * fix[i]
        };

        let mut g = GlbBuilder::default();
        let mut nodes: Vec<Value> = Vec::new();
        let mut cameras: Vec<Value> = Vec::new();
        let mut lights: Vec<Value> = Vec::new();
        let mut skins = Vec::new();
        let mut joints = HashMap::new();
        let mut legacy_joints: HashMap<ObjId, Vec<usize>> = HashMap::new();
        let aspect = scene.render_format().aspect();
        let initial = scene.sample_animation(if opts.animation { opts.frame_start as f32 } else { frame });
        for (i, o) in objs.iter().enumerate() {
            let (s, r, t) = local(&initial, i).to_scale_rotation_translation();
            let mut n = json!({"name": o.name, "translation": t.to_array(), "rotation": r.normalize().to_array(), "scale": s.to_array()});
            n["extras"]["atlasNodeId"] = json!(o.exchange_node.unwrap_or(o.id));
            match &o.kind {
                ObjKind::Mesh(_) | ObjKind::Curve(_) | ObjKind::Text(_) => {
                    let live = o.skin.is_some() || !o.shape_keys.is_empty();
                    let mesh = if opts.apply_modifiers && !live { o.evaluated_mesh_q(frame, crate::modifiers::SubdivQuality::RENDER) } else { o.mesh().cloned().or_else(|| o.generated_mesh()) };
                    let mi = mesh.and_then(|m| {
                        if m.has_face_materials() && !o.extra_materials.is_empty() {
                            let nslots = o.material_slot_count();
                            let raw: Vec<_> = (0..nslots)
                                .map(|s| {
                                    let mat = o.material_at(s as u16);
                                    [tex(&mat.base_tex), tex(&mat.normal_tex), tex(&mat.emit_tex)]
                                })
                                .collect();
                            let entries: Vec<(&crate::scene::Material, [Option<ExportTex>; 3])> = (0..nslots)
                                .map(|s| {
                                    let mat = o.material_at(s as u16);
                                    let r = &raw[s];
                                    let et = |k: usize| r[k].as_ref().map(|(b, mime)| ExportTex { bytes: b, mime });
                                    (mat, [et(0), et(1), et(2)])
                                })
                                .collect();
                            g.add_mesh_multi(&o.name, &m, &entries)
                        } else {
                            let slots = [&o.material.base_tex, &o.material.normal_tex, &o.material.emit_tex];
                            let raw: Vec<Option<(Vec<u8>, String)>> = slots.iter().map(|s| tex(s)).collect();
                            let et = |k: usize| raw[k].as_ref().map(|(b, m)| ExportTex { bytes: b, mime: m });
                            g.add_mesh(&o.name, &m, &o.material, [et(0), et(1), et(2)])
                        }
                    });
                    if let Some(mi) = mi {
                        n["mesh"] = json!(mi);
                        if !o.shape_keys.is_empty() {
                            let prim_count = g.mesh_prim_vertices[mi].len();
                            for pi in 0..prim_count {
                                let pverts = g.mesh_prim_vertices[mi][pi].clone();
                                let mut targets = Vec::with_capacity(o.shape_keys.keys.len());
                                let mut data = Vec::with_capacity(pverts.len() * 3);
                                for key in &o.shape_keys.keys {
                                    data.clear();
                                    for &v in &pverts {
                                        let d = crate::io::z_up_to_y_up(key.delta.get(v).copied().unwrap_or(Vec3::ZERO));
                                        data.extend_from_slice(&d.to_array());
                                    }
                                    targets.push(json!({"POSITION": g.push_floats(&data, "VEC3", Some(34962))}));
                                }
                                g.meshes[mi]["primitives"][pi]["targets"] = json!(targets);
                            }
                            g.meshes[mi]["extras"]["targetNames"] = json!(o.shape_keys.keys.iter().map(|k| &k.name).collect::<Vec<_>>());
                            let weights: Vec<f32> = initial.get(o.id).unwrap().shape_keys.keys.iter().map(|k| k.value).collect();
                            g.meshes[mi]["weights"] = json!(weights);
                            n["weights"] = json!(weights);
                        }
                        if live && opts.apply_modifiers && (!o.modifiers.is_empty() || o.reduction > 0.) {
                            n["extras"]["atlasWarning"] = json!("Modifiers omitted to preserve skin/morph vertex correspondence");
                        }
                    }
                }
                ObjKind::Camera(cam) => {
                    let h = cam.fov_deg.to_radians().clamp(0.01, 3.1);
                    // Our angle is horizontal for landscape renders (Blender's
                    // "auto" sensor fit); glTF wants the vertical one.
                    let yfov = if aspect >= 1.0 { 2.0 * ((h * 0.5).tan() / aspect).atan() } else { h };
                    let znear = cam.near.max(1e-4);
                    cameras.push(json!({"name": o.name, "type": "perspective", "perspective": {
                    "yfov": yfov, "znear": znear, "zfar": cam.far.max(znear * 1.001), "aspectRatio": aspect}}));
                    n["camera"] = json!(cameras.len() - 1);
                }
                ObjKind::Light(l) => {
                    let mut lj = json!({"name": o.name, "color": l.color});
                    match l.kind {
                        LightKind::Sun => {
                            lj["type"] = json!("directional");
                            lj["intensity"] = json!(l.power.max(0.0));
                        }
                        LightKind::Point => {
                            lj["type"] = json!("point");
                            lj["intensity"] = json!(l.power.max(0.0) * W_TO_CD);
                        }
                        LightKind::Spot => {
                            lj["type"] = json!("spot");
                            lj["intensity"] = json!(l.power.max(0.0) * W_TO_CD);
                            let outer = (l.spot_angle.to_radians() * 0.5).clamp(0.001, PI * 0.5);
                            lj["spot"] = json!({"innerConeAngle": 0.0, "outerConeAngle": outer});
                        }
                    }
                    lights.push(lj);
                    n["extensions"] = json!({"KHR_lights_punctual": {"light": lights.len() - 1}});
                }
                ObjKind::Empty | ObjKind::Emitter(_) | ObjKind::Armature(_) | ObjKind::CollectionInstance(_) | ObjKind::Lattice(_) | ObjKind::Meta(_) | ObjKind::Pencil(_) => {}
            }
            nodes.push(n);
        }
        for (i, p) in parent.iter().enumerate() {
            if let Some(p) = *p {
                let ch = nodes[p].as_object_mut().unwrap().entry("children").or_insert_with(|| json!([]));
                ch.as_array_mut().unwrap().push(json!(i));
            }
        }

        // Joint identity never depends on names or scene selection order.
        for (i, o) in objs.iter().enumerate() {
            let Some(arm) = o.armature() else { continue };
            let globals = initial.get(o.id).unwrap().armature().unwrap().solved_globals();
            for (bi, bone) in arm.bones.iter().enumerate() {
                let ni = nodes.len();
                joints.insert((o.id, bi), ni);
                let rest = bone.parent.map_or(globals[bi], |p| globals[p].inverse() * globals[bi]);
                let (s, r, t) = (c * rest * ci).to_scale_rotation_translation();
                nodes.push(json!({"name": bone.name, "translation": t.to_array(), "rotation": r.normalize().to_array(), "scale": s.to_array()}));
            }
            for (bi, bone) in arm.bones.iter().enumerate() {
                let parent = bone.parent.map_or(i, |p| joints[&(o.id, p)]);
                let child = joints[&(o.id, bi)];
                let ch = nodes[parent].as_object_mut().unwrap().entry("children").or_insert_with(|| json!([]));
                ch.as_array_mut().unwrap().push(json!(child));
            }
        }
        for (i, o) in objs.iter().enumerate() {
            let Some(skin) = &o.skin else { continue };
            let Some(arm) = scene.get(skin.armature).and_then(Object::armature) else { continue };
            let Some(mi) = nodes[i]["mesh"].as_u64().map(|m| m as usize) else { continue };
            if arm.bones.is_empty() { continue; }
            let mesh_world = scene.world_matrix(o.id);
            let arm_world = scene.world_matrix(skin.armature);
            let bone_weights: Vec<Option<&[f32]>> = arm.bones.iter().map(|b| skin.weights.get(&b.name).map(Vec::as_slice)).collect();
            let prim_count = g.mesh_prim_vertices[mi].len();
            let mut has_unweighted = false;
            struct PrimInfl {
                vcount: usize,
                starts: Vec<usize>,
                data: Vec<(u16, f32)>,
                max_infl: usize,
            }
            let mut prim_infls = Vec::with_capacity(prim_count);
            for pverts in &g.mesh_prim_vertices[mi] {
                let vcount = pverts.len();
                let mut starts = Vec::with_capacity(vcount + 1);
                let mut data: Vec<(u16, f32)> = Vec::with_capacity(vcount * 4);
                starts.push(0);
                let mut max_infl = 0usize;
                for &v in pverts {
                    let start = data.len();
                    let mut sum = 0.0f32;
                    for (b, bw) in bone_weights.iter().enumerate() {
                        if let Some(w) = bw.and_then(|s| s.get(v)).copied() {
                            if w.is_finite() && w > 0.0 {
                                data.push((b as u16, w));
                                sum += w;
                            }
                        }
                    }
                    if sum > 0.0 {
                        let inv = 1.0 / sum;
                        for x in &mut data[start..] {
                            x.1 *= inv;
                        }
                    } else {
                        has_unweighted = true;
                        data.push((arm.bones.len() as u16, 1.0));
                    }
                    max_infl = max_infl.max(data.len() - start);
                    starts.push(data.len());
                }
                prim_infls.push(PrimInfl { vcount, starts, data, max_infl });
            }
            let rest_globals: Vec<Mat4> = (0..arm.bones.len()).map(|b| arm.rest_global(b)).collect();
            let mut binds: Vec<f32> = Vec::with_capacity((arm.bones.len() + usize::from(has_unweighted)) * 16);
            for (b, &rg) in rest_globals.iter().enumerate() {
                let bind = skin.inverse_bind.get(b).copied().unwrap_or_else(|| (arm_world * rg).inverse() * mesh_world);
                binds.extend_from_slice(&(c * bind * ci).to_cols_array());
            }
            if has_unweighted { binds.extend_from_slice(&Mat4::IDENTITY.to_cols_array()); }
            let inverse = g.push_floats_opts(&binds, "MAT4", None, false);
            let mut joint_nodes: Vec<usize> = if skin.inverse_bind.is_empty() {
                // Legacy skins recompute mesh-to-arm space at each frame. Give each
                // binding its own joints so that behavior survives a fixed GLB bind.
                let bind_to_arm = arm_world.inverse() * mesh_world;
                let bind_to_arm_inv = bind_to_arm.inverse();
                let sampled_arm = initial.get(skin.armature).unwrap().armature().unwrap();
                let poses = sampled_arm.solved_globals();
                let relative = initial.world_matrix(skin.armature).inverse() * initial.world_matrix(o.id);
                let rel_bind = relative * bind_to_arm_inv;
                let globals: Vec<Mat4> = poses.iter().enumerate().map(|(b, pose)| *pose * rest_globals[b].inverse() * rel_bind * rest_globals[b]).collect();
                let indices: Vec<usize> = (0..arm.bones.len()).map(|b| nodes.len() + b).collect();
                for (b, bone) in arm.bones.iter().enumerate() {
                    let local = bone.parent.map_or(globals[b], |p| globals[p].inverse() * globals[b]);
                    let (scale, rotation, translation) = (c * local * ci).to_scale_rotation_translation();
                    nodes.push(json!({"name": format!("{} / {}", o.name, bone.name), "translation": translation.to_array(), "rotation": rotation.normalize().to_array(), "scale": scale.to_array()}));
                }
                for (b, bone) in arm.bones.iter().enumerate() {
                    let parent = bone.parent.map_or(index[&skin.armature], |p| indices[p]);
                    let children = nodes[parent].as_object_mut().unwrap().entry("children").or_insert_with(|| json!([]));
                    children.as_array_mut().unwrap().push(json!(indices[b]));
                }
                legacy_joints.insert(o.id, indices.clone());
                indices
            } else { (0..arm.bones.len()).map(|b| joints[&(skin.armature, b)]).collect() };
            if has_unweighted { joint_nodes.push(i); }
            skins.push(json!({"joints": joint_nodes, "inverseBindMatrices": inverse}));
            nodes[i]["skin"] = json!(skins.len() - 1);
            for (pi, infl) in prim_infls.iter().enumerate() {
                let sets = infl.max_infl.div_ceil(4).max(1);
                let mut ws: Vec<f32> = Vec::with_capacity(infl.vcount * 4);
                for set in 0..sets {
                    let base_k = set * 4;
                    let view = g.push_view_with(infl.vcount * 8, Some(34962), |bin| {
                        for vi in 0..infl.vcount {
                            let row = &infl.data[infl.starts[vi]..infl.starts[vi + 1]];
                            for k in 0..4 {
                                let j = row.get(base_k + k).map_or(0u16, |x| x.0);
                                bin.extend_from_slice(&j.to_le_bytes());
                            }
                        }
                    });
                    g.accessors.push(json!({"bufferView": view, "componentType": 5123, "type": "VEC4", "count": infl.vcount}));
                    let ja = g.accessors.len() - 1;
                    ws.clear();
                    for vi in 0..infl.vcount {
                        let row = &infl.data[infl.starts[vi]..infl.starts[vi + 1]];
                        for k in 0..4 {
                            ws.push(row.get(base_k + k).map_or(0.0, |x| x.1));
                        }
                    }
                    let wa = g.push_floats_opts(&ws, "VEC4", Some(34962), false);
                    g.meshes[mi]["primitives"][pi]["attributes"][format!("JOINTS_{set}")] = json!(ja);
                    g.meshes[mi]["primitives"][pi]["attributes"][format!("WEIGHTS_{set}")] = json!(wa);
                }
            }
        }

        // Animation: one sample per frame, LINEAR, only for channels that move.
        let mut animations = Vec::new();
        let (fs, fe) = (opts.frame_start as i64, (opts.frame_end as i64).min(opts.frame_start as i64 + MAX_FRAMES));
        if opts.animation && fe > fs {
        let mut takes = vec![("Scene".to_string(), scene.clone())];
        let mut clip_names = BTreeSet::new();
        for action in &scene.actions {
            if let (Some(_), Some(name)) = (action.target, &action.clip) { clip_names.insert(name.clone()); }
        }
        for name in clip_names {
            let mut take = scene.clone();
            for object in &mut take.objects { object.action = Default::default(); object.strips.clear(); }
            for action in &scene.actions {
                if action.clip.as_ref() == Some(&name) {
                    if let Some(object) = action.target.and_then(|id| take.get_mut(id)) { object.action = action.animation.clone(); }
                }
            }
            takes.push((name, take));
        }
        for (clip_name, take) in takes {
        let mut samplers: Vec<Value> = Vec::new();
        let mut channels: Vec<Value> = Vec::new();
            let fps = scene.fps.max(1) as f32;
            let frames: Vec<f32> = (fs..=fe).map(|f| f as f32).collect();
            let times: Vec<f32> = frames.iter().map(|f| (f - fs as f32) / fps).collect();
            let mut time_acc = None;
            let mut joint_samples: HashMap<usize, Vec<Mat4>> = joints.values().chain(legacy_joints.values().flatten()).map(|&ni| (ni, Vec::with_capacity(frames.len()))).collect();
            let mut morph_samples = vec![Vec::new(); objs.len()];
            let mut samples = vec![Vec::with_capacity(frames.len()); objs.len()];
            for &f in &frames {
                let sample = take.sample_animation(f);
                for (&mesh, indices) in &legacy_joints {
                    let skin = scene.get(mesh).unwrap().skin.as_ref().unwrap();
                    let arm = scene.get(skin.armature).unwrap().armature().unwrap();
                    let poses = sample.get(skin.armature).unwrap().armature().unwrap().solved_globals();
                    let bind_relative = scene.world_matrix(skin.armature).inverse() * scene.world_matrix(mesh);
                    let relative = sample.world_matrix(skin.armature).inverse() * sample.world_matrix(mesh);
                    let globals: Vec<Mat4> = poses.iter().enumerate().map(|(b, pose)| *pose * arm.rest_global(b).inverse() * relative * bind_relative.inverse() * arm.rest_global(b)).collect();
                    for (b, bone) in arm.bones.iter().enumerate() {
                        let local = bone.parent.map_or(globals[b], |p| globals[p].inverse() * globals[b]);
                        joint_samples.get_mut(&indices[b]).unwrap().push(c * local * ci);
                    }
                }
                for (i, values) in samples.iter_mut().enumerate() {
                    values.push(local(&sample, i));
                    let object = sample.get(objs[i].id).unwrap();
                    morph_samples[i].extend(object.shape_keys.keys.iter().map(|k| k.value));
                    if let Some(arm) = object.armature() {
                        let globals = arm.solved_globals();
                        for (bi, bone) in arm.bones.iter().enumerate() {
                            let m = bone.parent.map_or(globals[bi], |p| globals[p].inverse() * globals[bi]);
                            joint_samples.get_mut(&joints[&(object.id, bi)]).unwrap().push(c * m * ci);
                        }
                    }
                }
            }
            for (i, values) in morph_samples.iter().enumerate() {
                let n = objs[i].shape_keys.keys.len();
                if n == 0 || (clip_name == "Scene" && !values.chunks(n).any(|w| w != &values[..n])) { continue; }
                let input = *time_acc.get_or_insert_with(|| g.push_floats(&times, "SCALAR", None));
                let output = g.push_floats_opts(values, "SCALAR", None, false);
                samplers.push(json!({"input": input, "output": output, "interpolation": "LINEAR"}));
                channels.push(json!({"sampler": samplers.len()-1, "target": {"node": i, "path": "weights"}}));
            }
            let mut transforms: Vec<(usize, &Vec<Mat4>)> = samples.iter().enumerate().collect();
            let mut joint_order: Vec<_> = joint_samples.iter().collect();
            joint_order.sort_by_key(|(ni, _)| **ni);
            transforms.extend(joint_order.into_iter().map(|(&ni, values)| (ni, values)));
            for (i, values) in transforms {
                let mut ts = Vec::with_capacity(frames.len());
                let mut rs: Vec<Quat> = Vec::with_capacity(frames.len());
                let mut ss = Vec::with_capacity(frames.len());
                for matrix in values {
                    let (s, r, t) = matrix.to_scale_rotation_translation();
                    let mut r = r.normalize();
                    if rs.last().is_some_and(|p: &Quat| p.dot(r) < 0.0) {
                        r = -r;
                    }
                    ts.push(t);
                    rs.push(r);
                    ss.push(s);
                }
                let varies3 = |v: &[Vec3]| v.iter().any(|x| x.distance_squared(v[0]) > 1e-12);
                let tracks: [(Channel, Vec<f32>, &str, bool); 3] = [
                    (Channel::Translation, ts.iter().flat_map(|v| v.to_array()).collect(), "VEC3", varies3(&ts)),
                    (Channel::Rotation, rs.iter().flat_map(|q| q.to_array()).collect(), "VEC4", rs.iter().any(|q| (*q - rs[0]).length_squared() > 1e-12)),
                    (Channel::Scale, ss.iter().flat_map(|v| v.to_array()).collect(), "VEC3", varies3(&ss)),
                ];
                for (ch, data, ty, varies) in tracks {
                    if !varies && clip_name == "Scene" {
                        continue;
                    }
                    let input = *time_acc.get_or_insert_with(|| g.push_floats(&times, "SCALAR", None));
                    let output = g.push_floats_opts(&data, ty, None, false);
                    samplers.push(json!({"input": input, "output": output, "interpolation": "LINEAR"}));
                    channels.push(json!({"sampler": samplers.len() - 1, "target": {"node": i, "path": ch.path()}}));
                }
            }

        if !channels.is_empty() { animations.push(json!({"name": clip_name, "samplers": samplers, "channels": channels})); }
        }
        }

        let roots: Vec<usize> = (0..objs.len()).filter(|&i| parent[i].is_none()).collect();
        let mut doc = json!({"scene": 0, "scenes": [{"nodes": roots}], "nodes": nodes, "cameras": cameras});
        if !skins.is_empty() { doc["skins"] = json!(skins); }
        if !animations.is_empty() { doc["animations"] = json!(animations); }
        if !lights.is_empty() {
            doc["extensionsUsed"] = json!(["KHR_lights_punctual"]);
            doc["extensions"] = json!({"KHR_lights_punctual": {"lights": lights}});
        }
        g.finish(doc)
    }

    // ---------------------------------------------------------------- import

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Sampling {
        Step,
        Linear,
        Cubic,
    }

    /// One animation channel read from the file.
    struct Track {
        node: usize,
        ch: Channel,
        sampling: Sampling,
        times: Vec<f32>,
        /// `n` floats per key (×3 for CUBICSPLINE: in-tangent, value, out-tangent).
        values: Vec<f32>,
    }

    impl Track {
        fn n(&self) -> usize {
            match self.ch { Channel::Rotation => 4, Channel::Weights(n) => n, _ => 3 }
        }

        /// Value number `k` (the middle one for cubic splines).
        fn key(&self, k: usize) -> &[f32] {
            let n = self.n();
            let o = if self.sampling == Sampling::Cubic { k * 3 * n + n } else { k * n };
            &self.values[o..o + n]
        }

        fn eval_trs(&self, t: f32) -> [f32; 4] {
            let n = self.n();
            let last = self.times.len() - 1;
            let mut out = [0.0f32; 4];
            if t <= self.times[0] || last == 0 {
                out[..n].copy_from_slice(self.key(0));
                return out;
            }
            if t >= self.times[last] {
                out[..n].copy_from_slice(self.key(last));
                return out;
            }
            let i = self.times.partition_point(|&x| x <= t).saturating_sub(1).min(last - 1);
            let dt = (self.times[i + 1] - self.times[i]).max(1e-9);
            let u = ((t - self.times[i]) / dt).clamp(0.0, 1.0);
            let (a, b) = (self.key(i), self.key(i + 1));
            match self.sampling {
                Sampling::Step => out[..n].copy_from_slice(a),
                Sampling::Linear if self.ch == Channel::Rotation => {
                    let qa = Quat::from_slice(a).normalize();
                    let qb = Quat::from_slice(b).normalize();
                    return qa.slerp(qb, u).to_array();
                }
                Sampling::Linear => {
                    for k in 0..n {
                        out[k] = a[k] + (b[k] - a[k]) * u;
                    }
                }
                Sampling::Cubic => {
                    let out_a = &self.values[i * 3 * n + 2 * n..i * 3 * n + 3 * n];
                    let in_b = &self.values[(i + 1) * 3 * n..(i + 1) * 3 * n + n];
                    let (u2, u3) = (u * u, u * u * u);
                    let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
                    let h10 = (u3 - 2.0 * u2 + u) * dt;
                    let h01 = -2.0 * u3 + 3.0 * u2;
                    let h11 = (u3 - u2) * dt;
                    for k in 0..n {
                        out[k] = h00 * a[k] + h10 * out_a[k] + h01 * b[k] + h11 * in_b[k];
                    }
                }
            }
            if self.ch == Channel::Rotation {
                out = Quat::from_array(out).normalize().to_array();
            }
            out
        }

        fn eval_into(&self, t: f32, out: &mut Vec<f32>) {
            let n = self.n();
            out.clear();
            let last = self.times.len() - 1;
            if t <= self.times[0] || last == 0 {
                out.extend_from_slice(self.key(0));
                return;
            }
            if t >= self.times[last] {
                out.extend_from_slice(self.key(last));
                return;
            }
            let i = self.times.partition_point(|&x| x <= t).saturating_sub(1).min(last - 1);
            let dt = (self.times[i + 1] - self.times[i]).max(1e-9);
            let u = ((t - self.times[i]) / dt).clamp(0.0, 1.0);
            let (a, b) = (self.key(i), self.key(i + 1));
            match self.sampling {
                Sampling::Step => out.extend_from_slice(a),
                Sampling::Linear if self.ch == Channel::Rotation => {
                    let qa = Quat::from_slice(a).normalize();
                    let qb = Quat::from_slice(b).normalize();
                    out.extend_from_slice(&qa.slerp(qb, u).to_array());
                    return;
                }
                Sampling::Linear => {
                    out.extend((0..n).map(|k| a[k] + (b[k] - a[k]) * u));
                }
                Sampling::Cubic => {
                    let out_a = &self.values[i * 3 * n + 2 * n..i * 3 * n + 3 * n];
                    let in_b = &self.values[(i + 1) * 3 * n..(i + 1) * 3 * n + n];
                    let (u2, u3) = (u * u, u * u * u);
                    let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
                    let h10 = (u3 - 2.0 * u2 + u) * dt;
                    let h01 = -2.0 * u3 + 3.0 * u2;
                    let h11 = (u3 - u2) * dt;
                    out.extend((0..n).map(|k| h00 * a[k] + h10 * out_a[k] + h01 * b[k] + h11 * in_b[k]));
                }
            }
            if self.ch == Channel::Rotation {
                let q = Quat::from_slice(out).normalize();
                out.clear();
                out.extend_from_slice(&q.to_array());
            }
        }
    }

    #[inline]
    fn decompose_continuous(m: Mat4, prev_rot: &mut Vec3) -> (Vec3, Vec3, Vec3) {
        let (s, r, t) = m.to_scale_rotation_translation();
        let (z, y, x) = r.to_euler(glam::EulerRot::ZYX);
        let mut rot = Vec3::new(x, y, z) * (180.0 / PI);
        for i in 0..3 {
            while rot[i] - (*prev_rot)[i] > 180.0 {
                rot[i] -= 360.0;
            }
            while (*prev_rot)[i] - rot[i] > 180.0 {
                rot[i] += 360.0;
            }
        }
        *prev_rot = rot;
        (t, rot, s)
    }

    /// Accessor values with `normalized` integers mapped to 0–1 / -1–1.
    fn read_values<B: AsRef<[u8]>>(doc: &Value, buffers: &[B], i: usize) -> Result<Vec<f32>, String> {
        let mut v = gltf::read_accessor(doc, buffers, i)?;
        let a = &doc["accessors"][i];
        if a["normalized"].as_bool() == Some(true) {
            let (div, min): (f32, f32) = match a["componentType"].as_u64() {
                Some(5120) => (127.0, -1.0),
                Some(5121) => (255.0, 0.0),
                Some(5122) => (32767.0, -1.0),
                Some(5123) => (65535.0, 0.0),
                _ => (1.0, f32::MIN),
            };
            v.iter_mut().for_each(|x| *x = (*x / div).max(min));
        }
        Ok(v)
    }

    /// Channels of the first animation (glTF files may hold several clips;
    /// the timeline has room for one).
    fn read_tracks<B: AsRef<[u8]>>(doc: &Value, buffers: &[B]) -> Vec<Track> {
        let anim = &doc["animations"][0];
        let mut out = Vec::new();
        for ch in anim["channels"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            let (Some(node), Some(path), Some(si)) = (ch["target"]["node"].as_u64(), ch["target"]["path"].as_str(), ch["sampler"].as_u64()) else {
                continue;
            };
            let ch = match path {
                "translation" => Channel::Translation,
                "rotation" => Channel::Rotation,
                "scale" => Channel::Scale,
                "weights" => {
                    let mi = doc["nodes"][node as usize]["mesh"].as_u64().unwrap_or(0) as usize;
                    let n = doc["meshes"][mi]["primitives"][0]["targets"].as_array().map_or(0, Vec::len);
                    if n == 0 { continue; }
                    Channel::Weights(n)
                }
                _ => continue,
            };
            let s = &anim["samplers"][si as usize];
            let sampling = match s["interpolation"].as_str() {
                Some("STEP") => Sampling::Step,
                Some("CUBICSPLINE") => Sampling::Cubic,
                _ => Sampling::Linear,
            };
            let (Some(ia), Some(oa)) = (s["input"].as_u64(), s["output"].as_u64()) else { continue };
            let (Ok(times), Ok(values)) = (read_values(doc, buffers, ia as usize), read_values(doc, buffers, oa as usize)) else {
                continue;
            };
            let t = Track { node: node as usize, ch, sampling, times, values };
            let per_key = t.n() * if sampling == Sampling::Cubic { 3 } else { 1 };
            if t.times.is_empty() || t.values.len() < t.times.len() * per_key || t.times.windows(2).any(|w| w[1] < w[0]) {
                continue;
            }
            out.push(t);
        }
        out
    }

    /// Scene frames to sample a node's tracks at: every key (rounded to the
    /// scene's frames) plus every frame where keys alone would mislead (cubic
    /// splines, and wide rotations that a linear Euler curve would bend).
    fn sample_frames(tracks: &[&Track], tm: AnimTiming) -> Vec<i64> {
        let to_frame = |t: f32| (tm.frame_start + t * tm.fps).round() as i64;
        let mut set = BTreeSet::new();
        for tr in tracks {
            for (k, &t) in tr.times.iter().enumerate() {
                set.insert(to_frame(t));
                let Some(&t1) = tr.times.get(k + 1) else { continue };
                let dense = matches!((tr.sampling, tr.ch), (Sampling::Cubic, _) | (Sampling::Linear, Channel::Rotation));
                if dense {
                    let (f0, f1) = (to_frame(t), to_frame(t1));
                    set.extend((f0 + 1..f1).take(MAX_FRAMES as usize));
                }
            }
            if set.len() as i64 > MAX_FRAMES {
                break;
            }
        }
        set.into_iter().take(MAX_FRAMES as usize).collect()
    }

    /// Drop keys a straight line between their kept neighbours already gives.
    fn simplify(c: &mut FCurve, eps: f32) {
        let ks = &c.keys;
        if ks.len() < 3 || ks.iter().any(|k| k.interp != Interp::Linear) {
            return;
        }
        let mut keep = vec![false; ks.len()];
        keep[0] = true;
        keep[ks.len() - 1] = true;
        let mut ranges = vec![(0, ks.len() - 1)];
        while let Some((a, b)) = ranges.pop() {
            let mut worst = eps;
            let mut split = None;
            for i in a + 1..b {
                let u = (ks[i].frame - ks[a].frame) / (ks[b].frame - ks[a].frame).max(1e-6);
                let error = (ks[a].value + (ks[b].value - ks[a].value) * u - ks[i].value).abs();
                if error > worst {
                    worst = error;
                    split = Some(i);
                }
            }
            if let Some(i) = split {
                keep[i] = true;
                ranges.extend([(a, i), (i, b)]);
            }
        }
        c.keys = ks.iter().zip(keep).filter_map(|(key, keep)| keep.then_some(*key)).collect();
    }

    /// Read a `.gltf` / `.glb` as a node tree: meshes, cameras, lights and the
    /// empties animation needs, with the first animation as F-curves. Parents
    /// always come before their children. Static empties are folded into their
    /// children (as the flat importer did), so plain models stay plain.
    pub fn read_nodes(bytes: &[u8], dir: Option<&Path>, tm: AnimTiming) -> Result<Vec<ImportNode>, String> {
        let (doc, buffers) = gltf::load(bytes, dir)?;
        let tracks = read_tracks(&doc, &buffers);
        Ok(read_node_document_with_tracks(&doc, &buffers, dir, tm, false, &tracks, true)?.0)
    }

    fn read_node_document_with_tracks<B: AsRef<[u8]>>(
        doc: &Value,
        buffers: &[B],
        dir: Option<&Path>,
        tm: AnimTiming,
        keep: bool,
        tracks: &[Track],
        load_payload: bool,
    ) -> Result<(Vec<ImportNode>, Vec<usize>), String> {
        let yz = y_to_z_matrix();
        let zy = yz.inverse();
        let mut tracks_by_node: HashMap<usize, Vec<&Track>> = HashMap::new();
        for t in tracks {
            tracks_by_node.entry(t.node).or_default().push(t);
        }
        let fix_of = |node: &Value| -> Mat4 {
            if node["camera"].is_u64() || node["extensions"]["KHR_lights_punctual"]["light"].is_u64() {
                to_y()
            } else {
                Mat4::IDENTITY
            }
        };
        let lights = &doc["extensions"]["KHR_lights_punctual"]["lights"];

        // Depth-first so parents come first. (Raw node, parent raw node.)
        let mut order: Vec<(usize, Option<usize>)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut stack: Vec<(usize, Option<usize>, u32)> = gltf::scene_roots(doc).into_iter().rev().map(|n| (n, None, 0)).collect();
        while let Some((ni, p, depth)) = stack.pop() {
            if depth > 64 || !seen.insert(ni) || doc["nodes"][ni].is_null() {
                continue;
            }
            order.push((ni, p));
            let kids = doc["nodes"][ni]["children"].as_array().map(|a| a.as_slice()).unwrap_or(&[]);
            for ch in kids.iter().rev().filter_map(|c| c.as_u64()) {
                stack.push((ch as usize, Some(ni), depth + 1));
            }
        }

        // What a node hands its children: (output parent, folded matrix).
        let mut give: HashMap<usize, (Option<usize>, Mat4)> = HashMap::with_capacity(order.len());
        let mut out: Vec<ImportNode> = Vec::with_capacity(order.len());
        let mut raw_ids = Vec::with_capacity(order.len());
        let mut weight_buf: Vec<f32> = Vec::new();
        for (ni, p) in order {
            let node = &doc["nodes"][ni];
            let (out_parent, fold) = p.and_then(|p| give.get(&p).copied()).unwrap_or((None, Mat4::IDENTITY));
            let kp = p.map_or(Mat4::IDENTITY, |p| fix_of(&doc["nodes"][p]));
            let ks = fix_of(node);
            let ks_inv = ks.inverse();
            let to_local = |m: Mat4| fold * yz * kp * m * ks_inv * zy;
            let rest = gltf::node_matrix(node);
            let my_tracks: &[&Track] = tracks_by_node.get(&ni).map_or(&[], Vec::as_slice);

            let kind = if load_payload {
                if let Some(nm) = gltf::read_node_mesh(doc, buffers, dir, node)? {
                    ImportKind::Mesh {
                        mesh: nm.mesh,
                        color: nm.color,
                        material: nm.material,
                        extra_materials: nm.extra_materials,
                    }
                } else if let Some(ci) = node["camera"].as_u64() {
                    ImportKind::Camera(read_camera(&doc["cameras"][ci as usize]))
                } else if let Some(li) = node["extensions"]["KHR_lights_punctual"]["light"].as_u64() {
                    ImportKind::Light(read_light(&lights[li as usize]))
                } else {
                    ImportKind::Empty
                }
            } else {
                ImportKind::Empty
            };
            if !keep && matches!(kind, ImportKind::Empty) && my_tracks.is_empty() {
                give.insert(ni, (out_parent, to_local(rest)));
                continue;
            }
            let name = if load_payload {
                let n = node["name"].as_str().unwrap_or("");
                if n.is_empty() {
                    match &kind {
                        ImportKind::Mesh { .. } => doc["meshes"][node["mesh"].as_u64().unwrap_or(0) as usize]["name"].as_str().unwrap_or("Mesh"),
                        ImportKind::Camera(_) => "Camera",
                        ImportKind::Light(_) => "Light",
                        ImportKind::Empty => "Empty",
                    }
                    .to_string()
                } else {
                    n.to_string()
                }
            } else {
                String::new()
            };
            let mut imp = ImportNode { name, kind, parent: out_parent, matrix: to_local(rest), action: Default::default() };

            if !my_tracks.is_empty() {
                let (rs, rr, rt) = rest.to_scale_rotation_translation();
                let mut prev_rot = Vec3::ZERO;
                decompose_continuous(imp.matrix, &mut prev_rot);
                let frames = sample_frames(my_tracks, tm);
                let mut rows: Vec<(f32, [f32; 9])> = Vec::with_capacity(frames.len());
                for &f in &frames {
                    let t = (f as f32 - tm.frame_start) / tm.fps;
                    let (mut s, mut r, mut tr) = (rs, rr, rt);
                    for track in my_tracks {
                        match track.ch {
                            Channel::Translation => {
                                let v = track.eval_trs(t);
                                tr = Vec3::new(v[0], v[1], v[2]);
                            }
                            Channel::Rotation => {
                                let v = track.eval_trs(t);
                                r = Quat::from_array(v).normalize();
                            }
                            Channel::Scale => {
                                let v = track.eval_trs(t);
                                s = Vec3::new(v[0], v[1], v[2]);
                            }
                            Channel::Weights(_) => {}
                        }
                    }
                    let (l, ro, sc) = decompose_continuous(to_local(Mat4::from_scale_rotation_translation(s, r, tr)), &mut prev_rot);
                    rows.push((f as f32, [l.x, l.y, l.z, ro.x, ro.y, ro.z, sc.x, sc.y, sc.z]));
                }
                let has = |ch: Channel| my_tracks.iter().any(|t| t.ch == ch);

                for (k, path) in crate::scene::KEY_LOC.iter().chain(&crate::scene::KEY_ROT).chain(&crate::scene::KEY_SCALE).enumerate() {
                    let group = [Channel::Translation, Channel::Rotation, Channel::Scale][k / 3];
                    let varies = rows.iter().any(|r| (r.1[k] - rows[0].1[k]).abs() > 1e-5);
                    if rows.is_empty() || !(has(group) || varies) {
                        continue;
                    }
                    let step = my_tracks.iter().filter(|t| t.ch == group).all(|t| t.sampling == Sampling::Step);
                    let interp = if step { Interp::Constant } else { Interp::Linear };
                    let mut c = FCurve::default();
                    c.keys.reserve(rows.len());
                    for (f, v) in &rows {
                        crate::io::push_key_ordered(&mut c, *f, v[k], interp);
                    }
                    simplify(&mut c, 1e-4);
                    imp.action.curves.insert(path.to_string(), c);
                }
            }
            for track in my_tracks.iter().filter(|t| matches!(t.ch, Channel::Weights(_))) {
                let interp = if track.sampling == Sampling::Step { Interp::Constant } else { Interp::Linear };
                let frames = sample_frames(&[track], tm);
                let wn = track.n();
                let shape_names: Vec<String> = (0..wn).map(|k| format!("shape.{k}")).collect();
                for f in frames {
                    track.eval_into((f as f32 - tm.frame_start) / tm.fps, &mut weight_buf);
                    for (k, &value) in weight_buf.iter().enumerate() {
                        if let Some(curve) = imp.action.curves.get_mut(&shape_names[k]) {
                            crate::io::push_key_ordered(curve, f as f32, value, interp);
                        } else {
                            let mut curve = FCurve::default();
                            crate::io::push_key_ordered(&mut curve, f as f32, value, interp);
                            imp.action.curves.insert(shape_names[k].clone(), curve);
                        }
                    }
                }
            }
            give.insert(ni, (Some(out.len()), Mat4::IDENTITY));
            raw_ids.push(ni);
            out.push(imp);
        }
        Ok((out, raw_ids))
    }

    /// Read hierarchy, deformation data and every named animation take.
    pub fn read_exchange(bytes: &[u8], dir: Option<&Path>, tm: AnimTiming) -> Result<crate::io::ExchangeScene, String> {
        use crate::io::{ExchangeClip, ExchangeScene};
        use crate::rig::{Armature, Bone, ShapeKey, Skin};
        if !tm.fps.is_finite() || tm.fps <= 0. || !tm.frame_start.is_finite() { return Err("invalid animation timing".into()); }
        let (doc, buffers) = gltf::load(bytes, dir)?;
        let all_nodes = doc["nodes"].as_array().ok_or("missing nodes")?;
        let mut parents = vec![None; all_nodes.len()];
        for (i, node) in all_nodes.iter().enumerate() {
            for child in node["children"].as_array().into_iter().flatten() {
                let child = child.as_u64().ok_or("invalid child node")? as usize;
                if child >= parents.len() || parents[child].replace(i).is_some() { return Err("invalid or multiply parented node".into()); }
            }
        }
        for i in 0..all_nodes.len() {
            let mut cur = Some(i);
            let mut depth = 0;
            while let Some(node) = cur {
                depth += 1;
                if depth > 64 { return Err("cyclic or excessively deep node hierarchy".into()); }
                cur = parents[node];
            }
        }
        let mut validated_clips: Vec<(String, Vec<Track>)> = Vec::new();
        for (ci, clip) in doc["animations"].as_array().into_iter().flatten().enumerate() {
            let mut clip_tracks = Vec::new();
            for channel in clip["channels"].as_array().into_iter().flatten() {
                let node = channel["target"]["node"].as_u64().ok_or("missing animation node")? as usize;
                if doc["nodes"].get(node).is_none() { return Err("animation node out of bounds".into()); }
                let sampler = channel["sampler"].as_u64().and_then(|i| clip["samplers"].get(i as usize)).ok_or("missing animation sampler")?;
                let input = sampler["input"].as_u64().ok_or("missing animation input")? as usize;
                let output = sampler["output"].as_u64().ok_or("missing animation output")? as usize;
                let times = read_values(&doc, &buffers, input)?;
                let values = read_values(&doc, &buffers, output)?;
                if times.is_empty() || times.windows(2).any(|w| w[0] >= w[1]) || times.len() > MAX_FRAMES as usize { return Err("invalid animation times or frame limit".into()); }
                let (ch, n) = match channel["target"]["path"].as_str() {
                    Some("translation") => (Channel::Translation, 3),
                    Some("scale") => (Channel::Scale, 3),
                    Some("rotation") => (Channel::Rotation, 4),
                    Some("weights") => {
                        let mesh = doc["nodes"][node]["mesh"].as_u64().ok_or("weights without mesh")? as usize;
                        let wn = doc["meshes"][mesh]["primitives"][0]["targets"].as_array().map_or(0, Vec::len);
                        (Channel::Weights(wn), wn)
                    }
                    _ => return Err("unsupported animation target".into()),
                };
                let (sampling, multiplier) = match sampler["interpolation"].as_str().unwrap_or("LINEAR") {
                    "CUBICSPLINE" => (Sampling::Cubic, 3),
                    "STEP" => (Sampling::Step, 1),
                    "LINEAR" => (Sampling::Linear, 1),
                    _ => return Err("unsupported interpolation".into()),
                };
                if n == 0 || values.len() != times.len() * n * multiplier { return Err("animation output count mismatch".into()); }
                if (times[times.len()-1] - times[0]) * tm.fps > MAX_FRAMES as f32 { return Err("animation duration exceeds frame limit".into()); }
                clip_tracks.push(Track { node, ch, sampling, times, values });
            }
            let clip_name = clip["name"].as_str().map(str::to_owned).unwrap_or_else(|| format!("Animation {ci}"));
            validated_clips.push((clip_name, clip_tracks));
        }
        let (nodes, node_ids) = read_node_document_with_tracks(&doc, &buffers, dir, tm, true, &[], true)?;
        let mut rest_scene = Scene::default();
        crate::io::add_to_scene(&mut rest_scene, nodes, Vec3::ZERO);
        let mut objects = rest_scene.objects.clone();
        let raw_index: HashMap<usize, usize> = node_ids.iter().enumerate().map(|(i, &n)| (n, i)).collect();
        let object_index: HashMap<ObjId, usize> = objects.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
        for (i, object) in objects.iter_mut().enumerate() {
            let atlas_id = doc["nodes"][node_ids[i]]["extras"]["atlasNodeId"].as_u64();
            object.exchange_node = Some(atlas_id.unwrap_or(node_ids[i] as u64));
            // Bare nodes of other programs' files (bones, groups) only hold the tree.
            object.import_helper = atlas_id.is_none() && matches!(object.kind, ObjKind::Empty);
            object.parent = object.parent.map(|p| object_index[&p] as ObjId);
            object.action = Default::default();
        }
        let yz = y_to_z_matrix();
        let zy = yz.inverse();
        struct RigMap {
            ai: usize,
            source: Vec<usize>,
            rest_inv: Vec<Mat4>,
            prefixes: Vec<String>,
        }
        let mut rig_maps: Vec<RigMap> = Vec::new();
        // One armature per skeleton, not per mesh: pieces of a character
        // (body, head, hands…) are separate meshes, often with a skin each
        // over the same joints. An armature per piece gave stacked copies of
        // the skeleton, and posing one moved only its piece («detached»).
        // Skins that share a joint node are grouped into one armature.
        let mut skin_sets: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for &raw in &node_ids {
            let node = &doc["nodes"][raw];
            if node["mesh"].as_u64().is_none() { continue; }
            let Some(si) = node["skin"].as_u64().map(|s| s as usize) else { continue };
            if skin_sets.contains_key(&si) { continue; }
            let skin_doc = doc["skins"].get(si).ok_or("missing skin")?;
            let mut set = BTreeSet::new();
            for joint in skin_doc["joints"].as_array().ok_or("missing joints")? {
                let raw_joint = joint.as_u64().ok_or("invalid joint")? as usize;
                // Include non-joint ancestors, so animation on intermediate nodes is retained.
                let mut cur = Some(*raw_index.get(&raw_joint).ok_or("joint outside imported hierarchy")?);
                for _ in 0..65 {
                    let Some(i) = cur else { break };
                    set.insert(i);
                    cur = objects[i].parent.map(|p| p as usize);
                }
            }
            skin_sets.insert(si, set);
        }
        let skin_ids: Vec<usize> = skin_sets.keys().copied().collect();
        let mut group_of: Vec<usize> = (0..skin_ids.len()).collect();
        fn root(g: &mut [usize], mut i: usize) -> usize {
            while g[i] != i { g[i] = g[g[i]]; i = g[i]; }
            i
        }
        let joints_of = |si: usize| -> Vec<usize> {
            doc["skins"][si]["joints"].as_array().into_iter().flatten().filter_map(|j| j.as_u64()).filter_map(|j| raw_index.get(&(j as usize)).copied()).collect()
        };
        let joint_lists: Vec<Vec<usize>> = skin_ids.iter().map(|&si| joints_of(si)).collect();
        // Some exporters (ATLAS's own included) write a copy of the joints
        // for every piece («Body / Hips», «Head / Hips»…). A copy with the
        // same bone names at the same places is the same skeleton: its
        // joints stand for the first one's.
        let tail = |i: usize| -> String {
            let n = &objects[i].name;
            n.rsplit(" / ").next().unwrap_or(n).to_string()
        };
        let rest_pos = |i: usize| rest_scene.world_matrix(rest_scene.objects[i].id).transform_point3(Vec3::ZERO);
        // A joint with the same name at the same place as a joint of an
        // earlier skin is a copy of it, even when the piece only copied part
        // of the skeleton (a hand with just its wrist and fingers): left as
        // its own armature, it stayed behind when the main hand was posed
        // and showed as a second hand or bone.
        let mut canon: HashMap<usize, usize> = HashMap::new();
        let mut seen: Vec<(String, Vec3, usize, usize)> = Vec::new();
        for (k, list) in joint_lists.iter().enumerate() {
            for &x in list {
                if canon.contains_key(&x) || seen.iter().any(|s| s.2 == x) { continue; }
                let (name, pos) = (tail(x), rest_pos(x));
                match seen.iter().find(|s| s.3 != k && s.0 == name && s.1.distance(pos) < 1e-3) {
                    Some(s) => { canon.insert(x, s.2); }
                    None => seen.push((name, pos, x, k)),
                }
            }
        }
        let canon_of = |i: usize| canon.get(&i).copied().unwrap_or(i);
        // A copied joint's own ancestors («Body / …» groups) stay out of the
        // skeleton: the piece uses the original joints and their parents.
        for (k, &si) in skin_ids.iter().enumerate() {
            if joint_lists[k].iter().any(|j| canon.contains_key(j)) {
                let mut set = BTreeSet::new();
                for &j in &joint_lists[k] {
                    let mut cur = Some(canon_of(j));
                    for _ in 0..65 {
                        let Some(i) = cur else { break };
                        set.insert(i);
                        cur = objects[i].parent.map(|p| canon_of(p as usize));
                    }
                }
                skin_sets.insert(si, set);
            }
        }
        let joint_sets: Vec<BTreeSet<usize>> = joint_lists.iter().map(|l| l.iter().map(|&j| canon_of(j)).collect()).collect();
        for a in 0..skin_ids.len() {
            for b in a + 1..skin_ids.len() {
                // The same joint node in both skins: one skeleton.
                if !joint_sets[a].is_disjoint(&joint_sets[b]) {
                    let (ra, rb) = (root(&mut group_of, a), root(&mut group_of, b));
                    group_of[rb] = ra;
                }
            }
        }
        // skin -> (group source, slots, armature index once created)
        let mut group_source: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for (k, &si) in skin_ids.iter().enumerate() {
            let r = root(&mut group_of, k);
            group_source.entry(r).or_default().extend(skin_sets[&si].iter().copied());
        }
        let skin_group: HashMap<usize, usize> = skin_ids.iter().enumerate().map(|(k, &si)| (si, root(&mut group_of, k))).collect();
        let mut group_rig: HashMap<usize, usize> = HashMap::new();
        for (oi, &raw) in node_ids.iter().enumerate() {
            let node = &doc["nodes"][raw];
            let Some(mi) = node["mesh"].as_u64() else { continue };
            let mesh_doc = &doc["meshes"][mi as usize];
            let primitives = mesh_doc["primitives"].as_array().ok_or("missing primitives")?;
            let n = primitives.first().and_then(|p| p["targets"].as_array()).map_or(0, Vec::len);
            let mut deltas = vec![Vec::new(); n];
            let mut rows = Vec::new();
            for primitive in primitives {
                if primitive["mode"].as_u64().unwrap_or(4) != 4 { continue; }
                let pa = primitive["attributes"]["POSITION"].as_u64().ok_or("missing positions")? as usize;
                let count = doc["accessors"].get(pa).and_then(|a| a["count"].as_u64()).ok_or("missing positions")? as usize;
                if primitive["targets"].as_array().map_or(0, Vec::len) != n { return Err("inconsistent morph target count".into()); }
                for (k, delta) in deltas.iter_mut().enumerate() {
                    let data = match primitive["targets"][k]["POSITION"].as_u64() {
                        Some(a) => gltf::read_accessor(&doc, &buffers, a as usize)?,
                        None => vec![0.; count * 3],
                    };
                    if data.len() != count * 3 { return Err("morph vertex count mismatch".into()); }
                    delta.reserve(count);
                    delta.extend(data.as_chunks::<3>().0.iter().map(|v| crate::io::y_up_to_z_up(Vec3::from_slice(v))));
                }
                let base = rows.len();
                rows.resize(base + count, Vec::new());
                let mut set = 0;
                while let Some(ja) = primitive["attributes"][format!("JOINTS_{set}")].as_u64() {
                    let wa = primitive["attributes"][format!("WEIGHTS_{set}")].as_u64().ok_or("missing skin weights")?;
                    let js = gltf::read_accessor(&doc, &buffers, ja as usize)?;
                    let ws = read_values(&doc, &buffers, wa as usize)?;
                    if js.len() != count * 4 || ws.len() != count * 4 { return Err("skin vertex count mismatch".into()); }
                    for v in 0..count { for k in 0..4 {
                        let j = js[v * 4 + k]; let w = ws[v * 4 + k];
                        if j < 0. || j.fract() != 0. || w < 0. { return Err("invalid skin influence".into()); }
                        if w > 0. { rows[base + v].push((j as usize, w)); }
                    } }
                    set += 1;
                }
            }
            let weights = node.get("weights").unwrap_or(&mesh_doc["weights"]);
            objects[oi].shape_keys.basis = objects[oi].mesh().map(|m| m.verts.clone()).unwrap_or_default().into();
            for (k, delta) in deltas.into_iter().enumerate() {
                let name = mesh_doc["extras"]["targetNames"][k].as_str().map(str::to_owned).unwrap_or_else(|| format!("Target {k}"));
                objects[oi].shape_keys.keys.push(ShapeKey { name, delta, value: weights[k].as_f64().unwrap_or(0.) as f32 });
            }
            let Some(si) = node["skin"].as_u64() else { continue };
            let skin_doc = doc["skins"].get(si as usize).ok_or("missing skin")?;
            let raw_joints: Vec<usize> = skin_doc["joints"].as_array().ok_or("missing joints")?.iter().map(|v| v.as_u64().map(|v| v as usize).ok_or("invalid joint")).collect::<Result<_, _>>()?;
            if raw_joints.is_empty() || raw_joints.len() > u16::MAX as usize { return Err("invalid joint count".into()); }
            let group = skin_group[&(si as usize)];
            let source: Vec<usize> = group_source[&group].iter().copied().collect();
            let slots: HashMap<usize, usize> = source.iter().enumerate().map(|(b, &o)| (o, b)).collect();
            let rig_index = match group_rig.get(&group) {
                Some(&r) => r,
                None => {
                    let mut arm = Armature { bones: Vec::with_capacity(source.len()), ik: Vec::new() };
                    for &i in &source {
                        let world = rest_scene.world_matrix(rest_scene.objects[i].id);
                        let head = world.transform_point3(Vec3::ZERO);
                        // «Body / Neck» (a per-piece joint copy) is just «Neck».
                        let full = &objects[i].name;
                        let name = arm.unique_bone_name(full.rsplit(" / ").next().unwrap_or(full));
                        let mut bone = Bone::new(name, head, head + world.transform_vector3(Vec3::Y) * 0.1);
                        bone.parent = objects[i].parent.and_then(|p| slots.get(&canon_of(p as usize)).copied());
                        bone.rest_matrix = Some(world);
                        arm.bones.push(bone);
                    }
                    let rest_globals: Vec<Mat4> = (0..arm.bones.len()).map(|bi| arm.rest_global(bi)).collect();
                    let rest_inv: Vec<Mat4> = arm.bones.iter().enumerate().map(|(bi, bone)| {
                        let rest = bone.parent.map_or(rest_globals[bi], |p| rest_globals[p].inverse() * rest_globals[bi]);
                        rest.inverse()
                    }).collect();
                    let prefixes: Vec<String> = (0..arm.bones.len()).map(|bi| format!("bone.{bi}.")).collect();
                    let ai = objects.len();
                    objects.push(Object::new(0, format!("{} Rig", objects[oi].name), ObjKind::Armature(arm)));
                    rig_maps.push(RigMap { ai, source: source.clone(), rest_inv, prefixes });
                    group_rig.insert(group, rig_maps.len() - 1);
                    rig_maps.len() - 1
                }
            };
            let ai = rig_maps[rig_index].ai;
            let arm = objects[ai].armature().ok_or("missing armature")?.clone();
            let joint_slots: Vec<usize> = raw_joints.iter().map(|j| slots[&canon_of(raw_index[j])]).collect();
            for row in &mut rows { for (j, _) in row {
                *j = *joint_slots.get(*j).ok_or("skin joint index out of range")?;
            } }
            let weights = crate::io::rigged::weights_by_name(&arm, &rows);
            let raw_bind = match skin_doc["inverseBindMatrices"].as_u64() {
                Some(a) => {
                    if doc["accessors"][a as usize]["type"] != "MAT4" { return Err("inverse binds must be MAT4".into()); }
                    gltf::read_accessor(&doc, &buffers, a as usize)?
                }
                None => (0..raw_joints.len()).flat_map(|_| Mat4::IDENTITY.to_cols_array()).collect(),
            };
            if raw_bind.len() != raw_joints.len() * 16 { return Err("inverse bind count mismatch".into()); }
            let mut inverse_bind = vec![Mat4::IDENTITY; source.len()];
            for (j, &slot) in joint_slots.iter().enumerate() { inverse_bind[slot] = yz * Mat4::from_cols_slice(&raw_bind[j * 16..j * 16 + 16]) * zy; }
            objects[oi].skin = Some(Skin { armature: ai as ObjId, weights: weights.into(), inverse_bind });
        }
        // Rigid pieces hung under a joint (a head or a hat without weights)
        // followed the joint's helper node, not the armature bone: posing
        // the bone left them behind. They now ride on the bone itself.
        for oi in 0..objects.len() {
            if objects[oi].skin.is_some() || !matches!(objects[oi].kind, ObjKind::Mesh(_)) { continue; }
            let mut cur = objects[oi].parent.map(|p| p as usize);
            let mut found = None;
            for _ in 0..65 {
                let Some(p) = cur else { break };
                if let Some(rm) = rig_maps.iter().find(|rm| rm.source.contains(&canon_of(p))) {
                    let bi = rm.source.iter().position(|&x| x == canon_of(p)).unwrap_or(0);
                    found = Some((rm.ai, bi));
                    break;
                }
                cur = objects[p].parent.map(|q| q as usize);
            }
            let Some((ai, bi)) = found else { continue };
            let Some(arm) = objects[ai].armature() else { continue };
            let Some(bone) = arm.bones.get(bi) else { continue };
            let name = bone.name.clone();
            let offset = arm.rest_global(bi).inverse() * rest_scene.world_matrix(rest_scene.objects[oi].id);
            objects[oi].attachments = vec![crate::attachments::AnchorEvent { frame: -1.0e6, target: Some(ai as ObjId), bone: Some(name), offset }];
        }
        let mut clips = Vec::with_capacity(validated_clips.len());
        for (clip_name, clip_tracks) in validated_clips {
            let (nodes, _) = read_node_document_with_tracks(&doc, &buffers, dir, tm, true, &clip_tracks, false)?;
            let actions = if rig_maps.is_empty() {
                nodes.into_iter().enumerate().filter(|(_, n)| !n.action.is_empty()).map(|(i, n)| (i, n.action)).collect()
            } else {
                let mut sampled_scene = Scene::default();
                crate::io::add_to_scene(&mut sampled_scene, nodes, Vec3::ZERO);
                let last = sampled_scene.objects.iter().flat_map(|o| o.action.key_frames()).fold(tm.frame_start, f32::max);
                let mut rig_actions = Vec::with_capacity(rig_maps.len());
                for rm in &rig_maps {
                    let arm = objects[rm.ai].armature().unwrap();
                    let mut action = crate::anim::Action::default();
                    let mut globals = vec![Mat4::IDENTITY; rm.source.len()];
                    for frame in (tm.frame_start.floor() as i64..=last.ceil() as i64).take(MAX_FRAMES as usize) {
                        let sampled = sampled_scene.sample_animation(frame as f32);
                        for (bi, &oi) in rm.source.iter().enumerate() {
                            globals[bi] = sampled.world_matrix(sampled.objects[oi].id);
                        }
                        for (bi, bone) in arm.bones.iter().enumerate() {
                            let local = bone.parent.map_or(globals[bi], |p| globals[p].inverse() * globals[bi]);
                            crate::io::insert_transform(&mut action, &rm.prefixes[bi], frame as f32, rm.rest_inv[bi] * local);
                        }
                    }
                    rig_actions.push((rm.ai, action));
                }
                let mut actions: Vec<_> = sampled_scene.objects.into_iter().enumerate().filter(|(_, o)| !o.action.is_empty()).map(|(i, o)| (i, o.action)).collect();
                actions.extend(rig_actions);
                actions
            };
            clips.push(ExchangeClip { name: clip_name, actions });
        }
        Ok(ExchangeScene { objects, node_ids, clips })
    }

    fn read_camera(c: &Value) -> Camera {
        let p = &c["perspective"];
        let yfov = p["yfov"].as_f64().unwrap_or(0.69) as f32;
        let aspect = p["aspectRatio"].as_f64().map(|a| a as f32).unwrap_or(16.0 / 9.0);
        let h = if aspect >= 1.0 { 2.0 * ((yfov * 0.5).tan() * aspect).atan() } else { yfov };
        let near = p["znear"].as_f64().unwrap_or(0.1) as f32;
        Camera { fov_deg: h.to_degrees().clamp(1.0, 170.0), near, far: p["zfar"].as_f64().map(|f| f as f32).unwrap_or(1000.0).max(near + 0.01), dof: Default::default(), format: None }
    }

    fn read_light(l: &Value) -> Light {
        let col = gltf::floats(&l["color"]);
        let color = if col.len() == 3 { [col[0], col[1], col[2]] } else { [1.0; 3] };
        let i = l["intensity"].as_f64().unwrap_or(1.0) as f32;
        match l["type"].as_str() {
            Some("directional") => Light { kind: LightKind::Sun, color, power: i, spot_angle: 45.0 },
            Some("spot") => {
                let outer = l["spot"]["outerConeAngle"].as_f64().unwrap_or(PI as f64 / 4.0) as f32;
                Light { kind: LightKind::Spot, color, power: i / W_TO_CD, spot_angle: (outer * 2.0).to_degrees().clamp(1.0, 180.0) }
            }
            _ => Light { kind: LightKind::Point, color, power: i / W_TO_CD, spot_angle: 45.0 },
        }
    }

    #[cfg(test)]
    mod deformation_tests {
        use super::*;
        use crate::rig::{Armature, Bone, ShapeKey, Skin};
        use crate::mesh::MeshRef;
        use std::collections::BTreeMap;

        fn fixture() -> (Scene, ObjId) {
            let mut scene = Scene { frame_start: 1, frame_end: 11, ..Default::default() };
            let mut bone = Bone::new("Oriented", Vec3::ZERO, Vec3::Z);
            bone.rest_matrix = Some(Mat4::from_rotation_z(0.7));
            let mut rig = Object::new(0, "Rig", ObjKind::Armature(Armature { bones: vec![bone], ik: Vec::new() }));
            rig.location = Vec3::new(2., 0., 1.);
            let rig_id = scene.add(rig);
            let mut mesh = crate::primitives::cube(1.);
            mesh.smooth = false;
            let n = mesh.verts.len();
            let mut object = Object::new(0, "ShapeSkin", ObjKind::Mesh(MeshRef::new(mesh.clone())));
            object.location = Vec3::new(1., 2., 0.);
            object.shape_keys.basis = mesh.verts.clone().into();
            object.shape_keys.keys.push(ShapeKey { name: "Smile".into(), delta: vec![Vec3::Z * 0.3; n], value: -0.5 });
            object.skin = Some(Skin { armature: rig_id, weights: BTreeMap::from([("Oriented".into(), vec![1.; n])]).into(), inverse_bind: vec![(scene.world_matrix(rig_id) * scene.get(rig_id).unwrap().armature().unwrap().rest_global(0)).inverse() * object.local_matrix()] });
            let mesh_id = scene.add(object);
            for (id, path) in [(rig_id, "bone.0.rotation.1"), (mesh_id, "shape.0"), (mesh_id, "location.0")] {
                let mut animation = crate::anim::Action::default();
                animation.curves.entry(path.into()).or_default().insert(0., 0., Interp::Linear);
                animation.curves.get_mut(path).unwrap().insert(10., 1.5, Interp::Linear);
                let index = scene.actions.len();
                scene.actions.push(crate::anim::NamedAction { target: None, clip: None, name: path.into(), animation, length: 10., bone_names: Vec::new(), shape_names: Vec::new() });
                scene.add_strip(id, index, 1.);
            }
            (scene, mesh_id)
        }

        /// A piece that copies only PART of the skeleton (a hand with just
        /// its own joints) joins the main armature: left apart it stayed
        /// behind when the main bone was posed (a «second hand»).
        #[test]
        fn piece_with_a_partial_skeleton_copy_joins_the_main_armature() {
            let mut scene = Scene::default();
            let root = Bone::new("Hips", Vec3::ZERO, Vec3::Z);
            let mut neck = Bone::new("Neck", Vec3::Z, Vec3::Z * 2.);
            neck.parent = Some(0);
            let rig_id = scene.add(Object::new(0, "Rig", ObjKind::Armature(Armature { bones: vec![root, neck], ik: Vec::new() })));
            let mut pieces = Vec::new();
            for (name, bone) in [("Body", "Neck"), ("Hand", "Hips")] {
                let mesh = crate::primitives::cube(0.2);
                let n = mesh.verts.len();
                let mut o = Object::new(0, name, ObjKind::Mesh(MeshRef::new(mesh)));
                o.location = Vec3::Z * 0.5;
                o.skin = Some(Skin { armature: rig_id, weights: BTreeMap::from([(bone.into(), vec![1.; n])]).into(), inverse_bind: Vec::new() });
                pieces.push(scene.add(o));
            }
            let bytes = try_export_scene(&scene, &pieces, 1., &GlbOptions::for_scene(&scene), &|_| None).unwrap();
            let (mut doc, buffers) = gltf::load(&bytes, None).unwrap();
            // The hand keeps only its copy of the first joint.
            let hand_skin = doc["nodes"].as_array().unwrap().iter().find(|n| n["name"] == "Hand").unwrap()["skin"].as_u64().unwrap() as usize;
            let ibm = doc["skins"][hand_skin]["inverseBindMatrices"].as_u64().unwrap() as usize;
            let first = doc["skins"][hand_skin]["joints"][0].clone();
            doc["skins"][hand_skin]["joints"] = json!([first]);
            doc["accessors"][ibm]["count"] = json!(1);
            doc["buffers"][0]["uri"] = json!(format!("data:application/octet-stream;base64,{}", crate::texture::base64_encode(&buffers[0])));
            let text = serde_json::to_vec(&doc).unwrap();
            let imported = read_exchange(&text, None, AnimTiming { fps: 24., frame_start: 1. }).unwrap();
            let mut back = Scene::default();
            let ids = imported.append(&mut back, Vec3::ZERO);
            let arms: Vec<ObjId> = ids.iter().copied().filter(|&id| back.get(id).unwrap().armature().is_some()).collect();
            assert_eq!(arms.len(), 1, "the hand's partial copy must not make a second skeleton");
            let names: Vec<String> = back.get(arms[0]).unwrap().armature().unwrap().bones.iter().map(|b| b.name.clone()).collect();
            for b in ["Hips", "Neck"] { assert_eq!(names.iter().filter(|n| *n == b).count(), 1, "{names:?}"); }
            let meshes: Vec<ObjId> = ids.iter().copied().filter(|&id| back.get(id).unwrap().skin.is_some()).collect();
            assert_eq!(meshes.len(), 2);
            assert!(meshes.iter().all(|&m| back.get(m).unwrap().skin.as_ref().unwrap().armature == arms[0]));
        }

        /// A character in pieces (body + head) over one skeleton comes back
        /// with ONE armature: posing a bone moves every piece it drives.
        #[test]
        fn pieces_sharing_a_skeleton_import_with_one_armature() {
            let mut scene = Scene::default();
            let root = Bone::new("Hips", Vec3::ZERO, Vec3::Z);
            let mut neck = Bone::new("Neck", Vec3::Z, Vec3::Z * 2.);
            neck.parent = Some(0);
            let rig_id = scene.add(Object::new(0, "Rig", ObjKind::Armature(Armature { bones: vec![root, neck], ik: Vec::new() })));
            let mut pieces = Vec::new();
            for (name, at) in [("Body", Vec3::Z * 0.5), ("Head", Vec3::Z * 1.8)] {
                let mesh = crate::primitives::cube(0.2);
                let n = mesh.verts.len();
                let mut o = Object::new(0, name, ObjKind::Mesh(MeshRef::new(mesh)));
                o.location = at;
                o.skin = Some(Skin { armature: rig_id, weights: BTreeMap::from([("Neck".into(), vec![1.; n])]).into(), inverse_bind: Vec::new() });
                pieces.push(scene.add(o));
            }
            let bytes = try_export_scene(&scene, &pieces, 6., &GlbOptions::for_scene(&scene), &|_| None).unwrap();
            let imported = read_exchange(&bytes, None, AnimTiming { fps: 24., frame_start: 1. }).unwrap();
            let mut back = Scene::default();
            let ids = imported.append(&mut back, Vec3::ZERO);
            let arms: Vec<ObjId> = ids.iter().copied().filter(|&id| back.get(id).unwrap().armature().is_some()).collect();
            assert_eq!(arms.len(), 1, "one skeleton, not one per piece");
            let meshes: Vec<ObjId> = ids.iter().copied().filter(|&id| back.get(id).unwrap().skin.is_some()).collect();
            assert_eq!(meshes.len(), 2);
            assert!(meshes.iter().all(|&m| back.get(m).unwrap().skin.as_ref().unwrap().armature == arms[0]));
            // Turning the neck moves both pieces.
            let world = |sc: &Scene, id: ObjId| -> Vec<Vec3> {
                let m = sc.world_matrix(id);
                sc.evaluated(id, 1.).unwrap().verts.iter().map(|v| m.transform_point3(*v)).collect()
            };
            let before: Vec<Vec<Vec3>> = meshes.iter().map(|&m| world(&back, m)).collect();
            let a = back.get_mut(arms[0]).unwrap().armature_mut().unwrap();
            let ni = a.find("Neck").unwrap();
            a.bones[ni].set_quat(glam::Quat::from_rotation_x(1.0));
            for (k, &m) in meshes.iter().enumerate() {
                let after = world(&back, m);
                let moved = before[k].iter().zip(&after).map(|(a, b)| a.distance(*b)).fold(0f32, f32::max);
                assert!(moved > 0.05, "piece {k} did not follow the bone");
            }
        }

        #[test]
        fn oriented_skin_morph_seams_and_strip_motion_roundtrip_without_mutation() {
            let (scene, mesh) = fixture();
            for legacy in [false, true] {
            let mut scene = scene.clone();
            if legacy { scene.get_mut(mesh).unwrap().skin.as_mut().unwrap().inverse_bind.clear(); }
            let original = scene.to_json();
            let bytes = try_export_scene(&scene, &[mesh], 6., &GlbOptions::for_scene(&scene), &|_| None).unwrap();
            let (doc, buffers) = gltf::load(&bytes, None).unwrap();
            assert_eq!(doc["skins"].as_array().unwrap().len(), 1);
            assert_eq!(doc["meshes"][0]["extras"]["targetNames"][0], "Smile");
            let primitive = &doc["meshes"][0]["primitives"][0];
            let pa = primitive["attributes"]["POSITION"].as_u64().unwrap() as usize;
            let ja = primitive["attributes"]["JOINTS_0"].as_u64().unwrap() as usize;
            let count = gltf::read_accessor(&doc, &buffers, pa).unwrap().len() / 3;
            assert_eq!(gltf::read_accessor(&doc, &buffers, ja).unwrap().len(), count * 4);
            assert!(count > scene.get(mesh).unwrap().mesh().unwrap().verts.len());
            let imported = read_exchange(&bytes, None, AnimTiming { fps: scene.fps as f32, frame_start: 1. }).unwrap();
            let mut back = Scene::default();
            let ids = imported.append(&mut back, Vec3::ZERO);
            let target = ids.iter().copied().find(|&id| back.get(id).unwrap().name == "ShapeSkin").unwrap();
            let mut max_error = 0f32;
            for frame in [11., 1., 6., 3., 8., 6.] {
                let source = scene.sample_animation(frame);
                let roundtrip = back.sample_animation(frame);
                let a = source.evaluated(mesh, frame).unwrap();
                let b = roundtrip.evaluated(target, frame).unwrap();
                let aw = source.world_matrix(mesh);
                let bw = roundtrip.world_matrix(target);
                for v in &b.verts {
                    let point = bw.transform_point3(*v);
                    let error = a.verts.iter().map(|v| aw.transform_point3(*v).distance(point)).fold(f32::INFINITY, f32::min);
                    max_error = max_error.max(error);
                }
            }
            println!("shape+skin: frames=6 split_vertices={count} joints=1 max_world_error={max_error:e}");
            assert!(max_error < 2e-4, "world error {max_error}");
            assert_eq!(scene.to_json(), original);
            }
        }

        #[test]
        fn posing_a_bone_of_an_imported_skin_moves_the_mesh() {
            let (scene, mesh) = fixture();
            let bytes = try_export_scene(&scene, &[mesh], 1., &GlbOptions::for_scene(&scene), &|_| None).unwrap();
            let imported = read_exchange(&bytes, None, AnimTiming { fps: scene.fps as f32, frame_start: 1. }).unwrap();
            let mut back = Scene::default();
            let ids = imported.append(&mut back, Vec3::ZERO);
            let target = ids.iter().copied().find(|&id| back.get(id).unwrap().name == "ShapeSkin").unwrap();
            let arm = back.get(target).unwrap().skin.as_ref().unwrap().armature;
            // Both the imported-bind path and the FBX-style path (no inverse binds).
            for legacy in [false, true] {
                if legacy { back.get_mut(target).unwrap().skin.as_mut().unwrap().inverse_bind.clear(); }
                back.get_mut(arm).unwrap().armature_mut().unwrap().bones[0].clear_pose();
                let before = back.evaluated(target, 1.).unwrap().verts;
                back.get_mut(arm).unwrap().armature_mut().unwrap().bones[0].rot = Vec3::new(0., 0., 60.);
                let after = back.evaluated(target, 1.).unwrap().verts;
                assert!(before.iter().zip(&after).any(|(a, b)| a.distance(*b) > 0.05), "mesh did not follow the bone (legacy={legacy})");
            }
        }

        #[test]
        fn topology_modifiers_require_explicit_unmodified_export() {
            let (mut scene, mesh) = fixture();
            scene.get_mut(mesh).unwrap().reduction = 0.5;
            assert!(try_export_scene(&scene, &[mesh], 1., &GlbOptions::for_scene(&scene), &|_| None).is_err());
            let mut options = GlbOptions::for_scene(&scene);
            options.apply_modifiers = false;
            assert!(try_export_scene(&scene, &[mesh], 1., &options, &|_| None).is_ok());
        }

        #[test]
        fn named_clips_and_more_than_four_influences_survive() {
            let (mut scene, mesh) = fixture();
            let arm_id = scene.get(mesh).unwrap().skin.as_ref().unwrap().armature;
            for i in 1..6 {
                let ObjKind::Armature(arm) = &mut scene.get_mut(arm_id).unwrap().kind else { panic!("armature") };
                arm.bones.push(Bone::new(format!("B{i}"), Vec3::ZERO, Vec3::Z));
            }
            let n = scene.get(mesh).unwrap().mesh().unwrap().verts.len();
            let object = scene.get_mut(mesh).unwrap();
            let skin = object.skin.as_mut().unwrap();
            skin.inverse_bind.clear();
            for i in 1..6 { skin.weights.insert(format!("B{i}"), vec![0.2; n]); }
            object.strips.clear();
            for (name, end) in [("Walk", 1.5), ("Run", -0.75)] {
                let mut animation = crate::anim::Action::default();
                animation.curves.entry("shape.0".into()).or_default().insert(1., 0., Interp::Constant);
                animation.curves.get_mut("shape.0").unwrap().insert(11., end, Interp::Linear);
                scene.actions.push(crate::anim::NamedAction { target: Some(mesh), clip: Some(name.into()), name: name.into(), animation, length: 11., bone_names: Vec::new(), shape_names: Vec::new() });
            }
            let bytes = try_export_scene(&scene, &[mesh], 1., &GlbOptions::for_scene(&scene), &|_| None).unwrap();
            let (doc, _) = gltf::load(&bytes, None).unwrap();
            assert!(doc["meshes"][0]["primitives"][0]["attributes"]["JOINTS_1"].is_number());
            let back = read_exchange(&bytes, None, AnimTiming { fps: scene.fps as f32, frame_start: 1. }).unwrap();
            assert!(back.clips.iter().any(|c| c.name == "Walk"));
            assert!(back.clips.iter().any(|c| c.name == "Run"));
            let weights = &back.objects.iter().find(|o| o.name == "ShapeSkin").unwrap().skin.as_ref().unwrap().weights;
            assert_eq!(weights.len(), 6);
            for i in 0..24 { assert!((weights.values().map(|w| w[i]).sum::<f32>() - 1.).abs() < 1e-6); }
        }

        #[test]
        fn sparse_morph_and_mat4_bounds_are_checked() {
            let data: Vec<u8> = [0., 0.25, -0.5, 1.].into_iter().flat_map(f32::to_le_bytes).collect();
            let doc = json!({"bufferViews": [{"buffer":0,"byteOffset":0,"byteLength":1},{"buffer":0,"byteOffset":4,"byteLength":12}], "accessors": [{"componentType":5126,"type":"VEC3","count":2,"sparse":{"count":1,"indices":{"bufferView":0,"componentType":5121},"values":{"bufferView":1}}},{"componentType":5126,"type":"MAT4","count":1,"bufferView":1}]});
            assert_eq!(gltf::read_accessor(&doc, std::slice::from_ref(&data), 0).unwrap(), [0.25,-0.5,1.,0.,0.,0.]);
            assert!(gltf::read_accessor(&doc, &[data], 1).is_err());
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::mesh::MeshRef;
        use crate::scene::{KEY_LOC, KEY_ROT, KEY_SCALE};

        fn no_tex(_: &TextureSlot) -> Option<(Vec<u8>, String)> {
            None
        }

        const TM: AnimTiming = AnimTiming { fps: 24.0, frame_start: 1.0 };

        /// Parent cube spinning and moving, a child that scales (Bezier and
        /// bounce keys), an animated camera and a light; after export →
        /// import every object has the same world matrix at every frame.
        #[test]
        fn animated_roundtrip_keeps_world_transforms() {
            let mut s = Scene::default();
            let mut cube = Object::new(0, "Parent", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(2.0))));
            cube.key_props(&KEY_LOC, 1.0, Interp::Bezier);
            cube.key_props(&KEY_ROT, 1.0, Interp::Bezier);
            cube.location = Vec3::new(3.0, -1.0, 2.0);
            cube.rotation = Vec3::new(30.0, 200.0, 370.0); // wide turn: needs sign continuity
            cube.key_props(&KEY_LOC, 20.0, Interp::Linear);
            cube.key_props(&KEY_ROT, 20.0, Interp::Linear);
            let pid = s.add(cube);
            let mut kid = Object::new(0, "Child", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(1.0))));
            kid.location = Vec3::new(0.0, 2.0, 0.0);
            kid.parent = Some(pid);
            kid.key_props(&KEY_SCALE, 1.0, Interp::Bounce);
            kid.scale = Vec3::new(2.0, 0.5, 1.0);
            kid.key_props(&KEY_SCALE, 12.0, Interp::Bounce);
            s.add(kid);
            let mut cam = Object::new(0, "Cam", ObjKind::Camera(Camera { fov_deg: 50.0, near: 0.1, far: 200.0, dof: Default::default(), format: None }));
            cam.location = Vec3::new(7.0, -6.0, 5.0);
            cam.rotation = Vec3::new(63.0, 0.0, 46.0);
            cam.key_props(&KEY_ROT, 1.0, Interp::EaseOut);
            cam.rotation = Vec3::new(80.0, 10.0, 120.0);
            cam.key_props(&KEY_ROT, 24.0, Interp::EaseOut);
            s.add(cam);
            let light = Light { kind: LightKind::Spot, color: [1.0, 0.5, 0.2], power: 500.0, spot_angle: 60.0 };
            let mut lo = Object::new(0, "Lamp", ObjKind::Light(light.clone()));
            lo.location = Vec3::new(1.0, 2.0, 6.0);
            lo.rotation = Vec3::new(10.0, 20.0, 30.0);
            lo.key_props(&KEY_LOC, 1.0, Interp::Linear);
            lo.location += Vec3::new(2.0, -3.0, 1.0);
            lo.key_props(&KEY_LOC, 30.0, Interp::Linear);
            s.add(lo);
            s.frame_end = 30;
            s.apply_animation(1.0);

            let ids: Vec<ObjId> = s.objects.iter().map(|o| o.id).collect();
            let glb = export_scene(&s, &ids, 1.0, &GlbOptions::for_scene(&s), &no_tex);
            let nodes = read_nodes(&glb, None, TM).unwrap();
            assert_eq!(nodes.len(), 4);
            assert_eq!(nodes[1].parent, Some(0), "hierarchy must be kept");
            let mut back = Scene { frame_end: 10, ..Scene::default() };
            let new_ids = crate::io::add_to_scene(&mut back, nodes, Vec3::ZERO);
            assert_eq!(back.frame_end, 30);
            assert!(back.objects[0].action.curves.contains_key("rotation.2"), "parent spin must come back as keys");
            assert!(back.objects[1].action.curves.contains_key("scale.0"));
            assert!(back.objects[3].action.curves.contains_key("location.0"));
            match &back.objects[3].kind {
                ObjKind::Light(l) => {
                    assert_eq!(l.kind, LightKind::Spot);
                    assert!((l.power - 500.0).abs() < 1e-2 && (l.spot_angle - 60.0).abs() < 1e-3);
                }
                k => panic!("light expected, got {k:?}"),
            }
            match &back.objects[2].kind {
                ObjKind::Camera(c) => assert!((c.fov_deg - 50.0).abs() < 1e-3, "{}", c.fov_deg),
                k => panic!("camera expected, got {k:?}"),
            }
            for f in 1..=30 {
                s.apply_animation(f as f32);
                back.apply_animation(f as f32);
                for (a, b) in ids.iter().zip(&new_ids) {
                    let (wa, wb) = (s.world_matrix(*a), back.world_matrix(*b));
                    assert!(wa.abs_diff_eq(wb, 2e-3), "frame {f}, {}:\n{wa}\n{wb}", s.get(*a).unwrap().name);
                }
            }
        }

        #[test]
        fn range_uses_first_sample_even_for_constant_tracks() {
            let mut scene = Scene::default();
            let mut o = Object::new(0, "Camera", ObjKind::Camera(Camera { fov_deg: 50.0, near: 0.1, far: 100.0, dof: Default::default(), format: None }));
            o.location = Vec3::X;
            o.key_props(&KEY_LOC, 1.0, Interp::Linear);
            o.location = Vec3::X * 8.0;
            o.key_props(&KEY_LOC, 8.0, Interp::Linear);
            let id = scene.add(o);
            let mut opts = GlbOptions::for_scene(&scene);
            opts.frame_start = 1;
            opts.frame_end = 1;
            let bytes = export_scene(&scene, &[id], 8.0, &opts, &no_tex);
            let nodes = read_nodes(&bytes, None, TM).unwrap();
            assert!(nodes[0].matrix.abs_diff_eq(Mat4::from_translation(Vec3::X), 1e-5));
            opts.animation = false;
            let bytes = export_scene(&scene, &[id], 8.0, &opts, &no_tex);
            let nodes = read_nodes(&bytes, None, TM).unwrap();
            assert!(nodes[0].matrix.abs_diff_eq(Mat4::from_translation(Vec3::X * 8.0), 1e-5));
        }

        #[test]
        fn camera_looks_down_minus_z_in_gltf() {
            // Our identity camera looks down -Z (at the floor); in glTF space
            // that is -Y, and glTF cameras look down their own -Z.
            let mut s = Scene::default();
            let id = s.add(Object::new(0, "Cam", ObjKind::Camera(Camera { fov_deg: 40.0, near: 0.1, far: 100.0, dof: Default::default(), format: None })));
            let glb = export_scene(&s, &[id], 1.0, &GlbOptions::for_scene(&s), &no_tex);
            let (doc, _) = gltf::load(&glb, None).unwrap();
            let m = gltf::node_matrix(&doc["nodes"][0]);
            let look = m.transform_vector3(Vec3::NEG_Z);
            assert!(look.distance(Vec3::NEG_Y) < 1e-5, "{look}");
            assert!(doc.get("animations").is_none());
        }

        #[test]
        fn static_scene_without_animation_and_hidden_parent() {
            // The parent is not exported: the child keeps its world placement.
            let mut s = Scene::default();
            let mut p = Object::new(0, "P", ObjKind::Empty);
            p.location = Vec3::new(1.0, 2.0, 3.0);
            p.rotation = Vec3::new(0.0, 0.0, 90.0);
            let pid = s.add(p);
            let mut c = Object::new(0, "C", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(1.0))));
            c.location = Vec3::X;
            c.parent = Some(pid);
            let cid = s.add(c);
            let glb = export_scene(&s, &[cid], 1.0, &GlbOptions::for_scene(&s), &no_tex);
            let nodes = read_nodes(&glb, None, TM).unwrap();
            assert_eq!(nodes.len(), 1);
            assert!(nodes[0].action.curves.is_empty());
            assert!(nodes[0].matrix.abs_diff_eq(s.world_matrix(cid), 1e-5));
        }

        #[test]
        fn imports_step_and_cubic_tracks() {
            // Hand-written glTF: a node with a STEP translation and a
            // CUBICSPLINE scale, 1 second long.
            let times = [0.0f32, 1.0];
            let tr = [0.0f32, 0.0, 0.0, 2.0, 0.0, 0.0];
            // in, value, out per key (VEC3)
            let sc = [0.0f32, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 3.0, 3.0, 3.0, 0.0, 0.0, 0.0];
            let bin: Vec<u8> = times.iter().chain(&tr).chain(&sc).flat_map(|f| f.to_le_bytes()).collect();
            let b64 = base64_encode(&bin);
            let doc = json!({
                "asset": {"version": "2.0"},
                "nodes": [{"name": "N", "camera": 0}],
                "cameras": [{"type": "perspective", "perspective": {"yfov": 0.5, "znear": 0.1, "aspectRatio": 1.0}}],
                "buffers": [{"byteLength": bin.len(), "uri": format!("data:application/octet-stream;base64,{b64}")}],
                "bufferViews": [
                    {"buffer": 0, "byteOffset": 0, "byteLength": 8},
                    {"buffer": 0, "byteOffset": 8, "byteLength": 24},
                    {"buffer": 0, "byteOffset": 32, "byteLength": 72}],
                "accessors": [
                    {"bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0.0], "max": [1.0]},
                    {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC3"},
                    {"bufferView": 2, "componentType": 5126, "count": 6, "type": "VEC3"}],
                "animations": [{"samplers": [
                    {"input": 0, "output": 1, "interpolation": "STEP"},
                    {"input": 0, "output": 2, "interpolation": "CUBICSPLINE"}],
                    "channels": [
                    {"sampler": 0, "target": {"node": 0, "path": "translation"}},
                    {"sampler": 1, "target": {"node": 0, "path": "scale"}}]}]
            });
            let nodes = read_nodes(&serde_json::to_vec(&doc).unwrap(), None, TM).unwrap();
            assert_eq!(nodes.len(), 1);
            let a = &nodes[0].action;
            // glTF +X stays +X; 1 s at 24 fps from frame 1 ends at frame 25.
            let lx = &a.curves["location.0"];
            assert_eq!(lx.eval(24.0), Some(0.0), "STEP holds until the next key");
            assert_eq!(lx.eval(25.0), Some(2.0));
            assert_eq!(lx.keys.last().unwrap().frame, 25.0);
            // Cubic spline with zero tangents is smoothstep: 2.0 at the middle.
            let sx = a.curves["scale.0"].eval(13.0).unwrap();
            assert!((sx - 2.0).abs() < 1e-3, "{sx}");
        }

        #[test]
        fn simplify_drops_straight_keys() {
            let mut c = FCurve::default();
            for f in 0..10 {
                c.insert(f as f32, f as f32 * 2.0, Interp::Linear);
            }
            c.insert(10.0, 0.0, Interp::Linear);
            simplify(&mut c, 1e-4);
            assert_eq!(c.keys.iter().map(|k| k.frame).collect::<Vec<_>>(), vec![0.0, 9.0, 10.0]);
        }

        fn base64_encode(b: &[u8]) -> String {
            const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut s = String::new();
            for ch in b.chunks(3) {
                let n = (ch[0] as u32) << 16 | (*ch.get(1).unwrap_or(&0) as u32) << 8 | *ch.get(2).unwrap_or(&0) as u32;
                for i in 0..4 {
                    if i <= ch.len() {
                        s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
                    } else {
                        s.push('=');
                    }
                }
            }
            s
        }
    }
}

#[cfg(test)]
mod surface_tests {
    use super::*;
    use crate::surface::{Preset, Surface};

    #[test]
    fn plain_material_writes_no_extensions() {
        assert!(surface_extensions(&Surface::default()).is_none());
    }

    #[test]
    fn layers_round_trip_through_khr_extensions() {
        for p in [Preset::Glass, Preset::Water, Preset::CarPaint, Preset::Velvet, Preset::BrushedMetal] {
            let mut m = Material::default();
            p.apply(&mut m);
            let ext = surface_extensions(&m.surface).unwrap();
            let mut back = Surface::default();
            read_surface_extensions(&ext, &mut back);
            let (a, b) = (m.surface.sanitized(), back);
            assert!((a.transmission - b.transmission).abs() < 1e-5, "{p:?}");
            assert!((a.ior - b.ior).abs() < 1e-5, "{p:?}");
            assert!((a.clearcoat - b.clearcoat).abs() < 1e-5, "{p:?}");
            assert!((a.anisotropy - b.anisotropy).abs() < 1e-5, "{p:?}");
            assert!((a.sheen - b.sheen).abs() < 0.01, "{p:?}");
            assert!((a.specular - b.specular).abs() < 0.01, "{p:?}");
        }
    }

    #[test]
    fn glb_declares_the_extensions_it_uses() {
        let mut g = GlbBuilder::default();
        let mut m = Material::default();
        Preset::Glass.apply(&mut m);
        let mesh = crate::primitives::Primitive::Cube.build();
        g.add_mesh("glass", &mesh, &m, [None, None, None]).unwrap();
        let glb = g.finish(json!({"scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}]}));
        let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let doc: Value = serde_json::from_slice(&glb[20..20 + len]).unwrap();
        let used: Vec<&str> = doc["extensionsUsed"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        assert!(used.contains(&"KHR_materials_transmission"), "{used:?}");
        assert!(doc["materials"][0]["extensions"]["KHR_materials_transmission"]["transmissionFactor"].as_f64().unwrap() > 0.9);
    }

    #[test]
    fn multi_material_glb_roundtrip_preserves_materials_and_faces() {
        use crate::io::{add_to_scene, AnimTiming};
        use crate::mesh::MeshRef;
        use crate::scene::{ObjKind, Object, Scene};

        for smooth in [false, true] {
            let mut scene = Scene::default();
            let mut cube = crate::primitives::cube(2.0);
            cube.smooth = smooth;
            // Faces 0, 1 -> slot 0 (red); faces 2, 3 -> slot 1 (green); faces 4, 5 -> slot 2 (blue)
            cube.assign_material_to_faces(&[2, 3], 1);
            cube.assign_material_to_faces(&[4, 5], 2);

            let red = Material { base_color: [1.0, 0.1, 0.1, 1.0], metallic: 0.1, roughness: 0.8, ..Default::default() };
            let green = Material { base_color: [0.1, 0.9, 0.2, 1.0], metallic: 0.5, roughness: 0.4, ..Default::default() };
            let blue = Material { base_color: [0.1, 0.2, 1.0, 1.0], metallic: 0.9, roughness: 0.1, ..Default::default() };

            let mut obj = Object::new(0, "TriCube", ObjKind::Mesh(MeshRef::new(cube)));
            obj.material = red.clone();
            assert_eq!(obj.add_material_slot(green.clone()), 1);
            assert_eq!(obj.add_material_slot(blue.clone()), 2);
            let id = scene.add(obj);

            let glb = export_scene(&scene, &[id], 1.0, &GlbOptions::for_scene(&scene), &|_| None);
            let (doc, _) = load(&glb, None).unwrap();
            assert_eq!(doc["materials"].as_array().unwrap().len(), 3);
            assert_eq!(doc["meshes"][0]["primitives"].as_array().unwrap().len(), 3);

            // Re-import via `read_nodes` + `add_to_scene`.
            let nodes = read_nodes(&glb, None, AnimTiming { fps: 24.0, frame_start: 1.0 }).unwrap();
            let mut back = Scene::default();
            let ids = add_to_scene(&mut back, nodes, Vec3::ZERO);
            assert_eq!(ids.len(), 1);
            let got = back.get(ids[0]).unwrap();
            assert_eq!(got.material_slot_count(), 3);
            assert!((got.material_at(0).base_color[0] - 1.0).abs() < 1e-4);
            assert!((got.material_at(1).base_color[1] - 0.9).abs() < 1e-4);
            assert!((got.material_at(2).base_color[2] - 1.0).abs() < 1e-4);
            assert!((got.material_at(2).metallic - 0.9).abs() < 1e-4);
            let gm = got.mesh().unwrap();
            assert_eq!(gm.faces.len(), 12);
            assert_eq!(gm.face_materials.len(), 12);
            assert_eq!(gm.face_materials.iter().filter(|&&s| s == 0).count(), 4);
            assert_eq!(gm.face_materials.iter().filter(|&&s| s == 1).count(), 4);
            assert_eq!(gm.face_materials.iter().filter(|&&s| s == 2).count(), 4);

            // Also verify `read_exchange` preserves all 3 slots identically.
            let ex = read_exchange(&glb, None, AnimTiming { fps: 24.0, frame_start: 1.0 }).unwrap();
            let mut ex_scene = Scene::default();
            let ex_ids = ex.append(&mut ex_scene, Vec3::ZERO);
            let ex_obj = ex_scene.get(ex_ids[0]).unwrap();
            assert_eq!(ex_obj.material_slot_count(), 3);
            assert_eq!(ex_obj.mesh().unwrap().face_materials.len(), 12);
        }
    }
}
