//! Texture paint and vertex paint. No GUI: the app converts pointer hits to
//! mesh-local dabs and calls these routines.
//!
//! * [`Canvas`] is an RGBA8 image (rows top-first, like the decoded
//!   textures). A dab is projected through the mesh UVs: every texel of the
//!   faces near the hit is placed in 3D and weighted by its distance to the
//!   hit, so strokes cross seams and island borders correctly.
//! * Vertex colors live in `Mesh::vcolors` (RGBA, 0..1).
//!
//! Brushes: draw, erase, blur, clone and fill, all with size, strength and
//! hardness. Erase makes texels transparent (vertices go back to white).

use crate::mesh::Mesh;
use glam::{Vec2, Vec3};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintBrush {
    Draw,
    Erase,
    Blur,
    Clone,
    Fill,
}

impl PaintBrush {
    pub const ALL: [PaintBrush; 5] = [PaintBrush::Draw, PaintBrush::Erase, PaintBrush::Blur, PaintBrush::Clone, PaintBrush::Fill];

    /// English name (also the translation key).
    pub fn name(self) -> &'static str {
        match self {
            PaintBrush::Draw => "Draw",
            PaintBrush::Erase => "Erase",
            PaintBrush::Blur => "Blur",
            PaintBrush::Clone => "Clone",
            PaintBrush::Fill => "Fill",
        }
    }

    /// English tooltip (also the translation key).
    pub fn tip(self) -> &'static str {
        match self {
            PaintBrush::Draw => "Paint with the brush color",
            PaintBrush::Erase => "Remove paint (textures turn transparent, vertices go back to white)",
            PaintBrush::Blur => "Soften colors under the brush",
            PaintBrush::Clone => "Copy paint from another place (Ctrl+click sets the source)",
            PaintBrush::Fill => "Fill the area of similar color with the brush color",
        }
    }
}

/// What a dab does. `color` is RGBA 0..1 (display values, no gamma).
#[derive(Clone, Copy, Debug)]
pub struct PaintParams {
    pub brush: PaintBrush,
    pub color: [f32; 4],
    /// 0..1, scaled by the falloff.
    pub strength: f32,
    /// 0 = soft cosine falloff from the center, 1 = hard edge.
    pub hardness: f32,
}

impl Default for PaintParams {
    fn default() -> Self {
        Self { brush: PaintBrush::Draw, color: [1.0, 0.2, 0.2, 1.0], strength: 1.0, hardness: 0.5 }
    }
}

/// Brush weight: 1 up to `hardness * r`, then a cosine fade to 0 at `r`.
pub fn falloff(d: f32, r: f32, hardness: f32) -> f32 {
    if r <= 0.0 || d >= r {
        return 0.0;
    }
    let h = hardness.clamp(0.0, 0.99) * r;
    if d <= h {
        return 1.0;
    }
    let t = (d - h) / (r - h);
    0.5 + 0.5 * (t * std::f32::consts::PI).cos()
}

const INV_255: f32 = 1.0 / 255.0;

#[inline]
fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Linear <-> sRGB-ish encoding used to keep a material color's look when
/// it moves into a texture.
pub fn encode_srgb(c: f32) -> f32 {
    c.clamp(0.0, 1.0).powf(1.0 / 2.2)
}

/// Blend `src` (straight alpha, weight `w`) over the straight-alpha `dst`.
#[inline]
fn over(dst: [u8; 4], src: [f32; 3], w: f32) -> [u8; 4] {
    let w = w.clamp(0.0, 1.0);
    if w <= 0.0 {
        return dst;
    }
    let da = dst[3] as f32 * INV_255;
    let one_m_w = 1.0 - w;
    let oa = w + da * one_m_w;
    if oa <= 1e-6 {
        return [dst[0], dst[1], dst[2], 0];
    }
    let inv_oa = 1.0 / oa;
    let d_k = da * one_m_w * INV_255;
    [
        to_u8((src[0] * w + dst[0] as f32 * d_k) * inv_oa),
        to_u8((src[1] * w + dst[1] as f32 * d_k) * inv_oa),
        to_u8((src[2] * w + dst[2] as f32 * d_k) * inv_oa),
        to_u8(oa),
    ]
}

#[inline]
fn falloff_d2(d2: f32, r_sq: f32, hard_r: f32, hard_r_sq: f32, inv_fade: f32) -> f32 {
    if d2 >= r_sq {
        return 0.0;
    }
    if d2 <= hard_r_sq {
        return 1.0;
    }
    let t = (d2.sqrt() - hard_r) * inv_fade;
    0.5 + 0.5 * (t * std::f32::consts::PI).cos()
}

