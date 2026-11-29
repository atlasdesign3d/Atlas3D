//! The "Look" of a scene: tonemapping, color grade and lens effects that are
//! applied after the 3D scene is drawn (post-processing). Plain data saved
//! with the scene, plus one-click presets and the small amount of math the
//! renderer shares with the tests (tonemap curves, depth of field).
//!
//! The GPU side lives in `apps/atlas3d/src/postfx.rs`; the shader mirrors
//! [`Look::display`] so the tests here check what the viewport shows.

use serde::{Deserialize, Serialize};

/// How bright scene light is turned into screen colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Tonemap {
    /// ACES-like filmic curve (what Material Preview always used).
    #[default]
    Filmic,
    /// Soft roll-off (Reinhard): gentle, keeps colors.
    Soft,
    /// No curve: values above 1 just clip.
    Standard,
    /// AgX (like Blender): bright colors fade smoothly to white instead of
    /// turning into hard orange / cyan. The realistic choice.
    AgX,
}

impl Tonemap {
    pub const ALL: [Tonemap; 4] = [Tonemap::AgX, Tonemap::Filmic, Tonemap::Soft, Tonemap::Standard];

    pub fn name(self) -> &'static str {
        match self {
            Tonemap::Filmic => "Filmic",
            Tonemap::Soft => "Soft",
            Tonemap::Standard => "Standard",
            Tonemap::AgX => "AgX",
        }
    }

    /// Shader id (`u_tm`).
    pub fn id(self) -> i32 {
        match self {
            Tonemap::Filmic => 0,
            Tonemap::Soft => 1,
            Tonemap::Standard => 2,
            Tonemap::AgX => 3,
        }
    }

    /// Curve id the scene shaders use to undo the tonemap on display-ready
    /// colors (video frames, particles): AgX borrows the Filmic inverse,
    /// which is close in the mid tones.
    pub fn scene_id(self) -> i32 {
        match self {
            Tonemap::AgX => 0,
            t => t.id(),
        }
    }

    /// Full color version of [`Tonemap::apply`] (AgX mixes the channels).
    pub fn apply_rgb(self, c: [f32; 3]) -> [f32; 3] {
        match self {
            Tonemap::AgX => crate::lens::agx(c),
            t => c.map(|v| t.apply(v)),
        }
    }

    /// Linear scene value → linear display value in 0..1 (greys for AgX).
    pub fn apply(self, x: f32) -> f32 {
        let x = x.max(0.0);
        match self {
            Tonemap::AgX => crate::lens::agx([x; 3])[0],
            Tonemap::Filmic => ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0),
            Tonemap::Soft => x / (1.0 + x),
            Tonemap::Standard => x.min(1.0),
        }
    }

    /// Colour version of [`Tonemap::invert`]: AgX mixes channels, so it is
    /// solved by a few corrections instead of per channel.
    pub fn invert_rgb(self, y: [f32; 3]) -> [f32; 3] {
        let mut x = y.map(|c| self.invert(c));
        if self == Tonemap::AgX {
            for _ in 0..30 {
                let out = self.apply_rgb(x);
                for i in 0..3 {
                    x[i] = (x[i] * ((y[i] + 1e-4) / (out[i] + 1e-4)).clamp(0.5, 2.0)).max(0.0);
                }
            }
        }
        x
    }

    /// The scene value that [`Tonemap::apply`] maps to `y` (used so the
    /// world background keeps exactly the color the user picked).
    pub fn invert(self, y: f32) -> f32 {
        let y = y.clamp(0.0, 0.985);
        match self {
            Tonemap::Filmic => {
                // y(2.43x² + 0.59x + 0.14) = 2.51x² + 0.03x
                let a = 2.43 * y - 2.51;
                let b = 0.59 * y - 0.03;
                let c = 0.14 * y;
                if a.abs() < 1e-6 {
                    return if b.abs() < 1e-6 { 0.0 } else { (-c / b).max(0.0) };
                }
                let disc = (b * b - 4.0 * a * c).max(0.0);
                ((-b - disc.sqrt()) / (2.0 * a)).max(0.0)
            }
            Tonemap::Soft => y / (1.0 - y),
            Tonemap::Standard => y,
            Tonemap::AgX => {
                let (mut lo, mut hi) = (0.0f32, 64.0f32);
                for _ in 0..40 {
                    let mid = 0.5 * (lo + hi);
                    if self.apply(mid) < y { lo = mid } else { hi = mid }
                }
                0.5 * (lo + hi)
            }
        }
    }
}

