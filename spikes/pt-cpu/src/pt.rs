//! Path tracer: NEE + MIS (power heuristic), Russian roulette, per-lobe bounce limits, optional AOVs.
use crate::bsdf::*;
use crate::bvh::Bvh;
use crate::math::*;
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

#[derive(Clone, Copy)]
pub struct Camera {
    pub o: V3,
    pub fwd: V3,
    pub right: V3,
    pub up: V3,
    pub tan_half: f32,
    pub aspect: f32,
}
impl Camera {
    pub fn new(eye: V3, target: V3, up: V3, vfov_deg: f32, aspect: f32) -> Camera {
        let fwd = (target - eye).norm();
        let right = fwd.cross(up).norm();
        let up = right.cross(fwd);
        Camera { o: eye, fwd, right, up, tan_half: (vfov_deg.to_radians() * 0.5).tan(), aspect }
    }
    /// u,v in [0,1], v=0 is the top row.
    #[inline(always)]
    pub fn ray(&self, u: f32, v: f32) -> (V3, V3) {
        let x = (2.0 * u - 1.0) * self.tan_half * self.aspect;
        let y = (1.0 - 2.0 * v) * self.tan_half;
        (self.o, (self.fwd + self.right * x + self.up * y).norm())
    }
}

#[derive(Clone, Copy)]
pub struct TriInfo {
    pub mat: u32,
    pub obj: u32,
    pub smooth: bool,
    pub center: V3,
}

pub enum Light {
    /// Rectangle c + u*e1 + v*e2, emitting on the side of n = normalize(cross(e1,e2)).
    Quad { c: V3, e1: V3, e2: V3, n: V3, area: f32, le: V3 },
    /// Directional cone of half-angle `acos(cos_max)`, constant radiance.
    Sun { dir: V3, cos_max: f32, omega: f32, le: V3 },
}

pub struct Scene {
    pub bvh: Bvh,
    pub info: Vec<TriInfo>,
    pub mats: Vec<Material>,
    pub lights: Vec<Light>,
    /// sky radiance gradient along +y: (bottom, top)
    pub env: Option<(V3, V3)>,
    pub cam: Camera,
}
impl Scene {
    #[inline(always)]
    fn n_lights(&self) -> usize {
        self.lights.len() + self.env.is_some() as usize
    }
    #[inline(always)]
    fn env_rad(&self, d: V3) -> V3 {
        match self.env {
            Some((lo, hi)) => lo.lerp(hi, 0.5 * (d.y + 1.0)),
            None => V3::ZERO,
        }
    }
}

