//! Radiance `.hdr` (RGBE) panoramas, read without dependencies. Used for the
//! 360° sky: the app shows 8-bit images, so `to_sky_rgba8` squeezes the
//! brightness range instead of clipping the sun and the bright sky.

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
    let mut scan = vec![0u8; w * 4];
    for y in 0..h {
        let rle = (8..32768).contains(&w) && bytes.len() >= pos + 4 && bytes[pos] == 2 && bytes[pos + 1] == 2 && (bytes[pos + 2] & 0x80) == 0 && ((bytes[pos + 2] as usize) << 8 | bytes[pos + 3] as usize) == w;
        if rle {
            pos += 4;
            for ch in 0..4 {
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
                        for i in 0..len {
                            scan[(x + i) * 4 + ch] = v;
                        }
                        x += len;
                    } else {
                        let len = n as usize;
                        if len == 0 || x + len > w || pos + len > bytes.len() {
                            return Err("corrupt run".into());
                        }
                        for i in 0..len {
                            scan[(x + i) * 4 + ch] = bytes[pos + i];
                        }
                        pos += len;
                        x += len;
                    }
                }
            }
        } else {
            let need = w * 4;
            if bytes.len() < pos + need {
                return Err("truncated data".into());
            }
            scan.copy_from_slice(&bytes[pos..pos + need]);
            pos += need;
        }
        for x in 0..w {
            let p = &scan[x * 4..x * 4 + 4];
            let o = (y * w + x) * 3;
            if p[3] != 0 {
                let f = 2f32.powi(p[3] as i32 - 136);
                rgb[o] = p[0] as f32 * f;
                rgb[o + 1] = p[1] as f32 * f;
                rgb[o + 2] = p[2] as f32 * f;
            }
        }
    }
    Ok(HdrImage { width: w as u32, height: h as u32, rgb })
}

impl HdrImage {
    /// sRGB RGBA8 for the sky. Reinhard curve with a white point, so the
    /// bright parts keep some shape; dim areas stay almost unchanged.
    pub fn to_sky_rgba8(&self) -> Vec<u8> {
        let max = self.rgb.iter().cloned().fold(1.0f32, f32::max).min(16.0);
        let w2 = max * max;
        let enc = |v: f32| {
            let v = v.max(0.0);
            let t = v * (1.0 + v / w2) / (1.0 + v);
            (t.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8
        };
        let mut out = Vec::with_capacity(self.rgb.len() / 3 * 4);
        for p in self.rgb.as_chunks::<3>().0 {
            out.extend_from_slice(&[enc(p[0]), enc(p[1]), enc(p[2]), 255]);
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
}
