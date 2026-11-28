//! Deterministic particle emitters: fire, smoke, sparks, snow, rain and
//! friends, a custom emitter, and imported Source Filmmaker (.pcf) systems.
//!
//! The simulation is a pure function of (parameters, seed, emitter matrix,
//! time): scrubbing the timeline or rendering always shows the same
//! particles on the same frame. Every particle's random values come from a
//! hash of its emission index, so a looping emitter can be re-simulated
//! from a short window instead of from time zero and still match.

use crate::forces::{self, FieldSrc};
use glam::{Mat4, Quat, Vec3};
use crate::realism::{blackbody, ember};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

// ---------------------------------------------------------------- presets

/// Built-in effect styles (Unity's `FxPresets`, same order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FxPreset {
    Rain,
    Snow,
    Dust,
    /// Ground-hugging cloud of kicked-up dust (impacts, cars, earthquakes).
    DustCloud,
    Smoke,
    Sparks,
    Fire,
    Explosion,
    Bubbles,
    Confetti,
    Magic,
    Laser,
}

impl FxPreset {
    pub const MENU: [FxPreset; 12] = [
        FxPreset::Rain,
        FxPreset::Snow,
        FxPreset::Dust,
        FxPreset::DustCloud,
        FxPreset::Smoke,
        FxPreset::Sparks,
        FxPreset::Fire,
        FxPreset::Explosion,
        FxPreset::Bubbles,
        FxPreset::Confetti,
        FxPreset::Magic,
        FxPreset::Laser,
    ];

    pub fn id(self) -> &'static str {
        match self {
            FxPreset::Rain => "rain",
            FxPreset::Snow => "snow",
            FxPreset::Dust => "dust",
            FxPreset::DustCloud => "dust_cloud",
            FxPreset::Smoke => "smoke",
            FxPreset::Sparks => "sparks",
            FxPreset::Fire => "fire",
            FxPreset::Explosion => "explosion",
            FxPreset::Bubbles => "bubbles",
            FxPreset::Confetti => "confetti",
            FxPreset::Magic => "magic",
            FxPreset::Laser => "laser",
        }
    }

    /// English name (also the translation key).
    pub fn name(self) -> &'static str {
        match self {
            FxPreset::Rain => "Rain",
            FxPreset::Snow => "Snow",
            FxPreset::Dust => "Dust",
            FxPreset::DustCloud => "Dust Cloud",
            FxPreset::Smoke => "Smoke",
            FxPreset::Sparks => "Sparks",
            FxPreset::Fire => "Fire",
            FxPreset::Explosion => "Explosion",
            FxPreset::Bubbles => "Bubbles",
            FxPreset::Confetti => "Confetti",
            FxPreset::Magic => "Magic",
            FxPreset::Laser => "Laser",
        }
    }

    pub fn from_id(id: &str) -> Option<FxPreset> {
        Self::MENU.iter().copied().find(|p| p.id() == id)
    }
}

pub const PRESET_CUSTOM: &str = "custom";
pub const PRESET_PCF: &str = "pcf";

/// Display name of any emitter preset id (built-in, custom or .pcf).
pub fn preset_name(id: &str) -> &'static str {
    if id == PRESET_CUSTOM {
        "Custom"
    } else if id == PRESET_PCF {
        "SFM (.pcf)"
    } else {
        FxPreset::from_id(id).map(|p| p.name()).unwrap_or("Custom")
    }
}

// ------------------------------------------------------------------ params

/// Procedural particle sprite (drawn by the renderer, no textures needed).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ParticleTex {
    #[default]
    Dot,
    Puff,
    Streak,
    Star,
    Ring,
    Square,
    Bubble,
}

impl ParticleTex {
    pub const ALL: [ParticleTex; 7] =
        [ParticleTex::Dot, ParticleTex::Puff, ParticleTex::Streak, ParticleTex::Star, ParticleTex::Ring, ParticleTex::Square, ParticleTex::Bubble];

    pub fn name(self) -> &'static str {
        match self {
            ParticleTex::Dot => "Dot",
            ParticleTex::Puff => "Puff",
            ParticleTex::Streak => "Streak",
            ParticleTex::Star => "Star",
            ParticleTex::Ring => "Ring",
            ParticleTex::Square => "Square",
            ParticleTex::Bubble => "Bubble",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            ParticleTex::Dot => "dot",
            ParticleTex::Puff => "puff",
            ParticleTex::Streak => "streak",
            ParticleTex::Star => "star",
            ParticleTex::Ring => "ring",
            ParticleTex::Square => "square",
            ParticleTex::Bubble => "bubble",
        }
    }

    /// Number passed to the shader (must match its sprite functions).
    pub fn shader_id(self) -> f32 {
        match self {
            ParticleTex::Dot => 0.0,
            ParticleTex::Puff => 1.0,
            ParticleTex::Streak => 2.0,
            ParticleTex::Star => 3.0,
            ParticleTex::Ring => 4.0,
            ParticleTex::Square => 5.0,
            ParticleTex::Bubble => 6.0,
        }
    }

    pub fn from_id(id: &str) -> ParticleTex {
        Self::ALL.iter().copied().find(|t| t.id() == id).unwrap_or(ParticleTex::Dot)
    }
}

/// Where new particles appear (emitter-local space).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum EmitShape {
    #[default]
    Point,
    Sphere { min_r: f32, max_r: f32 },
    Box { half: [f32; 3], center: [f32; 3] },
    /// Flat disc facing +Z (for cones: fire, smoke, sparks).
    Disc { radius: f32 },
}

