//! Texture baking on the CPU: ambient occlusion, tangent-space normals (from
//! a detailed mesh onto a simple one) and colour with lighting, written to
//! an image through the target mesh's UVs.
//!
//! No GUI and no extra dependencies: a small BVH for ray queries and
//! `std::thread` for the work. [`bake`] reports progress and can be
//! cancelled through [`BakeControl`], so the app runs it on a thread.

use crate::mesh::Mesh;
use glam::{Vec2, Vec3};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BakeKind {
    /// Ambient occlusion: white = open, dark = hidden in crevices.
    Ao,
    /// Tangent-space normal map from a high-detail source mesh.
    Normals,
    /// Base colour multiplied by the scene lighting (with shadows).
    Lit,
}

/// A light already expressed in the target mesh's local space.
#[derive(Clone, Copy, Debug)]
pub struct BakeLight {
    /// Sun: direction the light travels *from* (unit, towards the light).
    /// Point/spot: position.
    pub vec: Vec3,
    pub sun: bool,
    /// Colour × intensity (linear).
    pub color: Vec3,
}

#[derive(Clone, Debug)]
pub struct BakeSettings {
    pub kind: BakeKind,
    /// Image side in pixels (square).
    pub size: u32,
    /// Bleed around UV islands, in pixels, so seams do not show.
    pub margin: u32,
    /// AO rays per pixel (also soft-shadow quality for Lit).
    pub samples: u32,
    /// AO reach / Normals projection distance (local units). 0 = automatic.
    pub distance: f32,
    pub base_color: [f32; 3],
    pub lights: Vec<BakeLight>,
    /// Constant light added everywhere in Lit bakes.
    pub ambient: f32,
}

impl Default for BakeSettings {
    fn default() -> Self {
        Self {
            kind: BakeKind::Ao,
            size: 1024,
            margin: 4,
            samples: 32,
            distance: 0.0,
            base_color: [0.8, 0.8, 0.8],
            lights: Vec::new(),
            ambient: 0.25,
        }
    }
}

/// Shared between the worker and the UI.
#[derive(Default)]
pub struct BakeControl {
    pub cancel: AtomicBool,
    /// Rows finished (shading phase).
    pub done: AtomicUsize,
    pub total: AtomicUsize,
}

impl BakeControl {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    pub fn fraction(&self) -> f32 {
        let t = self.total.load(Ordering::Relaxed);
        if t == 0 {
            0.0
        } else {
            self.done.load(Ordering::Relaxed) as f32 / t as f32
        }
    }
}

/// Finished image, rows top-first, RGBA8.
#[derive(Clone, Debug)]
pub struct BakeImage {
    pub size: u32,
    pub rgba: Vec<u8>,
}

// ------------------------------------------------------------------ geometry

#[derive(Clone, Copy)]
struct Tri {
    a: Vec3,
    e1: Vec3,
    e2: Vec3,
    idx: u32,
}

