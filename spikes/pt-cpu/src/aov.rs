//! AOV storage cost model + f16 conversion (own implementation).

pub struct Pass {
    pub name: &'static str,
    pub channels: usize,
    /// bytes per channel in the f32 variant / f16 variant
    pub b32: usize,
    pub b16: usize,
}
/// ID is a u32 (index) in both variants (f16 cannot hold >2048 exact integers); in the f16 variant a u16 would
/// limit to 65 535 objects, so we keep u32 and report it that way.
pub const PASSES: [Pass; 7] = [
    Pass { name: "color (RGB)", channels: 3, b32: 4, b16: 2 },
    Pass { name: "albedo (RGB)", channels: 3, b32: 4, b16: 2 },
    Pass { name: "normal (XYZ)", channels: 3, b32: 4, b16: 2 },
    Pass { name: "depth (Z)", channels: 1, b32: 4, b16: 2 },
    Pass { name: "object ID (u32)", channels: 1, b32: 4, b16: 4 },
    Pass { name: "AO", channels: 1, b32: 4, b16: 2 },
    Pass { name: "emission (RGB)", channels: 3, b32: 4, b16: 2 },
];
impl Pass {
    pub fn bpp32(&self) -> usize {
        self.channels * self.b32
    }
    pub fn bpp16(&self) -> usize {
        self.channels * self.b16
    }
}

/// f32 -> IEEE half bits, round-to-nearest-even.
pub fn f32_to_f16(f: f32) -> u16 {
    let x = f.to_bits();
    let sign = ((x >> 16) & 0x8000) as u16;
    let e = ((x >> 23) & 0xFF) as i32;
    let m = x & 0x7F_FFFF;
    if e == 0xFF {
        return sign | 0x7C00 | if m != 0 { 0x200 } else { 0 };
    }
    let ne = e - 127 + 15;
    if ne >= 0x1F {
        return sign | 0x7C00;
    }
    if ne <= 0 {
        if ne < -10 {
            return sign;
        }
        let m = m | 0x80_0000;
        let shift = (14 - ne) as u32;
        let mut hm = (m >> shift) as u16;
        let rem = m & ((1 << shift) - 1);
        let half = 1 << (shift - 1);
        if rem > half || (rem == half && hm & 1 == 1) {
            hm += 1;
        }
        return sign | hm;
    }
    let mut h = sign | ((ne as u16) << 10) | (m >> 13) as u16;
    let rem = m & 0x1FFF;
    if rem > 0x1000 || (rem == 0x1000 && h & 1 == 1) {
        h += 1;
    }
    h
}
pub fn f16_to_f32(h: u16) -> f32 {
    let s = ((h & 0x8000) as u32) << 16;
    let e = ((h >> 10) & 0x1F) as u32;
    let m = (h & 0x3FF) as u32;
    let bits = if e == 0 {
        if m == 0 {
            s
        } else {
            let mut e2 = 127 - 15 + 1;
            let mut m2 = m;
            while m2 & 0x400 == 0 {
                m2 <<= 1;
                e2 -= 1;
            }
            s | ((e2 as u32) << 23) | ((m2 & 0x3FF) << 13)
        }
    } else if e == 0x1F {
        s | 0x7F80_0000 | (m << 13)
    } else {
        s | ((e + 127 - 15) << 23) | (m << 13)
    };
    f32::from_bits(bits)
}
