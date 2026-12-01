//! Binned-SAH BVH over a triangle soup. 32-byte nodes, leaves <= 4 tris, refit support.
use crate::math::*;
use rayon::prelude::*;

pub const LEAF_MAX: usize = 4;
const BINS: usize = 16;
const PAR_THRESHOLD: usize = 16384;

/// 32 bytes. Inner: left child = `left_first`, right = `left_first + 1`, count == 0.
/// Leaf: first triangle slot = `left_first`, count = number of triangles.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Node {
    pub bmin: [f32; 3],
    pub bmax: [f32; 3],
    pub left_first: u32,
    pub count: u32,
}
const _: () = assert!(std::mem::size_of::<Node>() == 32);

/// Triangle stored as v0 + two edges (36 bytes), in BVH leaf order.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Tri {
    pub v0: V3,
    pub e1: V3,
    pub e2: V3,
}

#[derive(Clone, Copy)]
pub struct Hit {
    pub t: f32,
    pub u: f32,
    pub v: f32,
    pub slot: u32,
}

pub struct Bvh {
    pub nodes: Vec<Node>,
    pub tris: Vec<Tri>,
    /// slot -> original triangle index
    pub prim: Vec<u32>,
}

#[derive(Clone, Copy)]
struct Aabb {
    min: V3,
    max: V3,
}
impl Aabb {
    const EMPTY: Aabb = Aabb { min: V3 { x: f32::INFINITY, y: f32::INFINITY, z: f32::INFINITY }, max: V3 { x: f32::NEG_INFINITY, y: f32::NEG_INFINITY, z: f32::NEG_INFINITY } };
    #[inline(always)]
    fn grow(&mut self, o: &Aabb) {
        self.min = self.min.min(o.min);
        self.max = self.max.max(o.max);
    }
    #[inline(always)]
    fn grow_p(&mut self, p: V3) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }
    #[inline(always)]
    fn area(&self) -> f32 {
        let d = self.max - self.min;
        if d.x < 0.0 {
            return 0.0;
        }
        2.0 * (d.x * d.y + d.y * d.z + d.z * d.x)
    }
}

struct Ctx<'a> {
    bounds: &'a [Aabb],
    cent: &'a [V3],
}

fn leaf_node(b: &Aabb, first: u32, count: u32) -> Node {
    Node { bmin: [b.min.x, b.min.y, b.min.z], bmax: [b.max.x, b.max.y, b.max.z], left_first: first, count }
}

/// Returns (node bounds, split index in `idx` (0<mid<n)) for idx.len() > LEAF_MAX.
fn find_split(ctx: &Ctx, idx: &mut [u32]) -> (Aabb, usize) {
    let n = idx.len();
    let mut nb = Aabb::EMPTY;
    let mut cb = Aabb::EMPTY;
    for &i in idx.iter() {
        nb.grow(&ctx.bounds[i as usize]);
        cb.grow_p(ctx.cent[i as usize]);
    }
    let ext = cb.max - cb.min;
    if ext.x <= 0.0 && ext.y <= 0.0 && ext.z <= 0.0 {
        return (nb, n / 2); // all centroids identical
    }
    let mut cnt = [[0u32; BINS]; 3];
    let mut bb = [[Aabb::EMPTY; BINS]; 3];
    let scale = [
        if ext.x > 0.0 { BINS as f32 / ext.x } else { 0.0 },
        if ext.y > 0.0 { BINS as f32 / ext.y } else { 0.0 },
        if ext.z > 0.0 { BINS as f32 / ext.z } else { 0.0 },
    ];
    for &i in idx.iter() {
        let c = ctx.cent[i as usize];
        let b = &ctx.bounds[i as usize];
        for a in 0..3 {
            let k = (((c[a] - cb.min[a]) * scale[a]) as usize).min(BINS - 1);
            cnt[a][k] += 1;
            bb[a][k].grow(b);
        }
    }
    let mut best_cost = f32::INFINITY;
    let mut best_axis = 0;
    let mut best_split = 0; // left = bins [0..=best_split]
    for a in 0..3 {
        if ext[a] <= 0.0 {
            continue;
        }
        let mut right_area = [0.0f32; BINS];
        let mut r = Aabb::EMPTY;
        let mut rc = 0u32;
        let mut right_cnt = [0u32; BINS];
        for k in (1..BINS).rev() {
            r.grow(&bb[a][k]);
            rc += cnt[a][k];
            right_area[k] = r.area();
            right_cnt[k] = rc;
        }
        let mut l = Aabb::EMPTY;
        let mut lc = 0u32;
        for k in 0..BINS - 1 {
            l.grow(&bb[a][k]);
            lc += cnt[a][k];
            if lc == 0 || right_cnt[k + 1] == 0 {
                continue;
            }
            let cost = lc as f32 * l.area() + right_cnt[k + 1] as f32 * right_area[k + 1];
            if cost < best_cost {
                best_cost = cost;
                best_axis = a;
                best_split = k;
            }
        }
    }
    if !best_cost.is_finite() {
        return (nb, n / 2);
    }
    // partition in place
    let (a, s) = (best_axis, scale[best_axis]);
    let mut i = 0usize;
    let mut j = n;
    while i < j {
        let c = ctx.cent[idx[i] as usize];
        let k = (((c[a] - cb.min[a]) * s) as usize).min(BINS - 1);
        if k <= best_split {
            i += 1;
        } else {
            j -= 1;
            idx.swap(i, j);
        }
    }
    if i == 0 || i == n {
        i = n / 2;
    }
    (nb, i)
}

