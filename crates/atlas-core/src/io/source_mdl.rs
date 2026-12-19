//! Source engine models (SFM, Garry's Mod, TF2, HL2…): `.mdl` (+ the
//! `.vvd` vertices and `.vtx` triangles next to it), materials (`.vmt` with
//! an optional `$color2` tint, `.vtf` textures decoded for later) and
//! Garry's Mod `.gma` addons, unpacked in memory.
//!
//! Source is Z-up in inches (X forward, Y left); the scene is Z-up in
//! metres (X right, Y forward), so (x, y, z) -> (-y, x, z). Bones and
//! skins are parsed for issue #1; textures for issue #3.

use super::rigged::{armature_from_joints, weights_by_name, ImportedRig, ImportedScene, Joint};
use super::Imported;
use crate::mesh::Mesh;
use glam::{Mat4, Quat, Vec3};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const INCH: f32 = 0.0254;
const MAX_BONES: usize = 4096;
const MAX_ORDER: usize = 32_000_000;
const MAX_TRIS: usize = 32_000_000;
const MAX_GMA_FILES: usize = 65536;

// ---------------------------------------------------------------- entry point

pub fn read(bytes: &[u8], dir: Option<&Path>, name: &str) -> Result<Vec<Imported>, String> {
    if bytes.starts_with(b"GMAD") {
        return read_gma(bytes, name);
    }
    let base = name.to_string();
    let load = |ext: &str| -> Option<std::borrow::Cow<'static, [u8]>> { load_beside(dir, &base, ext).map(std::borrow::Cow::Owned) };
    let vfs = DiskVfs::build(dir, &base);
    read_mdl_cow(bytes, load, &vfs, name)
}

/// A loose `.mdl` with its skeleton and per-vertex weights (issue #1).
pub fn read_rigged(bytes: &[u8], dir: Option<&Path>, name: &str) -> Result<ImportedScene, String> {
    if bytes.starts_with(b"GMAD") {
        return Ok(ImportedScene { meshes: read_gma(bytes, name)?, ..Default::default() });
    }
    let base = name.to_string();
    let load = |ext: &str| -> Option<std::borrow::Cow<'static, [u8]>> { load_beside(dir, &base, ext).map(std::borrow::Cow::Owned) };
    let vfs = DiskVfs::build(dir, &base);
    let scene = mdl_scene_cow(bytes, load, &vfs, name)?;
    let parts = scene_to_parts(&scene)?;
    let rig = mdl_rig(&scene, &parts, name);
    Ok(ImportedScene { meshes: parts.into_iter().map(|p| p.0).collect(), rigs: rig.into_iter().collect(), ..Default::default() })
}

/// `{base}.{ext}` next to the model. Phones keep file names but not always
/// their case, so a case-insensitive match is the fallback.
fn load_beside(dir: Option<&Path>, base: &str, ext: &str) -> Option<Vec<u8>> {
    let d = dir?;
    if let Ok(b) = std::fs::read(d.join(format!("{base}.{ext}"))) {
        return Some(b);
    }
    let want = format!("{base}.{ext}").to_lowercase();
    std::fs::read_dir(d).ok()?.flatten().find_map(|e| {
        if e.file_name().to_str().unwrap_or("").to_lowercase() == want { std::fs::read(e.path()).ok() } else { None }
    })
}

fn mdl_rig(scene: &MdlScene, parts: &[(Imported, usize, Vec<u32>)], name: &str) -> Option<ImportedRig> {
    if scene.bones.len() < 2 {
        return None;
    }
    let joints: Vec<Joint> = scene
        .bones
        .iter()
        .map(|b| Joint { name: b.name.clone(), parent: b.parent, head: b.world.transform_point3(Vec3::ZERO) })
        .collect();
    let armature = armature_from_joints(&joints);
    let mut skins = Vec::new();
    for (pi, (_, mi, verts)) in parts.iter().enumerate() {
        let Some(skin) = &scene.meshes[*mi].skin else { continue };
        let rows: Vec<Vec<(usize, f32)>> = verts
            .iter()
            .map(|&v| {
                let o = v as usize * 4;
                (0..4).filter_map(|k| Some((*skin.joints.get(o + k)? as usize, *skin.weights.get(o + k)?))).collect()
            })
            .collect();
        let weights = weights_by_name(&armature, &rows);
        if !weights.is_empty() {
            skins.push((pi, weights));
        }
    }
    Some(ImportedRig { name: format!("{name} Armature"), armature, skins })
}

// ---------------------------------------------------------------- checked reads

fn need(len: usize, o: usize, n: usize, what: &str) -> Result<(), String> {
    if o.checked_add(n).is_some_and(|e| e <= len) {
        Ok(())
    } else {
        Err(format!("the Source model is incomplete or corrupt ({what})"))
    }
}

fn i32_at(b: &[u8], o: usize) -> Result<i32, String> {
    need(b.len(), o, 4, "int")?;
    Ok(i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]))
}

fn u16_at(b: &[u8], o: usize) -> Result<u16, String> {
    need(b.len(), o, 2, "int")?;
    Ok(u16::from_le_bytes([b[o], b[o + 1]]))
}

fn s16_at(b: &[u8], o: usize) -> Result<i16, String> {
    need(b.len(), o, 2, "int")?;
    Ok(i16::from_le_bytes([b[o], b[o + 1]]))
}

fn f32_at(b: &[u8], o: usize) -> Result<f32, String> {
    need(b.len(), o, 4, "float")?;
    Ok(f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]))
}

fn cstr(b: &[u8], o: usize) -> String {
    if o >= b.len() {
        return String::new();
    }
    let mut e = o;
    while e < b.len() && b[e] != 0 && e - o < 512 {
        e += 1;
    }
    String::from_utf8_lossy(&b[o..e]).into_owned()
}

// ---------------------------------------------------------------- scene types

struct Bone {
    name: String,
    parent: Option<usize>,
    local: Mat4,
    world: Mat4,
}

struct MdlSkin {
    joints: Vec<u16>,
    weights: Vec<f32>,
}

struct MdlPart {
    mat: usize,
    tris: Vec<u32>,
}

struct MdlMesh {
    name: String,
    pos: Vec<f32>,
    nor: Vec<f32>,
    parts: Vec<MdlPart>,
    #[allow(dead_code)] // TODO(#3): per-vertex UVs.
    uv: Vec<f32>,
    skin: Option<MdlSkin>,
}

#[allow(dead_code)] // TODO(#3): decoded texture (RGBA) + material flags.
struct MdlTexture {
    rgba: Vec<u8>,
    w: u32,
    h: u32,
}

#[allow(dead_code)] // TODO(#3): texture, alpha mask, double-sided.
struct MdlMat {
    name: String,
    color: [f32; 4],
    texture: Option<MdlTexture>,
    normal_tex: Option<MdlTexture>,
    alpha_mask: bool,
    double_sided: bool,
}

struct MdlScene {
    meshes: Vec<MdlMesh>,
    mats: Vec<MdlMat>,
    bones: Vec<Bone>,
}

// ---------------------------------------------------------------- .mdl

#[cfg(test)]
fn read_mdl(mdl: &[u8], load: &dyn Fn(&str) -> Option<Vec<u8>>, vfs: &dyn Vfs, base: &str) -> Result<Vec<Imported>, String> {
    read_mdl_cow(mdl, |ext| load(ext).map(std::borrow::Cow::Owned), vfs, base)
}

fn read_mdl_cow<'a>(mdl: &[u8], load: impl Fn(&str) -> Option<std::borrow::Cow<'a, [u8]>>, vfs: &dyn Vfs, base: &str) -> Result<Vec<Imported>, String> {
    scene_to_imported(&mdl_scene_cow(mdl, load, vfs, base)?)
}

fn mdl_scene_cow<'a>(mdl: &[u8], load: impl Fn(&str) -> Option<std::borrow::Cow<'a, [u8]>>, vfs: &dyn Vfs, base: &str) -> Result<MdlScene, String> {
    if mdl.len() < 408 || &mdl[0..4] != b"IDST" {
        return Err("not a Source model (.mdl)".into());
    }
    let version = i32_at(mdl, 4)?;
    if !(44..=49).contains(&version) {
        return Err(format!("unsupported Source engine version {version} (reads 44-49: HL2, TF2, GMod, SFM)"));
    }
    let vvd = load("vvd");
    let vtx = ["dx90.vtx", "dx80.vtx", "sw.vtx", "vtx"].iter().find_map(|e| load(e));
    match (&vvd, &vtx) {
        (Some(_), Some(_)) => {}
        _ => {
            let missing = match (&vvd, &vtx) {
                (None, None) => format!("{base}.vvd and {base}.dx90.vtx"),
                (None, _) => format!("{base}.vvd"),
                _ => format!("{base}.dx90.vtx"),
            };
            return Err(format!("the Source model is missing its {missing} files next to the .mdl"));
        }
    }
    let (vvd, vtx) = (vvd.unwrap(), vtx.unwrap());
    build_mdl(mdl, &vvd, &vtx, vfs)
}

