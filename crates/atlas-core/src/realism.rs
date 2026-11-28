//! Realism audit: physically plausible defaults and a checker that lists what
//! in a scene still looks "CG" (hard shadows, flat sky, pure-white albedo,
//! half-metals, exaggerated glow…) with a one-click fix for each.
//!
//! Everything here is plain data + small formulas (own implementation):
//! a sky from the sun's height, flame colours from temperature, and the
//! rules of the audit. The GPU side only reads the resulting [`Look`].

use crate::look::{Look, Tonemap};
use crate::scene::{ObjKind, Scene};

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Sky and sun colours for a given sun height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sky {
    pub horizon: [f32; 3],
    pub zenith: [f32; 3],
    /// Direct sun light (linear, scene units).
    pub sun: [f32; 3],
}

/// Relative air mass along the sun ray (Kasten–Young), `elevation` in degrees.
pub fn air_mass(elevation: f32) -> f32 {
    let e = elevation.max(-1.0);
    1.0 / (e.to_radians().sin().max(0.0) + 0.50572 * (e + 6.07995).max(0.5).powf(-1.6364))
}

/// Physically motivated sky: Rayleigh scattering makes the zenith blue and
/// turns the sun and the horizon orange as the sun gets low; haze
/// (`turbidity`, 1 = very clear … 10 = hazy) whitens the horizon.
pub fn sky(elevation_deg: f32, turbidity: f32) -> Sky {
    let t = turbidity.clamp(1.0, 10.0);
    // Optical depth of the air at the zenith for red / green / blue
    // (Rayleigh ∝ λ⁻⁴) plus a flatter aerosol part that grows with haze.
    let rayleigh = [0.037f32, 0.094, 0.21];
    let aerosol = 0.012 * t;
    let m = air_mass(elevation_deg);
    let trans = |k: usize| (-(rayleigh[k] + aerosol * [1.0, 1.15, 1.35][k]) * m).exp();
    let tr = [trans(0), trans(1), trans(2)];
    let tr_noon = {
        let m0 = 1.0;
        [0, 1, 2].map(|k| (-(rayleigh[k] + aerosol * [1.0, 1.15, 1.35][k]) * m0).exp())
    };
    let day = smoothstep(-6.0, 20.0, elevation_deg);
    // Direct light fades once the sun sets and keeps its (warm) tint.
    let sun_gain = 3.2 * smoothstep(-1.5, 8.0, elevation_deg).max(0.0);
    let sun = [0, 1, 2].map(|k| sun_gain * tr[k] / tr_noon[0].max(tr_noon[1]).max(tr_noon[2]));
    // Scattered light.
    let noon_zenith = [0.09, 0.22, 0.52];
    let noon_horizon = [0.50, 0.60, 0.74];
    let night_zenith = [0.002, 0.004, 0.012];
    let night_horizon = [0.006, 0.009, 0.02];
    let mut zenith = lerp3(night_zenith, noon_zenith, day);
    let mut horizon = lerp3(night_horizon, noon_horizon, day);
    // Haze washes the colours out towards a pale grey-white.
    let haze = ((t - 2.0) / 8.0).clamp(0.0, 1.0) * 0.5;
    horizon = lerp3(horizon, [0.62, 0.64, 0.68].map(|c| c * day.max(0.05)), haze);
    // Twilight: the horizon takes the colour of the low sun.
    let twilight = (-((elevation_deg - 1.0) / 9.0).powi(2)).exp();
    let tint = {
        let mx = tr[0].max(tr[1]).max(tr[2]).max(1e-4);
        [tr[0] / mx, tr[1] / mx, tr[2] / mx]
    };
    let glow = [tint[0] * 0.9, tint[1] * 0.55, tint[2] * 0.35];
    horizon = lerp3(horizon, [glow[0] * 0.7, glow[1] * 0.7, glow[2] * 0.7], twilight * 0.75 * day.max(0.35));
    zenith = lerp3(zenith, [zenith[0] * 1.3, zenith[1] * 0.95, zenith[2] * 0.9], twilight * 0.4);
    Sky { horizon, zenith, sun }
}