/// Everything the simulation and rendering need. Presets, the custom
/// emitter and imported .pcf systems all resolve to this.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmitterParams {
    /// Continuous emission per second (0 = none).
    #[serde(default)]
    pub rate: f32,
    /// Emission window: start (s) and length (0 = forever).
    #[serde(default)]
    pub rate_start: f32,
    #[serde(default)]
    pub rate_duration: f32,
    /// One burst of this many particles at `burst_time` (0 = none).
    #[serde(default)]
    pub burst: u32,
    #[serde(default)]
    pub burst_time: f32,
    /// A second, staggered burst (the explosion's late debris).
    #[serde(default)]
    pub burst2: u32,
    #[serde(default)]
    pub burst2_time: f32,
    /// Plays once from the emitter's start frame instead of looping.
    #[serde(default)]
    pub one_shot: bool,
    /// Extra delay before anything is emitted (child .pcf systems).
    #[serde(default)]
    pub delay: f32,
    #[serde(default)]
    pub life_min: f32,
    #[serde(default)]
    pub life_max: f32,
    /// Speed along the emission direction (m/s).
    #[serde(default)]
    pub speed_min: f32,
    #[serde(default)]
    pub speed_max: f32,
    /// Cone half-angle around local +Z, in degrees (180 = everywhere).
    #[serde(default)]
    pub spread_deg: f32,
    /// Fly outward from the spawn point (Source sphere emission).
    #[serde(default)]
    pub radial: bool,
    /// Extra random velocity box, emitter-local (m/s).
    #[serde(default)]
    pub vel_min: [f32; 3],
    #[serde(default)]
    pub vel_max: [f32; 3],
    #[serde(default)]
    pub gravity: Vec3,
    /// Linear drag (1/s).
    #[serde(default)]
    pub drag: f32,
    /// Pull toward the emitter center (m/s/s).
    #[serde(default)]
    pub pull: f32,
    /// Swirl around the emitter's up axis (radians/s).
    #[serde(default)]
    pub twist: f32,
    /// Wobble force (m/s/s).
    #[serde(default)]
    pub noise: f32,
    /// Particle diameter in metres.
    #[serde(default)]
    pub size_min: f32,
    #[serde(default)]
    pub size_max: f32,
    /// Size multiplier over life: start -> end by `size_end_time` (0-1).
    #[serde(default)]
    pub size_start: f32,
    #[serde(default)]
    pub size_end: f32,
    #[serde(default)]
    pub size_end_time: f32,
    /// Start color: each particle picks between the two (or the palette).
    #[serde(default)]
    pub color1: [f32; 4],
    #[serde(default)]
    pub color2: [f32; 4],
    /// Extra colors to pick from instead of blending color1/color2.
    #[serde(default)]
    pub palette: Vec<[f32; 4]>,
    /// Color drift over life (toward `color_fade` between the two times).
    #[serde(default)]
    pub color_fade: [f32; 4],
    #[serde(default)]
    pub has_color_fade: bool,
    #[serde(default)]
    pub fade_start: f32,
    #[serde(default)]
    pub fade_end: f32,
    /// Alpha ramps as fractions of the lifetime.
    #[serde(default)]
    pub fade_in: f32,
    #[serde(default)]
    pub fade_out: f32,
    /// Spin around the view axis (radians/s).
    #[serde(default)]
    pub spin_min: f32,
    #[serde(default)]
    pub spin_max: f32,
    #[serde(default)]
    pub random_rotation: bool,
    /// Simulate in emitter space (moves with the emitter) instead of world.
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub additive: bool,
    #[serde(default)]
    pub tex: ParticleTex,
    /// Extra elongation along the velocity (0 = round billboard).
    #[serde(default)]
    pub stretch: f32,
    #[serde(default)]
    pub shape: EmitShape,
    #[serde(default)]
    pub max_particles: u32,
}

impl Default for EmitterParams {
    /// A pleasant starting point for the custom emitter (warm sparks).
    fn default() -> Self {
        Self {
            rate: 60.0,
            rate_start: 0.0,
            rate_duration: 0.0,
            burst: 0,
            burst_time: 0.0,
            burst2: 0,
            burst2_time: 0.0,
            one_shot: false,
            delay: 0.0,
            life_min: 0.8,
            life_max: 1.4,
            speed_min: 2.0,
            speed_max: 4.0,
            spread_deg: 30.0,
            radial: false,
            vel_min: [0.0; 3],
            vel_max: [0.0; 3],
            gravity: Vec3::ZERO,
            drag: 0.0,
            pull: 0.0,
            twist: 0.0,
            noise: 0.0,
            size_min: 0.05,
            size_max: 0.1,
            size_start: 1.0,
            size_end: 0.2,
            size_end_time: 1.0,
            color1: [1.0, 0.9, 0.6, 1.0],
            color2: [1.0, 0.5, 0.15, 1.0],
            palette: Vec::new(),
            color_fade: [1.0, 1.0, 1.0, 1.0],
            has_color_fade: false,
            fade_start: 0.0,
            fade_end: 1.0,
            fade_in: 0.0,
            fade_out: 0.5,
            spin_min: 0.0,
            spin_max: 0.0,
            random_rotation: false,
            local: false,
            additive: true,
            tex: ParticleTex::Dot,
            stretch: 0.0,
            shape: EmitShape::Point,
            max_particles: 1000,
        }
    }
}

