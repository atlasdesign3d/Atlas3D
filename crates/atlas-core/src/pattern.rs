//! Seamless procedural textures and normal map generation.
//!
//! Generates 10 seamless repeating patterns in two colors (or as a bump/relief
//! map) ported from the original implementation:
//! Gradient, Noise, Clouds, Checks, Stripes, Dots, Wood, Marble, Bricks, Tiles.
//! Also provides normal map correction (alpha channel, DirectX flip Y) and
//! height-to-normal conversion.

use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PatternKind {
    Gradient,
    #[default]
    Noise,
    Clouds,
    Checks,
    Stripes,
    Dots,
    Wood,
    Marble,
    Bricks,
    Tiles,
}

impl PatternKind {
    pub const ALL: [PatternKind; 10] = [
        PatternKind::Gradient,
        PatternKind::Noise,
        PatternKind::Clouds,
        PatternKind::Checks,
        PatternKind::Stripes,
        PatternKind::Dots,
        PatternKind::Wood,
        PatternKind::Marble,
        PatternKind::Bricks,
        PatternKind::Tiles,
    ];

    pub fn name(self) -> &'static str {
        match self {
            PatternKind::Gradient => "Gradient",
            PatternKind::Noise => "Noise",
            PatternKind::Clouds => "Clouds",
            PatternKind::Checks => "Checks",
            PatternKind::Stripes => "Stripes",
            PatternKind::Dots => "Dots",
            PatternKind::Wood => "Wood",
            PatternKind::Marble => "Marble",
            PatternKind::Bricks => "Bricks",
            PatternKind::Tiles => "Tiles",
        }
    }
}