/// Colour of a black body at `kelvin` (linear RGB, brightest channel = 1):
/// candle ≈ 1900 K, a wood fire ≈ 1500 K, embers ≈ 1000 K.
#[allow(clippy::excessive_precision)] // published fit coefficients
pub fn blackbody(kelvin: f32) -> [f32; 3] {
    let t = kelvin.clamp(1667.0, 25000.0);
    let x = if t <= 4000.0 {
        -0.2661239e9 / (t * t * t) - 0.2343589e6 / (t * t) + 0.8776956e3 / t + 0.179910
    } else {
        -3.0258469e9 / (t * t * t) + 2.1070379e6 / (t * t) + 0.2226347e3 / t + 0.240390
    };
    let y = if t <= 2222.0 {
        -1.1063814 * x * x * x - 1.34811020 * x * x + 2.18555832 * x - 0.20219683
    } else if t <= 4000.0 {
        -0.9549476 * x * x * x - 1.37418593 * x * x + 2.09137015 * x - 0.16748867
    } else {
        3.0817580 * x * x * x - 5.87338670 * x * x + 3.75112997 * x - 0.37001483
    };
    let (xx, zz) = (x / y, (1.0 - x - y) / y);
    let r = 3.2406 * xx - 1.5372 - 0.4986 * zz;
    let g = -0.9689 * xx + 1.8758 + 0.0415 * zz;
    let b = 0.0557 * xx - 0.2040 + 1.0570 * zz;
    let m = r.max(g).max(b).max(1e-4);
    [r, g, b].map(|c| (c / m).clamp(0.0, 1.0))
}

/// Below 1667 K the formula stops; embers keep getting redder and darker.
pub fn ember(kelvin: f32) -> [f32; 3] {
    let k = ((kelvin - 700.0) / 967.0).clamp(0.0, 1.0);
    let c = blackbody(1667.0);
    [c[0], c[1] * k * k, c[2] * k * k * k]
}

/// Fresnel reflectance of a smooth dielectric (Schlick) for a view angle
/// `cos_theta` and refractive index `ior` (water 1.33, glass 1.5).
pub fn fresnel(cos_theta: f32, ior: f32) -> f32 {
    let f0 = ((ior - 1.0) / (ior + 1.0)).powi(2);
    f0 + (1.0 - f0) * (1.0 - cos_theta.clamp(0.0, 1.0)).powi(5)
}

/// Water absorbs red first (per metre, linear RGB): light that travelled
/// `depth` metres is left with this fraction of each channel.
pub fn water_transmittance(depth: f32) -> [f32; 3] {
    let a = [0.45f32, 0.065, 0.02];
    a.map(|k| (-k * depth.max(0.0)).exp())
}

/// Highest albedo / lowest albedo of real materials (fresh snow ≈ 0.9,
/// coal ≈ 0.04). Pure 1.0 or 0.0 does not exist in nature.
pub const ALBEDO_MAX: f32 = 0.92;
pub const ALBEDO_MIN: f32 = 0.03;

impl Look {
    /// The "Realistic" starting point: AgX, a physical sky lighting the
    /// scene, soft shadows with contact detail, ambient occlusion and a
    /// glow only on really bright things. `elevation_deg` is the sun height.
    pub fn realistic(elevation_deg: f32) -> Look {
        let s = sky(elevation_deg, 3.0);
        Look {
            tonemap: Tonemap::AgX,
            exposure: 0.0,
            environment: true,
            horizon: s.horizon,
            zenith: s.zenith,
            sun_color: s.sun,
            sun_size: 0.53, // the real Sun is half a degree wide
            environment_strength: 1.0,
            shadows: true,
            shadow_softness: 1.2,
            ao: true,
            ao_radius: 0.6,
            ao_strength: 0.9,
            contact_shadows: true,
            ssr: true,
            ssr_strength: 0.6,
            bloom: true,
            bloom_intensity: 0.18,
            bloom_threshold: 1.4,
            vignette: true,
            vignette_amount: 0.18,
            ..Look::default()
        }
    }

