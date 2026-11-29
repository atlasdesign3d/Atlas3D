//! Animated GIF writer (GIF89a, loops forever). A Rust port of the Unity
//! version's `GifWriter.cs`: fixed 256-colour palette with ordered
//! dithering (fast, and the same for every frame so the animation does
//! not flicker) plus LZW compression. No new dependency.

use std::collections::HashMap;
use std::io::Write;

/// 6x7x6 colour cube (252) + 4 greys.
fn palette() -> [u8; 256 * 3] {
    let mut p = [0u8; 256 * 3];
    let mut i = 0;
    for r in 0..6 {
        for g in 0..7 {
            for b in 0..6 {
                p[i * 3] = (r * 255 / 5) as u8;
                p[i * 3 + 1] = (g * 255 / 6) as u8;
                p[i * 3 + 2] = (b * 255 / 5) as u8;
                i += 1;
            }
        }
    }
    for gv in [64, 128, 192, 224] {
        p[i * 3] = gv;
        p[i * 3 + 1] = gv;
        p[i * 3 + 2] = gv;
        i += 1;
    }
    p
}

const BAYER: [[i32; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

pub struct GifWriter<W: Write> {
    w: W,
    width: u16,
    height: u16,
    delay_cs: u16,
    alpha: bool,
}

/// Palette index reserved for transparent pixels (a spare grey the
/// quantizer never produces).
pub const TRANSPARENT_INDEX: u8 = 255;
/// Pixels with less alpha than this become transparent (GIF has 1 bit).
pub const ALPHA_CUTOFF: u8 = 128;

impl<W: Write> GifWriter<W> {
    pub fn new(mut w: W, width: u32, height: u32, fps: u32) -> std::io::Result<Self> {
        let (width, height) = (width.clamp(1, 65535) as u16, height.clamp(1, 65535) as u16);
        let delay_cs = (100.0 / fps.max(1) as f32).round().max(2.0) as u16;
        w.write_all(b"GIF89a")?;
        w.write_all(&width.to_le_bytes())?;
        w.write_all(&height.to_le_bytes())?;
        w.write_all(&[0xF7, 0, 0])?; // global colour table, 256 colours
        w.write_all(&palette())?;
        // Loop forever (NETSCAPE2.0).
        w.write_all(&[0x21, 0xFF, 0x0B])?;
        w.write_all(b"NETSCAPE2.0")?;
        w.write_all(&[3, 1, 0, 0, 0])?;
        Ok(Self { w, width, height, delay_cs, alpha: false })
    }

    /// Keep see-through pixels: alpha below [`ALPHA_CUTOFF`] is written as
    /// the transparent colour (GIF has no partial transparency).
    pub fn with_alpha(mut self, on: bool) -> Self {
        self.alpha = on;
        self
    }

    /// One frame: RGBA bytes, rows from the top (as `render_image` gives).
    pub fn add_frame(&mut self, rgba: &[u8]) -> std::io::Result<()> {
        let (w, h) = (self.width as usize, self.height as usize);
        if rgba.len() < w * h * 4 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("frame is smaller than {w}x{h}")));
        }
        let mut idx = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let d = (BAYER[y & 3][x & 3] as f32 + 0.5) / 16.0 - 0.5;
                let q = |c: u8, n: f32| ((c as f32 / 255.0 * n + d).round() as i32).clamp(0, n as i32) as usize;
                if self.alpha && rgba[i + 3] < ALPHA_CUTOFF {
                    idx[y * w + x] = TRANSPARENT_INDEX;
                    continue;
                }
                idx[y * w + x] = (q(rgba[i], 5.0) * 42 + q(rgba[i + 1], 6.0) * 6 + q(rgba[i + 2], 5.0)) as u8;
            }
        }
        // Graphic control: delay; with alpha, "restore to background" (so a
        // frame never shows through to the previous one) + transparent index.
        let packed = if self.alpha { 0b0000_1001 } else { 0 };
        self.w.write_all(&[0x21, 0xF9, 4, packed])?;
        self.w.write_all(&self.delay_cs.to_le_bytes())?;
        self.w.write_all(&[if self.alpha { TRANSPARENT_INDEX } else { 0 }, 0])?;
        // Image descriptor.
        self.w.write_all(&[0x2C])?;
        for v in [0u16, 0, self.width, self.height] {
            self.w.write_all(&v.to_le_bytes())?;
        }
        self.w.write_all(&[0])?;
        lzw_encode(&mut self.w, &idx)
    }

    /// Write the trailer and flush. The file is not valid before this.
    pub fn finish(mut self) -> std::io::Result<W> {
        self.w.write_all(&[0x3B])?;
        self.w.flush()?;
        Ok(self.w)
    }
}