impl FxPreset {
    /// Preset numbers, ported from Unity's `ConfigureFx` (metres, Z-up).
    pub fn defaults(self) -> EmitterParams {
        let mut p = EmitterParams::default();
        match self {
            FxPreset::Rain => {
                p.rate = 700.0;
                p.life_min = 1.1;
                p.life_max = 1.1;
                p.speed_min = 0.0;
                p.speed_max = 0.0;
                p.size_min = 0.025;
                p.size_max = 0.04;
                p.color1 = [0.78, 0.84, 0.95, 0.55];
                p.color2 = p.color1;
                p.vel_min = [-0.6, 0.0, -17.0];
                p.vel_max = p.vel_min;
                p.shape = EmitShape::Box { half: [4.0, 4.0, 0.05], center: [0.0, 0.0, 9.0] };
                p.tex = ParticleTex::Streak;
                p.stretch = 2.0;
                p.additive = false;
                p.fade_out = 0.0;
                p.local = true;
                p.max_particles = 6000;
            }
            FxPreset::Snow => {
                p.rate = 250.0;
                p.life_min = 7.0;
                p.life_max = 7.0;
                p.speed_min = 0.0;
                p.speed_max = 0.0;
                p.size_min = 0.04;
                p.size_max = 0.11;
                p.color1 = [1.0, 1.0, 1.0, 0.9];
                p.color2 = p.color1;
                p.vel_min = [0.1, 0.0, -1.1];
                p.vel_max = p.vel_min;
                p.shape = EmitShape::Box { half: [4.0, 4.0, 0.05], center: [0.0, 0.0, 7.0] };
                p.noise = 1.5;
                p.tex = ParticleTex::Dot;
                p.additive = false;
                p.fade_out = 0.0;
                p.local = true;
                p.max_particles = 5000;
            }
            FxPreset::Dust => {
                p.rate = 45.0;
                p.life_min = 5.0;
                p.life_max = 8.0;
                p.speed_min = 0.02;
                p.speed_max = 0.08;
                p.spread_deg = 180.0;
                p.shape = EmitShape::Sphere { min_r: 0.0, max_r: 3.0 };
                p.size_min = 0.015;
                p.size_max = 0.045;
                p.color1 = [1.0, 0.93, 0.78, 0.6];
                p.color2 = p.color1;
                p.noise = 0.3;
                p.fade_in = 0.15;
                p.fade_out = 0.25;
                p.tex = ParticleTex::Dot;
                p.additive = true;
                p.max_particles = 800;
            }
            FxPreset::DustCloud => {
                // Puffs roll out low over the ground, grow, drift up a little
                // and settle; earthy, soft and not glowing.
                p.rate = 22.0;
                p.life_min = 2.5;
                p.life_max = 4.5;
                p.speed_min = 0.6;
                p.speed_max = 1.6;
                p.spread_deg = 80.0;
                p.shape = EmitShape::Disc { radius: 1.2 };
                p.vel_min = [-0.3, -0.3, 0.0];
                p.vel_max = [0.3, 0.3, 0.25];
                p.gravity = Vec3::new(0.0, 0.0, -0.25);
                p.drag = 1.4;
                p.size_min = 0.6;
                p.size_max = 1.1;
                p.size_start = 0.4;
                p.size_end = 2.8;
                p.size_end_time = 0.8;
                p.random_rotation = true;
                p.spin_min = -0.3;
                p.spin_max = 0.3;
                p.color1 = [0.62, 0.52, 0.4, 0.5];
                p.color2 = [0.72, 0.63, 0.5, 0.45];
                p.noise = 0.6;
                p.fade_in = 0.12;
                p.fade_out = 0.55;
                p.tex = ParticleTex::Puff;
                p.additive = false;
                p.max_particles = 400;
            }
            FxPreset::Smoke => {
                p.rate = 14.0;
                p.life_min = 4.0;
                p.life_max = 6.0;
                p.speed_min = 0.5;
                p.speed_max = 0.9;
                p.spread_deg = 12.0;
                p.shape = EmitShape::Disc { radius: 0.25 };
                p.size_min = 0.5;
                p.size_max = 0.9;
                p.size_start = 0.6;
                p.size_end = 3.2;
                p.random_rotation = true;
                p.spin_min = -0.4;
                p.spin_max = 0.4;
                // Fresh smoke is dark soot; it pales and thins as it mixes
                // with the air and slows down against the drag.
                p.color1 = [0.2, 0.2, 0.21, 0.6];
                p.color2 = [0.3, 0.3, 0.32, 0.55];
                p.color_fade = [0.62, 0.62, 0.65, 0.0];
                p.has_color_fade = true;
                p.fade_start = 0.2;
                p.fade_end = 1.0;
                p.drag = 0.35;
                p.noise = 1.0;
                p.fade_in = 0.15;
                p.fade_out = 0.25;
                p.tex = ParticleTex::Puff;
                p.additive = false;
                p.max_particles = 300;
            }
            FxPreset::Sparks => {
                p.rate = 70.0;
                p.life_min = 0.6;
                p.life_max = 1.3;
                p.speed_min = 2.5;
                p.speed_max = 6.0;
                p.spread_deg = 28.0;
                p.shape = EmitShape::Disc { radius: 0.05 };
                p.size_min = 0.02;
                p.size_max = 0.04;
                p.gravity = Vec3::new(0.0, 0.0, -8.83);
                p.color1 = [1.0, 0.95, 0.7, 1.0];
                p.color2 = [1.0, 0.55, 0.15, 1.0];
                p.color_fade = [0.9, 0.2, 0.05, 1.0];
                p.has_color_fade = true;
                p.fade_start = 0.5;
                p.fade_end = 1.0;
                p.fade_out = 0.5;
                p.tex = ParticleTex::Dot;
                p.stretch = 2.0;
                p.additive = true;
                p.max_particles = 800;
            }
            FxPreset::Fire => {
                p.rate = 55.0;
                p.life_min = 0.55;
                p.life_max = 0.95;
                p.speed_min = 1.1;
                p.speed_max = 1.9;
                p.spread_deg = 6.0;
                p.shape = EmitShape::Disc { radius: 0.22 };
                p.size_min = 0.45;
                p.size_max = 0.75;
                p.size_start = 1.0;
                p.size_end = 0.15;
                p.random_rotation = true;
                // Flame colours come from the temperature of the gas:
                // ~2600 K core, ~1700 K body, glowing red at the tip.
                let (core, body, tip) = (blackbody(2600.0), blackbody(1700.0), ember(1000.0));
                p.color1 = [core[0], core[1], core[2], 0.9];
                p.color2 = [body[0], body[1] * 0.9, body[2], 0.7];
                p.color_fade = [tip[0] * 0.9, tip[1], tip[2], 0.0];
                p.has_color_fade = true;
                p.fade_start = 0.5;
                p.fade_end = 1.0;
                p.fade_out = 0.5;
                p.noise = 3.0;
                p.tex = ParticleTex::Puff;
                p.additive = true;
                p.max_particles = 400;
            }
            FxPreset::Explosion => {
                p.rate = 0.0;
                p.burst = 140;
                p.burst_time = 0.0;
                p.burst2 = 60;
                p.burst2_time = 0.08;
                p.one_shot = true;
                p.life_min = 0.7;
                p.life_max = 1.6;
                p.speed_min = 3.0;
                p.speed_max = 8.0;
                p.spread_deg = 180.0;
                p.shape = EmitShape::Sphere { min_r: 0.0, max_r: 0.4 };
                p.size_min = 0.5;
                p.size_max = 1.2;
                p.size_start = 0.5;
                p.size_end = 2.6;
                p.random_rotation = true;
                p.color1 = [1.0, 1.0, 0.85, 1.0];
                p.color2 = [1.0, 0.55, 0.1, 0.9];
                p.color_fade = [0.25, 0.22, 0.2, 0.0];
                p.has_color_fade = true;
                p.fade_start = 0.4;
                p.fade_end = 1.0;
                p.fade_out = 0.6;
                p.drag = 1.2;
                p.tex = ParticleTex::Puff;
                p.additive = false;
                p.max_particles = 600;
            }
            FxPreset::Bubbles => {
                p.rate = 12.0;
                p.life_min = 5.0;
                p.life_max = 8.0;
                p.speed_min = 0.2;
                p.speed_max = 0.5;
                p.spread_deg = 15.0;
                p.shape = EmitShape::Box { half: [1.5, 1.5, 0.05], center: [0.0, 0.0, 0.0] };
                p.size_min = 0.1;
                p.size_max = 0.38;
                p.color1 = [0.85, 0.95, 1.0, 0.85];
                p.color2 = p.color1;
                p.noise = 0.8;
                p.fade_in = 0.15;
                p.fade_out = 0.25;
                p.tex = ParticleTex::Bubble;
                p.additive = false;
                p.max_particles = 400;
            }
            FxPreset::Confetti => {
                p.rate = 110.0;
                p.life_min = 3.0;
                p.life_max = 5.0;
                p.speed_min = 0.0;
                p.speed_max = 0.0;
                p.size_min = 0.05;
                p.size_max = 0.09;
                p.random_rotation = true;
                p.spin_min = -6.0;
                p.spin_max = 6.0;
                p.gravity = Vec3::new(0.0, 0.0, -1.18);
                p.palette = vec![
                    [1.0, 0.3, 0.4, 1.0],
                    [1.0, 0.85, 0.2, 1.0],
                    [0.3, 0.85, 1.0, 1.0],
                    [0.6, 1.0, 0.4, 1.0],
                    [0.8, 0.45, 1.0, 1.0],
                ];
                p.shape = EmitShape::Box { half: [3.0, 3.0, 0.05], center: [0.0, 0.0, 4.0] };
                p.noise = 4.0;
                p.fade_out = 0.0;
                p.tex = ParticleTex::Square;
                p.additive = false;
                p.max_particles = 1500;
            }
            FxPreset::Magic => {
                p.rate = 45.0;
                p.life_min = 1.0;
                p.life_max = 2.0;
                p.speed_min = 0.1;
                p.speed_max = 0.4;
                p.spread_deg = 180.0;
                p.shape = EmitShape::Sphere { min_r: 0.0, max_r: 0.6 };
                p.size_min = 0.06;
                p.size_max = 0.16;
                p.size_start = 1.0;
                p.size_end = 0.0;
                p.random_rotation = true;
                p.color1 = [0.75, 0.45, 1.0, 1.0];
                p.color2 = [0.35, 0.9, 1.0, 1.0];
                p.noise = 2.0;
                p.fade_out = 0.0;
                p.tex = ParticleTex::Star;
                p.additive = true;
                p.max_particles = 600;
            }
            FxPreset::Laser => {
                p.rate = 260.0;
                p.life_min = 0.35;
                p.life_max = 0.35;
                p.speed_min = 28.0;
                p.speed_max = 28.0;
                p.spread_deg = 0.0;
                p.shape = EmitShape::Disc { radius: 0.005 };
                p.size_min = 0.09;
                p.size_max = 0.09;
                p.color1 = [1.0, 0.15, 0.1, 1.0];
                p.color2 = p.color1;
                p.fade_out = 0.0;
                p.tex = ParticleTex::Streak;
                p.stretch = 5.0;
                p.additive = true;
                p.max_particles = 800;
            }
        }
        p
    }
}