/// An editable RGBA8 image, rows top-first. UV (0,0) is the bottom-left.
#[derive(Clone, Debug, PartialEq)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Canvas {
    pub const MIN_SIDE: u32 = 16;
    pub const MAX_SIDE: u32 = 4096;

    /// A new canvas filled with `color` (RGBA 0..1). The side is clamped
    /// to a sane range.
    pub fn new(width: u32, height: u32, color: [f32; 4]) -> Self {
        let w = width.clamp(Self::MIN_SIDE, Self::MAX_SIDE);
        let h = height.clamp(Self::MIN_SIDE, Self::MAX_SIDE);
        let px = [to_u8(color[0]), to_u8(color[1]), to_u8(color[2]), to_u8(color[3])];
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for chunk in rgba.as_chunks_mut::<4>().0 {
            *chunk = px;
        }
        Self { width: w, height: h, rgba }
    }

    /// Wrap decoded pixels. `None` when the buffer does not match the size.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        (width > 0 && height > 0 && rgba.len() == (width as usize) * (height as usize) * 4).then_some(Self { width, height, rgba })
    }

    fn idx(&self, x: u32, y: u32) -> usize {
        ((y * self.width + x) * 4) as usize
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = self.idx(x.min(self.width - 1), y.min(self.height - 1));
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }

    /// Texel under a UV coordinate (V = 0 at the bottom), clamped inside.
    pub fn texel_of_uv(&self, uv: Vec2) -> (u32, u32) {
        let x = (uv.x * self.width as f32).floor().clamp(0.0, (self.width - 1) as f32) as u32;
        let y = ((1.0 - uv.y) * self.height as f32).floor().clamp(0.0, (self.height - 1) as f32) as u32;
        (x, y)
    }

    /// Apply per-texel weights with the brush. `clone_off` is the (dx, dy)
    /// from the clone source to the destination, in texels.
    fn apply(&mut self, weights: &HashMap<u32, f32>, p: &PaintParams, clone_off: Option<(i32, i32)>) -> bool {
        if weights.is_empty() {
            return false;
        }
        let (w, h) = (self.width as i32, self.height as i32);
        let mut out: Vec<(usize, [u8; 4])> = Vec::with_capacity(weights.len());
        for (&i, &wt) in weights {
            let (x, y) = ((i % self.width) as i32, (i / self.width) as i32);
            let a = wt * p.strength;
            let dst = self.pixel(x as u32, y as u32);
            let new = match p.brush {
                PaintBrush::Draw | PaintBrush::Fill => over(dst, [p.color[0], p.color[1], p.color[2]], a * p.color[3]),
                PaintBrush::Erase => {
                    let k = 1.0 - a.clamp(0.0, 1.0);
                    [dst[0], dst[1], dst[2], to_u8(dst[3] as f32 / 255.0 * k)]
                }
                PaintBrush::Blur => {
                    // 5x5 box average (alpha-weighted) of the pre-stroke pixels.
                    let (mut acc, mut aw) = ([0.0f32; 3], 0.0f32);
                    let mut asum = 0.0;
                    let mut n = 0.0;
                    for dy in -2..=2 {
                        for dx in -2..=2 {
                            let q = self.pixel((x + dx).clamp(0, w - 1) as u32, (y + dy).clamp(0, h - 1) as u32);
                            let qa = q[3] as f32 / 255.0;
                            for c in 0..3 {
                                acc[c] += q[c] as f32 / 255.0 * qa;
                            }
                            aw += qa;
                            asum += qa;
                            n += 1.0;
                        }
                    }
                    if aw <= 1e-6 {
                        dst
                    } else {
                        let avg = [acc[0] / aw, acc[1] / aw, acc[2] / aw];
                        let aa = asum / n;
                        // Move color toward the average, alpha toward its mean.
                        let mix = over(dst, avg, a);
                        let da = dst[3] as f32 / 255.0;
                        [mix[0], mix[1], mix[2], to_u8(da + (aa - da) * a.clamp(0.0, 1.0))]
                    }
                }
                PaintBrush::Clone => match clone_off {
                    Some((dx, dy)) => {
                        let s = self.pixel((x - dx).clamp(0, w - 1) as u32, (y - dy).clamp(0, h - 1) as u32);
                        let sa = s[3] as f32 / 255.0;
                        let c = [s[0] as f32 / 255.0, s[1] as f32 / 255.0, s[2] as f32 / 255.0];
                        over(dst, c, a * sa)
                    }
                    None => dst,
                },
            };
            out.push((self.idx(x as u32, y as u32), new));
        }
        let mut changed = false;
        for (i, px) in out {
            if self.rgba[i..i + 4] != px {
                self.rgba[i..i + 4].copy_from_slice(&px);
                changed = true;
            }
        }
        changed
    }

    /// One round dab straight on the image (UV editor). `radius_uv` is a
    /// fraction of the image width. Fill ignores the radius.
    pub fn dab_uv(&mut self, uv: Vec2, radius_uv: f32, p: &PaintParams, clone_off: Option<(i32, i32)>) -> bool {
        if p.brush == PaintBrush::Fill {
            let (x, y) = self.texel_of_uv(uv);
            return self.flood_fill(x, y, p.color, FILL_TOLERANCE);
        }
        let r = radius_uv * self.width as f32;
        if r <= 0.0 || p.strength <= 0.0 {
            return false;
        }
        let cx = uv.x * self.width as f32;
        let cy = (1.0 - uv.y) * self.height as f32;
        let w = self.width as i32;
        let h = self.height as i32;
        let (x0, x1) = (((cx - r).floor() as i32).max(0), ((cx + r).ceil() as i32).min(w - 1));
        let (y0, y1) = (((cy - r).floor() as i32).max(0), ((cy + r).ceil() as i32).min(h - 1));
        if x0 > x1 || y0 > y1 {
            return false;
        }
        let r_sq = r * r;
        let hard_r = p.hardness.clamp(0.0, 0.99) * r;
        let hard_r_sq = hard_r * hard_r;
        let inv_fade = 1.0 / (r - hard_r);
        let width = self.width as usize;

        match p.brush {
            PaintBrush::Draw => {
                let src = [p.color[0], p.color[1], p.color[2]];
                let k = p.strength * p.color[3];
                let mut changed = false;
                for y in y0..=y1 {
                    let dy = y as f32 + 0.5 - cy;
                    let dy2 = dy * dy;
                    let row = y as usize * width;
                    for x in x0..=x1 {
                        let dx = x as f32 + 0.5 - cx;
                        let f = falloff_d2(dx * dx + dy2, r_sq, hard_r, hard_r_sq, inv_fade);
                        if f > 0.0 {
                            let i = (row + x as usize) * 4;
                            let dst = [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]];
                            let new = over(dst, src, f * k);
                            if new != dst {
                                self.rgba[i..i + 4].copy_from_slice(&new);
                                changed = true;
                            }
                        }
                    }
                }
                changed
            }
            PaintBrush::Erase => {
                let mut changed = false;
                for y in y0..=y1 {
                    let dy = y as f32 + 0.5 - cy;
                    let dy2 = dy * dy;
                    let row = y as usize * width;
                    for x in x0..=x1 {
                        let dx = x as f32 + 0.5 - cx;
                        let f = falloff_d2(dx * dx + dy2, r_sq, hard_r, hard_r_sq, inv_fade);
                        if f > 0.0 {
                            let i = (row + x as usize) * 4;
                            let k = 1.0 - (f * p.strength).clamp(0.0, 1.0);
                            let na = to_u8(self.rgba[i + 3] as f32 * INV_255 * k);
                            if na != self.rgba[i + 3] {
                                self.rgba[i + 3] = na;
                                changed = true;
                            }
                        }
                    }
                }
                changed
            }
            PaintBrush::Blur => {
                // Separable 5x5 premultiplied box filter over the brush bounding box.
                let bw = (x1 - x0 + 1) as usize;
                let bh = (y1 - y0 + 1) as usize;
                let pw = bw + 4;
                let ph = bh + 4;
                let mut hsum = vec![[0.0f32; 4]; ph * bw];
                let mut premul_row = vec![[0.0f32; 4]; pw];
                for py in 0..ph {
                    let sy = (y0 - 2 + py as i32).clamp(0, h - 1) as usize * width;
                    for (px, slot) in premul_row.iter_mut().enumerate() {
                        let sx = (x0 - 2 + px as i32).clamp(0, w - 1) as usize;
                        let i = (sy + sx) * 4;
                        let qa = self.rgba[i + 3] as f32 * INV_255;
                        let k = qa * INV_255;
                        *slot = [
                            self.rgba[i] as f32 * k,
                            self.rgba[i + 1] as f32 * k,
                            self.rgba[i + 2] as f32 * k,
                            qa,
                        ];
                    }
                    let mut sum = [0.0f32; 4];
                    for p0 in &premul_row[..5] {
                        for c in 0..4 {
                            sum[c] += p0[c];
                        }
                    }
                    let hrow = &mut hsum[py * bw..(py + 1) * bw];
                    hrow[0] = sum;
                    for bx in 1..bw {
                        let add = premul_row[bx + 4];
                        let sub = premul_row[bx - 1];
                        for c in 0..4 {
                            sum[c] += add[c] - sub[c];
                        }
                        hrow[bx] = sum;
                    }
                }
                let mut changed = false;
                for by in 0..bh {
                    let y = y0 + by as i32;
                    let dy = y as f32 + 0.5 - cy;
                    let dy2 = dy * dy;
                    let row = y as usize * width;
                    let r0 = &hsum[by * bw..(by + 1) * bw];
                    let r1 = &hsum[(by + 1) * bw..(by + 2) * bw];
                    let r2 = &hsum[(by + 2) * bw..(by + 3) * bw];
                    let r3 = &hsum[(by + 3) * bw..(by + 4) * bw];
                    let r4 = &hsum[(by + 4) * bw..(by + 5) * bw];
                    for bx in 0..bw {
                        let x = x0 + bx as i32;
                        let dx = x as f32 + 0.5 - cx;
                        let f = falloff_d2(dx * dx + dy2, r_sq, hard_r, hard_r_sq, inv_fade);
                        if f > 0.0 {
                            let aw = r0[bx][3] + r1[bx][3] + r2[bx][3] + r3[bx][3] + r4[bx][3];
                            if aw <= 1e-6 {
                                continue;
                            }
                            let inv_aw = 1.0 / aw;
                            let avg = [
                                (r0[bx][0] + r1[bx][0] + r2[bx][0] + r3[bx][0] + r4[bx][0]) * inv_aw,
                                (r0[bx][1] + r1[bx][1] + r2[bx][1] + r3[bx][1] + r4[bx][1]) * inv_aw,
                                (r0[bx][2] + r1[bx][2] + r2[bx][2] + r3[bx][2] + r4[bx][2]) * inv_aw,
                            ];
                            let aa = aw * (1.0 / 25.0);
                            let a = f * p.strength;
                            let i = (row + x as usize) * 4;
                            let dst = [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]];
                            let mix = over(dst, avg, a);
                            let da = dst[3] as f32 * INV_255;
                            let new = [mix[0], mix[1], mix[2], to_u8(da + (aa - da) * a.clamp(0.0, 1.0))];
                            if new != dst {
                                self.rgba[i..i + 4].copy_from_slice(&new);
                                changed = true;
                            }
                        }
                    }
                }
                changed
            }
            PaintBrush::Clone => {
                let Some((dx_off, dy_off)) = clone_off else { return false };
                let mut out: Vec<(usize, [u8; 4])> = Vec::new();
                for y in y0..=y1 {
                    let dy = y as f32 + 0.5 - cy;
                    let dy2 = dy * dy;
                    let row = y as usize * width;
                    let sy = (y - dy_off).clamp(0, h - 1) as usize * width;
                    for x in x0..=x1 {
                        let dx = x as f32 + 0.5 - cx;
                        let f = falloff_d2(dx * dx + dy2, r_sq, hard_r, hard_r_sq, inv_fade);
                        if f > 0.0 {
                            let sx = (x - dx_off).clamp(0, w - 1) as usize;
                            let si = (sy + sx) * 4;
                            let sa = self.rgba[si + 3] as f32 * INV_255;
                            let c = [
                                self.rgba[si] as f32 * INV_255,
                                self.rgba[si + 1] as f32 * INV_255,
                                self.rgba[si + 2] as f32 * INV_255,
                            ];
                            let di = (row + x as usize) * 4;
                            let dst = [self.rgba[di], self.rgba[di + 1], self.rgba[di + 2], self.rgba[di + 3]];
                            let new = over(dst, c, f * p.strength * sa);
                            if new != dst {
                                out.push((di, new));
                            }
                        }
                    }
                }
                let changed = !out.is_empty();
                for (i, px) in out {
                    self.rgba[i..i + 4].copy_from_slice(&px);
                }
                changed
            }
            PaintBrush::Fill => unreachable!(),
        }
    }

    /// One dab on a mesh surface (mesh-local `center`/`normal`/`radius`).
    /// Texels of every nearby front-facing face are weighted by their 3D
    /// distance to `center`. Fill floods from the texel under the hit.
    /// Returns true when pixels changed.
    pub fn dab_mesh(&mut self, mesh: &Mesh, center: Vec3, normal: Vec3, radius: f32, p: &PaintParams, clone_off: Option<(i32, i32)>) -> bool {
        if !mesh.has_uvs() || radius <= 0.0 {
            return false;
        }
        if p.brush == PaintBrush::Fill {
            return match mesh.uv_at_point(center, normal, radius) {
                Some(uv) => {
                    let (x, y) = self.texel_of_uv(uv);
                    self.flood_fill(x, y, p.color, FILL_TOLERANCE)
                }
                None => false,
            };
        }
        let n = normal.normalize_or(Vec3::Z);
        let mut wts: HashMap<u32, f32> = HashMap::new();
        let (w, h) = (self.width as f32, self.height as f32);
        let r_sq = radius * radius;
        let hard_r = p.hardness.clamp(0.0, 0.99) * radius;
        let hard_r_sq = hard_r * hard_r;
        let inv_fade = 1.0 / (radius - hard_r);
        for (fi, f) in mesh.faces.iter().enumerate() {
            if f.len() < 3 {
                continue;
            }
            // Cheap rejection: face bounds against the brush sphere.
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for &v in f {
                let q = mesh.verts[v as usize];
                lo = lo.min(q);
                hi = hi.max(q);
            }
            if (center.clamp(lo, hi) - center).length_squared() > r_sq {
                continue;
            }
            if mesh.face_normal(f).dot(n) < 0.05 {
                continue;
            }
            for k in 1..f.len() - 1 {
                let ids = [0, k, k + 1];
                let pos = ids.map(|c| mesh.verts[f[c] as usize]);
                // Texel space: x right, y down.
                let t = ids.map(|c| {
                    let uv = mesh.uv_corner(fi, c);
                    Vec2::new(uv.x * w, (1.0 - uv.y) * h)
                });
                raster_tri(t, self.width, self.height, |x, y, bary| {
                    let q = pos[0] * bary[0] + pos[1] * bary[1] + pos[2] * bary[2];
                    let fo = falloff_d2(q.distance_squared(center), r_sq, hard_r, hard_r_sq, inv_fade);
                    if fo > 0.0 {
                        let e = wts.entry(y * self.width + x).or_insert(0.0);
                        *e = e.max(fo);
                    }
                });
            }
        }
        self.apply(&wts, p, clone_off)
    }

    /// Bucket fill: repaint the connected texels whose color is within
    /// `tol` (per channel, 0..255) of the start texel.
    pub fn flood_fill(&mut self, x: u32, y: u32, color: [f32; 4], tol: u8) -> bool {
        let (w, h) = (self.width as usize, self.height as usize);
        let start = self.pixel(x, y);
        let new = [to_u8(color[0]), to_u8(color[1]), to_u8(color[2]), to_u8(color[3])];
        let near = |p: [u8; 4]| (0..4).all(|c| p[c].abs_diff(start[c]) <= tol);
        let mut seen = vec![false; w * h];
        let mut stack = vec![(x as usize, y as usize)];
        seen[y as usize * w + x as usize] = true;
        let mut changed = false;
        while let Some((cx, cy)) = stack.pop() {
            let i = (cy * w + cx) * 4;
            if self.rgba[i..i + 4] != new {
                self.rgba[i..i + 4].copy_from_slice(&new);
                changed = true;
            }
            for (nx, ny) in [(cx.wrapping_sub(1), cy), (cx + 1, cy), (cx, cy.wrapping_sub(1)), (cx, cy + 1)] {
                if nx < w && ny < h && !seen[ny * w + nx] {
                    seen[ny * w + nx] = true;
                    let j = (ny * w + nx) * 4;
                    // Compare with the ORIGINAL color of the region: pixels
                    // already repainted are marked seen, so this is safe.
                    if near([self.rgba[j], self.rgba[j + 1], self.rgba[j + 2], self.rgba[j + 3]]) {
                        stack.push((nx, ny));
                    }
                }
            }
        }
        changed
    }
}