fn build_seq(ctx: &Ctx, idx: &mut [u32], base: u32, nodes: &mut Vec<Node>, me: usize) {
    if idx.len() <= LEAF_MAX {
        let mut nb = Aabb::EMPTY;
        for &i in idx.iter() {
            nb.grow(&ctx.bounds[i as usize]);
        }
        nodes[me] = leaf_node(&nb, base, idx.len() as u32);
        return;
    }
    let (nb, mid) = find_split(ctx, idx);
    let l = nodes.len();
    nodes.push(Node::default());
    nodes.push(Node::default());
    nodes[me] = Node { bmin: [nb.min.x, nb.min.y, nb.min.z], bmax: [nb.max.x, nb.max.y, nb.max.z], left_first: l as u32, count: 0 };
    let (li, ri) = idx.split_at_mut(mid);
    build_seq(ctx, li, base, nodes, l);
    build_seq(ctx, ri, base + mid as u32, nodes, l + 1);
}

fn build_rec(ctx: &Ctx, idx: &mut [u32], base: u32) -> Vec<Node> {
    if idx.len() <= PAR_THRESHOLD {
        let mut v = Vec::with_capacity(idx.len() / 2 + 2);
        v.push(Node::default());
        build_seq(ctx, idx, base, &mut v, 0);
        return v;
    }
    let (_, mid) = find_split(ctx, idx);
    let (li, ri) = idx.split_at_mut(mid);
    let (mut l, mut r) = rayon::join(|| build_rec(ctx, li, base), || build_rec(ctx, ri, base + mid as u32));
    // relocate: L[0]->1, R[0]->2, L[i>=1]->i+2, R[i>=1]->i+L.len()+1
    let ll = l.len() as u32;
    let fix = |v: &mut Vec<Node>, off: u32| {
        for n in v.iter_mut() {
            if n.count == 0 {
                n.left_first += off;
            }
        }
    };
    fix(&mut l, 2);
    fix(&mut r, ll + 1);
    let mut pb = Aabb { min: v3(l[0].bmin[0], l[0].bmin[1], l[0].bmin[2]), max: v3(l[0].bmax[0], l[0].bmax[1], l[0].bmax[2]) };
    pb.grow(&Aabb { min: v3(r[0].bmin[0], r[0].bmin[1], r[0].bmin[2]), max: v3(r[0].bmax[0], r[0].bmax[1], r[0].bmax[2]) });
    let mut out = Vec::with_capacity(1 + l.len() + r.len());
    out.push(Node { bmin: [pb.min.x, pb.min.y, pb.min.z], bmax: [pb.max.x, pb.max.y, pb.max.z], left_first: 1, count: 0 });
    out.push(l[0]);
    out.push(r[0]);
    out.extend_from_slice(&l[1..]);
    out.extend_from_slice(&r[1..]);
    out
}

