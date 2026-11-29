//! Per-camera output format, platform presets and the frame maths shared by
//! the viewport frame, the camera view and every export (PNG, animation,
//! GIF, MP4/WebM). One projection function feeds all of them, so what the
//! frame shows is what gets rendered.

use serde::{Deserialize, Serialize};

/// Aspect-ratio presets of a camera.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AspectPreset {
    #[default]
    R16x9,
    R9x16,
    R1x1,
    R4x3,
    R21x9,
    Custom,
}

impl AspectPreset {
    pub const ALL: [AspectPreset; 6] = [Self::R16x9, Self::R9x16, Self::R1x1, Self::R4x3, Self::R21x9, Self::Custom];

    /// width : height, or `None` for a custom size.
    pub fn ratio(self) -> Option<(u32, u32)> {
        match self {
            Self::R16x9 => Some((16, 9)),
            Self::R9x16 => Some((9, 16)),
            Self::R1x1 => Some((1, 1)),
            Self::R4x3 => Some((4, 3)),
            Self::R21x9 => Some((21, 9)),
            Self::Custom => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::R16x9 => "16:9",
            Self::R9x16 => "9:16",
            Self::R1x1 => "1:1",
            Self::R4x3 => "4:3",
            Self::R21x9 => "21:9",
            Self::Custom => "Custom",
        }
    }

    /// The preset that matches a size exactly (within rounding), else Custom.
    pub fn detect(w: u32, h: u32) -> Self {
        for p in Self::ALL {
            if let Some((a, b)) = p.ratio() {
                if (w as u64 * b as u64).abs_diff(h as u64 * a as u64) <= a.max(b) as u64 {
                    return p;
                }
            }
        }
        Self::Custom
    }
}

/// Which side the camera angle (field of view) spans.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SensorFit {
    /// The longer side (the behaviour before 0.4: landscape = width).
    #[default]
    Auto,
    Horizontal,
    Vertical,
}

impl SensorFit {
    pub const ALL: [SensorFit; 3] = [Self::Auto, Self::Horizontal, Self::Vertical];
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Horizontal => "Width",
            Self::Vertical => "Height",
        }
    }
}

/// Output format of one camera. `Camera::format == None` inherits the scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraFormat {
    pub preset: AspectPreset,
    pub width: u32,
    pub height: u32,
    pub sensor_fit: SensorFit,
}

pub const MIN_SIDE: u32 = 16;
/// Hard sanity cap only to keep `u32` maths safe (not a feature limit: the
/// real limit is memory, see [`memory_estimate`]).
pub const MAX_SIDE: u32 = 65_536;

impl CameraFormat {
    pub fn new(width: u32, height: u32, sensor_fit: SensorFit) -> Self {
        let (width, height) = (width.clamp(MIN_SIDE, MAX_SIDE), height.clamp(MIN_SIDE, MAX_SIDE));
        Self { preset: AspectPreset::detect(width, height), width, height, sensor_fit }
    }

    pub fn aspect(&self) -> f32 {
        self.width as f32 / self.height.max(1) as f32
    }

    /// Choose an aspect preset: the short side is kept (1920×1080 → 9:16
    /// gives 1080×1920) and the other follows the ratio, rounded to even.
    pub fn set_preset(&mut self, p: AspectPreset) {
        self.preset = p;
        if let Some((a, b)) = p.ratio() {
            let short = self.width.min(self.height).clamp(MIN_SIDE, MAX_SIDE);
            let (w, h) = if a >= b { (short as u64 * a as u64 / b as u64, short as u64) } else { (short as u64, short as u64 * b as u64 / a as u64) };
            self.width = ((w as u32) & !1).clamp(MIN_SIDE, MAX_SIDE);
            self.height = ((h as u32) & !1).clamp(MIN_SIDE, MAX_SIDE);
        }
    }

    /// Set the size by hand: the preset becomes whatever matches (or Custom).
    pub fn set_size(&mut self, w: u32, h: u32) {
        self.width = w.clamp(MIN_SIDE, MAX_SIDE);
        self.height = h.clamp(MIN_SIDE, MAX_SIDE);
        self.preset = AspectPreset::detect(self.width, self.height);
    }
}

impl Default for CameraFormat {
    fn default() -> Self {
        Self::new(1920, 1080, SensorFit::Auto)
    }
}

/// Video codec recommended by a platform preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    /// MP4 with H.264 (falls back to MPEG-4 part 2 if ffmpeg has no x264).
    #[default]
    H264,
    /// WebM with VP9 (keeps transparency).
    Vp9,
}