/// Default bucket-fill tolerance (per channel, out of 255).
pub const FILL_TOLERANCE: u8 = 24;

/// Visit the texels whose centers lie inside (or within ~1 texel of) the
/// triangle `t` (texel space), with barycentric weights clamped to the
/// triangle. The 1-texel margin makes strokes bleed past island borders so
/// bilinear filtering never shows a gap.
fn raster_tri(t: [Vec2; 3], width: u32, height: u32, mut visit: impl FnMut(u32, u32, [f32; 3])) {
    let area = (t[1] - t[0]).perp_dot(t[2] - t[0]);
    if area.abs() < 1e-9 {
        return;
    }
    let inv_area = 1.0 / area;
    let abs_area = area.abs();
    let lo = t[0].min(t[1]).min(t[2]) - Vec2::ONE;
    let hi = t[0].max(t[1]).max(t[2]) + Vec2::ONE;
    let (x0, x1) = (lo.x.floor().max(0.0) as i64, (hi.x.ceil() as i64).min(width as i64 - 1));
    let (y0, y1) = (lo.y.floor().max(0.0) as i64, (hi.y.ceil() as i64).min(height as i64 - 1));
    let lens = [(t[1] - t[0]).length(), (t[2] - t[1]).length(), (t[0] - t[2]).length()];
    let k0 = abs_area / lens[1].max(1e-9);
    let k1 = abs_area / lens[2].max(1e-9);
    let k2 = abs_area / lens[0].max(1e-9);
    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        for x in x0..=x1 {
            let p = Vec2::new(x as f32 + 0.5, py);
            let b0 = (t[1] - p).perp_dot(t[2] - p) * inv_area;
            let b1 = (t[2] - p).perp_dot(t[0] - p) * inv_area;
            let b2 = 1.0 - b0 - b1;
            // Signed distance (texels) to each edge: b_i * area / edge length.
            if b0 * k0 < -1.0 || b1 * k1 < -1.0 || b2 * k2 < -1.0 {
                continue;
            }
            let (c0, c1, c2) = (b0.max(0.0), b1.max(0.0), b2.max(0.0));
            let s = (c0 + c1 + c2).max(1e-9);
            let inv_s = 1.0 / s;
            visit(x as u32, y as u32, [c0 * inv_s, c1 * inv_s, c2 * inv_s]);
        }
    }
}