// ------------------------------------------------------------------ emitter

/// One .pcf child system: a name plus its resolved parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmitterSystem {
    pub name: String,
    #[serde(default)]
    pub params: EmitterParams,
}

/// A particle emitter object: a preset, a custom setup, or .pcf systems.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Emitter {
    /// Preset id (`FxPreset::id`), `"custom"` or `"pcf"`.
    #[serde(default = "default_preset")]
    pub preset: String,
    #[serde(default = "default_seed")]
    pub seed: u32,
    /// Emission multiplier (0.05–4 in the UI).
    #[serde(default = "default_amount")]
    pub amount: f32,
    /// Frame one-shot effects (explosion, .pcf) start on.
    #[serde(default = "default_start")]
    pub start_frame: i32,
    /// Live parameters, used when `preset` is `"custom"`.
    #[serde(default)]
    pub custom: EmitterParams,
    /// Child systems, used when `preset` is `"pcf"`.
    #[serde(default)]
    pub systems: Vec<EmitterSystem>,
}

fn default_preset() -> String {
    "fire".to_string()
}
fn default_seed() -> u32 {
    1
}
fn default_amount() -> f32 {
    1.0
}
fn default_start() -> i32 {
    1
}

impl Default for Emitter {
    fn default() -> Self {
        Self {
            preset: default_preset(),
            seed: default_seed(),
            amount: default_amount(),
            start_frame: default_start(),
            custom: EmitterParams::default(),
            systems: Vec::new(),
        }
    }
}

impl Emitter {
    pub fn with_preset(preset: &str, seed: u32, start_frame: i32) -> Self {
        Self { preset: preset.to_string(), seed: seed.max(1), amount: 1.0, start_frame, ..Default::default() }
    }

