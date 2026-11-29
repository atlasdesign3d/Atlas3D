//! A-trous (edge-avoiding wavelet) denoiser guided by albedo / normal / depth, with a per-pixel variance
//! estimate for the colour edge-stopping term (SVGF-style). Albedo is demodulated before filtering.
use crate::math::*;
use crate::pt::Resolved;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub iters: usize,
    /// colour (luminance) edge stop strength relative to the local noise std-dev
    pub sig_l: f32,
    /// normal exponent
    pub sig_n: f32,
    /// depth tolerance (relative to depth and pixel distance)
    pub sig_z: f32,
    /// albedo L1 tolerance
    pub sig_a: f32,
}
impl Default for Params {
    fn default() -> Self {
        Params { iters: 5, sig_l: 4.0, sig_n: 64.0, sig_z: 2.0, sig_a: 0.2 }
    }
}

const H: [f32; 5] = [1.0 / 16.0, 1.0 / 4.0, 3.0 / 8.0, 1.0 / 4.0, 1.0 / 16.0];
const AMIN: f32 = 0.02;

pub fn atrous(r: &Resolved, p: &Params) -> Vec<f32> {
    let (w, h) = (r.w, r.h);
    let n = w * h;
    let mut irr = vec![0.0f32; n * 3];
    let mut var = vec![0.0f32; n];
    irr.par_chunks_mut(3).zip(var.par_iter_mut()).enumerate().for_each(|(i, (c, v))| {
        for k in 0..3 {
            c[k] = r.color[i * 3 + k] / r.albedo[i * 3 + k].max(AMIN);
        }
        let la = v3(r.albedo[i * 3], r.albedo[i * 3 + 1], r.albedo[i * 3 + 2]).lum().max(AMIN);
        *v = r.var[i] / (la * la);
    });
    let mut lum: Vec<f32> = (0..n).map(|i| v3(irr[i * 3], irr[i * 3 + 1], irr[i * 3 + 2]).lum()).collect();
    let mut out_c = vec![0.0f32; n * 3];
    let mut out_v = vec![0.0f32; n];
    let mut var_g = vec![0.0f32; n];
    for it in 0..p.iters {
        let step = 1i32 << it;
        // 3x3 smoothed variance used by the luminance edge-stop
        var_g.par_iter_mut().enumerate().for_each(|(i, o)| {
            let (x, y) = ((i % w) as i32, (i / w) as i32);
            let (mut s, mut ws) = (0.0f32, 0.0f32);
            for dy in -1..=1i32 {
                for dx in -1..=1i32 {
                    let (xx, yy) = (x + dx, y + dy);
                    if xx < 0 || yy < 0 || xx >= w as i32 || yy >= h as i32 {
                        continue;
                    }
                    let k = if dx == 0 && dy == 0 { 4.0 } else if dx == 0 || dy == 0 { 2.0 } else { 1.0 };
                    s += k * var[yy as usize * w + xx as usize];
                    ws += k;
                }
            }
            *o = s / ws;
        });
        out_c.par_chunks_mut(3).zip(out_v.par_iter_mut()).enumerate().for_each(|(i, (oc, ov))| {
            let (x, y) = ((i % w) as i32, (i / w) as i32);
            let ni = v3(r.normal[i * 3], r.normal[i * 3 + 1], r.normal[i * 3 + 2]);
            let zi = r.depth[i];
            let ai = v3(r.albedo[i * 3], r.albedo[i * 3 + 1], r.albedo[i * 3 + 2]);
            let li = lum[i];
            let lden = p.sig_l * var_g[i].max(0.0).sqrt() + 1e-4;
            let (mut sw, mut sc, mut sv) = (0.0f32, V3::ZERO, 0.0f32);
            for dy in -2..=2i32 {
                for dx in -2..=2i32 {
                    let (xx, yy) = (x + dx * step, y + dy * step);
                    if xx < 0 || yy < 0 || xx >= w as i32 || yy >= h as i32 {
                        continue;
                    }
                    let j = yy as usize * w + xx as usize;
                    let hk = H[(dx + 2) as usize] * H[(dy + 2) as usize];
                    let wt = if dx == 0 && dy == 0 {
                        hk
                    } else {
                        let nj = v3(r.normal[j * 3], r.normal[j * 3 + 1], r.normal[j * 3 + 2]);
                        let wn = ni.dot(nj).max(0.0).powf(p.sig_n);
                        let rpx = (((dx * dx + dy * dy) as f32).sqrt()) * step as f32;
                        let wz = (-(zi - r.depth[j]).abs() / (p.sig_z * zi * rpx / h as f32 + 1e-6)).exp();
                        let aj = v3(r.albedo[j * 3], r.albedo[j * 3 + 1], r.albedo[j * 3 + 2]);
                        let da = (ai - aj).x.abs() + (ai - aj).y.abs() + (ai - aj).z.abs();
                        let wa = (-da / p.sig_a).exp();
                        let wl = (-(li - lum[j]).abs() / lden).exp();
                        hk * wn * wz * wa * wl
                    };
                    sw += wt;
                    sc += v3(irr[j * 3], irr[j * 3 + 1], irr[j * 3 + 2]) * wt;
                    sv += wt * wt * var[j];
                }
            }
            let c = sc / sw;
            oc[0] = c.x;
            oc[1] = c.y;
            oc[2] = c.z;
            *ov = sv / (sw * sw);
        });
        std::mem::swap(&mut irr, &mut out_c);
        std::mem::swap(&mut var, &mut out_v);
        lum.par_iter_mut().enumerate().for_each(|(i, l)| *l = v3(irr[i * 3], irr[i * 3 + 1], irr[i * 3 + 2]).lum());
    }
    // re-modulate
    irr.par_chunks_mut(3).enumerate().for_each(|(i, c)| {
        for k in 0..3 {
            c[k] *= r.albedo[i * 3 + k].max(AMIN);
        }
    });
    irr
}