impl Mesh {
    /// UV under a mesh-local point near the surface: the closest front-facing
    /// face within `radius`, using barycentric interpolation.
    pub fn uv_at_point(&self, point: Vec3, normal: Vec3, radius: f32) -> Option<Vec2> {
        let n = normal.normalize_or(Vec3::Z);
        let mut best: Option<(f32, Vec2)> = None;
        for (fi, f) in self.faces.iter().enumerate() {
            if f.len() < 3 || self.face_normal(f).dot(n) < 0.05 {
                continue;
            }
            for k in 1..f.len() - 1 {
                let ids = [0, k, k + 1];
                let pos = ids.map(|c| self.verts[f[c] as usize]);
                let (b, d) = closest_bary(pos, point);
                if d <= radius && best.is_none_or(|(bd, _)| d < bd) {
                    let uv = ids.iter().enumerate().fold(Vec2::ZERO, |a, (j, &c)| a + self.uv_corner(fi, c) * b[j]);
                    best = Some((d, uv));
                }
            }
        }
        best.map(|b| b.1)
    }

    /// UV of a ray hit (face index from [`Mesh::raycast`]) at a mesh-local point.
    pub fn uv_on_face(&self, fi: usize, point: Vec3) -> Option<Vec2> {
        let f = self.faces.get(fi)?;
        if f.len() < 3 || !self.has_uvs() {
            return None;
        }
        let mut best: Option<(f32, Vec2)> = None;
        for k in 1..f.len() - 1 {
            let ids = [0, k, k + 1];
            let pos = ids.map(|c| self.verts[f[c] as usize]);
            let (b, d) = closest_bary(pos, point);
            if best.is_none_or(|(bd, _)| d < bd) {
                let uv = ids.iter().enumerate().fold(Vec2::ZERO, |a, (j, &c)| a + self.uv_corner(fi, c) * b[j]);
                best = Some((d, uv));
            }
        }
        best.map(|b| b.1)
    }

