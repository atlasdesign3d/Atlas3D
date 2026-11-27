//! "Real camera" effects of the Look: motion blur (shutter angle), the
//! AgX tone curve with contrast looks, white balance by temperature, a
//! bokeh with real aperture shape, lens glare (stars, ghosts, haze) and
//! screen-space cavity / edge highlights.
//!
//! Plain data saved with the scene plus the small amount of math the GPU
//! shaders mirror (so the tests here check what the viewport shows). The
//! GPU side lives in `apps/atlas3d/src/postfx.rs`.

use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

/// Contrast "look" applied after the tone curve (like Blender's AgX /
/// Filmic looks).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ToneLook {
    #[default]
    None,
    Punchy,
    HighContrast,
    LowContrast,
}

impl ToneLook {
    pub const ALL: [ToneLook; 4] = [ToneLook::None, ToneLook::Punchy, ToneLook::HighContrast, ToneLook::LowContrast];

    pub fn name(self) -> &'static str {
        match self {
            ToneLook::None => "None",
            ToneLook::Punchy => "Punchy",
            ToneLook::HighContrast => "High contrast",
            ToneLook::LowContrast => "Low contrast",
        }
    }

    /// (power on the linear display value, saturation).
    pub fn params(self) -> (f32, f32) {
        match self {
            ToneLook::None => (1.0, 1.0),
            ToneLook::Punchy => (1.18, 1.25),
            ToneLook::HighContrast => (1.4, 1.1),
            ToneLook::LowContrast => (0.85, 0.95),
        }
    }

    /// Shader id (`u_look`).
    pub fn id(self) -> i32 {
        self as i32
    }
}

/// Tone curve inputs/outputs: AgX works in a wide "log" space between
/// these two exposures (stops around middle grey).
const AGX_MIN_EV: f32 = -12.473_93;
const AGX_MAX_EV: f32 = 4.026_069;

/// Rows of the AgX input matrix (rec.709 → working space, rows sum to 1 so
/// greys stay grey) and its inverse.
#[allow(clippy::excessive_precision)]
const AGX_IN: [[f32; 3]; 3] = [
    [0.842_479_06, 0.078_433_6, 0.079_223_745],
    [0.042_328_242, 0.878_468_64, 0.079_166_126],
    [0.042_375_654, 0.078_433_6, 0.879_142_97],
];
#[allow(clippy::excessive_precision)]
const AGX_OUT: [[f32; 3]; 3] = [
    [1.196_879, -0.098_020_88, -0.099_029_74],
    [-0.052_896_85, 1.151_903_1, -0.098_961_18],
    [-0.052_971_635, -0.098_043_45, 1.151_073_7],
];

fn mul3(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// Sigmoid of the AgX curve (6th degree polynomial fit, input 0..1).
fn agx_sigmoid(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let x2 = x * x;
    let x4 = x2 * x2;
    15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232
}

/// AgX: linear scene color → linear display color (0..1). Desaturates
/// brights smoothly instead of clipping them to hard colors.
pub fn agx(rgb: [f32; 3]) -> [f32; 3] {
    let v = mul3(&AGX_IN, [rgb[0].max(0.0), rgb[1].max(0.0), rgb[2].max(0.0)]);
    let enc = v.map(|c| {
        let ev = c.max(1e-10).log2().clamp(AGX_MIN_EV, AGX_MAX_EV);
        agx_sigmoid((ev - AGX_MIN_EV) / (AGX_MAX_EV - AGX_MIN_EV))
    });
    let out = mul3(&AGX_OUT, enc);
    out.map(|c| c.max(0.0).powf(2.2).min(1.0))
}

/// Contrast look on a linear display color.
pub fn apply_tone_look(look: ToneLook, c: [f32; 3]) -> [f32; 3] {
    let (power, sat) = look.params();
    if look == ToneLook::None {
        return c;
    }
    let c = c.map(|v| v.max(0.0).powf(power));
    let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    c.map(|v| (l + (v - l) * sat).clamp(0.0, 1.0))
}

/// Blackbody color of a light at `kelvin` (linear-ish rgb, 0..1).
fn blackbody(kelvin: f32) -> [f32; 3] {
    let t = kelvin.clamp(1000.0, 40000.0) / 100.0;
    let r = if t <= 66.0 { 255.0 } else { 329.698_73 * (t - 60.0).powf(-0.133_204_76) };
    let g = if t <= 66.0 { 99.470_8 * t.ln() - 161.119_57 } else { 288.122_17 * (t - 60.0).powf(-0.075_514_85) };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_73 * (t - 10.0).ln() - 305.044_8
    };
    [r, g, b].map(|c| (c.clamp(0.0, 255.0) / 255.0).max(0.02))
}