/// Viewport render quality. Final renders always use [`Quality::High`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Quality {
    Low,
    #[default]
    Medium,
    High,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Low, Quality::Medium, Quality::High];

    pub fn name(self) -> &'static str {
        match self {
            Quality::Low => "Low",
            Quality::Medium => "Medium",
            Quality::High => "High",
        }
    }

    pub fn shadow_size(self) -> i32 {
        match self { Self::Low => 512, Self::Medium => 1024, Self::High => 2048 }
    }

    pub fn ao_samples(self) -> i32 {
        match self { Self::Low => 4, Self::Medium => 8, Self::High => 16 }
    }

    /// Shadow-map taps for the soft (penumbra) filter.
    pub fn soft_shadow_samples(self) -> i32 {
        match self { Self::Low => 6, Self::Medium => 12, Self::High => 24 }
    }

    /// Ray-march steps of screen-space reflections.
    pub fn ssr_steps(self) -> i32 {
        match self { Self::Low => 16, Self::Medium => 32, Self::High => 64 }
    }

    /// Steps of the short screen-space contact-shadow ray.
    pub fn contact_steps(self) -> i32 {
        match self { Self::Low => 8, Self::Medium => 14, Self::High => 24 }
    }

    /// Taps per pixel of the approximate global illumination.
    pub fn gi_samples(self) -> i32 {
        match self { Self::Low => 6, Self::Medium => 10, Self::High => 16 }
    }

    /// Steps of the volumetric light march.
    pub fn volumetric_steps(self) -> i32 {
        match self { Self::Low => 12, Self::Medium => 24, Self::High => 48 }
    }

    /// Multisample anti-aliasing samples for the scene image.
    pub fn msaa(self) -> i32 {
        match self {
            Quality::Low => 1,
            Quality::Medium => 2,
            Quality::High => 4,
        }
    }

    /// Bloom blur steps (each halves the size): more = wider, softer glow.
    pub fn bloom_levels(self) -> usize {
        match self {
            Quality::Low => 4,
            Quality::Medium => 5,
            Quality::High => 6,
        }
    }

    /// Samples per pixel for depth of field.
    pub fn dof_samples(self) -> i32 {
        match self {
            Quality::Low => 12,
            Quality::Medium => 24,
            Quality::High => 48,
        }
    }
}