    /// What a brand-new scene starts with: AgX colours, a physical sky and
    /// soft shadows. The heavier screen-space passes stay opt-in.
    pub fn new_scene() -> Look {
        Look { ssr: false, contact_shadows: false, bloom: false, vignette: false, ..Look::realistic(40.0) }
    }

    /// The same look with the costly screen-space passes removed for the
    /// weakest devices (`Quality::Low`): they keep AgX, sky and shadows.
    pub fn budgeted(&self, low: bool) -> Look {
        if !low {
            return self.clone();
        }
        Look { ssr: false, ssgi: false, volumetric: false, contact_shadows: false, ..self.clone() }
    }
}

/// Look used by the one-click preset (sun at 40°).
pub fn realistic_preset() -> Look {
    Look::realistic(40.0)
}

/// One thing the audit found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Issue {
    /// Plain clipping / flat tone curve.
    FlatTonemap,
    /// No sky light: the background is a flat colour.
    FlatSky,
    /// Real-time shadows are off.
    NoShadows,
    /// Shadows with a razor-sharp edge.
    HardShadows,
    /// No ambient occlusion: objects float.
    NoOcclusion,
    /// Glow far stronger than a camera lens produces.
    HeavyBloom,
    /// Over-saturated colours.
    Oversaturated,
    /// Heavy vignette / grain / colour fringes.
    HeavyLensEffects,
    /// Albedo of exactly white or black.
    ExtremeAlbedo,
    /// Metallic between 0 and 1 without a texture.
    HalfMetal,
    /// Perfect mirror (roughness 0).
    PerfectMirror,
}

impl Issue {
    pub const ALL: [Issue; 11] = [
        Issue::FlatTonemap, Issue::FlatSky, Issue::NoShadows, Issue::HardShadows, Issue::NoOcclusion, Issue::HeavyBloom,
        Issue::Oversaturated, Issue::HeavyLensEffects, Issue::ExtremeAlbedo, Issue::HalfMetal, Issue::PerfectMirror,
    ];

    /// English text of the finding (shown through `tr`).
    pub fn text(self) -> &'static str {
        match self {
            Issue::FlatTonemap => "Colors clip to flat white: use the AgX film curve",
            Issue::FlatSky => "Flat background: light the scene with a physical sky",
            Issue::NoShadows => "No shadows: objects look pasted on",
            Issue::HardShadows => "Shadows are razor sharp: real light has soft edges",
            Issue::NoOcclusion => "No ambient occlusion: corners and contacts are too bright",
            Issue::HeavyBloom => "Glow is exaggerated: cameras only bloom very bright lights",
            Issue::Oversaturated => "Colors are over-saturated",
            Issue::HeavyLensEffects => "Vignette, grain or color fringes are too strong",
            Issue::ExtremeAlbedo => "Pure white or pure black surfaces (real ones are never 100 % / 0 %)",
            Issue::HalfMetal => "Half-metal materials: a surface is metal or it is not",
            Issue::PerfectMirror => "Perfect mirrors (roughness 0): nothing is that smooth",
        }
    }
}

fn material_in_scope(o: &crate::scene::Object) -> bool {
    matches!(o.kind, ObjKind::Mesh(_) | ObjKind::Curve(_) | ObjKind::Text(_))
        && !o.material.toon
        && !o.material.pure_emission
        && o.material.nodes.is_none()
}

fn extreme_albedo(c: [f32; 4], tex: bool) -> bool {
    !tex && (c[0].max(c[1]).max(c[2]) > 0.97 || c[0].max(c[1]).max(c[2]) < 0.012)
}

fn half_metal(m: &crate::scene::Material) -> bool {
    m.metal_tex.empty() && m.metallic > 0.15 && m.metallic < 0.85
}