fn build_mdl(mdl: &[u8], vvd: &[u8], vtx: &[u8], vfs: &dyn Vfs) -> Result<MdlScene, String> {
    // --- Bones
    let num_bones = i32_at(mdl, 156)?.max(0) as usize;
    if num_bones > MAX_BONES {
        return Err("the Source model has too many bones".into());
    }
    let bone_index = i32_at(mdl, 160)?.max(0) as usize;
    const BONE_SIZE: usize = 216;
    need(mdl.len(), bone_index, num_bones * BONE_SIZE, "bones")?;
    let mut bones: Vec<Bone> = Vec::with_capacity(num_bones);
    for i in 0..num_bones {
        let o = bone_index + i * BONE_SIZE;
        let name = cstr(mdl, (o as i64 + i32_at(mdl, o)? as i64).max(0) as usize);
        let parent = i32_at(mdl, o + 4)?;
        let px = f32_at(mdl, o + 32)?;
        let py = f32_at(mdl, o + 36)?;
        let pz = f32_at(mdl, o + 40)?;
        let t = Vec3::new(-py, px, pz) * INCH;
        // The quaternion's axis turns like the positions.
        let q = Quat::from_xyzw(-f32_at(mdl, o + 48)?, f32_at(mdl, o + 44)?, f32_at(mdl, o + 52)?, f32_at(mdl, o + 56)?).normalize();
        let local = Mat4::from_scale_rotation_translation(Vec3::ONE, q, t);
        let parent = (parent >= 0 && (parent as usize) < i).then_some(parent as usize);
        let world = parent.map(|p| bones[p].world * local).unwrap_or(local);
        bones.push(Bone { name: if name.is_empty() { format!("bone{i}") } else { name }, parent, local, world });
    }
    // The skin was made on the skeleton stored in each bone's poseToBone
    // matrix; rest on the real skeleton (see the C# UseBindPose note).
    use_bind_pose(mdl, bone_index, &mut bones)?;

    // --- Vertices (.vvd), LOD 0 with its fix-ups
    if vvd.len() < 64 || &vvd[0..4] != b"IDSV" {
        return Err("the Source model's .vvd is corrupt".into());
    }
    let lod0_count = i32_at(vvd, 16)?.max(0) as usize;
    let num_fixups = i32_at(vvd, 48)?.max(0) as usize;
    let fixup_start = i32_at(vvd, 52)?.max(0) as usize;
    let vert_start = i32_at(vvd, 56)?.max(0) as usize;
    let mut order = Vec::new();
    if num_fixups > 0 {
        need(vvd.len(), fixup_start, num_fixups * 12, "vvd")?;
        for f in 0..num_fixups {
            let o = fixup_start + f * 12;
            if i32_at(vvd, o)? < 0 {
                continue;
            }
            let (src, cnt) = (i32_at(vvd, o + 4)?.max(0) as usize, i32_at(vvd, o + 8)?.max(0) as usize);
            if order.len() + cnt > MAX_ORDER {
                return Err("the Source model's .vvd is corrupt".into());
            }
            order.extend(src..src + cnt);
        }
    } else {
        if lod0_count > MAX_ORDER {
            return Err("the Source model's .vvd is corrupt".into());
        }
        order.extend(0..lod0_count);
    }

    // --- Materials
    let mut textures = Vec::new();
    let num_tex = i32_at(mdl, 204)?.max(0) as usize;
    let tex_index = i32_at(mdl, 208)?.max(0) as usize;
    for i in 0..num_tex {
        let o = tex_index + i * 64;
        if o + 64 > mdl.len() {
            break;
        }
        textures.push(cstr(mdl, (o as i64 + i32_at(mdl, o)? as i64).max(0) as usize).replace('\\', "/"));
    }
    let mut cd_paths = Vec::new();
    let num_cd = i32_at(mdl, 212)?.max(0) as usize;
    let cd_index = i32_at(mdl, 216)?.max(0) as usize;
    for i in 0..num_cd {
        if cd_index + i * 4 + 4 > mdl.len() {
            break;
        }
        cd_paths.push(cstr(mdl, i32_at(mdl, cd_index + i * 4)?.max(0) as usize).replace('\\', "/"));
    }
    let num_skin_ref = i32_at(mdl, 220)?.max(0) as usize;
    let num_skin_fam = i32_at(mdl, 224)?.max(0);
    let skin_index = i32_at(mdl, 228)?.max(0) as usize;
    let mut skin = vec![0i16; num_skin_ref];
    for (i, s) in skin.iter_mut().enumerate() {
        *s = if skin_index + i * 2 + 2 <= mdl.len() && num_skin_fam > 0 { s16_at(mdl, skin_index + i * 2)? } else { i as i16 };
    }
    let mut mats = Materials::new(textures, cd_paths, vfs);

    // --- Body parts: the first model with a mesh of each
    let num_body_parts = i32_at(mdl, 232)?.max(0) as usize;
    let body_index = i32_at(mdl, 236)?.max(0) as usize;
    if i32_at(vtx, 0)? != 7 {
        return Err("the Source model's .vtx is a version ATLAS cannot read".into());
    }
    let vtx_num_body = i32_at(vtx, 28)?.max(0) as usize;
    let vtx_body_off = i32_at(vtx, 32)?.max(0) as usize;
    let mut meshes = Vec::new();
    let mut stride = -1i32;
    for bp in 0..num_body_parts.min(vtx_num_body) {
        let bo = body_index + bp * 16;
        need(mdl.len(), bo, 16, "parts")?;
        let (num_models, model_index) = (i32_at(mdl, bo + 4)?.max(0) as usize, i32_at(mdl, bo + 12)?.max(0) as usize);
        let vbo = vtx_body_off + bp * 8;
        need(vtx.len(), vbo, 8, "vtx")?;
        let (v_num_models, v_model_off) = (i32_at(vtx, vbo)?.max(0) as usize, i32_at(vtx, vbo + 4)?.max(0) as usize);
        for mi in 0..num_models.min(v_num_models) {
            let mo = bo + model_index + mi * 148;
            need(mdl.len(), mo, 148, "model")?;
            let (num_meshes, mesh_index, vertex_index) =
                (i32_at(mdl, mo + 72)?.max(0) as usize, i32_at(mdl, mo + 76)?.max(0) as usize, i32_at(mdl, mo + 84)?.max(0) as usize);
            if num_meshes == 0 {
                continue; // an empty body group («none»)
            }
            let vmo = vbo + v_model_off + mi * 8;
            need(vtx.len(), vmo, 8, "vtx")?;
            let v_lods = i32_at(vtx, vmo)?.max(0);
            let v_lod_off = i32_at(vtx, vmo + 4)?.max(0) as usize;
            if v_lods <= 0 {
                continue;
            }
            let vlo = vmo + v_lod_off;
            need(vtx.len(), vlo, 8, "vtx")?;
            let v_num_meshes = i32_at(vtx, vlo)?.max(0) as usize;
            let v_mesh_off = i32_at(vtx, vlo + 4)?.max(0) as usize;
            let Some(mut mesh) = build_model_mesh(
                mdl,
                vvd,
                vtx,
                vert_start,
                &order,
                mo,
                mesh_index,
                vertex_index / 48,
                vlo + v_mesh_off,
                v_num_meshes.min(num_meshes),
                &skin,
                &mut mats,
                num_bones,
                &mut stride,
            )?
            else {
                continue;
            };
            mesh.name = cstr(mdl, mo);
            if num_bones <= 1 {
                mesh.skin = None;
            }
            meshes.push(mesh);
            break; // default body group only
        }
    }
    if meshes.is_empty() {
        return Err("the Source model has no meshes ATLAS can read".into());
    }
    Ok(MdlScene { meshes, mats: mats.done(), bones })
}