    // ------------------------------------------------------------ vertex colors

    /// Color of one vertex (missing data reads as opaque white).
    pub fn vcolor_at(&self, v: usize) -> [f32; 4] {
        self.vcolors.get(v).copied().unwrap_or([1.0; 4])
    }

    pub fn has_vcolors(&self) -> bool {
        !self.vcolors.is_empty() && self.vcolors.len() == self.verts.len()
    }

    /// Make the layer cover every vertex (keeps painted values, new ones white).
    pub fn ensure_vcolors(&mut self) {
        self.vcolors.resize(self.verts.len(), [1.0; 4]);
    }

    pub fn clear_vcolors(&mut self) {
        self.vcolors.clear();
    }

    /// Drop colors of removed verts (parallel to `compact`).
    pub(crate) fn compact_vcolors(&mut self, keep: &[bool]) {
        if self.vcolors.is_empty() {
            return;
        }
        if self.vcolors.len() != keep.len() {
            self.vcolors.clear(); // inconsistent: drop rather than misalign
            return;
        }
        let mut nc = Vec::new();
        for (on, c) in keep.iter().zip(self.vcolors.iter()) {
            if *on {
                nc.push(*c);
            }
        }
        self.vcolors = nc;
    }

    /// One dab of vertex paint, optionally mirrored on local X.
    /// `clone_off` is the local offset from the clone source to the target.
    pub fn paint_vertices(&mut self, center: Vec3, radius: f32, p: &PaintParams, mirror_x: bool, clone_off: Option<Vec3>) -> bool {
        let mut changed = self.paint_dab(center, radius, p, clone_off);
        if mirror_x {
            let mut m = center;
            m.x = -m.x;
            let off = clone_off.map(|o| Vec3::new(-o.x, o.y, o.z));
            changed |= self.paint_dab(m, radius, p, off);
        }
        changed
    }

