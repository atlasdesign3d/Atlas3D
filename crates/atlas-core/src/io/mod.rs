//! File formats. Files are Y-up (OBJ, glTF, PLY, STL as most tools write
//! them); the scene is Z-up like Blender, so we convert on the way in/out.

pub mod gltf;
pub mod obj;
pub mod pcf;
pub mod ply;
pub mod stl;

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

pub const IMPORT_EXTS: [&str; 7] = ["obj", "stl", "ply", "gltf", "glb", "atlas", "pcf"];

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
        _ => Err(format!("unsupported format: .{ext}")),
    }?;
    if out.is_empty() {
        return Err("the file has no meshes".into());
    }
    Ok(out)
}
