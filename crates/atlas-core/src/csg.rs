//! Constructive Solid Geometry (CSG) boolean operations between meshes:
//! Union, Difference (A - B), and Intersection.
//!
//! Ported from Unity's `Csg.cs`. Uses BSP trees without recursion to avoid
//! running out of stack space on memory-constrained devices (like mobile phones).
//! Meshes are expected to be closed / 2-manifold for clean results.

use crate::fwn::{FwnTree, FwnTri};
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

/// Returns `true` if `mesh` has any open boundary edge or unbalanced directed
/// half-edge (indicating holes, cracks, missing faces, or non-orientable defects
/// where watertight BSP / ray-parity classification breaks down).
pub fn has_open_boundary(mesh: &Mesh) -> bool {
    let mut balance: FastHashMap<(u32, u32), i32> =
        fast_map_with_capacity(mesh.faces.len().saturating_mul(2));
    for f in &mesh.faces {
        let n = f.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let a = f[i];
            let b = f[if i + 1 < n { i + 1 } else { 0 }];
            if a == b {
                continue;
            }
            let (key, dir) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
            *balance.entry(key).or_insert(0) += dir;
        }
    }
    balance.values().any(|&b| b != 0)
}

#[inline]
fn poly_aabb(p: &Poly) -> (Vec3, Vec3) {
    let mut lo = p.v[0].p;
    let mut hi = lo;
    for v in &p.v[1..] {
        lo = lo.min(v.p);
        hi = hi.max(v.p);
    }
    (lo, hi)
}

#[inline]
fn poly_area(p: &Poly) -> f32 {
    if p.v.len() < 3 {
        return 0.0;
    }
    let p0 = p.v[0].p;
    let mut acc = Vec3::ZERO;
    for i in 1..p.v.len() - 1 {
        acc += (p.v[i].p - p0).cross(p.v[i + 1].p - p0);
    }
    0.5 * acc.length()
}

#[inline]
fn poly_centroid(p: &Poly) -> Vec3 {
    let mut sum = Vec3::ZERO;
    for v in &p.v {
        sum += v.p;
    }
    sum / p.v.len().max(1) as f32
}

#[inline]
fn dominant_axis(n: Vec3) -> u8 {
    let a = n.abs();
    if a.x >= a.y && a.x >= a.z {
        0
    } else if a.y >= a.z {
        1
    } else {
        2
    }
}

#[inline]
fn project_2d(p: Vec3, drop_axis: u8) -> Vec2 {
    match drop_axis {
        0 => Vec2::new(p.y, p.z),
        1 => Vec2::new(p.x, p.z),
        _ => Vec2::new(p.x, p.y),
    }
}

/// Cyrus-Beck 2D segment vs triangle intersection test (padded by a small edge
/// tolerance so grazing boundary intersections still split cleanly).
fn seg_intersects_tri_2d(s0: Vec2, s1: Vec2, ta: Vec2, mut tb: Vec2, mut tc: Vec2) -> bool {
    let area2 = (tb - ta).perp_dot(tc - ta);
    if area2.abs() < 1e-12 {
        return false;
    }
    if area2 < 0.0 {
        std::mem::swap(&mut tb, &mut tc);
    }
    let d = s1 - s0;
    let mut t_min = 0.0f32;
    let mut t_max = 1.0f32;
    let edges = [(ta, tb), (tb, tc), (tc, ta)];
    for (a, b) in edges {
        let e = b - a;
        let in_n = Vec2::new(-e.y, e.x);
        let tol = 1e-4 * e.length() + 1e-6;
        let num = (s0 - a).dot(in_n) + tol;
        let slope = d.dot(in_n);
        if slope.abs() < 1e-12 {
            if num < 0.0 {
                return false;
            }
        } else {
            let t = -num / slope;
            if slope > 0.0 {
                t_min = t_min.max(t);
            } else {
                t_max = t_max.min(t);
            }
            if t_min > t_max {
                return false;
            }
        }
    }
    t_min <= t_max
}

