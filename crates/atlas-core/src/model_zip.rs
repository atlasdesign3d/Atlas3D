//! Models that arrive packed in a `.zip` (GLB, FBX, OBJ + MTL + textures…,
//! as many sites hand them out). The zip is unpacked into its own folder and
//! the main model inside is imported from there, so its textures are found
//! next to it. A zip with a `scene.atlas` is a project backup instead and
//! goes through [`crate::backup_import`].

use std::path::{Path, PathBuf};

use crate::backup_import::{read_zip, safe_components, Limits};

/// Model formats, the best main model first (a scene format before the
/// loose meshes it may also include). `json` last: many zips carry other JSON.
const MAIN_ORDER: [&str; 15] =
    ["prisma", "glb", "gltf", "fbx", "mdl", "gma", "bbmodel", "blend", "obj", "3ds", "ply", "stl", "proj", "pobject", "json"];

fn ext_rank(name: &str) -> Option<usize> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    MAIN_ORDER.iter().position(|&e| e == ext)
}

/// macOS metadata folders and hidden files are never the model.
fn is_junk(name: &str) -> bool {
    name.split('/').any(|c| c == "__MACOSX" || c.starts_with('.'))
}

fn is_scene_file(name: &str) -> bool {
    let file = name.rsplit('/').next().unwrap_or(name);
    name.matches('/').count() <= 2 && (file == "scene.atlas" || file == "scene.json")
}

/// The entry that should be imported: best format, then the shallowest
/// path, then the biggest file.
fn pick_main(entries: &[(String, Vec<u8>)]) -> Option<usize> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, (n, _))| !is_junk(n))
        .filter_map(|(i, (n, b))| ext_rank(n).map(|r| (i, r, n.matches('/').count(), b.len())))
        .min_by(|a, b| a.1.cmp(&b.1).then(a.2.cmp(&b.2)).then(b.3.cmp(&a.3)))
        .map(|(i, ..)| i)
}

/// Whether the zip is an ATLAS project backup (it has a scene file).
pub fn is_project_backup(data: &[u8]) -> bool {
    crate::backup_import::verify_zip_entries(data, &Limits::default())
        .is_ok_and(|names| names.iter().any(|n| is_scene_file(n)))
}

/// Unpacks the zip into a new folder under `dest_root` (named after
/// `stem`, never replacing one) and returns the path of its main model.
pub fn unpack(data: &[u8], dest_root: &Path, stem: &str) -> Result<PathBuf, String> {
    let entries = read_zip(data, &Limits::default())?;
    let main = pick_main(&entries).ok_or("the .zip has no 3D model inside (GLB, glTF, FBX, OBJ, STL, PLY…)")?;
    let stem = crate::projects::clean_project_name(stem);
    let stem = if stem.trim().is_empty() { "model".to_string() } else { stem };
    std::fs::create_dir_all(dest_root).map_err(|e| e.to_string())?;
    let mut dir = dest_root.join(&stem);
    for i in 2.. {
        if !dir.exists() {
            break;
        }
        dir = dest_root.join(format!("{stem} {i}"));
    }
    let mut main_path = None;
    for (i, (name, bytes)) in entries.iter().enumerate() {
        if is_junk(name) {
            continue;
        }
        let parts = safe_components(name).ok_or("unsafe path in the .zip")?;
        let mut out = dir.clone();
        out.extend(&parts);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&out, bytes).map_err(|e| format!("{name}: {e}"))?;
        if i == main {
            main_path = Some(out);
        }
    }
    main_path.ok_or_else(|| "the .zip has no 3D model inside".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal stored zip (no compression).
    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in files {
            let off = out.len() as u32;
            let crc = crate::backup_import::crc32(data);
            let mut h = Vec::new();
            h.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            h.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            h.extend_from_slice(&crc.to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&h);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&off.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_off = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    #[test]
    fn obj_zip_unpacks_with_its_textures_and_imports() {
        let obj = b"mtllib cube.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl m\nf 1 2 3\n";
        let mtl = b"newmtl m\nmap_Kd textures/a.png\n";
        let z = zip(&[
            ("pack/cube.obj", obj),
            ("pack/cube.mtl", mtl),
            ("pack/textures/a.png", b"png"),
            ("__MACOSX/pack/._cube.obj", b"junk"),
            ("pack/readme.txt", b"hi"),
        ]);
        assert!(!is_project_backup(&z));
        let root = std::env::temp_dir().join(format!("atlas_model_zip_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let main = unpack(&z, &root, "Cube").unwrap();
        assert!(main.ends_with("Cube/pack/cube.obj"), "{main:?}");
        assert!(root.join("Cube/pack/textures/a.png").exists());
        assert!(!root.join("Cube/__MACOSX").exists());
        let meshes = crate::io::import_path(&main).unwrap();
        assert_eq!(meshes.len(), 1);
        // A second zip with the same name never replaces the first.
        let again = unpack(&z, &root, "Cube").unwrap();
        assert!(again.starts_with(root.join("Cube 2")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn best_model_is_chosen_and_backups_are_recognised() {
        let entries: Vec<(String, Vec<u8>)> = vec![
            ("a/model.obj".into(), vec![0; 10]),
            ("a/model.glb".into(), vec![0; 5]),
            ("a/data.json".into(), vec![0; 50]),
        ];
        assert_eq!(pick_main(&entries), Some(1));
        let none: Vec<(String, Vec<u8>)> = vec![("a/readme.txt".into(), vec![1])];
        assert_eq!(pick_main(&none), None);
        assert!(is_project_backup(&zip(&[("Proj/scene.atlas", b"x")])));
        let root = std::env::temp_dir().join(format!("atlas_model_zip_none_{}", std::process::id()));
        assert!(unpack(&zip(&[("readme.txt", b"x")]), &root, "x").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
