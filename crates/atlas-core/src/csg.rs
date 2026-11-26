//! Constructive Solid Geometry (CSG) boolean operations between meshes:
//! Union, Difference (A - B), and Intersection.
//!
//! Ported from Unity's `Csg.cs`. Uses BSP trees without recursion to avoid
//! running out of stack space on memory-constrained devices (like mobile phones).
//! Meshes are expected to be closed / 2-manifold for clean results.

use crate::mesh::Mesh;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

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
}

impl Poly {
    #[inline]
    pub fn new(v: Vec<V>, plane: Pl) -> Self {
        Self { v, plane }
    }

    #[inline]
    pub fn flip(&mut self) {
        self.v.reverse();
        self.plane = self.plane.flip();
    }
}

#[derive(Default)]
struct BspNode {
    pub plane: Option<Pl>,
    pub front: Option<usize>,
    pub back: Option<usize>,
    pub polys: Vec<Poly>,
}

struct BspTree {
    pub nodes: Vec<BspNode>,
}

fn split_poly(
    pl: &Pl,
    p: Poly,
    coplanar_front: &mut Vec<Poly>,
    coplanar_back: &mut Vec<Poly>,
    front: &mut Vec<Poly>,
    back: &mut Vec<Poly>,
) {
    const COP: u8 = 0;
    const FRONT: u8 = 1;
    const BACK: u8 = 2;
    const SPAN: u8 = 3;

    let mut poly_type = 0;
    let n = p.v.len();
    let mut types = Vec::with_capacity(n);
    for v in &p.v {
        let t = pl.n.dot(v.p) - pl.w;
        let ty = if t < -EPS {
            BACK
        } else if t > EPS {
            FRONT
        } else {
            COP
        };
        poly_type |= ty;
        types.push(ty);
    }

    match poly_type {
        COP => {
            if pl.n.dot(p.plane.n) > 0.0 {
                coplanar_front.push(p);
            } else {
                coplanar_back.push(p);
            }
        }
        FRONT => front.push(p),
        BACK => back.push(p),
        _ => {
            let mut fv = Vec::new();
            let mut bv = Vec::new();
            for i in 0..n {
                let j = (i + 1) % n;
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
                front.push(Poly::new(fv, p.plane));
            }
            if bv.len() >= 3 {
                back.push(Poly::new(bv, p.plane));
            }
        }
    }
}

fn split_poly_for_node(
    pl: &Pl,
    p: Poly,
    coplanar: &mut Vec<Poly>,
    front: &mut Vec<Poly>,
    back: &mut Vec<Poly>,
) {
    const COP: u8 = 0;
    const FRONT: u8 = 1;
    const BACK: u8 = 2;
    const SPAN: u8 = 3;

    let mut poly_type = 0;
    let n = p.v.len();
    let mut types = Vec::with_capacity(n);
    for v in &p.v {
        let t = pl.n.dot(v.p) - pl.w;
        let ty = if t < -EPS {
            BACK
        } else if t > EPS {
            FRONT
        } else {
            COP
        };
        poly_type |= ty;
        types.push(ty);
    }

    match poly_type {
        COP => coplanar.push(p),
        FRONT => front.push(p),
        BACK => back.push(p),
        _ => {
            let mut fv = Vec::new();
            let mut bv = Vec::new();
            for i in 0..n {
                let j = (i + 1) % n;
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
                front.push(Poly::new(fv, p.plane));
            }
            if bv.len() >= 3 {
                back.push(Poly::new(bv, p.plane));
            }
        }
    }
}