/// Rest the skeleton on the poseToBone matrices when they differ from the
/// default pose (the «proportion trick» in GMod/SFM characters).
fn use_bind_pose(mdl: &[u8], bone_index: usize, bones: &mut [Bone]) -> Result<(), String> {
    if bones.is_empty() {
        return Ok(());
    }
    // To scene axes: new = M·old, M maps (x, y, z) -> (-y, x, z).
    const MAP: [usize; 3] = [1, 0, 2];
    const SIGN: [f32; 3] = [-1.0, 1.0, 1.0];
    let mut bind = vec![Mat4::IDENTITY; bones.len()];
    let mut differs = false;
    for (i, bone) in bones.iter().enumerate() {
        let o = bone_index + i * 216 + 96; // matrix3x4_t poseToBone, rows
        let mut m = [0f32; 12];
        for (k, x) in m.iter_mut().enumerate() {
            *x = f32_at(mdl, o + k * 4)?;
            if !x.is_finite() {
                return Ok(());
            }
        }
        // Rotation rows must be unit and at right angles (else: not stored).
        for r in 0..3 {
            for c in r..3 {
                let d = m[r * 4] * m[c * 4] + m[r * 4 + 1] * m[c * 4 + 1] + m[r * 4 + 2] * m[c * 4 + 2];
                if (d - if r == c { 1.0 } else { 0.0 }).abs() > 0.02 {
                    return Ok(());
                }
            }
        }
        // poseToBone: model -> bone. Its inverse is the bone in the model.
        let mut rot = [0f32; 9];
        for r in 0..3 {
            for c in 0..3 {
                rot[r * 3 + c] = m[c * 4 + r];
            }
        }
        let mut t = [0f32; 3];
        for r in 0..3 {
            t[r] = -(rot[r * 3] * m[3] + rot[r * 3 + 1] * m[7] + rot[r * 3 + 2] * m[11]);
        }
        let mut w = Mat4::ZERO;
        for a in 0..3 {
            for c in 0..3 {
                w.col_mut(c)[a] = SIGN[a] * SIGN[c] * rot[MAP[a] * 3 + MAP[c]];
            }
            w.w_axis[a] = SIGN[a] * t[MAP[a]] * INCH;
        }
        w.w_axis.w = 1.0;
        bind[i] = w;
        if !differs {
            let cur: [f32; 16] = bone.world.to_cols_array();
            let got: [f32; 16] = w.to_cols_array();
            differs = cur.iter().zip(&got).enumerate().any(|(k, (&a, &b))| (a - b).abs() > if k >= 12 { 0.002 } else { 0.01 });
        }
    }
    if !differs {
        return Ok(());
    }
    for i in 0..bones.len() {
        let parent = i32_at(mdl, bone_index + i * 216 + 4)?;
        let local = if parent >= 0 && (parent as usize) < i { bind[parent as usize].inverse() * bind[i] } else { bind[i] };
        bones[i].local = local;
        bones[i].world = bind[i];
    }
    Ok(())
}

// ---------------------------------------------------------------- mesh building

#[allow(clippy::too_many_arguments)]
fn build_model_mesh(
    mdl: &[u8],
    vvd: &[u8],
    vtx: &[u8],
    vert_start: usize,
    order: &[usize],
    mo: usize,
    mesh_index: usize,
    model_first: usize,
    v_mesh_base: usize,
    v_num_meshes: usize,
    skin: &[i16],
    mats: &mut Materials,
    num_bones: usize,
    stride: &mut i32,
) -> Result<Option<MdlMesh>, String> {
    let mut remap: HashMap<usize, u32> = HashMap::new();
    let mut pos = Vec::new();
    let mut nor = Vec::new();
    let mut uv = Vec::new();
    let mut joints = Vec::new();
    let mut weights = Vec::new();
    let mut mesh = MdlMesh { name: String::new(), pos: Vec::new(), nor: Vec::new(), parts: Vec::new(), uv: Vec::new(), skin: None };
    let mut tris_total = 0usize;
    for m in 0..v_num_meshes {
        let me = mo + mesh_index + m * 116;
        need(mdl.len(), me, 116, "mesh")?;
        let (material, vertex_offset) = (i32_at(mdl, me)?, i32_at(mdl, me + 12)?.max(0) as usize);
        let vm = v_mesh_base + m * 9;
        need(vtx.len(), vm, 9, "vtx mesh")?;
        let (num_sg, sg_off) = (i32_at(vtx, vm)?.max(0) as usize, i32_at(vtx, vm + 4)?.max(0) as usize);
        if num_sg == 0 {
            continue;
        }
        let sg_base = vm + sg_off;
        if *stride < 0 {
            *stride = guess_stride(vtx, sg_base)?;
        }
        let st = *stride as usize;
        let mut tris: Vec<u32> = Vec::new();
        for g in 0..num_sg {
            let sg = sg_base + g * st;
            need(vtx.len(), sg, 25, "vtx group")?;
            let num_verts = i32_at(vtx, sg)?.max(0) as usize;
            let vert_off = i32_at(vtx, sg + 4)?.max(0) as usize;
            let num_idx = i32_at(vtx, sg + 8)?.max(0) as usize;
            let idx_off = i32_at(vtx, sg + 12)?.max(0) as usize;
            need(vtx.len(), sg + vert_off, num_verts * 9, "vtx vertices")?;
            need(vtx.len(), sg + idx_off, num_idx * 2, "vtx indices")?;
            // The strips say how the indices make triangles: lists (three
            // each) or strips (each new index one more).
            let num_strips = i32_at(vtx, sg + 16)?.max(0) as usize;
            let strip_off = i32_at(vtx, sg + 20)?.max(0) as usize;
            let strip_size = if st == 33 { 35 } else { 27 };
            let mut runs: Vec<(usize, usize, bool)> = Vec::new(); // start, count, is_strip
            if num_strips > 0 && sg + strip_off + num_strips * strip_size <= vtx.len() {
                for s in 0..num_strips {
                    let so = sg + strip_off + s * strip_size;
                    let (n, io) = (i32_at(vtx, so)?.max(0) as usize, i32_at(vtx, so + 4)?.max(0) as usize);
                    if n == 0 || io + n > num_idx {
                        continue;
                    }
                    runs.push((io, n, vtx[so + 18] & 2 != 0));
                }
            }
            if runs.is_empty() {
                runs.push((0, num_idx, false));
            }
            for (start, count, is_strip) in runs {
                let ntris = if is_strip { count.saturating_sub(2) } else { count / 3 };
                for t in 0..ntris {
                    let (k0, k1, k2) = if is_strip {
                        (start + t, start + t + if t & 1 == 0 { 1 } else { 2 }, start + t + if t & 1 == 0 { 2 } else { 1 })
                    } else {
                        (start + t * 3, start + t * 3 + 1, start + t * 3 + 2)
                    };
                    let mut corners = [0u32; 3];
                    let mut bad = false;
                    for (k, c) in [k0, k1, k2].iter().zip(&mut corners) {
                        let li = u16_at(vtx, sg + idx_off + k * 2)? as usize;
                        if li >= num_verts {
                            bad = true;
                            break;
                        }
                        let orig = u16_at(vtx, sg + vert_off + li * 9 + 4)? as usize;
                        let gi = model_first + vertex_offset + orig;
                        let vi = if gi < order.len() { order[gi] } else { gi };
                        if vert_start + (vi + 1) * 48 > vvd.len() {
                            bad = true;
                            break;
                        }
                        let idx = match remap.get(&gi) {
                            Some(&i) => i,
                            None => {
                                let i = (pos.len() / 3) as u32;
                                add_vertex(vvd, vert_start, vi, &mut pos, &mut nor, &mut uv, &mut joints, &mut weights, num_bones)?;
                                remap.insert(gi, i);
                                i
                            }
                        };
                        *c = idx;
                    }
                    if bad || corners[0] == corners[1] || corners[1] == corners[2] || corners[0] == corners[2] {
                        continue; // broken or empty
                    }
                    tris.extend(corners);
                    tris_total += 1;
                    if tris_total > MAX_TRIS {
                        return Err("the Source model has too many triangles".into());
                    }
                }
            }
        }
        if tris.is_empty() {
            continue;
        }
        let tex = if material >= 0 && (material as usize) < skin.len() { skin[material as usize] as i32 } else { material };
        mesh.parts.push(MdlPart { mat: mats.get(tex), tris });
    }
    if mesh.parts.is_empty() {
        return Ok(None);
    }
    drop_stretched(&mut mesh.parts, &pos);
    mesh.parts.retain(|p| !p.tris.is_empty());
    if mesh.parts.is_empty() {
        return Ok(None);
    }
    mesh.pos = pos;
    mesh.nor = nor;
    mesh.uv = uv;
    if num_bones > 1 {
        mesh.skin = Some(MdlSkin { joints, weights });
    }
    for part in &mut mesh.parts {
        fix_winding(&mesh.pos, &mesh.nor, &mut part.tris);
    }
    Ok(Some(mesh))
}

/// The SDK's strip group header has 25 bytes; newer branches (CS:GO, newer
/// SFM) 33. Picks the one whose offsets make sense.
fn guess_stride(vtx: &[u8], sg: usize) -> Result<i32, String> {
    for s in [25usize, 33] {
        let o = sg + s;
        let mut ok = true;
        // The first group's own data must lie in the file.
        let (nv, vo, ni, io) = (
            i32_at(vtx, sg).unwrap_or(-1),
            i32_at(vtx, sg + 4).unwrap_or(-1),
            i32_at(vtx, sg + 8).unwrap_or(-1),
            i32_at(vtx, sg + 12).unwrap_or(-1),
        );
        if nv < 0 || ni < 0 || vo < 0 || io < 0 || sg + vo as usize + nv as usize * 9 > vtx.len() || sg + io as usize + ni as usize * 2 > vtx.len() {
            ok = false;
        }
        if ok && s == 25 && o + 16 <= vtx.len() {
            // With 33-byte headers the «next» group read at +25 is nonsense.
            let (nv2, ni2) = (i32_at(vtx, o).unwrap_or(-1), i32_at(vtx, o + 8).unwrap_or(-1));
            if nv2 < 0 || ni2 < 0 || ni2 % 3 != 0 || nv2 > 65536 {
                ok = false;
            }
        }
        if ok {
            return Ok(s as i32);
        }
    }
    Ok(25)
}

