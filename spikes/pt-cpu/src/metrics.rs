use rayon::prelude::*;
use std::io::{Read, Write};

pub fn srgb(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}
/// linear HDR -> display-referred [0,1] RGB (exposure then clamp then sRGB OETF). Same transform for every image compared.
pub fn to_ldr(img: &[f32], exposure: f32) -> Vec<f32> {
    img.par_iter().map(|&v| srgb(v * exposure)).collect()
}
pub fn mean_lum(img: &[f32]) -> f64 {
    let n = img.len() / 3;
    (0..n).map(|i| 0.2126 * img[i * 3] as f64 + 0.7152 * img[i * 3 + 1] as f64 + 0.0722 * img[i * 3 + 2] as f64).sum::<f64>() / n as f64
}
pub fn psnr(a: &[f32], b: &[f32]) -> f64 {
    let mse = a.iter().zip(b).map(|(x, y)| ((x - y) as f64).powi(2)).sum::<f64>() / a.len() as f64;
    if mse <= 0.0 {
        return f64::INFINITY;
    }
    10.0 * (1.0 / mse).log10()
}

fn gauss_kernel() -> [f32; 11] {
    let mut k = [0.0f32; 11];
    let mut s = 0.0;
    for i in 0..11 {
        let x = i as f32 - 5.0;
        k[i] = (-(x * x) / (2.0 * 1.5 * 1.5)).exp();
        s += k[i];
    }
    for v in k.iter_mut() {
        *v /= s;
    }
    k
}
/// "valid" separable gaussian filter, output (w-10)x(h-10)
fn blur_valid(src: &[f32], w: usize, h: usize, k: &[f32; 11]) -> Vec<f32> {
    let (ow, oh) = (w - 10, h - 10);
    let mut tmp = vec![0.0f32; ow * h];
    tmp.par_chunks_mut(ow).enumerate().for_each(|(y, row)| {
        for x in 0..ow {
            let mut s = 0.0;
            for i in 0..11 {
                s += k[i] * src[y * w + x + i];
            }
            row[x] = s;
        }
    });
    let mut out = vec![0.0f32; ow * oh];
    out.par_chunks_mut(ow).enumerate().for_each(|(y, row)| {
        for x in 0..ow {
            let mut s = 0.0;
            for i in 0..11 {
                s += k[i] * tmp[(y + i) * ow + x];
            }
            row[x] = s;
        }
    });
    out
}
/// Mean SSIM (Wang et al. 2004, 11x11 gaussian sigma 1.5, K1=0.01, K2=0.03, L=1) on the luma of two LDR RGB images.
pub fn ssim(a: &[f32], b: &[f32], w: usize, h: usize) -> f64 {
    let luma = |im: &[f32]| -> Vec<f32> { (0..w * h).map(|i| 0.2126 * im[i * 3] + 0.7152 * im[i * 3 + 1] + 0.0722 * im[i * 3 + 2]).collect() };
    let (x, y) = (luma(a), luma(b));
    let k = gauss_kernel();
    let xx: Vec<f32> = x.iter().map(|v| v * v).collect();
    let yy: Vec<f32> = y.iter().map(|v| v * v).collect();
    let xy: Vec<f32> = x.iter().zip(&y).map(|(p, q)| p * q).collect();
    let (mx, my) = (blur_valid(&x, w, h, &k), blur_valid(&y, w, h, &k));
    let (sxx, syy, sxy) = (blur_valid(&xx, w, h, &k), blur_valid(&yy, w, h, &k), blur_valid(&xy, w, h, &k));
    let (c1, c2) = (0.01f64 * 0.01, 0.03f64 * 0.03);
    let n = mx.len();
    let mut s = 0.0f64;
    for i in 0..n {
        let (mx_, my_) = (mx[i] as f64, my[i] as f64);
        let vx = sxx[i] as f64 - mx_ * mx_;
        let vy = syy[i] as f64 - my_ * my_;
        let cv = sxy[i] as f64 - mx_ * my_;
        s += ((2.0 * mx_ * my_ + c1) * (2.0 * cv + c2)) / ((mx_ * mx_ + my_ * my_ + c1) * (vx + vy + c2));
    }
    s / n as f64
}

pub fn write_pfm(path: &str, w: usize, h: usize, rgb: &[f32]) -> std::io::Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    write!(f, "PF\n{} {}\n-1.0\n", w, h)?;
    // PFM is bottom-to-top, little endian
    for y in (0..h).rev() {
        for x in 0..w * 3 {
            f.write_all(&rgb[y * w * 3 + x].to_le_bytes())?;
        }
    }
    Ok(())
}
pub fn read_pfm(path: &str) -> std::io::Result<(usize, usize, Vec<f32>)> {
    let mut d = Vec::new();
    std::fs::File::open(path)?.read_to_end(&mut d)?;
    let mut pos = 0;
    let mut tok = || {
        while d[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let s = pos;
        while !d[pos].is_ascii_whitespace() {
            pos += 1;
        }
        String::from_utf8_lossy(&d[s..pos]).to_string()
    };
    let magic = tok();
    assert_eq!(magic, "PF", "only colour PFM");
    let w: usize = tok().parse().unwrap();
    let h: usize = tok().parse().unwrap();
    let scale: f32 = tok().parse().unwrap();
    pos += 1;
    let le = scale < 0.0;
    let mut v = vec![0.0f32; w * h * 3];
    for y in (0..h).rev() {
        for x in 0..w * 3 {
            let b = [d[pos], d[pos + 1], d[pos + 2], d[pos + 3]];
            pos += 4;
            v[y * w * 3 + x] = if le { f32::from_le_bytes(b) } else { f32::from_be_bytes(b) };
        }
    }
    Ok((w, h, v))
}
pub fn write_ppm(path: &str, w: usize, h: usize, ldr: &[f32]) -> std::io::Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    write!(f, "P6\n{} {}\n255\n", w, h)?;
    let b: Vec<u8> = ldr.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
    f.write_all(&b)
}