    fn paint_dab(&mut self, center: Vec3, radius: f32, p: &PaintParams, clone_off: Option<Vec3>) -> bool {
        if radius <= 0.0 || self.verts.is_empty() {
            return false;
        }
        if p.brush == PaintBrush::Fill {
            return match self.nearest_vertex(center, radius) {
                Some(v) => self.fill_vertices(v, p.color, FILL_TOLERANCE as f32 / 255.0),
                None => false,
            };
        }
        if p.strength <= 0.0 {
            return false;
        }
        let r_sq = radius * radius;
        let hard_r = p.hardness.clamp(0.0, 0.99) * radius;
        let hard_r_sq = hard_r * hard_r;
        let inv_fade = 1.0 / (radius - hard_r);
        let mix = |a: [f32; 4], b: [f32; 4], t: f32| -> [f32; 4] {
            let t = t.clamp(0.0, 1.0);
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3] + (b[3] - a[3]) * t]
        };

        // In-place fast path for Draw and Erase: avoids allocating `hits` and cloning `vcolors`.
        match p.brush {
            PaintBrush::Draw => {
                let target = [p.color[0], p.color[1], p.color[2], 1.0];
                let k = p.strength * p.color[3];
                let mut ensured = self.vcolors.len() == self.verts.len();
                let mut changed = false;
                for i in 0..self.verts.len() {
                    let f = falloff_d2(self.verts[i].distance_squared(center), r_sq, hard_r, hard_r_sq, inv_fade);
                    if f > 0.0 {
                        if !ensured {
                            self.ensure_vcolors();
                            ensured = true;
                        }
                        let old = self.vcolors[i];
                        let nv = mix(old, target, f * k);
                        if nv != old {
                            self.vcolors[i] = nv;
                            changed = true;
                        }
                    }
                }
                return changed;
            }
            PaintBrush::Erase => {
                let mut ensured = self.vcolors.len() == self.verts.len();
                let mut changed = false;
                for i in 0..self.verts.len() {
                    let f = falloff_d2(self.verts[i].distance_squared(center), r_sq, hard_r, hard_r_sq, inv_fade);
                    if f > 0.0 {
                        if !ensured {
                            self.ensure_vcolors();
                            ensured = true;
                        }
                        let old = self.vcolors[i];
                        let nv = mix(old, [1.0; 4], f * p.strength);
                        if nv != old {
                            self.vcolors[i] = nv;
                            changed = true;
                        }
                    }
                }
                return changed;
            }
            _ => {}
        }

        let mut hits: Vec<(usize, f32)> = Vec::new();
        for (i, v) in self.verts.iter().enumerate() {
            let f = falloff_d2(v.distance_squared(center), r_sq, hard_r, hard_r_sq, inv_fade);
            if f > 0.0 {
                hits.push((i, f * p.strength));
            }
        }
        if hits.is_empty() {
            return false;
        }
        self.ensure_vcolors();
        match p.brush {
            PaintBrush::Blur => {
                // Build adjacency only for vertices hit by the brush (avoids full-mesh `edges()` HashSet).
                let mut slot = vec![u32::MAX; self.verts.len()];
                for (k, &(v, _)) in hits.iter().enumerate() {
                    slot[v] = k as u32;
                }
                let mut nb: Vec<Vec<u32>> = vec![Vec::new(); hits.len()];
                for f in &self.faces {
                    let fl = f.len();
                    for k in 0..fl {
                        let a = f[k];
                        let b = f[(k + 1) % fl];
                        let sa = slot[a as usize];
                        if sa != u32::MAX {
                            let list = &mut nb[sa as usize];
                            if !list.contains(&b) {
                                list.push(b);
                            }
                        }
                        let sb = slot[b as usize];
                        if sb != u32::MAX {
                            let list = &mut nb[sb as usize];
                            if !list.contains(&a) {
                                list.push(a);
                            }
                        }
                    }
                }
                let mut updates: Vec<(usize, [f32; 4])> = Vec::with_capacity(hits.len());
                for (k, &(i, w)) in hits.iter().enumerate() {
                    if nb[k].is_empty() {
                        continue;
                    }
                    let old = self.vcolors[i];
                    let inv_cnt = 1.0 / (nb[k].len() + 1) as f32;
                    let mut sum = old;
                    for &j in &nb[k] {
                        let c = self.vcolors[j as usize];
                        sum[0] += c[0];
                        sum[1] += c[1];
                        sum[2] += c[2];
                        sum[3] += c[3];
                    }
                    let avg = [sum[0] * inv_cnt, sum[1] * inv_cnt, sum[2] * inv_cnt, sum[3] * inv_cnt];
                    let nv = mix(old, avg, w);
                    if nv != old {
                        updates.push((i, nv));
                    }
                }
                let changed = !updates.is_empty();
                for (i, nv) in updates {
                    self.vcolors[i] = nv;
                }
                changed
            }
            PaintBrush::Clone => {
                let Some(off) = clone_off else { return false };
                // Source vertices around (center - off), nearest one per hit.
                let src_c = center - off;
                let src_r_sq = (radius * 1.5) * (radius * 1.5);
                let srcs: Vec<usize> = self
                    .verts
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| v.distance_squared(src_c) <= src_r_sq)
                    .map(|(i, _)| i)
                    .collect();
                if srcs.is_empty() {
                    return false;
                }
                let mut updates: Vec<(usize, [f32; 4])> = Vec::with_capacity(hits.len());
                for (i, w) in hits {
                    let want = self.verts[i] - off;
                    let j = *srcs
                        .iter()
                        .min_by(|&&a, &&b| {
                            self.verts[a]
                                .distance_squared(want)
                                .total_cmp(&self.verts[b].distance_squared(want))
                        })
                        .unwrap();
                    let old = self.vcolors[i];
                    let nv = mix(old, self.vcolors[j], w);
                    if nv != old {
                        updates.push((i, nv));
                    }
                }
                let changed = !updates.is_empty();
                for (i, nv) in updates {
                    self.vcolors[i] = nv;
                }
                changed
            }
            PaintBrush::Draw | PaintBrush::Erase | PaintBrush::Fill => unreachable!(),
        }
    }

    fn nearest_vertex(&self, point: Vec3, max_dist: f32) -> Option<usize> {
        let max_d2 = max_dist * max_dist;
        self.verts
            .iter()
            .enumerate()
            .map(|(i, v)| (i, v.distance_squared(point)))
            .filter(|(_, d2)| *d2 <= max_d2)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// Bucket fill over the mesh: repaint the connected vertices whose color
    /// is within `tol` (per channel, 0..1) of the start vertex.
    pub fn fill_vertices(&mut self, start: usize, color: [f32; 4], tol: f32) -> bool {
        if start >= self.verts.len() {
            return false;
        }
        self.ensure_vcolors();
        let mut nb: Vec<Vec<u32>> = vec![Vec::new(); self.verts.len()];
        for [a, b] in self.edges() {
            nb[a as usize].push(b);
            nb[b as usize].push(a);
        }
        let base = self.vcolors[start];
        let new = [color[0], color[1], color[2], 1.0];
        let near = |c: [f32; 4]| (0..4).all(|i| (c[i] - base[i]).abs() <= tol);
        let mut seen = vec![false; self.verts.len()];
        seen[start] = true;
        let mut stack = vec![start];
        let mut changed = false;
        let mut out = self.vcolors.clone();
        while let Some(v) = stack.pop() {
            if out[v] != new {
                out[v] = new;
                changed = true;
            }
            for &n in &nb[v] {
                let n = n as usize;
                if !seen[n] {
                    seen[n] = true;
                    if near(self.vcolors[n]) {
                        stack.push(n);
                    }
                }
            }
        }
        self.vcolors = out;
        changed
    }

    /// Paint every vertex with one color (Blender's "set vertex colors").
    pub fn fill_all_vertices(&mut self, color: [f32; 4]) {
        self.vcolors = vec![[color[0], color[1], color[2], 1.0]; self.verts.len()];
    }
}