/// Neutral white balance (daylight).
pub const NEUTRAL_KELVIN: f32 = 6500.0;

/// White-balance gain for a scene lit at `kelvin` (higher = warmer image,
/// like a camera's WB slider). Luminance is kept, the effect is softened so
/// the whole 2000–12000 K range stays usable.
pub fn kelvin_gain(kelvin: f32) -> [f32; 3] {
    let k = blackbody(kelvin);
    let n = blackbody(NEUTRAL_KELVIN);
    let g = [(n[0] / k[0]).powf(0.55), (n[1] / k[1]).powf(0.55), (n[2] / k[2]).powf(0.55)];
    // Normalise so a mid grey keeps its brightness.
    let l = 0.2126 * g[0] + 0.7152 * g[1] + 0.0722 * g[2];
    g.map(|c| c / l.max(1e-4))
}

/// Radius of a regular polygon with `blades` sides (circumradius 1) at
/// `angle`; a circle below 3 blades. Used to shape the bokeh.
pub fn polygon_radius(angle: f32, blades: u32) -> f32 {
    if blades < 3 {
        return 1.0;
    }
    let n = blades as f32;
    let sector = TAU / n;
    let a = angle.rem_euclid(sector) - sector * 0.5;
    (PI / n).cos() / a.cos()
}

/// Is the aperture sample `p` (unit disk coordinates) open for a point at
/// `radial` position in the image (0 centre … 1 corner, `dir` = unit
/// direction from the centre)? Near the corners the barrel clips the
/// opening into a lemon ("cat-eye"). `amount` 0 = never clipped.
pub fn cat_eye_open(p: [f32; 2], dir: [f32; 2], radial: f32, amount: f32) -> bool {
    let shift = (amount * radial * 1.1).clamp(0.0, 1.5);
    let q = [p[0] - dir[0] * shift, p[1] - dir[1] * shift];
    q[0] * q[0] + q[1] * q[1] <= 1.0
}

/// Fraction of a frame the shutter stays open for `degrees` (360 = whole
/// frame, 180 = half, like a film camera).
pub fn shutter_fraction(degrees: f32) -> f32 {
    (degrees / 360.0).clamp(0.0, 1.0)
}

/// Everything beyond the basic Look that makes the picture feel like a
/// real camera. Each effect has its own switch; defaults are discreet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LensFx {
    /// Motion blur from camera and object motion (and camera shake).
    pub motion_blur: bool,
    /// Shutter angle in degrees (180 = film standard).
    pub shutter_deg: f32,

    /// Realistic bokeh for depth of field (needs the camera's DoF).
    pub bokeh: bool,
    /// Aperture blades (below 3 = round).
    pub blades: u32,
    /// Aperture rotation (degrees).
    pub bokeh_rotation: f32,
    /// Lemon-shaped highlights toward the corners (0 off … 1).
    pub cat_eye: f32,
    /// Colored fringes inside the blur discs (0 off … 1).
    pub aberration: f32,
    /// How much bright points stand out as discs (0 … 4).
    pub highlights: f32,

    /// Lens glare over very bright lights.
    pub glare: bool,
    /// Brightness above which light flares (scene units, 1 = white).
    pub glare_threshold: f32,
    pub glare_intensity: f32,
    pub star: bool,
    /// Star spikes: 4, 6 or 8.
    pub star_points: u32,
    /// Spike length (fraction of the image width).
    pub star_length: f32,
    pub ghosts: bool,
    pub ghost_strength: f32,
    pub haze: bool,
    pub haze_strength: f32,

    /// Darken crevices and brighten edges (screen space).
    pub cavity: bool,
    pub cavity_strength: f32,
    pub edge_strength: f32,
    /// Size of the detail (pixels at 720p height).
    pub cavity_radius: f32,
}

