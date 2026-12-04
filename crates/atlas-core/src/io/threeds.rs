//! Autodesk 3D Studio (.3ds) importer: meshes, materials, UVs and textures.
//!
//! 3DS is natively Z-up (X right, Y forward, Z up), matching ATLAS 3D scene space.

use super::{Imported, files_below};
use crate::mesh::Mesh;
use crate::scene::Material;
use crate::texture::TextureSlot;
use glam::{Mat4, Vec2, Vec3};
use std::collections::HashMap;
use std::path::Path;

pub fn is_3ds(b: &[u8]) -> bool {
    if b.len() < 10 {
        return false;
    }
    let magic = u16::from_le_bytes([b[0], b[1]]);
    if magic != 0x4D4D {
        return false;
    }
    let nxt = u16::from_le_bytes([b[6], b[7]]);
    matches!(nxt, 0x0002 | 0x3D3D | 0xB000 | 0x0001)
}

#[derive(Default)]
struct Obj3ds {
    name: String,
    verts: Vec<Vec3>,
    faces: Vec<[u16; 3]>,
    uvs: Vec<Vec2>,
    face_mats: Vec<(String, Vec<usize>)>,
}

#[derive(Clone, Debug)]
struct Mat3ds {
    name: String,
    color: [f32; 4],
    texture: String,
}

impl Default for Mat3ds {
    fn default() -> Self {
        Self {
            name: String::new(),
            color: [0.8, 0.8, 0.8, 1.0],
            texture: String::new(),
        }
    }
}

#[derive(Default)]
struct Ctx3ds {
    objects: Vec<Obj3ds>,
    materials: HashMap<String, Mat3ds>,
}

pub fn read(bytes: &[u8], dir: Option<&Path>, default_name: &str) -> Result<Vec<Imported>, String> {
    if !is_3ds(bytes) {
        return Err("not a valid 3D Studio (.3ds) file".into());
    }
    let len = (u32::from_le_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]) as usize).min(bytes.len());
    let mut ctx = Ctx3ds::default();
    parse_chunks(bytes, 6, len, &mut ctx, None, None)?;

    if ctx.objects.is_empty() {
        return Err("the .3ds file contains no objects".into());
    }

    let mut out = Vec::new();
    let mut dir_cache: Option<Vec<std::path::PathBuf>> = None;
    let mut remap: Vec<u32> = Vec::new();
    let mut touched: Vec<usize> = Vec::new();
    for obj in &ctx.objects {
        if obj.faces.is_empty() || obj.verts.is_empty() {
            continue;
        }

        // Group faces by material
        let mut face_assigned = vec![false; obj.faces.len()];
        let mut groups: Vec<(Option<String>, Vec<usize>)> = Vec::new();

        for (mat_name, face_indices) in &obj.face_mats {
            let mut valid_indices = Vec::with_capacity(face_indices.len());
            for &idx in face_indices {
                if idx < obj.faces.len() {
                    face_assigned[idx] = true;
                    valid_indices.push(idx);
                }
            }
            if !valid_indices.is_empty() {
                groups.push((Some(mat_name.clone()), valid_indices));
            }
        }

        let unassigned: Vec<usize> = face_assigned
            .iter()
            .enumerate()
            .filter_map(|(i, &assigned)| if !assigned { Some(i) } else { None })
            .collect();
        if !unassigned.is_empty() {
            groups.push((None, unassigned));
        }

        let base_obj_name = if obj.name.is_empty() { default_name } else { &obj.name };
        let max_v = obj.verts.len().max(
            obj.faces
                .iter()
                .flat_map(|t| t.iter().map(|&v| v as usize + 1))
                .max()
                .unwrap_or(0),
        );
        if remap.len() < max_v {
            remap.resize(max_v, u32::MAX);
        }

        for (mat_name, face_indices) in groups {
            let mut sub_mesh = Mesh {
                verts: Vec::with_capacity(obj.verts.len().min(face_indices.len() * 3)),
                faces: Vec::with_capacity(face_indices.len()),
                uvs: if !obj.uvs.is_empty() { Vec::with_capacity(face_indices.len()) } else { Vec::new() },
                smooth: true,
                ..Default::default()
            };

            for &face_idx in &face_indices {
                let tri = obj.faces[face_idx];
                let mut poly = Vec::with_capacity(3);
                let mut poly_uv = if !obj.uvs.is_empty() { Vec::with_capacity(3) } else { Vec::new() };

                for &v_idx in &tri {
                    let vi = v_idx as usize;
                    let slot = &mut remap[vi];
                    let remapped = if *slot != u32::MAX {
                        *slot
                    } else {
                        let new_idx = sub_mesh.verts.len() as u32;
                        let pos = obj.verts.get(vi).copied().unwrap_or(Vec3::ZERO);
                        sub_mesh.verts.push(pos);
                        *slot = new_idx;
                        touched.push(vi);
                        new_idx
                    };
                    poly.push(remapped);

                    if vi < obj.uvs.len() {
                        poly_uv.push(obj.uvs[vi]);
                    }
                }

                sub_mesh.faces.push(poly);
                if poly_uv.len() == 3 {
                    sub_mesh.uvs.push(poly_uv);
                }
            }
            for &vi in &touched {
                remap[vi] = u32::MAX;
            }
            touched.clear();

            if sub_mesh.faces.is_empty() {
                continue;
            }

            let (color, material) = if let Some(mn) = &mat_name {
                if let Some(mat_data) = ctx.materials.get(mn) {
                    let mut mat = Material {
                        base_color: mat_data.color,
                        ..Default::default()
                    };
                    if !mat_data.texture.is_empty() {
                        mat.base_tex = resolve_3ds_tex(dir, &mat_data.texture, &mut dir_cache);
                    }
                    (Some(mat_data.color), Some(mat))
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            };

            let part_name = if mat_name.is_some() && ctx.materials.len() > 1 {
                format!("{}_{}", base_obj_name, mat_name.as_deref().unwrap_or("part"))
            } else {
                base_obj_name.to_string()
            };

            out.push(Imported {
                name: part_name,
                mesh: sub_mesh,
                matrix: Mat4::IDENTITY,
                color,
                material,
            });
        }
    }

    if out.is_empty() {
        return Err("the .3ds file contains no visible meshes".into());
    }

    Ok(out)
}

