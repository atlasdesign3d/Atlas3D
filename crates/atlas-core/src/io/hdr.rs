//! Radiance `.hdr` (RGBE) panoramas, read without dependencies. Used for the
//! 360° sky: the app shows 8-bit images, so `to_sky_rgba8` squeezes the
//! brightness range instead of clipping the sun and the bright sky.

use std::sync::OnceLock;

/// Precomputed `2f32.powi(e as i32 - 136)` for RGBE exponent bytes `0..=255`.
const EXP_TABLE: [f32; 256] = {
    let mut t = [0.0f32; 256];
    let mut e = 1usize;
    while e <= 9 {
        // Subnormals: 2^(e - 136) for e in 1..=9 (exp = -135..=-127).
        t[e] = f32::from_bits(1u32 << (e + 13));
        e += 1;
    }
    while e < 256 {
        // Normals: biased exponent = (e - 136) + 127 = e - 9.
        t[e] = f32::from_bits(((e - 9) as u32) << 23);
        e += 1;
    }
    t
};

struct GammaLut {
    /// Lower-bound output byte for each `sqrt(t)` bucket in `0..4096`.
    base: [u8; 4096],
    /// Exact `t` threshold where output byte steps from `b` to `b + 1`.
    thresh: [f32; 256],
}

fn gamma_lut() -> &'static GammaLut {
    static LUT: OnceLock<GammaLut> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut base = [0u8; 4096];
        for (i, slot) in base.iter_mut().enumerate() {
            let u = i as f32 / 4095.0;
            let t = u * u;
            *slot = (t.powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
        }
        let mut thresh = [f32::INFINITY; 256];
        for (b, slot) in thresh.iter_mut().enumerate().take(255) {
            *slot = ((b as f32 + 0.5) / 255.0).powf(2.2);
        }
        GammaLut { base, thresh }
    })
}

pub struct HdrImage {
    pub width: u32,
    pub height: u32,
    /// Linear RGB, rows top-first.
    pub rgb: Vec<f32>,
}

pub fn is_hdr(bytes: &[u8]) -> bool {
    bytes.starts_with(b"#?RADIANCE") || bytes.starts_with(b"#?RGBE")
}

fn line<'a>(b: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    let start = *pos;
    let end = b[start..].iter().position(|&c| c == b'\n')? + start;
    *pos = end + 1;
    Some(&b[start..end])
}