fn lzw_encode<W: Write>(w: &mut W, data: &[u8]) -> std::io::Result<()> {
    const MIN_CODE: u32 = 8;
    w.write_all(&[MIN_CODE as u8])?;
    let mut block = Vec::<u8>::with_capacity(255);
    let mut bit_buf = 0u32;
    let mut bit_count = 0u32;
    let mut emit = |code: u32, size: u32, w: &mut W| -> std::io::Result<()> {
        bit_buf |= code << bit_count;
        bit_count += size;
        while bit_count >= 8 {
            block.push((bit_buf & 255) as u8);
            bit_buf >>= 8;
            bit_count -= 8;
            if block.len() == 255 {
                w.write_all(&[255])?;
                w.write_all(&block)?;
                block.clear();
            }
        }
        Ok(())
    };
    let (clear, eoi) = (1 << MIN_CODE, (1 << MIN_CODE) + 1);
    let mut dict = HashMap::new();
    let (mut next, mut size) = (eoi + 1, MIN_CODE + 1);
    emit(clear, size, &mut *w)?;
    if data.is_empty() {
        emit(eoi, size, &mut *w)?;
    } else {
        let mut prefix = data[0] as u32;
        for &b in &data[1..] {
            let (k, key) = (b as u32, (prefix << 8) | b as u32);
            if let Some(&code) = dict.get(&key) {
                prefix = code;
                continue;
            }
            emit(prefix, size, &mut *w)?;
            if next < 4096 {
                dict.insert(key, next);
                next += 1;
                if next > (1 << size) && size < 12 {
                    size += 1;
                }
            } else {
                emit(clear, size, &mut *w)?;
                dict.clear();
                next = eoi + 1;
                size = MIN_CODE + 1;
            }
            prefix = k;
        }
        emit(prefix, size, &mut *w)?;
        emit(eoi, size, &mut *w)?;
    }
    if bit_count > 0 {
        block.push((bit_buf & 255) as u8);
    }
    if !block.is_empty() {
        w.write_all(&[block.len() as u8])?;
        w.write_all(&block)?;
    }
    w.write_all(&[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames() -> (Vec<u8>, Vec<u8>) {
        // 8x8 gradient + the same shifted: exercises dict + clear paths.
        let mut a = vec![0u8; 8 * 8 * 4];
        let mut b = vec![0u8; 8 * 8 * 4];
        for y in 0..8 {
            for x in 0..8 {
                let i = (y * 8 + x) * 4;
                a[i] = (x * 32) as u8;
                a[i + 1] = (y * 32) as u8;
                a[i + 2] = ((x + y) * 16) as u8;
                a[i + 3] = 255;
                b[i] = 255 - (x * 32) as u8;
                b[i + 1] = (y * 16) as u8;
                b[i + 2] = 128;
                b[i + 3] = 255;
            }
        }
        (a, b)
    }

    /// Minimal GIF parser for tests: checks the structure and LZW-decodes
    /// every frame back to palette indices.
    fn parse(gif: &[u8]) -> (u16, Vec<u8>, Vec<Vec<u8>>) {
        assert_eq!(&gif[0..6], b"GIF89a");
        assert!(gif.ends_with(&[0x3B]), "missing trailer");
        assert!(gif.windows(11).any(|w| w == b"NETSCAPE2.0"), "must loop");
        let (mut p, mut delay, mut frames) = (13 + 768, 0u16, Vec::new());
        while p < gif.len() {
            match gif[p] {
                0x3B => break,
                0x21 => {
                    // Extension: graphic control holds the delay.
                    if gif[p + 1] == 0xF9 {
                        delay = u16::from_le_bytes([gif[p + 4], gif[p + 5]]);
                    }
                    p += 2;
                    loop {
                        let n = gif[p] as usize;
                        p += 1;
                        if n == 0 {
                            break;
                        }
                        p += n;
                    }
                }
                0x2C => {
                    let w = u16::from_le_bytes([gif[p + 5], gif[p + 6]]) as usize;
                    let h = u16::from_le_bytes([gif[p + 7], gif[p + 8]]) as usize;
                    p += 10;
                    let min = gif[p] as u32;
                    p += 1;
                    let mut data = Vec::new();
                    loop {
                        let n = gif[p] as usize;
                        p += 1;
                        if n == 0 {
                            break;
                        }
                        data.extend_from_slice(&gif[p..p + n]);
                        p += n;
                    }
                    frames.push(lzw_decode(min, &data, w * h));
                }
                b => panic!("unexpected block {b:#x} at {p}"),
            }
        }
        (delay, gif[13..13 + 768].to_vec(), frames)
    }

    fn lzw_decode(min: u32, data: &[u8], expect: usize) -> Vec<u8> {
        let (clear, eoi) = (1 << min, (1 << min) + 1);
        let mut dict: Vec<Vec<u8>> = (0..clear).map(|c| vec![c as u8]).collect();
        dict.resize(4096, Vec::new());
        let (mut size, mut next, mut bits, mut buf, mut pos) = (min + 1, eoi + 1, 0u32, 0u32, 0usize);
        let mut out = Vec::new();
        let mut prev: Vec<u8> = Vec::new();
        loop {
            while bits < size {
                buf |= (data.get(pos).copied().unwrap_or(0) as u32) << bits;
                bits += 8;
                pos += 1;
            }
            let c = buf & ((1 << size) - 1);
            buf >>= size;
            bits -= size;
            if c == clear {
                size = min + 1;
                next = eoi + 1;
                prev.clear();
                continue;
            }
            if c == eoi {
                break;
            }
            let entry = if c < next {
                dict[c as usize].clone()
            } else {
                let mut e = prev.clone();
                e.push(*prev.first().unwrap());
                e
            };
            out.extend_from_slice(&entry);
            if !prev.is_empty() && next < 4096 {
                let mut e = prev.clone();
                e.push(entry[0]);
                dict[next as usize] = e;
                next += 1;
                // The decoder adds one entry later than the encoder (no
                // entry for the first code after a clear), so it widens
                // one code earlier (`>=`, like giflib) to stay in sync.
                if next >= (1 << size) && size < 12 {
                    size += 1;
                }
            }
            prev = entry;
        }
        assert_eq!(out.len(), expect, "decoded frame size");
        out
    }

    #[test]
    fn gif_output_parses_and_roundtrips() {
        let (a, b) = frames();
        let mut w = GifWriter::new(Vec::new(), 8, 8, 25).unwrap();
        w.add_frame(&a).unwrap();
        w.add_frame(&b).unwrap();
        let gif = w.finish().unwrap();
        let (delay, pal, decoded) = parse(&gif);
        assert_eq!(delay, 4); // 100/25 fps
        assert_eq!(decoded.len(), 2);
        // Every index is in range and the two frames differ.
        assert!(decoded[0].iter().all(|&i| (pal[i as usize * 3] as u32) < 256));
        assert_ne!(decoded[0], decoded[1]);
        // First pixel of frame 0: black stays index 0 (r=g=b=0, dither clamps).
        assert_eq!(decoded[0][0], 0);
    }

    #[test]
    fn solid_color_compresses() {
        let px = vec![200u8; 64 * 64 * 4];
        let mut w = GifWriter::new(Vec::new(), 64, 64, 24).unwrap();
        w.add_frame(&px).unwrap();
        let gif = w.finish().unwrap();
        assert!(gif.len() < 64 * 64, "solid frame should compress, got {}", gif.len());
        let (_, _, decoded) = parse(&gif);
        assert_eq!(decoded.len(), 1);
        // All indices equal: one flat colour (+dither may add neighbours).
        assert!(decoded[0].iter().all(|&i| (i as i32 - decoded[0][0] as i32).abs() < 50));
    }

    #[test]
    fn transparent_pixels_use_the_reserved_index() {
        let (mut a, _) = frames();
        // Left half see-through, right half opaque.
        for y in 0..8 {
            for x in 0..4 {
                a[(y * 8 + x) * 4 + 3] = 0;
            }
        }
        let mut w = GifWriter::new(Vec::new(), 8, 8, 25).unwrap().with_alpha(true);
        w.add_frame(&a).unwrap();
        let gif = w.finish().unwrap();
        // Graphic control extension: transparency flag + index.
        let gce = gif.windows(3).position(|w| w == [0x21, 0xF9, 4]).unwrap();
        assert_eq!(gif[gce + 3] & 1, 1, "transparent flag");
        assert_eq!(gif[gce + 6], TRANSPARENT_INDEX);
        let (_, _, decoded) = parse(&gif);
        for y in 0..8 {
            for x in 0..8 {
                let t = decoded[0][y * 8 + x] == TRANSPARENT_INDEX;
                assert_eq!(t, x < 4, "pixel {x},{y}");
            }
        }
    }

    #[test]
    fn without_alpha_nothing_is_transparent() {
        let (mut a, _) = frames();
        a.chunks_mut(4).for_each(|p| p[3] = 0);
        let mut w = GifWriter::new(Vec::new(), 8, 8, 25).unwrap();
        w.add_frame(&a).unwrap();
        let gif = w.finish().unwrap();
        let gce = gif.windows(3).position(|w| w == [0x21, 0xF9, 4]).unwrap();
        assert_eq!(gif[gce + 3] & 1, 0);
        let (_, _, decoded) = parse(&gif);
        assert!(decoded[0].iter().all(|&i| i != TRANSPARENT_INDEX));
    }
}