pub struct SceneBuilder {
    tris: Vec<[V3; 3]>,
    info: Vec<TriInfo>,
    mats: Vec<Material>,
    lights: Vec<Light>,
    pub env: Option<(V3, V3)>,
    pub cam: Camera,
}
impl SceneBuilder {
    pub fn new() -> Self {
        SceneBuilder { tris: vec![], info: vec![], mats: vec![], lights: vec![], env: None, cam: Camera::new(V3::ZERO, v3(0., 0., 1.), v3(0., 1., 0.), 40.0, 1.0) }
    }
    pub fn mat(&mut self, m: Material) -> u32 {
        self.mats.push(m);
        (self.mats.len() - 1) as u32
    }
    pub fn add_tri(&mut self, t: [V3; 3], mat: u32, obj: u32, smooth_center: Option<V3>) {
        self.tris.push(t);
        self.info.push(TriInfo { mat, obj, smooth: smooth_center.is_some(), center: smooth_center.unwrap_or(V3::ZERO) });
    }
    pub fn add_sphere(&mut self, c: V3, r: f32, nlat: usize, nlon: usize, mat: u32, obj: u32) {
        let mut v = vec![];
        crate::scenes::uv_sphere(c, r, nlat, nlon, &mut v);
        for t in v {
            self.add_tri(t, mat, obj, Some(c));
        }
    }
    pub fn add_area_light(&mut self, c: V3, e1: V3, e2: V3, le: V3, obj: u32) {
        let n = e1.cross(e2);
        let area = n.len();
        let m = self.mat(Material::emitter(le, area));
        self.add_tri([c, c + e1, c + e1 + e2], m, obj, None);
        self.add_tri([c, c + e1 + e2, c + e2], m, obj, None);
        self.lights.push(Light::Quad { c, e1, e2, n: n.norm(), area, le });
    }
    pub fn set_sun(&mut self, dir_to_sun: V3, ang_radius: f32, le: V3) {
        let cos_max = ang_radius.cos();
        self.lights.push(Light::Sun { dir: dir_to_sun.norm(), cos_max, omega: 2.0 * PI * (1.0 - cos_max), le });
    }
    pub fn build(self) -> Scene {
        let bvh = Bvh::build(&self.tris);
        Scene { bvh, info: self.info, mats: self.mats, lights: self.lights, env: self.env, cam: self.cam }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Strategy {
    Mis,
    BsdfOnly,
    NeeOnly,
}
#[derive(Clone, Copy)]
pub struct PathCfg {
    pub max_total: u32,
    pub max_diffuse: u32,
    pub max_glossy: u32,
    pub max_trans: u32,
    pub rr_start: u32,
    pub strategy: Strategy,
    pub ao_dist: f32,
}
impl Default for PathCfg {
    fn default() -> Self {
        PathCfg { max_total: 24, max_diffuse: 12, max_glossy: 8, max_trans: 12, rr_start: 3, strategy: Strategy::Mis, ao_dist: 100.0 }
    }
}

pub const AOV_ALBEDO: u32 = 1;
pub const AOV_NORMAL: u32 = 2;
pub const AOV_DEPTH: u32 = 4;
pub const AOV_ID: u32 = 8;
pub const AOV_AO: u32 = 16;
pub const AOV_EMIT: u32 = 32;
/// luminance^2 accumulation (per-pixel variance estimate for the denoiser)
pub const AOV_VAR: u32 = 64;
pub const AOV_ALL: u32 = 127;
pub const AOV_DENOISE: u32 = AOV_ALBEDO | AOV_NORMAL | AOV_DEPTH | AOV_VAR;

#[derive(Clone, Copy)]
pub struct Sample {
    pub c: V3,
    pub albedo: V3,
    pub normal: V3,
    pub depth: f32,
    pub id: u32,
    pub ao: f32,
    pub emis: V3,
}

#[inline(always)]
fn power(a: f32, b: f32) -> f32 {
    let a2 = a * a;
    a2 / (a2 + b * b)
}

pub fn trace_path(sc: &Scene, cfg: &PathCfg, flags: u32, mut o: V3, mut d: V3, rng: &mut Rng) -> Sample {
    let mut s = Sample { c: V3::ZERO, albedo: V3::ONE, normal: V3::ZERO, depth: 1e6, id: 0, ao: 1.0, emis: V3::ZERO };
    let mut thr = V3::ONE;
    let mut l = V3::ZERO;
    let mut prev_spec = true;
    let mut prev_pdf = 0.0f32;
    let mut prev_n = V3::ZERO;
    let (mut n_d, mut n_g, mut n_t) = (0u32, 0u32, 0u32);
    let nl = sc.n_lights();
    let psel = if nl > 0 { 1.0 / nl as f32 } else { 0.0 };
    let strat = cfg.strategy;

    for depth in 0..cfg.max_total {
        let Some(h) = sc.bvh.closest(o, d, f32::INFINITY) else {
            // environment / sun contribution through BSDF sampling
            let w_of = |pl: f32| -> f32 {
                if prev_spec || strat == Strategy::BsdfOnly {
                    1.0
                } else if strat == Strategy::NeeOnly {
                    0.0
                } else {
                    power(prev_pdf, pl)
                }
            };
            if sc.env.is_some() {
                let pl = psel * prev_n.dot(d).max(0.0) / PI;
                l += thr * sc.env_rad(d) * w_of(pl);
            }
            for lt in &sc.lights {
                if let Light::Sun { dir, cos_max, omega, le } = lt {
                    if d.dot(*dir) >= *cos_max {
                        l += thr * *le * w_of(psel / *omega);
                    }
                }
            }
            break;
        };
        let pid = sc.bvh.prim[h.slot as usize] as usize;
        let info = &sc.info[pid];
        let mat = &sc.mats[info.mat as usize];
        let tri = &sc.bvh.tris[h.slot as usize];
        let p = o + d * h.t;
        let ngr = tri.e1.cross(tri.e2).norm();
        let wo = -d;

        if !mat.emission.is_zero() {
            let cl = ngr.dot(wo);
            if cl > 0.0 {
                let w = if prev_spec || strat == Strategy::BsdfOnly {
                    1.0
                } else if strat == Strategy::NeeOnly {
                    0.0
                } else {
                    power(prev_pdf, psel * h.t * h.t / (cl * mat.light_area))
                };
                l += thr * mat.emission * w;
            }
            if depth == 0 && flags & AOV_EMIT != 0 {
                s.emis = mat.emission;
            }
            if depth == 0 {
                s.depth = h.t;
                s.normal = ngr;
                s.id = info.obj;
            }
            break;
        }

        let outward = if info.smooth { (p - info.center).norm() } else { ngr };
        let ns = if mat.kind == Kind::Dielectric || outward.dot(wo) >= 0.0 { outward } else { -outward };
        let frame = Onb::new(ns);
        let wo_l = frame.to_local(wo);
        let eps = 1e-4 * (1.0 + p.x.abs().max(p.y.abs()).max(p.z.abs()));
        let off = |dir: V3| -> V3 { p + if dir.dot(ngr) >= 0.0 { ngr * eps } else { -ngr * eps } };

        if depth == 0 {
            s.depth = h.t;
            s.normal = ns;
            s.id = info.obj;
            s.albedo = match mat.kind {
                Kind::Diffuse => mat.albedo,
                Kind::Glossy => (mat.albedo + mat.f0).min(V3::ONE),
                Kind::Dielectric => V3::ONE,
            };
            if flags & AOV_AO != 0 {
                let dir = frame.to_world(cosine_hemisphere(rng.f32(), rng.f32()));
                s.ao = if sc.bvh.occluded(off(dir), dir, cfg.ao_dist) { 0.0 } else { 1.0 };
            }
        }

        // ---- next event estimation ----
        if mat.kind != Kind::Dielectric && strat != Strategy::BsdfOnly && nl > 0 {
            let k = ((rng.f32() * nl as f32) as usize).min(nl - 1);
            // (wi world, radiance, pdf_light, shadow tmax)
            let mut cand: Option<(V3, V3, f32, f32)> = None;
            if k < sc.lights.len() {
                match &sc.lights[k] {
                    Light::Quad { c, e1, e2, n, area, le } => {
                        let q = *c + *e1 * rng.f32() + *e2 * rng.f32();
                        let to = q - p;
                        let d2 = to.len2();
                        let dist = d2.sqrt();
                        let wi = to / dist;
                        let cl = -n.dot(wi);
                        if cl > 0.0 {
                            cand = Some((wi, *le, psel * d2 / (cl * *area), dist * (1.0 - 1e-4) - eps));
                        }
                    }
                    Light::Sun { dir, cos_max, omega, le } => {
                        let cz = 1.0 - rng.f32() * (1.0 - cos_max);
                        let sz = (1.0 - cz * cz).max(0.0).sqrt();
                        let ph = 2.0 * PI * rng.f32();
                        let fr = Onb::new(*dir);
                        let wi = fr.to_world(v3(sz * ph.cos(), sz * ph.sin(), cz));
                        cand = Some((wi, *le, psel / *omega, f32::INFINITY));
                    }
                }
            } else {
                let wl = cosine_hemisphere(rng.f32(), rng.f32());
                let wi = frame.to_world(wl);
                cand = Some((wi, sc.env_rad(wi), psel * wl.z / PI, f32::INFINITY));
            }
            if let Some((wi, le, pl, tmax)) = cand {
                let wi_l = frame.to_local(wi);
                if wi_l.z > 0.0 && pl > 0.0 && !le.is_zero() {
                    let (f, pb) = eval(mat, wo_l, wi_l);
                    if pb > 0.0 && !f.is_zero() && !sc.bvh.occluded(off(wi), wi, tmax) {
                        let w = if strat == Strategy::NeeOnly { 1.0 } else { power(pl, pb) };
                        l += thr * f * le * (wi_l.z * w / pl);
                    }
                }
            }
        }

        // ---- BSDF sampling ----
        let bs = if mat.kind == Kind::Dielectric { sample_dielectric(mat, wo_l, rng.f32()) } else { sample(mat, wo_l, [rng.f32(), rng.f32(), rng.f32()]) };
        let Some(bs) = bs else { break };
        match mat.kind {
            Kind::Diffuse => n_d += 1,
            Kind::Glossy => n_g += 1,
            Kind::Dielectric => n_t += 1,
        }
        if n_d > cfg.max_diffuse || n_g > cfg.max_glossy || n_t > cfg.max_trans {
            break;
        }
        thr *= bs.w;
        if !thr.is_finite() {
            break;
        }
        prev_spec = bs.specular;
        prev_pdf = bs.pdf;
        prev_n = ns;
        d = frame.to_world(bs.wi);
        o = off(d);
        if depth >= cfg.rr_start {
            let q = thr.max_comp().clamp(0.05, 0.95);
            if rng.f32() >= q {
                break;
            }
            thr = thr / q;
        }
    }
    s.c = if l.is_finite() { l } else { V3::ZERO };
    s
}

// ----------------------------------------------------------------------------------------------
// Film + progressive, cancellable, deterministic renderer
// ----------------------------------------------------------------------------------------------

pub const BAND: usize = 8;

pub struct Film {
    pub w: usize,
    pub h: usize,
    pub flags: u32,
    pub color: Vec<f32>,
    pub lum2: Vec<f32>,
    pub albedo: Vec<f32>,
    pub normal: Vec<f32>,
    pub depth: Vec<f32>,
    pub id: Vec<u32>,
    pub ao: Vec<f32>,
    pub emis: Vec<f32>,
    /// samples completed per band of BAND rows (cancel may leave bands at different counts)
    pub band_spp: Vec<AtomicU32>,
}

struct Ptrs {
    color: *mut f32,
    lum2: *mut f32,
    albedo: *mut f32,
    normal: *mut f32,
    depth: *mut f32,
    id: *mut u32,
    ao: *mut f32,
    emis: *mut f32,
}
// Safety: each band task writes only to its own disjoint rows.
unsafe impl Sync for Ptrs {}
unsafe impl Send for Ptrs {}

impl Film {
    pub fn new(w: usize, h: usize, flags: u32) -> Film {
        let n = w * h;
        let z = |on: bool, c: usize| if on { vec![0.0f32; n * c] } else { Vec::new() };
        Film {
            w,
            h,
            flags,
            color: vec![0.0; n * 3],
            lum2: z(flags & AOV_VAR != 0, 1),
            albedo: z(flags & AOV_ALBEDO != 0, 3),
            normal: z(flags & AOV_NORMAL != 0, 3),
            depth: z(flags & AOV_DEPTH != 0, 1),
            id: if flags & AOV_ID != 0 { vec![0u32; n] } else { Vec::new() },
            ao: z(flags & AOV_AO != 0, 1),
            emis: z(flags & AOV_EMIT != 0, 3),
            band_spp: (0..h.div_ceil(BAND)).map(|_| AtomicU32::new(0)).collect(),
        }
    }
    pub fn min_spp(&self) -> u32 {
        self.band_spp.iter().map(|a| a.load(Ordering::Relaxed)).min().unwrap_or(0)
    }
    /// Total bytes of the accumulation buffers (f32 storage).
    pub fn bytes(&self) -> usize {
        (self.color.len() + self.lum2.len() + self.albedo.len() + self.normal.len() + self.depth.len() + self.ao.len() + self.emis.len() + self.id.len()) * 4
    }

    /// Render until every band has `target_spp` samples or `cancel` is raised (checked per band-pass).
    /// Deterministic: sample k of pixel i uses Rng(seed, i, k), independent of the thread count.
    pub fn render(&mut self, sc: &Scene, cfg: &PathCfg, seed: u64, target_spp: u32, cancel: &AtomicBool) {
        let (w, h, flags) = (self.w, self.h, self.flags);
        let ptrs = Ptrs {
            color: self.color.as_mut_ptr(),
            lum2: self.lum2.as_mut_ptr(),
            albedo: self.albedo.as_mut_ptr(),
            normal: self.normal.as_mut_ptr(),
            depth: self.depth.as_mut_ptr(),
            id: self.id.as_mut_ptr(),
            ao: self.ao.as_mut_ptr(),
            emis: self.emis.as_mut_ptr(),
        };
        let nb = self.band_spp.len();
        let spp = &self.band_spp;
        let cam = sc.cam;
        let ptrs = &ptrs;
        let cam_aspect = (w as f32) / (h as f32);
        let mut cam = cam;
        cam.aspect = cam_aspect;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let todo: Vec<usize> = (0..nb).filter(|&b| spp[b].load(Ordering::Relaxed) < target_spp).collect();
            if todo.is_empty() {
                return;
            }
            todo.into_par_iter().for_each(|b| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let k = spp[b].load(Ordering::Relaxed);
                for y in b * BAND..((b + 1) * BAND).min(h) {
                    for x in 0..w {
                        let i = y * w + x;
                        let mut rng = Rng::new(seed, i as u64, k as u64);
                        let (jx, jy) = (rng.f32(), rng.f32());
                        let (ro, rd) = cam.ray((x as f32 + jx) / w as f32, (y as f32 + jy) / h as f32);
                        let sm = trace_path(sc, cfg, flags, ro, rd, &mut rng);
                        // SAFETY: rows of band b are only touched by this task.
                        unsafe {
                            let c = ptrs.color.add(i * 3);
                            *c += sm.c.x;
                            *c.add(1) += sm.c.y;
                            *c.add(2) += sm.c.z;
                            if flags & AOV_VAR != 0 {
                                let lm = sm.c.lum();
                                *ptrs.lum2.add(i) += lm * lm;
                            }
                            if flags & AOV_ALBEDO != 0 {
                                let a = ptrs.albedo.add(i * 3);
                                *a += sm.albedo.x;
                                *a.add(1) += sm.albedo.y;
                                *a.add(2) += sm.albedo.z;
                            }
                            if flags & AOV_NORMAL != 0 {
                                let a = ptrs.normal.add(i * 3);
                                *a += sm.normal.x;
                                *a.add(1) += sm.normal.y;
                                *a.add(2) += sm.normal.z;
                            }
                            if flags & AOV_DEPTH != 0 {
                                *ptrs.depth.add(i) += sm.depth;
                            }
                            if flags & AOV_ID != 0 && k == 0 {
                                *ptrs.id.add(i) = sm.id;
                            }
                            if flags & AOV_AO != 0 {
                                *ptrs.ao.add(i) += sm.ao;
                            }
                            if flags & AOV_EMIT != 0 {
                                let a = ptrs.emis.add(i * 3);
                                *a += sm.emis.x;
                                *a.add(1) += sm.emis.y;
                                *a.add(2) += sm.emis.z;
                            }
                        }
                    }
                }
                spp[b].store(k + 1, Ordering::Relaxed);
            });
        }
    }