fn resolve_3ds_tex(dir: Option<&Path>, filename: &str, dir_cache: &mut Option<Vec<std::path::PathBuf>>) -> TextureSlot {
    let mut slot = TextureSlot::default();
    let name = filename.trim();
    if name.is_empty() {
        return slot;
    }
    let Some(dir) = dir else {
        slot.path = name.to_string();
        return slot;
    };

    // Check direct path or case-insensitive search in directory
    let direct = dir.join(name);
    let found = if direct.exists() {
        Some(direct)
    } else {
        let files = dir_cache.get_or_insert_with(|| files_below(dir, 128));
        files
            .iter()
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.eq_ignore_ascii_case(name))
                    .unwrap_or(false)
            })
            .cloned()
    };

    if let Some(p) = found {
        slot.path = p.to_string_lossy().to_string();
        if let Ok(bytes) = std::fs::read(&p) {
            slot.embed_force(&bytes, crate::texture::mime_for_path(name));
        }
    } else {
        slot.path = name.to_string();
    }
    slot
}

fn read_c_str(b: &[u8], from: usize, to: usize) -> (String, usize) {
    let mut end = from;
    while end < to && b[end] != 0 {
        end += 1;
    }
    let s = String::from_utf8_lossy(&b[from..end]).to_string();
    let next = if end < to { end + 1 } else { end };
    (s, next)
}