impl Default for LensFx {
    fn default() -> Self {
        Self {
            motion_blur: false,
            shutter_deg: 180.0,
            bokeh: false,
            blades: 6,
            bokeh_rotation: 0.0,
            cat_eye: 0.5,
            aberration: 0.25,
            highlights: 1.0,
            glare: false,
            glare_threshold: 2.0,
            glare_intensity: 0.4,
            star: true,
            star_points: 4,
            star_length: 0.12,
            ghosts: true,
            ghost_strength: 0.25,
            haze: true,
            haze_strength: 0.3,
            cavity: false,
            cavity_strength: 0.6,
            edge_strength: 0.35,
            cavity_radius: 2.0,
        }
    }
}

impl LensFx {
    /// Any of these effects on?
    pub fn any(&self) -> bool {
        self.motion_blur || self.bokeh || self.glare || self.cavity
    }

    pub fn shutter(&self) -> f32 {
        shutter_fraction(self.shutter_deg)
    }

    /// Bokeh blades the shader uses (0 = round).
    pub fn blade_count(&self) -> i32 {
        if self.bokeh && self.blades >= 3 {
            self.blades.min(12) as i32
        } else {
            0
        }
    }

    /// Number of glare spike lines (each reaches both ways).
    pub fn star_lines(&self) -> i32 {
        (self.star_points.clamp(4, 8) / 2) as i32
    }
}

/// What each quality level can afford (phones run Medium or Low): the
/// heaviest effects switch off first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub motion_blur: bool,
    pub glare: bool,
    pub cavity: bool,
    pub aberration: bool,
    /// Ghost reflections drawn (0–4).
    pub ghosts: i32,
    /// Samples along a motion streak / glare spike.
    pub taps: i32,
}