fn choose_plane(list: &[Poly]) -> Pl {
    if list.len() < 16 {
        return list[0].plane;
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
            for v in &p.v {
                let t = pl.n.dot(v.p) - pl.w;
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
    best
}

impl BspTree {
    pub fn new(polys: Vec<Poly>) -> Self {
        let mut tree = Self {
            nodes: vec![BspNode::default()],
        };
        tree.build(0, polys);
        tree
    }

    pub fn build(&mut self, root_idx: usize, polys: Vec<Poly>) {
        let mut stack: Vec<(usize, Vec<Poly>)> = vec![(root_idx, polys)];
        while let Some((node_idx, list)) = stack.pop() {
            if list.is_empty() {
                continue;
            }
            if self.nodes[node_idx].plane.is_none() {
                self.nodes[node_idx].plane = Some(choose_plane(&list));
            }
            let plane = self.nodes[node_idx].plane.unwrap();
            let mut f = Vec::new();
            let mut b = Vec::new();
            for p in list {
                split_poly_for_node(&plane, p, &mut self.nodes[node_idx].polys, &mut f, &mut b);
            }
            if !f.is_empty() {
                let f_idx = match self.nodes[node_idx].front {
                    Some(idx) => idx,
                    None => {
                        let idx = self.nodes.len();
                        self.nodes.push(BspNode::default());
                        self.nodes[node_idx].front = Some(idx);
                        idx
                    }
                };
                stack.push((f_idx, f));
            }
            if !b.is_empty() {
                let b_idx = match self.nodes[node_idx].back {
                    Some(idx) => idx,
                    None => {
                        let idx = self.nodes.len();
                        self.nodes.push(BspNode::default());
                        self.nodes[node_idx].back = Some(idx);
                        idx
                    }
                };
                stack.push((b_idx, b));
            }
        }
    }

    pub fn invert(&mut self) {
        for n in &mut self.nodes {
            for p in &mut n.polys {
                p.flip();
            }
            if let Some(pl) = &mut n.plane {
                *pl = pl.flip();
            }
            std::mem::swap(&mut n.front, &mut n.back);
        }
    }

    pub fn clip(&self, polys: Vec<Poly>) -> Vec<Poly> {
        let mut output = Vec::new();
        let mut stack: Vec<(usize, Vec<Poly>)> = vec![(0, polys)];
        while let Some((node_idx, list)) = stack.pop() {
            let node = &self.nodes[node_idx];
            let Some(plane) = node.plane else {
                output.extend(list);
                continue;
            };
            let mut f = Vec::new();
            let mut b = Vec::new();
            for p in list {
                let mut cf = Vec::new();
                let mut cb = Vec::new();
                split_poly(&plane, p, &mut cf, &mut cb, &mut f, &mut b);
                f.extend(cf);
                b.extend(cb);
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

    pub fn clip_to(&mut self, other: &BspTree) {
        for n in &mut self.nodes {
            if !n.polys.is_empty() {
                let p = std::mem::take(&mut n.polys);
                n.polys = other.clip(p);
            }
        }
    }

    pub fn all_polys(&self) -> Vec<Poly> {
        let mut l = Vec::new();
        for n in &self.nodes {
            l.extend(n.polys.iter().cloned());
        }
        l
    }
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

fn mesh_to_polys(m: &Mesh) -> Vec<Poly> {
    let mut res = Vec::new();
    let has_uvs = !m.uvs.is_empty();
    for (fi, f) in m.faces.iter().enumerate() {
        if f.len() < 3 {
            continue;
        }
        for k in 1..f.len().saturating_sub(1) {
            let va = m.verts[f[0] as usize];
            let vb = m.verts[f[k] as usize];
            let vc = m.verts[f[k + 1] as usize];
            let n = (vb - va).cross(vc - va);
            if n.length_squared() < 1e-16 {
                continue;
            }
            let n = n.normalize();
            let u0 = if has_uvs {
                m.uv_corner(fi, 0)
            } else {
                Vec2::ZERO
            };
            let uk = if has_uvs {
                m.uv_corner(fi, k)
            } else {
                Vec2::ZERO
            };
            let uk1 = if has_uvs {
                m.uv_corner(fi, k + 1)
            } else {
                Vec2::ZERO
            };
            let a = V::new(va, u0);
            let b = V::new(vb, uk);
            let c = V::new(vc, uk1);
            let pl = Pl::new(n, n.dot(va));
            res.push(Poly::new(vec![a, b, c], pl));
        }
    }
    res
}

fn fix_t_junctions(verts: &[Vec3], faces: &mut [Vec<u32>], uvs: &mut [Vec<Vec2>]) {
    for _pass in 0..3 {
        let mut count: HashMap<(u32, u32), (u32, [u32; 2])> = HashMap::new();
        for f in faces.iter() {
            let flen = f.len();
            for k in 0..flen {
                let a = f[k];
                let b = f[(k + 1) % flen];
                let key = (a.min(b), a.max(b));
                let entry = count.entry(key).or_insert((0, [a, b]));
                entry.0 += 1;
            }
        }

        let mut open_v = HashSet::new();
        let mut total_len = 0.0f32;
        let mut open_edges = 0usize;
        for (&_key, &(c, [a, b])) in count.iter() {
            if c == 1 {
                open_v.insert(a);
                open_v.insert(b);
                total_len += verts[a as usize].distance(verts[b as usize]);
                open_edges += 1;
            }
        }
        if open_v.is_empty() {
            return;
        }

        let cell_size = (total_len / open_edges.max(1) as f32).max(1e-4);
        let cell_inv = 1.0 / cell_size;
        let mut grid: HashMap<(i32, i32, i32), Vec<u32>> = HashMap::new();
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
            let f = faces[fi].clone();
            let flen = f.len();
            let u = if fi < uvs.len() {
                uvs[fi].clone()
            } else {
                vec![Vec2::ZERO; flen]
            };
            let mut nf = Vec::with_capacity(flen * 2);
            let mut nu = Vec::with_capacity(flen * 2);

            for k in 0..flen {
                let a = f[k];
                let b = f[(k + 1) % flen];
                nf.push(a);
                nu.push(u.get(k).copied().unwrap_or(Vec2::ZERO));
                let key = (a.min(b), a.max(b));
                if count.get(&key).map(|x| x.0).unwrap_or(0) != 1 {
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
                let mut found: Vec<(f32, u32)> = Vec::new();
                for x in c0.0..=c1.0 {
                    for y in c0.1..=c1.1 {
                        for z in c0.2..=c1.2 {
                            if let Some(list) = grid.get(&(x, y, z)) {
                                for &v in list {
                                    if v == a || v == b {
                                        continue;
                                    }
                                    let pv = verts[v as usize];
                                    let t = (pv - pa).dot(d) / len2;
                                    if t <= 1e-4 || t >= 1.0 - 1e-4 {
                                        continue;
                                    }
                                    let proj = pa + d * t;
                                    if (proj - pv).length_squared() > len2 * 1e-8 + 1e-12 {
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
                found.sort_by(|p, q| p.0.partial_cmp(&q.0).unwrap());
                let ua = u.get(k).copied().unwrap_or(Vec2::ZERO);
                let ub = u.get((k + 1) % flen).copied().unwrap_or(Vec2::ZERO);
                for (t, v) in found {
                    nf.push(v);
                    nu.push(ua.lerp(ub, t));
                }
                changed = true;
            }

            if nf.len() != flen {
                faces[fi] = nf;
                if fi < uvs.len() {
                    uvs[fi] = nu;
                }
            }
        }
        if !changed {
            return;
        }
    }
}

fn polys_to_mesh(polys: &[Poly], smooth: bool) -> Mesh {
    if polys.is_empty() {
        return Mesh::default();
    }

    let mut verts: Vec<Vec3> = Vec::new();
    let mut faces: Vec<Vec<u32>> = Vec::new();
    let mut uvs: Vec<Vec<Vec2>> = Vec::new();

    let cell = 1e-5f32;
    let inv = 1.0 / cell;
    let mut grid: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::new();

    let get_or_add_vert =
        |p: Vec3, verts: &mut Vec<Vec3>, grid: &mut HashMap<(i64, i64, i64), Vec<u32>>| -> u32 {
            let k = (
                (p.x * inv).floor() as i64,
                (p.y * inv).floor() as i64,
                (p.z * inv).floor() as i64,
            );
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if let Some(list) = grid.get(&(k.0 + dx, k.1 + dy, k.2 + dz)) {
                            for &v_idx in list {
                                if verts[v_idx as usize].distance_squared(p) <= 1e-10 {
                                    return v_idx;
                                }
                            }
                        }
                    }
                }
            }
            let idx = verts.len() as u32;
            verts.push(p);
            grid.entry(k).or_default().push(idx);
            idx
        };

    for p in polys {
        let mut face = Vec::with_capacity(p.v.len());
        let mut face_uv = Vec::with_capacity(p.v.len());
        for v in &p.v {
            let vi = get_or_add_vert(v.p, &mut verts, &mut grid);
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
        }
    }

    fix_t_junctions(&verts, &mut faces, &mut uvs);

    let mut out = Mesh {
        verts,
        faces,
        smooth,
        uvs,
        sculpt_mask: Vec::new(),
        ..Default::default()
    };
    out.merge_by_distance(1e-5);
    out
}

/// Compute CSG boolean operation (Union, Difference, Intersection) between two meshes.
pub fn boolean(a: &Mesh, b: &Mesh, op: BooleanOp) -> Result<Mesh, String> {
    const MAX_FACES: usize = 40_000;
    let pa = mesh_to_polys(a);
    let pb = mesh_to_polys(b);

    if pa.is_empty() {
        return Ok(match op {
            BooleanOp::Union => b.clone(),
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
                m.append(b);
                m
            }
            BooleanOp::Difference => a.clone(),
            BooleanOp::Intersection => Mesh::default(),
        });
    }
    let na = pa;
    let nb = pb;
    if na.len() + nb.len() > MAX_FACES {
        return Err(format!(
            "too many faces in intersection zone ({}); simplify meshes",
            na.len() + nb.len()
        ));
    }

    let mut tree_a = BspTree::new(na);
    let mut tree_b = BspTree::new(nb);

    match op {
        BooleanOp::Union => {
            tree_a.clip_to(&tree_b);
            tree_b.clip_to(&tree_a);
            tree_b.invert();
            tree_b.clip_to(&tree_a);
            tree_b.invert();
            tree_a.build(0, tree_b.all_polys());
        }
        BooleanOp::Difference => {
            tree_a.invert();
            tree_a.clip_to(&tree_b);
            tree_b.clip_to(&tree_a);
            tree_b.invert();
            tree_b.clip_to(&tree_a);
            tree_b.invert();
            tree_a.build(0, tree_b.all_polys());
            tree_a.invert();
        }
        BooleanOp::Intersection => {
            tree_a.invert();
            tree_b.clip_to(&tree_a);
            tree_b.invert();
            tree_a.clip_to(&tree_b);
            tree_b.clip_to(&tree_a);
            tree_a.build(0, tree_b.all_polys());
            tree_a.invert();
        }
    }

    let all = tree_a.all_polys();

    Ok(polys_to_mesh(&all, a.smooth || b.smooth))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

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
}