/// Decode an RGBE file (flat or run-length encoded).
pub fn decode(bytes: &[u8]) -> Result<HdrImage, String> {
    if !is_hdr(bytes) {
        return Err("not a Radiance .hdr file".into());
    }
    let mut pos = 0;
    // Header lines until the empty one, then the resolution line.
    loop {
        let l = line(bytes, &mut pos).ok_or("truncated header")?;
        if l.is_empty() {
            break;
        }
    }
    let res = std::str::from_utf8(line(bytes, &mut pos).ok_or("missing size")?).map_err(|_| "bad size line")?.trim().to_string();
    let parts: Vec<&str> = res.split_whitespace().collect();
    if parts.len() != 4 || parts[0] != "-Y" || parts[2] != "+X" {
        return Err("only standard (-Y +X) images are supported".into());
    }
    let h: usize = parts[1].parse().map_err(|_| "bad height")?;
    let w: usize = parts[3].parse().map_err(|_| "bad width")?;
    if w == 0 || h == 0 || w > 16384 || h > 8192 {
        return Err("image size not supported".into());
    }
    let mut rgb = vec![0.0f32; w * h * 3];
    // Planar scanline buffer for RLE lines: [R: w][G: w][B: w][E: w].
    let mut planar = vec![0u8; w * 4];
    for y in 0..h {
        let rle = (8..32768).contains(&w) && bytes.len() >= pos + 4 && bytes[pos] == 2 && bytes[pos + 1] == 2 && (bytes[pos + 2] & 0x80) == 0 && ((bytes[pos + 2] as usize) << 8 | bytes[pos + 3] as usize) == w;
        let row_rgb = &mut rgb[y * w * 3..(y + 1) * w * 3];
        if rle {
            pos += 4;
            for ch in 0..4 {
                let plane = &mut planar[ch * w..(ch + 1) * w];
                let mut x = 0;
                while x < w {
                    let n = *bytes.get(pos).ok_or("truncated data")?;
                    pos += 1;
                    if n > 128 {
                        let len = (n - 128) as usize;
                        let v = *bytes.get(pos).ok_or("truncated data")?;
                        pos += 1;
                        if x + len > w {
                            return Err("corrupt run".into());
                        }
                        plane[x..x + len].fill(v);
                        x += len;
                    } else {
                        let len = n as usize;
                        if len == 0 || x + len > w || pos + len > bytes.len() {
                            return Err("corrupt run".into());
                        }
                        plane[x..x + len].copy_from_slice(&bytes[pos..pos + len]);
                        pos += len;
                        x += len;
                    }
                }
            }
            let (rp, rest) = planar.split_at(w);
            let (gp, rest) = rest.split_at(w);
            let (bp, ep) = rest.split_at(w);
            for (x, dst) in row_rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let e = ep[x];
                if e != 0 {
                    let f = EXP_TABLE[e as usize];
                    dst[0] = rp[x] as f32 * f;
                    dst[1] = gp[x] as f32 * f;
                    dst[2] = bp[x] as f32 * f;
                }
            }
        } else {
            let need = w * 4;
            let src = bytes.get(pos..pos + need).ok_or("truncated data")?;
            pos += need;
            for (p, dst) in src.as_chunks::<4>().0.iter().zip(row_rgb.as_chunks_mut::<3>().0) {
                if p[3] != 0 {
                    let f = EXP_TABLE[p[3] as usize];
                    dst[0] = p[0] as f32 * f;
                    dst[1] = p[1] as f32 * f;
                    dst[2] = p[2] as f32 * f;
                }
            }
        }
    }
    Ok(HdrImage { width: w as u32, height: h as u32, rgb })
}

/// Maximum finite IEEE-754 binary16 value (`(2 - 2^-10) * 2^15 = 65504.0`).
const F16_MAX: f32 = 65504.0;

/// Convert an `f32` to IEEE-754 binary16 (`u16`), rounding to nearest even.
///
/// `NaN` maps to `0.0` (`0x0000`) and finite or infinite magnitudes beyond
/// `65504.0` clamp to `±65504.0` (`0x7BFF` / `0xFBFF`) so GPU `RGBA16F`
/// textures never receive `Inf` or `NaN`.
#[inline]
pub fn f32_to_f16(v: f32) -> u16 {
    if v.is_nan() {
        return 0;
    }
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let abs_bits = bits & 0x7FFF_FFFF;

    // 65504.0f32 has bit pattern 0x477F_E000. Clamping at or above this avoids
    // ever rounding up to IEEE-754 binary16 Infinity (0x7C00).
    if abs_bits >= 0x477F_E000 {
        return sign | 0x7BFF;
    }

    let exp = (abs_bits >> 23) as i32;
    let mant = abs_bits & 0x007F_FFFF;

    // Normal half-float: f32 unbiased exponent >= -14 (biased >= 113).
    if exp >= 113 {
        let h_exp = (exp - 112) as u32;
        let round_bit = 0x0000_1000u32;
        let sticky = mant & 0x0000_0FFF;
        let mut h_mant = mant >> 13;
        if (mant & round_bit) != 0 && (sticky != 0 || (h_mant & 1) != 0) {
            h_mant += 1;
        }
        return sign | (((h_exp << 10) + h_mant) as u16);
    }

    // Too small to round to the smallest binary16 subnormal (2^-24).
    if exp < 102 {
        return sign;
    }

    // Subnormal half-float: unbiased exponent in -25..=-15 (biased 102..=112).
    let sig = mant | 0x0080_0000;
    let shift = (126 - exp) as u32;
    let mut h_mant = sig >> shift;
    let half = 1u32 << (shift - 1);
    let rem = sig & ((1u32 << shift) - 1);
    if rem > half || (rem == half && (h_mant & 1) != 0) {
        h_mant += 1;
    }
    sign | (h_mant as u16)
}