#[allow(clippy::too_many_arguments)]
fn add_vertex(
    vvd: &[u8],
    vert_start: usize,
    vi: usize,
    pos: &mut Vec<f32>,
    nor: &mut Vec<f32>,
    uv: &mut Vec<f32>,
    joints: &mut Vec<u16>,
    weights: &mut Vec<f32>,
    num_bones: usize,
) -> Result<(), String> {
    let o = vert_start + vi * 48;
    need(vvd.len(), o, 48, "vertex")?;
    let (x, y, z) = (f32_at(vvd, o + 16)?, f32_at(vvd, o + 20)?, f32_at(vvd, o + 24)?);
    pos.extend([-y * INCH, x * INCH, z * INCH]);
    let (nx, ny, nz) = (f32_at(vvd, o + 28)?, f32_at(vvd, o + 32)?, f32_at(vvd, o + 36)?);
    nor.extend([-ny, nx, nz]);
    uv.extend([f32_at(vvd, o + 40)?, f32_at(vvd, o + 44)?]);
    let nb = vvd[o + 15] as usize;
    let mut w = [0f32; 4];
    let mut j = [0u16; 4];
    let mut sum = 0f32;
    for k in 0..3 {
        if k >= nb {
            continue;
        }
        let bone = vvd[o + 12 + k] as usize;
        if bone >= num_bones {
            continue;
        }
        w[k] = f32_at(vvd, o + k * 4)?;
        j[k] = bone as u16;
        sum += w[k];
    }
    if sum <= 1e-6 {
        w[0] = 1.0;
        sum = 1.0;
    }
    for k in 0..4 {
        joints.push(j[k]);
        weights.push(w[k] / sum);
    }
    Ok(())
}

/// Triangles far bigger than the model's normal ones are reading mistakes
/// (long dark slivers across the model): they go.
fn drop_stretched(parts: &mut [MdlPart], pos: &[f32]) {
    let len_sq = |a: u32, b: u32| {
        let (a, b) = (a as usize * 3, b as usize * 3);
        let dx = pos[a] - pos[b];
        let dy = pos[a + 1] - pos[b + 1];
        let dz = pos[a + 2] - pos[b + 2];
        dx * dx + dy * dy + dz * dz
    };
    let mut edges = Vec::new();
    for p in parts.iter() {
        let step = 3 * (p.tris.len() / 30000).max(1);
        let mut i = 0;
        while i + 2 < p.tris.len() {
            edges.push(len_sq(p.tris[i], p.tris[i + 1]).max(len_sq(p.tris[i + 1], p.tris[i + 2]).max(len_sq(p.tris[i], p.tris[i + 2]))));
            i += step;
        }
    }
    if edges.len() < 20 {
        return;
    }
    edges.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let limit = (edges[edges.len() / 2].sqrt() * 30.0).max(edges[edges.len() * 99 / 100].sqrt() * 3.0);
    let limit_sq = limit * limit;
    for p in parts.iter_mut() {
        let mut keep = Vec::with_capacity(p.tris.len());
        for t in p.tris.as_chunks::<3>().0 {
            if len_sq(t[0], t[1]).max(len_sq(t[1], t[2]).max(len_sq(t[0], t[2]))) > limit_sq {
                continue;
            }
            keep.extend_from_slice(t);
        }
        p.tris = keep;
    }
}

/// Every triangle with its front where its normals point.
fn fix_winding(pos: &[f32], nor: &[f32], tris: &mut [u32]) {
    for t in tris.chunks_mut(3) {
        if t.len() < 3 {
            continue;
        }
        let (a, b, c) = (t[0] as usize * 3, t[1] as usize * 3, t[2] as usize * 3);
        if c + 2 >= pos.len() || c + 2 >= nor.len() {
            continue;
        }
        let (ux, uy, uz) = (pos[b] - pos[a], pos[b + 1] - pos[a + 1], pos[b + 2] - pos[a + 2]);
        let (vx, vy, vz) = (pos[c] - pos[a], pos[c + 1] - pos[a + 1], pos[c + 2] - pos[a + 2]);
        let (fx, fy, fz) = (uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx);
        let (wx, wy, wz) = (nor[a] + nor[b] + nor[c], nor[a + 1] + nor[b + 1] + nor[c + 1], nor[a + 2] + nor[b + 2] + nor[c + 2]);
        if fx * wx + fy * wy + fz * wz < 0.0 {
            t.swap(1, 2);
        }
    }
}

fn scene_to_imported(scene: &MdlScene) -> Result<Vec<Imported>, String> {
    Ok(scene_to_parts(scene)?.into_iter().map(|p| p.0).collect())
}

/// Imported meshes with their source mesh and original vertex indices.
fn scene_to_parts(scene: &MdlScene) -> Result<Vec<(Imported, usize, Vec<u32>)>, String> {
    let mut out = Vec::new();
    let mut remap: Vec<u32> = Vec::new();
    let mut touched: Vec<usize> = Vec::new();
    for (mi, mesh) in scene.meshes.iter().enumerate() {
        let multi = mesh.parts.len() > 1;
        let nv = mesh.pos.len() / 3;
        if remap.len() < nv {
            remap.resize(nv, u32::MAX);
        }
        for part in &mesh.parts {
            let tri_n = part.tris.len() / 3;
            let mut m = Mesh {
                verts: Vec::with_capacity(nv.min(tri_n * 3)),
                faces: Vec::with_capacity(tri_n),
                smooth: true,
                ..Default::default()
            };
            let mut src = Vec::with_capacity(m.verts.capacity());
            for t in part.tris.as_chunks::<3>().0 {
                let mut f = Vec::with_capacity(3);
                for &v in t {
                    let vi = v as usize;
                    let slot = &mut remap[vi];
                    let li = if *slot != u32::MAX {
                        *slot
                    } else {
                        let id = m.verts.len() as u32;
                        m.verts.push(Vec3::new(mesh.pos[vi * 3], mesh.pos[vi * 3 + 1], mesh.pos[vi * 3 + 2]));
                        src.push(v);
                        *slot = id;
                        touched.push(vi);
                        id
                    };
                    f.push(li);
                }
                m.faces.push(f);
            }
            for &vi in &touched {
                remap[vi] = u32::MAX;
            }
            touched.clear();
            if m.faces.is_empty() {
                continue;
            }
            let mat = &scene.mats[part.mat];
            let name =
                if multi { format!("{} [{}]", mesh.name, mat.name) } else if mesh.name.is_empty() { "Mesh".into() } else { mesh.name.clone() };
            out.push((Imported { name, mesh: m, matrix: Mat4::IDENTITY, color: Some(mat.color), material: None }, mi, src));
        }
    }
    if out.is_empty() {
        return Err("the Source model has no meshes ATLAS can read".into());
    }
    Ok(out)
}

// ---------------------------------------------------------------- materials: .vmt -> $basetexture -> .vtf

trait Vfs {
    fn get(&self, key: &str) -> Option<std::borrow::Cow<'_, [u8]>>;
}

/// Files on disk: `materials/` folders above the model (addon / SFM
/// layout), a `.srcroot` hint next to the model, and the model's folder.
struct DiskVfs {
    files: HashMap<String, PathBuf>,
}

impl DiskVfs {
    fn build(dir: Option<&Path>, base: &str) -> Self {
        let mut files = HashMap::new();
        let Some(dir) = dir else { return Self { files } };
        let mut starts = vec![dir.to_path_buf()];
        let hint = dir.join(format!("{base}.srcroot"));
        if let Ok(h) = std::fs::read_to_string(&hint) {
            let h = h.trim();
            if !h.is_empty() {
                starts.push(PathBuf::from(h));
            }
        }
        let mut roots = Vec::new();
        for s in &starts {
            let mut d = Some(s.as_path());
            for _ in 0..8 {
                let Some(cur) = d else { break };
                if let Ok(rd) = std::fs::read_dir(cur) {
                    for e in rd.flatten() {
                        if e.file_name().to_str().is_some_and(|n| n.eq_ignore_ascii_case("materials")) && e.path().is_dir() {
                            roots.push(e.path());
                            break;
                        }
                    }
                }
                d = cur.parent();
            }
        }
        roots.push(dir.to_path_buf());
        for root in roots {
            Self::index(&root, &mut files);
        }
        Self { files }
    }