#[inline(always)]
fn fmin(a: f32, b: f32) -> f32 {
    if a < b { a } else { b } // plain minss (f32::min adds NaN handling)
}
#[inline(always)]
fn fmax(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

#[inline(always)]
fn box_t(n: &Node, o: V3, inv: V3, best: f32) -> f32 {
    let t1x = (n.bmin[0] - o.x) * inv.x;
    let t2x = (n.bmax[0] - o.x) * inv.x;
    let t1y = (n.bmin[1] - o.y) * inv.y;
    let t2y = (n.bmax[1] - o.y) * inv.y;
    let t1z = (n.bmin[2] - o.z) * inv.z;
    let t2z = (n.bmax[2] - o.z) * inv.z;
    let tnear = fmax(fmax(fmax(fmin(t1x, t2x), fmin(t1y, t2y)), fmin(t1z, t2z)), 0.0);
    let tfar = fmin(fmin(fmin(fmax(t1x, t2x), fmax(t1y, t2y)), fmax(t1z, t2z)), best);
    if tnear <= tfar {
        tnear
    } else {
        f32::INFINITY
    }
}

#[inline(always)]
fn tri_t(tr: &Tri, o: V3, d: V3, best: f32) -> Option<(f32, f32, f32)> {
    let p = d.cross(tr.e2);
    let det = tr.e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let tv = o - tr.v0;
    let u = tv.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = tv.cross(tr.e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = tr.e2.dot(q) * inv;
    if t > 0.0 && t < best {
        Some((t, u, v))
    } else {
        None
    }
}

impl Bvh {
    pub fn build(soup: &[[V3; 3]]) -> Bvh {
        let n = soup.len();
        assert!(n > 0);
        let bounds: Vec<Aabb> = soup
            .par_iter()
            .map(|t| {
                let mut b = Aabb::EMPTY;
                b.grow_p(t[0]);
                b.grow_p(t[1]);
                b.grow_p(t[2]);
                b
            })
            .collect();
        let cent: Vec<V3> = bounds.par_iter().map(|b| (b.min + b.max) * 0.5).collect();
        let mut idx: Vec<u32> = (0..n as u32).collect();
        let ctx = Ctx { bounds: &bounds, cent: &cent };
        let nodes = build_rec(&ctx, &mut idx, 0);
        let tris: Vec<Tri> = idx.par_iter().map(|&i| to_tri(&soup[i as usize])).collect();
        Bvh { nodes, tris, prim: idx }
    }

    /// Refit for animation: topology fixed, new vertex positions (original triangle order).
    pub fn refit(&mut self, soup: &[[V3; 3]]) {
        let prim = &self.prim;
        self.tris.par_iter_mut().enumerate().for_each(|(slot, t)| *t = to_tri(&soup[prim[slot] as usize]));
        // children always have a larger index than their parent -> reverse sweep.
        for i in (0..self.nodes.len()).rev() {
            let n = self.nodes[i];
            let mut b = Aabb::EMPTY;
            if n.count > 0 {
                for s in n.left_first..n.left_first + n.count {
                    let t = &self.tris[s as usize];
                    b.grow_p(t.v0);
                    b.grow_p(t.v0 + t.e1);
                    b.grow_p(t.v0 + t.e2);
                }
            } else {
                let (l, r) = (&self.nodes[n.left_first as usize], &self.nodes[n.left_first as usize + 1]);
                b.min = v3(l.bmin[0].min(r.bmin[0]), l.bmin[1].min(r.bmin[1]), l.bmin[2].min(r.bmin[2]));
                b.max = v3(l.bmax[0].max(r.bmax[0]), l.bmax[1].max(r.bmax[1]), l.bmax[2].max(r.bmax[2]));
            }
            let m = &mut self.nodes[i];
            m.bmin = [b.min.x, b.min.y, b.min.z];
            m.bmax = [b.max.x, b.max.y, b.max.z];
        }
    }

    pub fn closest(&self, o: V3, d: V3, tmax: f32) -> Option<Hit> {
        let inv = v3(1.0 / d.x, 1.0 / d.y, 1.0 / d.z);
        let mut best = tmax;
        let mut hit = None;
        if box_t(&self.nodes[0], o, inv, best) == f32::INFINITY {
            return None;
        }
        let mut stack = [0u32; 64];
        let mut sp = 0usize;
        let mut node = 0usize;
        loop {
            let n = unsafe { self.nodes.get_unchecked(node) };
            if n.count > 0 {
                for s in n.left_first..n.left_first + n.count {
                    if let Some((t, u, v)) = tri_t(unsafe { self.tris.get_unchecked(s as usize) }, o, d, best) {
                        best = t;
                        hit = Some(Hit { t, u, v, slot: s });
                    }
                }
            } else {
                let l = n.left_first as usize;
                let tl = box_t(unsafe { self.nodes.get_unchecked(l) }, o, inv, best);
                let tr = box_t(unsafe { self.nodes.get_unchecked(l + 1) }, o, inv, best);
                if tl < f32::INFINITY && tr < f32::INFINITY {
                    let (near, far) = if tl <= tr { (l, l + 1) } else { (l + 1, l) };
                    stack[sp] = far as u32;
                    sp += 1;
                    node = near;
                    continue;
                } else if tl < f32::INFINITY {
                    node = l;
                    continue;
                } else if tr < f32::INFINITY {
                    node = l + 1;
                    continue;
                }
            }
            if sp == 0 {
                break;
            }
            sp -= 1;
            node = stack[sp] as usize;
        }
        hit
    }

    pub fn occluded(&self, o: V3, d: V3, tmax: f32) -> bool {
        let inv = v3(1.0 / d.x, 1.0 / d.y, 1.0 / d.z);
        if box_t(&self.nodes[0], o, inv, tmax) == f32::INFINITY {
            return false;
        }
        let mut stack = [0u32; 64];
        let mut sp = 0usize;
        let mut node = 0usize;
        loop {
            let n = unsafe { self.nodes.get_unchecked(node) };
            if n.count > 0 {
                for s in n.left_first..n.left_first + n.count {
                    if tri_t(unsafe { self.tris.get_unchecked(s as usize) }, o, d, tmax).is_some() {
                        return true;
                    }
                }
            } else {
                let l = n.left_first as usize;
                let tl = box_t(unsafe { self.nodes.get_unchecked(l) }, o, inv, tmax);
                let tr = box_t(unsafe { self.nodes.get_unchecked(l + 1) }, o, inv, tmax);
                if tl < f32::INFINITY && tr < f32::INFINITY {
                    stack[sp] = (l + 1) as u32;
                    sp += 1;
                    node = l;
                    continue;
                } else if tl < f32::INFINITY {
                    node = l;
                    continue;
                } else if tr < f32::INFINITY {
                    node = l + 1;
                    continue;
                }
            }
            if sp == 0 {
                return false;
            }
            sp -= 1;
            node = stack[sp] as usize;
        }
    }

    pub fn bytes(&self) -> (usize, usize, usize) {
        (self.nodes.len() * 32, self.tris.len() * 36, self.prim.len() * 4)
    }

    /// (leaf count, avg tris per leaf, max depth, SAH cost normalised by root area (trav=1, isect=1))
    pub fn stats(&self) -> (usize, f64, usize, f64) {
        let mut leaves = 0usize;
        let mut tris = 0usize;
        let mut maxd = 0usize;
        let mut sah = 0.0f64;
        let area = |n: &Node| {
            let d = [n.bmax[0] - n.bmin[0], n.bmax[1] - n.bmin[1], n.bmax[2] - n.bmin[2]];
            2.0 * (d[0] * d[1] + d[1] * d[2] + d[2] * d[0]) as f64
        };
        let root = area(&self.nodes[0]);
        let mut st = vec![(0usize, 0usize)];
        while let Some((i, d)) = st.pop() {
            let n = &self.nodes[i];
            maxd = maxd.max(d);
            let a = area(n) / root;
            if n.count > 0 {
                leaves += 1;
                tris += n.count as usize;
                sah += a * n.count as f64;
            } else {
                sah += a;
                st.push((n.left_first as usize, d + 1));
                st.push((n.left_first as usize + 1, d + 1));
            }
        }
        (leaves, tris as f64 / leaves as f64, maxd, sah)
    }
}

fn to_tri(t: &[V3; 3]) -> Tri {
    Tri { v0: t[0], e1: t[1] - t[0], e2: t[2] - t[0] }
}

/// Brute-force reference used by tests.
pub fn brute_closest(soup: &[[V3; 3]], o: V3, d: V3) -> Option<(f32, u32)> {
    let mut best = f32::INFINITY;
    let mut id = None;
    for (i, t) in soup.iter().enumerate() {
        if let Some((tt, _, _)) = tri_t(&to_tri(t), o, d, best) {
            best = tt;
            id = Some((tt, i as u32));
        }
    }
    id
}