impl VideoCodec {
    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264 (MP4)",
            Self::Vp9 => "VP9 (WebM)",
        }
    }
}

/// A named delivery target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Platform {
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: VideoCodec,
}

/// Date (YYYY-MM-DD) the values below were last reviewed. They are common
/// delivery recommendations (not guarantees): platforms change them, so
/// review this table on every release.
pub const PLATFORMS_REVIEWED: &str = "2026-11-29";

pub const PLATFORMS: [Platform; 7] = [
    Platform { name: "YouTube 1080p", width: 1920, height: 1080, fps: 30, codec: VideoCodec::H264 },
    Platform { name: "YouTube 4K", width: 3840, height: 2160, fps: 30, codec: VideoCodec::H264 },
    Platform { name: "TikTok", width: 1080, height: 1920, fps: 30, codec: VideoCodec::H264 },
    Platform { name: "YouTube Shorts", width: 1080, height: 1920, fps: 30, codec: VideoCodec::H264 },
    Platform { name: "Instagram Reels", width: 1080, height: 1920, fps: 30, codec: VideoCodec::H264 },
    Platform { name: "Instagram square", width: 1080, height: 1080, fps: 30, codec: VideoCodec::H264 },
    Platform { name: "Cinema 2.39:1", width: 2048, height: 858, fps: 24, codec: VideoCodec::H264 },
];

/// Tangents of the half angles `(x, y)` of a camera whose `fov_deg` spans the
/// side chosen by `fit` of a `w`×`h` image. `Auto` spans the longer side,
/// which is how cameras behaved before per-camera formats existed.
pub fn half_tans(fov_deg: f32, w: u32, h: u32, fit: SensorFit) -> (f32, f32) {
    let t = (fov_deg.to_radians() * 0.5).tan();
    let a = w as f32 / h.max(1) as f32;
    match fit {
        SensorFit::Horizontal => (t, t / a),
        SensorFit::Vertical => (t * a, t),
        SensorFit::Auto => {
            if a >= 1.0 {
                (t, t / a)
            } else {
                (t * a, t)
            }
        }
    }
}

/// Vertical tangent for a view whose aspect is `vp_aspect` that shows the
/// whole `frame` (a camera format) with `1/fit` of room around it.
/// `fit = 1` makes the frame fill the view exactly (the render case).
pub fn view_half_tan_y(fov_deg: f32, frame_w: u32, frame_h: u32, fit_mode: SensorFit, vp_aspect: f32, fit: f32) -> f32 {
    let (tx, ty) = half_tans(fov_deg, frame_w, frame_h, fit_mode);
    let ra = frame_w as f32 / frame_h.max(1) as f32;
    if vp_aspect >= ra {
        ty / fit
    } else {
        tx / vp_aspect / fit
    }
}

/// Size `(w, h)` in view pixels of the frame inside a `vw`×`vh` view when it
/// is shown with `fit` (0.9 = 90 % of the limiting side).
pub fn frame_size_in_view(vw: f32, vh: f32, frame_aspect: f32, fit: f32) -> (f32, f32) {
    if vw / vh >= frame_aspect {
        (vh * fit * frame_aspect, vh * fit)
    } else {
        (vw * fit, vw * fit / frame_aspect)
    }
}

/// Rough RAM needed to render one image: the supersampled colour buffer
/// (RGBA8 + depth 4 B, ×2 for the post-processing ping-pong) plus the
/// final RGBA8 copy read back and the PNG encoder's working copy.
/// It is an estimate to warn before starting, not a measurement.
pub fn memory_estimate(w: u32, h: u32, samples: u32) -> u64 {
    let s = samples.clamp(1, 4) as u64;
    let big = w as u64 * s * h as u64 * s;
    let small = w as u64 * h as u64;
    big * (4 + 4) * 2 + small * 4 * 2
}

/// Human text for a byte count ("1.2 GB").
pub fn human_bytes(b: u64) -> String {
    const U: [&str; 4] = ["B", "KB", "MB", "GB"];
    let (mut v, mut i) = (b as f64, 0);
    while v >= 1024.0 && i < 3 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// Frame overlay drawn in camera view.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FrameGuides {
    /// Darken everything outside the frame (0 = off … 1 = black).
    pub mask: f32,
    pub thirds: bool,
    pub safe: bool,
}

