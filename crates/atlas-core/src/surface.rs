//! Realistic surface layers on top of the basic material: glass
//! (transmission), subsurface scattering, clear coat, sheen, specular level
//! and tint, anisotropy, plus the scalar settings for the extra PBR maps.
//!
//! The model follows the behaviour of a "principled" shader (what each
//! slider does), implemented here as light real-time approximations. All
//! values default to "off", so a material that does not touch them looks
//! exactly as before and the renderer skips the extra work.

use crate::scene::Material;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Surface {
    /// 0 opaque … 1 fully see-through (glass, water).
    pub transmission: f32,
    /// Index of refraction (air 1, water 1.33, glass 1.5, diamond 2.4).
    pub ior: f32,
    /// Color the glass takes (white = clear).
    pub glass_tint: [f32; 3],
    /// 0 none … 1 fully scattering (skin, wax, jade).
    pub subsurface: f32,
    /// How far light bleeds into the shadow side, 0 … 1.
    pub subsurface_radius: f32,
    pub subsurface_color: [f32; 3],
    /// Glossy varnish layer (car paint).
    pub clearcoat: f32,
    pub clearcoat_roughness: f32,
    /// Fuzzy rim light of cloth and velvet.
    pub sheen: f32,
    /// 0 white sheen … 1 sheen takes the base color.
    pub sheen_tint: f32,
    /// Strength of the highlight on non-metals. 0.5 is neutral.
    pub specular: f32,
    /// 0 white highlight … 1 highlight takes the base color.
    pub specular_tint: f32,
    /// Stretches highlights along the surface (brushed metal), -1 … 1.
    pub anisotropy: f32,
    /// Direction of the stretch, in turns (0 … 1).
    pub aniso_rotation: f32,
    /// Strength of the height map (parallax), in UV units.
    pub height_scale: f32,
    /// How much the occlusion map darkens ambient light, 0 … 1.
    pub ao_strength: f32,
}

impl Default for Surface {
    fn default() -> Self {
        Self {
            transmission: 0.0,
            ior: 1.5,
            glass_tint: [1.0; 3],
            subsurface: 0.0,
            subsurface_radius: 0.5,
            subsurface_color: [0.9, 0.4, 0.3],
            clearcoat: 0.0,
            clearcoat_roughness: 0.05,
            sheen: 0.0,
            sheen_tint: 0.5,
            specular: 0.5,
            specular_tint: 0.0,
            anisotropy: 0.0,
            aniso_rotation: 0.0,
            height_scale: 0.04,
            ao_strength: 1.0,
        }
    }
}

/// Bits of [`Surface::fx_mask`]: which extra effects a material uses.
pub mod fx {
    pub const TRANSMISSION: u32 = 1;
    pub const SUBSURFACE: u32 = 2;
    pub const CLEARCOAT: u32 = 4;
    pub const SHEEN: u32 = 8;
    pub const ANISOTROPY: u32 = 16;
}

impl Surface {
    /// Clamp every value to its valid range (loaded files, scripts, nodes).
    pub fn sanitized(&self) -> Surface {
        let c = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        let col = |v: [f32; 3]| v.map(|x| c(x, 0.0, 1.0));
        Surface {
            transmission: c(self.transmission, 0.0, 1.0),
            ior: c(self.ior, 1.0, 3.0),
            glass_tint: col(self.glass_tint),
            subsurface: c(self.subsurface, 0.0, 1.0),
            subsurface_radius: c(self.subsurface_radius, 0.0, 1.0),
            subsurface_color: col(self.subsurface_color),
            clearcoat: c(self.clearcoat, 0.0, 1.0),
            clearcoat_roughness: c(self.clearcoat_roughness, 0.0, 1.0),
            sheen: c(self.sheen, 0.0, 1.0),
            sheen_tint: c(self.sheen_tint, 0.0, 1.0),
            specular: c(self.specular, 0.0, 1.0),
            specular_tint: c(self.specular_tint, 0.0, 1.0),
            anisotropy: c(self.anisotropy, -1.0, 1.0),
            aniso_rotation: c(self.aniso_rotation, 0.0, 1.0),
            height_scale: c(self.height_scale, 0.0, 0.2),
            ao_strength: c(self.ao_strength, 0.0, 1.0),
        }
    }