/// Post-processing settings of a scene. Every effect has a switch and a
/// few sliders; [`LookPreset`] fills them in one click.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// Master switch. Off = the plain Material Preview image.
    pub enabled: bool,
    pub tonemap: Tonemap,
    /// Exposure in stops (EV): +1 = twice as bright.
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    /// -1 cold (blue) … +1 warm (orange).
    pub warmth: f32,

    /// Opt-in raster shadows. The light identity survives reordering the scene.
    pub lighting_quality: Quality,
    pub shadows: bool,
    pub shadow_light: Option<crate::scene::ObjId>,
    pub shadow_distance: f32,
    pub shadow_bias: f32,
    pub ao: bool,
    pub ao_radius: f32,
    pub ao_strength: f32,
    pub shafts: bool,
    pub shaft_strength: f32,
    /// Light size in degrees: the penumbra grows with the distance to the
    /// occluder (0 = the fixed 3×3 filter).
    pub shadow_softness: f32,
    /// Screen-space reflections of nearby surfaces.
    pub ssr: bool,
    pub ssr_strength: f32,
    /// Longest reflection ray (metres).
    pub ssr_distance: f32,
    /// Short screen-space rays toward the light so objects "sit" on things.
    pub contact_shadows: bool,
    pub contact_length: f32,
    pub contact_strength: f32,
    /// Approximate global illumination: color bounce from nearby surfaces.
    pub ssgi: bool,
    pub ssgi_strength: f32,
    pub ssgi_radius: f32,
    /// Fog lit by the shadow-casting light (visible beams).
    pub volumetric: bool,
    pub volumetric_density: f32,
    /// -1 back-scatter … 0 even … 1 forward scatter (towards the light).
    pub volumetric_anisotropy: f32,
    pub volumetric_distance: f32,
    pub sky_rotation: f32,
    pub panorama: crate::texture::TextureSlot,
    pub sun_color: [f32; 3],
    pub sun_size: f32,
    pub environment: bool,
    pub horizon: [f32; 3],
    pub zenith: [f32; 3],
    pub environment_strength: f32,

    pub bloom: bool,
    pub bloom_intensity: f32,
    /// Brightness above which things glow (scene units, 1 = white).
    pub bloom_threshold: f32,
    /// 0 tight … 1 wide glow.
    pub bloom_radius: f32,

    pub vignette: bool,
    pub vignette_amount: f32,
    /// 0 only the corners … 1 most of the frame.
    pub vignette_size: f32,

    pub fog: bool,
    /// Use the world background color for the fog.
    pub fog_world_color: bool,
    pub fog_color: [f32; 3],
    /// Fog thickness (per metre).
    pub fog_density: f32,
    /// No fog closer than this (metres).
    pub fog_start: f32,
    /// Fog thins out above this height (Z, metres).
    pub fog_height: f32,
    /// 0 = same fog at every height; higher = fog stays near the ground.
    pub fog_falloff: f32,

    pub lens_dirt: bool,
    pub lens_dirt_amount: f32,

    pub rain: bool,
    pub rain_amount: f32,

    pub grain: bool,
    pub grain_amount: f32,

    pub chroma: bool,
    pub chroma_amount: f32,

    /// Contrast look after the tone curve (AgX / Filmic).
    pub tone_look: crate::lens::ToneLook,
    /// White balance in Kelvin (6500 = neutral, higher = warmer image).
    pub temperature: f32,
    /// Real-camera effects: motion blur, bokeh, glare, cavity.
    pub lens: crate::lens::LensFx,
    /// Whole-image filter (black and white, sepia, pixelate…).
    pub screen: crate::screen_fx::ScreenFilter,
    /// Blur of everything behind the subject (no camera DoF needed).
    pub bg_blur: crate::screen_fx::BackgroundBlur,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            enabled: true,
            tonemap: Tonemap::Filmic,
            exposure: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            warmth: 0.0,
            lighting_quality: Quality::Medium,
            shadows: false,
            shadow_light: None,
            shadow_distance: 30.0,
            shadow_bias: 0.002,
            ao: false,
            ao_radius: 0.5,
            ao_strength: 1.0,
            shafts: false,
            shaft_strength: 0.3,
            shadow_softness: 1.5,
            ssr: false,
            ssr_strength: 0.8,
            ssr_distance: 12.0,
            contact_shadows: false,
            contact_length: 0.35,
            contact_strength: 0.7,
            ssgi: false,
            ssgi_strength: 0.8,
            ssgi_radius: 1.5,
            volumetric: false,
            volumetric_density: 0.015,
            volumetric_anisotropy: 0.5,
            volumetric_distance: 25.0,
            sky_rotation: 0.0,
            panorama: Default::default(),
            sun_color: [3.0, 2.7, 2.2],
            sun_size: 2.0,
            environment: false,
            horizon: [0.45, 0.55, 0.7],
            zenith: [0.08, 0.2, 0.5],
            environment_strength: 0.5,
            bloom: false,
            bloom_intensity: 0.4,
            bloom_threshold: 1.0,
            bloom_radius: 0.6,
            vignette: false,
            vignette_amount: 0.35,
            vignette_size: 0.5,
            fog: false,
            fog_world_color: true,
            fog_color: [0.6, 0.65, 0.7],
            fog_density: 0.04,
            fog_start: 2.0,
            fog_height: 1.0,
            fog_falloff: 0.0,
            lens_dirt: false,
            lens_dirt_amount: 0.6,
            rain: false,
            rain_amount: 0.5,
            grain: false,
            grain_amount: 0.12,
            chroma: false,
            chroma_amount: 0.3,
            tone_look: Default::default(),
            temperature: crate::lens::NEUTRAL_KELVIN,
            lens: Default::default(),
            screen: Default::default(),
            bg_blur: Default::default(),
        }
    }
}

fn gamma(c: f32) -> f32 {
    c.max(0.0).powf(1.0 / 2.2)
}

impl Look {
    /// Exposure as a multiplier.
    pub fn exposure_gain(&self) -> f32 {
        2f32.powf(self.exposure)
    }

