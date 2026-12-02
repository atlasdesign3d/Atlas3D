//! Constructive Solid Geometry (CSG) boolean operations between meshes:
//! Union, Difference (A - B), and Intersection.
//!
//! Ported from Unity's `Csg.cs`. Uses BSP trees without recursion to avoid
//! running out of stack space on memory-constrained devices (like mobile phones).
//! Meshes are expected to be closed / 2-manifold for clean results.

use crate::mesh::{ekey, fast_map_with_capacity, FastHashMap, Mesh};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

const EPS: f32 = 1e-5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BooleanOp {
    Union,
    #[default]
    Difference,
    Intersection,
}

impl BooleanOp {
    pub const ALL: [BooleanOp; 3] = [
        BooleanOp::Union,
        BooleanOp::Difference,
        BooleanOp::Intersection,
    ];

    pub fn name(&self) -> &'static str {
        match self {
            BooleanOp::Union => "Union",
            BooleanOp::Difference => "Difference",
            BooleanOp::Intersection => "Intersection",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct V {
    pub p: Vec3,
    pub uv: Vec2,
}

impl V {
    #[inline]
    pub fn new(p: Vec3, uv: Vec2) -> Self {
        Self { p, uv }
    }

    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            p: self.p.lerp(other.p, t),
            uv: self.uv.lerp(other.uv, t),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pl {
    pub n: Vec3,
    pub w: f32,
}

impl Pl {
    #[inline]
    pub fn new(n: Vec3, w: f32) -> Self {
        Self { n, w }
    }

    #[inline]
    pub fn flip(self) -> Self {
        Self {
            n: -self.n,
            w: -self.w,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Poly {
    pub v: Vec<V>,
    pub plane: Pl,
    pub mat: u16,
}

impl Poly {
    #[inline]
    pub fn new(v: Vec<V>, plane: Pl, mat: u16) -> Self {
        Self { v, plane, mat }
    }

    #[inline]
    pub fn flip(&mut self) {
        self.v.reverse();
        self.plane = self.plane.flip();
    }
}

/// Position-only polygon used during BSP plane construction (UVs aren't needed
/// for classification planes).
struct BspPoly {
    v: Vec<Vec3>,
    plane: Pl,
}

#[derive(Default)]
struct BspNode {
    pub plane: Option<Pl>,
    pub is_partition: bool,
    pub front: Option<usize>,
    pub back: Option<usize>,
}

struct BspTree {
    pub nodes: Vec<BspNode>,
    pub bounds: Option<Bounds>,
    pub inverted: bool,
}

const COP: u8 = 0;
const FRONT: u8 = 1;
const BACK: u8 = 2;
const SPAN: u8 = 3;

#[inline]
fn classify_verts(pl: &Pl, verts: &[V], types: &mut [u8]) -> u8 {
    let mut poly_type = 0u8;
    for (v, slot) in verts.iter().zip(types.iter_mut()) {
        let t = pl.n.dot(v.p) - pl.w;
        let ty = if t < -EPS {
            BACK
        } else if t > EPS {
            FRONT
        } else {
            COP
        };
        poly_type |= ty;
        *slot = ty;
    }
    poly_type
}

#[inline]
fn classify_pts(pl: &Pl, verts: &[Vec3], types: &mut [u8]) -> u8 {
    let mut poly_type = 0u8;
    for (&p, slot) in verts.iter().zip(types.iter_mut()) {
        let t = pl.n.dot(p) - pl.w;
        let ty = if t < -EPS {
            BACK
        } else if t > EPS {
            FRONT
        } else {
            COP
        };
        poly_type |= ty;
        *slot = ty;
    }
    poly_type
}

#[inline]
fn split_spanning(pl: &Pl, p: Poly, types: &[u8], front: &mut Vec<Poly>, back: &mut Vec<Poly>) {
    let n = p.v.len();
    let mut fv = Vec::with_capacity(n + 1);
    let mut bv = Vec::with_capacity(n + 1);
    for i in 0..n {
        let j = if i + 1 < n { i + 1 } else { 0 };
        let ti = types[i];
        let tj = types[j];
        let vi = p.v[i];
        let vj = p.v[j];
        if ti != BACK {
            fv.push(vi);
        }
        if ti != FRONT {
            bv.push(vi);
        }
        if (ti | tj) == SPAN {
            let den = pl.n.dot(vj.p - vi.p);
            let t = if den.abs() > 1e-12 {
                (pl.w - pl.n.dot(vi.p)) / den
            } else {
                0.5
            };
            let vv = vi.lerp(vj, t.clamp(0.0, 1.0));
            fv.push(vv);
            bv.push(vv);
        }
    }
    if fv.len() >= 3 {
        front.push(Poly::new(fv, p.plane, p.mat));
    }
    if bv.len() >= 3 {
        back.push(Poly::new(bv, p.plane, p.mat));
    }
}

#[inline]
fn split_spanning_pts(
    pl: &Pl,
    p: BspPoly,
    types: &[u8],
    front: &mut Vec<BspPoly>,
    back: &mut Vec<BspPoly>,
) {
    let n = p.v.len();
    let mut fv = Vec::with_capacity(n + 1);
    let mut bv = Vec::with_capacity(n + 1);
    for i in 0..n {
        let j = if i + 1 < n { i + 1 } else { 0 };
        let ti = types[i];
        let tj = types[j];
        let vi = p.v[i];
        let vj = p.v[j];
        if ti != BACK {
            fv.push(vi);
        }
        if ti != FRONT {
            bv.push(vi);
        }
        if (ti | tj) == SPAN {
            let den = pl.n.dot(vj - vi);
            let t = if den.abs() > 1e-12 {
                (pl.w - pl.n.dot(vi)) / den
            } else {
                0.5
            };
            let vv = vi.lerp(vj, t.clamp(0.0, 1.0));
            fv.push(vv);
            bv.push(vv);
        }
    }
    if fv.len() >= 3 {
        front.push(BspPoly { v: fv, plane: p.plane });
    }
    if bv.len() >= 3 {
        back.push(BspPoly { v: bv, plane: p.plane });
    }
}

#[inline]
fn split_poly_clip(
    pl: &Pl,
    is_partition: bool,
    p: Poly,
    front: &mut Vec<Poly>,
    back: &mut Vec<Poly>,
) {
    let n = p.v.len();
    if n <= 32 {
        let mut types = [0u8; 32];
        let poly_type = classify_verts(pl, &p.v, &mut types[..n]);
        match poly_type {
            COP => {
                if is_partition || pl.n.dot(p.plane.n) > 0.0 {
                    front.push(p);
                } else {
                    back.push(p);
                }
            }
            FRONT => front.push(p),
            BACK => back.push(p),
            _ => split_spanning(pl, p, &types[..n], front, back),
        }
    } else {
        let mut types = vec![0u8; n];
        let poly_type = classify_verts(pl, &p.v, &mut types);
        match poly_type {
            COP => {
                if is_partition || pl.n.dot(p.plane.n) > 0.0 {
                    front.push(p);
                } else {
                    back.push(p);
                }
            }
            FRONT => front.push(p),
            BACK => back.push(p),
            _ => split_spanning(pl, p, &types, front, back),
        }
    }
}

#[inline]
fn split_bsp_poly(
    pl: &Pl,
    p: BspPoly,
    front: &mut Vec<BspPoly>,
    back: &mut Vec<BspPoly>,
) {
    let n = p.v.len();
    if n <= 32 {
        let mut types = [0u8; 32];
        let poly_type = classify_pts(pl, &p.v, &mut types[..n]);
        match poly_type {
            COP => {}
            FRONT => front.push(p),
            BACK => back.push(p),
            _ => split_spanning_pts(pl, p, &types[..n], front, back),
        }
    } else {
        let mut types = vec![0u8; n];
        let poly_type = classify_pts(pl, &p.v, &mut types);
        match poly_type {
            COP => {}
            FRONT => front.push(p),
            BACK => back.push(p),
            _ => split_spanning_pts(pl, p, &types, front, back),
        }
    }
}

/// Try to find a balanced axis-aligned spatial partitioning plane that has
/// zero coplanar polygons and strictly splits `list` into non-empty front and
/// back sets. Prevents O(N^2) degenerate BSP trees on convex meshes like spheres.
fn choose_partition_plane(list: &[BspPoly]) -> Option<(Pl, usize)> {
    if list.len() < 24 {
        return None;
    }
    let first = *list[0].v.first()?;
    let mut lo = first;
    let mut hi = first;
    for p in list {
        for &v in &p.v {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    let span = hi - lo;
    if span.x < 4.0 * EPS || span.y < 4.0 * EPS || span.z < 4.0 * EPS {
        let p0 = list[0].plane;
        let all_cop = list
            .iter()
            .all(|p| p.v.iter().all(|&v| (p0.n.dot(v) - p0.w).abs() <= EPS));
        if all_cop {
            return None;
        }
    }
    let mid = (lo + hi) * 0.5;
    let axes = [
        (0usize, Vec3::X, mid.x),
        (1usize, Vec3::Y, mid.y),
        (2usize, Vec3::Z, mid.z),
    ];
    let mut best: Option<(i32, Pl, usize)> = None;
    let min_side = (list.len() / 6).max(1) as i32;
    let max_splits = (list.len() / 3) as i32;

    for (ax, normal, w) in axes {
        if span[ax] < 4.0 * EPS {
            continue;
        }
        let mut front = 0i32;
        let mut back = 0i32;
        let mut splits = 0i32;
        let mut has_coplanar = false;
        for p in list {
            let mut f = false;
            let mut b = false;
            for &v in &p.v {
                let t = v[ax] - w;
                if t > EPS {
                    f = true;
                } else if t < -EPS {
                    b = true;
                }
            }
            if f && b {
                splits += 1;
                if splits > max_splits {
                    break;
                }
            } else if f {
                front += 1;
            } else if b {
                back += 1;
            } else {
                has_coplanar = true;
                break;
            }
        }
        if has_coplanar || splits > max_splits || front < min_side || back < min_side {
            continue;
        }
        let score = splits * 4 + (front - back).abs();
        if best.is_none_or(|(bs, _, _)| score < bs) {
            best = Some((score, Pl::new(normal, w), ax));
        }
    }
    best.map(|(_, pl, ax)| (pl, ax))
}

fn choose_plane(list: &[BspPoly]) -> (Pl, Option<usize>) {
    if let Some((pl, ax)) = choose_partition_plane(list) {
        return (pl, Some(ax));
    }
    if list.len() < 16 {
        return (list[0].plane, None);
    }
    let mut best = list[0].plane;
    let mut best_score = i32::MAX;
    let cands = 6;
    let sample = list.len().min(40);
    let step = (list.len() / sample).max(1);
    for c in 0..cands {
        let pl = list[(c * 7919) % list.len()].plane;
        let mut splits = 0;
        let mut front: i32 = 0;
        let mut back: i32 = 0;
        for i in (0..list.len()).step_by(step) {
            let p = &list[i];
            let mut f = false;
            let mut b = false;
            for &v in &p.v {
                let t = pl.n.dot(v) - pl.w;
                if t > EPS {
                    f = true;
                } else if t < -EPS {
                    b = true;
                }
            }
            if f && b {
                splits += 1;
            } else if f {
                front += 1;
            } else if b {
                back += 1;
            }
        }
        let score = splits * 8 + (front - back).abs();
        if score < best_score {
            best_score = score;
            best = pl;
        }
    }
    (best, None)
}

impl BspTree {
    /// Build a plane-only BSP classifier from `polys`, pruning any spatial
    /// partition branch that cannot be reached by queries inside `query_bounds`.
    pub fn from_polys(polys: &[Poly], own_bounds: Bounds, query_bounds: Bounds) -> Self {
        let bsp_polys: Vec<BspPoly> = polys
            .iter()
            .map(|p| BspPoly {
                v: p.v.iter().map(|v| v.p).collect(),
                plane: p.plane,
            })
            .collect();
        let mut tree = Self {
            nodes: Vec::with_capacity(polys.len().clamp(1, 1024)),
            bounds: Some(own_bounds),
            inverted: false,
        };
        tree.nodes.push(BspNode::default());
        tree.build(0, bsp_polys, query_bounds);
        tree
    }

    fn build(&mut self, root_idx: usize, polys: Vec<BspPoly>, query_bounds: Bounds) {
        let mut stack: Vec<(usize, Vec<BspPoly>)> = Vec::with_capacity(64);
        stack.push((root_idx, polys));
        while let Some((node_idx, list)) = stack.pop() {
            if list.is_empty() {
                continue;
            }
            let (plane, part_axis) = choose_plane(&list);
            self.nodes[node_idx].plane = Some(plane);
            self.nodes[node_idx].is_partition = part_axis.is_some();

            let (need_front, need_back) = if let Some(ax) = part_axis {
                (
                    query_bounds.max[ax] >= plane.w - EPS,
                    query_bounds.min[ax] <= plane.w + EPS,
                )
            } else {
                (true, true)
            };

            let mut f = Vec::new();
            let mut b = Vec::new();
            for p in list {
                split_bsp_poly(&plane, p, &mut f, &mut b);
            }
            if need_front && !f.is_empty() {
                let idx = self.nodes.len();
                self.nodes.push(BspNode::default());
                self.nodes[node_idx].front = Some(idx);
                stack.push((idx, f));
            }
            if need_back && !b.is_empty() {
                let idx = self.nodes.len();
                self.nodes.push(BspNode::default());
                self.nodes[node_idx].back = Some(idx);
                stack.push((idx, b));
            }
        }
    }

    pub fn invert(&mut self) {
        self.inverted = !self.inverted;
        for n in &mut self.nodes {
            if let Some(pl) = &mut n.plane {
                *pl = pl.flip();
            }
            std::mem::swap(&mut n.front, &mut n.back);
        }
    }

    pub fn clip(&self, polys: Vec<Poly>) -> Vec<Poly> {
        let mut output = Vec::with_capacity(polys.len());
        let to_clip = if let Some(tb) = self.bounds {
            let mut active = Vec::new();
            for p in polys {
                if poly_intersects_bounds(&p, &tb) {
                    active.push(p);
                } else if !self.inverted {
                    // Strictly outside non-inverted solid -> keep untouched.
                    output.push(p);
                }
                // Strictly outside inverted solid -> inside inverted solid -> discard.
            }
            if active.is_empty() {
                return output;
            }
            active
        } else {
            polys
        };

        let mut stack: Vec<(usize, Vec<Poly>)> = Vec::with_capacity(64);
        stack.push((0, to_clip));
        while let Some((node_idx, list)) = stack.pop() {
            let node = &self.nodes[node_idx];
            let Some(plane) = node.plane else {
                output.extend(list);
                continue;
            };
            let mut f = Vec::new();
            let mut b = Vec::new();
            for p in list {
                split_poly_clip(&plane, node.is_partition, p, &mut f, &mut b);
            }
            if let Some(front_idx) = node.front {
                if !f.is_empty() {
                    stack.push((front_idx, f));
                }
            } else {
                output.extend(f);
            }
            if let Some(back_idx) = node.back {
                if !b.is_empty() {
                    stack.push((back_idx, b));
                }
            }
        }
        output
    }
}

#[inline]
fn poly_intersects_bounds(p: &Poly, b: &Bounds) -> bool {
    let Some(first) = p.v.first() else {
        return false;
    };
    let mut lo = first.p;
    let mut hi = first.p;
    for v in &p.v[1..] {
        lo = lo.min(v.p);
        hi = hi.max(v.p);
    }
    lo.x <= b.max.x
        && hi.x >= b.min.x
        && lo.y <= b.max.y
        && hi.y >= b.min.y
        && lo.z <= b.max.z
        && hi.z >= b.min.z
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    min: Vec3,
    max: Vec3,
}

impl Bounds {
    fn of(polys: &[Poly]) -> Option<Self> {
        let first = polys.first()?.v.first()?.p;
        let mut min = first;
        let mut max = first;
        for p in polys {
            for v in &p.v {
                min = min.min(v.p);
                max = max.max(v.p);
            }
        }
        Some(Self { min, max })
    }

    fn expand(&mut self, d: f32) {
        self.min -= Vec3::splat(d);
        self.max += Vec3::splat(d);
    }

    fn intersects(&self, other: &Self) -> bool {
        self.min.x <= other.max.x
            && self.max.x >= other.min.x
            && self.min.y <= other.max.y
            && self.max.y >= other.min.y
            && self.min.z <= other.max.z
            && self.max.z >= other.min.z
    }
}

fn mesh_to_polys(m: &Mesh, keep_materials: bool) -> Vec<Poly> {
    let mut res = Vec::with_capacity(m.tri_count());
    let has_uvs = !m.uvs.is_empty();
    let has_fm = keep_materials && m.has_face_materials();
    for (fi, f) in m.faces.iter().enumerate() {
        if f.len() < 3 {
            continue;
        }
        let mat = if has_fm { m.face_material(fi) } else { 0 };
        m.for_each_face_tri(f, |[i0, i1, i2]| {
            let va = m.verts[f[i0] as usize];
            let vb = m.verts[f[i1] as usize];
            let vc = m.verts[f[i2] as usize];
            let n = (vb - va).cross(vc - va);
            let n2 = n.length_squared();
            if n2 < 1e-16 {
                return;
            }
            let n = n / n2.sqrt();
            let (u0, u1, u2) = if has_uvs {
                (m.uv_corner(fi, i0), m.uv_corner(fi, i1), m.uv_corner(fi, i2))
            } else {
                (Vec2::ZERO, Vec2::ZERO, Vec2::ZERO)
            };
            let a = V::new(va, u0);
            let b = V::new(vb, u1);
            let c = V::new(vc, u2);
            let pl = Pl::new(n, n.dot(va));
            res.push(Poly::new(vec![a, b, c], pl, mat));
        });
    }
    res
}

fn fix_t_junctions(verts: &[Vec3], faces: &mut [Vec<u32>], uvs: &mut [Vec<Vec2>]) {
    let est_edges = faces.len().saturating_mul(2);
    let mut count: FastHashMap<(u32, u32), (u32, [u32; 2])> = fast_map_with_capacity(est_edges);
    let mut is_open_v = vec![false; verts.len()];
    let mut open_v: Vec<u32> = Vec::new();
    let mut found: Vec<(f32, u32)> = Vec::new();

    for _pass in 0..3 {
        count.clear();
        for f in faces.iter() {
            let flen = f.len();
            if flen == 0 {
                continue;
            }
            for k in 0..flen {
                let a = f[k];
                let b = f[if k + 1 < flen { k + 1 } else { 0 }];
                let key = ekey(a, b);
                let entry = count.entry(key).or_insert((0, [a, b]));
                entry.0 += 1;
            }
        }

        open_v.clear();
        is_open_v.fill(false);
        let mut total_len = 0.0f32;
        let mut open_edges = 0usize;
        for (&_key, &(c, [a, b])) in count.iter() {
            if c == 1 {
                if !is_open_v[a as usize] {
                    is_open_v[a as usize] = true;
                    open_v.push(a);
                }
                if !is_open_v[b as usize] {
                    is_open_v[b as usize] = true;
                    open_v.push(b);
                }
                total_len += verts[a as usize].distance(verts[b as usize]);
                open_edges += 1;
            }
        }
        if open_v.is_empty() {
            return;
        }

        let cell_size = (total_len / open_edges.max(1) as f32).max(1e-4);
        let cell_inv = 1.0 / cell_size;
        let mut grid: FastHashMap<(i32, i32, i32), Vec<u32>> =
            fast_map_with_capacity(open_v.len());
        for &v in &open_v {
            let p = verts[v as usize];
            let ck = (
                (p.x * cell_inv).floor() as i32,
                (p.y * cell_inv).floor() as i32,
                (p.z * cell_inv).floor() as i32,
            );
            grid.entry(ck).or_default().push(v);
        }

        let mut changed = false;
        let face_count = faces.len();
        for fi in 0..face_count {
            // Fast skip: most faces have no open edges at all.
            let flen = faces[fi].len();
            let mut has_open = false;
            for k in 0..flen {
                let a = faces[fi][k];
                let b = faces[fi][if k + 1 < flen { k + 1 } else { 0 }];
                if count.get(&ekey(a, b)).is_some_and(|x| x.0 == 1) {
                    has_open = true;
                    break;
                }
            }
            if !has_open {
                continue;
            }

            let f = &faces[fi];
            let has_uv = fi < uvs.len();
            let mut nf = Vec::with_capacity(flen + 4);
            let mut nu = if has_uv { Vec::with_capacity(flen + 4) } else { Vec::new() };

            for k in 0..flen {
                let kn = if k + 1 < flen { k + 1 } else { 0 };
                let a = f[k];
                let b = f[kn];
                nf.push(a);
                if has_uv {
                    nu.push(uvs[fi].get(k).copied().unwrap_or(Vec2::ZERO));
                }
                if count.get(&ekey(a, b)).map(|x| x.0).unwrap_or(0) != 1 {
                    continue;
                }
                let pa = verts[a as usize];
                let pb = verts[b as usize];
                let d = pb - pa;
                let len2 = d.length_squared();
                if len2 < 1e-14 {
                    continue;
                }
                let p_min = pa.min(pb);
                let p_max = pa.max(pb);
                let c0 = (
                    (p_min.x * cell_inv).floor() as i32,
                    (p_min.y * cell_inv).floor() as i32,
                    (p_min.z * cell_inv).floor() as i32,
                );
                let c1 = (
                    (p_max.x * cell_inv).floor() as i32,
                    (p_max.y * cell_inv).floor() as i32,
                    (p_max.z * cell_inv).floor() as i32,
                );
                let span =
                    (c1.0 - c0.0 + 1) as i64 * (c1.1 - c0.1 + 1) as i64 * (c1.2 - c0.2 + 1) as i64;
                if span > 4096 {
                    continue;
                }
                found.clear();
                let inv_len2 = 1.0 / len2;
                let dist_tol2 = len2 * 1e-8 + 1e-12;
                for x in c0.0..=c1.0 {
                    for y in c0.1..=c1.1 {
                        for z in c0.2..=c1.2 {
                            if let Some(list) = grid.get(&(x, y, z)) {
                                for &v in list {
                                    if v == a || v == b {
                                        continue;
                                    }
                                    let pv = verts[v as usize];
                                    let t = (pv - pa).dot(d) * inv_len2;
                                    if t <= 1e-4 || t >= 1.0 - 1e-4 {
                                        continue;
                                    }
                                    let proj = pa + d * t;
                                    if (proj - pv).length_squared() > dist_tol2 {
                                        continue;
                                    }
                                    found.push((t, v));
                                }
                            }
                        }
                    }
                }
                if found.is_empty() {
                    continue;
                }
                found.sort_by(|p, q| p.0.total_cmp(&q.0));
                let ua = if has_uv { uvs[fi].get(k).copied().unwrap_or(Vec2::ZERO) } else { Vec2::ZERO };
                let ub = if has_uv { uvs[fi].get(kn).copied().unwrap_or(Vec2::ZERO) } else { Vec2::ZERO };
                for &(t, v) in &found {
                    nf.push(v);
                    if has_uv {
                        nu.push(ua.lerp(ub, t));
                    }
                }
                changed = true;
            }

            if nf.len() != flen {
                faces[fi] = nf;
                if has_uv {
                    uvs[fi] = nu;
                }
            }
        }
        if !changed {
            return;
        }
    }
}

fn polys_to_mesh(polys: &[Poly], smooth: bool, has_fm: bool) -> Mesh {
    if polys.is_empty() {
        return Mesh::default();
    }

    let mut verts: Vec<Vec3> = Vec::with_capacity(polys.len());
    let mut faces: Vec<Vec<u32>> = Vec::with_capacity(polys.len());
    let mut uvs: Vec<Vec<Vec2>> = Vec::with_capacity(polys.len());
    let mut face_materials: Vec<u16> = if has_fm { Vec::with_capacity(polys.len()) } else { Vec::new() };

    let cell = 1e-5f32;
    let inv = 1.0 / cell;
    let mut head: FastHashMap<(i64, i64, i64), u32> = fast_map_with_capacity(polys.len());
    let mut next: Vec<u32> = Vec::with_capacity(polys.len());

    let get_or_add_vert = |p: Vec3,
                           verts: &mut Vec<Vec3>,
                           head: &mut FastHashMap<(i64, i64, i64), u32>,
                           next: &mut Vec<u32>|
     -> u32 {
        let k = (
            ((p.x * inv).floor() as i64).clamp(i64::MIN + 1, i64::MAX - 1),
            ((p.y * inv).floor() as i64).clamp(i64::MIN + 1, i64::MAX - 1),
            ((p.z * inv).floor() as i64).clamp(i64::MIN + 1, i64::MAX - 1),
        );
        // Check home cell first.
        if let Some(&h) = head.get(&k) {
            let mut cur = h;
            while cur != u32::MAX {
                if verts[cur as usize].distance_squared(p) <= 1e-10 {
                    return cur;
                }
                cur = next[cur as usize];
            }
        }
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if dx == 0 && dy == 0 && dz == 0 {
                        continue;
                    }
                    if let Some(&h) = head.get(&(k.0 + dx, k.1 + dy, k.2 + dz)) {
                        let mut cur = h;
                        while cur != u32::MAX {
                            if verts[cur as usize].distance_squared(p) <= 1e-10 {
                                return cur;
                            }
                            cur = next[cur as usize];
                        }
                    }
                }
            }
        }
        let idx = verts.len() as u32;
        verts.push(p);
        let prev = head.insert(k, idx).unwrap_or(u32::MAX);
        next.push(prev);
        idx
    };

    for p in polys {
        let mut face = Vec::with_capacity(p.v.len());
        let mut face_uv = Vec::with_capacity(p.v.len());
        for v in &p.v {
            let vi = get_or_add_vert(v.p, &mut verts, &mut head, &mut next);
            if face.last().copied() != Some(vi) {
                face.push(vi);
                face_uv.push(v.uv);
            }
        }
        if face.len() > 1 && face.first() == face.last() {
            face.pop();
            face_uv.pop();
        }
        if face.len() >= 3 {
            faces.push(face);
            uvs.push(face_uv);
            if has_fm {
                face_materials.push(p.mat);
            }
        }
    }

    fix_t_junctions(&verts, &mut faces, &mut uvs);

    let mut out = Mesh {
        verts,
        faces,
        smooth,
        uvs,
        sculpt_mask: Vec::new(),
        face_materials,
        ..Default::default()
    };
    out.compact_face_materials();
    out.remove_loose();
    out
}

/// Compute CSG boolean operation (Union, Difference, Intersection) between two meshes.
pub fn boolean(a: &Mesh, b: &Mesh, op: BooleanOp) -> Result<Mesh, String> {
    const MAX_FACES: usize = 40_000;
    let has_fm = a.has_face_materials();
    let pa = mesh_to_polys(a, true);
    let pb = mesh_to_polys(b, false);

    if pa.is_empty() {
        return Ok(match op {
            BooleanOp::Union => {
                let mut m = b.clone();
                m.face_materials.clear();
                m
            }
            BooleanOp::Difference => a.clone(),
            BooleanOp::Intersection => Mesh::default(),
        });
    }
    if pb.is_empty() {
        return Ok(match op {
            BooleanOp::Union | BooleanOp::Difference => a.clone(),
            BooleanOp::Intersection => Mesh::default(),
        });
    }

    let Some(mut ba) = Bounds::of(&pa) else {
        return Ok(Mesh::default());
    };
    let Some(mut bb) = Bounds::of(&pb) else {
        return Ok(Mesh::default());
    };
    ba.expand(1e-3);
    bb.expand(1e-3);

    // Only skip BSP for wholly disjoint bounds. Removing individual faces
    // breaks classification for nested solids (the outer planes matter).
    if !ba.intersects(&bb) {
        return Ok(match op {
            BooleanOp::Union => {
                let mut m = a.clone();
                let old_nf = m.faces.len();
                m.append(b);
                if has_fm {
                    m.face_materials.truncate(old_nf);
                    m.face_materials.resize(m.faces.len(), 0);
                    m.compact_face_materials();
                } else {
                    m.face_materials.clear();
                }
                m
            }
            BooleanOp::Difference => a.clone(),
            BooleanOp::Intersection => Mesh::default(),
        });
    }
    let mut polys_a = pa;
    let mut polys_b = pb;
    if polys_a.len() + polys_b.len() > MAX_FACES {
        return Err(format!(
            "too many faces in intersection zone ({}); simplify meshes",
            polys_a.len() + polys_b.len()
        ));
    }

    let mut tree_a = BspTree::from_polys(&polys_a, ba, bb);
    let mut tree_b = BspTree::from_polys(&polys_b, bb, ba);

    let flip_all = |ps: &mut [Poly]| {
        for p in ps {
            p.flip();
        }
    };

    let flip_result = match op {
        BooleanOp::Union => {
            polys_a = tree_b.clip(polys_a);
            polys_b = tree_a.clip(polys_b);
            flip_all(&mut polys_b);
            polys_b = tree_a.clip(polys_b);
            flip_all(&mut polys_b);
            false
        }
        BooleanOp::Difference => {
            tree_a.invert();
            flip_all(&mut polys_a);
            polys_a = tree_b.clip(polys_a);
            polys_b = tree_a.clip(polys_b);
            flip_all(&mut polys_b);
            polys_b = tree_a.clip(polys_b);
            flip_all(&mut polys_b);
            true
        }
        BooleanOp::Intersection => {
            tree_a.invert();
            flip_all(&mut polys_a);
            polys_b = tree_a.clip(polys_b);
            tree_b.invert();
            flip_all(&mut polys_b);
            polys_a = tree_b.clip(polys_a);
            polys_b = tree_a.clip(polys_b);
            true
        }
    };

    polys_a.extend(polys_b);
    if flip_result {
        flip_all(&mut polys_a);
    }

    Ok(polys_to_mesh(&polys_a, a.smooth || b.smooth, has_fm))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;
    use std::collections::HashMap;

    fn signed_volume(m: &Mesh) -> f32 {
        m.triangles()
            .map(|[a, b, c]| {
                let (va, vb, vc) = (
                    m.verts[a as usize],
                    m.verts[b as usize],
                    m.verts[c as usize],
                );
                va.dot(vb.cross(vc)) / 6.0
            })
            .sum()
    }

    fn is_manifold_closed(m: &Mesh) -> bool {
        if m.faces.is_empty() || m.verts.is_empty() {
            return false;
        }
        let mut edge_count: HashMap<(u32, u32), usize> = HashMap::new();
        for f in &m.faces {
            let n = f.len();
            for i in 0..n {
                let a = f[i];
                let b = f[(i + 1) % n];
                if a == b {
                    return false;
                }
                *edge_count.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        // In a closed manifold surface, every edge has exactly 2 incident faces.
        edge_count.values().all(|&c| c == 2)
    }

    #[test]
    fn cube_difference_cuts_hole() {
        let a = primitives::cube(2.0); // cube [-1, 1]^3, volume = 8.0
        let mut b = primitives::cube(1.0); // cube [-0.5, 0.5]^3, volume = 1.0
        b.transform(glam::Mat4::from_translation(Vec3::new(0.0, 0.0, 0.0)));
        let diff = boolean(&a, &b, BooleanOp::Difference).expect("boolean difference");
        assert!(diff.faces.len() > 6);
        let vol = signed_volume(&diff);
        // Initial volume 8 - 1 = 7
        assert!((vol - 7.0).abs() < 0.1, "volume was {vol}, expected ~7.0");
        assert!(
            is_manifold_closed(&diff),
            "result should be a closed manifold"
        );
    }

    #[test]
    fn cube_union_combines() {
        let a = primitives::cube(1.0);
        let mut b = primitives::cube(1.0);
        b.transform(glam::Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0)));
        let u = boolean(&a, &b, BooleanOp::Union).expect("boolean union");
        let vol = signed_volume(&u);
        // Two 1x1x1 cubes overlapping by 0.5: 1 + 1 - 0.5 = 1.5
        assert!((vol - 1.5).abs() < 0.1, "volume was {vol}, expected ~1.5");
        assert!(is_manifold_closed(&u), "result should be a closed manifold");
    }

    #[test]
    fn cube_intersection_keeps_overlap() {
        let a = primitives::cube(1.0);
        let mut b = primitives::cube(1.0);
        b.transform(glam::Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0)));
        let inter = boolean(&a, &b, BooleanOp::Intersection).expect("boolean intersection");
        let vol = signed_volume(&inter);
        // Overlap of 0.5 x 1 x 1 = 0.5
        assert!((vol - 0.5).abs() < 0.1, "volume was {vol}, expected ~0.5");
        assert!(
            is_manifold_closed(&inter),
            "result should be a closed manifold"
        );
    }

    #[test]
    fn nested_solids_and_identical_surfaces() {
        let a = primitives::cube(2.0);
        let b = primitives::cube(1.0);
        for (op, expected) in [
            (BooleanOp::Union, 8.0),
            (BooleanOp::Intersection, 1.0),
            (BooleanOp::Difference, 7.0),
        ] {
            let m = boolean(&a, &b, op).unwrap();
            assert!(is_manifold_closed(&m), "{op:?}");
            assert!((signed_volume(&m) - expected).abs() < 1e-4);
        }
        for op in [BooleanOp::Union, BooleanOp::Intersection] {
            let m = boolean(&a, &a, op).unwrap();
            assert!(is_manifold_closed(&m));
            assert!((signed_volume(&m) - 8.0).abs() < 1e-4);
        }
        assert!(boolean(&a, &a, BooleanOp::Difference)
            .unwrap()
            .faces
            .is_empty());
    }

    #[test]
    fn oblique_cutter_is_closed_with_uvs() {
        let a = primitives::cube(2.0);
        let mut b = primitives::cube(1.5);
        b.transform(glam::Mat4::from_rotation_z(0.43));
        b.transform(glam::Mat4::from_translation(Vec3::new(0.7, 0.2, 0.3)));
        for op in BooleanOp::ALL {
            let result = boolean(&a, &b, op).unwrap();
            assert!(is_manifold_closed(&result), "{op:?}");
            assert!(result.verts.iter().all(|v| v.is_finite()));
            assert_eq!(result.faces.len(), result.uvs.len());
            assert!(result
                .faces
                .iter()
                .zip(&result.uvs)
                .all(|(f, u)| f.len() == u.len()));
        }
    }

    #[test]
    fn disjoint_meshes() {
        let a = primitives::cube(1.0);
        let mut b = primitives::cube(1.0);
        b.transform(glam::Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0)));

        let diff = boolean(&a, &b, BooleanOp::Difference).unwrap();
        assert_eq!(diff.faces.len(), a.faces.len());

        let inter = boolean(&a, &b, BooleanOp::Intersection).unwrap();
        assert!(inter.faces.is_empty());

        let u = boolean(&a, &b, BooleanOp::Union).unwrap();
        assert_eq!(u.faces.len(), a.faces.len() + b.faces.len());
    }

    #[test]
    fn high_poly_sphere_and_subdivided_cube_partitioned_bsp_stay_closed() {
        let sphere = primitives::uv_sphere(32, 20, 1.0);
        let mut cutter = primitives::cube(0.8);
        cutter.transform(glam::Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0)));
        let va = signed_volume(&sphere);
        let vb = signed_volume(&cutter);