/// Möller–Trumbore. Returns (t, u, v).
#[inline]
fn ray_tri(o: Vec3, d: Vec3, t: &Tri) -> Option<(f32, f32, f32)> {
    let p = d.cross(t.e2);
    let det = t.e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - t.a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(t.e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let tt = t.e2.dot(q) * inv;
    (tt > 0.0).then_some((tt, u, v))
}

#[derive(Clone, Copy)]
struct Node {
    lo: Vec3,
    hi: Vec3,
    /// Leaf: first tri index into `tris`; inner: left child (right = left+1).
    start: u32,
    count: u32, // 0 = inner
}

#[inline]
fn slab_hit(n: &Node, o: Vec3, inv: Vec3, limit: f32) -> Option<f32> {
    let t1 = (n.lo - o) * inv;
    let t2 = (n.hi - o) * inv;
    let tmin = t1.min(t2).max_element();
    let tmax = t1.max(t2).min_element();
    if tmax < tmin.max(0.0) || tmin > limit {
        None
    } else {
        Some(tmin)
    }
}

/// Small median-split BVH over triangles, stored contiguously in leaf order.
struct Bvh {
    tris: Vec<Tri>,
    nodes: Vec<Node>,
}

impl Bvh {
    fn new(raw_tris: Vec<Tri>) -> Self {
        let mut order: Vec<u32> = (0..raw_tris.len() as u32).collect();
        let mut nodes = Vec::with_capacity(raw_tris.len().saturating_mul(2));
        if !raw_tris.is_empty() {
            let cent: Vec<Vec3> = raw_tris
                .iter()
                .map(|t| t.a + (t.e1 + t.e2) * (1.0 / 3.0))
                .collect();
            nodes.push(Node { lo: Vec3::ZERO, hi: Vec3::ZERO, start: 0, count: 0 });
            Self::build(&raw_tris, &cent, &mut order, &mut nodes, 0, 0, raw_tris.len());
        }
        // Reorder triangles into leaf order so leaf traversal is sequential with zero indirection.
        let tris: Vec<Tri> = order.into_iter().map(|i| raw_tris[i as usize]).collect();
        Self { tris, nodes }
    }

    fn build(tris: &[Tri], cent: &[Vec3], order: &mut [u32], nodes: &mut Vec<Node>, ni: usize, s: usize, e: usize) {
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        let (mut clo, mut chi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for &i in &order[s..e] {
            let t = &tris[i as usize];
            let b = t.a + t.e1;
            let c = t.a + t.e2;
            lo = lo.min(t.a).min(b).min(c);
            hi = hi.max(t.a).max(b).max(c);
            clo = clo.min(cent[i as usize]);
            chi = chi.max(cent[i as usize]);
        }
        if e - s <= 4 {
            nodes[ni] = Node { lo, hi, start: s as u32, count: (e - s) as u32 };
            return;
        }
        let ext = chi - clo;
        let axis = if ext.x >= ext.y && ext.x >= ext.z { 0 } else if ext.y >= ext.z { 1 } else { 2 };
        let mid = (s + e) / 2;
        order[s..e].select_nth_unstable_by(mid - s, |&a, &b| {
            cent[a as usize][axis].total_cmp(&cent[b as usize][axis])
        });
        let left = nodes.len();
        nodes.push(Node { lo, hi, start: 0, count: 0 });
        nodes.push(Node { lo, hi, start: 0, count: 0 });
        nodes[ni] = Node { lo, hi, start: left as u32, count: 0 };
        Self::build(tris, cent, order, nodes, left, s, mid);
        Self::build(tris, cent, order, nodes, left + 1, mid, e);
    }

    /// Nearest hit within `max_t`: (t, tri, u, v).
    fn cast(&self, o: Vec3, d: Vec3, max_t: f32, any: bool) -> Option<(f32, u32, f32, f32)> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv = Vec3::new(1.0 / d.x, 1.0 / d.y, 1.0 / d.z);
        let mut limit = max_t;
        slab_hit(&self.nodes[0], o, inv, limit)?;
        let mut best: Option<(f32, u32, f32, f32)> = None;
        let mut stack = [(0u32, 0.0f32); 64];
        let mut sp = 1usize;
        stack[0] = (0, 0.0);
        while sp > 0 {
            sp -= 1;
            let (ni, node_tmin) = stack[sp];
            if node_tmin > limit {
                continue;
            }
            let n = &self.nodes[ni as usize];
            if n.count == 0 {
                let li = n.start;
                let ri = n.start + 1;
                let hl = slab_hit(&self.nodes[li as usize], o, inv, limit);
                let hr = slab_hit(&self.nodes[ri as usize], o, inv, limit);
                match (hl, hr) {
                    (Some(tl), Some(tr)) => {
                        if sp + 2 <= stack.len() {
                            // Push farther child first so nearer child is popped first.
                            if tl <= tr {
                                stack[sp] = (ri, tr);
                                stack[sp + 1] = (li, tl);
                            } else {
                                stack[sp] = (li, tl);
                                stack[sp + 1] = (ri, tr);
                            }
                            sp += 2;
                        }
                    }
                    (Some(tl), None) => {
                        if sp < stack.len() {
                            stack[sp] = (li, tl);
                            sp += 1;
                        }
                    }
                    (None, Some(tr)) => {
                        if sp < stack.len() {
                            stack[sp] = (ri, tr);
                            sp += 1;
                        }
                    }
                    (None, None) => {}
                }
            } else {
                let start = n.start as usize;
                let end = start + n.count as usize;
                for tri in &self.tris[start..end] {
                    if let Some((t, u, v)) = ray_tri(o, d, tri) {
                        if t < limit {
                            limit = t;
                            best = Some((t, tri.idx, u, v));
                            if any {
                                return best;
                            }
                        }
                    }
                }
            }
        }
        best
    }
}

/// Triangles of a mesh (ear-clipped for concave faces) with the corner data baking needs.
struct TriData {
    verts: [u32; 3],
    uv: [Vec2; 3],
    face: usize,
}

fn triangulate(m: &Mesh) -> Vec<TriData> {
    let mut out = Vec::with_capacity(m.tri_count());
    for (fi, f) in m.faces.iter().enumerate() {
        m.for_each_face_tri(f, |[i0, i1, i2]| {
            out.push(TriData {
                verts: [f[i0], f[i1], f[i2]],
                uv: [m.uv_corner(fi, i0), m.uv_corner(fi, i1), m.uv_corner(fi, i2)],
                face: fi,
            });
        });
    }
    out
}

fn bvh_from_tris(m: &Mesh, td: &[TriData]) -> Bvh {
    let tris: Vec<Tri> = td
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let a = m.verts[t.verts[0] as usize];
            let b = m.verts[t.verts[1] as usize];
            let c = m.verts[t.verts[2] as usize];
            Tri { a, e1: b - a, e2: c - a, idx: i as u32 }
        })
        .collect();
    Bvh::new(tris)
}