/// Barycentric coordinates of the point on triangle `p` closest to `q`,
/// and the distance to it.
fn closest_bary(p: [Vec3; 3], q: Vec3) -> ([f32; 3], f32) {
    let (e1, e2) = (p[1] - p[0], p[2] - p[0]);
    let w = q - p[0];
    let (d11, d12, d22) = (e1.dot(e1), e1.dot(e2), e2.dot(e2));
    let det = d11 * d22 - d12 * d12;
    if det.abs() < 1e-12 {
        return ([1.0, 0.0, 0.0], q.distance(p[0]));
    }
    let (d1, d2) = (w.dot(e1), w.dot(e2));
    let v = (d22 * d1 - d12 * d2) / det;
    let u = (d11 * d2 - d12 * d1) / det;
    let (mut b1, mut b2) = (v, u);
    let mut b0 = 1.0 - b1 - b2;
    if b0 < 0.0 || b1 < 0.0 || b2 < 0.0 {
        // Outside: clamp to the triangle edges.
        let mut best = ([1.0, 0.0, 0.0], f32::MAX);
        for (i, j) in [(0, 1), (1, 2), (2, 0)] {
            let e = p[j] - p[i];
            let t = ((q - p[i]).dot(e) / e.dot(e).max(1e-12)).clamp(0.0, 1.0);
            let pt = p[i] + e * t;
            let d = q.distance(pt);
            if d < best.1 {
                let mut b = [0.0; 3];
                b[i] = 1.0 - t;
                b[j] = t;
                best = (b, d);
            }
        }
        return best;
    }
    b0 = b0.max(0.0);
    b1 = b1.max(0.0);
    b2 = b2.max(0.0);
    let pt = p[0] * b0 + p[1] * b1 + p[2] * b2;
    ([b0, b1, b2], q.distance(pt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    fn draw(color: [f32; 4]) -> PaintParams {
        PaintParams { brush: PaintBrush::Draw, color, strength: 1.0, hardness: 1.0 }
    }

    fn unwrapped_grid() -> Mesh {
        let mut m = primitives::grid(4, 2.0);
        m.unwrap_planar(None, 2);
        assert!(m.has_uvs());
        m
    }

    #[test]
    fn falloff_shape() {
        assert_eq!(falloff(0.0, 1.0, 0.5), 1.0);
        assert_eq!(falloff(0.4, 1.0, 0.5), 1.0);
        assert_eq!(falloff(1.0, 1.0, 0.5), 0.0);
        let mid = falloff(0.75, 1.0, 0.5);
        assert!(mid > 0.0 && mid < 1.0);
        assert_eq!(falloff(0.5, 0.0, 0.5), 0.0);
    }

    #[test]
    fn uv_dab_paints_a_disc() {
        let mut c = Canvas::new(64, 64, [1.0, 1.0, 1.0, 1.0]);
        assert!(c.dab_uv(Vec2::new(0.5, 0.5), 0.1, &draw([1.0, 0.0, 0.0, 1.0]), None));
        assert_eq!(c.pixel(32, 32), [255, 0, 0, 255]);
        assert_eq!(c.pixel(2, 2), [255, 255, 255, 255]);
    }

    #[test]
    fn erase_makes_transparent() {
        let mut c = Canvas::new(32, 32, [0.2, 0.4, 0.6, 1.0]);
        let e = PaintParams { brush: PaintBrush::Erase, ..draw([0.0; 4]) };
        c.dab_uv(Vec2::new(0.5, 0.5), 0.2, &e, None);
        assert_eq!(c.pixel(16, 16)[3], 0);
        assert_eq!(c.pixel(0, 0)[3], 255);
    }

    #[test]
    fn blur_softens_an_edge() {
        let mut c = Canvas::new(32, 32, [0.0, 0.0, 0.0, 1.0]);
        for y in 0..32 {
            for x in 16..32 {
                let i = c.idx(x, y);
                c.rgba[i..i + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
        let before = c.pixel(15, 16)[0];
        let b = PaintParams { brush: PaintBrush::Blur, ..draw([0.0; 4]) };
        c.dab_uv(Vec2::new(0.5, 0.5), 0.2, &b, None);
        assert!(c.pixel(15, 16)[0] > before, "dark side must get lighter");
        assert!(c.pixel(16, 16)[0] < 255, "light side must get darker");
    }

    #[test]
    fn clone_copies_from_the_offset() {
        let mut c = Canvas::new(32, 32, [1.0, 1.0, 1.0, 1.0]);
        c.dab_uv(Vec2::new(0.25, 0.75), 0.05, &draw([0.0, 0.0, 1.0, 1.0]), None);
        let src = c.texel_of_uv(Vec2::new(0.25, 0.75));
        assert_eq!(c.pixel(src.0, src.1), [0, 0, 255, 255]);
        let dst = c.texel_of_uv(Vec2::new(0.75, 0.25));
        let off = (dst.0 as i32 - src.0 as i32, dst.1 as i32 - src.1 as i32);
        let cl = PaintParams { brush: PaintBrush::Clone, ..draw([0.0; 4]) };
        c.dab_uv(Vec2::new(0.75, 0.25), 0.05, &cl, Some(off));
        assert_eq!(c.pixel(dst.0, dst.1), [0, 0, 255, 255]);
        assert!(!c.dab_uv(Vec2::new(0.1, 0.1), 0.05, &cl, None), "no source, no change");
    }

    #[test]
    fn flood_fill_stops_at_borders() {
        let mut c = Canvas::new(32, 32, [1.0, 1.0, 1.0, 1.0]);
        for y in 0..32 {
            let i = c.idx(16, y);
            c.rgba[i..i + 3].copy_from_slice(&[0, 0, 0]);
        }
        assert!(c.flood_fill(2, 2, [1.0, 0.0, 0.0, 1.0], FILL_TOLERANCE));
        assert_eq!(c.pixel(2, 30), [255, 0, 0, 255]);
        assert_eq!(c.pixel(16, 5), [0, 0, 0, 255], "wall untouched");
        assert_eq!(c.pixel(30, 5), [255, 255, 255, 255], "other side untouched");
    }

    #[test]
    fn mesh_dab_paints_through_the_uvs() {
        let m = unwrapped_grid();
        let mut c = Canvas::new(128, 128, [1.0, 1.0, 1.0, 1.0]);
        // Grid spans -1..1 in XY, planar UV maps it onto 0..1: center = middle.
        assert!(c.dab_mesh(&m, Vec3::ZERO, Vec3::Z, 0.3, &draw([0.0, 1.0, 0.0, 1.0]), None));
        assert_eq!(c.pixel(64, 64), [0, 255, 0, 255]);
        assert_eq!(c.pixel(4, 4), [255, 255, 255, 255]);
        // A back-facing hit paints nothing.
        let mut d = Canvas::new(64, 64, [1.0, 1.0, 1.0, 1.0]);
        assert!(!d.dab_mesh(&m, Vec3::ZERO, -Vec3::Z, 0.3, &draw([0.0, 1.0, 0.0, 1.0]), None));
        // Without UVs there is nothing to paint.
        let mut bare = primitives::grid(4, 2.0);
        bare.clear_uvs();
        assert!(!d.dab_mesh(&bare, Vec3::ZERO, Vec3::Z, 0.3, &draw([0.0, 1.0, 0.0, 1.0]), None));
    }

    #[test]
    fn mesh_dab_bleeds_past_island_edges() {
        let m = unwrapped_grid();
        let mut c = Canvas::new(64, 64, [1.0, 1.0, 1.0, 1.0]);
        // Corner of the grid: the stroke must reach the texels on the border.
        c.dab_mesh(&m, Vec3::new(-1.0, -1.0, 0.0), Vec3::Z, 0.5, &draw([0.0, 0.0, 0.0, 1.0]), None);
        assert_eq!(c.pixel(0, 63), [0, 0, 0, 255]);
    }

    #[test]
    fn uv_lookup_matches_the_surface() {
        let m = unwrapped_grid();
        let uv = m.uv_at_point(Vec3::new(0.5, -0.5, 0.0), Vec3::Z, 0.1).unwrap();
        assert!((uv - Vec2::new(0.75, 0.25)).length() < 0.02, "got {uv:?}");
        let (_, fi) = m.raycast(Vec3::new(0.5, -0.5, 3.0), -Vec3::Z).unwrap();
        let uv2 = m.uv_on_face(fi, Vec3::new(0.5, -0.5, 0.0)).unwrap();
        assert!((uv2 - uv).length() < 1e-3);
    }

    #[test]
    fn vertex_paint_draw_erase_and_mirror() {
        let mut m = primitives::grid(8, 4.0);
        let p = draw([1.0, 0.0, 0.0, 1.0]);
        assert!(m.paint_vertices(Vec3::new(1.0, 0.0, 0.0), 0.6, &p, true, None));
        assert!(m.has_vcolors());
        let red = |m: &Mesh, side: f32| m.verts.iter().enumerate().filter(|(i, v)| v.x * side > 0.5 && m.vcolors[*i][1] < 0.5).count();
        assert!(red(&m, 1.0) > 0 && red(&m, -1.0) > 0, "mirror must paint both sides");
        let e = PaintParams { brush: PaintBrush::Erase, ..p };
        m.paint_vertices(Vec3::new(1.0, 0.0, 0.0), 0.6, &e, false, None);
        assert_eq!(red(&m, 1.0), 0, "erase returns to white");
        assert!(red(&m, -1.0) > 0, "the other side stays");
    }

    #[test]
    fn vertex_blur_and_fill() {
        let mut m = primitives::grid(4, 2.0);
        m.paint_vertices(Vec3::ZERO, 0.2, &draw([0.0, 0.0, 0.0, 1.0]), false, None);
        let c = m.verts.iter().position(|v| v.length() < 1e-4).unwrap();
        assert_eq!(m.vcolors[c], [0.0, 0.0, 0.0, 1.0]);
        let b = PaintParams { brush: PaintBrush::Blur, strength: 1.0, hardness: 1.0, ..draw([0.0; 4]) };
        m.paint_vertices(Vec3::ZERO, 0.2, &b, false, None);
        assert!(m.vcolors[c][0] > 0.3, "blur must mix the neighbours in");
        let f = PaintParams { brush: PaintBrush::Fill, ..draw([0.0, 0.0, 1.0, 1.0]) };
        assert!(m.paint_vertices(Vec3::new(-1.0, -1.0, 0.0), 0.3, &f, false, None));
        assert_eq!(m.vcolors[0], [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn vertex_clone_copies_color() {
        let mut m = primitives::grid(8, 4.0);
        m.paint_vertices(Vec3::new(-1.0, 0.0, 0.0), 0.3, &draw([0.0, 1.0, 0.0, 1.0]), false, None);
        let cl = PaintParams { brush: PaintBrush::Clone, ..draw([0.0; 4]) };
        let off = Vec3::new(2.0, 0.0, 0.0); // target - source
        assert!(m.paint_vertices(Vec3::new(1.0, 0.0, 0.0), 0.3, &cl, false, Some(off)));
        let i = m.verts.iter().position(|v| (v.x - 1.0).abs() < 1e-4 && v.y.abs() < 1e-4).unwrap();
        assert!(m.vcolors[i][0] < 0.2 && m.vcolors[i][1] > 0.8);
        assert!(!m.paint_vertices(Vec3::new(1.0, 0.0, 0.0), 0.3, &cl, false, None), "no source, no change");
    }

    #[test]
    fn vertex_colors_follow_the_mesh() {
        let mut m = primitives::Primitive::Cube.build();
        m.fill_all_vertices([0.5, 0.25, 0.1, 1.0]);
        assert!(m.has_vcolors());
        let s = m.subdivide(false);
        assert_eq!(s.vcolors.len(), s.verts.len());
        m.verts.push(Vec3::ONE);
        m.fix_layers();
        assert!(m.vcolors.is_empty(), "a ragged layer is dropped");
        assert_eq!(m.vcolor_at(0), [1.0; 4]);
    }

    #[test]
    fn old_files_have_no_vertex_colors() {
        let s = crate::scene::Scene::startup().to_json();
        assert!(!s.contains("vcolors"), "empty layer must not be saved");
        let back = crate::scene::Scene::from_json(&s).unwrap();
        assert!(back.objects[0].mesh().unwrap().vcolors.is_empty());
    }
}