    /// One-shot systems (explosion, .pcf) play from the start frame;
    /// looping presets run from time zero so they are fully developed.
    pub fn local_time(&self, t: f32, fps: f32, one_shot: bool) -> f32 {
        if one_shot {
            t - self.start_frame as f32 / fps.max(1.0)
        } else {
            t
        }
    }
}

/// Concrete (name, params) systems to simulate, with `amount` applied.
/// Like Unity, `amount` scales rates and bursts; the particle cap only
/// grows for .pcf systems (a surviving burst never rounds down to zero).
pub fn resolve_systems(e: &Emitter) -> Vec<(String, EmitterParams)> {
    let amount = e.amount.clamp(0.05, 4.0);
    let grow_max = e.preset == PRESET_PCF;
    let apply = |name: String, mut p: EmitterParams| {
        p.rate *= amount;
        for b in [&mut p.burst, &mut p.burst2] {
            if *b > 0 {
                *b = ((*b as f32 * amount).round() as u32).clamp(1, 5000);
            }
        }
        if grow_max {
            p.max_particles = ((p.max_particles as f32 * amount.max(1.0)).round() as u32).clamp(1, 8000);
        }
        (name, p)
    };
    if e.preset == PRESET_PCF && !e.systems.is_empty() {
        return e.systems.iter().map(|s| apply(s.name.clone(), s.params.clone())).collect();
    }
    if e.preset == PRESET_CUSTOM {
        return vec![apply("Custom".to_string(), e.custom.clone())];
    }
    match FxPreset::from_id(&e.preset) {
        Some(p) => vec![apply(p.name().to_string(), p.defaults())],
        None => vec![apply("Custom".to_string(), e.custom.clone())],
    }
}

// ------------------------------------------------------------- simulation

/// Fixed simulation step (120 Hz): scrubbing and rendering agree.
pub const STEP: f32 = 1.0 / 120.0;
/// Burst particles live in separate index streams (high bits set).
const BURST_FLAG: u64 = 1 << 63;
const BURST2_FLAG: u64 = 1 << 62;

/// One live particle. Local space when the system is `local`, else world.
#[derive(Clone, Debug)]
pub struct Live {
    pub index: u64,
    pub pos: Vec3,
    pub vel: Vec3,
    pub age: f32,
    pub life: f32,
    pub size: f32,
    pub rot: f32,
    pub spin: f32,
    pub tint: f32,
    pub seed: u64,
}

#[derive(Clone, Debug, Default)]
pub struct SysState {
    pub t: f32,
    /// Next continuous-emission index to spawn.
    pub next: u64,
    pub burst_done: bool,
    pub burst2_done: bool,
    pub live: Vec<Live>,
}

/// SplitMix64: tiny deterministic RNG (no new crates for this).
fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E3779B97F4A7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

fn hash01(seed: u64) -> f32 {
    // 24 bits of randomness in [0, 1).
    (splitmix(&mut seed.clone()) >> 40) as f32 / 16777216.0
}

fn spawn_seed(seed: u32, index: u64, salt: u64) -> u64 {
    let mut s = (seed as u64).wrapping_mul(0x9E3779B97F4A7C15) ^ index.wrapping_mul(0xBF58476D1CE4E5B9) ^ salt;
    splitmix(&mut s)
}

/// Birth time of continuous particle `i` (pure function of the index).
fn birth_time(p: &EmitterParams, i: u64) -> f32 {
    p.delay + p.rate_start + i as f32 / p.rate.max(1e-6)
}

/// How many continuous particles are born strictly before `t`.
fn emitted_before(p: &EmitterParams, t: f32) -> u64 {
    if p.rate <= 0.0 {
        return 0;
    }
    let span = t - p.delay - p.rate_start - 1e-4;
    if span <= 0.0 {
        return 0;
    }
    let mut n = (span * p.rate).floor() as u64 + 1;
    if p.rate_duration > 0.0 {
        n = n.min((p.rate_duration * p.rate).floor() as u64 + 1);
    }
    n
}

/// Window (seconds) a looping system must re-simulate to reach a steady
/// state at time `t`: the emission window plus the longest life. Lives are
/// clamped to 90 s at spawn, so the window always covers them.
fn window(p: &EmitterParams) -> f32 {
    (p.rate_duration + p.life_max.min(90.0) + 2.0).min(95.0)
}

/// State of one system at time `t`, simulated from scratch (one-shots) or
/// from the start of the steady-state window (looping presets).
pub fn state_at(params: &EmitterParams, seed: u32, matrix: Mat4, size_k: f32, t: f32) -> SysState {
    state_at_fields(params, seed, matrix, size_k, t, &[])
}

/// Like `state_at`, with force fields pushing the particles.
pub fn state_at_fields(params: &EmitterParams, seed: u32, matrix: Mat4, size_k: f32, t: f32, fields: &[FieldSrc]) -> SysState {
    let mut s = SysState::default();
    if t <= 0.0 {
        return s;
    }
    if params.one_shot {
        s.t = 0.0;
    } else {
        let t0 = (t - window(params)).max(0.0);
        s.t = t0;
        s.next = emitted_before(params, t0);
        s.burst_done = params.delay + params.burst_time < t0 - 1e-4;
        s.burst2_done = params.delay + params.burst2_time < t0 - 1e-4;
    }
    step_to_fields(&mut s, params, seed, matrix, size_k, t, fields);
    s
}

/// Advance a state to `target` (used to continue a cached state forward).
pub fn step_to(state: &mut SysState, params: &EmitterParams, seed: u32, matrix: Mat4, size_k: f32, target: f32) {
    step_to_fields(state, params, seed, matrix, size_k, target, &[]);
}

