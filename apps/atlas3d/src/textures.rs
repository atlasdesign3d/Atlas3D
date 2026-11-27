//! Runtime image textures: resolve a material slot to decoded pixels,
//! cache them per content, and supply raw bytes for exporters.

use atlas_core::texture::TextureSlot;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Decoded image, rows top-first (like egui; the GL upload flips them).
#[derive(Clone)]
pub struct TexImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Being painted right now: the renderer updates one GPU texture in
    /// place instead of uploading a new one per frame.
    pub live: bool,
}

pub struct TextureCache {
    map: HashMap<String, Option<Arc<TexImage>>>,
}

impl TextureCache {
    pub fn new() -> Self {
        Self { map: HashMap::new() }
    }

    /// Drops the decoded pixels (they are decoded again when needed).
    pub fn clear(&mut self) {
        self.map.clear();
    }

    /// Decoded pixels for a slot (embedded bytes first, then the file, tried
    /// as-is and relative to `base_dir`, the `.atlas` file's folder).
    pub fn get(&mut self, slot: &TextureSlot, base_dir: Option<&Path>) -> Option<Arc<TexImage>> {
        if slot.empty() {
            return None;
        }
        let key = format!("{}|{}", base_dir.map(|p| p.display().to_string()).unwrap_or_default(), slot.key());
        if let Some(v) = self.map.get(&key) {
            return v.clone();
        }
        let img = Self::load(slot, base_dir).map(Arc::new);
        if self.map.len() > 64 {
            self.map.clear();
        }
        self.map.insert(key, img.clone());
        img
    }

    /// Seed the cache with pixels we already have (a just-painted texture),
    /// so they are not decoded again from the PNG.
    pub fn insert(&mut self, slot: &TextureSlot, base_dir: Option<&Path>, img: Arc<TexImage>) {
        let key = format!("{}|{}", base_dir.map(|p| p.display().to_string()).unwrap_or_default(), slot.key());
        if self.map.len() > 64 {
            self.map.clear();
        }
        self.map.insert(key, Some(img));
    }
    pub fn get_normal(&mut self, slot: &TextureSlot, base_dir: Option<&Path>) -> Option<Arc<TexImage>> {
        let key = format!("normal|{}|{}", base_dir.map(|p| p.display().to_string()).unwrap_or_default(), slot.key());
        if let Some(v) = self.map.get(&key) { return v.clone(); }
        let img = self.get(slot, base_dir).map(|im| {
            let mut im = (*im).clone();
            atlas_core::pattern::tune_normal_map(&mut im.rgba, im.width, im.height, false);
            Arc::new(im)
        });
        self.map.insert(key, img.clone());
        img
    }

    fn load(slot: &TextureSlot, base_dir: Option<&Path>) -> Option<TexImage> {
        if let Some(bytes) = slot.embedded_bytes() {
            if let Some(img) = decode_bytes(&bytes) {
                return Some(img);
            }
        }
        if !slot.path.is_empty() {
            let p = Path::new(&slot.path);
            let cands: [Option<PathBuf>; 2] = [Some(p.to_path_buf()), base_dir.map(|d| d.join(p))];
            for c in cands.into_iter().flatten() {
                if let Some(img) = std::fs::read(&c).ok().and_then(|b| decode_bytes(&b)) {
                    return Some(img);
                }
            }
        }
        None
    }

    /// Raw bytes + mime for exporters (embedded as-is, else the file).
    /// Only PNG/JPEG pass through (the formats the app can decode).
    pub fn raw_bytes(slot: &TextureSlot, base_dir: Option<&Path>) -> Option<(Vec<u8>, String)> {
        if let Some(e) = slot.embedded.as_ref() {
            if let Some(bytes) = slot.embedded_bytes() {
                return Some((bytes, e.mime.clone()));
            }
        }
        if slot.path.is_empty() {
            return None;
        }
        let mime = atlas_core::texture::mime_for_path(&slot.path).to_string();
        if mime != "image/png" && mime != "image/jpeg" {
            return None;
        }
        let p = Path::new(&slot.path);
        let bytes = std::fs::read(p)
            .or_else(|_| base_dir.map(|d| std::fs::read(d.join(p))).unwrap_or_else(|| Err(std::io::Error::other("no base"))))
            .ok()?;
        // Only real images: a renamed text file would corrupt the export.
        image::load_from_memory(&bytes).ok()?;
        Some((bytes, mime))
    }