impl Default for FrameGuides {
    fn default() -> Self {
        Self { mask: 0.45, thirds: false, safe: false }
    }
}

/// Title-safe (80 %) and action-safe (90 %) fractions of the frame.
pub const ACTION_SAFE: f32 = 0.9;
pub const TITLE_SAFE: f32 = 0.8;

/// Memory available to the process in bytes (Linux/Android `MemAvailable`),
/// `None` when it cannot be read.
pub fn available_memory() -> Option<u64> {
    let t = std::fs::read_to_string("/proc/meminfo").ok()?;
    let l = t.lines().find(|l| l.starts_with("MemAvailable:"))?;
    let kb: u64 = l.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Perspective like the app's (`camera::perspective`) but built from the
    /// same helper the viewport and the render use.
    fn project(px: f32, py: f32, pz_depth: f32, half_ty: f32, aspect: f32) -> (f32, f32) {
        // clip x = x * f/aspect, clip y = y * f, w = depth; f = 1/half_ty
        let f = 1.0 / half_ty;
        (px * f / aspect / pz_depth, py * f / pz_depth)
    }

    const FORMATS: [(u32, u32); 6] = [(1920, 1080), (1080, 1920), (1080, 1080), (1440, 1080), (2520, 1080), (777, 541)];

    #[test]
    fn six_formats_export_edges_match_frame_within_one_pixel() {
        for fov in [20.0f32, 39.6, 90.0] {
            for fit_mode in SensorFit::ALL {
                for (w, h) in FORMATS {
                    let (tx, ty) = half_tans(fov, w, h, fit_mode);
                    // Export: viewport aspect = w/h, fit 1.
                    let ra = w as f32 / h as f32;
                    let hty = view_half_tan_y(fov, w, h, fit_mode, ra, 1.0);
                    let d = 5.0;
                    // The frame edge in the world (a plane at depth d).
                    let (nx, ny) = project(tx * d, ty * d, d, hty, ra);
                    let (px, py) = ((nx + 1.0) * 0.5 * w as f32, (ny + 1.0) * 0.5 * h as f32);
                    assert!((px - w as f32).abs() <= 1.0 && (py - h as f32).abs() <= 1.0, "{w}x{h} {fit_mode:?} fov {fov}: {px},{py}");
                }
            }
        }
    }

    #[test]
    fn viewport_frame_matches_projected_edges_within_one_pixel() {
        for (w, h) in FORMATS {
            for (vw, vh) in [(1280.0f32, 720.0f32), (800.0, 1200.0), (2000.0, 500.0)] {
                let ra = w as f32 / h as f32;
                let va = vw / vh;
                let hty = view_half_tan_y(39.6, w, h, SensorFit::Auto, va, 0.9);
                let (tx, ty) = half_tans(39.6, w, h, SensorFit::Auto);
                let d = 3.0;
                let (nx, ny) = project(tx * d, ty * d, d, hty, va);
                let (fw, fh) = frame_size_in_view(vw, vh, ra, 0.9);
                assert!(((nx * vw * 0.5) - fw * 0.5).abs() <= 1.0, "{w}x{h} in {vw}x{vh}: x {} vs {}", nx * vw * 0.5, fw * 0.5);
                assert!(((ny * vh * 0.5) - fh * 0.5).abs() <= 1.0, "{w}x{h} in {vw}x{vh}: y {} vs {}", ny * vh * 0.5, fh * 0.5);
            }
        }
    }

    #[test]
    fn auto_fit_keeps_old_behaviour() {
        // Landscape: the angle spans the width; portrait: the height.
        let (tx, ty) = half_tans(60.0, 1920, 1080, SensorFit::Auto);
        assert!((tx - 30f32.to_radians().tan()).abs() < 1e-6 && ty < tx);
        let (tx, ty) = half_tans(60.0, 1080, 1920, SensorFit::Auto);
        assert!((ty - 30f32.to_radians().tan()).abs() < 1e-6 && tx < ty);
    }

    #[test]
    fn explicit_fit_spans_the_chosen_side() {
        let t = 30f32.to_radians().tan();
        assert!((half_tans(60.0, 1080, 1920, SensorFit::Horizontal).0 - t).abs() < 1e-6);
        assert!((half_tans(60.0, 1920, 1080, SensorFit::Vertical).1 - t).abs() < 1e-6);
    }

    #[test]
    fn presets_keep_short_side_and_ratio() {
        let mut f = CameraFormat::default();
        for p in [AspectPreset::R9x16, AspectPreset::R1x1, AspectPreset::R4x3, AspectPreset::R21x9, AspectPreset::R16x9] {
            f.set_preset(p);
            let (a, b) = p.ratio().unwrap();
            assert_eq!(f.width.min(f.height), 1080, "{p:?}");
            assert!((f.width as u64 * b as u64).abs_diff(f.height as u64 * a as u64) <= a.max(b) as u64, "{p:?}: {}x{}", f.width, f.height);
            assert_eq!(AspectPreset::detect(f.width, f.height), p);
        }
        f.set_size(1000, 777);
        assert_eq!(f.preset, AspectPreset::Custom);
    }

    #[test]
    fn platform_presets_are_valid_and_dated() {
        assert_eq!(PLATFORMS.len(), 7);
        for p in PLATFORMS {
            assert!(p.width >= MIN_SIDE && p.height >= MIN_SIDE && p.fps > 0, "{}", p.name);
            assert!(p.width % 2 == 0 && p.height % 2 == 0, "{} must be even for H.264", p.name);
        }
        assert!(PLATFORMS.iter().filter(|p| p.height == 1920 && p.width == 1080).count() >= 3);
        assert_eq!(PLATFORMS_REVIEWED.len(), 10);
    }

    #[test]
    fn memory_estimate_grows_with_size_and_has_no_cap() {
        let small = memory_estimate(1920, 1080, 1);
        assert!(memory_estimate(1920, 1080, 2) >= small * 3);
        // 16K x 16K is allowed: the answer is a number to warn about.
        assert!(memory_estimate(16384, 16384, 1) > 4 << 30);
        assert_eq!(human_bytes(1536), "1.5 KB");
    }

    #[test]
    fn old_camera_json_loads_without_format() {
        let c: crate::scene::Camera = serde_json::from_str(r#"{"fov_deg":40.0,"near":0.1,"far":100.0}"#).unwrap();
        assert!(c.format.is_none());
    }

    fn scene_with_two_cameras() -> (crate::scene::Scene, crate::scene::ObjId, crate::scene::ObjId) {
        use crate::scene::{Camera, ObjKind, Object, Scene};
        let mut s = Scene::default();
        let mk = |s: &mut Scene, name: &str, format| s.add(Object::new(0, name, ObjKind::Camera(Camera { fov_deg: 40.0, near: 0.1, far: 100.0, dof: Default::default(), format })));
        let a = mk(&mut s, "Wide", None);
        let b = mk(&mut s, "Tall", Some(CameraFormat::new(1080, 1920, SensorFit::Auto)));
        s.active_camera = Some(a);
        (s, a, b)
    }

    #[test]
    fn cameras_inherit_the_scene_and_can_differ() {
        let (mut s, a, b) = scene_with_two_cameras();
        s.render.width = 1280;
        s.render.height = 720;
        assert_eq!(s.render_size(), (1280, 720)); // inherits the scene default
        assert_eq!(s.camera_format(b).aspect() < 1.0, true);
        s.active_camera = Some(b);
        assert_eq!(s.render_size(), (1080, 1920)); // chosen camera wins
        s.active_camera = Some(a);
        assert_eq!(s.render_size(), (1280, 720));
    }

    #[test]
    fn formats_survive_save_and_load() {
        let (s, _, b) = scene_with_two_cameras();
        let back = crate::scene::Scene::from_json(&s.to_json()).unwrap();
        assert_eq!(back.camera_format(b), s.camera_format(b));
        assert_eq!(back, s);
    }

    #[test]
    fn old_scene_without_new_fields_renders_the_same_size() {
        let (s, a, _) = scene_with_two_cameras();
        let mut v: serde_json::Value = serde_json::from_str(&s.to_json()).unwrap();
        // Remove every field added in this version, as an old file would lack them.
        v.as_object_mut().unwrap().remove("frame_guides");
        v["render"].as_object_mut().unwrap().remove("codec");
        for o in v["objects"].as_array_mut().unwrap() {
            if let Some(c) = o["kind"].get_mut("Camera") {
                c.as_object_mut().unwrap().remove("format");
            }
        }
        let old = crate::scene::Scene::from_json(&v.to_string()).unwrap();
        assert_eq!(old.render_size(), (s.render.width, s.render.height));
        assert_eq!(old.camera_format(a).sensor_fit, SensorFit::Auto);
        assert_eq!(old.frame_guides, FrameGuides::default());
    }
}