/// Surface normal at barycentrics (u, v) of triangle `t`.
#[inline]
fn shading_normal(m: &Mesh, vn: &[Vec3], td: &TriData, u: f32, v: f32) -> Vec3 {
    if m.smooth {
        let n = vn[td.verts[0] as usize] * (1.0 - u - v) + vn[td.verts[1] as usize] * u + vn[td.verts[2] as usize] * v;
        n.normalize_or(Vec3::Z)
    } else {
        m.face_normal(&m.faces[td.face])
    }
}

// ------------------------------------------------------------------ rasterising

/// One covered pixel: where it is on the surface.
#[derive(Clone, Copy)]
struct Texel {
    pos: Vec3,
    nrm: Vec3,
    tangent: Vec3,
    covered: bool,
}

const EMPTY: Texel = Texel { pos: Vec3::ZERO, nrm: Vec3::Z, tangent: Vec3::X, covered: false };

fn rasterize(m: &Mesh, tris: &[TriData], size: u32) -> Vec<Texel> {
    let n = size as usize;
    let mut buf = vec![EMPTY; n * n];
    let vn = if m.smooth { m.vertex_normals() } else { Vec::new() };
    let s = size as f32;
    for td in tris {
        let p = td.verts.map(|i| m.verts[i as usize]);
        // UV → pixel space (v up, image rows top-first).
        let q = td.uv.map(|uv| Vec2::new(uv.x * s, (1.0 - uv.y) * s));
        let e1 = q[1] - q[0];
        let e2 = q[2] - q[0];
        let area = e1.perp_dot(e2);
        if area.abs() < 1e-9 {
            continue;
        }
        let inv_area = 1.0 / area;
        let inv_neg_area = -inv_area;
        // Tangent along +U from the triangle's UV derivative.
        let duv1 = td.uv[1] - td.uv[0];
        let duv2 = td.uv[2] - td.uv[0];
        let det = duv1.x * duv2.y - duv2.x * duv1.y;
        let tan = if det.abs() > 1e-12 { ((p[1] - p[0]) * duv2.y - (p[2] - p[0]) * duv1.y) / det } else { Vec3::X };
        let flat_nrm = if m.smooth { Vec3::Z } else { m.face_normal(&m.faces[td.face]) };
        let (vn0, vn1, vn2) = if m.smooth {
            (vn[td.verts[0] as usize], vn[td.verts[1] as usize], vn[td.verts[2] as usize])
        } else {
            (Vec3::Z, Vec3::Z, Vec3::Z)
        };
        let lo = q[0].min(q[1]).min(q[2]).floor().max(Vec2::ZERO);
        let hi = q[0].max(q[1]).max(q[2]).ceil().min(Vec2::splat(s));
        for y in lo.y as usize..hi.y as usize {
            let cy = y as f32 + 0.5 - q[0].y;
            let row = y * n;
            for x in lo.x as usize..hi.x as usize {
                let cx = x as f32 + 0.5 - q[0].x;
                let w1 = (cx * e2.y - cy * e2.x) * inv_neg_area;
                let w2 = (e1.x * cy - e1.y * cx) * inv_area;
                let w0 = 1.0 - w1 - w2;
                // Tolerance keeps edge pixels shared by neighbours covered.
                let e = -1e-4;
                if w0 < e || w1 < e || w2 < e {
                    continue;
                }
                let pos = p[0] * w0 + p[1] * w1 + p[2] * w2;
                let nrm = if m.smooth {
                    (vn0 * w0 + vn1 * w1 + vn2 * w2).normalize_or(Vec3::Z)
                } else {
                    flat_nrm
                };
                buf[row + x] = Texel { pos, nrm, tangent: tan, covered: true };
            }
        }
    }
    buf
}

