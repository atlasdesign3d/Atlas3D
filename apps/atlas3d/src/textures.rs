//! Runtime image textures: resolve a material slot to decoded pixels,
//! cache them per content, and supply raw bytes for exporters.

use atlas_core::texture::TextureSlot;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Incremental dirty-rectangle update for a live painted texture so the GPU
/// uploads only the modified sub-region instead of cloning and flipping the
/// entire 4-16 MB canvas every frame.
#[derive(Clone)]
pub struct LivePatch {
    /// Dirty region in canvas top-left pixel coordinates: `[x, y, width, height]`.
    pub rect: [u32; 4],
    /// Tightly packed RGBA8 rows for `rect` (top-first; `width * height * 4` bytes).
    pub rgba: Vec<u8>,
    /// True while a paint stroke is active (defers mipmap regeneration until release).
    pub in_stroke: bool,
}

/// Decoded image, rows top-first (like egui; the GL upload flips them).
#[derive(Clone)]
pub struct TexImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Linear float HDR pixels packed as RGBA16F (`u16` IEEE binary16) when
    /// decoded from a Radiance `.hdr` panorama, preserving values > 1.0 for
    /// true HDR IBL reflections and bloom. `rgba` still holds the tone-mapped
    /// 8-bit fallback for previews and GL contexts lacking `RGBA16F`.
    pub hdr_f16: Option<Vec<u16>>,
    /// Being painted right now: the renderer updates one GPU texture in
    /// place instead of uploading a new one per frame.
    pub live: bool,
    /// Optional dirty-rectangle sub-upload for active live paint strokes.
    pub patch: Option<LivePatch>,
}

/// GPU upload format chosen for a [`TexImage`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TexUploadKind {
    Rgba16f,
    Rgba8,
}

impl TexImage {
    /// True when this image carries linear float HDR (`RGBA16F`) pixels.
    pub fn is_hdr_float(&self) -> bool {
        self.hdr_f16
            .as_ref()
            .is_some_and(|v| v.len() == (self.width as usize) * (self.height as usize) * 4)
    }

    /// Choose `Rgba16f` when float HDR pixels are present and the GL context
    /// supports `RGBA16F`, otherwise fall back cleanly to 8-bit `Rgba8`.
    pub fn upload_kind(&self, supports_rgba16f: bool) -> TexUploadKind {
        if supports_rgba16f && self.is_hdr_float() {
            TexUploadKind::Rgba16f
        } else {
            TexUploadKind::Rgba8
        }
    }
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

/// PNG / JPEG, or a Radiance `.hdr` panorama (preserving true `RGBA16F` linear
/// HDR pixels alongside a tone-mapped 8-bit fallback).
pub(crate) fn decode_bytes(bytes: &[u8]) -> Option<TexImage> {
    if atlas_core::io::hdr::is_hdr(bytes) {
        let h = atlas_core::io::hdr::decode(bytes).ok()?;
        return Some(TexImage {
            width: h.width,
            height: h.height,
            rgba: h.to_sky_rgba8(),
            hdr_f16: Some(h.to_sky_rgba16f()),
            live: false,
            patch: None,
        });
    }
    image::load_from_memory(bytes).ok().map(decode)
}

fn decode(img: image::DynamicImage) -> TexImage {
    let r = img.to_rgba8();
    TexImage { width: r.width(), height: r.height(), rgba: r.into_raw(), hdr_f16: None, live: false, patch: None }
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
        // Pixel 0: bright HDR > 1.0 (128 * 2^(132-136) -> wait: exp 132 => 2^(132-128)=16, 0.5*16 = 8.0)
        // Pixel 1: dim pixel < 1.0
        bytes.extend_from_slice(&[128, 128, 128, 132, 40, 20, 10, 128]);
        let img = decode_bytes(&bytes).expect("hdr decodes");
        assert_eq!((img.width, img.height, img.rgba.len()), (2, 1, 8));
        assert!(img.rgba[0] > img.rgba[4], "the brighter pixel stays brighter");
        assert!(img.is_hdr_float(), "HDR decode preserves linear RGBA16F pixels");
        let f16_px = img.hdr_f16.as_ref().expect("hdr_f16 present");
        assert_eq!(f16_px.len(), 8);
        // 1.0 in IEEE binary16 is 0x3C00; bright HDR pixel (8.0) must exceed 0x3C00.
        assert!(f16_px[0] > 0x3C00, "HDR radiance > 1.0 preserved in RGBA16F (got 0x{:04X})", f16_px[0]);
        assert_eq!(f16_px[3], 0x3C00, "alpha is 1.0 in binary16");
        assert_eq!(img.upload_kind(true), TexUploadKind::Rgba16f, "uses RGBA16F when GL supports it");
        assert_eq!(img.upload_kind(false), TexUploadKind::Rgba8, "falls back cleanly to RGBA8 when unsupported");
        assert!(decode_bytes(b"not an image").is_none());
    }

    #[test]
    fn png_images_use_rgba8_upload_path() {
        let (_, rgba) = atlas_core::pattern::generate_pattern(
            atlas_core::pattern::PatternKind::Bricks,
            2.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0; 4],
            8,
            8,
        );
        let png = atlas_core::pattern::encode_png_rgba(8, 8, &rgba);
        let img = decode_bytes(&png).expect("png decodes");
        assert!(!img.is_hdr_float());
        assert_eq!(img.upload_kind(true), TexUploadKind::Rgba8);
    }
}