#[inline]
fn sanitize_hdr(v: f32) -> f32 {
    if v.is_nan() || v <= 0.0 {
        0.0
    } else if v.is_infinite() {
        F16_MAX
    } else {
        v
    }
}

impl HdrImage {
    /// Linear HDR RGBA32F pixels for GPU `GL_RGBA32F` sky textures.
    /// Non-finite or negative channels are sanitized to finite values `>= 0.0`
    /// and alpha is `1.0`.
    pub fn to_sky_rgba32f(&self) -> Vec<f32> {
        let mut out = vec![0.0f32; self.rgb.len() / 3 * 4];
        for (p, dst) in self.rgb.as_chunks::<3>().0.iter().zip(out.as_chunks_mut::<4>().0) {
            dst[0] = sanitize_hdr(p[0]);
            dst[1] = sanitize_hdr(p[1]);
            dst[2] = sanitize_hdr(p[2]);
            dst[3] = 1.0;
        }
        out
    }

    /// Packed linear HDR RGBA16F half-floats ready for `GL_RGBA16F` /
    /// `GL_HALF_FLOAT` upload in OpenGL 3.3 and OpenGL ES 3.0.
    /// Negative or `NaN` channels clamp to `0.0`; values above `65504.0` clamp
    /// to `65504.0` (`0x7BFF`); alpha is `1.0` (`0x3C00`).
    pub fn to_sky_rgba16f(&self) -> Vec<u16> {
        const ONE_F16: u16 = 0x3C00;
        let mut out = vec![0u16; self.rgb.len() / 3 * 4];
        for (p, dst) in self.rgb.as_chunks::<3>().0.iter().zip(out.as_chunks_mut::<4>().0) {
            dst[0] = f32_to_f16(sanitize_hdr(p[0]));
            dst[1] = f32_to_f16(sanitize_hdr(p[1]));
            dst[2] = f32_to_f16(sanitize_hdr(p[2]));
            dst[3] = ONE_F16;
        }
        out
    }