    /// Which heavy effects the material needs. 0 = the plain, light path.
    pub fn fx_mask(&self) -> u32 {
        let mut m = 0;
        if self.transmission > 0.001 {
            m |= fx::TRANSMISSION;
        }
        if self.subsurface > 0.001 {
            m |= fx::SUBSURFACE;
        }
        if self.clearcoat > 0.001 {
            m |= fx::CLEARCOAT;
        }
        if self.sheen > 0.001 {
            m |= fx::SHEEN;
        }
        if self.anisotropy.abs() > 0.001 {
            m |= fx::ANISOTROPY;
        }
        m
    }

    /// True when it only has default values.
    pub fn is_default(&self) -> bool {
        *self == Surface::default()
    }

    /// Specular reflectance at normal incidence for non-metals, from IOR
    /// and the specular level (0.5 keeps the IOR's own value).
    pub fn dielectric_f0(&self) -> f32 {
        let r = (self.ior - 1.0) / (self.ior + 1.0);
        (r * r * 2.0 * self.specular).clamp(0.0, 0.5)
    }
}

/// One-click looks for the material editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Glass,
    Water,
    Skin,
    Wax,
    Jade,
    BrushedMetal,
    CarPaint,
    Velvet,
}

impl Preset {
    pub const ALL: [Preset; 8] =
        [Preset::Glass, Preset::Water, Preset::Skin, Preset::Wax, Preset::Jade, Preset::BrushedMetal, Preset::CarPaint, Preset::Velvet];