    pub fn spp_of_row(&self, y: usize) -> f32 {
        self.band_spp[y / BAND].load(Ordering::Relaxed).max(1) as f32
    }

    /// Averaged buffers (RGB f32). Returns (color, albedo, normal(normalised), depth, var_of_mean_luminance).
    pub fn resolve(&self) -> Resolved {
        let n = self.w * self.h;
        let mut r = Resolved { w: self.w, h: self.h, color: vec![0.0; n * 3], albedo: vec![1.0; n * 3], normal: vec![0.0; n * 3], depth: vec![1e6; n], var: vec![0.0; n] };
        for y in 0..self.h {
            let sp = self.spp_of_row(y);
            let inv = 1.0 / sp;
            for x in 0..self.w {
                let i = y * self.w + x;
                for c in 0..3 {
                    r.color[i * 3 + c] = self.color[i * 3 + c] * inv;
                    if !self.albedo.is_empty() {
                        r.albedo[i * 3 + c] = self.albedo[i * 3 + c] * inv;
                    }
                    if !self.normal.is_empty() {
                        r.normal[i * 3 + c] = self.normal[i * 3 + c] * inv;
                    }
                }
                if !self.depth.is_empty() {
                    r.depth[i] = self.depth[i] * inv;
                }
                if !self.lum2.is_empty() && sp > 1.0 {
                    let m = v3(r.color[i * 3], r.color[i * 3 + 1], r.color[i * 3 + 2]).lum();
                    let e2 = self.lum2[i] * inv;
                    r.var[i] = ((e2 - m * m).max(0.0)) / sp;
                }
            }
        }
        r
    }
}

pub struct Resolved {
    pub w: usize,
    pub h: usize,
    pub color: Vec<f32>,
    pub albedo: Vec<f32>,
    pub normal: Vec<f32>,
    pub depth: Vec<f32>,
    pub var: Vec<f32>,
}