        let diff = boolean(&sphere, &cutter, BooleanOp::Difference).unwrap();
        let uni = boolean(&sphere, &cutter, BooleanOp::Union).unwrap();
        let inter = boolean(&sphere, &cutter, BooleanOp::Intersection).unwrap();

        for (label, m) in [("diff", &diff), ("union", &uni), ("inter", &inter)] {
            assert!(is_manifold_closed(m), "sphere-cube {label} must stay closed manifold");
            assert_eq!(m.faces.len(), m.uvs.len(), "sphere-cube {label} UVs");
        }
        let (vd, vu, vi) = (signed_volume(&diff), signed_volume(&uni), signed_volume(&inter));
        assert!((vu + vi - (va + vb)).abs() < 0.02, "inclusion-exclusion failed: {vu} + {vi} vs {va} + {vb}");
        assert!((vd - (va - vi)).abs() < 0.02, "difference volume failed: {vd} vs {}", va - vi);

        // Subdivided cube triggers spatial partition planes AND coplanar face checks.
        let sub_a = primitives::cube(2.0).subdivide(false).subdivide(false);
        let sub_b = primitives::cube(1.0).subdivide(false);
        assert!(boolean(&sub_a, &sub_a, BooleanOp::Difference).unwrap().faces.is_empty());
        let nested_diff = boolean(&sub_a, &sub_b, BooleanOp::Difference).unwrap();
        assert!(is_manifold_closed(&nested_diff));
        assert!((signed_volume(&nested_diff) - 7.0).abs() < 0.02);
    }
}