/// Like `step_to`, with force fields (wind, vortex...) pushing the particles.
pub fn step_to_fields(state: &mut SysState, params: &EmitterParams, seed: u32, matrix: Mat4, size_k: f32, target: f32, fields: &[FieldSrc]) {
    let rot_inv = matrix.to_scale_rotation_translation().1.inverse();
    let max_p = params.max_particles.max(1) as usize;
    while state.t < target - 1e-6 {
        let dt = STEP.min(target - state.t);
        let t1 = state.t + dt;
        // Continuous emission.
        if params.rate > 0.0 {
            loop {
                let b = birth_time(params, state.next);
                if b > t1 + 1e-4 {
                    break;
                }
                if params.rate_duration <= 0.0 || b <= params.delay + params.rate_start + params.rate_duration + 1e-4 {
                    state.live.push(spawn(params, seed, state.next, matrix, size_k));
                }
                state.next += 1;
            }
        }
        // Bursts.
        if !state.burst_done && params.burst > 0 && params.delay + params.burst_time <= t1 + 1e-4 {
            for k in 0..params.burst as u64 {
                state.live.push(spawn(params, seed, BURST_FLAG | k, matrix, size_k));
            }
            state.burst_done = true;
        }
        if !state.burst2_done && params.burst2 > 0 && params.delay + params.burst2_time <= t1 + 1e-4 {
            for k in 0..params.burst2 as u64 {
                state.live.push(spawn(params, seed, BURST2_FLAG | k, matrix, size_k));
            }
            state.burst2_done = true;
        }
        // Cap: drop the oldest first (deterministic: oldest age, then index).
        if state.live.len() > max_p {
            state.live.sort_by(|a, b| b.age.total_cmp(&a.age).then(a.index.cmp(&b.index)));
            state.live.truncate(max_p);
        }
        // Integrate. Local systems live in emitter space, so pull and
        // twist use the local origin and up axis; world systems use the
        // emitter's world position and up axis.
        let origin = if params.local { Vec3::ZERO } else { matrix.w_axis.truncate() };
        let axis = if params.local { Vec3::Z } else { matrix.z_axis.truncate().normalize_or(Vec3::Z) };
        let mut i = 0;
        while i < state.live.len() {
            let p = &mut state.live[i];
            p.age += dt;
            if p.age >= p.life {
                state.live.swap_remove(i);
                continue;
            }
            // Gravity + pull toward the emitter + wobble.
            let to_center = origin - p.pos;
            let dist = to_center.length();
            let mut acc = params.gravity;
            if params.pull > 0.0 && dist > 1e-6 {
                acc += to_center / dist * params.pull;
            }
            if params.noise > 0.0 {
                let h1 = hash01(p.seed ^ 0x1111) * TAU;
                let h2 = hash01(p.seed ^ 0x2222) * TAU;
                let h3 = hash01(p.seed ^ 0x3333) * TAU;
                let n = Vec3::new((p.age * 3.1 + h1).sin(), (p.age * 4.3 + h2).sin(), (p.age * 5.7 + h3).sin());
                acc += n.normalize_or(Vec3::X) * params.noise;
            }
            if !fields.is_empty() {
                let world_pos = if params.local { matrix.transform_point3(p.pos) } else { p.pos };
                let f = forces::accel(fields, world_pos, state.t);
                acc += if params.local { rot_inv * f } else { f };
            }
            p.vel += acc * dt;
            if params.drag > 0.0 {
                p.vel *= (-params.drag * dt).exp();
            }
            if params.twist != 0.0 && dist > 1e-6 {
                let q = Quat::from_axis_angle(axis, params.twist * dt);
                p.pos = origin + q * to_center * -1.0;
                p.vel = q * p.vel;
            }
            p.pos += p.vel * dt;
            i += 1;
        }
        state.t = t1;
    }
}