fn parse_chunks(
    b: &[u8],
    from: usize,
    to: usize,
    ctx: &mut Ctx3ds,
    cur_obj: Option<usize>,
    mut cur_mat: Option<String>,
) -> Result<(), String> {
    let mut o = from;
    while o + 6 <= to {
        let chunk_id = u16::from_le_bytes([b[o], b[o + 1]]);
        let chunk_len = u32::from_le_bytes([b[o + 2], b[o + 3], b[o + 4], b[o + 5]]) as usize;
        if chunk_len < 6 || o + chunk_len > to {
            break;
        }
        let body = o + 6;
        let end = o + chunk_len;

        match chunk_id {
            0x3D3D | 0x4100 => {
                // 3D Editor chunk / Triangular mesh chunk
                parse_chunks(b, body, end, ctx, cur_obj, cur_mat.clone())?;
            }
            0x4000 => {
                // Object block: null-terminated name, then subchunks
                let (name, next) = read_c_str(b, body, end);
                let obj_idx = ctx.objects.len();
                ctx.objects.push(Obj3ds {
                    name,
                    ..Default::default()
                });
                parse_chunks(b, next, end, ctx, Some(obj_idx), None)?;
            }
            0x4110 => {
                // Vertices list
                if let Some(idx) = cur_obj {
                    if body + 2 <= end {
                        let n = u16::from_le_bytes([b[body], b[body + 1]]) as usize;
                        let mut p = body + 2;
                        let obj = &mut ctx.objects[idx];
                        obj.verts.reserve(n.min((end - p) / 12));
                        for _ in 0..n {
                            if p + 12 > end {
                                break;
                            }
                            let x = f32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]);
                            let y = f32::from_le_bytes([b[p + 4], b[p + 5], b[p + 6], b[p + 7]]);
                            let z = f32::from_le_bytes([b[p + 8], b[p + 9], b[p + 10], b[p + 11]]);
                            p += 12;
                            obj.verts.push(Vec3::new(x, y, z));
                        }
                    }
                }
            }
            0x4120 => {
                // Faces description
                if let Some(idx) = cur_obj {
                    if body + 2 <= end {
                        let n = u16::from_le_bytes([b[body], b[body + 1]]) as usize;
                        let mut p = body + 2;
                        let obj = &mut ctx.objects[idx];
                        obj.faces.reserve(n.min((end - p) / 8));
                        for _ in 0..n {
                            if p + 8 > end {
                                break;
                            }
                            let v1 = u16::from_le_bytes([b[p], b[p + 1]]);
                            let v2 = u16::from_le_bytes([b[p + 2], b[p + 3]]);
                            let v3 = u16::from_le_bytes([b[p + 4], b[p + 5]]);
                            p += 8;
                            obj.faces.push([v1, v2, v3]);
                        }
                        // Subchunks follow faces (e.g. 0x4130 face material list)
                        if p < end {
                            parse_chunks(b, p, end, ctx, cur_obj, None)?;
                        }
                    }
                }
            }
            0x4130 => {
                // Face material list
                if let Some(idx) = cur_obj {
                    let (name, next) = read_c_str(b, body, end);
                    if next + 2 <= end {
                        let n = u16::from_le_bytes([b[next], b[next + 1]]) as usize;
                        let mut p = next + 2;
                        let mut list = Vec::with_capacity(n.min((end - p) / 2));
                        for _ in 0..n {
                            if p + 2 > end {
                                break;
                            }
                            let fi = u16::from_le_bytes([b[p], b[p + 1]]) as usize;
                            p += 2;
                            list.push(fi);
                        }
                        ctx.objects[idx].face_mats.push((name, list));
                    }
                }
            }
            0x4140 => {
                // UV Mapping coordinates
                if let Some(idx) = cur_obj {
                    if body + 2 <= end {
                        let n = u16::from_le_bytes([b[body], b[body + 1]]) as usize;
                        let mut p = body + 2;
                        let obj = &mut ctx.objects[idx];
                        obj.uvs.reserve(n.min((end - p) / 8));
                        for _ in 0..n {
                            if p + 8 > end {
                                break;
                            }
                            let u = f32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]);
                            let v = f32::from_le_bytes([b[p + 4], b[p + 5], b[p + 6], b[p + 7]]);
                            p += 8;
                            // 3DS v coordinate has origin at top; invert to match ATLAS bottom-left UV convention
                            obj.uvs.push(Vec2::new(u, 1.0 - v));
                        }
                    }
                }
            }
            0xAFFF => {
                // Material block
                let dummy_name = format!("mat_{}", ctx.materials.len());
                parse_chunks(b, body, end, ctx, None, Some(dummy_name.clone()))?;
            }
            0xA000 => {
                // Material name
                let (name, _) = read_c_str(b, body, end);
                if !name.is_empty() {
                    let mut mat = ctx.materials.remove(&cur_mat.clone().unwrap_or_default()).unwrap_or_default();
                    mat.name = name.clone();
                    ctx.materials.insert(name.clone(), mat);
                    cur_mat = Some(name);
                }
            }
            0xA020 => {
                // Diffuse color
                if let Some(mn) = &cur_mat {
                    let color = parse_color(b, body, end);
                    let mat = ctx.materials.entry(mn.clone()).or_default();
                    mat.color[0] = color[0];
                    mat.color[1] = color[1];
                    mat.color[2] = color[2];
                }
            }
            0xA050 => {
                // Transparency (subchunk 0x0030 / 0x0031)
                if let Some(mn) = &cur_mat {
                    if body + 6 <= end {
                        let pid = u16::from_le_bytes([b[body], b[body + 1]]);
                        let alpha = if pid == 0x0030 && body + 8 <= end {
                            let pct = u16::from_le_bytes([b[body + 6], b[body + 7]]) as f32 / 100.0;
                            (1.0 - pct).clamp(0.0, 1.0)
                        } else if pid == 0x0031 && body + 10 <= end {
                            let t = f32::from_le_bytes([b[body + 6], b[body + 7], b[body + 8], b[body + 9]]);
                            (1.0 - t).clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        let mat = ctx.materials.entry(mn.clone()).or_default();
                        mat.color[3] = alpha;
                    }
                }
            }
            0xA200 => {
                // Texture map 1 chunk
                parse_chunks(b, body, end, ctx, None, cur_mat.clone())?;
            }
            0xA300 => {
                // Texture filename
                let (tex_name, _) = read_c_str(b, body, end);
                if let Some(mn) = &cur_mat {
                    let mat = ctx.materials.entry(mn.clone()).or_default();
                    mat.texture = tex_name;
                }
            }
            _ => {}
        }

        o = end;
    }
    Ok(())
}