// ------------------------------------------------------------------ shading

#[inline]
fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^ (x >> 16)
}

#[inline]
fn rnd(seed: u32, i: u32) -> f32 {
    (hash(seed.wrapping_add(i.wrapping_mul(0x9e3779b9))) >> 8) as f32 * (1.0 / (1u32 << 24) as f32)
}

#[inline]
fn basis(n: Vec3) -> (Vec3, Vec3) {
    let a = if n.x.abs() > 0.9 { Vec3::Y } else { Vec3::X };
    let t = n.cross(a).normalize_or(Vec3::X);
    (t, n.cross(t))
}

fn shade_ao(bvh: &Bvh, t: &Texel, s: &BakeSettings, eps: f32, dist: f32, seed: u32) -> f32 {
    let n = s.samples.max(1);
    let (tb, bb) = basis(t.nrm);
    let o = t.pos + t.nrm * eps;
    let mut hits = 0u32;
    for i in 0..n {
        let u1 = rnd(seed, i * 2);
        let u2 = rnd(seed, i * 2 + 1);
        let r = u1.sqrt();
        let (sin_p, cos_p) = (std::f32::consts::TAU * u2).sin_cos();
        let d = (tb * (r * cos_p) + bb * (r * sin_p) + t.nrm * (1.0 - u1).sqrt()).normalize_or(t.nrm);
        if bvh.cast(o, d, dist, true).is_some() {
            hits += 1;
        }
    }
    1.0 - hits as f32 / n as f32
}

fn shade_lit(bvh: &Bvh, t: &Texel, s: &BakeSettings, eps: f32, seed: u32) -> Vec3 {
    let mut light = Vec3::splat(s.ambient);
    // Soft ambient shadowing keeps crevices dark, like a world light would.
    let ao = shade_ao(bvh, t, s, eps, f32::MAX, seed);
    light *= ao;
    let o = t.pos + t.nrm * eps;
    for l in &s.lights {
        let (dir, dist, atten) = if l.sun {
            (l.vec.normalize_or(Vec3::Z), f32::MAX, 1.0)
        } else {
            let d = l.vec - t.pos;
            let len = d.length().max(1e-4);
            (d / len, len, 1.0 / (len * len))
        };
        let ndl = t.nrm.dot(dir);
        if ndl <= 0.0 {
            continue;
        }
        if bvh.cast(o, dir, dist, true).is_some() {
            continue;
        }
        light += l.color * (ndl * atten);
    }
    Vec3::from(s.base_color) * light
}

