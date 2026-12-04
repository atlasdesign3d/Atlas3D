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

use crate::mesh::{Mesh, MeshBvh};
use glam::{Vec2, Vec3};

/// Reusable scratch buffers for high-frequency texture and vertex paint dabs
/// (eliminates per-dab `HashMap` and `Vec` heap allocations).
#[derive(Default, Debug)]
pub struct PaintScratch {
    faces: Vec<usize>,
    touched: Vec<(u32, f32)>,
    out: Vec<(usize, [u8; 4])>,
    verts: Vec<usize>,
    src_faces: Vec<usize>,
    src_verts: Vec<usize>,
}

/// Union of two inclusive pixel dirty rectangles `[min_x, min_y, max_x, max_y]`.
#[inline]
pub fn merge_dirty_rect(a: Option<[u32; 4]>, b: Option<[u32; 4]>) -> Option<[u32; 4]> {
    match (a, b) {
        (Some(a), Some(b)) => Some([a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

#[inline]
fn expand_dirty(bounds: &mut Option<[u32; 4]>, x: u32, y: u32) {
    match bounds {
        Some(b) => {
            if x < b[0] {
                b[0] = x;
            }
            if y < b[1] {
                b[1] = y;
            }
            if x > b[2] {
                b[2] = x;
            }
            if y > b[3] {
                b[3] = y;
            }
        }
        None => *bounds = Some([x, y, x, y]),
    }
}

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

    /// Apply deduplicated `(texel_index, weight)` pairs with the brush.
    /// Returns the inclusive dirty pixel bounds `[min_x, min_y, max_x, max_y]`
    /// of modified texels, or `None` when nothing changed.
    fn apply_sorted(
        &mut self,
        touched: &[(u32, f32)],
        out: &mut Vec<(usize, [u8; 4])>,
        p: &PaintParams,
        clone_off: Option<(i32, i32)>,
    ) -> Option<[u32; 4]> {
        if touched.is_empty() {
            return None;
        }
        let width = self.width;
        let (w, h) = (self.width as i32, self.height as i32);
        let mut dirty: Option<[u32; 4]> = None;

        // Direct in-place fast path for Draw and Erase (zero staging buffer).
        match p.brush {
            PaintBrush::Draw | PaintBrush::Fill => {
                let src = [p.color[0], p.color[1], p.color[2]];
                let k = p.strength * p.color[3];
                for &(idx, wt) in touched {
                    let x = idx % width;
                    let y = idx / width;
                    let i = (idx as usize) * 4;
                    let dst = [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]];
                    let new = over(dst, src, wt * k);
                    if new != dst {
                        self.rgba[i..i + 4].copy_from_slice(&new);
                        expand_dirty(&mut dirty, x, y);
                    }
                }
                return dirty;
            }
            PaintBrush::Erase => {
                for &(idx, wt) in touched {
                    let x = idx % width;
                    let y = idx / width;
                    let i = (idx as usize) * 4;
                    let k = 1.0 - (wt * p.strength).clamp(0.0, 1.0);
                    let na = to_u8(self.rgba[i + 3] as f32 * INV_255 * k);
                    if na != self.rgba[i + 3] {
                        self.rgba[i + 3] = na;
                        expand_dirty(&mut dirty, x, y);
                    }
                }
                return dirty;
            }
            _ => {}
        }

        out.clear();
        for &(idx, wt) in touched {
            let (x, y) = ((idx % width) as i32, (idx / width) as i32);
            let a = wt * p.strength;
            let dst = self.pixel(x as u32, y as u32);
            let new = match p.brush {
                PaintBrush::Blur => {
                    // 5x5 box average (alpha-weighted) of the pre-stroke pixels.
                    let (mut acc, mut aw) = ([0.0f32; 3], 0.0f32);
                    let mut asum = 0.0;
                    let mut n = 0.0;
                    for dy in -2..=2 {
                        for dx in -2..=2 {
                            let q = self.pixel((x + dx).clamp(0, w - 1) as u32, (y + dy).clamp(0, h - 1) as u32);
                            let qa = q[3] as f32 * INV_255;
                            for c in 0..3 {
                                acc[c] += q[c] as f32 * INV_255 * qa;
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
                        let mix = over(dst, avg, a);
                        let da = dst[3] as f32 * INV_255;
                        [mix[0], mix[1], mix[2], to_u8(da + (aa - da) * a.clamp(0.0, 1.0))]
                    }
                }
                PaintBrush::Clone => match clone_off {
                    Some((dx, dy)) => {
                        let s = self.pixel((x - dx).clamp(0, w - 1) as u32, (y - dy).clamp(0, h - 1) as u32);
                        let sa = s[3] as f32 * INV_255;
                        let c = [s[0] as f32 * INV_255, s[1] as f32 * INV_255, s[2] as f32 * INV_255];
                        over(dst, c, a * sa)
                    }
                    None => dst,
                },
                PaintBrush::Draw | PaintBrush::Fill | PaintBrush::Erase => unreachable!(),
            };
            if new != dst {
                out.push((idx as usize, new));
            }
        }
        for &(idx, px) in out.iter() {
            let i = idx * 4;
            self.rgba[i..i + 4].copy_from_slice(&px);
            let u = idx as u32;
            expand_dirty(&mut dirty, u % width, u / width);
        }
        dirty
    }

    /// One round dab straight on the image (UV editor). `radius_uv` is a
    /// fraction of the image width. Fill ignores the radius.
    pub fn dab_uv(&mut self, uv: Vec2, radius_uv: f32, p: &PaintParams, clone_off: Option<(i32, i32)>) -> bool {
        self.dab_uv_rect(uv, radius_uv, p, clone_off).is_some()
    }

    /// Same as [`Self::dab_uv`], returning the exact inclusive dirty pixel
    /// rectangle `[min_x, min_y, max_x, max_y]` touched by this dab.
    pub fn dab_uv_rect(&mut self, uv: Vec2, radius_uv: f32, p: &PaintParams, clone_off: Option<(i32, i32)>) -> Option<[u32; 4]> {
        if p.brush == PaintBrush::Fill {
            let (x, y) = self.texel_of_uv(uv);
            return self.flood_fill_rect(x, y, p.color, FILL_TOLERANCE);
        }
        let r = radius_uv * self.width as f32;
        if r <= 0.0 || p.strength <= 0.0 {
            return None;
        }
        let cx = uv.x * self.width as f32;
        let cy = (1.0 - uv.y) * self.height as f32;
        let w = self.width as i32;
        let h = self.height as i32;
        let (x0, x1) = (((cx - r).floor() as i32).max(0), ((cx + r).ceil() as i32).min(w - 1));
        let (y0, y1) = (((cy - r).floor() as i32).max(0), ((cy + r).ceil() as i32).min(h - 1));
        if x0 > x1 || y0 > y1 {
            return None;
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
                let mut dirty = None;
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
                                expand_dirty(&mut dirty, x as u32, y as u32);
                            }
                        }
                    }
                }
                dirty
            }
            PaintBrush::Erase => {
                let mut dirty = None;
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
                                expand_dirty(&mut dirty, x as u32, y as u32);
                            }
                        }
                    }
                }
                dirty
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
                let mut dirty = None;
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
                                expand_dirty(&mut dirty, x as u32, y as u32);
                            }
                        }
                    }
                }
                dirty
            }
            PaintBrush::Clone => {
                let (dx_off, dy_off) = clone_off?;
                let mut out: Vec<(u32, u32, usize, [u8; 4])> = Vec::new();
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
                                out.push((x as u32, y as u32, di, new));
                            }
                        }
                    }
                }
                let mut dirty = None;
                for (x, y, i, px) in out {
                    self.rgba[i..i + 4].copy_from_slice(&px);
                    expand_dirty(&mut dirty, x, y);
                }
                dirty
            }
            PaintBrush::Fill => unreachable!(),
        }
    }

    /// One dab on a mesh surface (mesh-local `center`/`normal`/`radius`).
    /// Texels of every nearby front-facing face are weighted by their 3D
    /// distance to `center`. Fill floods from the texel under the hit.
    /// Returns true when pixels changed.
    pub fn dab_mesh(&mut self, mesh: &Mesh, center: Vec3, normal: Vec3, radius: f32, p: &PaintParams, clone_off: Option<(i32, i32)>) -> bool {
        let mut scratch = PaintScratch::default();
        self.dab_mesh_bvh(mesh, None, &mut scratch, center, normal, radius, p, clone_off).is_some()
    }

    /// BVH-accelerated, zero-per-dab-allocation mesh surface dab.
    /// Returns the exact inclusive dirty pixel bounds `[min_x, min_y, max_x, max_y]`
    /// of modified texels, or `None` when nothing changed.
    #[allow(clippy::too_many_arguments)]
    pub fn dab_mesh_bvh(
        &mut self,
        mesh: &Mesh,
        bvh: Option<&MeshBvh>,
        scratch: &mut PaintScratch,
        center: Vec3,
        normal: Vec3,
        radius: f32,
        p: &PaintParams,
        clone_off: Option<(i32, i32)>,
    ) -> Option<[u32; 4]> {
        if !mesh.has_uvs() || radius <= 0.0 {
            return None;
        }
        if p.brush == PaintBrush::Fill {
            return match mesh.uv_at_point_bvh(bvh, &mut scratch.faces, center, normal, radius) {
                Some(uv) => {
                    let (x, y) = self.texel_of_uv(uv);
                    self.flood_fill_rect(x, y, p.color, FILL_TOLERANCE)
                }
                None => None,
            };
        }
        let n = normal.normalize_or(Vec3::Z);
        let (w, h) = (self.width as f32, self.height as f32);
        let r_sq = radius * radius;
        let hard_r = p.hardness.clamp(0.0, 0.99) * radius;
        let hard_r_sq = hard_r * hard_r;
        let inv_fade = 1.0 / (radius - hard_r);

        scratch.faces.clear();
        if let Some(tree) = bvh.filter(|t| !t.is_empty()) {
            tree.query_sphere_faces(center, radius, &mut scratch.faces);
        } else {
            for (fi, f) in mesh.faces.iter().enumerate() {
                if f.len() < 3 {
                    continue;
                }
                let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                for &v in f {
                    let q = mesh.verts[v as usize];
                    lo = lo.min(q);
                    hi = hi.max(q);
                }
                if (center.clamp(lo, hi) - center).length_squared() <= r_sq {
                    scratch.faces.push(fi);
                }
            }
        }

        scratch.touched.clear();
        let canvas_w = self.width;
        let canvas_h = self.height;
        for &fi in &scratch.faces {
            let Some(f) = mesh.faces.get(fi) else {
                continue;
            };
            if f.len() < 3 || mesh.face_normal(f).dot(n) < 0.05 {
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
                raster_tri(t, canvas_w, canvas_h, |x, y, bary| {
                    let q = pos[0] * bary[0] + pos[1] * bary[1] + pos[2] * bary[2];
                    let fo = falloff_d2(q.distance_squared(center), r_sq, hard_r, hard_r_sq, inv_fade);
                    if fo > 0.0 {
                        scratch.touched.push((y * canvas_w + x, fo));
                    }
                });
            }
        }

        if scratch.touched.is_empty() {
            return None;
        }
        // Coalesce duplicate texels across shared triangle edges, keeping max falloff.
        scratch.touched.sort_unstable_by_key(|&(idx, _)| idx);
        let mut write = 0usize;
        for read in 1..scratch.touched.len() {
            let (idx, fo) = scratch.touched[read];
            if idx == scratch.touched[write].0 {
                if fo > scratch.touched[write].1 {
                    scratch.touched[write].1 = fo;
                }
            } else {
                write += 1;
                scratch.touched[write] = (idx, fo);
            }
        }
        scratch.touched.truncate(write + 1);
        self.apply_sorted(&scratch.touched, &mut scratch.out, p, clone_off)
    }

    /// Bucket fill: repaint the connected texels whose color is within
    /// `tol` (per channel, 0..255) of the start texel.
    pub fn flood_fill(&mut self, x: u32, y: u32, color: [f32; 4], tol: u8) -> bool {
        self.flood_fill_rect(x, y, color, tol).is_some()
    }

    /// Same as [`Self::flood_fill`], returning inclusive dirty pixel bounds.
    pub fn flood_fill_rect(&mut self, x: u32, y: u32, color: [f32; 4], tol: u8) -> Option<[u32; 4]> {
        let (w, h) = (self.width as usize, self.height as usize);
        let start = self.pixel(x, y);
        let new = [to_u8(color[0]), to_u8(color[1]), to_u8(color[2]), to_u8(color[3])];
        let near = |p: [u8; 4]| (0..4).all(|c| p[c].abs_diff(start[c]) <= tol);
        let mut seen = vec![false; w * h];
        let mut stack = vec![(x as usize, y as usize)];
        seen[y as usize * w + x as usize] = true;
        let mut dirty = None;
        while let Some((cx, cy)) = stack.pop() {
            let i = (cy * w + cx) * 4;
            if self.rgba[i..i + 4] != new {
                self.rgba[i..i + 4].copy_from_slice(&new);
                expand_dirty(&mut dirty, cx as u32, cy as u32);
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
        dirty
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
        let mut scratch = Vec::new();
        self.uv_at_point_bvh(None, &mut scratch, point, normal, radius)
    }

    fn uv_at_point_bvh(&self, bvh: Option<&MeshBvh>, faces_buf: &mut Vec<usize>, point: Vec3, normal: Vec3, radius: f32) -> Option<Vec2> {
        let n = normal.normalize_or(Vec3::Z);
        let mut best: Option<(f32, Vec2)> = None;
        let mut check_face = |fi: usize| {
            let Some(f) = self.faces.get(fi) else {
                return;
            };
            if f.len() < 3 || self.face_normal(f).dot(n) < 0.05 {
                return;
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
        };
        if let Some(tree) = bvh.filter(|t| !t.is_empty()) {
            tree.query_sphere_faces(point, radius, faces_buf);
            for &fi in faces_buf.iter() {
                check_face(fi);
            }
        } else {
            for fi in 0..self.faces.len() {
                check_face(fi);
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
        let mut scratch = PaintScratch::default();
        self.paint_vertices_bvh(None, &mut scratch, center, radius, p, mirror_x, clone_off)
    }

    /// BVH-accelerated vertex paint dab, optionally mirrored on local X.
    /// Uses `bvh.query_sphere_faces` to cull vertices and incident faces
    /// locally instead of scanning every vertex on every dab.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_vertices_bvh(
        &mut self,
        bvh: Option<&MeshBvh>,
        scratch: &mut PaintScratch,
        center: Vec3,
        radius: f32,
        p: &PaintParams,
        mirror_x: bool,
        clone_off: Option<Vec3>,
    ) -> bool {
        let mut changed = self.paint_dab_bvh(bvh, scratch, center, radius, p, clone_off);
        if mirror_x {
            let mut m = center;
            m.x = -m.x;
            let off = clone_off.map(|o| Vec3::new(-o.x, o.y, o.z));
            changed |= self.paint_dab_bvh(bvh, scratch, m, radius, p, off);
        }
        changed
    }

    fn collect_sphere_verts(&self, bvh: Option<&MeshBvh>, faces_buf: &mut Vec<usize>, verts_buf: &mut Vec<usize>, center: Vec3, radius: f32) -> bool {
        let Some(tree) = bvh.filter(|t| !t.is_empty()) else {
            return false;
        };
        tree.query_sphere_faces(center, radius, faces_buf);
        verts_buf.clear();
        for &fi in faces_buf.iter() {
            if let Some(f) = self.faces.get(fi) {
                for &vi in f {
                    verts_buf.push(vi as usize);
                }
            }
        }
        verts_buf.sort_unstable();
        verts_buf.dedup();
        true
    }

    fn paint_dab_bvh(
        &mut self,
        bvh: Option<&MeshBvh>,
        scratch: &mut PaintScratch,
        center: Vec3,
        radius: f32,
        p: &PaintParams,
        clone_off: Option<Vec3>,
    ) -> bool {
        if radius <= 0.0 || self.verts.is_empty() {
            return false;
        }
        let use_bvh = self.collect_sphere_verts(bvh, &mut scratch.faces, &mut scratch.verts, center, radius);
        if p.brush == PaintBrush::Fill {
            let nearest = if use_bvh {
                let max_d2 = radius * radius;
                scratch
                    .verts
                    .iter()
                    .copied()
                    .filter_map(|i| {
                        let d2 = self.verts[i].distance_squared(center);
                        (d2 <= max_d2).then_some((i, d2))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i)
            } else {
                self.nearest_vertex(center, radius)
            };
            return match nearest {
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
                if use_bvh {
                    for &i in &scratch.verts {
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
                } else {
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
                }
                return changed;
            }
            PaintBrush::Erase => {
                let mut ensured = self.vcolors.len() == self.verts.len();
                let mut changed = false;
                if use_bvh {
                    for &i in &scratch.verts {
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
                } else {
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
                }
                return changed;
            }
            _ => {}
        }

        let mut hits: Vec<(usize, f32)> = Vec::new();
        if use_bvh {
            for &i in &scratch.verts {
                let f = falloff_d2(self.verts[i].distance_squared(center), r_sq, hard_r, hard_r_sq, inv_fade);
                if f > 0.0 {
                    hits.push((i, f * p.strength));
                }
            }
        } else {
            for (i, v) in self.verts.iter().enumerate() {
                let f = falloff_d2(v.distance_squared(center), r_sq, hard_r, hard_r_sq, inv_fade);
                if f > 0.0 {
                    hits.push((i, f * p.strength));
                }
            }
        }
        if hits.is_empty() {
            return false;
        }
        self.ensure_vcolors();
        match p.brush {
            PaintBrush::Blur => {
                // Build adjacency only for vertices hit by the brush (uses local BVH faces when available).
                let mut slot = vec![u32::MAX; self.verts.len()];
                for (k, &(v, _)) in hits.iter().enumerate() {
                    slot[v] = k as u32;
                }
                let mut nb: Vec<Vec<u32>> = vec![Vec::new(); hits.len()];
                let mut visit_face = |f: &[u32]| {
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
                };
                if use_bvh {
                    for &fi in &scratch.faces {
                        if let Some(f) = self.faces.get(fi) {
                            visit_face(f);
                        }
                    }
                } else {
                    for f in &self.faces {
                        visit_face(f);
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
                let src_r = radius * 1.5;
                let src_r_sq = src_r * src_r;
                let use_src_bvh = self.collect_sphere_verts(bvh, &mut scratch.src_faces, &mut scratch.src_verts, src_c, src_r);
                let srcs: Vec<usize> = if use_src_bvh {
                    scratch
                        .src_verts
                        .iter()
                        .copied()
                        .filter(|&i| self.verts[i].distance_squared(src_c) <= src_r_sq)
                        .collect()
                } else {
                    self.verts
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| v.distance_squared(src_c) <= src_r_sq)
                        .map(|(i, _)| i)
                        .collect()
                };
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

    #[test]
    fn dab_uv_rect_returns_exact_dirty_bounds() {
        let mut c = Canvas::new(64, 64, [1.0, 1.0, 1.0, 1.0]);
        let before = c.rgba.clone();
        let rect = c
            .dab_uv_rect(Vec2::new(0.25, 0.75), 0.1, &draw([1.0, 0.0, 0.0, 1.0]), None)
            .expect("dab must modify pixels");
        let [x0, y0, x1, y1] = rect;
        assert!(x0 <= x1 && y0 <= y1);
        assert!(x1 < 64 && y1 < 64);

        let mut actual: Option<[u32; 4]> = None;
        for y in 0..64u32 {
            for x in 0..64u32 {
                let i = c.idx(x, y);
                if c.rgba[i..i + 4] != before[i..i + 4] {
                    expand_dirty(&mut actual, x, y);
                }
            }
        }
        assert_eq!(Some(rect), actual, "dirty rect must tightly bound every changed texel");
    }

    #[test]
    fn dab_mesh_bvh_matches_brute_force_and_returns_exact_dirty_bounds() {
        let m = unwrapped_grid();
        let bvh = MeshBvh::build(&m);
        let p = PaintParams { brush: PaintBrush::Draw, color: [0.1, 0.8, 0.2, 1.0], strength: 0.75, hardness: 0.5 };

        // Verify BVH raycast matches brute-force raycast across multiple rays.
        for ox in [-0.7, -0.2, 0.0, 0.35, 0.8] {
            for oy in [-0.6, 0.1, 0.55] {
                let ro = Vec3::new(ox, oy, 3.0);
                let rd = -Vec3::Z;
                let brute = m.raycast(ro, rd);
                let fast = bvh.raycast(ro, rd);
                assert!(brute.is_some() && fast.is_some());
                let (tb, fb) = brute.unwrap();
                let (tf, ff) = fast.unwrap();
                assert!((tb - tf).abs() < 1e-4, "ray t mismatch at ({ox}, {oy}): {tb} vs {tf}");
                assert_eq!(fb, ff, "ray face mismatch at ({ox}, {oy})");
            }
        }

        let mut c_brute = Canvas::new(128, 128, [1.0, 1.0, 1.0, 1.0]);
        let mut c_bvh = c_brute.clone();
        let before = c_bvh.rgba.clone();

        assert!(c_brute.dab_mesh(&m, Vec3::new(0.2, -0.3, 0.0), Vec3::Z, 0.35, &p, None));
        let mut scratch = PaintScratch::default();
        let rect = c_bvh
            .dab_mesh_bvh(&m, Some(&bvh), &mut scratch, Vec3::new(0.2, -0.3, 0.0), Vec3::Z, 0.35, &p, None)
            .expect("bvh dab must modify pixels");
        assert_eq!(c_brute.rgba, c_bvh.rgba, "BVH dab pixels must match brute-force dab");

        let mut actual: Option<[u32; 4]> = None;
        for y in 0..128u32 {
            for x in 0..128u32 {
                let i = c_bvh.idx(x, y);
                if c_bvh.rgba[i..i + 4] != before[i..i + 4] {
                    expand_dirty(&mut actual, x, y);
                }
            }
        }
        assert_eq!(Some(rect), actual, "dab_mesh_bvh dirty rect must match exact changed pixels");
    }

    #[test]
    fn paint_vertices_bvh_matches_brute_force() {
        let mut m_brute = primitives::grid(10, 4.0);
        let mut m_bvh = m_brute.clone();
        let bvh = MeshBvh::build(&m_bvh);
        let mut scratch = PaintScratch::default();
        let p = PaintParams { brush: PaintBrush::Draw, color: [0.9, 0.2, 0.1, 1.0], strength: 0.8, hardness: 0.4 };

        assert!(m_brute.paint_vertices(Vec3::new(0.8, 0.2, 0.0), 0.7, &p, true, None));
        assert!(m_bvh.paint_vertices_bvh(Some(&bvh), &mut scratch, Vec3::new(0.8, 0.2, 0.0), 0.7, &p, true, None));
        assert_eq!(m_brute.vcolors, m_bvh.vcolors);

        let blur = PaintParams { brush: PaintBrush::Blur, strength: 0.6, hardness: 0.5, ..p };
        assert!(m_brute.paint_vertices(Vec3::new(0.8, 0.2, 0.0), 0.7, &blur, false, None));
        assert!(m_bvh.paint_vertices_bvh(Some(&bvh), &mut scratch, Vec3::new(0.8, 0.2, 0.0), 0.7, &blur, false, None));
        for (a, b) in m_brute.vcolors.iter().zip(m_bvh.vcolors.iter()) {
            for c in 0..4 {
                assert!((a[c] - b[c]).abs() < 1e-5, "blur vcolor mismatch: {a:?} vs {b:?}");
            }
        }
    }
}