    /// Fill a slot from a user-picked image file (embedded when small).
    /// Returns the decoded pixels for immediate display.
    #[cfg(not(target_os = "android"))]
    pub fn pick_file(slot: &mut TextureSlot) -> Option<TexImage> {
        let p = rfd::FileDialog::new().add_filter(crate::tr("Images"), &["png", "jpg", "jpeg", "hdr"]).pick_file()?;
        Self::load_slot(slot, &p)
    }

    pub fn load_slot(slot: &mut TextureSlot, p: &Path) -> Option<TexImage> {
        let bytes = std::fs::read(p).ok()?;
        let img = decode_bytes(&bytes)?;
        let name = p.to_string_lossy().to_string();
        let mime = atlas_core::texture::mime_for_path(&name).to_string();
        *slot = TextureSlot::from_path(name);
        slot.embed(&bytes, &mime);
        Some(img)
    }
}

/// PNG / JPEG, or a Radiance `.hdr` panorama squeezed to 8 bits.
fn decode_bytes(bytes: &[u8]) -> Option<TexImage> {
    if atlas_core::io::hdr::is_hdr(bytes) {
        let h = atlas_core::io::hdr::decode(bytes).ok()?;
        return Some(TexImage { width: h.width, height: h.height, rgba: h.to_sky_rgba8(), live: false });
    }
    image::load_from_memory(bytes).ok().map(decode)
}

fn decode(img: image::DynamicImage) -> TexImage {
    let r = img.to_rgba8();
    TexImage { width: r.width(), height: r.height(), rgba: r.into_raw(), live: false }
}

#[cfg(test)]
mod material_map_tests {
    use super::*;
    #[test]
    fn generated_maps_decode_and_normal_alpha_does_not_hide_relief() {
        let (_, rgba) = atlas_core::pattern::generate_pattern(atlas_core::pattern::PatternKind::Bricks,4.,[0.,0.,0.,1.],[1.;4],32,32);
        let mut slot = TextureSlot::default();
        slot.embed_force(&atlas_core::pattern::encode_png_rgba(32,32,&rgba), "image/png");
        let mut cache = TextureCache::new();
        let base = cache.get(&slot,None).unwrap();
        assert_eq!(base.rgba,rgba);
        let normal = cache.get_normal(&slot,None).unwrap();
        assert!(normal.rgba.as_chunks::<4>().0.iter().all(|p| p[2]>=128 && p[3]==255));
        let pixels = [128,128,255,0].repeat(4);
        slot.embed_force(&atlas_core::pattern::encode_png_rgba(2,2,&pixels), "image/png");
        let normal = cache.get_normal(&slot,None).unwrap();
        assert_eq!(normal.rgba,[128,128,255,255].repeat(4));
        assert_eq!(cache.get(&slot,None).unwrap().rgba,pixels);
    }

    #[test]
    fn hdr_panoramas_load_as_sky_images() {
        let mut bytes = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 2\n".to_vec();
        bytes.extend_from_slice(&[128, 128, 128, 130, 40, 20, 10, 128]);
        let img = decode_bytes(&bytes).expect("hdr decodes");
        assert_eq!((img.width, img.height, img.rgba.len()), (2, 1, 8));
        assert!(img.rgba[0] > img.rgba[4], "the brighter pixel stays brighter");
        assert!(decode_bytes(b"not an image").is_none());
    }
}