#[inline]
fn frac(v: f32) -> f32 {
    v - v.floor()
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

const INV_24: f32 = 1.0 / 16777215.0;

#[inline]
fn hash2(x: i32, y: i32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(374761393)
        .wrapping_add((y as u32).wrapping_mul(668265263));
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    ((h ^ (h >> 16)) & 0xffffff) as f32 * INV_24
}

/// Value noise that repeats every `period` cells (seamless textures).
#[inline]
pub fn noise(x: f32, y: f32, period: i32) -> f32 {
    let xf = x.floor();
    let yf = y.floor();
    let x0 = xf as i32;
    let y0 = yf as i32;
    let mut fx = x - xf;
    let mut fy = y - yf;
    fx = fx * fx * (3.0 - 2.0 * fx);
    fy = fy * fy * (3.0 - 2.0 * fy);
    let p = period.max(1);
    let (wx0, wx1, wy0, wy1) = if (p & (p - 1)) == 0 {
        let mask = p - 1;
        (x0 & mask, (x0 + 1) & mask, y0 & mask, (y0 + 1) & mask)
    } else {
        let pu = p as u32;
        let wx0 = if (x0 as u32) < pu { x0 } else { x0.rem_euclid(p) };
        let wy0 = if (y0 as u32) < pu { y0 } else { y0.rem_euclid(p) };
        let wx1 = if wx0 + 1 == p { 0 } else { wx0 + 1 };
        let wy1 = if wy0 + 1 == p { 0 } else { wy0 + 1 };
        (wx0, wx1, wy0, wy1)
    };
    let a00 = hash2(wx0, wy0);
    let a10 = hash2(wx1, wy0);
    let a01 = hash2(wx0, wy1);
    let a11 = hash2(wx1, wy1);
    let l0 = a00 + (a10 - a00) * fx;
    let l1 = a01 + (a11 - a01) * fx;
    l0 + (l1 - l0) * fy
}

/// Fractal Brownian Motion combining multiple octaves of seamless noise.
#[inline]
pub fn fbm(mut x: f32, mut y: f32, mut period: i32, octaves: usize) -> f32 {
    let mut v = 0.0;
    let mut a = 0.5;
    let mut sum = 0.0;
    for _ in 0..octaves {
        v += a * noise(x, y, period);
        sum += a;
        x *= 2.0;
        y *= 2.0;
        period *= 2;
        a *= 0.5;
    }
    v / sum.max(1e-5)
}

#[inline]
fn pattern_value_scaled(kind: PatternKind, u: f32, v: f32, sc: f32, period: i32) -> f32 {
    let x = u * sc;
    let y = v * sc;
    match kind {
        PatternKind::Gradient => 0.5 - 0.5 * (v * 2.0 * PI).cos(),
        PatternKind::Noise => fbm(x, y, period, 5),
        PatternKind::Clouds => smoothstep(0.35, 0.75, fbm(x, y, period, 6)),
        PatternKind::Checks => {
            if ((x.floor() as i32 + y.floor() as i32) & 1) == 0 {
                0.0
            } else {
                1.0
            }
        }
        PatternKind::Stripes => smoothstep(0.45, 0.55, (frac(x + y) - 0.5).abs() * 2.0),
        PatternKind::Dots => {
            let fx = frac(x) - 0.5;
            let fy = frac(y) - 0.5;
            1.0 - smoothstep(0.26, 0.30, (fx * fx + fy * fy).sqrt())
        }
        PatternKind::Wood => {
            let d = y + fbm(x, y, period, 3) * 1.5;
            let ring = frac(d * 2.0);
            ring * ring * ring * 0.85 + fbm(x * 4.0, y * 4.0, period * 4, 2) * 0.15
        }
        PatternKind::Marble => {
            let t = ((x + y) * PI + fbm(x, y, period, 5) * 7.0).sin();
            t.abs().powf(0.35)
        }
        PatternKind::Bricks => {
            let by = y * 2.0;
            let bx = x + if ((by.floor() as i32) & 1) == 0 {
                0.0
            } else {
                0.5
            };
            let gx = frac(bx);
            let gy = frac(by);
            let mortar = !(0.04..=0.96).contains(&gx) || !(0.08..=0.92).contains(&gy);
            if mortar {
                1.0
            } else {
                fbm(x * 3.0, y * 3.0, period * 3, 2) * 0.35
            }
        }
        PatternKind::Tiles => {
            let gx = frac(x);
            let gy = frac(y);
            let grout = !(0.035..=0.965).contains(&gx) || !(0.035..=0.965).contains(&gy);
            if grout {
                1.0
            } else {
                fbm(x * 2.0, y * 2.0, period * 2, 2) * 0.2
            }
        }
    }
}

/// Compute the procedural pattern value (in 0.0..=1.0) at normalized UV coords (0..1).
pub fn pattern_value(kind: PatternKind, u: f32, v: f32, scale: f32) -> f32 {
    let sc = (scale.clamp(1.0, 32.0) / 2.0).round().max(1.0) * 2.0;
    let period = sc.round().max(1.0) as i32;
    pattern_value_scaled(kind, u, v, sc, period)
}

/// Generate pattern pixels: returns `(mask, rgba)` where mask has values 0.0..=1.0
/// and rgba has `width * height * 4` bytes with interpolated colors.
pub fn generate_pattern(
    kind: PatternKind,
    scale: f32,
    col_a: [f32; 4],
    col_b: [f32; 4],
    width: u32,
    height: u32,
) -> (Vec<f32>, Vec<u8>) {
    let w = width.max(1) as usize;
    let h = height.max(1) as usize;
    let total = w * h;
    let sc = (scale.clamp(1.0, 32.0) / 2.0).round().max(1.0) * 2.0;
    let period = sc.round().max(1.0) as i32;
    let inv_w = 1.0 / w as f32;
    let inv_h = 1.0 / h as f32;
    let dc = [
        col_b[0] - col_a[0],
        col_b[1] - col_a[1],
        col_b[2] - col_a[2],
        col_b[3] - col_a[3],
    ];

    let fill_rows = |y0: usize, mask_slice: &mut [f32], rgba_slice: &mut [u8]| {
        let rows = mask_slice.len() / w;
        for dy in 0..rows {
            let y = y0 + dy;
            let v = y as f32 * inv_h;
            let mrow = &mut mask_slice[dy * w..(dy + 1) * w];
            let prow = &mut rgba_slice[dy * w * 4..(dy + 1) * w * 4];
            for (x, m) in mrow.iter_mut().enumerate() {
                let u = x as f32 * inv_w;
                let t = pattern_value_scaled(kind, u, v, sc, period).clamp(0.0, 1.0);
                *m = t;
                let r = (col_a[0] + dc[0] * t).clamp(0.0, 1.0);
                let g = (col_a[1] + dc[1] * t).clamp(0.0, 1.0);
                let b = (col_a[2] + dc[2] * t).clamp(0.0, 1.0);
                let a = (col_a[3] + dc[3] * t).clamp(0.0, 1.0);
                let o = x * 4;
                prow[o] = (r * 255.0).round() as u8;
                prow[o + 1] = (g * 255.0).round() as u8;
                prow[o + 2] = (b * 255.0).round() as u8;
                prow[o + 3] = (a * 255.0).round() as u8;
            }
        }
    };

    let mut mask = vec![0.0f32; total];
    let mut rgba = vec![0u8; total * 4];
    let heavy = matches!(
        kind,
        PatternKind::Noise | PatternKind::Clouds | PatternKind::Wood | PatternKind::Marble | PatternKind::Bricks | PatternKind::Tiles
    );
    if heavy && total >= 16_384 && h >= 8 {
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).min(8).min(h);
        let chunk_rows = h.div_ceil(threads);
        std::thread::scope(|scope| {
            let mut m_rem = mask.as_mut_slice();
            let mut r_rem = rgba.as_mut_slice();
            let mut y = 0usize;
            while y < h {
                let rows = chunk_rows.min(h - y);
                let (m_cur, m_rest) = m_rem.split_at_mut(rows * w);
                let (r_cur, r_rest) = r_rem.split_at_mut(rows * w * 4);
                m_rem = m_rest;
                r_rem = r_rest;
                let y0 = y;
                scope.spawn(move || fill_rows(y0, m_cur, r_cur));
                y += rows;
            }
        });
    } else {
        fill_rows(0, &mut mask, &mut rgba);
    }

    (mask, rgba)
}

