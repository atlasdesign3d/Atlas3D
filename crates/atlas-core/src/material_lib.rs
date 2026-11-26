//! Portable reusable materials, including embedded maps.
use crate::scene::Material;
use serde::{Deserialize, Serialize};
use std::path::Path;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedMaterial {
    pub name: String,
    pub material: Material,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaterialLibrary {
    pub materials: Vec<SavedMaterial>,
}
impl MaterialLibrary {
    pub fn load_from_path(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        let temp = path.with_extension("tmp");
        std::fs::write(&temp, json).map_err(|e| e.to_string())?;
        std::fs::rename(temp, path).map_err(|e| e.to_string())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn library_keeps_maps_and_surface() {
        let mut material = Material {
            pure_emission: true,
            uv_transform: [2., 3., 0.2, 0.4],
            ..Default::default()
        };
        material.normal_tex.embed_force(b"map", "image/png");
        let lib = MaterialLibrary {
            materials: vec![SavedMaterial {
                name: "Saved".into(),
                material,
            }],
        };
        let loaded: MaterialLibrary =
            serde_json::from_str(&serde_json::to_string(&lib).unwrap()).unwrap();
        assert_eq!(lib, loaded);
    }
}
