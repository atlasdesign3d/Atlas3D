//! File formats. Files are Y-up (OBJ, glTF, PLY, STL as most tools write
//! them); the scene is Z-up like Blender, so we convert on the way in/out.

pub mod gif;
pub mod blend;
pub mod blockbench;
pub mod fbx;
pub mod gltf;
pub mod obj;
pub mod pcf;
pub mod ply;
pub mod prisma;
pub mod source_mdl;
pub mod stl;
pub mod threeds;

use crate::mesh::Mesh;
use crate::scene::Material;
use glam::{Mat4, Vec3};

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
            if p.is_dir() {
                subs.push(p);
            } else {
                out.push(p);
            }
        }
        stack.extend(subs);
    }
    out
}

pub const IMPORT_EXTS: [&str; 17] =
    ["obj", "stl", "ply", "gltf", "glb", "atlas", "bbmodel", "json", "fbx", "mdl", "gma", "blend", "prisma", "proj", "pobject", "pcf", "3ds"];

/// Read any supported model file.
pub fn import_path(path: &std::path::Path) -> Result<Vec<Imported>, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Imported").to_string();
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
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