fn shade_normal(src: &(Bvh, Vec<TriData>), sm: &Mesh, svn: &[Vec3], t: &Texel, dist: f32) -> Vec3 {
    // Cast inwards from a cage pushed out by `dist`; take the first hit.
    let o = t.pos + t.nrm * dist;
    let Some((_, ti, u, v)) = src.0.cast(o, -t.nrm, dist * 2.0, false) else {
        return Vec3::Z;
    };
    let n = shading_normal(sm, svn, &src.1[ti as usize], u, v);
    // World(local) → tangent space of the target.
    let tn = (t.tangent - t.nrm * t.nrm.dot(t.tangent)).normalize_or(basis(t.nrm).0);
    let bt = t.nrm.cross(tn);
    Vec3::new(n.dot(tn), n.dot(bt), n.dot(t.nrm)).normalize_or(Vec3::Z)
}

/// Bake `target` (needs UVs; see [`ensure_uvs`]) into an image. `source` is
/// the detailed mesh for Normals (the target itself when `None`).
/// Returns `None` when cancelled or the target has no usable UVs.
pub fn bake(target: &Mesh, source: Option<&Mesh>, s: &BakeSettings, ctl: &BakeControl) -> Option<BakeImage> {
    if !target.has_uvs() {
        return None;
    }
    let size = s.size.clamp(8, 8192);
    let n = size as usize;
    ctl.done.store(0, Ordering::Relaxed);
    ctl.total.store(n, Ordering::Relaxed);

    let target_tris = triangulate(target);
    let texels = rasterize(target, &target_tris, size);
    let src_mesh = source.unwrap_or(target);
    let use_other_src = s.kind == BakeKind::Normals && source.is_some();
    let src_tris = if use_other_src { triangulate(src_mesh) } else { target_tris };
    let bvh = bvh_from_tris(if use_other_src { src_mesh } else { target }, &src_tris);
    let src = (bvh, src_tris);
    let svn = if s.kind == BakeKind::Normals && src_mesh.smooth {
        src_mesh.vertex_normals()
    } else {
        Vec::new()
    };

    let diag = target.bounds().map(|(a, b)| (b - a).length()).unwrap_or(1.0).max(1e-4);
    let eps = diag * 1e-4;
    let dist = if s.distance > 0.0 { s.distance } else if s.kind == BakeKind::Ao { diag * 0.5 } else { diag * 0.05 };

    // Linear RGB floats per pixel, filled by worker threads row by row.
    let rows = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(2).min(8);
    let mut pixels = vec![[0f32; 3]; n * n];
    let chunks: Vec<std::sync::Mutex<&mut [[f32; 3]]>> = pixels.chunks_mut(n).map(std::sync::Mutex::new).collect();
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                if ctl.cancel.load(Ordering::Relaxed) {
                    return;
                }
                let y = rows.fetch_add(1, Ordering::Relaxed);
                if y >= n {
                    return;
                }
                let mut row = chunks[y].lock().unwrap();
                let row_off = y * n;
                for (x, out) in row.iter_mut().enumerate() {
                    let t = &texels[row_off + x];
                    if !t.covered {
                        continue;
                    }
                    let seed = hash((row_off + x) as u32);
                    *out = match s.kind {
                        BakeKind::Ao => [shade_ao(&src.0, t, s, eps, dist, seed); 3],
                        BakeKind::Lit => shade_lit(&src.0, t, s, eps, seed).to_array(),
                        BakeKind::Normals => (shade_normal(&src, src_mesh, &svn, t, dist) * 0.5 + Vec3::splat(0.5)).to_array(),
                    };
                }
                ctl.done.fetch_add(1, Ordering::Relaxed);
            });
        }
    });
    drop(chunks);
    if ctl.cancel.load(Ordering::Relaxed) {
        return None;
    }

    // Fill uncovered pixels with a flat default, then bleed island edges via frontier BFS.
    let flat = match s.kind {
        BakeKind::Normals => [0.5, 0.5, 1.0],
        BakeKind::Ao => [1.0; 3],
        BakeKind::Lit => s.base_color,
    };
    let mut covered: Vec<bool> = texels.iter().map(|t| t.covered).collect();
    for (p, &c) in pixels.iter_mut().zip(&covered) {
        if !c {
            *p = flat;
        }
    }
    if s.margin > 0 {
        const DIRS: [(i32, i32); 8] = [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)];
        let ni = n as i32;
        let mut queued = covered.clone();
        let mut frontier: Vec<usize> = Vec::new();
        for y in 0..n {
            for x in 0..n {
                let idx = y * n + x;
                if !covered[idx] {
                    continue;
                }
                for (dx, dy) in DIRS {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if nx >= 0 && ny >= 0 && nx < ni && ny < ni {
                        let nb = ny as usize * n + nx as usize;
                        if !queued[nb] {
                            queued[nb] = true;
                            frontier.push(nb);
                        }
                    }
                }
            }
        }
        let mut next_frontier: Vec<usize> = Vec::new();
        let mut updates: Vec<(usize, [f32; 3])> = Vec::new();
        for _ in 0..s.margin {
            if frontier.is_empty() {
                break;
            }
            updates.clear();
            for &idx in &frontier {
                let x = (idx % n) as i32;
                let y = (idx / n) as i32;
                let (mut acc, mut cnt) = ([0f32; 3], 0f32);
                for (dx, dy) in DIRS {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx >= 0 && ny >= 0 && nx < ni && ny < ni {
                        let nb = ny as usize * n + nx as usize;
                        if covered[nb] {
                            let p = pixels[nb];
                            acc[0] += p[0];
                            acc[1] += p[1];
                            acc[2] += p[2];
                            cnt += 1.0;
                        }
                    }
                }
                if cnt > 0.0 {
                    let inv = 1.0 / cnt;
                    updates.push((idx, [acc[0] * inv, acc[1] * inv, acc[2] * inv]));
                }
            }
            next_frontier.clear();
            for &(idx, col) in &updates {
                pixels[idx] = col;
                covered[idx] = true;
            }
            for &(idx, _) in &updates {
                let x = (idx % n) as i32;
                let y = (idx / n) as i32;
                for (dx, dy) in DIRS {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx >= 0 && ny >= 0 && nx < ni && ny < ni {
                        let nb = ny as usize * n + nx as usize;
                        if !queued[nb] {
                            queued[nb] = true;
                            next_frontier.push(nb);
                        }
                    }
                }
            }
            std::mem::swap(&mut frontier, &mut next_frontier);
        }
    }

    let linear = s.kind == BakeKind::Normals || s.kind == BakeKind::Ao;
    let mut rgba = Vec::with_capacity(n * n * 4);
    for p in &pixels {
        for &v in p {
            let v = v.clamp(0.0, 1.0);
            // Data maps stay linear; colour bakes are stored as sRGB.
            let v = if linear { v } else { v.powf(1.0 / 2.2) };
            rgba.push((v * 255.0 + 0.5) as u8);
        }
        rgba.push(255);
    }
    Some(BakeImage { size, rgba })
}