    /// sRGB RGBA8 for the sky. Reinhard curve with a white point, so the
    /// bright parts keep some shape; dim areas stay almost unchanged.
    pub fn to_sky_rgba8(&self) -> Vec<u8> {
        let max = self.rgb.iter().copied().fold(1.0f32, f32::max).min(16.0);
        let inv_w2 = 1.0 / (max * max);
        let lut = gamma_lut();
        let enc = |v: f32| -> u8 {
            if v <= 0.0 {
                return 0;
            }
            let t = v * (1.0 + v * inv_w2) / (1.0 + v);
            if t >= 1.0 {
                return 255;
            }
            let idx = (t.sqrt() * 4095.0) as usize;
            let g = lut.base[idx.min(4095)];
            g + u8::from(t >= lut.thresh[g as usize])
        };
        let mut out = vec![0u8; self.rgb.len() / 3 * 4];
        for (p, dst) in self.rgb.as_chunks::<3>().0.iter().zip(out.as_chunks_mut::<4>().0) {
            dst[0] = enc(p[0]);
            dst[1] = enc(p[1]);
            dst[2] = enc(p[2]);
            dst[3] = 255;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(w: usize, h: usize) -> Vec<u8> {
        format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {h} +X {w}\n").into_bytes()
    }

    #[test]
    fn decodes_flat_pixels() {
        let mut b = header(2, 1);
        b.extend_from_slice(&[128, 64, 0, 129, 0, 0, 0, 0]); // 1.0*? : 128*2^(129-136)=1.0
        let img = decode(&b).unwrap();
        assert_eq!((img.width, img.height), (2, 1));
        assert!((img.rgb[0] - 1.0).abs() < 1e-5 && (img.rgb[1] - 0.5).abs() < 1e-5 && img.rgb[2] == 0.0);
        assert_eq!(&img.rgb[3..], &[0.0, 0.0, 0.0]);
        let px = img.to_sky_rgba8();
        assert_eq!(px.len(), 8);
        assert_eq!(px[7], 255);
        assert!(px[0] > px[1] && px[1] > px[2]);
    }

    #[test]
    fn decodes_run_length_lines() {
        let w = 8;
        let mut b = header(w, 1);
        b.extend_from_slice(&[2, 2, 0, w as u8]);
        for ch in 0..4 {
            // one run of 8 equal values per channel
            b.extend_from_slice(&[128 + 8, [128u8, 128, 128, 136][ch]]);
        }
        let img = decode(&b).unwrap();
        assert!(img.rgb.chunks(3).all(|p| (p[0] - 128.0).abs() < 1e-3 && p[1] == p[0]));
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        assert!(decode(b"hello").is_err());
        let mut b = header(4, 4);
        b.extend_from_slice(&[1, 2, 3]);
        assert!(decode(&b).is_err());
        assert!(decode(&header(0, 0)).is_err());
        let mut rle = header(8, 1);
        rle.extend_from_slice(&[2, 2, 0, 8, 200]);
        assert!(decode(&rle).is_err());
    }

    #[test]
    fn exp_table_and_gamma_lut_match_exact_reference() {
        assert_eq!(EXP_TABLE[0], 0.0);
        for (e, &v) in EXP_TABLE.iter().enumerate().skip(1) {
            let expected = 2.0f64.powi(e as i32 - 136) as f32;
            assert_eq!(v.to_bits(), expected.to_bits(), "EXP_TABLE[{e}] mismatch");
            if e >= 9 {
                assert_eq!(v.to_bits(), 2.0f32.powi(e as i32 - 136).to_bits());
            }
        }
        let samples = 2000usize;
        let mut rgb = Vec::with_capacity(samples * 3);
        for i in 0..samples {
            let t = i as f32 / (samples - 1) as f32;
            rgb.push(t * t * 32.0);
            rgb.push(t * 2.5);
            rgb.push(if i == 0 { -0.1 } else { (i as f32 * 0.00037).powi(3) });
        }
        let img = HdrImage { width: samples as u32, height: 1, rgb: rgb.clone() };
        let got = img.to_sky_rgba8();
        let max = rgb.iter().copied().fold(1.0f32, f32::max).min(16.0);
        let w2 = max * max;
        for (i, p) in rgb.as_chunks::<3>().0.iter().enumerate() {
            for k in 0..3 {
                let c = p[k].max(0.0);
                let tm = (c * (1.0 + c / w2)) / (1.0 + c);
                let want = (tm.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
                assert_eq!(got[i * 4 + k], want, "sample {i} ch {k} c={c}");
            }
            assert_eq!(got[i * 4 + 3], 255);
        }
    }

    fn f16_to_f32(h: u16) -> f32 {
        let sign = ((h & 0x8000) as u32) << 16;
        let exp = ((h >> 10) & 0x1F) as u32;
        let mant = (h & 0x03FF) as u32;
        if exp == 0 {
            if mant == 0 {
                f32::from_bits(sign)
            } else {
                let v = (mant as f32) * 2.0f32.powi(-24);
                if sign != 0 { -v } else { v }
            }
        } else if exp == 31 {
            if mant == 0 {
                f32::from_bits(sign | 0x7F80_0000)
            } else {
                f32::NAN
            }
        } else {
            f32::from_bits(sign | ((exp + 112) << 23) | (mant << 13))
        }
    }

    #[test]
    fn f32_to_f16_encodes_exact_ieee754_and_clamps_safely() {
        assert_eq!(f32_to_f16(0.0), 0x0000);
        assert_eq!(f32_to_f16(-0.0), 0x8000);
        assert_eq!(f32_to_f16(1.0), 0x3C00);
        assert_eq!(f32_to_f16(-1.0), 0xBC00);
        assert_eq!(f32_to_f16(0.5), 0x3800);
        assert_eq!(f32_to_f16(2.0), 0x4000);
        assert_eq!(f32_to_f16(65504.0), 0x7BFF);
        assert_eq!(f32_to_f16(-65504.0), 0xFBFF);

        // Values above 65504.0 and +/-Inf must clamp to finite max half (never Inf).
        assert_eq!(f32_to_f16(65520.0), 0x7BFF);
        assert_eq!(f32_to_f16(100_000.0), 0x7BFF);
        assert_eq!(f32_to_f16(f32::INFINITY), 0x7BFF);
        assert_eq!(f32_to_f16(-100_000.0), 0xFBFF);
        assert_eq!(f32_to_f16(f32::NEG_INFINITY), 0xFBFF);

        // NaN maps cleanly to 0.0.
        assert_eq!(f32_to_f16(f32::NAN), 0x0000);

        // Subnormals and subnormal->normal boundary.
        let min_sub = 2.0f32.powi(-24);
        assert_eq!(f32_to_f16(min_sub), 0x0001);
        assert_eq!(f32_to_f16(2.0f32.powi(-25)), 0x0000); // exact tie to even -> 0
        assert_eq!(f32_to_f16(f32::from_bits(2.0f32.powi(-25).to_bits() + 1)), 0x0001);
        let min_norm = 2.0f32.powi(-14);
        assert_eq!(f32_to_f16(min_norm), 0x0400);
        assert_eq!(f32_to_f16(min_norm - 2.0f32.powi(-26)), 0x0400); // rounds up to smallest normal

        // Round-trip every finite binary16 value (positive and negative).
        for h in 0u16..=0xFFFF {
            let exp = (h >> 10) & 0x1F;
            if exp == 31 {
                continue;
            }
            let f = f16_to_f32(h);
            assert_eq!(f32_to_f16(f), h, "round-trip failed for 0x{h:04X} ({f})");
        }
    }

    #[test]
    fn sky_rgba32f_and_rgba16f_preserve_hdr_sun_and_sanitize_bad_values() {
        // Pixel 0: bright HDR sun (> 10.0), Pixel 1: negative & NaN & >65504 clamp.
        let img = HdrImage {
            width: 2,
            height: 1,
            rgb: vec![42.5, 18.0, 12.25, -3.5, f32::NAN, 120_000.0],
        };

        let f32_px = img.to_sky_rgba32f();
        assert_eq!(f32_px.len(), 8);
        assert!((f32_px[0] - 42.5).abs() < 1e-6);
        assert!((f32_px[1] - 18.0).abs() < 1e-6);
        assert!((f32_px[2] - 12.25).abs() < 1e-6);
        assert_eq!(f32_px[3], 1.0);
        assert_eq!(f32_px[4], 0.0); // negative clamped to 0
        assert_eq!(f32_px[5], 0.0); // NaN sanitized to 0
        assert_eq!(f32_px[6], 120_000.0);
        assert_eq!(f32_px[7], 1.0);
        assert!(f32_px.iter().all(|v| v.is_finite() && *v >= 0.0));

        let f16_px = img.to_sky_rgba16f();
        assert_eq!(f16_px.len(), 8);
        // Sun pixel > 10.0 is preserved without 8-bit clipping.
        assert!((f16_to_f32(f16_px[0]) - 42.5).abs() < 0.05);
        assert!((f16_to_f32(f16_px[1]) - 18.0).abs() < 0.02);
        assert!((f16_to_f32(f16_px[2]) - 12.25).abs() < 0.02);
        assert_eq!(f16_px[3], 0x3C00); // alpha = 1.0
        // Negative and NaN clamp to 0.0; >65504 clamps to 65504.0 (0x7BFF).
        assert_eq!(f16_px[4], 0x0000);
        assert_eq!(f16_px[5], 0x0000);
        assert_eq!(f16_px[6], 0x7BFF);
        assert_eq!(f16_px[7], 0x3C00);
        // Never emit Inf/NaN exponent (31).
        assert!(f16_px.iter().all(|&h| ((h >> 10) & 0x1F) < 31));
    }
}