pub fn budget(q: crate::look::Quality) -> Budget {
    use crate::look::Quality::*;
    match q {
        Low => Budget { motion_blur: false, glare: false, cavity: false, aberration: false, ghosts: 0, taps: 6 },
        Medium => Budget { motion_blur: true, glare: true, cavity: true, aberration: false, ghosts: 2, taps: 10 },
        High => Budget { motion_blur: true, glare: true, cavity: true, aberration: true, ghosts: 4, taps: 18 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agx_is_monotonic_neutral_and_bounded() {
        let mut prev = -1.0;
        for i in 0..200 {
            let x = (i as f32 / 20.0).exp2() * 0.001;
            let y = agx([x; 3]);
            assert!((y[0] - y[1]).abs() < 1e-3 && (y[1] - y[2]).abs() < 1e-3, "grey stays grey");
            assert!(y[0] >= prev - 1e-4 && y[0] <= 1.0);
            prev = y[0];
        }
        // Middle grey lands in the middle, very bright is white-ish, black is black.
        let mid = agx([0.18; 3])[0].powf(1.0 / 2.2);
        assert!((0.35..0.65).contains(&mid), "{mid}");
        assert!(agx([60.0; 3])[0] > 0.9);
        assert!(agx([0.0; 3])[0] < 0.01);
    }

    #[test]
    fn agx_desaturates_bright_colors() {
        let dim = agx([0.5, 0.1, 0.05]);
        let hot = agx([40.0, 8.0, 4.0]);
        let sat = |c: [f32; 3]| (c[0] - c[2]) / c[0].max(1e-4);
        assert!(sat(hot) < sat(dim), "{hot:?} vs {dim:?}");
    }

    #[test]
    fn looks_change_contrast_but_keep_black_and_white() {
        assert_eq!(apply_tone_look(ToneLook::None, [0.3, 0.3, 0.3]), [0.3, 0.3, 0.3]);
        let hi = apply_tone_look(ToneLook::HighContrast, [0.3; 3])[0];
        let lo = apply_tone_look(ToneLook::LowContrast, [0.3; 3])[0];
        assert!(hi < 0.3 && lo > 0.3);
        assert_eq!(apply_tone_look(ToneLook::Punchy, [1.0; 3]), [1.0; 3]);
        assert_eq!(apply_tone_look(ToneLook::Punchy, [0.0; 3]), [0.0; 3]);
    }

    #[test]
    fn temperature_is_neutral_at_daylight_and_warms_upward() {
        let n = kelvin_gain(NEUTRAL_KELVIN);
        assert!(n.iter().all(|c| (c - 1.0).abs() < 1e-3), "{n:?}");
        let warm = kelvin_gain(9000.0);
        let cold = kelvin_gain(3500.0);
        assert!(warm[0] > warm[2], "{warm:?}");
        assert!(cold[2] > cold[0], "{cold:?}");
        for g in [warm, cold] {
            let l = 0.2126 * g[0] + 0.7152 * g[1] + 0.0722 * g[2];
            assert!((l - 1.0).abs() < 1e-3);
        }
    }

    #[test]
    fn polygon_is_round_without_blades_and_pointy_with_them() {
        assert_eq!(polygon_radius(1.234, 0), 1.0);
        // A hexagon touches the unit circle at its corners and dips at the middle of a side.
        let corner = polygon_radius(0.0, 6);
        let side = polygon_radius(PI / 6.0, 6);
        assert!((corner - 1.0).abs() < 1e-5);
        assert!((side - (PI / 6.0).cos()).abs() < 1e-5);
        for k in 0..64 {
            let r = polygon_radius(k as f32 * 0.1, 5);
            assert!((0.8..=1.0001).contains(&r), "{r}");
        }
    }

    #[test]
    fn cat_eye_clips_only_toward_the_edges() {
        let dir = [1.0, 0.0];
        // Centre of the image: the whole disk is open.
        assert!(cat_eye_open([0.9, 0.0], dir, 0.0, 1.0));
        assert!(cat_eye_open([-0.9, 0.0], dir, 0.0, 1.0));
        // Corner: the far side of the aperture is cut off, the near side stays.
        assert!(!cat_eye_open([-0.9, 0.0], dir, 1.0, 1.0));
        assert!(cat_eye_open([0.3, 0.0], dir, 1.0, 1.0));
        // Off: never clipped.
        assert!(cat_eye_open([-0.9, 0.0], dir, 1.0, 0.0));
    }

    #[test]
    fn heavy_effects_drop_out_on_weak_quality() {
        use crate::look::Quality::*;
        assert!(!budget(Low).motion_blur && !budget(Low).glare);
        assert!(budget(Medium).motion_blur && !budget(Medium).aberration);
        assert!(budget(High).aberration && budget(High).ghosts > budget(Medium).ghosts);
        assert!(budget(High).taps >= budget(Medium).taps && budget(Medium).taps >= budget(Low).taps);
    }

    #[test]
    fn shutter_angle_is_a_fraction_of_the_frame() {
        assert_eq!(shutter_fraction(180.0), 0.5);
        assert_eq!(shutter_fraction(360.0), 1.0);
        assert_eq!(shutter_fraction(720.0), 1.0);
        assert_eq!(shutter_fraction(-5.0), 0.0);
    }

    #[test]
    fn defaults_are_all_off_and_old_files_load() {
        let l = LensFx::default();
        assert!(!l.any());
        let old: LensFx = serde_json::from_str("{}").unwrap();
        assert_eq!(old, l);
        let partial: LensFx = serde_json::from_str(r#"{"glare":true}"#).unwrap();
        assert!(partial.glare && partial.star && partial.any());
        assert_eq!(l.blade_count(), 0, "bokeh off = round");
        let b = LensFx { bokeh: true, ..LensFx::default() };
        assert_eq!(b.blade_count(), 6);
        assert_eq!(LensFx { star_points: 8, ..LensFx::default() }.star_lines(), 4);
        assert_eq!(LensFx { star_points: 1, ..LensFx::default() }.star_lines(), 2);
    }
}