    /// White-balance multiplier for `warmth` (applied before the tonemap).
    pub fn warmth_gain(&self) -> [f32; 3] {
        let w = self.warmth.clamp(-1.0, 1.0);
        let k = crate::lens::kelvin_gain(self.temperature);
        [(1.0 + 0.18 * w) * k[0], (1.0 + 0.03 * w) * k[1], (1.0 - 0.18 * w) * k[2]]
    }

    /// CPU reference of the shader's color path (without lens effects):
    /// linear scene color → display (sRGB-encoded) color.
    pub fn display(&self, hdr: [f32; 3]) -> [f32; 3] {
        let e = self.exposure_gain();
        let wg = self.warmth_gain();
        let mut c = self.tonemap.apply_rgb([hdr[0] * e * wg[0], hdr[1] * e * wg[1], hdr[2] * e * wg[2]]);
        if matches!(self.tonemap, Tonemap::AgX | Tonemap::Filmic) {
            c = crate::lens::apply_tone_look(self.tone_look, c);
        }
        let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        for v in &mut c {
            *v = (l + (*v - l) * self.saturation).max(0.0);
            *v = ((gamma(*v) - 0.5) * self.contrast + 0.5).clamp(0.0, 1.0);
        }
        c
    }

    /// Scene value to clear the background with, so that with a neutral
    /// grade the background shows exactly the world color `world` (linear).
    pub fn background_hdr(&self, world: [f32; 3]) -> [f32; 3] {
        // Undo the tonemap and exposure only: the grade (warmth, contrast,
        // saturation) still tints the background on purpose.
        let e = self.exposure_gain().max(1e-4);
        self.tonemap.invert_rgb(world.map(|c| c.clamp(0.0, 1.0))).map(|c| c / e)
    }

    /// Any effect besides the tonemap/grade on? (Cheap path otherwise.)
    pub fn has_effects(&self) -> bool {
        self.ao || self.shafts || self.bloom || self.vignette || self.fog || self.lens_dirt || self.rain || self.grain || self.chroma || self.lens.any() || self.screen.is_on() || self.bg_blur.is_on()
    }
}

/// Depth of field of a camera (like a real lens: focus distance + f-stop).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dof {
    pub enabled: bool,
    /// Distance to the sharp plane (metres), used when no focus object.
    pub focus_distance: f32,
    /// Aperture f-stop: small (1.4) = very blurry background, big (16) = all sharp.
    pub f_stop: f32,
    /// Keep this object in focus (follows it when it moves).
    pub focus_object: Option<crate::scene::ObjId>,
}

impl Default for Dof {
    fn default() -> Self {
        Self { enabled: false, focus_distance: 10.0, f_stop: 2.8, focus_object: None }
    }
}

/// Full-frame sensor width (mm), the same as Blender's default camera.
pub const SENSOR_MM: f32 = 36.0;

impl Dof {
    /// Thin-lens blur size factor: the blur circle of a point at distance
    /// `z` is `k * |z - focus| / z` image widths. `fov_deg` is the
    /// horizontal field of view.
    pub fn coc_factor(&self, fov_deg: f32, focus: f32) -> f32 {
        let f = (SENSOR_MM * 0.5 / (fov_deg.to_radians() * 0.5).tan().max(1e-4)) / 1000.0; // focal length, m
        let n = self.f_stop.max(0.5);
        let focus = focus.max(f * 1.01 + 1e-3);
        (f * f / (n * (focus - f))) / (SENSOR_MM / 1000.0)
    }

    /// Blur circle diameter of a point at distance `z` (image widths).
    pub fn coc(&self, fov_deg: f32, focus: f32, z: f32) -> f32 {
        self.coc_factor(fov_deg, focus) * (z - focus).abs() / z.max(1e-4)
    }
}

/// One-click Looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookPreset {
    Natural,
    Cinematic,
    Dream,
    Night,
    Retro,
    Comic,
    Rainy,
    Misty,
    RealCamera,
    Realistic,
}

impl LookPreset {
    pub const ALL: [LookPreset; 10] = [
        LookPreset::Realistic,
        LookPreset::Natural,
        LookPreset::Cinematic,
        LookPreset::Dream,
        LookPreset::Night,
        LookPreset::Retro,
        LookPreset::Comic,
        LookPreset::Rainy,
        LookPreset::Misty,
        LookPreset::RealCamera,
    ];