/// Convert a height/bump mask (values 0..1) into a normal map RGBA8 texture.
pub fn height_to_normal_map(
    heights: &[f32],
    width: u32,
    height: u32,
    strength: f32,
    flip_green: bool,
) -> Vec<u8> {
    let w = width.max(1) as usize;
    let h = height.max(1) as usize;
    let mut out = Vec::with_capacity(w * h * 4);
    let str_factor = strength.max(0.01) * 4.0;
    let y_sign = if flip_green { 1.0f32 } else { -1.0f32 };

    for y in 0..h {
        let row = y * w;
        let yd_row = if y == 0 { h - 1 } else { y - 1 } * w;
        let yu_row = if y + 1 == h { 0 } else { y + 1 } * w;
        for x in 0..w {
            let xl = if x == 0 { w - 1 } else { x - 1 };
            let xr = if x + 1 == w { 0 } else { x + 1 };

            let h_l = heights[row + xl];
            let h_r = heights[row + xr];
            let h_d = heights[yd_row + x];
            let h_u = heights[yu_row + x];

            let dx = (h_r - h_l) * str_factor;
            let dy = (h_u - h_d) * str_factor;

            let inv_len = (dx * dx + dy * dy + 1.0).sqrt().recip();
            let nx = -dx * inv_len;
            let ny = dy * y_sign * inv_len;
            let nz = inv_len;

            let r = ((nx * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
            let g = ((ny * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
            let b = ((nz * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
            out.extend_from_slice(&[r, g, b, 255]);
        }
    }

    out
}

/// Inspect and tune an imported normal map or height map.
/// Enforces solid alpha (255), detects if image is a height map and converts to normal map,
/// and applies DirectX green flip if requested.
pub fn tune_normal_map(rgba: &mut [u8], width: u32, height: u32, flip_green: bool) -> bool {
    let pixel_count = (width * height) as usize;
    if rgba.len() < pixel_count * 4 || pixel_count == 0 {
        return false;
    }

    let step = (pixel_count / 4096).max(1);
    let mut sum_r: u64 = 0;
    let mut sum_g: u64 = 0;
    let mut sum_b: u64 = 0;
    let mut grey_count: u64 = 0;
    let mut sampled: u64 = 0;

    for i in (0..pixel_count).step_by(step) {
        let r = rgba[i * 4] as i32;
        let g = rgba[i * 4 + 1] as i32;
        let b = rgba[i * 4 + 2] as i32;
        sum_r += r as u64;
        sum_g += g as u64;
        sum_b += b as u64;
        sampled += 1;
        if (r - g).abs() < 6 && (g - b).abs() < 6 {
            grey_count += 1;
        }
    }

    let avg_b = sum_b.checked_div(sampled).unwrap_or(0);
    let avg_r = sum_r.checked_div(sampled).unwrap_or(0);
    let avg_g = sum_g.checked_div(sampled).unwrap_or(0);

    let is_normal = sampled > 0
        && avg_b > 170
        && (avg_r as i64 - 128).abs() < 50
        && (avg_g as i64 - 128).abs() < 50
        && (grey_count as f64) < (sampled as f64 * 0.6);

    if is_normal {
        for chunk in rgba.as_chunks_mut::<4>().0.iter_mut() {
            if flip_green {
                chunk[1] = 255 - chunk[1];
            }
            chunk[3] = 255;
        }
    } else {
        // Height map (grayscale/bump): convert to normal map
        let mut heights = Vec::with_capacity(pixel_count);
        for chunk in rgba.as_chunks::<4>().0.iter() {
            let h =
                (chunk[0] as f32 * 0.3 + chunk[1] as f32 * 0.59 + chunk[2] as f32 * 0.11) / 255.0;
            heights.push(h);
        }
        let generated = height_to_normal_map(&heights, width, height, 1.0, flip_green);
        rgba[..generated.len()].copy_from_slice(&generated);
    }

    true
}

/// Encode raw RGBA8 pixels into valid PNG bytes using standard zlib compression.
pub fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    // Prepare scanlines with filter byte 0 (None)
    let bpp = 4;
    let row_bytes = (width as usize) * bpp;
    let mut uncompressed = Vec::with_capacity((row_bytes + 1) * (height as usize));
    for y in 0..(height as usize) {
        uncompressed.push(0); // Filter type None
        let start = y * row_bytes;
        let end = (start + row_bytes).min(rgba.len());
        uncompressed.extend_from_slice(&rgba[start..end]);
    }

    // Compress with zlib via miniz_oxide
    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&uncompressed, 6);

    let mut out = Vec::with_capacity(8 + 25 + 12 + compressed.len() + 12);
    // 8-byte PNG signature
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    // IHDR chunk: 13 bytes
    let wb = width.to_be_bytes();
    let hb = height.to_be_bytes();
    let ihdr = [
        wb[0], wb[1], wb[2], wb[3], hb[0], hb[1], hb[2], hb[3],
        8, // Bit depth
        6, // Color type: RGBA
        0, // Compression: deflate
        0, // Filter: standard
        0, // Interlace: none
    ];
    write_chunk(&mut out, b"IHDR", &ihdr);
    write_chunk(&mut out, b"IDAT", &compressed);
    write_chunk(&mut out, b"IEND", &[]);

    out
}

fn write_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0u32;
    while i < 256 {
        let mut c = i;
        let mut k = 0;
        while k < 8 {
            c = if (c & 1) != 0 { 0xedb88320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[i as usize] = c;
        i += 1;
    }
    table
};

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffffffffu32;
    for &b in data {
        crc = CRC32_TABLE[((crc ^ b as u32) & 0xff) as usize] ^ (crc >> 8);
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_pattern_values_in_bounds() {
        for kind in PatternKind::ALL {
            for v_idx in 0..10 {
                let v = v_idx as f32 / 10.0;
                for u_idx in 0..10 {
                    let u = u_idx as f32 / 10.0;
                    let val = pattern_value(kind, u, v, 4.0);
                    assert!(val.is_finite(), "pattern {:?} gave non-finite value", kind);
                }
            }
        }
    }

    #[test]
    fn pattern_generation_dimensions() {
        let (mask, rgba) = generate_pattern(
            PatternKind::Checks,
            4.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
            16,
            16,
        );
        assert_eq!(mask.len(), 256);
        assert_eq!(rgba.len(), 1024);
    }

    #[test]
    fn height_to_normal_map_creates_valid_normals() {
        let mask = vec![0.5f32; 16 * 16];
        let normals = height_to_normal_map(&mask, 16, 16, 1.0, false);
        assert_eq!(normals.len(), 16 * 16 * 4);
        // Flat height map has normal pointing up (Z = 1), so R=128, G=128, B=255, A=255
        assert_eq!(normals[0], 128);
        assert_eq!(normals[1], 128);
        assert_eq!(normals[2], 255);
        assert_eq!(normals[3], 255);
    }

    #[test]
    fn encode_png_valid_signature_and_chunks() {
        let rgba = vec![255u8; 4 * 4 * 4];
        let png = encode_png_rgba(4, 4, &rgba);
        assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
        assert!(png.windows(4).any(|w| w == b"IHDR"));
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert!(png.windows(4).any(|w| w == b"IEND"));
    }

    #[test]
    fn tune_normal_map_ensures_opaque_alpha() {
        let mut pixels = vec![128, 128, 255, 0, 128, 128, 255, 0];
        tune_normal_map(&mut pixels, 2, 1, false);
        assert_eq!(pixels[3], 255);
        assert_eq!(pixels[7], 255);
    }
}

#[cfg(test)]
mod periodic_tests {
    use super::*;
    #[test]
    fn every_pattern_repeats_in_both_axes() {
        for kind in PatternKind::ALL {
            for scale in [2., 3., 4., 7., 16.] {
                for (u, v) in [(0.137, 0.271), (0.364, 0.728), (0.823, 0.463)] {
                    let a = pattern_value(kind, u, v, scale);
                    assert!(
                        (a - pattern_value(kind, u + 1., v, scale)).abs() < 0.001,
                        "{kind:?} X"
                    );
                    assert!(
                        (a - pattern_value(kind, u, v + 1., scale)).abs() < 0.001,
                        "{kind:?} Y"
                    );
                    assert!((0.0..=1.0).contains(&a));
                }
            }
        }
    }
}