    /// English name (translated in the UI with `tr`).
    pub fn name(self) -> &'static str {
        match self {
            Preset::Glass => "Glass",
            Preset::Water => "Water",
            Preset::Skin => "Skin",
            Preset::Wax => "Wax",
            Preset::Jade => "Jade",
            Preset::BrushedMetal => "Brushed metal",
            Preset::CarPaint => "Car paint",
            Preset::Velvet => "Velvet",
        }
    }

    /// Replace the look of `m` (base color, metal, roughness and the
    /// surface layers). Textures, UVs and opacity are kept.
    pub fn apply(self, m: &mut Material) {
        let mut s = Surface::default();
        let (color, metallic, roughness) = match self {
            Preset::Glass => {
                s.transmission = 1.0;
                s.ior = 1.5;
                s.glass_tint = [0.92, 0.98, 0.96];
                s.specular = 0.5;
                ([1.0, 1.0, 1.0, 1.0], 0.0, 0.02)
            }
            Preset::Water => {
                s.transmission = 1.0;
                s.ior = 1.33;
                s.glass_tint = [0.62, 0.86, 0.95];
                ([0.85, 0.95, 1.0, 1.0], 0.0, 0.04)
            }
            Preset::Skin => {
                s.subsurface = 0.8;
                s.subsurface_radius = 0.6;
                s.subsurface_color = [0.95, 0.35, 0.25];
                s.specular = 0.45;
                s.sheen = 0.15;
                s.sheen_tint = 0.4;
                ([0.85, 0.55, 0.45, 1.0], 0.0, 0.45)
            }
            Preset::Wax => {
                s.subsurface = 1.0;
                s.subsurface_radius = 0.9;
                s.subsurface_color = [1.0, 0.75, 0.45];
                s.specular = 0.55;
                ([0.95, 0.85, 0.6, 1.0], 0.0, 0.4)
            }
            Preset::Jade => {
                s.subsurface = 0.9;
                s.subsurface_radius = 0.8;
                s.subsurface_color = [0.25, 0.85, 0.5];
                s.clearcoat = 0.25;
                s.clearcoat_roughness = 0.15;
                ([0.25, 0.65, 0.4, 1.0], 0.0, 0.3)
            }
            Preset::BrushedMetal => {
                s.anisotropy = 0.85;
                s.aniso_rotation = 0.0;
                ([0.78, 0.78, 0.8, 1.0], 1.0, 0.35)
            }
            Preset::CarPaint => {
                s.clearcoat = 1.0;
                s.clearcoat_roughness = 0.03;
                s.specular = 0.6;
                ([0.55, 0.02, 0.02, 1.0], 0.55, 0.38)
            }
            Preset::Velvet => {
                s.sheen = 1.0;
                s.sheen_tint = 0.6;
                s.specular = 0.15;
                ([0.45, 0.05, 0.16, 1.0], 0.0, 0.85)
            }
        };
        let alpha = m.base_color[3];
        m.base_color = [color[0], color[1], color[2], alpha];
        m.metallic = metallic;
        m.roughness = roughness;
        m.surface = s;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_surface_is_the_light_path() {
        let s = Surface::default();
        assert_eq!(s.fx_mask(), 0);
        assert!(s.is_default());
        // IOR 1.5 at neutral specular is the classic 4 % reflectance.
        assert!((s.dielectric_f0() - 0.04).abs() < 1e-6);
    }

    #[test]
    fn old_material_files_open_without_surface() {
        let json = r#"{"base_color":[1,0,0,1],"metallic":0.0,"roughness":0.5,"emission":0.0}"#;
        let m: Material = serde_json::from_str(json).unwrap();
        assert!(m.surface.is_default());
        assert!(m.rough_tex.empty() && m.metal_tex.empty() && m.ao_tex.empty() && m.height_tex.empty());
    }

    #[test]
    fn partial_surface_fills_defaults() {
        let s: Surface = serde_json::from_str(r#"{"transmission":0.7}"#).unwrap();
        assert_eq!(s.transmission, 0.7);
        assert_eq!(s.ior, 1.5);
        assert_eq!(s.fx_mask(), fx::TRANSMISSION);
    }

    #[test]
    fn sanitize_clamps_and_rejects_nan() {
        let s = Surface { transmission: 4.0, ior: f32::NAN, anisotropy: -9.0, glass_tint: [2.0, -1.0, 0.5], ..Default::default() }.sanitized();
        assert_eq!(s.transmission, 1.0);
        assert_eq!(s.ior, 1.0);
        assert_eq!(s.anisotropy, -1.0);
        assert_eq!(s.glass_tint, [1.0, 0.0, 0.5]);
    }

    #[test]
    fn every_preset_turns_on_its_effect() {
        let expect = |p: Preset, bit: u32| {
            let mut m = Material::default();
            p.apply(&mut m);
            assert!(m.surface.fx_mask() & bit != 0, "{p:?}");
            assert!(m.surface.fx_mask() == m.surface.sanitized().fx_mask());
        };
        expect(Preset::Glass, fx::TRANSMISSION);
        expect(Preset::Water, fx::TRANSMISSION);
        expect(Preset::Skin, fx::SUBSURFACE);
        expect(Preset::Wax, fx::SUBSURFACE);
        expect(Preset::Jade, fx::SUBSURFACE);
        expect(Preset::BrushedMetal, fx::ANISOTROPY);
        expect(Preset::CarPaint, fx::CLEARCOAT);
        expect(Preset::Velvet, fx::SHEEN);
    }

    #[test]
    fn preset_keeps_opacity_and_textures() {
        let mut m = Material { base_color: [0.1, 0.2, 0.3, 0.5], ..Default::default() };
        m.base_tex.embed_force(b"x", "image/png");
        Preset::Glass.apply(&mut m);
        assert_eq!(m.base_color[3], 0.5);
        assert!(!m.base_tex.empty());
        assert_eq!(m.surface.ior, 1.5);
        Preset::Water.apply(&mut m);
        assert_eq!(m.surface.ior, 1.33);
    }

    #[test]
    fn metal_presets_are_metallic_and_glass_is_smooth() {
        let mut m = Material::default();
        Preset::BrushedMetal.apply(&mut m);
        assert_eq!(m.metallic, 1.0);
        Preset::Glass.apply(&mut m);
        assert!(m.roughness < 0.1 && m.metallic == 0.0);
    }
}