fn parse_color(b: &[u8], from: usize, to: usize) -> [f32; 3] {
    if from + 6 > to {
        return [0.8, 0.8, 0.8];
    }
    let id = u16::from_le_bytes([b[from], b[from + 1]]);
    let p = from + 6;
    if (id == 0x0011 || id == 0x0012) && p + 3 <= to {
        return [b[p] as f32 / 255.0, b[p + 1] as f32 / 255.0, b[p + 2] as f32 / 255.0];
    }
    if (id == 0x0010 || id == 0x0013) && p + 12 <= to {
        return [
            f32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]),
            f32::from_le_bytes([b[p + 4], b[p + 5], b[p + 6], b[p + 7]]),
            f32::from_le_bytes([b[p + 8], b[p + 9], b[p + 10], b[p + 11]]),
        ];
    }
    [0.8, 0.8, 0.8]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Constructs a minimal valid 3DS binary buffer with a single triangle.
    fn make_test_3ds() -> Vec<u8> {
        let mut main = Vec::new();
        let mut editor = Vec::new();

        // Object block
        let mut obj = Vec::new();
        obj.extend(b"Box\0");

        // Triangular mesh
        let mut tri_mesh = Vec::new();

        // Vertices (0x4110): 3 vertices
        let mut vert_chunk = Vec::new();
        vert_chunk.extend(3u16.to_le_bytes());
        // v0: (0.0, 0.0, 0.0)
        vert_chunk.extend(0.0f32.to_le_bytes());
        vert_chunk.extend(0.0f32.to_le_bytes());
        vert_chunk.extend(0.0f32.to_le_bytes());
        // v1: (1.0, 0.0, 0.0)
        vert_chunk.extend(1.0f32.to_le_bytes());
        vert_chunk.extend(0.0f32.to_le_bytes());
        vert_chunk.extend(0.0f32.to_le_bytes());
        // v2: (0.0, 1.0, 0.0)
        vert_chunk.extend(0.0f32.to_le_bytes());
        vert_chunk.extend(1.0f32.to_le_bytes());
        vert_chunk.extend(0.0f32.to_le_bytes());

        tri_mesh.extend(0x4110u16.to_le_bytes());
        tri_mesh.extend(((vert_chunk.len() + 6) as u32).to_le_bytes());
        tri_mesh.extend(&vert_chunk);

        // Faces (0x4120): 1 triangle (0, 1, 2)
        let mut face_chunk = Vec::new();
        face_chunk.extend(1u16.to_le_bytes());
        face_chunk.extend(0u16.to_le_bytes());
        face_chunk.extend(1u16.to_le_bytes());
        face_chunk.extend(2u16.to_le_bytes());
        face_chunk.extend(0u16.to_le_bytes()); // flags

        tri_mesh.extend(0x4120u16.to_le_bytes());
        tri_mesh.extend(((face_chunk.len() + 6) as u32).to_le_bytes());
        tri_mesh.extend(&face_chunk);

        // Put tri_mesh into 0x4100
        obj.extend(0x4100u16.to_le_bytes());
        obj.extend(((tri_mesh.len() + 6) as u32).to_le_bytes());
        obj.extend(&tri_mesh);

        // Put obj into 0x4000
        editor.extend(0x4000u16.to_le_bytes());
        editor.extend(((obj.len() + 6) as u32).to_le_bytes());
        editor.extend(&obj);

        // Put editor into 0x3D3D
        main.extend(0x3D3Du16.to_le_bytes());
        main.extend(((editor.len() + 6) as u32).to_le_bytes());
        main.extend(&editor);

        // Main chunk 0x4D4D
        let mut file = Vec::new();
        file.extend(0x4D4Du16.to_le_bytes());
        file.extend(((main.len() + 6) as u32).to_le_bytes());
        file.extend(&main);
        file
    }

    #[test]
    fn parse_minimal_3ds() {
        let bytes = make_test_3ds();
        assert!(is_3ds(&bytes));
        let imported = read(&bytes, None, "test").expect("read 3ds failed");
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].name, "Box");
        assert_eq!(imported[0].mesh.verts.len(), 3);
        assert_eq!(imported[0].mesh.faces.len(), 1);
        assert_eq!(imported[0].mesh.faces[0], vec![0, 1, 2]);
    }

    #[test]
    fn reject_invalid_3ds() {
        assert!(!is_3ds(b"not a 3ds file"));
        assert!(read(b"not a 3ds file", None, "test").is_err());
    }
}