/// Birth a particle: all randomness from hashes of (seed, index).
fn spawn(params: &EmitterParams, seed: u32, index: u64, matrix: Mat4, size_k: f32) -> Live {
    let u = |salt: u64| hash01(spawn_seed(seed, index, salt));
    let life = lerp(params.life_min, params.life_max, u(1));
    let speed = lerp(params.speed_min, params.speed_max, u(2)) * size_k;
    // Direction: uniform within a cone around +Z (or the whole sphere).
    let spread = params.spread_deg.to_radians().clamp(0.0, PI);
    let (z, phi) = if spread >= PI - 0.02 {
        (1.0 - 2.0 * u(3), TAU * u(4))
    } else {
        (1.0 - u(3) * (1.0 - spread.cos()), TAU * u(4))
    };
    let s = (1.0 - z * z).max(0.0).sqrt();
    let cone_dir = Vec3::new(s * phi.cos(), s * phi.sin(), z);
    // Spawn offset in emitter space.
    let off = match params.shape {
        EmitShape::Point => Vec3::ZERO,
        EmitShape::Sphere { min_r, max_r } => {
            let (zz, pp) = (1.0 - 2.0 * u(5), TAU * u(6));
            let ss = (1.0 - zz * zz).max(0.0).sqrt();
            Vec3::new(ss * pp.cos(), ss * pp.sin(), zz) * lerp(min_r, max_r, u(7))
        }
        EmitShape::Box { half, center } => Vec3::new(
            center[0] + (2.0 * u(5) - 1.0) * half[0],
            center[1] + (2.0 * u(6) - 1.0) * half[1],
            center[2] + (2.0 * u(7) - 1.0) * half[2],
        ),
        EmitShape::Disc { radius } => {
            let (rr, pp) = (radius * u(5).sqrt(), TAU * u(6));
            Vec3::new(rr * pp.cos(), rr * pp.sin(), 0.0)
        }
    };
    let vel_box = Vec3::new(
        lerp(params.vel_min[0], params.vel_max[0], u(8)),
        lerp(params.vel_min[1], params.vel_max[1], u(9)),
        lerp(params.vel_min[2], params.vel_max[2], u(10)),
    ) * size_k;
    let dir = if params.radial { off.try_normalize().unwrap_or(cone_dir) } else { cone_dir };
    let rot = matrix.to_scale_rotation_translation().1;
    let (pos, vel) = if params.local {
        (off, dir * speed + vel_box)
    } else {
        (matrix.transform_point3(off), rot * (dir * speed + vel_box))
    };
    Live {
        index,
        pos,
        vel,
        age: 0.0,
        // Clamped so the re-simulation window always covers the longest
        // life (the UI and .pcf import cap lives at 30 s anyway).
        life: life.clamp(0.01, 90.0),
        size: lerp(params.size_min, params.size_max, u(11)),
        rot: if params.random_rotation { TAU * u(12) } else { 0.0 },
        spin: lerp(params.spin_min, params.spin_max, u(13)),
        tint: u(14),
        seed: spawn_seed(seed, index, 0x5EED),
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// ------------------------------------------------------------------ render

/// One particle ready to draw: world-space quad parameters.
#[derive(Clone, Debug)]
pub struct ParticleView {
    pub pos: Vec3,
    pub vel: Vec3,
    pub size: f32,
    pub rot: f32,
    pub color: [f32; 4],
    pub tex: ParticleTex,
    pub additive: bool,
    pub stretch: f32,
}

/// Evaluate a live particle for rendering (color over life, size, spin).
pub fn view(p: &Live, params: &EmitterParams, matrix: Mat4, size_k: f32) -> ParticleView {
    let age01 = (p.age / p.life).clamp(0.0, 1.0);
    let mut rgb = if params.palette.is_empty() {
        let a = Vec3::from_slice(&params.color1[..3]);
        let b = Vec3::from_slice(&params.color2[..3]);
        a.lerp(b, p.tint)
    } else {
        let i = ((p.tint * params.palette.len() as f32) as usize).min(params.palette.len() - 1);
        Vec3::from_slice(&params.palette[i][..3])
    };
    let mut alpha = if params.palette.is_empty() {
        lerp(params.color1[3], params.color2[3], p.tint)
    } else {
        let i = ((p.tint * params.palette.len() as f32) as usize).min(params.palette.len() - 1);
        params.palette[i][3]
    };
    if params.has_color_fade {
        let f = Vec3::from_slice(&params.color_fade[..3]);
        rgb = rgb.lerp(f, smoothstep(params.fade_start, params.fade_end, age01));
        alpha *= lerp(1.0, params.color_fade[3], smoothstep(params.fade_start, params.fade_end, age01));
    }
    if params.fade_in > 0.001 {
        alpha *= (age01 / params.fade_in).min(1.0);
    }
    if params.fade_out > 0.001 {
        alpha *= ((1.0 - age01) / params.fade_out).min(1.0);
    }
    let grow = lerp(params.size_start, params.size_end, (age01 / params.size_end_time.max(0.02)).min(1.0));
    let rot = matrix.to_scale_rotation_translation().1;
    ParticleView {
        pos: if params.local { matrix.transform_point3(p.pos) } else { p.pos },
        vel: if params.local { rot * p.vel } else { p.vel },
        size: (p.size * grow * size_k).max(0.0),
        rot: p.rot + p.spin * p.age,
        color: [rgb.x, rgb.y, rgb.z, alpha.clamp(0.0, 1.0)],
        tex: params.tex,
        additive: params.additive,
        stretch: params.stretch,
    }
}

/// Uniform scale factor of a matrix (for particle sizes and speeds).
pub fn uniform_scale(m: Mat4) -> f32 {
    let (s, _, _) = m.to_scale_rotation_translation();
    (s.x * s.y * s.z).abs().cbrt().max(1e-3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_presets_are_sane() {
        for p in FxPreset::MENU {
            let d = p.defaults();
            assert!(d.rate > 0.0 || d.burst > 0, "{:?} emits nothing", p);
            assert!(d.life_max > 0.0 && d.life_min <= d.life_max, "{:?} life", p);
            assert!(d.size_max > 0.0, "{:?} size", p);
            assert!(d.max_particles > 0, "{:?} max", p);
            assert!(d.color1.iter().all(|c| c.is_finite()), "{:?} color", p);
        }
    }

    #[test]
    fn rain_smoke_and_dust_are_ready_to_use() {
        // Added with one click, each preset shows particles within a couple of
        // seconds, stays near its emitter and keeps a visible size and color.
        for p in [FxPreset::Rain, FxPreset::Smoke, FxPreset::Dust, FxPreset::DustCloud] {
            let d = p.defaults();
            let s = state_at(&d, 1, Mat4::IDENTITY, 1.0, 3.0);
            assert!(s.live.len() > 10, "{p:?} shows only {} particles", s.live.len());
            assert!(s.live.len() <= d.max_particles as usize);
            for l in &s.live {
                assert!(l.pos.is_finite() && l.pos.length() < 30.0, "{p:?} particle far away: {}", l.pos);
                assert!(l.size > 0.0);
            }
            assert!(d.color1[3] > 0.2, "{p:?} is invisible");
            assert_eq!(FxPreset::from_id(p.id()), Some(p));
        }
        // Rain falls; smoke and the dust cloud rise from the ground.
        let mean_vz = |p: FxPreset| {
            let s = state_at(&p.defaults(), 1, Mat4::IDENTITY, 1.0, 3.0);
            s.live.iter().map(|l| l.vel.z).sum::<f32>() / s.live.len() as f32
        };
        assert!(mean_vz(FxPreset::Rain) < -5.0);
        assert!(mean_vz(FxPreset::Smoke) > 0.0);
        let cloud = state_at(&FxPreset::DustCloud.defaults(), 1, Mat4::IDENTITY, 1.0, 3.0);
        let top = cloud.live.iter().map(|l| l.pos.z).fold(f32::MIN, f32::max);
        assert!(top < 4.0, "the dust cloud stays low ({top} m)");
    }

    #[test]
    fn simulation_is_deterministic() {
        let p = FxPreset::Fire.defaults();
        let snap = |s: &SysState| {
            let mut v: Vec<[f32; 9]> =
                s.live.iter().map(|l| [l.pos.x, l.pos.y, l.pos.z, l.vel.x, l.vel.y, l.vel.z, l.age, l.size, l.rot]).collect();
            v.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])).then(a[2].total_cmp(&b[2])));
            v
        };
        let a = snap(&state_at(&p, 7, Mat4::IDENTITY, 1.0, 2.5));
        let b = snap(&state_at(&p, 7, Mat4::IDENTITY, 1.0, 2.5));
        assert!(!a.is_empty());
        assert_eq!(a, b);
        // A different seed gives different particles.
        let c = snap(&state_at(&p, 8, Mat4::IDENTITY, 1.0, 2.5));
        assert_ne!(a, c);
    }

    #[test]
    fn continuing_matches_scratch() {
        // Explosion is one-shot, so both paths simulate from zero.
        let p = FxPreset::Explosion.defaults();
        let m = Mat4::IDENTITY;
        let direct = state_at(&p, 3, m, 1.0, 2.0);
        let mut cont = state_at(&p, 3, m, 1.0, 1.0);
        step_to(&mut cont, &p, 3, m, 1.0, 2.0);
        assert_eq!(direct.live.len(), cont.live.len());
        for (a, b) in direct.live.iter().zip(&cont.live) {
            assert!((a.pos - b.pos).length() < 1e-3, "scrub mismatch: {} vs {}", a.pos, b.pos);
        }
    }

    #[test]
    fn looping_window_stays_bounded() {
        let p = FxPreset::Fire.defaults();
        // Far down the timeline the windowed re-simulation still gives a
        // steady flame instead of simulating from zero.
        let s = state_at(&p, 11, Mat4::IDENTITY, 1.0, 50.0);
        assert!((20..70).contains(&s.live.len()), "steady flame: {} particles", s.live.len());
    }

    #[test]
    fn nothing_before_time_zero() {
        let p = FxPreset::Explosion.defaults();
        assert!(state_at(&p, 1, Mat4::IDENTITY, 1.0, -1.0).live.is_empty());
        assert!(state_at(&p, 1, Mat4::IDENTITY, 1.0, 0.0).live.is_empty());
    }

    #[test]
    fn burst_fires_once() {
        let p = FxPreset::Explosion.defaults();
        // Staggered: 140 at t=0, then 60 more at t=0.08.
        let early = state_at(&p, 1, Mat4::IDENTITY, 1.0, 0.05);
        assert_eq!(early.live.len(), 140);
        let s = state_at(&p, 1, Mat4::IDENTITY, 1.0, 0.5);
        assert_eq!(s.live.len(), 200);
        assert!(s.live.iter().all(|l| l.age <= 0.5 + 1e-3));
    }

    #[test]
    fn looping_continuation_matches_scratch() {
        // A looping flame continued from a cached state matches a fresh
        // windowed simulation particle by particle (emission indices are
        // global, so both paths birth the same particles).
        let p = FxPreset::Fire.defaults();
        let m = Mat4::IDENTITY;
        let direct = state_at(&p, 9, m, 1.0, 3.0);
        let mut cont = state_at(&p, 9, m, 1.0, 1.0);
        step_to(&mut cont, &p, 9, m, 1.0, 3.0);
        assert!(!direct.live.is_empty() && !cont.live.is_empty());
        let by_idx: std::collections::HashMap<u64, &Live> = cont.live.iter().map(|l| (l.index, l)).collect();
        let mut matched = 0;
        for a in &direct.live {
            if let Some(b) = by_idx.get(&a.index) {
                assert!((a.pos - b.pos).length() < 5e-2, "scrub mismatch: {} vs {}", a.pos, b.pos);
                matched += 1;
            }
        }
        // Boundary births/deaths can differ by a step on either side.
        let sym_diff = direct.live.len() + cont.live.len() - 2 * matched;
        assert!(sym_diff <= 3, "too many unmatched particles: {sym_diff}");
    }

    #[test]
    fn local_time_uses_start_frame() {
        let e = Emitter::with_preset("fire", 5, 25);
        assert_eq!(e.local_time(2.0, 24.0, false), 2.0);
        assert!((e.local_time(2.0, 24.0, true) - (2.0 - 25.0 / 24.0)).abs() < 1e-6);
    }

    #[test]
    fn amount_scales_emission() {
        let mut e = Emitter::with_preset("fire", 1, 1);
        e.amount = 2.0;
        let (_, p) = &resolve_systems(&e)[0];
        assert_eq!(p.rate, 110.0);
        // Preset caps do not grow (Unity parity); bursts never vanish.
        let mut e = Emitter::with_preset("explosion", 1, 1);
        e.amount = 0.05;
        let (_, p) = &resolve_systems(&e)[0];
        assert_eq!((p.burst, p.burst2), (7, 3));
        assert_eq!(p.max_particles, 600);
        // Only .pcf caps grow with the amount.
        let mut e = Emitter::with_preset(PRESET_PCF, 1, 1);
        e.amount = 2.0;
        e.systems = vec![EmitterSystem { name: "s".to_string(), params: EmitterParams { burst: 10, max_particles: 500, ..EmitterParams::default() } }];
        let (_, p) = &resolve_systems(&e)[0];
        assert_eq!((p.burst, p.max_particles), (20, 1000));
        e.amount = 0.05;
        let (_, p) = &resolve_systems(&e)[0];
        assert_eq!((p.burst, p.max_particles), (1, 500));
    }

    #[test]
    fn force_fields_push_particles() {
        use crate::forces::{FieldKind, ForceField};
        let mut p = FxPreset::Smoke.defaults();
        p.local = false;
        let wind = FieldSrc { pos: Vec3::ZERO, axis: Vec3::X, field: ForceField::new(FieldKind::Wind) };
        let mean_x = |s: &SysState| s.live.iter().map(|l| l.pos.x).sum::<f32>() / s.live.len().max(1) as f32;
        let calm = state_at_fields(&p, 3, Mat4::IDENTITY, 1.0, 2.0, &[]);
        let windy = state_at_fields(&p, 3, Mat4::IDENTITY, 1.0, 2.0, &[wind]);
        assert!(!calm.live.is_empty());
        assert!(mean_x(&windy) > mean_x(&calm) + 0.5, "{} vs {}", mean_x(&windy), mean_x(&calm));
    }
}