/// Everything in `scene` that looks unrealistic. Empty = nothing to fix.
pub fn audit(scene: &Scene) -> Vec<Issue> {
    let l = &scene.look;
    let mut v = Vec::new();
    if matches!(l.tonemap, Tonemap::Standard) {
        v.push(Issue::FlatTonemap);
    }
    if !l.environment {
        v.push(Issue::FlatSky);
    }
    if !l.shadows {
        v.push(Issue::NoShadows);
    } else if l.shadow_softness < 0.3 {
        v.push(Issue::HardShadows);
    }
    if !l.ao {
        v.push(Issue::NoOcclusion);
    }
    if l.bloom && (l.bloom_intensity > 0.6 || l.bloom_threshold < 0.7) {
        v.push(Issue::HeavyBloom);
    }
    if l.saturation > 1.3 {
        v.push(Issue::Oversaturated);
    }
    if (l.vignette && l.vignette_amount > 0.5) || (l.grain && l.grain_amount > 0.2) || (l.chroma && l.chroma_amount > 0.4) {
        v.push(Issue::HeavyLensEffects);
    }
    let objs = || scene.objects.iter().filter(|o| material_in_scope(o));
    if objs().any(|o| extreme_albedo(o.material.base_color, !o.material.base_tex.empty()) && o.material.emission <= 0.0) {
        v.push(Issue::ExtremeAlbedo);
    }
    if objs().any(|o| half_metal(&o.material)) {
        v.push(Issue::HalfMetal);
    }
    if objs().any(|o| o.material.roughness < 0.02 && o.material.base_color[3] >= 0.99) {
        v.push(Issue::PerfectMirror);
    }
    v
}

/// Fix one kind of finding. `elevation_deg` is the sun height used when a
/// sky has to be created. Returns how many things were changed.
pub fn fix(scene: &mut Scene, issue: Issue, elevation_deg: f32) -> usize {
    let real = Look::realistic(elevation_deg);
    let l = &mut scene.look;
    match issue {
        Issue::FlatTonemap => {
            l.tonemap = Tonemap::AgX;
            1
        }
        Issue::FlatSky => {
            l.environment = true;
            l.horizon = real.horizon;
            l.zenith = real.zenith;
            l.sun_color = real.sun_color;
            l.sun_size = real.sun_size;
            l.environment_strength = real.environment_strength;
            1
        }
        Issue::NoShadows => {
            l.shadows = true;
            l.shadow_softness = l.shadow_softness.max(real.shadow_softness);
            l.contact_shadows = true;
            1
        }
        Issue::HardShadows => {
            l.shadow_softness = real.shadow_softness;
            1
        }
        Issue::NoOcclusion => {
            l.ao = true;
            l.ao_radius = real.ao_radius;
            l.ao_strength = real.ao_strength;
            1
        }
        Issue::HeavyBloom => {
            l.bloom_intensity = l.bloom_intensity.min(real.bloom_intensity.max(0.3));
            l.bloom_threshold = l.bloom_threshold.max(1.0);
            1
        }
        Issue::Oversaturated => {
            l.saturation = 1.1;
            1
        }
        Issue::HeavyLensEffects => {
            l.vignette_amount = l.vignette_amount.min(0.3);
            l.grain_amount = l.grain_amount.min(0.1);
            l.chroma_amount = l.chroma_amount.min(0.2);
            1
        }
        Issue::ExtremeAlbedo => {
            let mut n = 0;
            for o in scene.objects.iter_mut().filter(|o| material_in_scope(o)) {
                let c = &mut o.material.base_color;
                if extreme_albedo(*c, !o.material.base_tex.empty()) && o.material.emission <= 0.0 {
                    let m = c[0].max(c[1]).max(c[2]);
                    if m > 0.5 {
                        let k = ALBEDO_MAX / m;
                        for ch in &mut c[..3] {
                            *ch *= k;
                        }
                    } else {
                        for ch in &mut c[..3] {
                            *ch = ch.max(ALBEDO_MIN);
                        }
                    }
                    n += 1;
                }
            }
            n
        }
        Issue::HalfMetal => {
            let mut n = 0;
            for o in scene.objects.iter_mut().filter(|o| material_in_scope(o)) {
                if half_metal(&o.material) {
                    o.material.metallic = if o.material.metallic >= 0.5 { 1.0 } else { 0.0 };
                    n += 1;
                }
            }
            n
        }
        Issue::PerfectMirror => {
            let mut n = 0;
            for o in scene.objects.iter_mut().filter(|o| material_in_scope(o)) {
                if o.material.roughness < 0.02 && o.material.base_color[3] >= 0.99 {
                    o.material.roughness = 0.04;
                    n += 1;
                }
            }
            n
        }
    }
}