    fn index(root: &Path, files: &mut HashMap<String, PathBuf>) {
        let mut stack = vec![root.to_path_buf()];
        let mut seen = 0usize;
        let mut matched = 0usize;
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                seen += 1;
                if seen > 200_000 || matched > 20_000 {
                    return;
                }
                let p = e.path();
                let is_dir = match e.file_type() {
                    Ok(ft) if ft.is_dir() => true,
                    Ok(ft) if ft.is_symlink() => p.is_dir(),
                    Ok(_) => false,
                    Err(_) => p.is_dir(),
                };
                if is_dir {
                    if stack.len() < 64 {
                        stack.push(p);
                    }
                    continue;
                }
                if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vmt") || x.eq_ignore_ascii_case("vtf")) {
                    continue;
                }
                matched += 1;
                let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/").to_lowercase();
                files.entry(rel).or_insert_with(|| p.clone());
                if let Some(bare) = p.file_name().and_then(|s| s.to_str()) {
                    files.entry(format!("@{}", bare.to_lowercase())).or_insert_with(|| p.clone());
                }
            }
        }
    }
}

impl Vfs for DiskVfs {
    fn get(&self, key: &str) -> Option<std::borrow::Cow<'_, [u8]>> {
        let p = self.files.get(key)?;
        std::fs::read(p).ok().map(std::borrow::Cow::Owned)
    }
}

/// Zero-copy VFS borrowing slices from an in-memory `.gma` archive.
struct SliceVfs<'a> {
    files: HashMap<String, &'a [u8]>,
    bare: HashMap<String, &'a [u8]>,
}

impl<'a> SliceVfs<'a> {
    fn new(files: &[(String, &'a [u8])]) -> Self {
        let mut full = HashMap::with_capacity(files.len());
        let mut bare = HashMap::with_capacity(files.len());
        for &(ref n, d) in files {
            full.entry(n.to_lowercase()).or_insert(d);
            bare.entry(format!("@{}", n.rsplit('/').next().unwrap_or("").to_lowercase())).or_insert(d);
        }
        Self { files: full, bare }
    }
}

impl Vfs for SliceVfs<'_> {
    fn get(&self, key: &str) -> Option<std::borrow::Cow<'_, [u8]>> {
        self.files.get(key).or_else(|| self.bare.get(key)).copied().map(std::borrow::Cow::Borrowed)
    }
}

/// Files already in memory (unit tests).
#[cfg(test)]
struct MemVfs {
    files: HashMap<String, Vec<u8>>,
    bare: HashMap<String, Vec<u8>>,
}

#[cfg(test)]
impl MemVfs {
    fn new(files: &[(String, Vec<u8>)]) -> Self {
        let mut full = HashMap::with_capacity(files.len());
        let mut bare = HashMap::with_capacity(files.len());
        for (n, d) in files {
            full.entry(n.to_lowercase()).or_insert_with(|| d.clone());
            bare.entry(format!("@{}", n.rsplit('/').next().unwrap_or("").to_lowercase())).or_insert_with(|| d.clone());
        }
        Self { files: full, bare }
    }
}

#[cfg(test)]
impl Vfs for MemVfs {
    fn get(&self, key: &str) -> Option<std::borrow::Cow<'_, [u8]>> {
        self.files.get(key).or_else(|| self.bare.get(key)).map(|v| std::borrow::Cow::Borrowed(v.as_slice()))
    }
}

struct Materials<'a> {
    textures: Vec<String>,
    cd_paths: Vec<String>,
    vfs: &'a dyn Vfs,
    mats: Vec<MdlMat>,
    done: HashMap<i32, usize>,
}

impl<'a> Materials<'a> {
    fn new(textures: Vec<String>, cd_paths: Vec<String>, vfs: &'a dyn Vfs) -> Self {
        Self { textures, cd_paths, vfs, mats: Vec::new(), done: HashMap::new() }
    }

    fn done(self) -> Vec<MdlMat> {
        self.mats
    }

    fn find(&self, rel: &str) -> Option<std::borrow::Cow<'_, [u8]>> {
        let r = rel.replace('\\', "/").trim_start_matches('/').to_lowercase();
        if let Some(b) = self.vfs.get(&r) {
            return Some(b);
        }
        let bare = r.rsplit('/').next().unwrap_or("");
        self.vfs.get(&format!("@{bare}"))
    }

    fn get(&mut self, tex: i32) -> usize {
        if let Some(&mi) = self.done.get(&tex) {
            return mi;
        }
        let name = if tex >= 0 && (tex as usize) < self.textures.len() { self.textures[tex as usize].clone() } else { "material".into() };
        let short = name.rsplit('/').next().unwrap_or("material").to_string();
        let mut mat = MdlMat { name: short, color: [1.0, 1.0, 1.0, 1.0], texture: None, normal_tex: None, alpha_mask: false, double_sided: false };
        let mut vmt = None;
        for cd in &self.cd_paths {
            vmt = self.find(&format!("{}/{name}.vmt", cd.trim_end_matches('/')));
            if vmt.is_some() {
                break;
            }
        }
        if vmt.is_none() {
            vmt = self.find(&format!("{name}.vmt"));
        }
        let (mut base_tex, mut bump_tex) = (None, None);
        if let Some(vmt) = vmt {
            let kv = read_vmt(&String::from_utf8_lossy(&vmt));
            base_tex = kv.get("$basetexture").cloned();
            // Relief: $bumpmap / $normalmap (not «self-shadowed» ssbump,
            // which is a different kind of picture).
            let ssbump = kv.get("$ssbump").is_some_and(|v| v != "0");
            if !ssbump {
                bump_tex = kv.get("$bumpmap").or_else(|| kv.get("$normalmap")).cloned();
            }
            if kv.get("$alphatest").is_some_and(|v| v != "0") || kv.get("$translucent").is_some_and(|v| v != "0") {
                mat.alpha_mask = true;
            }
            if kv.get("$nocull").is_some_and(|v| v != "0") {
                mat.double_sided = true;
            }
            if let Some(c) = kv.get("$color2").and_then(|s| vec3(s)) {
                mat.color = [c[0], c[1], c[2], 1.0];
            }
        }
        let mut vtf = base_tex.as_deref().and_then(|b| self.find(&format!("{b}.vtf")));
        if vtf.is_none() {
            for cd in &self.cd_paths {
                vtf = self.find(&format!("{}/{name}.vtf", cd.trim_end_matches('/')));
                if vtf.is_some() {
                    break;
                }
            }
        }
        if let Some(vtf) = vtf {
            if let Some((rgba, w, h)) = vtf_to_rgba(&vtf) {
                mat.texture = Some(MdlTexture { rgba, w, h });
            }
        }
        if mat.texture.is_some() {
            if let Some(b) = bump_tex.as_deref().and_then(|x| self.find(&format!("{x}.vtf"))) {
                if let Some((mut rgba, w, h)) = vtf_to_rgba(&b) {
                    // Source draws relief «DirectX style» (green down) and
                    // keeps a shine mask in the alpha: green up, opaque.
                    for px in rgba.chunks_mut(4) {
                        px[1] = 255 - px[1];
                        px[3] = 255;
                    }
                    mat.normal_tex = Some(MdlTexture { rgba, w, h });
                }
            }
        }
        self.mats.push(mat);
        let mi = self.mats.len() - 1;
        self.done.insert(tex, mi);
        mi
    }
}

fn vec3(s: &str) -> Option<[f32; 3]> {
    let p: Vec<&str> = s.trim_matches(['[', ']', '{', '}', ' ']).split([' ', '\t']).filter(|x| !x.is_empty()).collect();
    if p.len() < 3 {
        return None;
    }
    let mut r = [0f32; 3];
    for (i, x) in r.iter_mut().enumerate() {
        *x = p[i].parse().ok()?;
    }
    Some(r)
}

/// `"key" "value"` pairs of a .vmt (lower-case keys).
fn read_vmt(text: &str) -> HashMap<String, String> {
    let mut d = HashMap::new();
    for raw in text.lines() {
        let line = raw.split("//").next().unwrap_or("");
        let mut tok = Vec::new();
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let c = b[i] as char;
            if c.is_whitespace() || c == '{' || c == '}' {
                i += 1;
                continue;
            }
            if c == '"' {
                let mut e = i + 1;
                while e < b.len() && b[e] != b'"' {
                    e += 1;
                }
                tok.push(line[i + 1..e.min(b.len())].to_string());
                i = e + 1;
            } else {
                let s = i;
                while i < b.len() && !(b[i] as char).is_whitespace() && b[i] != b'"' {
                    i += 1;
                }
                tok.push(line[s..i].to_string());
            }
        }
        if tok.len() >= 2 && tok[0].starts_with('$') {
            d.insert(tok[0].to_lowercase(), tok[1].clone());
        }
    }
    d
}

// ---------------------------------------------------------------- Valve Texture Format -> RGBA