    pub fn name(self) -> &'static str {
        match self {
            LookPreset::Natural => "Natural",
            LookPreset::Cinematic => "Cinematic",
            LookPreset::Dream => "Dream",
            LookPreset::Night => "Night",
            LookPreset::Retro => "Retro",
            LookPreset::Comic => "Comic",
            LookPreset::Rainy => "Rainy",
            LookPreset::Misty => "Misty",
            LookPreset::RealCamera => "Real Camera",
            LookPreset::Realistic => "Realistic",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            LookPreset::Natural => "Clean image, no effects",
            LookPreset::Cinematic => "Film contrast, soft glow, dark corners and grain",
            LookPreset::Dream => "Strong soft glow, bright and gentle colors",
            LookPreset::Night => "Dark and blue, glowing lights",
            LookPreset::Retro => "Warm faded colors, grain and lens fringes",
            LookPreset::Comic => "Punchy colors and strong contrast",
            LookPreset::Rainy => "Rain drops on the lens, cold mist",
            LookPreset::Misty => "Low fog that hugs the ground",
            LookPreset::Realistic => "Physical sky, soft shadows, AgX colors and occlusion: a believable image in one click",
            LookPreset::RealCamera => "Like a real camera: AgX colors, motion blur, bokeh, lens flares and edge detail",
        }
    }

    pub fn look(self) -> Look {
        let base = Look::default();
        match self {
            LookPreset::Realistic => crate::realism::realistic_preset(),
            LookPreset::Natural => base,
            LookPreset::Cinematic => Look {
                contrast: 1.12,
                saturation: 0.92,
                warmth: 0.15,
                bloom: true,
                bloom_intensity: 0.35,
                bloom_threshold: 0.9,
                vignette: true,
                vignette_amount: 0.45,
                grain: true,
                grain_amount: 0.08,
                ..base
            },
            LookPreset::Dream => Look {
                tonemap: Tonemap::Soft,
                exposure: 0.35,
                contrast: 0.9,
                saturation: 1.1,
                warmth: 0.1,
                bloom: true,
                bloom_intensity: 0.9,
                bloom_threshold: 0.55,
                bloom_radius: 0.85,
                vignette: true,
                vignette_amount: 0.25,
                lens_dirt: true,
                lens_dirt_amount: 0.5,
                ..base
            },
            LookPreset::Night => Look {
                exposure: -0.8,
                contrast: 1.08,
                saturation: 0.75,
                warmth: -0.7,
                bloom: true,
                bloom_intensity: 0.7,
                bloom_threshold: 0.7,
                vignette: true,
                vignette_amount: 0.55,
                grain: true,
                grain_amount: 0.1,
                ..base
            },
            LookPreset::Retro => Look {
                contrast: 0.88,
                saturation: 0.7,
                warmth: 0.55,
                vignette: true,
                vignette_amount: 0.5,
                vignette_size: 0.65,
                grain: true,
                grain_amount: 0.22,
                chroma: true,
                chroma_amount: 0.5,
                ..base
            },
            LookPreset::Comic => Look {
                tonemap: Tonemap::Standard,
                exposure: 0.2,
                contrast: 1.35,
                saturation: 1.45,
                vignette: true,
                vignette_amount: 0.2,
                ..base
            },
            LookPreset::Rainy => Look {
                contrast: 1.05,
                saturation: 0.8,
                warmth: -0.35,
                fog: true,
                fog_density: 0.035,
                fog_start: 3.0,
                rain: true,
                rain_amount: 0.6,
                bloom: true,
                bloom_intensity: 0.3,
                vignette: true,
                vignette_amount: 0.3,
                ..base
            },
            LookPreset::Misty => Look {
                tonemap: Tonemap::Soft,
                contrast: 0.95,
                saturation: 0.9,
                fog: true,
                fog_density: 0.12,
                fog_start: 1.0,
                fog_height: 0.5,
                fog_falloff: 1.5,
                bloom: true,
                bloom_intensity: 0.25,
                ..base
            },
            LookPreset::RealCamera => Look {
                tonemap: Tonemap::AgX,
                tone_look: crate::lens::ToneLook::Punchy,
                exposure: 0.3,
                bloom: true,
                bloom_intensity: 0.3,
                bloom_threshold: 1.2,
                vignette: true,
                vignette_amount: 0.28,
                grain: true,
                grain_amount: 0.06,
                chroma: true,
                chroma_amount: 0.15,
                ao: true,
                lens: crate::lens::LensFx {
                    motion_blur: true,
                    bokeh: true,
                    glare: true,
                    cavity: true,
                    ..Default::default()
                },
                ..base
            },
        }
    }

    /// The preset this look is exactly equal to, if any.
    pub fn matching(look: &Look) -> Option<LookPreset> {
        LookPreset::ALL.into_iter().find(|p| {
            let mut l = p.look();
            l.enabled = look.enabled;
            // The filter and the background blur are separate from the preset.
            l.screen = look.screen.clone();
            l.bg_blur = look.bg_blur.clone();
            &l == look
        })
    }
}