/// Fix everything the audit finds; returns the number of changes.
pub fn fix_all(scene: &mut Scene, elevation_deg: f32) -> usize {
    audit(scene).into_iter().map(|i| fix(scene, i, elevation_deg)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Object;

    fn lum(c: [f32; 3]) -> f32 {
        0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    }

    #[test]
    fn noon_sky_is_blue_and_sunset_is_orange() {
        let noon = sky(60.0, 3.0);
        assert!(noon.zenith[2] > noon.zenith[0] * 3.0, "blue zenith {:?}", noon.zenith);
        assert!(noon.sun[0] >= noon.sun[2] && noon.sun[2] > 0.6 * noon.sun[0], "near white sun {:?}", noon.sun);
        let dusk = sky(2.0, 3.0);
        assert!(dusk.sun[0] > dusk.sun[2] * 2.0, "orange sun {:?}", dusk.sun);
        assert!(dusk.horizon[0] > dusk.horizon[2], "warm horizon {:?}", dusk.horizon);
        assert!(lum(dusk.sun) < lum(noon.sun));
    }

    #[test]
    fn night_is_dark_and_haze_whitens() {
        let night = sky(-30.0, 3.0);
        assert!(lum(night.zenith) < 0.02 && lum(night.sun) < 1e-3);
        let clear = sky(40.0, 1.0);
        let hazy = sky(40.0, 9.0);
        let sat = |c: [f32; 3]| (c[2] - c[0]) / c[2].max(1e-4);
        assert!(sat(hazy.horizon) < sat(clear.horizon));
        assert!(hazy.sun[2] < clear.sun[2]);
    }

    #[test]
    fn sky_is_continuous() {
        let mut prev = sky(-20.0, 3.0);
        for e in -19..=90 {
            let s = sky(e as f32, 3.0);
            for k in 0..3 {
                assert!((s.horizon[k] - prev.horizon[k]).abs() < 0.12, "{e}° horizon jump");
                assert!((s.sun[k] - prev.sun[k]).abs() < 0.9, "{e}° sun jump");
            }
            prev = s;
        }
    }

    #[test]
    fn flames_go_from_white_hot_to_red() {
        let hot = blackbody(2800.0);
        let candle = blackbody(1900.0);
        assert!(candle[0] > candle[1] && candle[1] > candle[2]);
        assert!(hot[2] > candle[2] && hot[1] > candle[1]);
        let d65 = blackbody(6500.0);
        assert!(d65.iter().all(|c| *c > 0.9), "{d65:?}");
        let glow = ember(900.0);
        assert!(glow[0] > glow[1] * 3.0);
        assert!(ember(700.0)[1] < 1e-3);
    }

    #[test]
    fn fresnel_and_water_absorption() {
        let f0 = fresnel(1.0, 1.333);
        assert!((f0 - 0.02).abs() < 0.003, "water F0 {f0}");
        assert!(fresnel(0.05, 1.333) > 0.6);
        let t = water_transmittance(10.0);
        assert!(t[0] < 0.02 && t[2] > 0.7, "{t:?}");
        assert_eq!(water_transmittance(0.0), [1.0; 3]);
    }

    #[test]
    fn realistic_look_is_agx_with_soft_shadows() {
        let l = Look::realistic(40.0);
        assert_eq!(l.tonemap, Tonemap::AgX);
        assert!(l.environment && l.shadows && l.shadow_softness > 0.5 && l.sun_size < 1.0);
        assert!(l.bloom_threshold > 1.0 && l.bloom_intensity < 0.3);
        let low = l.budgeted(true);
        assert!(!low.ssr && !low.ssgi && !low.volumetric && !low.contact_shadows);
        assert!(low.shadows && low.environment && low.ao);
        assert_eq!(l.budgeted(false), l);
    }

    #[test]
    fn default_scene_has_findings_and_fix_all_clears_them() {
        let mut s = Scene { look: Look::default(), ..Scene::default() };
        let found = audit(&s);
        assert!(found.contains(&Issue::FlatSky) && found.contains(&Issue::NoShadows));
        assert!(fix_all(&mut s, 40.0) > 0);
        assert!(audit(&s).is_empty(), "{:?}", audit(&s));
    }

    #[test]
    fn material_rules_fix_only_unrealistic_values() {
        let mut s = Scene { look: Look::realistic(40.0), ..Scene::default() };
        let mut add = |name: &str, f: &dyn Fn(&mut crate::scene::Material)| {
            let id = s.next_id;
            s.next_id += 1;
            let mut o = Object::new(id, name, ObjKind::Mesh(crate::mesh::MeshRef::new(crate::primitives::cube(1.0))));
            f(&mut o.material);
            s.objects.push(o);
        };
        add("white", &|m| m.base_color = [1.0, 1.0, 1.0, 1.0]);
        add("black", &|m| m.base_color = [0.0, 0.0, 0.0, 1.0]);
        add("half", &|m| m.metallic = 0.5);
        add("mirror", &|m| m.roughness = 0.0);
        add("fine", &|_| {});
        add("lamp", &|m| {
            m.base_color = [1.0, 1.0, 1.0, 1.0];
            m.emission = 5.0;
        });
        let found = audit(&s);
        assert!(found.contains(&Issue::ExtremeAlbedo) && found.contains(&Issue::HalfMetal) && found.contains(&Issue::PerfectMirror));
        fix_all(&mut s, 40.0);
        let by = |n: &str| s.objects.iter().find(|o| o.name == n).unwrap().material.clone();
        assert!(by("white").base_color[0] <= ALBEDO_MAX + 1e-4 && by("white").base_color[0] > 0.9);
        assert!(by("black").base_color[0] >= ALBEDO_MIN);
        assert!(by("half").metallic == 1.0);
        assert!(by("mirror").roughness > 0.03);
        assert_eq!(by("fine"), crate::scene::Material::default());
        assert_eq!(by("lamp").base_color, [1.0; 4], "light sources are left alone");
        assert!(audit(&s).is_empty());
    }

    #[test]
    fn exaggerated_effects_are_toned_down() {
        let mut s = Scene { look: Look { bloom: true, bloom_intensity: 1.5, bloom_threshold: 0.3, saturation: 1.6, vignette: true, vignette_amount: 0.9, ..Look::realistic(40.0) }, ..Scene::default() };
        let found = audit(&s);
        assert!(found.contains(&Issue::HeavyBloom) && found.contains(&Issue::Oversaturated) && found.contains(&Issue::HeavyLensEffects));
        fix_all(&mut s, 40.0);
        assert!(s.look.bloom_intensity <= 0.3 && s.look.bloom_threshold >= 1.0 && s.look.saturation < 1.2 && s.look.vignette_amount <= 0.3);
    }

    #[test]
    fn issue_texts_are_unique() {
        let all = Issue::ALL;
        let set: std::collections::HashSet<_> = all.iter().map(|i| i.text()).collect();
        assert_eq!(set.len(), all.len());
    }
}