fn vtf_u16(b: &[u8], o: usize) -> Option<u16> {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn vtf_i32(b: &[u8], o: usize) -> Option<i32> {
    b.get(o..o + 4).map(|s| i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn vtf_u32(b: &[u8], o: usize) -> Option<u32> {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// The largest picture as RGBA bytes (first frame), or `None`.
fn vtf_to_rgba(b: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    if b.len() < 64 || &b[0..3] != b"VTF" {
        return None;
    }
    let (major, minor) = (vtf_i32(b, 4)?, vtf_i32(b, 8)?);
    let header_size = vtf_i32(b, 12)?.max(0) as usize;
    let (w, h) = (vtf_u16(b, 16)? as usize, vtf_u16(b, 18)? as usize);
    let flags = vtf_u32(b, 20)?;
    let frames = vtf_u16(b, 24)?.max(1) as usize;
    let fmt = vtf_i32(b, 52)?;
    let mips = b.get(56).copied().unwrap_or(1).max(1) as usize;
    let low_fmt = vtf_i32(b, 57)?;
    let (low_w, low_h) = (b.get(61).copied().unwrap_or(0) as usize, b.get(62).copied().unwrap_or(0) as usize);
    let depth = if major == 7 && minor >= 2 { vtf_u16(b, 63)?.max(1) as usize } else { 1 };
    let faces = if flags & 0x4000 != 0 { 6 } else { 1 };
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return None;
    }
    let mut data_off = None;
    if major == 7 && minor >= 3 && b.len() >= 80 {
        let num_res = vtf_i32(b, 68)?.max(0) as usize;
        for i in 0..num_res {
            let o = 80 + i * 8;
            if o + 8 > b.len() {
                break;
            }
            if b[o] == 0x30 && b[o + 1] == 0 && b[o + 2] == 0 {
                data_off = Some(vtf_i32(b, o + 4)?.max(0) as usize);
            }
        }
    }
    let thumb = if low_fmt >= 0 && low_w > 0 && low_h > 0 { vtf_size(low_fmt, low_w, low_h)? } else { 0 };
    let mut off = data_off.unwrap_or(header_size + thumb) as i64;
    // Mips go from the smallest to the largest: skip the small ones.
    for m in (1..mips).rev() {
        let (mw, mh) = (w.max(1) >> m.min(31), h.max(1) >> m.min(31));
        let (mw, mh) = (mw.max(1), mh.max(1));
        off += vtf_size(fmt, mw, mh)? as i64 * frames as i64 * faces as i64 * (depth >> m.min(31)).max(1) as i64;
    }
    let size = vtf_size(fmt, w, h)? as i64;
    if size <= 0 || off < 0 || off + size > b.len() as i64 {
        return None;
    }
    vtf_decode(b, off as usize, fmt, w, h).map(|px| (px, w as u32, h as u32))
}

fn vtf_size(fmt: i32, w: usize, h: usize) -> Option<usize> {
    let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
    Some(match fmt {
        13 | 20 => bw * bh * 8,   // DXT1
        14 | 15 => bw * bh * 16,  // DXT3, DXT5
        0 | 1 | 11 | 12 | 16 => w * h * 4,
        2 | 3 => w * h * 3,
        4 | 17 | 21 | 6 => w * h * 2,
        5 | 8 => w * h,
        24 => w * h * 8, // RGBA16161616F (sized, not decoded)
        _ => return None,
    })
}

fn vtf_decode(b: &[u8], o: usize, fmt: i32, w: usize, h: usize) -> Option<Vec<u8>> {
    let px_at = |o: usize, i: usize, n: usize| -> Option<&[u8]> { b.get(o + i * n..o + i * n + n) };
    let mut px = vec![0u8; w * h * 4];
    match fmt {
        13..=15 => {
            vtf_dxt(b, o, fmt, w, h, &mut px)?;
            return Some(px);
        }
        20 => {
            vtf_dxt(b, o, 13, w, h, &mut px)?;
            return Some(px);
        }
        0 => {
            px.copy_from_slice(b.get(o..o + w * h * 4)?);
        }
        1 => {
            for (i, d) in px.chunks_mut(4).enumerate() {
                let s = px_at(o, i, 4)?;
                d.copy_from_slice(&[s[3], s[2], s[1], s[0]]);
            }
        }
        11 => {
            for (i, d) in px.chunks_mut(4).enumerate() {
                let s = px_at(o, i, 4)?;
                d.copy_from_slice(&[s[1], s[2], s[3], s[0]]);
            }
        }
        12 => {
            for (i, d) in px.chunks_mut(4).enumerate() {
                let s = px_at(o, i, 4)?;
                d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
            }
        }
        16 => {
            for (i, d) in px.chunks_mut(4).enumerate() {
                let s = px_at(o, i, 4)?;
                d.copy_from_slice(&[s[2], s[1], s[0], 255]);
            }
        }
        2 => {
            for (i, d) in px.chunks_mut(4).enumerate() {
                let s = px_at(o, i, 3)?;
                d.copy_from_slice(&[s[0], s[1], s[2], 255]);
            }
        }
        3 => {
            for (i, d) in px.chunks_mut(4).enumerate() {
                let s = px_at(o, i, 3)?;
                d.copy_from_slice(&[s[2], s[1], s[0], 255]);
            }
        }
        5 => {
            for (i, d) in px.chunks_mut(4).enumerate() {
                let v = *px_at(o, i, 1)?.first()?;
                d.copy_from_slice(&[v, v, v, 255]);
            }
        }
        8 => {
            for (i, d) in px.chunks_mut(4).enumerate() {
                d.copy_from_slice(&[255, 255, 255, *px_at(o, i, 1)?.first()?]);
            }
        }
        6 => {
            for (i, d) in px.chunks_mut(4).enumerate() {
                let s = px_at(o, i, 2)?;
                d.copy_from_slice(&[s[0], s[0], s[0], s[1]]);
            }
        }
        4 | 17 => {
            for (i, d) in px.chunks_mut(4).enumerate() {
                let s = px_at(o, i, 2)?;
                let v = s[0] as u16 | ((s[1] as u16) << 8);
                let (r5, g6, b5) = ((((v >> 11) & 31) * 255 / 31) as u8, (((v >> 5) & 63) * 255 / 63) as u8, ((v & 31) * 255 / 31) as u8);
                let rgba = if fmt == 4 { [r5, g6, b5, 255] } else { [b5, g6, r5, 255] };
                d.copy_from_slice(&rgba);
            }
        }
        _ => return None,
    }
    Some(px)
}

fn vtf_color565(c: u16, o: &mut [u8]) {
    o[0] = (((c >> 11) & 31) * 255 / 31) as u8;
    o[1] = (((c >> 5) & 63) * 255 / 63) as u8;
    o[2] = ((c & 31) * 255 / 31) as u8;
    o[3] = 255;
}

fn vtf_dxt(b: &[u8], o: usize, fmt: i32, w: usize, h: usize, px: &mut [u8]) -> Option<()> {
    let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
    let block = if fmt == 13 { 8 } else { 16 };
    if o + bw * bh * block > b.len() {
        return None;
    }
    let mut pal = [0u8; 16];
    let mut alpha = [255u8; 16];
    for by in 0..bh {
        for bx in 0..bw {
            let p = o + (by * bw + bx) * block;
            let cp = if fmt == 13 { p } else { p + 8 };
            alpha.fill(255);
            if fmt == 14 {
                for (k, a) in alpha.iter_mut().enumerate() {
                    *a = ((b[p + k / 2] >> ((k & 1) * 4)) & 15) * 17;
                }
            } else if fmt == 15 {
                let (a0, a1) = (b[p] as u16, b[p + 1] as u16);
                let mut bits = 0u64;
                for k in 0..6 {
                    bits |= (b[p + 2 + k] as u64) << (8 * k);
                }
                let mut av = [0u16; 8];
                av[0] = a0;
                av[1] = a1;
                if a0 > a1 {
                    for k in 1..7 {
                        av[k + 1] = ((7 - k as u16) * a0 + k as u16 * a1) / 7;
                    }
                } else {
                    for k in 1..5 {
                        av[k + 1] = ((5 - k as u16) * a0 + k as u16 * a1) / 5;
                    }
                    av[6] = 0;
                    av[7] = 255;
                }
                for (k, a) in alpha.iter_mut().enumerate() {
                    *a = av[((bits >> (3 * k)) & 7) as usize] as u8;
                }
            }
            let c0 = b[cp] as u16 | ((b[cp + 1] as u16) << 8);
            let c1 = b[cp + 2] as u16 | ((b[cp + 3] as u16) << 8);
            vtf_color565(c0, &mut pal[0..4]);
            vtf_color565(c1, &mut pal[4..8]);
            if c0 > c1 || fmt != 13 {
                for k in 0..3 {
                    pal[8 + k] = ((2 * pal[k] as u16 + pal[4 + k] as u16) / 3) as u8;
                    pal[12 + k] = ((pal[k] as u16 + 2 * pal[4 + k] as u16) / 3) as u8;
                }
                pal[11] = 255;
                pal[15] = 255;
            } else {
                for k in 0..3 {
                    pal[8 + k] = ((pal[k] as u16 + pal[4 + k] as u16) / 2) as u8;
                    pal[12 + k] = 0;
                }
                pal[11] = 255;
                pal[15] = 0; // transparent black
            }
            let idx = b[cp + 4] as u32 | ((b[cp + 5] as u32) << 8) | ((b[cp + 6] as u32) << 16) | ((b[cp + 7] as u32) << 24);
            for (k, &a) in alpha.iter().enumerate() {
                let (x, y) = (bx * 4 + (k & 3), by * 4 + (k >> 2));
                if x >= w || y >= h {
                    continue;
                }
                let ci = (((idx >> (2 * k)) & 3) * 4) as usize;
                let d = (y * w + x) * 4;
                px[d..d + 3].copy_from_slice(&pal[ci..ci + 3]);
                px[d + 3] = if fmt == 13 { pal[ci + 3] } else { a };
            }
        }
    }
    Some(())
}

// ---------------------------------------------------------------- Garry's Mod addons (.gma)

fn read_gma(gma: &[u8], _name: &str) -> Result<Vec<Imported>, String> {
    let files = unpack_gma_slices(gma)?;
    // The main model: the biggest .mdl (characters are bigger than their
    // arms, gibs or props).
    let mut best: Option<usize> = None;
    let mut best_size = -1i64;
    for (i, (name, data)) in files.iter().enumerate() {
        if !(name.len() >= 4 && name.as_bytes()[name.len() - 4..].eq_ignore_ascii_case(b".mdl")) {
            continue;
        }
        let n = name.to_lowercase();
        let mut s = data.len() as i64;
        if n.contains("_arms") || n.rsplit('/').next().unwrap_or("").starts_with("c_") || n.contains("gib") {
            s /= 4;
        }
        if s > best_size {
            best_size = s;
            best = Some(i);
        }
    }
    let Some(bi) = best else { return Err("the .gma has no Source model".into()) };
    let base = files[bi].0.rsplit('/').next().unwrap_or("model").trim_end_matches(".mdl").trim_end_matches(".MDL").to_string();
    let load = |ext: &str| -> Option<std::borrow::Cow<'_, [u8]>> {
        let want = format!("{base}.{ext}");
        files
            .iter()
            .find(|(n, _)| n.rsplit('/').next().unwrap_or("").eq_ignore_ascii_case(&want))
            .map(|&(_, d)| std::borrow::Cow::Borrowed(d))
    };
    let vfs = SliceVfs::new(&files);
    read_mdl_cow(files[bi].1, load, &vfs, &base)
}

fn unpack_gma_slices(gma: &[u8]) -> Result<Vec<(String, &[u8])>, String> {
    if gma.len() < 4 || &gma[0..4] != b"GMAD" {
        return Err("not a Garry's Mod addon (.gma)".into());
    }
    let mut p = 4;
    let ver = *gma.get(p).ok_or_else(|| "the .gma is truncated".to_string())?;
    p += 1 + 8 + 8; // version, steam id, time stamp
    if ver > 1 {
        // Required-content list: strings until an empty one.
        loop {
            if gma_str(gma, &mut p)?.is_empty() {
                break;
            }
        }
    }
    for _ in 0..3 {
        gma_str(gma, &mut p)?; // name, description, author
    }
    p += 4; // addon version
    let mut names = Vec::new();
    let mut sizes = Vec::new();
    while p + 4 <= gma.len() {
        let num = i32::from_le_bytes(gma[p..p + 4].try_into().unwrap());
        p += 4;
        if num == 0 {
            break;
        }
        names.push(gma_str(gma, &mut p)?);
        if p + 12 > gma.len() {
            return Err("the .gma is truncated".into());
        }
        sizes.push(i64::from_le_bytes(gma[p..p + 8].try_into().unwrap()));
        p += 8 + 4; // size, crc
        if names.len() > MAX_GMA_FILES {
            return Err("the .gma has too many files".into());
        }
    }
    let mut out = Vec::with_capacity(names.len());
    for (name, size) in names.into_iter().zip(sizes) {
        if size < 0 || p + size as usize > gma.len() {
            break;
        }
        let rel = if name.contains('\\') { name.replace('\\', "/") } else { name };
        if !rel.contains("..") && !rel.starts_with('/') {
            out.push((rel, &gma[p..p + size as usize]));
        }
        p += size as usize;
    }
    Ok(out)
}

#[cfg(test)]
fn unpack_gma(gma: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    Ok(unpack_gma_slices(gma)?.into_iter().map(|(n, d)| (n, d.to_vec())).collect())
}

fn gma_str(gma: &[u8], p: &mut usize) -> Result<String, String> {
    let mut e = *p;
    while e < gma.len() && gma[e] != 0 {
        e += 1;
    }
    if e >= gma.len() {
        return Err("the .gma is truncated".into());
    }
    let s = String::from_utf8_lossy(&gma[*p..e]).into_owned();
    *p = e + 1;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_i32(b: &mut [u8], o: usize, v: i32) {
        b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put_i16(b: &mut [u8], o: usize, v: i16) {
        b[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
    fn put_f32(b: &mut [u8], o: usize, v: f32) {
        b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// Minimal v48 MDL: 1 bone, 1 texture, 1 body part with 1 mesh.
    fn test_mdl() -> Vec<u8> {
        let mut b = vec![0u8; 1024];
        b[0..4].copy_from_slice(b"IDST");
        put_i32(&mut b, 4, 48);
        b[12..20].copy_from_slice(b"test.mdl");
        put_i32(&mut b, 156, 1);
        put_i32(&mut b, 160, 408);
        put_i32(&mut b, 408, 216); // bone name (relative)
        put_i32(&mut b, 412, -1); // parent
        put_f32(&mut b, 464, 1.0); // identity rotation
        for r in 0..3 {
            put_f32(&mut b, 504 + r * 16, 1.0); // identity poseToBone
        }
        b[624..629].copy_from_slice(b"root\0");
        put_i32(&mut b, 204, 1);
        put_i32(&mut b, 208, 640);
        put_i32(&mut b, 640, 64);
        b[704..712].copy_from_slice(b"testmat\0");
        put_i32(&mut b, 220, 1);
        put_i32(&mut b, 224, 1);
        put_i32(&mut b, 228, 720);
        put_i16(&mut b, 720, 0);
        put_i32(&mut b, 232, 1);
        put_i32(&mut b, 236, 728);
        put_i32(&mut b, 732, 1);
        put_i32(&mut b, 740, 16);
        b[744..754].copy_from_slice(b"bodymodel\0");
        put_i32(&mut b, 744 + 72, 1);
        put_i32(&mut b, 744 + 76, 148);
        put_i32(&mut b, 744 + 84, 0);
        put_i32(&mut b, 892, 0);
        put_i32(&mut b, 904, 0);
        b
    }

    /// 3 vertices: a 1 m triangle in the Source XY plane.
    fn test_vvd() -> Vec<u8> {
        let mut b = vec![0u8; 64 + 3 * 48];
        b[0..4].copy_from_slice(b"IDSV");
        put_i32(&mut b, 16, 3);
        put_i32(&mut b, 56, 64);
        let vp = [[0.0f32, 0.0, 0.0], [39.37, 0.0, 0.0], [0.0, 39.37, 0.0]];
        let vu = [[0.0f32, 0.0], [1.0, 0.0], [0.0, 1.0]];
        for (i, (p, t)) in vp.iter().zip(&vu).enumerate() {
            let o = 64 + i * 48;
            put_f32(&mut b, o, 1.0);
            b[o + 15] = 1;
            for (k, &c) in p.iter().enumerate() {
                put_f32(&mut b, o + 16 + k * 4, c);
            }
            put_f32(&mut b, o + 36, 1.0); // normal +Z
            put_f32(&mut b, o + 40, t[0]);
            put_f32(&mut b, o + 44, t[1]);
        }
        b
    }

    /// One strip group (25-byte headers), one triangle list.
    fn test_vtx() -> Vec<u8> {
        let mut b = vec![0u8; 154];
        put_i32(&mut b, 0, 7);
        put_i32(&mut b, 28, 1);
        put_i32(&mut b, 32, 36);
        put_i32(&mut b, 36, 1);
        put_i32(&mut b, 40, 8);
        put_i32(&mut b, 44, 1);
        put_i32(&mut b, 48, 8);
        put_i32(&mut b, 52, 1);
        put_i32(&mut b, 56, 8);
        put_i32(&mut b, 60, 1);
        put_i32(&mut b, 64, 9);
        put_i32(&mut b, 69, 3);
        put_i32(&mut b, 73, 25);
        put_i32(&mut b, 77, 3);
        put_i32(&mut b, 81, 52);
        put_i32(&mut b, 85, 1);
        put_i32(&mut b, 89, 58);
        for i in 0..3u16 {
            let o = 94 + i as usize * 9;
            b[o + 4..o + 6].copy_from_slice(&i.to_le_bytes());
        }
        for i in 0..3u16 {
            let o = 121 + i as usize * 2;
            b[o..o + 2].copy_from_slice(&i.to_le_bytes());
        }
        put_i32(&mut b, 127, 3);
        put_i32(&mut b, 131, 0);
        b
    }

    const TEST_VMT: &str = "\"VertexLitGeneric\"\n{\n\t\"$basetexture\" \"models/test_diff\"\n\t\"$color2\" \"[1 0 0]\"\n\t// a comment\n\t$nocull 1\n}\n";

    fn mem_vfs() -> MemVfs {
        MemVfs::new(&[("testmat.vmt".to_string(), TEST_VMT.as_bytes().to_vec())])
    }

    #[test]
    fn mdl_triangle() {
        let (mdl, vvd, vtx) = (test_mdl(), test_vvd(), test_vtx());
        let load = |ext: &str| -> Option<Vec<u8>> {
            match ext {
                "vvd" => Some(vvd.clone()),
                "dx90.vtx" => Some(vtx.clone()),
                _ => None,
            }
        };
        let scene = build_mdl(&mdl, &load("vvd").unwrap(), &load("dx90.vtx").unwrap(), &mem_vfs()).unwrap();
        assert_eq!(scene.bones.len(), 1);
        assert_eq!(scene.bones[0].name, "root");
        assert_eq!(scene.bones[0].world, Mat4::IDENTITY);
        assert_eq!(scene.meshes.len(), 1);
        assert_eq!(scene.meshes[0].uv, vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
        assert!(scene.meshes[0].skin.is_none()); // a single bone stays rigid
        let out = scene_to_imported(&scene).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "bodymodel");
        assert_eq!(out[0].color, Some([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(out[0].matrix, Mat4::IDENTITY);
        let m = &out[0].mesh;
        assert_eq!(m.faces.len(), 1);
        assert_eq!(m.verts.len(), 3);
        let n = m.face_normal(&m.faces[0]);
        assert!((n - Vec3::Z).length() < 1e-5, "{n}");
        let (lo, hi) = m.bounds().unwrap();
        assert!((lo - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-3, "{lo}");
        assert!((hi - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-3, "{hi}");
    }

    #[test]
    fn mdl_rejects() {
        let (mdl, vvd, vtx) = (test_mdl(), test_vvd(), test_vtx());
        let load = |ext: &str| -> Option<Vec<u8>> {
            match ext {
                "vvd" => Some(vvd.clone()),
                "dx90.vtx" => Some(vtx.clone()),
                _ => None,
            }
        };
        assert!(read_mdl(b"junk", &load, &mem_vfs(), "t").is_err());
        let mut bad_ver = mdl.clone();
        put_i32(&mut bad_ver, 4, 53);
        assert!(read_mdl(&bad_ver, &load, &mem_vfs(), "t").is_err());
        let no_sib = |_: &str| -> Option<Vec<u8>> { None };
        assert!(read_mdl(&mdl, &no_sib, &mem_vfs(), "t").is_err());
        let mut bad_vtx = vtx.clone();
        put_i32(&mut bad_vtx, 0, 6);
        let load_bad = |ext: &str| -> Option<Vec<u8>> {
            match ext {
                "vvd" => Some(vvd.clone()),
                "dx90.vtx" => Some(bad_vtx.clone()),
                _ => None,
            }
        };
        assert!(read_mdl(&mdl, &load_bad, &mem_vfs(), "t").is_err());
        assert!(read_mdl(&mdl[..100], &load, &mem_vfs(), "t").is_err());
    }

    #[test]
    fn vmt_keys() {
        let kv = read_vmt(TEST_VMT);
        assert_eq!(kv.get("$basetexture").map(|s| s.as_str()), Some("models/test_diff"));
        assert_eq!(kv.get("$color2").map(|s| s.as_str()), Some("[1 0 0]"));
        assert_eq!(kv.get("$nocull").map(|s| s.as_str()), Some("1"));
        assert_eq!(vec3("[1 0 0]"), Some([1.0, 0.0, 0.0]));
        assert_eq!(vec3("{0.5 0.25 1}"), Some([0.5, 0.25, 1.0]));
        assert_eq!(vec3("nope"), None);
    }

    fn vtf_head(fmt: i32, w: u16, h: u16) -> Vec<u8> {
        let mut b = vec![0u8; 80];
        b[0..4].copy_from_slice(b"VTF\0");
        put_i32(&mut b, 4, 7);
        put_i32(&mut b, 8, 4);
        put_i32(&mut b, 12, 80);
        b[16..18].copy_from_slice(&w.to_le_bytes());
        b[18..20].copy_from_slice(&h.to_le_bytes());
        b[24..26].copy_from_slice(&1u16.to_le_bytes());
        put_i32(&mut b, 52, fmt);
        b[56] = 1;
        put_i32(&mut b, 57, -1);
        put_i32(&mut b, 68, 0);
        b
    }

    #[test]
    fn vtf_rgba8888() {
        let mut b = vtf_head(0, 2, 2);
        b.extend([10u8, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160]);
        let (px, w, h) = vtf_to_rgba(&b).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(px, vec![10u8, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160]);
    }

    #[test]
    fn vtf_dxt1() {
        let mut b = vtf_head(13, 8, 4);
        // Block 0: white (all index 0); block 1: transparent (c0 < c1, all 3).
        b.extend([0xFFu8, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        b.extend([0x00u8, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        let (px, w, h) = vtf_to_rgba(&b).unwrap();
        assert_eq!((w, h), (8, 4));
        assert_eq!(&px[0..4], &[255, 255, 255, 255]);
        assert_eq!(&px[16..20], &[0, 0, 0, 0]);
    }

    #[test]
    fn vtf_rejects() {
        assert!(vtf_to_rgba(b"junk").is_none());
        let mut b = vtf_head(0, 2, 2);
        assert!(vtf_to_rgba(&b).is_none()); // truncated pixels
        b.extend([0u8; 16]);
        put_i32(&mut b, 52, 99); // unknown format
        assert!(vtf_to_rgba(&b).is_none());
    }

    fn test_gma(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = b"GMAD".to_vec();
        b.push(1);
        b.extend([0u8; 16]);
        b.extend(b"Test\0Desc\0Author\0");
        b.extend(1u32.to_le_bytes());
        for (i, (name, data)) in files.iter().enumerate() {
            b.extend((i as i32 + 1).to_le_bytes());
            b.extend(name.as_bytes());
            b.push(0);
            b.extend((data.len() as i64).to_le_bytes());
            b.extend(0u32.to_le_bytes());
        }
        b.extend(0i32.to_le_bytes());
        for (_, data) in files {
            b.extend(*data);
        }
        b
    }

    #[test]
    fn gma_unpacks_and_imports() {
        let (mdl, vvd, vtx) = (test_mdl(), test_vvd(), test_vtx());
        let gma = test_gma(&[
            ("models/test.mdl", &mdl),
            ("models/test.vvd", &vvd),
            ("models/test.dx90.vtx", &vtx),
            ("materials/testmat.vmt", TEST_VMT.as_bytes()),
            ("models\\..\\evil.txt", b"no"),
            ("/abs.txt", b"no"),
        ]);
        let files = unpack_gma(&gma).unwrap();
        assert_eq!(files.len(), 4); // traversal entries skipped
        let out = read(&gma, None, "addon").unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "bodymodel");
        assert_eq!(out[0].color, Some([1.0, 0.0, 0.0, 1.0]));
        // No .mdl inside.
        let empty = test_gma(&[("readme.txt", b"hi")]);
        assert!(read(&empty, None, "addon").is_err());
    }

    #[test]
    fn skeleton_and_weights_become_a_rig() {
        let bone = |name: &str, parent, z: f32| Bone {
            name: name.into(),
            parent,
            local: Mat4::IDENTITY,
            world: Mat4::from_translation(Vec3::new(0.0, 0.0, z)),
        };
        let scene = MdlScene {
            meshes: vec![MdlMesh {
                name: "body".into(),
                pos: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
                nor: Vec::new(),
                parts: vec![MdlPart { mat: 0, tris: vec![2, 1, 0] }],
                uv: Vec::new(),
                skin: Some(MdlSkin { joints: vec![0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0], weights: vec![1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0] }),
            }],
            mats: vec![MdlMat { name: "m".into(), color: [1.0; 4], texture: None, normal_tex: None, alpha_mask: false, double_sided: false }],
            bones: vec![bone("pelvis", None, 0.0), bone("spine", Some(0), 1.0)],
        };
        let parts = scene_to_parts(&scene).unwrap();
        let rig = mdl_rig(&scene, &parts, "guy").unwrap();
        assert_eq!(rig.armature.bones.len(), 2);
        assert_eq!(rig.armature.bones[1].parent, Some(0));
        assert!(rig.armature.bones[0].tail.abs_diff_eq(Vec3::Z, 1e-6));
        // Mesh verts are re-ordered by first use (2, 1, 0).
        let (_, w) = &rig.skins[0];
        assert_eq!(w["spine"], vec![1.0, 0.5, 0.0]);
        assert_eq!(w["pelvis"], vec![0.0, 0.5, 1.0]);
    }

}