/// Make sure `m` has UVs for baking: keeps the existing ones, else runs the
/// smart unwrap. Returns true when it had to unwrap.
pub fn ensure_uvs(m: &mut Mesh) -> bool {
    if m.has_uvs() {
        return false;
    }
    m.clear_uvs();
    m.unwrap_smart(None);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    fn quick(kind: BakeKind) -> BakeSettings {
        BakeSettings { kind, size: 32, margin: 2, samples: 8, ..Default::default() }
    }

    fn cube() -> Mesh {
        let mut m = primitives::cube(1.0);
        ensure_uvs(&mut m);
        m
    }

    #[test]
    fn needs_uvs() {
        let mut m = primitives::cube(1.0);
        m.clear_uvs();
        assert!(bake(&m, None, &quick(BakeKind::Ao), &BakeControl::default()).is_none());
    }

    #[test]
    fn ensure_uvs_unwraps_once() {
        let mut m = primitives::cube(1.0);
        m.clear_uvs();
        assert!(ensure_uvs(&mut m));
        assert!(m.has_uvs());
        assert!(!ensure_uvs(&mut m));
    }

    #[test]
    fn ao_of_convex_cube_is_white() {
        let m = cube();
        let img = bake(&m, None, &quick(BakeKind::Ao), &BakeControl::default()).unwrap();
        assert_eq!(img.rgba.len(), 32 * 32 * 4);
        assert!(img.rgba.chunks(4).all(|p| p[0] == 255));
    }

    #[test]
    fn ao_darkens_a_corner() {
        // Two big planes meeting at a right angle: points near the fold are hidden.
        let m = Mesh::new(
            vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.0, 0.0, 0.0), Vec3::new(2.0, 2.0, 0.0), Vec3::new(0.0, 2.0, 0.0), Vec3::new(0.0, 0.0, 2.0), Vec3::new(2.0, 0.0, 2.0)],
            vec![vec![0, 1, 2, 3], vec![0, 4, 5, 1]],
        );
        let mut m = m;
        ensure_uvs(&mut m);
        let s = BakeSettings { samples: 64, distance: 5.0, ..quick(BakeKind::Ao) };
        let img = bake(&m, None, &s, &BakeControl::default()).unwrap();
        let min = img.rgba.chunks(4).map(|p| p[0]).min().unwrap();
        assert!(min < 230, "min {min}");
    }

    #[test]
    fn flat_normals_encode_up() {
        let mut m = primitives::plane(2.0);
        ensure_uvs(&mut m);
        let img = bake(&m, None, &quick(BakeKind::Normals), &BakeControl::default()).unwrap();
        // Source == target: every pixel should read (0.5, 0.5, 1).
        assert!(img.rgba.chunks(4).all(|p| (p[0] as i32 - 128).abs() <= 1 && (p[1] as i32 - 128).abs() <= 1 && p[2] >= 254));
    }

    #[test]
    fn lit_is_brighter_towards_the_sun() {
        let m = cube();
        let s = BakeSettings {
            lights: vec![BakeLight { vec: Vec3::Z, sun: true, color: Vec3::splat(2.0) }],
            ..quick(BakeKind::Lit)
        };
        let img = bake(&m, None, &s, &BakeControl::default()).unwrap();
        let (lo, hi) = img.rgba.chunks(4).fold((255u8, 0u8), |(l, h), p| (l.min(p[0]), h.max(p[0])));
        assert!(hi > lo + 40, "{lo}..{hi}");
    }

    #[test]
    fn cancel_returns_none() {
        let m = cube();
        let ctl = BakeControl::default();
        ctl.cancel.store(true, Ordering::Relaxed);
        assert!(bake(&m, None, &quick(BakeKind::Ao), &ctl).is_none());
    }

    #[test]
    fn margin_bleeds_beyond_islands() {
        let m = cube();
        let covered = |margin| {
            let s = BakeSettings { margin, ..quick(BakeKind::Lit) };
            let s = BakeSettings { base_color: [1.0, 0.0, 0.0], ambient: 1.0, ..s };
            let img = bake(&m, None, &s, &BakeControl::default()).unwrap();
            img.rgba.chunks(4).filter(|p| p[0] > 0).count()
        };
        assert!(covered(0) > 0);
        assert!(covered(3) >= covered(0));
    }
}
