//! Minimal BSDFs in the local shading frame (z = normal): Lambert, Lambert+GGX layer, smooth dielectric.
use crate::math::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Diffuse,
    /// Lambert (scaled by 1-max(f0)) + GGX reflection with Schlick Fresnel (f0 colour). albedo=0,f0=1 -> metal.
    Glossy,
    /// Smooth dielectric (Fresnel reflection / refraction), `ior`.
    Dielectric,
}

#[derive(Clone, Copy, Debug)]
pub struct Material {
    pub kind: Kind,
    pub albedo: V3,
    pub f0: V3,
    pub rough: f32,
    pub ior: f32,
    pub emission: V3,
    /// >0 for emissive quad lights: total area (used for MIS pdf)
    pub light_area: f32,
}
impl Material {
    pub fn diffuse(albedo: V3) -> Material {
        Material { kind: Kind::Diffuse, albedo, f0: V3::ZERO, rough: 1.0, ior: 1.0, emission: V3::ZERO, light_area: 0.0 }
    }
    pub fn glossy(albedo: V3, f0: V3, rough: f32) -> Material {
        Material { kind: Kind::Glossy, albedo, f0, rough, ior: 1.0, emission: V3::ZERO, light_area: 0.0 }
    }
    pub fn glass(ior: f32) -> Material {
        Material { kind: Kind::Dielectric, albedo: V3::ONE, f0: V3::ZERO, rough: 0.0, ior, emission: V3::ZERO, light_area: 0.0 }
    }
    pub fn emitter(le: V3, area: f32) -> Material {
        Material { kind: Kind::Diffuse, albedo: V3::ZERO, f0: V3::ZERO, rough: 1.0, ior: 1.0, emission: le, light_area: area }
    }
}

pub struct BsdfSample {
    pub wi: V3,
    /// throughput multiplier f*|cos|/pdf (radiance-transport scaled for refraction)
    pub w: V3,
    pub pdf: f32,
    pub specular: bool,
}

#[inline(always)]
fn alpha(m: &Material) -> f32 {
    let r = m.rough.clamp(0.03, 1.0);
    r * r
}
#[inline(always)]
fn ggx_d(a: f32, nh: f32) -> f32 {
    let a2 = a * a;
    let t = nh * nh * (a2 - 1.0) + 1.0;
    a2 / (PI * t * t)
}
#[inline(always)]
fn smith_g1(a: f32, c: f32) -> f32 {
    let a2 = a * a;
    2.0 * c / (c + (a2 + (1.0 - a2) * c * c).sqrt())
}
#[inline(always)]
fn schlick(f0: V3, c: f32) -> V3 {
    let m = (1.0 - c).clamp(0.0, 1.0);
    let m5 = m * m * m * m * m;
    f0 + (V3::ONE - f0) * m5
}
#[inline(always)]
fn spec_prob(m: &Material) -> f32 {
    let s = m.f0.max_comp();
    let d = m.albedo.max_comp() * (1.0 - s);
    if s <= 0.0 {
        0.0
    } else if d <= 0.0 {
        1.0
    } else {
        (s / (s + d)).clamp(0.1, 0.9)
    }
}

/// f (without cosine) and pdf (solid angle) for non-delta materials. Directions in local frame.
pub fn eval(m: &Material, wo: V3, wi: V3) -> (V3, f32) {
    if wo.z <= 0.0 || wi.z <= 0.0 {
        return (V3::ZERO, 0.0);
    }
    match m.kind {
        Kind::Diffuse => (m.albedo * (1.0 / PI), wi.z / PI),
        Kind::Glossy => {
            let ps = spec_prob(m);
            let kd = 1.0 - m.f0.max_comp();
            let fd = m.albedo * (kd / PI);
            let mut f = fd;
            let mut pdf = (1.0 - ps) * wi.z / PI;
            if ps > 0.0 {
                let h = (wo + wi).norm();
                let a = alpha(m);
                let d = ggx_d(a, h.z);
                let g = smith_g1(a, wo.z) * smith_g1(a, wi.z);
                let fr = schlick(m.f0, wo.dot(h));
                f += fr * (d * g / (4.0 * wo.z * wi.z));
                pdf += ps * d * h.z / (4.0 * wo.dot(h));
            }
            (f, pdf)
        }
        Kind::Dielectric => (V3::ZERO, 0.0),
    }
}

pub fn sample(m: &Material, wo: V3, r: [f32; 3]) -> Option<BsdfSample> {
    if wo.z <= 0.0 {
        return None;
    }
    let wi = match m.kind {
        Kind::Diffuse => cosine_hemisphere(r[1], r[2]),
        Kind::Glossy => {
            let ps = spec_prob(m);
            if r[0] < ps {
                let a = alpha(m);
                let tan2 = a * a * r[1] / (1.0 - r[1]).max(1e-9);
                let cos_t = 1.0 / (1.0 + tan2).sqrt();
                let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
                let phi = 2.0 * PI * r[2];
                let h = v3(sin_t * phi.cos(), sin_t * phi.sin(), cos_t);
                h * (2.0 * wo.dot(h)) - wo
            } else {
                cosine_hemisphere(r[1], r[2])
            }
        }
        Kind::Dielectric => return None,
    };
    if wi.z <= 0.0 {
        return None;
    }
    let (f, pdf) = eval(m, wo, wi);
    if pdf <= 0.0 {
        return None;
    }
    Some(BsdfSample { wi, w: f * (wi.z / pdf), pdf, specular: false })
}

pub fn fresnel_dielectric(cos_i: f32, eta: f32) -> f32 {
    let s2t = (1.0 - cos_i * cos_i).max(0.0) / (eta * eta);
    if s2t >= 1.0 {
        return 1.0;
    }
    let ct = (1.0 - s2t).sqrt();
    let rpar = (eta * cos_i - ct) / (eta * cos_i + ct);
    let rper = (cos_i - eta * ct) / (cos_i + eta * ct);
    0.5 * (rpar * rpar + rper * rper)
}

/// wo in local frame whose z is the OUTWARD normal. Handles entering and leaving.
pub fn sample_dielectric(m: &Material, wo: V3, u: f32) -> Option<BsdfSample> {
    let s = if wo.z >= 0.0 { 1.0 } else { -1.0 };
    let ci = wo.z.abs();
    let eta = if s > 0.0 { m.ior } else { 1.0 / m.ior };
    let f = fresnel_dielectric(ci, eta);
    if u < f {
        return Some(BsdfSample { wi: v3(-wo.x, -wo.y, wo.z), w: V3::ONE, pdf: f, specular: true });
    }
    let s2t = (1.0 - ci * ci).max(0.0) / (eta * eta);
    let ct = (1.0 - s2t).max(0.0).sqrt();
    let n = v3(0.0, 0.0, s);
    let wi = -wo * (1.0 / eta) + n * (ci / eta - ct);
    Some(BsdfSample { wi: wi.norm(), w: V3::splat(1.0 / (eta * eta)), pdf: 1.0 - f, specular: true })
}
