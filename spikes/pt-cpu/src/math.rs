use std::ops::{Add, AddAssign, Div, Index, Mul, MulAssign, Neg, Sub};

pub const PI: f32 = std::f32::consts::PI;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct V3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}
#[inline(always)]
pub const fn v3(x: f32, y: f32, z: f32) -> V3 {
    V3 { x, y, z }
}
impl V3 {
    pub const ZERO: V3 = v3(0.0, 0.0, 0.0);
    pub const ONE: V3 = v3(1.0, 1.0, 1.0);
    #[inline(always)]
    pub fn splat(a: f32) -> V3 {
        v3(a, a, a)
    }
    #[inline(always)]
    pub fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    #[inline(always)]
    pub fn cross(self, o: V3) -> V3 {
        v3(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    #[inline(always)]
    pub fn len2(self) -> f32 {
        self.dot(self)
    }
    #[inline(always)]
    pub fn len(self) -> f32 {
        self.len2().sqrt()
    }
    #[inline(always)]
    pub fn norm(self) -> V3 {
        let l = self.len();
        if l > 0.0 {
            self * (1.0 / l)
        } else {
            self
        }
    }
    #[inline(always)]
    pub fn min(self, o: V3) -> V3 {
        v3(self.x.min(o.x), self.y.min(o.y), self.z.min(o.z))
    }
    #[inline(always)]
    pub fn max(self, o: V3) -> V3 {
        v3(self.x.max(o.x), self.y.max(o.y), self.z.max(o.z))
    }
    #[inline(always)]
    pub fn max_comp(self) -> f32 {
        self.x.max(self.y).max(self.z)
    }
    #[inline(always)]
    pub fn lum(self) -> f32 {
        0.2126 * self.x + 0.7152 * self.y + 0.0722 * self.z
    }
    #[inline(always)]
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }
    #[inline(always)]
    pub fn is_zero(self) -> bool {
        self.x == 0.0 && self.y == 0.0 && self.z == 0.0
    }
    #[inline(always)]
    pub fn lerp(self, o: V3, t: f32) -> V3 {
        self * (1.0 - t) + o * t
    }
}
impl Index<usize> for V3 {
    type Output = f32;
    #[inline(always)]
    fn index(&self, i: usize) -> &f32 {
        match i {
            0 => &self.x,
            1 => &self.y,
            _ => &self.z,
        }
    }
}
impl Add for V3 {
    type Output = V3;
    #[inline(always)]
    fn add(self, o: V3) -> V3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Sub for V3 {
    type Output = V3;
    #[inline(always)]
    fn sub(self, o: V3) -> V3 {
        v3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<V3> for V3 {
    type Output = V3;
    #[inline(always)]
    fn mul(self, o: V3) -> V3 {
        v3(self.x * o.x, self.y * o.y, self.z * o.z)
    }
}
impl Mul<f32> for V3 {
    type Output = V3;
    #[inline(always)]
    fn mul(self, o: f32) -> V3 {
        v3(self.x * o, self.y * o, self.z * o)
    }
}
impl Div<f32> for V3 {
    type Output = V3;
    #[inline(always)]
    fn div(self, o: f32) -> V3 {
        self * (1.0 / o)
    }
}
impl Neg for V3 {
    type Output = V3;
    #[inline(always)]
    fn neg(self) -> V3 {
        v3(-self.x, -self.y, -self.z)
    }
}
impl AddAssign for V3 {
    #[inline(always)]
    fn add_assign(&mut self, o: V3) {
        *self = *self + o;
    }
}
impl MulAssign<V3> for V3 {
    #[inline(always)]
    fn mul_assign(&mut self, o: V3) {
        *self = *self * o;
    }
}

/// Small deterministic RNG (splitmix64 stream). Independent streams from (seed, a, b).
#[derive(Clone)]
pub struct Rng {
    s: u64,
}
#[inline(always)]
fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}
impl Rng {
    pub fn new(seed: u64, a: u64, b: u64) -> Rng {
        let s = mix(seed ^ mix(a.wrapping_add(0x9E3779B97F4A7C15)) ^ mix(b.wrapping_mul(0xC2B2AE3D27D4EB4F).wrapping_add(1)));
        Rng { s }
    }
    #[inline(always)]
    pub fn u32(&mut self) -> u32 {
        self.s = self.s.wrapping_add(0x9E3779B97F4A7C15);
        (mix(self.s) >> 32) as u32
    }
    /// Uniform in [0,1).
    #[inline(always)]
    pub fn f32(&mut self) -> f32 {
        (self.u32() >> 8) as f32 * (1.0 / 16777216.0)
    }
}

/// Orthonormal basis around a normal (Duff et al. 2017).
#[derive(Clone, Copy)]
pub struct Onb {
    pub t: V3,
    pub b: V3,
    pub n: V3,
}
impl Onb {
    #[inline(always)]
    pub fn new(n: V3) -> Onb {
        let sign = 1.0f32.copysign(n.z);
        let a = -1.0 / (sign + n.z);
        let b = n.x * n.y * a;
        Onb {
            t: v3(1.0 + sign * n.x * n.x * a, sign * b, -sign * n.x),
            b: v3(b, sign + n.y * n.y * a, -n.y),
            n,
        }
    }
    #[inline(always)]
    pub fn to_local(&self, v: V3) -> V3 {
        v3(v.dot(self.t), v.dot(self.b), v.dot(self.n))
    }
    #[inline(always)]
    pub fn to_world(&self, l: V3) -> V3 {
        self.t * l.x + self.b * l.y + self.n * l.z
    }
}

#[inline(always)]
pub fn cosine_hemisphere(u1: f32, u2: f32) -> V3 {
    let r = u1.sqrt();
    let phi = 2.0 * PI * u2;
    v3(r * phi.cos(), r * phi.sin(), (1.0 - u1).max(0.0).sqrt())
}

pub fn median(v: &mut Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        0.5 * (v[n / 2 - 1] + v[n / 2])
    }
}