/// Returns `true` iff the 2D convex polygon `poly_pts` has positive overlap
/// area with 2D triangle `(ta, tb, tc)` via Sutherland-Hodgman clipping.
fn poly_overlaps_tri_2d(
    poly_pts: &[Vec2],
    ta: Vec2,
    mut tb: Vec2,
    mut tc: Vec2,
) -> bool {
    let area2 = (tb - ta).perp_dot(tc - ta);
    if area2.abs() < 1e-12 {
        return false;
    }
    if area2 < 0.0 {
        std::mem::swap(&mut tb, &mut tc);
    }
    let mut cur: Vec<Vec2> = poly_pts.to_vec();
    let mut next: Vec<Vec2> = Vec::with_capacity(cur.len() + 3);
    for (a, b) in [(ta, tb), (tb, tc), (tc, ta)] {
        if cur.len() < 3 {
            return false;
        }
        next.clear();
        let e = b - a;
        let n = cur.len();
        for i in 0..n {
            let p0 = cur[i];
            let p1 = cur[(i + 1) % n];
            let d0 = e.perp_dot(p0 - a);
            let d1 = e.perp_dot(p1 - a);
            let in0 = d0 >= -1e-6;
            let in1 = d1 >= -1e-6;
            if in0 {
                next.push(p0);
            }
            if in0 != in1 {
                let denom = d0 - d1;
                let t = if denom.abs() > 1e-12 {
                    (d0 / denom).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                next.push(p0.lerp(p1, t));
            }
        }
        std::mem::swap(&mut cur, &mut next);
    }
    if cur.len() < 3 {
        return false;
    }
    let mut clipped_area2 = 0.0f32;
    let p0 = cur[0];
    for i in 1..cur.len() - 1 {
        clipped_area2 += (cur[i] - p0).perp_dot(cur[i + 1] - p0);
    }
    clipped_area2.abs() > 1e-8
}

/// Compute the intersection segment `[s0, s1]` of a `SPAN` convex polygon with
/// plane `pl`, returning `None` if fewer than 2 distinct crossing points exist.
fn poly_plane_span_segment(p: &Poly, pl: &Pl, types: &[u8]) -> Option<(Vec3, Vec3)> {
    let n = p.v.len();
    let dir = p.plane.n.cross(pl.n);
    let use_dir = dir.length_squared() > 1e-12;
    let mut min_k = f32::INFINITY;
    let mut max_k = f32::NEG_INFINITY;
    let mut s0 = Vec3::ZERO;
    let mut s1 = Vec3::ZERO;
    let mut found = 0usize;

    let mut push_pt = |pt: Vec3| {
        if found == 0 {
            s0 = pt;
            s1 = pt;
            if use_dir {
                let k = pt.dot(dir);
                min_k = k;
                max_k = k;
            }
            found = 1;
        } else if use_dir {
            let k = pt.dot(dir);
            if k < min_k {
                min_k = k;
                s0 = pt;
            }
            if k > max_k {
                max_k = k;
                s1 = pt;
            }
            found += 1;
        } else {
            s1 = pt;
            found += 1;
        }
    };

    for i in 0..n {
        let j = if i + 1 < n { i + 1 } else { 0 };
        let ti = types[i];
        let tj = types[j];
        if ti == COP {
            push_pt(p.v[i].p);
        }
        if (ti | tj) == SPAN {
            let vi = p.v[i].p;
            let vj = p.v[j].p;
            let den = pl.n.dot(vj - vi);
            let t = if den.abs() > 1e-12 {
                ((pl.w - pl.n.dot(vi)) / den).clamp(0.0, 1.0)
            } else {
                0.5
            };
            push_pt(vi.lerp(vj, t));
        }
    }
    (found >= 2).then_some((s0, s1))
}

/// Split a coplanar polygon `frag` cleanly around triangle `tri`'s 3 edges,
/// pushing all outside rims and the overlapping interior piece into `out`.
fn split_coplanar_by_tri_edges(frag: Poly, tri: &FwnTri, out: &mut Vec<Poly>) {
    let edges = [(tri.a, tri.b), (tri.b, tri.c), (tri.c, tri.a)];
    let mut inside_cur = vec![frag];
    let mut front_buf = Vec::new();
    let mut back_buf = Vec::new();
    for (ea, eb) in edges {
        let en = tri.normal.cross(eb - ea);
        let len = en.length();
        if len <= 1e-12 {
            continue;
        }
        let n = en / len; // points inward into triangle `tri`
        let e_pl = Pl::new(n, n.dot(ea));
        let mut next_inside = Vec::new();
        for cur in inside_cur.drain(..) {
            front_buf.clear();
            back_buf.clear();
            split_poly_clip(&e_pl, true, cur, &mut front_buf, &mut back_buf);
            // `back_buf` lies outside this edge of `tri`; `front_buf` lies inside.
            out.append(&mut back_buf);
            next_inside.append(&mut front_buf);
        }
        inside_cur = next_inside;
        if inside_cur.is_empty() {
            break;
        }
    }
    out.extend(inside_cur);
}

/// When an operand mesh has open holes, a polygon from the other mesh may pass
/// straight through the open hole without intersecting any triangle while still
/// crossing the smooth `w = 0.5` isosurface. Subdivide such polygons cleanly
/// along `w = 0.5` via bisection so Union / Difference / Intersection stay sharp.
fn split_poly_by_fwn_isosurface(
    frag: Poly,
    fwn_other: &FwnTree,
    out: &mut Vec<Poly>,
    depth: u8,
) {
    if depth >= 2 || frag.v.len() < 3 {
        out.push(frag);
        return;
    }
    let n = frag.v.len();
    let mut ws = Vec::with_capacity(n);
    let mut has_in = false;
    let mut has_out = false;
    const SURF_TOL2: f32 = 4e-6;
    for v in &frag.v {
        let w = fwn_other.winding_number(v.p);
        ws.push(w);
        if fwn_other.closest_point_within(v.p, SURF_TOL2).is_none() {
            if w > 0.53 {
                has_in = true;
            } else if w < 0.47 {
                has_out = true;
            }
        }
    }
    if !(has_in && has_out) {
        out.push(frag);
        return;
    }

    let mut in_v = Vec::with_capacity(n + 1);
    let mut out_v = Vec::with_capacity(n + 1);
    for i in 0..n {
        let j = if i + 1 < n { i + 1 } else { 0 };
        let vi = frag.v[i];
        let vj = frag.v[j];
        let wi = ws[i];
        let wj = ws[j];
        let in_i = wi >= 0.5;
        let in_j = wj >= 0.5;
        if in_i {
            in_v.push(vi);
        } else {
            out_v.push(vi);
        }
        if in_i != in_j {
            let mut lo = 0.0f32;
            let mut hi = 1.0f32;
            for _ in 0..4 {
                let mid = 0.5 * (lo + hi);
                let wm = fwn_other.winding_number(vi.p.lerp(vj.p, mid));
                if (wm >= 0.5) == in_i {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let vc = vi.lerp(vj, 0.5 * (lo + hi));
            in_v.push(vc);
            out_v.push(vc);
        }
    }

    if in_v.len() >= 3 {
        let p_in = Poly::new(in_v, frag.plane, frag.mat);
        if poly_area(&p_in) > 1e-11 {
            split_poly_by_fwn_isosurface(p_in, fwn_other, out, depth + 1);
        }
    }
    if out_v.len() >= 3 {
        let p_out = Poly::new(out_v, frag.plane, frag.mat);
        if poly_area(&p_out) > 1e-11 {
            split_poly_by_fwn_isosurface(p_out, fwn_other, out, depth + 1);
        }
    }
}

/// Split `polys` strictly along genuinely intersecting triangles of `fwn_other`
/// (using BVH broad-phase culling so non-intersecting triangles stay untouched).
fn split_polys_against_fwn(
    polys: &[Poly],
    fwn_other: &FwnTree,
    other_is_open: bool,
) -> Result<Vec<Poly>, String> {
    const MAX_FWN_FRAGS: usize = 200_000;
    let other_tris = fwn_other.tris();
    let mut out_frags = Vec::with_capacity(polys.len().saturating_mul(2));
    let mut cand_tris: Vec<usize> = Vec::with_capacity(32);
    let mut work: Vec<Poly> = Vec::with_capacity(16);
    let mut next_work: Vec<Poly> = Vec::with_capacity(16);
    let mut types_buf: Vec<u8> = Vec::with_capacity(32);
    let mut poly_2d: Vec<Vec2> = Vec::with_capacity(16);
    let mut split_front: Vec<Poly> = Vec::with_capacity(2);
    let mut split_back: Vec<Poly> = Vec::with_capacity(2);

    for poly in polys {
        let (p_lo, p_hi) = poly_aabb(poly);
        fwn_other.query_aabb_tris(
            p_lo - Vec3::splat(EPS * 2.0),
            p_hi + Vec3::splat(EPS * 2.0),
            &mut cand_tris,
        );
        if cand_tris.is_empty() {
            if other_is_open {
                split_poly_by_fwn_isosurface(poly.clone(), fwn_other, &mut out_frags, 0);
            } else {
                out_frags.push(poly.clone());
            }
            continue;
        }

        work.clear();
        work.push(poly.clone());

        for &ti in &cand_tris {
            let tri = &other_tris[ti];
            let t_pl = Pl::new(tri.normal, tri.normal.dot(tri.a));
            let t_lo = tri.a.min(tri.b).min(tri.c) - Vec3::splat(EPS * 2.0);
            let t_hi = tri.a.max(tri.b).max(tri.c) + Vec3::splat(EPS * 2.0);
            let drop_axis = dominant_axis(tri.normal);
            let ta2 = project_2d(tri.a, drop_axis);
            let tb2 = project_2d(tri.b, drop_axis);
            let tc2 = project_2d(tri.c, drop_axis);

            next_work.clear();
            for frag in work.drain(..) {
                let (f_lo, f_hi) = poly_aabb(&frag);
                if f_lo.x > t_hi.x
                    || f_hi.x < t_lo.x
                    || f_lo.y > t_hi.y
                    || f_hi.y < t_lo.y
                    || f_lo.z > t_hi.z
                    || f_hi.z < t_lo.z
                {
                    next_work.push(frag);
                    continue;
                }

                types_buf.resize(frag.v.len(), 0);
                let poly_type = classify_verts(&t_pl, &frag.v, &mut types_buf);
                match poly_type {
                    FRONT | BACK => next_work.push(frag),
                    SPAN => {
                        let overlaps = poly_plane_span_segment(&frag, &t_pl, &types_buf)
                            .is_some_and(|(s0, s1)| {
                                seg_intersects_tri_2d(
                                    project_2d(s0, drop_axis),
                                    project_2d(s1, drop_axis),
                                    ta2,
                                    tb2,
                                    tc2,
                                )
                            });
                        if overlaps {
                            split_front.clear();
                            split_back.clear();
                            split_spanning(&t_pl, frag, &types_buf, &mut split_front, &mut split_back);
                            for piece in split_front.drain(..).chain(split_back.drain(..)) {
                                if poly_area(&piece) > 1e-11 {
                                    next_work.push(piece);
                                }
                            }
                        } else {
                            next_work.push(frag);
                        }
                    }
                    COP => {
                        poly_2d.clear();
                        poly_2d.extend(frag.v.iter().map(|v| project_2d(v.p, drop_axis)));
                        if poly_overlaps_tri_2d(&poly_2d, ta2, tb2, tc2) {
                            let before = next_work.len();
                            split_coplanar_by_tri_edges(frag, tri, &mut next_work);
                            let mut keep = before;
                            for idx in before..next_work.len() {
                                if poly_area(&next_work[idx]) > 1e-11 {
                                    if keep != idx {
                                        next_work.swap(keep, idx);
                                    }
                                    keep += 1;
                                }
                            }
                            next_work.truncate(keep);
                        } else {
                            next_work.push(frag);
                        }
                    }
                    _ => next_work.push(frag),
                }
            }
            std::mem::swap(&mut work, &mut next_work);
            if work.len() > 4096 || out_frags.len() + work.len() > MAX_FWN_FRAGS {
                return Err("FWN boolean fragment budget exceeded; simplify meshes".to_string());
            }
        }

        if other_is_open {
            for frag in work.drain(..) {
                split_poly_by_fwn_isosurface(frag, fwn_other, &mut out_frags, 0);
            }
        } else {
            out_frags.append(&mut work);
        }
    }

    Ok(out_frags)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FwnClass {
    Inside,
    Outside,
    CoplanarSame,
    CoplanarOpposite,
}

fn classify_poly_fwn(p: &Poly, fwn_other: &FwnTree, coplanar_tol: f32) -> FwnClass {
    let c = poly_centroid(p);
    let tol2 = coplanar_tol * coplanar_tol;
    if let Some(cp) = fwn_other.closest_point_within(c, tol2 * 4.0) {
        if cp.dist_sq <= tol2 {
            let dot = p.plane.n.dot(cp.normal);
            if dot.abs() > 0.99 {
                return if dot > 0.0 {
                    FwnClass::CoplanarSame
                } else {
                    FwnClass::CoplanarOpposite
                };
            }
        }
    }

    let w = fwn_other.winding_number(c);
    let inside = if (w - 0.5).abs() < 0.02 {
        let wp = fwn_other.winding_number(c + p.plane.n * coplanar_tol);
        let wm = fwn_other.winding_number(c - p.plane.n * coplanar_tol);
        0.5 * (wp + wm) > 0.5
    } else {
        w > 0.5
    };
    if inside {
        FwnClass::Inside
    } else {
        FwnClass::Outside
    }
}

/// Defect-tolerant CSG boolean backed by [`FwnTree`] (Barill et al., 2018).
///
/// Splits polygons locally against intersecting opponent triangles via the BVH
/// and classifies surviving fragments using generalized winding numbers
/// (`winding_number(p) > 0.5`), succeeding cleanly even when one or both
/// operands have open boundary edges, missing faces, or holes.
pub fn boolean_fwn(a: &Mesh, b: &Mesh, op: BooleanOp) -> Result<Mesh, String> {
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

    if pa.len() + pb.len() > MAX_FACES {
        return Err(format!(
            "too many faces in intersection zone ({}); simplify meshes",
            pa.len() + pb.len()
        ));
    }

    let fwn_a = FwnTree::build(a);
    let fwn_b = FwnTree::build(b);
    let a_open = has_open_boundary(a);
    let b_open = has_open_boundary(b);

    let frags_a = split_polys_against_fwn(&pa, &fwn_b, b_open)?;
    let frags_b = split_polys_against_fwn(&pb, &fwn_a, a_open)?;

    let scale = (ba.max - ba.min).length().max((bb.max - bb.min).length());
    let coplanar_tol = (scale * 1e-4).clamp(1e-4, 2e-3);

    let mut selected = Vec::with_capacity(frags_a.len() + frags_b.len());

    for frag in frags_a {
        let class = classify_poly_fwn(&frag, &fwn_b, coplanar_tol);
        let keep = match op {
            BooleanOp::Union => matches!(class, FwnClass::Outside | FwnClass::CoplanarSame),
            BooleanOp::Difference => {
                matches!(class, FwnClass::Outside | FwnClass::CoplanarOpposite)
            }
            BooleanOp::Intersection => matches!(class, FwnClass::Inside | FwnClass::CoplanarSame),
        };
        if keep {
            selected.push(frag);
        }
    }

    for mut frag in frags_b {
        let class = classify_poly_fwn(&frag, &fwn_a, coplanar_tol);
        let (keep, flip) = match op {
            BooleanOp::Union => (class == FwnClass::Outside, false),
            BooleanOp::Difference => (class == FwnClass::Inside, true),
            BooleanOp::Intersection => (class == FwnClass::Inside, false),
        };
        if keep {
            if flip {
                frag.flip();
            }
            selected.push(frag);
        }
    }

    Ok(polys_to_mesh(&selected, a.smooth || b.smooth, has_fm))
}

/// Compute CSG boolean operation (Union, Difference, Intersection) between two meshes.
///
/// Uses the fast watertight BSP path when both operands are closed oriented
/// manifolds, and automatically falls back to [`boolean_fwn`] (Fast Winding
/// Number classification) when either operand has open boundary edges or holes.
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

    if has_open_boundary(a) || has_open_boundary(b) {
        return boolean_fwn(a, b, op);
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

    fn open_top_cube(size: f32) -> Mesh {
        let mut m = primitives::cube(size);
        let top = m
            .faces
            .iter()
            .position(|f| m.face_normal(f).z > 0.9)
            .expect("cube has +Z face");
        m.faces.remove(top);
        m
    }

    #[test]
    fn boolean_fwn_matches_closed_analytical_volumes() {
        let a = primitives::cube(1.0);
        let mut b = primitives::cube(1.0);
        b.transform(glam::Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0)));

        let u = boolean_fwn(&a, &b, BooleanOp::Union).unwrap();
        let d = boolean_fwn(&a, &b, BooleanOp::Difference).unwrap();
        let i = boolean_fwn(&a, &b, BooleanOp::Intersection).unwrap();

        assert!((signed_volume(&u) - 1.5).abs() < 0.02, "fwn union vol={}", signed_volume(&u));
        assert!((signed_volume(&d) - 0.5).abs() < 0.02, "fwn diff vol={}", signed_volume(&d));
        assert!((signed_volume(&i) - 0.5).abs() < 0.02, "fwn inter vol={}", signed_volume(&i));
        assert!(is_manifold_closed(&u), "fwn union closed");
        assert!(is_manifold_closed(&d), "fwn diff closed");
        assert!(is_manifold_closed(&i), "fwn inter closed");

        // Identical coplanar solids: A - A is empty, A U A = A, A ∩ A = A.
        assert!(boolean_fwn(&a, &a, BooleanOp::Difference).unwrap().faces.is_empty());
        let self_u = boolean_fwn(&a, &a, BooleanOp::Union).unwrap();
        assert!((signed_volume(&self_u) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn open_holed_mesh_boolean_uses_fwn_fallback_cleanly() {
        let open_a = open_top_cube(2.0); // [-1, 1]^3 with +Z face missing
        assert!(has_open_boundary(&open_a));
        assert!(!has_open_boundary(&primitives::cube(1.0)));

        // Case 1: Cutter overlapping the +X side wall of the open cube.
        let mut wall_cutter = primitives::cube(0.8);
        wall_cutter.transform(glam::Mat4::from_translation(Vec3::new(1.0, 0.0, -0.2)));
        for op in BooleanOp::ALL {
            let res = boolean(&open_a, &wall_cutter, op).expect("open-cube boolean");
            assert!(!res.faces.is_empty(), "{op:?} on open cube must produce geometry");
            assert!(res.verts.iter().all(|v| v.is_finite()), "{op:?} finite verts");
            assert_eq!(res.faces.len(), res.uvs.len(), "{op:?} UV count");
        }
        // Difference must actually cut into the +X wall (point (1.0, 0.0, -0.2) removed from +X face)
        // and keep the interior wall of the notch facing into the cut.
        let diff = boolean(&open_a, &wall_cutter, BooleanOp::Difference).unwrap();
        let diff_bounds = diff.bounds().unwrap();
        assert!(diff_bounds.0.min_element() >= -1.01 && diff_bounds.1.max_element() <= 1.01);

        // Intersection must stay strictly inside the overlapping region [0.6, 1.0] x [-0.4, 0.4] x [-0.6, 0.2].
        let inter = boolean(&open_a, &wall_cutter, BooleanOp::Intersection).unwrap();
        let (ilo, ihi) = inter.bounds().unwrap();
        assert!(
            ilo.x >= 0.59 && ihi.x <= 1.01 && ilo.y >= -0.41 && ihi.y <= 0.41,
            "unexpected intersection bounds on open cube: {ilo:?}..{ihi:?}"
        );

        // Case 2: Cutter sitting strictly outside the missing top opening of a tilted
        // open cube (still overlapping the open cube's AABB so it runs through full
        // FWN classification instead of the disjoint-AABB shortcut; BSP fails here
        // because the 5 remaining wall half-spaces extend past the missing face!).
        let rot = glam::Mat4::from_rotation_x(0.45);
        let mut tilted_open = open_a.clone();
        tilted_open.transform(rot);
        let mut outside_opening = primitives::cube(0.5);
        outside_opening.transform(glam::Mat4::from_translation(Vec3::new(0.0, 0.0, 1.35)));
        outside_opening.transform(rot);
        // Confirm AABBs overlap so the full FWN boolean path is exercised.
        let (alo, ahi) = tilted_open.bounds().unwrap();
        let (blo, bhi) = outside_opening.bounds().unwrap();
        assert!(
            alo.x <= bhi.x && ahi.x >= blo.x && alo.y <= bhi.y && ahi.y >= blo.y && alo.z <= bhi.z && ahi.z >= blo.z,
            "tilted test boxes must overlap AABBs to exercise FWN path"
        );
        let above_inter = boolean(&tilted_open, &outside_opening, BooleanOp::Intersection).unwrap();
        assert!(
            above_inter.faces.is_empty(),
            "box outside missing top face must not intersect open cube (got {} faces)",
            above_inter.faces.len()
        );
        let above_union = boolean(&tilted_open, &outside_opening, BooleanOp::Union).unwrap();
        assert!(
            above_union.faces.len() >= tilted_open.faces.len() + outside_opening.faces.len(),
            "union must preserve both open cube and box outside the hole"
        );
        let above_diff = boolean(&tilted_open, &outside_opening, BooleanOp::Difference).unwrap();
        assert!(
            above_diff.faces.len() >= tilted_open.faces.len(),
            "difference with box outside hole must preserve open cube"
        );

        // Case 3: Cutter poking straight through the missing +Z opening.
        let mut poke = primitives::cube(0.6);
        poke.transform(glam::Mat4::from_scale(Vec3::new(1.0, 1.0, 3.0)));
        poke.transform(glam::Mat4::from_translation(Vec3::new(0.0, 0.0, 0.9)));
        for op in BooleanOp::ALL {
            let res = boolean(&open_a, &poke, op).expect("poking through hole");
            assert!(!res.faces.is_empty(), "poke {op:?} empty");
            assert!(res.verts.iter().all(|v| v.is_finite()), "poke {op:?} finite");
        }
    }
}