/// A Look the user saved under a name (kept in the app preferences, so it
/// is available in every file).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NamedLook {
    pub name: String,
    pub look: Look,
}

/// Procedural "dirty lens" image (RGBA8, `size`×`size`): soft smudges and a
/// few streaks, brighter where light blooms. Deterministic.
pub fn lens_dirt(size: u32) -> Vec<u8> {
    let s = size.max(8) as usize;
    let mut acc = vec![0f32; s * s];
    let mut seed = 0x9e37_79b9u32;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed as f32) / (u32::MAX as f32)
    };
    // Round smudges of many sizes.
    for i in 0..70 {
        let (cx, cy) = (rnd() * s as f32, rnd() * s as f32);
        let r = (0.01 + rnd().powf(2.5) * 0.12) * s as f32;
        let a = 0.15 + rnd() * if i < 10 { 0.25 } else { 0.6 };
        let (x0, x1) = (((cx - r).floor().max(0.0)) as usize, ((cx + r).ceil() as usize).min(s - 1));
        let (y0, y1) = (((cy - r).floor().max(0.0)) as usize, ((cy + r).ceil() as usize).min(s - 1));
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() / r;
                if d < 1.0 {
                    let rim = if i % 3 == 0 { 0.6 + 0.4 * d * d } else { 1.0 };
                    acc[y * s + x] += a * (1.0 - d * d) * rim;
                }
            }
        }
    }
    // Wiped streaks.
    for _ in 0..6 {
        let (mut x, mut y) = (rnd() * s as f32, rnd() * s as f32);
        let ang = rnd() * std::f32::consts::TAU;
        let (dx, dy) = (ang.cos(), ang.sin());
        let len = (0.2 + rnd() * 0.4) * s as f32;
        for _ in 0..len as usize {
            x += dx;
            y += dy;
            if x >= 1.0 && y >= 1.0 && (x as usize) < s - 1 && (y as usize) < s - 1 {
                acc[y as usize * s + x as usize] += 0.12;
            }
        }
    }
    let mut out = vec![0u8; s * s * 4];
    for (i, v) in acc.iter().enumerate() {
        let b = ((v.min(1.0) * 0.85 + 0.04) * 255.0) as u8;
        out[i * 4..i * 4 + 4].copy_from_slice(&[b, b, b, 255]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_look_disables_lighting_and_medium_is_bounded() {
        let old: Look=serde_json::from_str("{}").unwrap();
        assert!(!old.shadows && !old.ao && !old.shafts && !old.environment);
        assert_eq!(old.lighting_quality,Quality::Medium);
        assert_eq!(old.lighting_quality.shadow_size(),1024);
        assert_eq!(old.lighting_quality.ao_samples(),8);
        let custom=Look {shadows:true,shadow_light:Some(42),shadow_bias:0.003,shadow_distance:25.0,
            environment:true,horizon:[0.2,0.4,0.6],zenith:[0.1,0.2,0.3],ao:true,shafts:true,..old};
        let back: Look=serde_json::from_str(&serde_json::to_string(&custom).unwrap()).unwrap();
        assert_eq!(custom,back);
        assert!(Quality::ALL.into_iter().all(|q| q.shadow_size()<=2048 && q.ao_samples()<=16));
    }

    #[test]
    fn realistic_effects_are_off_by_default_and_old_files_open() {
        let l: Look = serde_json::from_str("{\"fog\":true}").unwrap();
        assert!(l.fog && !l.ssr && !l.ssgi && !l.contact_shadows && !l.volumetric);
        assert!(l.shadow_softness > 0.0);
        let q = Quality::ALL;
        // Higher quality never means fewer taps; Low stays light for phones.
        for f in [Quality::ssr_steps, Quality::contact_steps, Quality::gi_samples, Quality::volumetric_steps, Quality::soft_shadow_samples] {
            assert!(f(q[0]) <= f(q[1]) && f(q[1]) <= f(q[2]));
        }
        assert!(q[2].soft_shadow_samples() <= 32 && q[2].ssr_steps() <= 64);
        let on = Look { ssr: true, ssgi: true, volumetric: true, contact_shadows: true, ..Look::default() };
        let back: Look = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert_eq!(on, back);
    }

    #[test]
    fn old_object_defaults_to_casting_and_receiving_shadows() {
        let obj=crate::scene::Object::new(1,"legacy",crate::scene::ObjKind::Mesh(crate::mesh::MeshRef::new(crate::primitives::cube(2.0))));
        let mut json=serde_json::to_value(obj).unwrap();
        json.as_object_mut().unwrap().remove("cast_shadow");
        json.as_object_mut().unwrap().remove("receive_shadow");
        let mut old: crate::scene::Object=serde_json::from_value(json).unwrap();
        assert!(old.cast_shadow && old.receive_shadow);
        old.cast_shadow=false; old.receive_shadow=false;
        let back: crate::scene::Object=serde_json::from_str(&serde_json::to_string(&old).unwrap()).unwrap();
        assert!(!back.cast_shadow && !back.receive_shadow);
    }

    #[test]
    fn tonemaps_invert() {
        for t in Tonemap::ALL {
            for y in [0.0, 0.01, 0.1, 0.3, 0.5, 0.8, 0.95] {
                let x = t.invert(y);
                assert!((t.apply(x) - y).abs() < 1e-3, "{t:?} {y} -> {x} -> {}", t.apply(x));
            }
        }
    }

    #[test]
    fn default_look_matches_old_material_preview() {
        // Material Preview used ACES then gamma 2.2 in the mesh shader.
        let l = Look::default();
        for v in [0.0, 0.05, 0.4, 1.0, 3.0] {
            let old = gamma(Tonemap::Filmic.apply(v));
            let new = l.display([v, v, v]);
            assert!((old - new[0]).abs() < 1e-4);
        }
    }

    #[test]
    fn background_keeps_the_world_color() {
        for t in Tonemap::ALL {
            // AgX cannot show very saturated colors (it compresses them), so
            // it is checked with a softer one.
            let world = if t == Tonemap::AgX { [0.25, 0.3, 0.4] } else { [0.05, 0.2, 0.7] };
            let l = Look { tonemap: t, exposure: 0.7, ..Look::default() };
            let shown = l.display(l.background_hdr(world));
            for i in 0..3 {
                assert!((shown[i] - gamma(world[i])).abs() < 2e-3, "{t:?}: {shown:?}");
            }
        }
    }

    #[test]
    fn dof_is_sharp_at_focus_and_blurs_away() {
        let d = Dof { enabled: true, focus_distance: 5.0, f_stop: 2.8, focus_object: None };
        let fov = 39.6; // 50 mm lens
        assert!(d.coc(fov, 5.0, 5.0) < 1e-6);
        let far = d.coc(fov, 5.0, 1000.0);
        // 50 mm f/2.8 focused at 5 m: background blur ≈ 0.5 % of the width.
        assert!(far > 0.003 && far < 0.008, "{far}");
        let wide_open = Dof { f_stop: 1.4, ..d.clone() }.coc(fov, 5.0, 1000.0);
        assert!(wide_open > far * 1.9);
        assert!(d.coc(fov, 5.0, 2.0) > d.coc(fov, 5.0, 4.0));
    }

    #[test]
    fn presets_round_trip_and_match() {
        for p in LookPreset::ALL {
            assert_eq!(LookPreset::matching(&p.look()), Some(p));
            let json = serde_json::to_string(&p.look()).unwrap();
            let back: Look = serde_json::from_str(&json).unwrap();
            assert_eq!(back, p.look());
        }
        // Old files have no look: everything defaults.
        let l: Look = serde_json::from_str("{\"bloom\": true}").unwrap();
        assert!(l.bloom && l.enabled && l.contrast == 1.0);
    }

    #[test]
    fn lens_dirt_is_deterministic() {
        let a = lens_dirt(64);
        assert_eq!(a.len(), 64 * 64 * 4);
        assert_eq!(a, lens_dirt(64));
        assert!(a.chunks(4).any(|p| p[0] > 80));
    }
}
