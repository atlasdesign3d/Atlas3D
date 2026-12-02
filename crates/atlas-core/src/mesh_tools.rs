//! Modeling tools: bevel, loop cut, knife, connect, dissolve, bridge, hole filling,
//! edge loops and edge rings. Ported from ATLAS 3D (Unity).

use crate::mesh::{ekey, fast_map_with_capacity, fast_set_with_capacity, FastHashMap, FastHashSet, Mesh};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Parameters controlling bevel width, subdivision smoothness, profile shaping,
/// and overlap clamping.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BevelParams {
    pub width: f32,
    pub segments: u32,
    pub profile: f32,
    pub clamp_overlap: bool,
}

impl Default for BevelParams {
    fn default() -> Self {
        Self {
            width: 0.1,
            segments: 1,
            profile: 0.5,
            clamp_overlap: true,
        }
    }
}

/// Canonical edge key with smaller vertex index first.
#[inline]
pub fn edge_key(a: u32, b: u32) -> (u32, u32) {
    ekey(a, b)
}

/// Fast internal edge-to-faces map.
fn edge_faces_fast(mesh: &Mesh) -> FastHashMap<(u32, u32), Vec<usize>> {
    let est = mesh.faces.len().saturating_mul(2).max(mesh.verts.len());
    let mut ef: FastHashMap<(u32, u32), Vec<usize>> = fast_map_with_capacity(est);
    for (fi, f) in mesh.faces.iter().enumerate() {
        let n = f.len();
        if n == 0 {
            continue;
        }
        for k in 0..n {
            let next = if k + 1 < n { f[k + 1] } else { f[0] };
            ef.entry(edge_key(f[k], next)).or_default().push(fi);
        }
    }
    ef
}

/// Map each edge to the indices of the faces that contain it.
pub fn edge_faces(mesh: &Mesh) -> HashMap<(u32, u32), Vec<usize>> {
    let est = mesh.faces.len().saturating_mul(2).max(mesh.verts.len());
    let mut ef: HashMap<(u32, u32), Vec<usize>> = HashMap::with_capacity(est);
    for (fi, f) in mesh.faces.iter().enumerate() {
        let n = f.len();
        if n == 0 {
            continue;
        }
        for k in 0..n {
            let next = if k + 1 < n { f[k + 1] } else { f[0] };
            ef.entry(edge_key(f[k], next)).or_default().push(fi);
        }
    }
    ef
}

/// Neighboring vertices connected by an edge.
pub fn neighbors(mesh: &Mesh) -> HashMap<u32, Vec<u32>> {
    let mut nb: HashMap<u32, Vec<u32>> = HashMap::with_capacity(mesh.verts.len());
    for f in &mesh.faces {
        let n = f.len();
        if n == 0 {
            continue;
        }
        for k in 0..n {
            let a = f[k];
            let b = f[if k + 1 < n { k + 1 } else { 0 }];
            let entry_a = nb.entry(a).or_default();
            if !entry_a.contains(&b) {
                entry_a.push(b);
            }
            let entry_b = nb.entry(b).or_default();
            if !entry_b.contains(&a) {
                entry_b.push(a);
            }
        }
    }
    nb
}

/// Index of vertex `v` in face `f`, if present.
#[inline]
pub fn corner_of(f: &[u32], v: u32) -> Option<usize> {
    f.iter().position(|&x| x == v)
}

/// The other face that shares edge `e`, other than `not_face`.
#[inline]
fn other_face_fast(
    ef: &FastHashMap<(u32, u32), Vec<usize>>,
    e: (u32, u32),
    not_face: usize,
) -> Option<usize> {
    let l = ef.get(&e)?;
    l.iter().copied().find(|&f| f != not_face)
}

/// The opposite edge in a quad across from edge `(a, b)`.
#[inline]
pub fn opposite_edge(f: &[u32], a: u32, b: u32) -> Option<(u32, u32)> {
    if f.len() != 4 {
        return None;
    }
    let ka = corner_of(f, a)?;
    let kb = corner_of(f, b)?;
    let mut rest = [0u32; 2];
    let mut count = 0usize;
    for (k, &v) in f.iter().enumerate() {
        if k != ka && k != kb {
            if count == 2 {
                return None;
            }
            rest[count] = v;
            count += 1;
        }
    }
    if count == 2 {
        Some(edge_key(rest[0], rest[1]))
    } else {
        None
    }
}

fn ring_with_ef(
    mesh: &Mesh,
    ef: &FastHashMap<(u32, u32), Vec<usize>>,
    start: (u32, u32),
) -> Vec<(u32, u32)> {
    let mut res = vec![start];
    let mut seen: FastHashSet<(u32, u32)> = fast_set_with_capacity(32);
    seen.insert(start);

    let Some(fl) = ef.get(&start) else { return res };
    for &first in fl {
        let mut e = start;
        let mut face = Some(first);
        for _guard in 0..10_000 {
            let Some(cur_face) = face else { break };
            let Some(o) = opposite_edge(&mesh.faces[cur_face], e.0, e.1) else {
                break;
            };
            if !seen.insert(o) {
                break;
            }
            res.push(o);
            let nf = other_face_fast(ef, o, cur_face);
            e = o;
            face = nf;
        }
    }
    res
}

/// Ring: the edges across a strip of quads (both directions).
pub fn ring(mesh: &Mesh, start: (u32, u32)) -> Vec<(u32, u32)> {
    let ef = edge_faces_fast(mesh);
    ring_with_ef(mesh, &ef, start)
}

/// Loop: edges going straight on through vertices with valence 4.
pub fn loop_edges(mesh: &Mesh, start: (u32, u32)) -> Vec<(u32, u32)> {
    let ef = edge_faces_fast(mesh);
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); mesh.verts.len()];
    for &(a, b) in ef.keys() {
        if (a as usize) < nb.len() {
            nb[a as usize].push(b);
        }
        if (b as usize) < nb.len() {
            nb[b as usize].push(a);
        }
    }
    let mut res = vec![start];
    let mut seen: FastHashSet<(u32, u32)> = fast_set_with_capacity(32);
    seen.insert(start);

    for &dir_v in &[start.0, start.1] {
        let mut from = if dir_v == start.0 { start.1 } else { start.0 };
        let mut at = dir_v;
        for _guard in 0..10_000 {
            let Some(adj) = nb.get(at as usize) else { break };
            if adj.len() != 4 {
                break;
            }
            let came = edge_key(from, at);
            let Some(came_faces) = ef.get(&came) else {
                break;
            };
            let mut next = None;
            for &cand in adj {
                if cand == from {
                    continue;
                }
                let cand_edge = edge_key(at, cand);
                if let Some(cf) = ef.get(&cand_edge) {
                    let shares = cf.iter().any(|f| came_faces.contains(f));
                    if !shares {
                        next = Some(cand);
                        break;
                    }
                }
            }
            let Some(nxt) = next else { break };
            let e = edge_key(at, nxt);
            if !seen.insert(e) {
                break;
            }
            res.push(e);
            from = at;
            at = nxt;
        }
    }
    res
}

#[inline]
fn ratio(va: Vec3, vb: Vec3, vm: Vec3) -> f32 {
    let l = (vb - va).length();
    if l > 1e-9 {
        (vm - va).length() / l
    } else {
        0.5
    }
}

/// Loop cut: a new loop of edges through the strip of quads crossing edge `start`.
pub fn loop_cut(mesh: &mut Mesh, start: (u32, u32), t: f32) -> usize {
    let start = edge_key(start.0, start.1);
    let ef = edge_faces_fast(mesh);
    if !ef
        .get(&start)
        .is_some_and(|fs| fs.iter().any(|&i| mesh.faces[i].len() == 4))
    {
        return 0;
    }
    let ring_edges = ring_with_ef(mesh, &ef, start);
    if ring_edges.is_empty() {
        return 0;
    }
    let mut ring_set: FastHashSet<(u32, u32)> = fast_set_with_capacity(ring_edges.len());
    ring_set.extend(ring_edges.iter().copied());
    let mut mid: FastHashMap<(u32, u32), u32> = fast_map_with_capacity(ring_edges.len());
    let t_clamped = t.clamp(0.01, 0.99);

    mesh.verts.reserve(ring_edges.len());
    for &e in &ring_edges {
        let (a, b) = e;
        let new_idx = mesh.verts.len() as u32;
        mid.insert(e, new_idx);
        mesh.verts
            .push(mesh.verts[a as usize].lerp(mesh.verts[b as usize], t_clamped));
    }

    let mut cut = 0;
    let nf = mesh.faces.len();
    let has_uv = !mesh.uvs.is_empty() && mesh.uvs.len() == nf;
    let has_fm = mesh.has_face_materials();
    if has_fm && mesh.face_materials.len() < nf {
        mesh.face_materials.resize(nf, 0);
    }

    for i in 0..nf {
        if mesh.faces[i].len() != 4 {
            continue;
        }
        let f = [mesh.faces[i][0], mesh.faces[i][1], mesh.faces[i][2], mesh.faces[i][3]];
        let mut e0 = None;
        for k in 0..4 {
            let ea = edge_key(f[k], f[(k + 1) & 3]);
            let eb = edge_key(f[(k + 2) & 3], f[(k + 3) & 3]);
            if ring_set.contains(&ea) && ring_set.contains(&eb) {
                e0 = Some(k);
                break;
            }
        }
        let Some(k0) = e0 else { continue };
        let k1 = (k0 + 1) & 3;
        let k2 = (k0 + 2) & 3;
        let k3 = (k0 + 3) & 3;

        let m01 = mid[&edge_key(f[k0], f[k1])];
        let m23 = mid[&edge_key(f[k2], f[k3])];

        if has_uv {
            let u = [mesh.uvs[i][0], mesh.uvs[i][1], mesh.uvs[i][2], mesh.uvs[i][3]];
            let r01 = ratio(
                mesh.verts[f[k0] as usize],
                mesh.verts[f[k1] as usize],
                mesh.verts[m01 as usize],
            );
            let r23 = ratio(
                mesh.verts[f[k2] as usize],
                mesh.verts[f[k3] as usize],
                mesh.verts[m23 as usize],
            );
            let u01 = u[k0].lerp(u[k1], r01);
            let u23 = u[k2].lerp(u[k3], r23);
            mesh.uvs[i] = vec![u[k0], u01, u23, u[k3]];
            mesh.uvs.push(vec![u01, u[k1], u[k2], u23]);
        }
        mesh.faces[i] = vec![f[k0], m01, m23, f[k3]];
        mesh.faces.push(vec![m01, f[k1], f[k2], m23]);
        if has_fm {
            let mat = mesh.face_materials[i];
            mesh.face_materials.push(mat);
        }
        cut += 1;
    }

    // Insert new vertex into non-quad or boundary faces touching a ring edge.
    let face_count = mesh.faces.len();
    for i in 0..face_count {
        let mut k = 0;
        while k < mesh.faces[i].len() {
            let flen = mesh.faces[i].len();
            let kn = if k + 1 < flen { k + 1 } else { 0 };
            let a = mesh.faces[i][k];
            let b = mesh.faces[i][kn];
            if let Some(&m) = mid.get(&edge_key(a, b)) {
                if !mesh.faces[i].contains(&m) {
                    let r = ratio(
                        mesh.verts[a as usize],
                        mesh.verts[b as usize],
                        mesh.verts[m as usize],
                    );
                    mesh.faces[i].insert(k + 1, m);
                    if has_uv {
                        let next_u = mesh.uvs[i][kn];
                        let cur_u = mesh.uvs[i][k];
                        mesh.uvs[i].insert(k + 1, cur_u.lerp(next_u, r));
                    }
                    k += 1;
                }
            }
            k += 1;
        }
    }
    cut
}

/// Knife plane cut: splits faces crossed by a cutting plane.
pub fn knife_plane<F>(mesh: &mut Mesh, p0: Vec3, n: Vec3, inside: F) -> usize
where
    F: Fn(Vec3) -> bool,
{
    let nv = mesh.verts.len();
    if nv == 0 {
        return 0;
    }
    let mut dist = Vec::with_capacity(nv);
    for &v in &mesh.verts {
        dist.push((v - p0).dot(n));
    }
    let mut cut_pt: FastHashMap<(u32, u32), u32> = fast_map_with_capacity(64);
    let nf = mesh.faces.len();
    let has_uv = !mesh.uvs.is_empty() && mesh.uvs.len() == nf;
    let has_fm = mesh.has_face_materials();
    if has_fm && mesh.face_materials.len() < nf {
        mesh.face_materials.resize(nf, 0);
    }

    for i in 0..nf {
        let flen = mesh.faces[i].len();
        for k in 0..flen {
            let a = mesh.faces[i][k];
            let b = mesh.faces[i][if k + 1 < flen { k + 1 } else { 0 }];
            let da = dist[a as usize];
            let db = dist[b as usize];
            if (da > 0.0) == (db > 0.0) || (da - db).abs() < 1e-9 {
                continue;
            }
            let e = edge_key(a, b);
            if cut_pt.contains_key(&e) {
                continue;
            }
            let t = da / (da - db);
            if !(1e-4..=1.0 - 1e-4).contains(&t) {
                continue;
            }
            let p = mesh.verts[a as usize].lerp(mesh.verts[b as usize], t);
            if !inside(p) {
                continue;
            }
            let new_idx = mesh.verts.len() as u32;
            cut_pt.insert(e, new_idx);
            mesh.verts.push(p);
        }
    }

    if cut_pt.is_empty() {
        return 0;
    }

    let mut split = 0;
    let mut added: Vec<usize> = Vec::with_capacity(4);
    for i in 0..nf {
        let flen = mesh.faces[i].len();
        let mut touches = false;
        for k in 0..flen {
            let a = mesh.faces[i][k];
            let b = mesh.faces[i][if k + 1 < flen { k + 1 } else { 0 }];
            if cut_pt.contains_key(&edge_key(a, b)) {
                touches = true;
                break;
            }
        }
        if !touches {
            continue;
        }

        let mut lf = Vec::with_capacity(flen + 2);
        let mut lu = if has_uv { Vec::with_capacity(flen + 2) } else { Vec::new() };
        added.clear();

        for k in 0..flen {
            let kn = if k + 1 < flen { k + 1 } else { 0 };
            let a = mesh.faces[i][k];
            let b = mesh.faces[i][kn];
            lf.push(a);
            if has_uv {
                lu.push(mesh.uvs[i][k]);
            }
            if let Some(&m) = cut_pt.get(&edge_key(a, b)) {
                added.push(lf.len());
                lf.push(m);
                if has_uv {
                    let r = ratio(
                        mesh.verts[a as usize],
                        mesh.verts[b as usize],
                        mesh.verts[m as usize],
                    );
                    lu.push(mesh.uvs[i][k].lerp(mesh.uvs[i][kn], r));
                }
            }
        }

        if added.len() == 2 {
            let ka = added[0];
            let kb = added[1];
            let n2 = lf.len();
            let mut p1 = Vec::with_capacity(n2);
            let mut u1 = if has_uv { Vec::with_capacity(n2) } else { Vec::new() };
            let mut k = ka;
            loop {
                p1.push(lf[k]);
                if has_uv {
                    u1.push(lu[k]);
                }
                if k == kb {
                    break;
                }
                k = if k + 1 < n2 { k + 1 } else { 0 };
            }
            let mut p2 = Vec::with_capacity(n2);
            let mut u2 = if has_uv { Vec::with_capacity(n2) } else { Vec::new() };
            let mut k = kb;
            loop {
                p2.push(lf[k]);
                if has_uv {
                    u2.push(lu[k]);
                }
                if k == ka {
                    break;
                }
                k = if k + 1 < n2 { k + 1 } else { 0 };
            }
            if p1.len() >= 3 && p2.len() >= 3 {
                mesh.faces[i] = p1;
                mesh.faces.push(p2);
                if has_uv {
                    mesh.uvs[i] = u1;
                    mesh.uvs.push(u2);
                }
                if has_fm {
                    let mat = mesh.face_materials[i];
                    mesh.face_materials.push(mat);
                }
                split += 1;
                continue;
            }
        }

        mesh.faces[i] = lf;
        if has_uv {
            mesh.uvs[i] = lu;
        }
    }
    split
}

/// Connects two vertices across a shared face with a new edge, splitting the face.
pub fn connect(mesh: &mut Mesh, a: u32, b: u32) -> bool {
    if a == b {
        return false;
    }
    let has_uv = !mesh.uvs.is_empty() && mesh.uvs.len() == mesh.faces.len();
    let has_fm = mesh.has_face_materials();
    for i in 0..mesh.faces.len() {
        let f = &mesh.faces[i];
        let Some(ka) = corner_of(f, a) else { continue };
        let Some(kb) = corner_of(f, b) else { continue };
        let n = f.len();
        if (ka + 1) % n == kb || (kb + 1) % n == ka {
            continue;
        }
        let mut p1 = Vec::new();
        let mut u1 = Vec::new();
        let mut k = ka;
        loop {
            p1.push(mesh.faces[i][k]);
            if has_uv {
                u1.push(mesh.uvs[i][k]);
            }
            if k == kb {
                break;
            }
            k = (k + 1) % n;
        }
        let mut p2 = Vec::new();
        let mut u2 = Vec::new();
        let mut k = kb;
        loop {
            p2.push(mesh.faces[i][k]);
            if has_uv {
                u2.push(mesh.uvs[i][k]);
            }
            if k == ka {
                break;
            }
            k = (k + 1) % n;
        }
        let mat = if has_fm { mesh.face_material(i) } else { 0 };
        mesh.faces[i] = p1;
        mesh.faces.push(p2);
        if has_uv {
            mesh.uvs[i] = u1;
            mesh.uvs.push(u2);
        }
        if has_fm {
            mesh.push_face_material(mat);
        }
        return true;
    }
    false
}

/// Connects a chain of vertices in order.
pub fn connect_chain(mesh: &mut Mesh, chain: &[u32]) -> usize {
    let mut made = 0;
    for i in 0..chain.len().saturating_sub(1) {
        if connect(mesh, chain[i], chain[i + 1]) {
            made += 1;
        }
    }
    made
}

// ------------------------------------------------------------------
// Bevel helpers: profile curves, parallel miter, Coons corner grid
// ------------------------------------------------------------------

#[inline]
fn sanitize_profile(profile: f32) -> f32 {
    if profile.is_finite() {
        profile.clamp(0.0, 1.0)
    } else {
        0.5
    }
}

/// Superellipse exponent `2 / r` for `profile` in `[0, 1)`:
/// - `0.5` -> `1.0` (`r = 2`, circular arc)
/// - `0.25` -> `2.0` (`r = 1`, straight chamfer)
/// - `0.0` -> `3.543` (smooth mirror-circle concave groove)
#[inline]
fn profile_exp(profile: f32) -> f32 {
    if profile >= 0.25 {
        -profile.log2()
    } else {
        2.0 + ((0.25 - profile) / 0.25) * 1.543
    }
}

/// Profile blend weights `(alpha, beta)` such that
/// `P(t) = apex + alpha * (p0 - apex) + beta * (p1 - apex)` runs from `p0`
/// (`t = 0`) to `p1` (`t = 1`).
#[inline]
fn profile_weights(t: f32, profile: f32) -> (f32, f32) {
    if t <= 0.0 {
        return (1.0, 0.0);
    }
    if t >= 1.0 {
        return (0.0, 1.0);
    }
    if profile >= 0.999 {
        return if t <= 0.5 {
            (1.0 - 2.0 * t, 0.0)
        } else {
            (0.0, 2.0 * t - 1.0)
        };
    }
    let exp = profile_exp(profile);
    let (s, c) = (t * std::f32::consts::FRAC_PI_2).sin_cos();
    let x = s.max(0.0).powf(exp);
    let y = c.max(0.0).powf(exp);
    (1.0 - x, 1.0 - y)
}

#[inline]
fn eval_profile_pos(p0: Vec3, p1: Vec3, apex: Vec3, t: f32, profile: f32) -> Vec3 {
    let (a, b) = profile_weights(t, profile);
    apex + (p0 - apex) * a + (p1 - apex) * b
}

/// Height factor `h` of the 3D corner patch center along `c_avg -> v_pos`:
/// - `1.0` (sharp) -> `1.0` (`v_pos`)
/// - `0.5` (spherical) -> `sqrt(3)/2 - 0.5 ≈ 0.366025`
/// - `0.25` (flat) -> `0.0` (`c_avg`)
/// - `0.0` (concave) -> `-0.2857`
#[inline]
fn corner_profile_height(profile: f32) -> f32 {
    if profile >= 0.999 {
        1.0
    } else {
        1.5 * 3.0_f32.powf(-0.5 * profile_exp(profile)) - 0.5
    }
}

/// Unit parallel miter displacement in the plane of face `f` at corner `k` so
/// `w * miter` offsets both incident edges of `f` inward by distance `w`.
fn face_corner_miter(verts: &[Vec3], f: &[u32], k: usize, n_f: Vec3) -> Vec3 {
    let n = f.len();
    let prev = if k == 0 { n - 1 } else { k - 1 };
    let next = if k + 1 < n { k + 1 } else { 0 };
    let v = verts[f[k] as usize];
    let p_prev = verts[f[prev] as usize];
    let p_next = verts[f[next] as usize];
    let u_prev = (p_prev - v).normalize_or_zero();
    let u_next = (p_next - v).normalize_or_zero();
    if u_prev == Vec3::ZERO || u_next == Vec3::ZERO {
        return Vec3::ZERO;
    }
    if n_f.length_squared() > 0.25 {
        let in_next = n_f.cross(u_next).normalize_or_zero();
        let in_prev = u_prev.cross(n_f).normalize_or_zero();
        if in_next != Vec3::ZERO && in_prev != Vec3::ZERO {
            let dot = in_next.dot(in_prev);
            let denom = (1.0 + dot).max(0.25);
            let m = (in_next + in_prev) / denom;
            let len = m.length();
            return if len > 4.0 { m * (4.0 / len) } else { m };
        }
    }
    let m = u_prev + u_next;
    let len = m.length();
    if len > 4.0 {
        m * (4.0 / len)
    } else {
        m
    }
}

/// Interpolate corner UV for a displacement `delta` from `verts[f[k]]` inside face `f`.
fn interp_corner_uv(verts: &[Vec3], f: &[u32], f_uv: &[Vec2], k: usize, delta: Vec3) -> Vec2 {
    let n = f.len();
    let prev = if k == 0 { n - 1 } else { k - 1 };
    let next = if k + 1 < n { k + 1 } else { 0 };
    let v = verts[f[k] as usize];
    let da_v = verts[f[prev] as usize] - v;
    let db_v = verts[f[next] as usize] - v;
    let la = da_v.length();
    let lb = db_v.length();
    let uv0 = f_uv[k];
    if la <= 1e-7 || lb <= 1e-7 {
        return uv0;
    }
    let ua = da_v / la;
    let ub = db_v / lb;
    let c = ua.dot(ub);
    let det = 1.0 - c * c;
    let (sa, sb) = if det > 1e-4 {
        let pa = delta.dot(ua);
        let pb = delta.dot(ub);
        let a_len = (pa - c * pb) / det;
        let b_len = (pb - c * pa) / det;
        ((a_len / la).clamp(-0.5, 0.99), (b_len / lb).clamp(-0.5, 0.99))
    } else {
        ((delta.dot(ua) / la).clamp(0.0, 0.99), 0.0)
    };
    uv0 + (f_uv[prev] - uv0) * sa + (f_uv[next] - uv0) * sb
}

/// A manifold interior edge `a < b` shared by `f_fwd` (which traverses `a -> b`)
/// and `f_bwd` (which traverses `b -> a`).
#[derive(Clone, Copy, Debug)]
struct ManifoldEdge {
    f_fwd: usize,
    k_fwd: usize,
    f_bwd: usize,
    k_bwd: usize,
}

fn build_manifold_edges(mesh: &Mesh) -> FastHashMap<(u32, u32), ManifoldEdge> {
    #[derive(Clone, Copy, Default)]
    struct EdgeAcc {
        fwd: Option<(usize, usize)>,
        bwd: Option<(usize, usize)>,
        count: u32,
    }
    let est = mesh.faces.len().saturating_mul(2).max(mesh.verts.len());
    let mut acc: FastHashMap<(u32, u32), EdgeAcc> = fast_map_with_capacity(est);
    for (fi, f) in mesh.faces.iter().enumerate() {
        let n = f.len();
        if n < 3 {
            continue;
        }
        for k in 0..n {
            let a = f[k];
            let b = f[if k + 1 < n { k + 1 } else { 0 }];
            if a == b {
                continue;
            }
            let ek = edge_key(a, b);
            let e = acc.entry(ek).or_default();
            e.count += 1;
            if a == ek.0 {
                if e.fwd.is_none() {
                    e.fwd = Some((fi, k));
                }
            } else if e.bwd.is_none() {
                e.bwd = Some((fi, k));
            }
        }
    }
    let mut out = fast_map_with_capacity(acc.len());
    for (ek, e) in acc {
        if e.count == 2 {
            if let (Some((f_fwd, k_fwd)), Some((f_bwd, k_bwd))) = (e.fwd, e.bwd) {
                if f_fwd != f_bwd {
                    out.insert(ek, ManifoldEdge { f_fwd, k_fwd, f_bwd, k_bwd });
                }
            }
        }
    }
    out
}

/// Ordered CCW face fan around a vertex `v`:
/// - `faces[i]` is `(face_idx, corner_of_v)`.
/// - `nbrs[i]` is the entering neighbor of `faces[i]`, which is also the
///   leaving neighbor of `faces[(i + 1) % d]` (for closed fans) or
///   `faces[i + 1]` (for open fans, with `nbrs[d - 1]` being the open end edge).
/// - For open fans, `start_nbr` is the open leaving neighbor of `faces[0]`.
#[derive(Clone, Debug)]
struct VertexFan {
    faces: Vec<(usize, usize)>,
    nbrs: Vec<u32>,
    closed: bool,
    start_nbr: u32,
}

fn build_vertex_fan(
    mesh: &Mesh,
    v: u32,
    incident: &[(usize, usize)],
    medges: &FastHashMap<(u32, u32), ManifoldEdge>,
) -> Option<VertexFan> {
    if incident.is_empty() {
        return None;
    }
    let twin_across_entering = |fi: usize, k: usize| -> Option<(usize, usize)> {
        let f = &mesh.faces[fi];
        let n = f.len();
        let prev_v = f[if k == 0 { n - 1 } else { k - 1 }];
        let me = medges.get(&edge_key(v, prev_v))?;
        let other_fi = if me.f_fwd == fi {
            me.f_bwd
        } else if me.f_bwd == fi {
            me.f_fwd
        } else {
            return None;
        };
        let ok = corner_of(&mesh.faces[other_fi], v)?;
        // Verify leaving edge of `other_fi` at `ok` is `v -> prev_v`.
        let of = &mesh.faces[other_fi];
        let o_next = of[if ok + 1 < of.len() { ok + 1 } else { 0 }];
        if o_next == prev_v {
            Some((other_fi, ok))
        } else {
            None
        }
    };

    // Look for an open boundary start face (leaving edge has no twin).
    let mut start = None;
    for &(fi, k) in incident {
        let f = &mesh.faces[fi];
        let n = f.len();
        let next_v = f[if k + 1 < n { k + 1 } else { 0 }];
        let has_leaving_twin = medges.get(&edge_key(v, next_v)).is_some_and(|me| {
            (me.f_fwd == fi && me.f_bwd != fi) || (me.f_bwd == fi && me.f_fwd != fi)
        });
        if !has_leaving_twin {
            start = Some((fi, k));
            break;
        }
    }

    let (first_fi, first_k) = start.unwrap_or(incident[0]);
    let is_open_start = start.is_some();
    let mut faces = Vec::with_capacity(incident.len());
    let mut nbrs = Vec::with_capacity(incident.len());
    let mut cur = (first_fi, first_k);
    let mut closed = false;

    for _ in 0..incident.len() {
        let (fi, k) = cur;
        let f = &mesh.faces[fi];
        let n = f.len();
        let prev_v = f[if k == 0 { n - 1 } else { k - 1 }];
        faces.push((fi, k));
        nbrs.push(prev_v);
        match twin_across_entering(fi, k) {
            Some(nxt) => {
                if nxt.0 == first_fi {
                    closed = !is_open_start;
                    break;
                }
                if faces.iter().any(|&(pfi, _)| pfi == nxt.0) {
                    return None;
                }
                cur = nxt;
            }
            None => break,
        }
    }

    if faces.len() != incident.len() {
        return None;
    }
    let f0 = &mesh.faces[faces[0].0];
    let k0 = faces[0].1;
    let start_nbr = f0[if k0 + 1 < f0.len() { k0 + 1 } else { 0 }];
    Some(VertexFan { faces, nbrs, closed, start_nbr })
}

struct BevelOut<'a> {
    verts: &'a mut Vec<Vec3>,
    faces: &'a mut Vec<Vec<u32>>,
    uvs: &'a mut Vec<Vec<Vec2>>,
    mats: &'a mut Vec<u16>,
    has_uv: bool,
    has_fm: bool,
}

impl BevelOut<'_> {
    #[inline]
    fn push_face(&mut self, f: Vec<u32>, u: Vec<Vec2>, mat: u16) {
        self.faces.push(f);
        if self.has_uv {
            self.uvs.push(u);
        }
        if self.has_fm {
            self.mats.push(mat);
        }
    }
}

/// Emit a watertight multi-segment Coons sector grid filling a `d`-sided bevel
/// corner (`d >= 3`) whose boundary consists of `d` CCW arcs (`arcs[i]` of
/// length `s + 1`, with `arcs[i][s] == arcs[(i + 1) % d][0]`).
#[allow(clippy::too_many_arguments)]
fn emit_corner_grid(
    out: &mut BevelOut<'_>,
    v_pos: Vec3,
    s: usize,
    profile: f32,
    arcs: &[Vec<u32>],
    arc_uvs: &[Vec<Vec2>],
    apices: &[Vec3],
    sector_mats: &[u16],
    center_mat: u16,
) {
    let d = arcs.len();
    if d < 3 {
        return;
    }
    if s == 1 {
        let rf: Vec<u32> = (0..d).map(|i| arcs[i][0]).collect();
        let ru = if out.has_uv {
            (0..d).map(|i| arc_uvs[i][0]).collect()
        } else {
            Vec::new()
        };
        out.push_face(rf, ru, center_mat);
        return;
    }

    let k = s / 2;
    let inv_d = 1.0 / d as f32;
    let mut c_avg = Vec3::ZERO;
    let mut uv_center = Vec2::ZERO;
    for i in 0..d {
        c_avg += out.verts[arcs[i][0] as usize];
        if out.has_uv {
            uv_center += arc_uvs[i][0];
        }
    }
    c_avg *= inv_d;
    uv_center *= inv_d;

    let h = corner_profile_height(profile);
    let p_center = c_avg + (v_pos - c_avg) * h;
    let n_v = (v_pos - c_avg).normalize_or_zero();

    let mut m_pos = Vec::with_capacity(d);
    let mut m_uv = Vec::with_capacity(d);
    let mut k_ctrl = Vec::with_capacity(d);

    for i in 0..d {
        let p0 = out.verts[arcs[i][0] as usize];
        let p1 = out.verts[arcs[i][s] as usize];
        let mp = if s.is_multiple_of(2) {
            out.verts[arcs[i][k] as usize]
        } else {
            eval_profile_pos(p0, p1, apices[i], 0.5, profile)
        };
        let mu = if out.has_uv {
            if s.is_multiple_of(2) {
                arc_uvs[i][k]
            } else {
                (arc_uvs[i][k] + arc_uvs[i][k + 1]) * 0.5
            }
        } else {
            Vec2::ZERO
        };

        let k_lin = (mp + p_center) * 0.5;
        let mut kc = k_lin;
        if profile > 0.25 && profile < 0.999 && n_v.length_squared() > 0.5 {
            let dir_i = v_pos - apices[i];
            let denom = dir_i.dot(n_v);
            if denom.abs() > 1e-6 {
                let s_hit = (p_center - mp).dot(n_v) / denom;
                if (0.0..=1.0).contains(&s_hit) {
                    let k_tan = mp + dir_i * s_hit;
                    let max_dev = (p_center - mp).length();
                    if (k_tan - k_lin).length() <= max_dev {
                        let blend = ((profile - 0.25) / 0.25).clamp(0.0, 1.0)
                            * ((1.0 - profile) / 0.25).clamp(0.0, 1.0);
                        kc = k_lin.lerp(k_tan, blend);
                    }
                }
            }
        }
        m_pos.push(mp);
        m_uv.push(mu);
        k_ctrl.push(kc);
    }

    let eval_seam = |i: usize, t: f32| -> Vec3 {
        let om = 1.0 - t;
        m_pos[i] * (om * om) + k_ctrl[i] * (2.0 * om * t) + p_center * (t * t)
    };
    let eval_arc_pos = |i: usize, t_arc: f32, verts: &[Vec3]| -> Vec3 {
        let p0 = verts[arcs[i][0] as usize];
        let p1 = verts[arcs[i][s] as usize];
        eval_profile_pos(p0, p1, apices[i], t_arc, profile)
    };
    let eval_coons = |i: usize, u: f32, w: f32, verts: &[Vec3]| -> Vec3 {
        let prev_i = if i == 0 { d - 1 } else { i - 1 };
        let c_i = verts[arcs[i][0] as usize];
        let bot = eval_arc_pos(i, 0.5 * u, verts);
        let left = eval_arc_pos(prev_i, 1.0 - 0.5 * w, verts);
        let right = eval_seam(i, w);
        let top = eval_seam(prev_i, u);
        bot * (1.0 - w) + top * w + left * (1.0 - u) + right * u
            - c_i * ((1.0 - u) * (1.0 - w))
            - m_pos[i] * (u * (1.0 - w))
            - m_pos[prev_i] * ((1.0 - u) * w)
            - p_center * (u * w)
    };
    let eval_coons_uv = |i: usize, u: f32, w: f32| -> Vec2 {
        let prev_i = if i == 0 { d - 1 } else { i - 1 };
        let uc = arc_uvs[i][0];
        uc * ((1.0 - u) * (1.0 - w))
            + m_uv[i] * (u * (1.0 - w))
            + m_uv[prev_i] * ((1.0 - u) * w)
            + uv_center * (u * w)
    };

    let stride = k + 1;
    let mut grid: Vec<Vec<u32>> = vec![vec![0u32; stride * stride]; d];
    let mut grid_uv: Vec<Vec<Vec2>> = if out.has_uv {
        vec![vec![Vec2::ZERO; stride * stride]; d]
    } else {
        Vec::new()
    };

    if s.is_multiple_of(2) {
        let center_idx = out.verts.len() as u32;
        out.verts.push(p_center);

        let mut seam_verts: Vec<Vec<u32>> = vec![Vec::with_capacity(k.saturating_sub(1)); d];
        for (i, sv) in seam_verts.iter_mut().enumerate() {
            for t in 1..k {
                let w = t as f32 / k as f32;
                let id = out.verts.len() as u32;
                out.verts.push(eval_seam(i, w));
                sv.push(id);
            }
        }

        for i in 0..d {
            let prev_i = if i == 0 { d - 1 } else { i - 1 };
            for a in 0..=k {
                for b in 0..=k {
                    let cell = a * stride + b;
                    let vid = if b == 0 {
                        arcs[i][a]
                    } else if a == 0 {
                        arcs[prev_i][s - b]
                    } else if a == k && b == k {
                        center_idx
                    } else if a == k {
                        seam_verts[i][b - 1]
                    } else if b == k {
                        seam_verts[prev_i][a - 1]
                    } else {
                        let u = a as f32 / k as f32;
                        let w = b as f32 / k as f32;
                        let pos = eval_coons(i, u, w, out.verts);
                        let id = out.verts.len() as u32;
                        out.verts.push(pos);
                        id
                    };
                    grid[i][cell] = vid;
                    if out.has_uv {
                        grid_uv[i][cell] = if b == 0 {
                            arc_uvs[i][a]
                        } else if a == 0 {
                            arc_uvs[prev_i][s - b]
                        } else {
                            eval_coons_uv(i, a as f32 / k as f32, b as f32 / k as f32)
                        };
                    }
                }
            }
        }

        for i in 0..d {
            let mat = sector_mats[i];
            for a in 0..k {
                for b in 0..k {
                    let c00 = a * stride + b;
                    let c10 = (a + 1) * stride + b;
                    let c11 = (a + 1) * stride + (b + 1);
                    let c01 = a * stride + (b + 1);
                    let q = vec![grid[i][c00], grid[i][c10], grid[i][c11], grid[i][c01]];
                    let qu = if out.has_uv {
                        vec![grid_uv[i][c00], grid_uv[i][c10], grid_uv[i][c11], grid_uv[i][c01]]
                    } else {
                        Vec::new()
                    };
                    out.push_face(q, qu, mat);
                }
            }
        }
    } else {
        // Odd segments: `s = 2k + 1`. Each sector gets a `k x k` quad grid,
        // adjacent sectors are linked by `k` bridge quads, and the center is
        // closed by one `d`-gon.
        let sf = s as f32;
        for i in 0..d {
            let prev_i = if i == 0 { d - 1 } else { i - 1 };
            for a in 0..=k {
                for b in 0..=k {
                    let cell = a * stride + b;
                    let vid = if b == 0 {
                        arcs[i][a]
                    } else if a == 0 {
                        arcs[prev_i][s - b]
                    } else {
                        let u = (2 * a) as f32 / sf;
                        let w = (2 * b) as f32 / sf;
                        let pos = eval_coons(i, u, w, out.verts);
                        let id = out.verts.len() as u32;
                        out.verts.push(pos);
                        id
                    };
                    grid[i][cell] = vid;
                    if out.has_uv {
                        grid_uv[i][cell] = if b == 0 {
                            arc_uvs[i][a]
                        } else if a == 0 {
                            arc_uvs[prev_i][s - b]
                        } else {
                            eval_coons_uv(i, (2 * a) as f32 / sf, (2 * b) as f32 / sf)
                        };
                    }
                }
            }
        }

        for i in 0..d {
            let mat = sector_mats[i];
            for a in 0..k {
                for b in 0..k {
                    let c00 = a * stride + b;
                    let c10 = (a + 1) * stride + b;
                    let c11 = (a + 1) * stride + (b + 1);
                    let c01 = a * stride + (b + 1);
                    let q = vec![grid[i][c00], grid[i][c10], grid[i][c11], grid[i][c01]];
                    let qu = if out.has_uv {
                        vec![grid_uv[i][c00], grid_uv[i][c10], grid_uv[i][c11], grid_uv[i][c01]]
                    } else {
                        Vec::new()
                    };
                    out.push_face(q, qu, mat);
                }
            }
            let next_i = if i + 1 < d { i + 1 } else { 0 };
            for t in 0..k {
                let a0 = k * stride + t;
                let a1 = k * stride + (t + 1);
                let b0 = t * stride + k;
                let b1 = (t + 1) * stride + k;
                let q = vec![grid[i][a0], grid[next_i][b0], grid[next_i][b1], grid[i][a1]];
                let qu = if out.has_uv {
                    vec![grid_uv[i][a0], grid_uv[next_i][b0], grid_uv[next_i][b1], grid_uv[i][a1]]
                } else {
                    Vec::new()
                };
                out.push_face(q, qu, mat);
            }
        }

        let center_cell = k * stride + k;
        let rf: Vec<u32> = (0..d).map(|i| grid[i][center_cell]).collect();
        let ru = if out.has_uv {
            (0..d).map(|i| grid_uv[i][center_cell]).collect()
        } else {
            Vec::new()
        };
        out.push_face(rf, ru, center_mat);
    }
}

/// Bevels every edge of the mesh (single-segment chamfer, corners included).
pub fn bevel_all(mesh: &mut Mesh, width: f32) {
    bevel_all_ex(
        mesh,
        BevelParams {
            width,
            segments: 1,
            profile: 0.5,
            clamp_overlap: true,
        },
    );
}

/// Multi-segment rounded bevel of every edge in the mesh, with profile shaping,
/// overlap clamping, UV interpolation, and per-face material propagation.
pub fn bevel_all_ex(mesh: &mut Mesh, params: BevelParams) {
    if mesh.faces.is_empty()
        || mesh.verts.is_empty()
        || !params.width.is_finite()
        || params.width <= 1e-7
    {
        return;
    }
    let width = params.width;
    let s = params.segments.clamp(1, 16) as usize;
    let profile = sanitize_profile(params.profile);

    let nf = mesh.faces.len();
    let nv = mesh.verts.len();
    let total_corners: usize = mesh.faces.iter().map(Vec::len).sum();
    let has_uv = !mesh.uvs.is_empty() && mesh.uvs.len() == nf;
    let has_fm = mesh.has_face_materials();

    let face_normals: Vec<Vec3> = mesh.faces.iter().map(|f| mesh.face_normal(f)).collect();

    // Precompute unit parallel miter vectors for every face corner.
    let mut face_start: Vec<u32> = Vec::with_capacity(nf);
    let mut miters: Vec<Vec3> = Vec::with_capacity(total_corners);
    for (fi, f) in mesh.faces.iter().enumerate() {
        face_start.push(miters.len() as u32);
        let n_f = face_normals[fi];
        for k in 0..f.len() {
            miters.push(face_corner_miter(&mesh.verts, f, k, n_f));
        }
    }

    // Per-vertex width (overlap-clamped so no face edge can ever shrink past zero).
    let mut w_vert = vec![width; nv];
    if params.clamp_overlap {
        for (fi, f) in mesh.faces.iter().enumerate() {
            let n = f.len();
            if n < 3 {
                continue;
            }
            let base = face_start[fi] as usize;
            for k in 0..n {
                let next = if k + 1 < n { k + 1 } else { 0 };
                let a = f[k] as usize;
                let b = f[next] as usize;
                if a >= nv || b >= nv {
                    continue;
                }
                let e_vec = mesh.verts[b] - mesh.verts[a];
                let e_len = e_vec.length();
                if e_len <= 1e-7 {
                    continue;
                }
                let e_dir = e_vec / e_len;
                let ma = miters[base + k].dot(e_dir).max(0.0);
                let mb = (-miters[base + next].dot(e_dir)).max(0.0);
                let sum = ma + mb;
                if ma > 1e-6 {
                    let lim = 0.95 * e_len / sum.max(2.0 * ma);
                    w_vert[a] = w_vert[a].min(lim);
                }
                if mb > 1e-6 {
                    let lim = 0.95 * e_len / sum.max(2.0 * mb);
                    w_vert[b] = w_vert[b].min(lim);
                }
            }
        }
    }

    let medges = build_manifold_edges(mesh);
    let mut edge_list: Vec<((u32, u32), ManifoldEdge)> =
        medges.iter().map(|(&ek, &me)| (ek, me)).collect();
    edge_list.sort_unstable_by_key(|&(ek, _)| ek);

    let est_verts = total_corners + edge_list.len() * (s.saturating_sub(1) * 2) + nv * s;
    let est_faces = nf + edge_list.len() * s + nv * s;
    let mut nverts = Vec::with_capacity(est_verts);
    let mut nfaces = Vec::with_capacity(est_faces);
    let mut nuvs = if has_uv { Vec::with_capacity(est_faces) } else { Vec::new() };
    let mut nmats = if has_fm { Vec::with_capacity(est_faces) } else { Vec::new() };
    let mut corner_uvs: Vec<Vec2> = if has_uv { Vec::with_capacity(total_corners) } else { Vec::new() };

    // 1. Emit shrunk original faces. Corner `(fi, k)` lives at vertex `face_start[fi] + k`.
    for (fi, f) in mesh.faces.iter().enumerate() {
        let n = f.len();
        let base = face_start[fi] as usize;
        let mut u_row = if has_uv { Vec::with_capacity(n) } else { Vec::new() };
        for k in 0..n {
            let vi = f[k] as usize;
            let delta = miters[base + k] * w_vert[vi];
            nverts.push(mesh.verts[vi] + delta);
            if has_uv {
                let uv = interp_corner_uv(&mesh.verts, f, &mesh.uvs[fi], k, delta);
                u_row.push(uv);
                corner_uvs.push(uv);
            }
        }
        nfaces.push((face_start[fi]..face_start[fi] + n as u32).collect());
        if has_uv {
            nuvs.push(u_row);
        }
        if has_fm {
            nmats.push(mesh.face_material(fi));
        }
    }

    // 2. Build `(s + 1)`-vertex arcs at both ends of every manifold edge and
    // emit the `s` strip quads along each edge.
    type EndArcData = (Vec<u32>, Vec<Vec2>, Vec3);
    let mut end_arcs: FastHashMap<(u32, u32), EndArcData> =
        fast_map_with_capacity(edge_list.len() * 2);

    let make_end_arc = |v_end: u32,
                        v_other: u32,
                        c_start: u32,
                        c_end: u32,
                        nverts: &mut Vec<Vec3>|
     -> EndArcData {
        let pv = mesh.verts[v_end as usize];
        let po = mesh.verts[v_other as usize];
        let e_vec = po - pv;
        let e_len = e_vec.length();
        let p0 = nverts[c_start as usize];
        let p1 = nverts[c_end as usize];
        let apex = if e_len > 1e-7 {
            let u_e = e_vec / e_len;
            let t0 = (p0 - pv).dot(u_e);
            let t1 = (p1 - pv).dot(u_e);
            let te = (0.5 * (t0 + t1)).clamp(0.0, e_len * 0.49);
            pv + u_e * te
        } else {
            pv
        };
        let mut arc = Vec::with_capacity(s + 1);
        arc.push(c_start);
        for j in 1..s {
            let t = j as f32 / s as f32;
            let id = nverts.len() as u32;
            nverts.push(eval_profile_pos(p0, p1, apex, t, profile));
            arc.push(id);
        }
        arc.push(c_end);
        let arc_uv = if has_uv {
            let u0 = corner_uvs[c_start as usize];
            let u1 = corner_uvs[c_end as usize];
            (0..=s).map(|j| u0.lerp(u1, j as f32 / s as f32)).collect()
        } else {
            Vec::new()
        };
        (arc, arc_uv, apex)
    };

    for &(ek, me) in &edge_list {
        let (a, b) = ek;
        let f_fwd = &mesh.faces[me.f_fwd];
        let f_bwd = &mesh.faces[me.f_bwd];
        let ka_fwd = me.k_fwd;
        let kb_fwd = if ka_fwd + 1 < f_fwd.len() { ka_fwd + 1 } else { 0 };
        let kb_bwd = me.k_bwd;
        let ka_bwd = if kb_bwd + 1 < f_bwd.len() { kb_bwd + 1 } else { 0 };

        let ca_bwd = face_start[me.f_bwd] + ka_bwd as u32;
        let ca_fwd = face_start[me.f_fwd] + ka_fwd as u32;
        let cb_fwd = face_start[me.f_fwd] + kb_fwd as u32;
        let cb_bwd = face_start[me.f_bwd] + kb_bwd as u32;

        let arc_a = make_end_arc(a, b, ca_bwd, ca_fwd, &mut nverts);
        let arc_b = make_end_arc(b, a, cb_fwd, cb_bwd, &mut nverts);

        let mat = if has_fm {
            mesh.face_material(me.f_fwd.min(me.f_bwd))
        } else {
            0
        };
        for j in 0..s {
            let a0 = arc_a.0[j];
            let a1 = arc_a.0[j + 1];
            let b0 = arc_b.0[s - j];
            let b1 = arc_b.0[s - j - 1];
            nfaces.push(vec![a0, b0, b1, a1]);
            if has_uv {
                nuvs.push(vec![
                    arc_a.1[j],
                    arc_b.1[s - j],
                    arc_b.1[s - j - 1],
                    arc_a.1[j + 1],
                ]);
            }
            if has_fm {
                nmats.push(mat);
            }
        }
        end_arcs.insert((a, b), arc_a);
        end_arcs.insert((b, a), arc_b);
    }

    // 3. Corner patches around every closed manifold vertex (CSR incidence).
    let mut offsets = vec![0u32; nv + 1];
    for f in &mesh.faces {
        for &v in f {
            if (v as usize) < nv {
                offsets[v as usize + 1] += 1;
            }
        }
    }
    for i in 0..nv {
        offsets[i + 1] += offsets[i];
    }
    let mut cursor = offsets[..nv].to_vec();
    let mut vfaces = vec![(0usize, 0usize); offsets[nv] as usize];
    for (fi, f) in mesh.faces.iter().enumerate() {
        for (k, &v) in f.iter().enumerate() {
            if (v as usize) < nv {
                let p = cursor[v as usize] as usize;
                vfaces[p] = (fi, k);
                cursor[v as usize] += 1;
            }
        }
    }

    let mut out = BevelOut {
        verts: &mut nverts,
        faces: &mut nfaces,
        uvs: &mut nuvs,
        mats: &mut nmats,
        has_uv,
        has_fm,
    };

    for v in 0..nv {
        let inc = &vfaces[offsets[v] as usize..offsets[v + 1] as usize];
        if inc.len() < 3 {
            continue;
        }
        let v_u32 = v as u32;
        let Some(fan) = build_vertex_fan(mesh, v_u32, inc, &medges) else {
            continue;
        };
        if !fan.closed || fan.faces.len() < 3 {
            continue;
        }
        let d = fan.faces.len();
        let mut arcs = Vec::with_capacity(d);
        let mut arc_uvs = Vec::with_capacity(d);
        let mut apices = Vec::with_capacity(d);
        let mut sector_mats = Vec::with_capacity(d);
        let mut min_fi = usize::MAX;
        let mut ok = true;
        for i in 0..d {
            let fi = fan.faces[i].0;
            min_fi = min_fi.min(fi);
            sector_mats.push(if has_fm { mesh.face_material(fi) } else { 0 });
            if let Some((a, au, ap)) = end_arcs.get(&(v_u32, fan.nbrs[i])) {
                arcs.push(a.clone());
                arc_uvs.push(au.clone());
                apices.push(*ap);
            } else {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        let center_mat = if has_fm { mesh.face_material(min_fi) } else { 0 };
        emit_corner_grid(
            &mut out,
            mesh.verts[v],
            s,
            profile,
            &arcs,
            &arc_uvs,
            &apices,
            &sector_mats,
            center_mat,
        );
    }

    mesh.verts = nverts;
    mesh.faces = nfaces;
    mesh.uvs = nuvs;
    if has_fm {
        mesh.face_materials = nmats;
        mesh.compact_face_materials();
    }
    mesh.sculpt_mask.clear();
    mesh.vcolors.clear();
    mesh.seams.clear();
    mesh.sharp_edges.clear();
    mesh.vertex_groups.clear();
}

/// Selective multi-segment rounded bevel of only the `selected` edges
/// (normalized via `edge_key`). Leaves unselected faces and edges intact while
/// cleanly splitting and reconnecting adjacent faces at vertices touching 1, 2,
/// or 3+ selected edges. Returns the number of edges beveled.
pub fn bevel_edges(mesh: &mut Mesh, selected: &[(u32, u32)], params: BevelParams) -> usize {
    if selected.is_empty()
        || mesh.faces.is_empty()
        || mesh.verts.is_empty()
        || !params.width.is_finite()
        || params.width <= 1e-7
    {
        return 0;
    }

    let width = params.width;
    let s = params.segments.clamp(1, 16) as usize;
    let profile = sanitize_profile(params.profile);
    let nf = mesh.faces.len();
    let nv = mesh.verts.len();
    let has_uv = !mesh.uvs.is_empty() && mesh.uvs.len() == nf;
    let has_fm = mesh.has_face_materials();

    let medges = build_manifold_edges(mesh);
    let mut sel_set: FastHashSet<(u32, u32)> = fast_set_with_capacity(selected.len());
    for &(a, b) in selected {
        if a != b {
            let ek = edge_key(a, b);
            if medges.contains_key(&ek) {
                sel_set.insert(ek);
            }
        }
    }
    if sel_set.is_empty() {
        return 0;
    }

    // Build CSR vertex-to-(face, corner) incidence.
    let mut offsets = vec![0u32; nv + 1];
    for f in &mesh.faces {
        for &v in f {
            if (v as usize) < nv {
                offsets[v as usize + 1] += 1;
            }
        }
    }
    for i in 0..nv {
        offsets[i + 1] += offsets[i];
    }
    let mut cursor = offsets[..nv].to_vec();
    let mut vfaces = vec![(0usize, 0usize); offsets[nv] as usize];
    for (fi, f) in mesh.faces.iter().enumerate() {
        for (k, &v) in f.iter().enumerate() {
            if (v as usize) < nv {
                let p = cursor[v as usize] as usize;
                vfaces[p] = (fi, k);
                cursor[v as usize] += 1;
            }
        }
    }

    // Build fans for vertices touched by `sel_set`; drop any selected edge
    // whose endpoint is non-manifold (cannot form a single valid fan).
    let mut touched = vec![false; nv];
    for &(a, b) in &sel_set {
        if (a as usize) < nv {
            touched[a as usize] = true;
        }
        if (b as usize) < nv {
            touched[b as usize] = true;
        }
    }
    let mut fans: Vec<Option<VertexFan>> = vec![None; nv];
    for v in 0..nv {
        if !touched[v] {
            continue;
        }
        let inc = &vfaces[offsets[v] as usize..offsets[v + 1] as usize];
        fans[v] = build_vertex_fan(mesh, v as u32, inc, &medges);
    }
    sel_set.retain(|&(a, b)| {
        (a as usize) < nv
            && (b as usize) < nv
            && fans[a as usize].is_some()
            && fans[b as usize].is_some()
    });
    if sel_set.is_empty() {
        return 0;
    }

    let mut sel_edges: Vec<(u32, u32)> = sel_set.iter().copied().collect();
    sel_edges.sort_unstable();

    let face_normals: Vec<Vec3> = mesh.faces.iter().map(|f| mesh.face_normal(f)).collect();

    // Describe the wedge decomposition around each affected vertex `v`.
    #[derive(Clone)]
    struct Wedge {
        /// Slice of faces in `fan.faces[face_start..face_start + face_len]`.
        face_start: usize,
        face_len: usize,
        /// Unit displacement (per `w = 1.0`) for the start-side boundary point.
        disp_start: Vec3,
        /// Unit displacement for the end-side boundary point (equals `disp_start`
        /// when `single_point` is true).
        disp_end: Vec3,
        /// True when the wedge collapses to a single corner vertex (`r <= 2` in
        /// a closed fan, or `r == 1` at an open boundary).
        single_point: bool,
        /// True for the open-boundary outer wedges whose non-selected side is
        /// an open boundary edge (only used when `!fan.closed`).
        open_first: bool,
        open_last: bool,
    }

    struct VertPlan {
        fan: VertexFan,
        wedges: Vec<Wedge>,
        /// Indices into `fan.nbrs` for each selected edge around `v` in CCW order.
        sel_nbr_indices: Vec<usize>,
        /// Optional unit displacement for the `v_cap` vertex (used when `k_sel == 1, d >= 4`
        /// on a nearly coplanar vertex).
        cap_disp: Vec3,
    }

    let slide_along = |v_pos: Vec3, nbr: u32, se_nbr_a: Option<u32>, se_nbr_b: Option<u32>| -> Vec3 {
        let u_e = (mesh.verts[nbr as usize] - v_pos).normalize_or_zero();
        if u_e == Vec3::ZERO {
            return Vec3::ZERO;
        }
        let scale_for = |se_n: u32| -> f32 {
            let u_s = (mesh.verts[se_n as usize] - v_pos).normalize_or_zero();
            let sin_t = u_e.cross(u_s).length();
            (1.0 / sin_t.max(0.25)).min(3.0)
        };
        let scale = match (se_nbr_a, se_nbr_b) {
            (Some(a), Some(b)) => 0.5 * (scale_for(a) + scale_for(b)),
            (Some(a), None) | (None, Some(a)) => scale_for(a),
            (None, None) => 1.0,
        };
        u_e * scale
    };

    // Pass 1: build `VertPlan` for every affected vertex and record per-corner
    // leaving/entering unit displacements for `clamp_overlap`.
    let mut plans: Vec<Option<VertPlan>> = (0..nv).map(|_| None).collect();
    // Per face corner `(fi, k)`: `(disp_entering, disp_leaving)`.
    let mut corner_disp: Vec<Vec<(Vec3, Vec3)>> = mesh
        .faces
        .iter()
        .map(|f| vec![(Vec3::ZERO, Vec3::ZERO); f.len()])
        .collect();

    for v in 0..nv {
        let Some(mut fan) = fans[v].clone() else {
            continue;
        };
        let v_u32 = v as u32;
        let v_pos = mesh.verts[v];
        let d = fan.faces.len();

        let sel_count = if fan.closed {
            (0..d).filter(|&i| sel_set.contains(&edge_key(v_u32, fan.nbrs[i]))).count()
        } else {
            (0..d.saturating_sub(1))
                .filter(|&i| sel_set.contains(&edge_key(v_u32, fan.nbrs[i])))
                .count()
        };
        if sel_count == 0 {
            continue;
        }

        if fan.closed {
            // Rotate fan so `nbrs[d - 1]` is selected (leaving edge of `faces[0]`).
            let last_sel = (0..d)
                .rev()
                .find(|&i| sel_set.contains(&edge_key(v_u32, fan.nbrs[i])))
                .unwrap();
            let rot = (last_sel + 1) % d;
            fan.faces.rotate_left(rot);
            fan.nbrs.rotate_left(rot);
        }

        let mut wedges = Vec::new();
        let mut sel_nbr_indices = Vec::with_capacity(sel_count);

        if fan.closed {
            let mut w_start = 0usize;
            for i in 0..d {
                if sel_set.contains(&edge_key(v_u32, fan.nbrs[i])) {
                    sel_nbr_indices.push(i);
                    let w_len = i - w_start + 1;
                    let se_prev_nbr = fan.nbrs[if w_start == 0 { d - 1 } else { w_start - 1 }];
                    let se_next_nbr = fan.nbrs[i];
                    let (disp_start, disp_end, single_point) = if w_len == 1 {
                        let (fi, ck) = fan.faces[w_start];
                        let m = face_corner_miter(&mesh.verts, &mesh.faces[fi], ck, face_normals[fi]);
                        (m, m, true)
                    } else if w_len == 2 {
                        let ue = fan.nbrs[w_start];
                        let d_u = slide_along(v_pos, ue, Some(se_prev_nbr), Some(se_next_nbr));
                        (d_u, d_u, true)
                    } else {
                        let ue_start = fan.nbrs[w_start];
                        let ue_end = fan.nbrs[i - 1];
                        let ds = slide_along(v_pos, ue_start, Some(se_prev_nbr), None);
                        let de = slide_along(v_pos, ue_end, None, Some(se_next_nbr));
                        (ds, de, false)
                    };
                    wedges.push(Wedge {
                        face_start: w_start,
                        face_len: w_len,
                        disp_start,
                        disp_end,
                        single_point,
                        open_first: false,
                        open_last: false,
                    });
                    w_start = i + 1;
                }
            }
        } else {
            let mut w_start = 0usize;
            for i in 0..d.saturating_sub(1) {
                if sel_set.contains(&edge_key(v_u32, fan.nbrs[i])) {
                    sel_nbr_indices.push(i);
                    let w_len = i - w_start + 1;
                    let se_next_nbr = fan.nbrs[i];
                    let is_first = w_start == 0;
                    let (disp_start, disp_end, single_point) = if is_first {
                        if w_len == 1 {
                            let d_u = slide_along(v_pos, fan.start_nbr, None, Some(se_next_nbr));
                            (d_u, d_u, true)
                        } else {
                            let ue_end = fan.nbrs[i - 1];
                            let de = slide_along(v_pos, ue_end, None, Some(se_next_nbr));
                            (Vec3::ZERO, de, false)
                        }
                    } else {
                        let se_prev_nbr = fan.nbrs[w_start - 1];
                        if w_len == 1 {
                            let (fi, ck) = fan.faces[w_start];
                            let m = face_corner_miter(
                                &mesh.verts,
                                &mesh.faces[fi],
                                ck,
                                face_normals[fi],
                            );
                            (m, m, true)
                        } else if w_len == 2 {
                            let ue = fan.nbrs[w_start];
                            let d_u = slide_along(v_pos, ue, Some(se_prev_nbr), Some(se_next_nbr));
                            (d_u, d_u, true)
                        } else {
                            let ue_start = fan.nbrs[w_start];
                            let ue_end = fan.nbrs[i - 1];
                            let ds = slide_along(v_pos, ue_start, Some(se_prev_nbr), None);
                            let de = slide_along(v_pos, ue_end, None, Some(se_next_nbr));
                            (ds, de, false)
                        }
                    };
                    wedges.push(Wedge {
                        face_start: w_start,
                        face_len: w_len,
                        disp_start,
                        disp_end,
                        single_point,
                        open_first: is_first,
                        open_last: false,
                    });
                    w_start = i + 1;
                }
            }
            // Final open wedge `w_start..d`.
            let w_len = d - w_start;
            let se_prev_nbr = fan.nbrs[w_start - 1];
            let (disp_start, disp_end, single_point) = if w_len == 1 {
                let d_u = slide_along(v_pos, fan.nbrs[d - 1], Some(se_prev_nbr), None);
                (d_u, d_u, true)
            } else {
                let ue_start = fan.nbrs[w_start];
                let ds = slide_along(v_pos, ue_start, Some(se_prev_nbr), None);
                (ds, Vec3::ZERO, false)
            };
            wedges.push(Wedge {
                face_start: w_start,
                face_len: w_len,
                disp_start,
                disp_end,
                single_point,
                open_first: false,
                open_last: true,
            });
        }

        // Compute optional `cap_disp` when `k_sel == 1, closed, d >= 4` and the
        // two slid endpoints are nearly collinear across `v`.
        let mut cap_disp = Vec3::ZERO;
        if fan.closed && sel_nbr_indices.len() == 1 && d >= 4 {
            let w0 = &wedges[0];
            let u0 = w0.disp_start.normalize_or_zero();
            let u1 = w0.disp_end.normalize_or_zero();
            if u0 != Vec3::ZERO && u1 != Vec3::ZERO && u0.dot(u1) < -0.95 {
                let mut avg = Vec3::ZERO;
                for idx in 1..(d - 2) {
                    avg += (mesh.verts[fan.nbrs[idx] as usize] - v_pos).normalize_or_zero();
                }
                cap_disp = avg.normalize_or_zero();
            }
        }

        // Record entering/leaving unit displacements per affected face corner for clamp_overlap.
        for w in &wedges {
            let fs = w.face_start;
            let fl = w.face_len;
            if w.single_point {
                for j in 0..fl {
                    let (fi, ck) = fan.faces[fs + j];
                    corner_disp[fi][ck] = (w.disp_start, w.disp_start);
                }
            } else if w.open_first {
                let (fi_last, ck_last) = fan.faces[fs + fl - 1];
                corner_disp[fi_last][ck_last] = (w.disp_end, w.disp_end);
                let (fi_prev, ck_prev) = fan.faces[fs + fl - 2];
                corner_disp[fi_prev][ck_prev] = (w.disp_end, Vec3::ZERO);
            } else if w.open_last {
                let (fi_first, ck_first) = fan.faces[fs];
                corner_disp[fi_first][ck_first] = (w.disp_start, w.disp_start);
                let (fi_next, ck_next) = fan.faces[fs + 1];
                corner_disp[fi_next][ck_next] = (Vec3::ZERO, w.disp_start);
            } else {
                let (fi_a, ck_a) = fan.faces[fs];
                let (fi_b, ck_b) = fan.faces[fs + fl - 1];
                corner_disp[fi_a][ck_a] = (w.disp_start, w.disp_start);
                corner_disp[fi_b][ck_b] = (w.disp_end, w.disp_end);
                if fl == 3 {
                    let (fi_mid, ck_mid) = fan.faces[fs + 1];
                    corner_disp[fi_mid][ck_mid] = (w.disp_end, w.disp_start);
                } else {
                    let (fi_1, ck_1) = fan.faces[fs + 1];
                    let (fi_m, ck_m) = fan.faces[fs + fl - 2];
                    corner_disp[fi_1][ck_1] = (cap_disp, w.disp_start);
                    corner_disp[fi_m][ck_m] = (w.disp_end, cap_disp);
                    for j in 2..(fl - 2) {
                        let (fi_j, ck_j) = fan.faces[fs + j];
                        corner_disp[fi_j][ck_j] = (cap_disp, cap_disp);
                    }
                }
            }
        }

        plans[v] = Some(VertPlan {
            fan,
            wedges,
            sel_nbr_indices,
            cap_disp,
        });
    }

    // Pass 2: overlap clamping on every edge touching an affected vertex.
    let mut w_vert = vec![width; nv];
    if params.clamp_overlap {
        for (fi, f) in mesh.faces.iter().enumerate() {
            let n = f.len();
            if n < 3 {
                continue;
            }
            for k in 0..n {
                let next = if k + 1 < n { k + 1 } else { 0 };
                let a = f[k] as usize;
                let b = f[next] as usize;
                if a >= nv || b >= nv {
                    continue;
                }
                if plans[a].is_none() && plans[b].is_none() {
                    continue;
                }
                let e_vec = mesh.verts[b] - mesh.verts[a];
                let e_len = e_vec.length();
                if e_len <= 1e-7 {
                    continue;
                }
                let e_dir = e_vec / e_len;
                let da = corner_disp[fi][k].1;
                let db = corner_disp[fi][next].0;
                let ma = da.dot(e_dir).max(0.0);
                let mb = (-db.dot(e_dir)).max(0.0);
                let sum = ma + mb;
                if ma > 1e-6 {
                    let lim = 0.95 * e_len / sum.max(2.0 * ma);
                    w_vert[a] = w_vert[a].min(lim);
                }
                if mb > 1e-6 {
                    let lim = 0.95 * e_len / sum.max(2.0 * mb);
                    w_vert[b] = w_vert[b].min(lim);
                }
            }
        }
    }

    // Pass 3: emit vertices, arcs, corner patches, rebuilt faces, and edge strips.
    let mut nverts: Vec<Vec3> = Vec::with_capacity(nv + sel_edges.len() * (s * 2 + 4));
    let mut nfaces: Vec<Vec<u32>> = Vec::with_capacity(nf + sel_edges.len() * s + nv);
    let mut nuvs: Vec<Vec<Vec2>> = if has_uv { Vec::with_capacity(nfaces.capacity()) } else { Vec::new() };
    let mut nmats: Vec<u16> = if has_fm { Vec::with_capacity(nfaces.capacity()) } else { Vec::new() };

    let mut untouched_map = vec![u32::MAX; nv];
    for v in 0..nv {
        if plans[v].is_none() {
            untouched_map[v] = nverts.len() as u32;
            nverts.push(mesh.verts[v]);
        }
    }

    // Per-face-corner replacements `(vert_id, uv)` for affected corners.
    type CornerRepl = Option<Vec<(u32, Vec2)>>;
    let mut corner_repl: Vec<Vec<CornerRepl>> = mesh
        .faces
        .iter()
        .map(|f| vec![None; f.len()])
        .collect();

    // Directed selected edge end `(v, other)` -> `(arc_verts, arc_uvs)`.
    let mut end_arcs: FastHashMap<(u32, u32), (Vec<u32>, Vec<Vec2>)> =
        fast_map_with_capacity(sel_edges.len() * 2);

    // Reserve `nf` slots at the start of `nfaces`/`nuvs`/`nmats` so original
    // faces keep their exact indices `0..nf`.
    nfaces.resize_with(nf, Vec::new);
    if has_uv {
        nuvs.resize_with(nf, Vec::new);
    }
    if has_fm {
        nmats.resize(nf, 0);
    }

    let mut out = BevelOut {
        verts: &mut nverts,
        faces: &mut nfaces,
        uvs: &mut nuvs,
        mats: &mut nmats,
        has_uv,
        has_fm,
    };

    for (v, plan_opt) in plans.iter().enumerate() {
        let Some(plan) = plan_opt else {
            continue;
        };
        let v_u32 = v as u32;
        let v_pos = mesh.verts[v];
        let wv = w_vert[v];
        let k_sel = plan.sel_nbr_indices.len();
        let fan = &plan.fan;
        let d = fan.faces.len();

        // Create wedge corner vertices (`p_start_id`, `p_end_id`) and optional `v_cap_id`.
        struct WedgeVerts {
            start_id: u32,
            end_id: u32,
            start_disp: Vec3,
            end_disp: Vec3,
            v_mid_id: Option<u32>,
        }

        let mut w_verts: Vec<WedgeVerts> = Vec::with_capacity(plan.wedges.len());
        let mut shared_v_id: Option<u32> = None;
        let mut get_v_mid = |verts: &mut Vec<Vec3>, disp: Vec3| -> u32 {
            *shared_v_id.get_or_insert_with(|| {
                let id = verts.len() as u32;
                verts.push(v_pos + disp * wv);
                id
            })
        };

        for w in &plan.wedges {
            if w.single_point {
                let disp = w.disp_start * wv;
                let id = out.verts.len() as u32;
                out.verts.push(v_pos + disp);
                w_verts.push(WedgeVerts {
                    start_id: id,
                    end_id: id,
                    start_disp: disp,
                    end_disp: disp,
                    v_mid_id: None,
                });
            } else if w.open_first {
                let disp_e = w.disp_end * wv;
                let eid = out.verts.len() as u32;
                out.verts.push(v_pos + disp_e);
                let vid = get_v_mid(out.verts, Vec3::ZERO);
                w_verts.push(WedgeVerts {
                    start_id: vid,
                    end_id: eid,
                    start_disp: Vec3::ZERO,
                    end_disp: disp_e,
                    v_mid_id: Some(vid),
                });
            } else if w.open_last {
                let disp_s = w.disp_start * wv;
                let sid = out.verts.len() as u32;
                out.verts.push(v_pos + disp_s);
                let vid = get_v_mid(out.verts, Vec3::ZERO);
                w_verts.push(WedgeVerts {
                    start_id: sid,
                    end_id: vid,
                    start_disp: disp_s,
                    end_disp: Vec3::ZERO,
                    v_mid_id: Some(vid),
                });
            } else {
                let disp_s = w.disp_start * wv;
                let disp_e = w.disp_end * wv;
                let sid = out.verts.len() as u32;
                out.verts.push(v_pos + disp_s);
                let eid = out.verts.len() as u32;
                out.verts.push(v_pos + disp_e);
                let v_mid = if w.face_len >= 4 {
                    Some(get_v_mid(out.verts, plan.cap_disp))
                } else {
                    None
                };
                w_verts.push(WedgeVerts {
                    start_id: sid,
                    end_id: eid,
                    start_disp: disp_s,
                    end_disp: disp_e,
                    v_mid_id: v_mid,
                });
            }
        }

        let uv_for = |fi: usize, ck: usize, disp: Vec3| -> Vec2 {
            if has_uv {
                interp_corner_uv(&mesh.verts, &mesh.faces[fi], &mesh.uvs[fi], ck, disp)
            } else {
                Vec2::ZERO
            }
        };

        // Build arcs for each selected edge `SE_m` at vertex `v`.
        let is_shared_miter = fan.closed
            && k_sel == 2
            && plan.wedges[0].single_point
            && plan.wedges[1].single_point;

        let mut se_arcs: Vec<Vec<u32>> = Vec::with_capacity(k_sel);
        let mut se_arc_uvs: Vec<Vec<Vec2>> = Vec::with_capacity(k_sel);
        let mut se_apices: Vec<Vec3> = Vec::with_capacity(k_sel);

        if is_shared_miter {
            // Both selected edges share one miter arc between `w_verts[0]` and `w_verts[1]`.
            let c0 = w_verts[0].end_id;
            let c1 = w_verts[1].start_id;
            let p0 = out.verts[c0 as usize];
            let p1 = out.verts[c1 as usize];
            let mut arc0 = Vec::with_capacity(s + 1);
            arc0.push(c0);
            for j in 1..s {
                let t = j as f32 / s as f32;
                let id = out.verts.len() as u32;
                out.verts.push(eval_profile_pos(p0, p1, v_pos, t, profile));
                arc0.push(id);
            }
            arc0.push(c1);
            let mut arc1 = arc0.clone();
            arc1.reverse();

            let (fi0_end, ck0_end) = fan.faces[plan.wedges[0].face_start + plan.wedges[0].face_len - 1];
            let (fi1_start, ck1_start) = fan.faces[plan.wedges[1].face_start];
            let u0 = uv_for(fi0_end, ck0_end, w_verts[0].end_disp);
            let u1 = uv_for(fi1_start, ck1_start, w_verts[1].start_disp);
            let auv0: Vec<Vec2> = if has_uv {
                (0..=s).map(|j| u0.lerp(u1, j as f32 / s as f32)).collect()
            } else {
                Vec::new()
            };
            let mut auv1 = auv0.clone();
            auv1.reverse();

            end_arcs.insert((v_u32, fan.nbrs[plan.sel_nbr_indices[0]]), (arc0.clone(), auv0.clone()));
            end_arcs.insert((v_u32, fan.nbrs[plan.sel_nbr_indices[1]]), (arc1.clone(), auv1.clone()));
            se_arcs.push(arc0);
            se_arcs.push(arc1);
            se_arc_uvs.push(auv0);
            se_arc_uvs.push(auv1);
            se_apices.push(v_pos);
            se_apices.push(v_pos);
        } else {
            for m in 0..k_sel {
                let w_end_idx = m;
                let w_start_idx = if fan.closed {
                    (m + 1) % k_sel
                } else {
                    m + 1
                };
                let c0 = w_verts[w_end_idx].end_id;
                let c1 = w_verts[w_start_idx].start_id;
                let nbr = fan.nbrs[plan.sel_nbr_indices[m]];
                let p0 = out.verts[c0 as usize];
                let p1 = out.verts[c1 as usize];
                let e_vec = mesh.verts[nbr as usize] - v_pos;
                let e_len = e_vec.length();
                let apex = if e_len > 1e-7 {
                    let u_e = e_vec / e_len;
                    let t0 = (p0 - v_pos).dot(u_e);
                    let t1 = (p1 - v_pos).dot(u_e);
                    let te = (0.5 * (t0 + t1)).clamp(0.0, e_len * 0.49);
                    v_pos + u_e * te
                } else {
                    v_pos
                };
                let mut arc = Vec::with_capacity(s + 1);
                arc.push(c0);
                for j in 1..s {
                    let t = j as f32 / s as f32;
                    let id = out.verts.len() as u32;
                    out.verts.push(eval_profile_pos(p0, p1, apex, t, profile));
                    arc.push(id);
                }
                arc.push(c1);

                let w_end = &plan.wedges[w_end_idx];
                let w_start = &plan.wedges[w_start_idx];
                let (fi0, ck0) = fan.faces[w_end.face_start + w_end.face_len - 1];
                let (fi1, ck1) = fan.faces[w_start.face_start];
                let u0 = uv_for(fi0, ck0, w_verts[w_end_idx].end_disp);
                let u1 = uv_for(fi1, ck1, w_verts[w_start_idx].start_disp);
                let auv: Vec<Vec2> = if has_uv {
                    (0..=s).map(|j| u0.lerp(u1, j as f32 / s as f32)).collect()
                } else {
                    Vec::new()
                };

                end_arcs.insert((v_u32, nbr), (arc.clone(), auv.clone()));
                se_arcs.push(arc);
                se_arc_uvs.push(auv);
                se_apices.push(apex);
            }
        }

        // Record face-corner replacements for every face in every wedge.
        for (wi, w) in plan.wedges.iter().enumerate() {
            let wv_info = &w_verts[wi];
            let fs = w.face_start;
            let fl = w.face_len;
            if w.single_point {
                for j in 0..fl {
                    let (fi, ck) = fan.faces[fs + j];
                    corner_repl[fi][ck] = Some(vec![(wv_info.start_id, uv_for(fi, ck, wv_info.start_disp))]);
                }
            } else if w.open_first {
                let vid = wv_info.v_mid_id.unwrap();
                let (fi_last, ck_last) = fan.faces[fs + fl - 1];
                corner_repl[fi_last][ck_last] =
                    Some(vec![(wv_info.end_id, uv_for(fi_last, ck_last, wv_info.end_disp))]);
                let (fi_prev, ck_prev) = fan.faces[fs + fl - 2];
                corner_repl[fi_prev][ck_prev] = Some(vec![
                    (wv_info.end_id, uv_for(fi_prev, ck_prev, wv_info.end_disp)),
                    (vid, uv_for(fi_prev, ck_prev, Vec3::ZERO)),
                ]);
                for j in 0..(fl - 2) {
                    let (fi, ck) = fan.faces[fs + j];
                    corner_repl[fi][ck] = Some(vec![(vid, uv_for(fi, ck, Vec3::ZERO))]);
                }
            } else if w.open_last {
                let vid = wv_info.v_mid_id.unwrap();
                let (fi_first, ck_first) = fan.faces[fs];
                corner_repl[fi_first][ck_first] =
                    Some(vec![(wv_info.start_id, uv_for(fi_first, ck_first, wv_info.start_disp))]);
                let (fi_next, ck_next) = fan.faces[fs + 1];
                corner_repl[fi_next][ck_next] = Some(vec![
                    (vid, uv_for(fi_next, ck_next, Vec3::ZERO)),
                    (wv_info.start_id, uv_for(fi_next, ck_next, wv_info.start_disp)),
                ]);
                for j in 2..fl {
                    let (fi, ck) = fan.faces[fs + j];
                    corner_repl[fi][ck] = Some(vec![(vid, uv_for(fi, ck, Vec3::ZERO))]);
                }
            } else {
                let (fi_a, ck_a) = fan.faces[fs];
                let (fi_b, ck_b) = fan.faces[fs + fl - 1];
                corner_repl[fi_a][ck_a] =
                    Some(vec![(wv_info.start_id, uv_for(fi_a, ck_a, wv_info.start_disp))]);
                corner_repl[fi_b][ck_b] =
                    Some(vec![(wv_info.end_id, uv_for(fi_b, ck_b, wv_info.end_disp))]);

                if fl == 3 {
                    let (fi_mid, ck_mid) = fan.faces[fs + 1];
                    if fan.closed && k_sel == 1 {
                        // Single selected edge at valence-3 vertex: the opposite face
                        // absorbs the full bevel arc directly (no corner patch needed).
                        let mut repl = Vec::with_capacity(s + 1);
                        let uv0 = if has_uv { mesh.uvs[fi_mid][ck_mid] } else { Vec2::ZERO };
                        let uv_e = uv_for(fi_mid, ck_mid, wv_info.end_disp);
                        let uv_s = uv_for(fi_mid, ck_mid, wv_info.start_disp);
                        for (j, &arc_vid) in se_arcs[0].iter().enumerate().take(s + 1) {
                            let t = j as f32 / s as f32;
                            let (a, b) = profile_weights(t, profile);
                            let u = uv0 + (uv_e - uv0) * a + (uv_s - uv0) * b;
                            repl.push((arc_vid, u));
                        }
                        corner_repl[fi_mid][ck_mid] = Some(repl);
                    } else {
                        corner_repl[fi_mid][ck_mid] = Some(vec![
                            (wv_info.end_id, uv_for(fi_mid, ck_mid, wv_info.end_disp)),
                            (wv_info.start_id, uv_for(fi_mid, ck_mid, wv_info.start_disp)),
                        ]);
                    }
                } else {
                    let vid = wv_info.v_mid_id.unwrap();
                    let cap_d = plan.cap_disp * wv;
                    let (fi_1, ck_1) = fan.faces[fs + 1];
                    let (fi_m, ck_m) = fan.faces[fs + fl - 2];
                    corner_repl[fi_1][ck_1] = Some(vec![
                        (vid, uv_for(fi_1, ck_1, cap_d)),
                        (wv_info.start_id, uv_for(fi_1, ck_1, wv_info.start_disp)),
                    ]);
                    corner_repl[fi_m][ck_m] = Some(vec![
                        (wv_info.end_id, uv_for(fi_m, ck_m, wv_info.end_disp)),
                        (vid, uv_for(fi_m, ck_m, cap_d)),
                    ]);
                    for j in 2..(fl - 2) {
                        let (fi, ck) = fan.faces[fs + j];
                        corner_repl[fi][ck] = Some(vec![(vid, uv_for(fi, ck, cap_d))]);
                    }
                }
            }
        }

        // Emit corner patch faces for closed vertices that need one.
        if !fan.closed {
            continue;
        }
        let min_fi = fan.faces.iter().map(|&(fi, _)| fi).min().unwrap_or(0);
        let center_mat = if has_fm { mesh.face_material(min_fi) } else { 0 };

        if k_sel == 1 {
            if d >= 4 {
                let vid = w_verts[0].v_mid_id.unwrap();
                let u_cap = if has_uv {
                    (se_arc_uvs[0][0] + se_arc_uvs[0][s]) * 0.5
                } else {
                    Vec2::ZERO
                };
                for j in 0..s {
                    let tri = vec![vid, se_arcs[0][j], se_arcs[0][j + 1]];
                    let tu = if has_uv {
                        vec![u_cap, se_arc_uvs[0][j], se_arc_uvs[0][j + 1]]
                    } else {
                        Vec::new()
                    };
                    out.push_face(tri, tu, center_mat);
                }
            }
        } else if is_shared_miter {
            // Two selected edges meet cleanly along a shared miter arc: no patch needed.
        } else if k_sel >= 3 && plan.wedges.iter().all(|w| w.single_point) {
            // `arcs[i]` must start at `w_verts[i]` and end at `w_verts[(i + 1) % k_sel]`.
            let sector_mats: Vec<u16> = plan
                .wedges
                .iter()
                .map(|w| {
                    if has_fm {
                        mesh.face_material(fan.faces[w.face_start].0)
                    } else {
                        0
                    }
                })
                .collect();
            emit_corner_grid(
                &mut out,
                v_pos,
                s,
                profile,
                &se_arcs,
                &se_arc_uvs,
                &se_apices,
                &sector_mats,
                center_mat,
            );
        } else if k_sel == 2
            && ((plan.wedges[0].single_point && plan.wedges[1].face_len == 3)
                || (plan.wedges[1].single_point && plan.wedges[0].face_len == 3))
        {
            // Two selected edges with a single-point wedge on one side and one
            // spanning face on the other: clean 1-triangle + `(s - 1)`-quad fan.
            let m_single = if plan.wedges[0].single_point { 0 } else { 1 };
            let m_triple = 1 - m_single;
            let p_single = w_verts[m_single].start_id;
            // `arc_in` enters `p_single` (`SE_{m_triple}`: `P_end -> p_single`),
            // `arc_out` leaves `p_single` (`SE_{m_single}`: `p_single -> P_start`).
            let arc_in = &se_arcs[m_triple];
            let arc_out = &se_arcs[m_single];
            let uv_in = &se_arc_uvs[m_triple];
            let uv_out = &se_arc_uvs[m_single];

            let tri = vec![arc_in[s - 1], p_single, arc_out[1]];
            let tu = if has_uv {
                vec![uv_in[s - 1], uv_out[0], uv_out[1]]
            } else {
                Vec::new()
            };
            out.push_face(tri, tu, center_mat);
            for j in 1..s {
                let q = vec![arc_in[s - j - 1], arc_in[s - j], arc_out[j], arc_out[j + 1]];
                let qu = if has_uv {
                    vec![uv_in[s - j - 1], uv_in[s - j], uv_out[j], uv_out[j + 1]]
                } else {
                    Vec::new()
                };
                out.push_face(q, qu, center_mat);
            }
        } else {
            // General mixed-wedge corner loop around `v`.
            let mut loop_v: Vec<u32> = Vec::with_capacity(k_sel * (s + 2));
            let mut loop_u: Vec<Vec2> = if has_uv { Vec::with_capacity(k_sel * (s + 2)) } else { Vec::new() };
            for m in 0..k_sel {
                for j in 0..s {
                    loop_v.push(se_arcs[m][j]);
                    if has_uv {
                        loop_u.push(se_arc_uvs[m][j]);
                    }
                }
                let next_w = (m + 1) % k_sel;
                if !plan.wedges[next_w].single_point {
                    loop_v.push(w_verts[next_w].start_id);
                    if has_uv {
                        loop_u.push(se_arc_uvs[m][s]);
                    }
                    if let Some(vid) = w_verts[next_w].v_mid_id {
                        loop_v.push(vid);
                        if has_uv {
                            loop_u.push((se_arc_uvs[m][s] + se_arc_uvs[next_w][0]) * 0.5);
                        }
                    }
                }
            }
            let l_len = loop_v.len();
            if l_len >= 3 {
                if s == 1 {
                    out.push_face(loop_v, loop_u, center_mat);
                } else {
                    let inv_l = 1.0 / l_len as f32;
                    let c_avg: Vec3 =
                        loop_v.iter().map(|&id| out.verts[id as usize]).sum::<Vec3>() * inv_l;
                    let p_c = c_avg + (v_pos - c_avg) * corner_profile_height(profile);
                    let cid = out.verts.len() as u32;
                    out.verts.push(p_c);
                    let u_c = if has_uv {
                        loop_u.iter().copied().sum::<Vec2>() * inv_l
                    } else {
                        Vec2::ZERO
                    };
                    for i in 0..l_len {
                        let j = if i + 1 < l_len { i + 1 } else { 0 };
                        let tri = vec![cid, loop_v[i], loop_v[j]];
                        let tu = if has_uv {
                            vec![u_c, loop_u[i], loop_u[j]]
                        } else {
                            Vec::new()
                        };
                        out.push_face(tri, tu, center_mat);
                    }
                }
            }
        }
    }

    // Rebuild all original faces in place at indices `0..nf`.
    for (fi, f) in mesh.faces.iter().enumerate() {
        let mut nf_row = Vec::with_capacity(f.len());
        let mut nu_row = if has_uv { Vec::with_capacity(f.len()) } else { Vec::new() };
        for (k, &vi) in f.iter().enumerate() {
            if let Some(ref repl) = corner_repl[fi][k] {
                for &(vid, uv) in repl {
                    nf_row.push(vid);
                    if has_uv {
                        nu_row.push(uv);
                    }
                }
            } else {
                nf_row.push(untouched_map[vi as usize]);
                if has_uv {
                    nu_row.push(mesh.uvs[fi][k]);
                }
            }
        }
        out.faces[fi] = nf_row;
        if has_uv {
            out.uvs[fi] = nu_row;
        }
        if has_fm {
            out.mats[fi] = mesh.face_material(fi);
        }
    }

    // Emit the `s` bevel strip quads along every beveled edge.
    let mut beveled = 0usize;
    for &(a, b) in &sel_edges {
        let Some(&me) = medges.get(&(a, b)) else {
            continue;
        };
        let (Some(arc_a), Some(arc_b)) = (end_arcs.get(&(a, b)), end_arcs.get(&(b, a))) else {
            continue;
        };
        let mat = if has_fm {
            mesh.face_material(me.f_fwd.min(me.f_bwd))
        } else {
            0
        };
        for j in 0..s {
            let a0 = arc_a.0[j];
            let a1 = arc_a.0[j + 1];
            let b0 = arc_b.0[s - j];
            let b1 = arc_b.0[s - j - 1];
            let q = vec![a0, b0, b1, a1];
            let qu = if has_uv {
                vec![
                    arc_a.1[j],
                    arc_b.1[s - j],
                    arc_b.1[s - j - 1],
                    arc_a.1[j + 1],
                ]
            } else {
                Vec::new()
            };
            out.push_face(q, qu, mat);
        }
        beveled += 1;
    }

    mesh.verts = nverts;
    mesh.faces = nfaces;
    mesh.uvs = nuvs;
    if has_fm {
        mesh.face_materials = nmats;
        mesh.compact_face_materials();
    }
    mesh.sculpt_mask.clear();
    mesh.vcolors.clear();
    mesh.seams.clear();
    mesh.sharp_edges.clear();
    mesh.vertex_groups.clear();
    beveled
}

/// Dissolves edges between pairs of faces: each pair becomes one face.
pub fn dissolve_edges(mesh: &mut Mesh, edges: &[(u32, u32)]) -> usize {
    if edges.is_empty() || mesh.faces.is_empty() {
        return 0;
    }
    let mut done = 0;
    let has_uv = !mesh.uvs.is_empty() && mesh.uvs.len() == mesh.faces.len();
    let mut ef = edge_faces_fast(mesh);
    let mut deleted = vec![false; mesh.faces.len()];

    for &(a, b) in edges {
        let e = edge_key(a, b);
        let Some(fl) = ef.get(&e) else { continue };
        let mut live = [usize::MAX; 2];
        let mut live_n = 0usize;
        for &fi in fl {
            if !deleted[fi] {
                if live_n < 2 {
                    live[live_n] = fi;
                }
                live_n += 1;
            }
        }
        if live_n != 2 || live[0] == live[1] {
            continue;
        }
        let (f1, f2) = (live[0], live[1]);
        let fa = &mesh.faces[f1];
        let fb = &mesh.faces[f2];
        let Some(ka) = corner_of(fa, e.0) else {
            continue;
        };
        let Some(kb) = corner_of(fa, e.1) else {
            continue;
        };
        let n1 = fa.len();
        let n2 = fb.len();
        let ab = fa[(ka + 1) % n1] == e.1;
        let (start1, end1) = if ab { (kb, ka) } else { (ka, kb) };

        let mut poly = Vec::with_capacity(n1 + n2);
        let mut pu = if has_uv { Vec::with_capacity(n1 + n2) } else { Vec::new() };
        let mut k = start1;
        loop {
            poly.push(fa[k]);
            if has_uv {
                pu.push(mesh.uvs[f1][k]);
            }
            if k == end1 {
                break;
            }
            k = if k + 1 < n1 { k + 1 } else { 0 };
        }
        let end_v = fa[end1];
        let start_v = fa[start1];
        let Some(kb2) = corner_of(fb, end_v) else {
            continue;
        };
        let mut k2 = if kb2 + 1 < n2 { kb2 + 1 } else { 0 };
        while fb[k2] != start_v {
            poly.push(fb[k2]);
            if has_uv {
                pu.push(mesh.uvs[f2][k2]);
            }
            k2 = if k2 + 1 < n2 { k2 + 1 } else { 0 };
        }
        if poly.len() < 3 {
            continue;
        }
        // Incrementally update `ef` instead of rebuilding it for every dissolved edge.
        for &old_fi in &[f1, f2] {
            let f = &mesh.faces[old_fi];
            let flen = f.len();
            for j in 0..flen {
                let ek = edge_key(f[j], f[if j + 1 < flen { j + 1 } else { 0 }]);
                if let Some(list) = ef.get_mut(&ek) {
                    list.retain(|&x| x != old_fi);
                }
            }
        }
        let plen = poly.len();
        for j in 0..plen {
            let ek = edge_key(poly[j], poly[if j + 1 < plen { j + 1 } else { 0 }]);
            ef.entry(ek).or_default().push(f1);
        }
        mesh.faces[f1] = poly;
        if has_uv {
            mesh.uvs[f1] = pu;
        }
        deleted[f2] = true;
        done += 1;
    }

    if done > 0 {
        let has_fm = mesh.has_face_materials();
        let orig_nf = deleted.len();
        let mut fi = 0;
        mesh.faces.retain(|_| {
            let keep = !deleted[fi];
            fi += 1;
            keep
        });
        if has_uv {
            let mut fi = 0;
            mesh.uvs.retain(|_| {
                let keep = !deleted[fi];
                fi += 1;
                keep
            });
        }
        if has_fm {
            if mesh.face_materials.len() < orig_nf {
                mesh.face_materials.resize(orig_nf, 0);
            }
            let mut fi = 0;
            mesh.face_materials.retain(|_| {
                let keep = !deleted[fi];
                fi += 1;
                keep
            });
            mesh.compact_face_materials();
        }
    }
    done
}

/// Dissolves vertices: if valence 2, combines adjacent edges; if >2, dissolves spokes and merges faces.
pub fn dissolve_verts(mesh: &mut Mesh, verts: &[u32]) -> usize {
    let mut done = 0;
    let has_uv = !mesh.uvs.is_empty() && mesh.uvs.len() == mesh.faces.len();
    for &v in verts {
        let around: Vec<usize> = (0..mesh.faces.len())
            .filter(|&i| corner_of(&mesh.faces[i], v).is_some())
            .collect();
        if around.is_empty() {
            continue;
        }
        // Edges incident to `v` can only belong to faces in `around`.
        let mut local_ef: FastHashMap<(u32, u32), usize> = fast_map_with_capacity(around.len() * 2);
        for &fi in &around {
            let f = &mesh.faces[fi];
            let flen = f.len();
            for k in 0..flen {
                let a = f[k];
                let b = f[if k + 1 < flen { k + 1 } else { 0 }];
                if a == v || b == v {
                    *local_ef.entry(edge_key(a, b)).or_default() += 1;
                }
            }
        }
        let edges_at = local_ef.len();
        if edges_at == 2 {
            for fi in around {
                if mesh.faces[fi].len() <= 3 {
                    continue;
                }
                if let Some(k) = corner_of(&mesh.faces[fi], v) {
                    mesh.faces[fi].remove(k);
                    if has_uv {
                        mesh.uvs[fi].remove(k);
                    }
                }
            }
            done += 1;
            continue;
        }
        let mut spokes: Vec<(u32, u32)> = local_ef
            .into_iter()
            .filter_map(|(e, count)| (count == 2).then_some(e))
            .collect();
        if spokes.len() < 2 {
            continue;
        }
        spokes.pop();
        dissolve_edges(mesh, &spokes);

        for fi in 0..mesh.faces.len() {
            if corner_of(&mesh.faces[fi], v).is_none() {
                continue;
            }
            let mut lf = mesh.faces[fi].clone();
            let mut lu = if has_uv {
                mesh.uvs[fi].clone()
            } else {
                Vec::new()
            };
            for k in (0..lf.len()).rev() {
                if lf[k] == v {
                    lf.remove(k);
                    if has_uv {
                        lu.remove(k);
                    }
                }
            }
            for k in (0..lf.len()).rev() {
                if lf.len() > 3 && lf[k] == lf[(k + 1) % lf.len()] {
                    lf.remove(k);
                    if has_uv {
                        lu.remove(k);
                    }
                }
            }
            if lf.len() >= 3 {
                mesh.faces[fi] = lf;
                if has_uv {
                    mesh.uvs[fi] = lu;
                }
            }
        }
        done += 1;
    }
    mesh.remove_loose();
    done
}

/// Open boundary directed edges (a -> b) in the direction of their face.
pub fn border_next(mesh: &Mesh) -> HashMap<u32, Vec<u32>> {
    let ef = edge_faces_fast(mesh);
    let mut next: HashMap<u32, Vec<u32>> = HashMap::new();
    for (&(a, b), fl) in &ef {
        if fl.len() != 1 {
            continue;
        }
        let f = &mesh.faces[fl[0]];
        let n = f.len();
        for k in 0..n {
            let p = f[k];
            let q = f[if k + 1 < n { k + 1 } else { 0 }];
            if (p == a && q == b) || (p == b && q == a) {
                next.entry(p).or_default().push(q);
                break;
            }
        }
    }
    next
}

/// Every boundary hole as a closed list of vertices in the direction its faces run.
pub fn border_loops(mesh: &Mesh) -> Vec<Vec<u32>> {
    let next = border_next(mesh);
    let mut used: HashSet<(u32, u32)> = HashSet::new();
    let mut loops = Vec::new();
    for (&k, list) in &next {
        for &first in list {
            if used.contains(&edge_key(k, first)) {
                continue;
            }
            let mut loop_verts = vec![k];
            let mut cur = k;
            let mut nx = first;
            let mut closed = false;
            for _guard in 0..100_000 {
                used.insert(edge_key(cur, nx));
                if nx == loop_verts[0] {
                    closed = true;
                    break;
                }
                loop_verts.push(nx);
                let Some(l) = next.get(&nx) else { break };
                let mut pick = None;
                for &c in l {
                    if !used.contains(&edge_key(nx, c)) {
                        pick = Some(c);
                        break;
                    }
                }
                let Some(p) = pick else { break };
                cur = nx;
                nx = p;
            }
            if closed && loop_verts.len() >= 3 {
                loops.push(loop_verts);
            }
        }
    }
    loops
}

/// Fills open boundary holes touching `touch` (all holes if None). Returns faces created.
pub fn fill_holes(mesh: &mut Mesh, touch: Option<&HashSet<u32>>) -> usize {
    let loops = border_loops(mesh);
    let mut n = 0;
    for loop_verts in loops {
        if let Some(t) = touch {
            let hit = loop_verts.iter().any(|v| t.contains(v));
            if !hit {
                continue;
            }
        }
        let mut f = loop_verts;
        f.reverse();
        let u = mesh.planar_face_uv(&f);
        mesh.faces.push(f);
        mesh.push_face_uv(u);
        if mesh.has_face_materials() {
            mesh.push_face_material(0);
        }
        n += 1;
    }
    n
}

/// Joins two borders (made of the chosen open edges) with quad faces.
pub fn bridge(mesh: &mut Mesh, chosen: &HashSet<(u32, u32)>) -> Result<usize, String> {
    let next = border_next(mesh);
    let mut dir: HashMap<u32, u32> = HashMap::new();
    let mut into: HashMap<u32, u32> = HashMap::new();
    for (&k, list) in &next {
        for &b in list {
            let ek = edge_key(k, b);
            if chosen.contains(&ek) && !dir.contains_key(&k) && !into.contains_key(&b) {
                dir.insert(k, b);
                into.insert(b, k);
            }
        }
    }
    if dir.len() < 2 {
        return Err("Select edges from the border of two holes (open edges)".into());
    }
    let mut chains: Vec<Vec<u32>> = Vec::new();
    let mut closed_flags: Vec<bool> = Vec::new();
    let mut seen: HashSet<u32> = HashSet::new();
    let mut starts: Vec<u32> = Vec::new();
    for &v in dir.keys() {
        if !into.contains_key(&v) {
            starts.push(v);
        }
    }
    for &v in dir.keys() {
        if into.contains_key(&v) {
            starts.push(v);
        }
    }
    for s in starts {
        if seen.contains(&s) {
            continue;
        }
        let mut c = vec![s];
        seen.insert(s);
        let mut cur = s;
        let mut closed = false;
        for _g in 0..100_000 {
            let Some(&nx) = dir.get(&cur) else { break };
            if nx == s {
                closed = true;
                break;
            }
            if seen.contains(&nx) {
                break;
            }
            c.push(nx);
            seen.insert(nx);
            cur = nx;
        }
        chains.push(c);
        closed_flags.push(closed);
    }
    if chains.len() != 2 {
        return Err("Select exactly two borders".into());
    }
    let a_chain = &chains[0];
    let b_chain = &chains[1];
    let ring = closed_flags[0] && closed_flags[1];
    if closed_flags[0] != closed_flags[1] {
        return Err("Both borders must be the same type: two closed loops or two open rows".into());
    }
    if a_chain.len() != b_chain.len() {
        return Err("Both borders must have the same vertex count".into());
    }
    let n = a_chain.len();
    let mut best = 0;
    if ring {
        let mut best_d = f32::MAX;
        for off in 0..n {
            let mut d = 0.0;
            for (i, &a) in a_chain.iter().enumerate() {
                let idx = ((off as isize - i as isize).rem_euclid(n as isize)) as usize;
                d += mesh.verts[a as usize]
                    .distance_squared(mesh.verts[b_chain[idx] as usize]);
            }
            if d < best_d {
                best_d = d;
                best = off;
            }
        }
    }
    let m = if ring { n } else { n - 1 };
    let has_uv = !mesh.uvs.is_empty() && mesh.uvs.len() == mesh.faces.len();
    for i in 0..m {
        let a0 = a_chain[i];
        let a1 = a_chain[(i + 1) % n];
        let b0 = if ring {
            b_chain[((best as isize - i as isize).rem_euclid(n as isize)) as usize]
        } else {
            b_chain[n - 1 - i]
        };
        let b1 = if ring {
            b_chain[((best as isize - i as isize - 1).rem_euclid(n as isize)) as usize]
        } else {
            b_chain[n - 2 - i]
        };
        mesh.faces.push(vec![a1, a0, b0, b1]);
        if has_uv {
            let mf = m as f32;
            mesh.uvs.push(vec![
                Vec2::new((i + 1) as f32 / mf, 0.0),
                Vec2::new(i as f32 / mf, 0.0),
                Vec2::new(i as f32 / mf, 1.0),
                Vec2::new((i + 1) as f32 / mf, 1.0),
            ]);
        }
        if mesh.has_face_materials() {
            mesh.push_face_material(0);
        }
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::Primitive;

    fn valid(mesh: &Mesh, closed: bool) {
        for f in &mesh.faces {
            assert!(f.len() >= 3);
            assert_eq!(f.iter().collect::<HashSet<_>>().len(), f.len());
            assert!(f.iter().all(|&v| (v as usize) < mesh.verts.len()));
            assert!(mesh.face_normal(f).length() > 0.9);
        }
        assert!(mesh.verts.iter().all(|v| v.is_finite()));
        if mesh.has_uvs() {
            for (f, uv) in mesh.faces.iter().zip(&mesh.uvs) {
                assert_eq!(f.len(), uv.len());
                assert!(uv.iter().all(|v| v.is_finite()));
            }
        }
        if closed {
            for (&(a, b), faces) in &edge_faces(mesh) {
                assert_eq!(faces.len(), 2, "open edge {a}-{b}");
                let directed = |fi: usize| {
                    let f = &mesh.faces[fi];
                    let k = corner_of(f, a).unwrap();
                    f[(k + 1) % f.len()] == b
                };
                assert_ne!(directed(faces[0]), directed(faces[1]), "winding {a}-{b}");
            }
        }
    }

    #[test]
    fn topology_and_uvs_survive_modeling() {
        let mut mesh = Primitive::Cube.build();
        mesh.unwrap_smart(None);
        let e = edge_key(mesh.faces[0][0], mesh.faces[0][1]);
        loop_cut(&mut mesh, e, 0.5);
        valid(&mesh, true);
        assert!(knife_plane(&mut mesh, Vec3::new(0.13, 0.0, 0.0), Vec3::X, |_| true) > 0);
        valid(&mesh, true);
        bevel_all(&mut mesh, 0.03);
        valid(&mesh, true);
    }

    #[test]
    fn no_op_and_bounded_knife() {
        let mut mesh = Primitive::Cube.build();
        let original = mesh.clone();
        assert!(!connect(&mut mesh, 0, 0));
        assert_eq!(loop_cut(&mut mesh, (999, 1000), 0.5), 0);
        assert_eq!(knife_plane(&mut mesh, Vec3::ZERO, Vec3::X, |_| false), 0);
        assert_eq!(mesh, original);
    }

    #[test]
    fn fill_only_selected_hole_and_bridge_rows() {
        let mut mesh = Primitive::Cube.build();
        mesh.faces.remove(1);
        mesh.faces.remove(0);
        mesh.uvs.clear();
        let borders = border_loops(&mesh);
        assert_eq!(borders.len(), 2);
        let touch = [borders[0][0]].into_iter().collect();
        assert_eq!(fill_holes(&mut mesh, Some(&touch)), 1);
        assert_eq!(border_loops(&mesh).len(), 1);
        assert_eq!(fill_holes(&mut mesh, None), 1);
        valid(&mesh, true);

        let mut mesh = Mesh::new(
            vec![
                Vec3::ZERO,
                Vec3::X,
                Vec3::Y,
                Vec3::Z,
                Vec3::X + Vec3::Z,
                Vec3::Y + Vec3::Z,
            ],
            vec![vec![0, 1, 2], vec![5, 4, 3]],
        );
        let chosen = [edge_key(0, 1), edge_key(3, 4)].into_iter().collect();
        assert_eq!(bridge(&mut mesh, &chosen), Ok(1));
        valid(&mesh, false);
    }

    #[test]
    fn dissolve_center_preserves_boundary_and_uvs() {
        let mut mesh = crate::primitives::plane(2.0).subdivide(false);
        mesh.unwrap_smart(None);
        let center = mesh.verts.iter().position(|v| v.length() < 0.001).unwrap() as u32;
        assert_eq!(dissolve_verts(&mut mesh, &[center]), 1);
        assert_eq!(mesh.faces.len(), 1);
        valid(&mesh, false);
        assert_eq!(border_loops(&mesh).len(), 1);
    }

    #[test]
    fn test_loop_and_ring_cube() {
        let cube = Primitive::Cube.build();
        let e0 = edge_key(cube.faces[0][0], cube.faces[0][1]);
        let r = ring(&cube, e0);
        assert_eq!(r.len(), 4, "Cube ring should have 4 edges");
        // On a base cube, vertices have valence 3, so loop stops at corners:
        let l_corner = loop_edges(&cube, e0);
        assert_eq!(l_corner.len(), 1);

        // Subdivided cube has valence-4 vertices:
        let sub = cube.subdivide(false);
        // Find an interior edge between valence-4 vertices
        let nb = neighbors(&sub);
        let mut inner_edge = None;
        for [a, b] in sub.edges() {
            if nb.get(&a).map_or(0, |v| v.len()) == 4 && nb.get(&b).map_or(0, |v| v.len()) == 4 {
                inner_edge = Some(edge_key(a, b));
                break;
            }
        }
        let e_sub =
            inner_edge.expect("subdivided cube has interior edge between valence 4 vertices");
        let l = loop_edges(&sub, e_sub);
        assert_eq!(l.len(), 8, "Loop around subdivided cube has 8 edges");
    }

    #[test]
    fn test_loop_cut_cube() {
        let mut cube = Primitive::Cube.build();
        let e0 = edge_key(cube.faces[0][0], cube.faces[0][1]);
        let cuts = loop_cut(&mut cube, e0, 0.5);
        assert_eq!(cuts, 4, "Loop cut across cube should split 4 quads");
        // A cube has 6 faces; splitting 4 quads adds 4 faces -> 10 faces.
        assert_eq!(cube.faces.len(), 10);
    }

    #[test]
    fn test_bevel_all_cube() {
        let mut cube = Primitive::Cube.build();
        let orig_faces = cube.faces.len();
        bevel_all(&mut cube, 0.1);
        // Beveled cube has:
        // 6 original faces (shrunk) + 12 edge strip quads + 8 corner triangle faces = 26 faces.
        assert_eq!(cube.faces.len(), orig_faces + 12 + 8);
        assert_eq!(cube.verts.len(), 24);
    }

    #[test]
    fn test_connect_and_chain() {
        let mut cube = Primitive::Cube.build();
        let f0 = cube.faces[0].clone();
        // f0 has 4 vertices: f0[0], f0[1], f0[2], f0[3]
        // Connect f0[0] and f0[2]
        let ok = connect(&mut cube, f0[0], f0[2]);
        assert!(ok);
        assert_eq!(cube.faces.len(), 7); // 6 + 1
    }

    #[test]
    fn test_dissolve_edge() {
        let mut cube = Primitive::Cube.build();
        let f0 = cube.faces[0].clone();
        connect(&mut cube, f0[0], f0[2]);
        assert_eq!(cube.faces.len(), 7);
        // Dissolve the newly formed edge
        let done = dissolve_edges(&mut cube, &[edge_key(f0[0], f0[2])]);
        assert_eq!(done, 1);
        assert_eq!(cube.faces.len(), 6);
    }

    #[test]
    fn test_fill_holes_and_bridge() {
        // Build an open cylinder or two separate rings
        let mut mesh = Mesh::new(
            vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(1.0, 1.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
                Vec3::new(1.0, 0.0, 1.0),
                Vec3::new(1.0, 1.0, 1.0),
                Vec3::new(0.0, 1.0, 1.0),
            ],
            vec![
                vec![0, 1, 2, 3], // bottom face
                vec![7, 6, 5, 4], // top face
            ],
        );
        // Open edges on bottom face: none, it's closed.
        // Wait: boundary loops of bottom face is its 4 edges, top face has 4 edges.
        let loops = border_loops(&mesh);
        assert_eq!(loops.len(), 2);
        let filled = fill_holes(&mut mesh, None);
        assert_eq!(filled, 2);

        // Test bridge between two rings
        let mut bridge_mesh = Mesh::new(
            vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(1.0, 1.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(0.0, 0.0, 2.0),
                Vec3::new(1.0, 0.0, 2.0),
                Vec3::new(1.0, 1.0, 2.0),
                Vec3::new(0.0, 1.0, 2.0),
            ],
            vec![vec![0, 1, 2, 3], vec![7, 6, 5, 4]],
        );
        let chosen: HashSet<(u32, u32)> = [
            edge_key(0, 1),
            edge_key(1, 2),
            edge_key(2, 3),
            edge_key(3, 0),
            edge_key(4, 5),
            edge_key(5, 6),
            edge_key(6, 7),
            edge_key(7, 4),
        ]
        .into_iter()
        .collect();

        let br = bridge(&mut bridge_mesh, &chosen);
        assert!(br.is_ok());
        assert_eq!(br.unwrap(), 4);
    }

    #[test]
    fn dissolve_multiple_edges_updates_topology_incrementally() {
        let mut m = crate::primitives::grid(4, 4.0);
        assert_eq!(m.faces.len(), 16);
        // Dissolve all 3 interior vertical edges of the bottom row of quads.
        let edges = vec![edge_key(1, 6), edge_key(2, 7), edge_key(3, 8)];
        let done = dissolve_edges(&mut m, &edges);
        assert_eq!(done, 3);
        assert_eq!(m.faces.len(), 13);
        valid(&m, false);
    }

    fn signed_volume(m: &Mesh) -> f32 {
        m.triangles()
            .map(|[a, b, c]| {
                m.verts[a as usize].dot(m.verts[b as usize].cross(m.verts[c as usize])) / 6.0
            })
            .sum()
    }

    fn cube_with_materials() -> Mesh {
        let mut c = crate::primitives::cube(2.0);
        c.unwrap_box(None);
        for fi in 0..c.faces.len() {
            c.set_face_material(fi, (fi % 3) as u16);
        }
        c
    }

    fn top_face_index(m: &Mesh) -> usize {
        m.faces
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| m.face_center(a).z.total_cmp(&m.face_center(b).z))
            .unwrap()
            .0
    }

    fn bottom_face_index(m: &Mesh) -> usize {
        m.faces
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| m.face_center(a).z.total_cmp(&m.face_center(b).z))
            .unwrap()
            .0
    }

    #[test]
    fn bevel_edges_single_edge_on_cube_leaves_bottom_untouched() {
        for segments in [1u32, 2, 4] {
            let mut cube = cube_with_materials();
            let top_fi = top_face_index(&cube);
            let bot_fi = bottom_face_index(&cube);
            let orig_bot_pts: Vec<Vec3> = cube.faces[bot_fi]
                .iter()
                .map(|&v| cube.verts[v as usize])
                .collect();
            let e = edge_key(cube.faces[top_fi][0], cube.faces[top_fi][1]);

            let count = bevel_edges(
                &mut cube,
                &[e],
                BevelParams {
                    width: 0.25,
                    segments,
                    profile: 0.5,
                    clamp_overlap: true,
                },
            );
            assert_eq!(count, 1);
            assert_eq!(cube.faces.len(), 6 + segments as usize);
            valid(&cube, true);
            assert_eq!(cube.face_materials.len(), cube.faces.len());
            for fi in 0..6 {
                assert_eq!(cube.face_material(fi), (fi % 3) as u16);
            }
            // Bottom face must stay completely untouched.
            let new_bot_pts: Vec<Vec3> = cube.faces[bot_fi]
                .iter()
                .map(|&v| cube.verts[v as usize])
                .collect();
            assert_eq!(new_bot_pts, orig_bot_pts, "segments {segments}: bottom face moved");
            // Every face normal points outward on the cube.
            for f in &cube.faces {
                assert!(
                    cube.face_normal(f).dot(cube.face_center(f)) > 0.0,
                    "segments {segments}: face normal inward"
                );
            }
        }
    }

    #[test]
    fn bevel_edges_top_face_loop_on_cube_stays_all_quads_and_rounded() {
        for segments in [1u32, 2, 3, 4] {
            let mut cube = cube_with_materials();
            let top_fi = top_face_index(&cube);
            let bot_fi = bottom_face_index(&cube);
            let orig_bot_pts: Vec<Vec3> = cube.faces[bot_fi]
                .iter()
                .map(|&v| cube.verts[v as usize])
                .collect();
            let tf = cube.faces[top_fi].clone();
            let loop_es: Vec<(u32, u32)> = (0..4)
                .map(|k| edge_key(tf[k], tf[(k + 1) % 4]))
                .collect();

            let count = bevel_edges(
                &mut cube,
                &loop_es,
                BevelParams {
                    width: 0.2,
                    segments,
                    profile: 0.5,
                    clamp_overlap: true,
                },
            );
            assert_eq!(count, 4);
            assert_eq!(cube.faces.len(), 6 + 4 * segments as usize);
            assert!(cube.faces.iter().all(|f| f.len() == 4), "top loop bevel should be all quads");
            valid(&cube, true);
            assert_eq!(cube.face_materials.len(), cube.faces.len());
            let new_bot_pts: Vec<Vec3> = cube.faces[bot_fi]
                .iter()
                .map(|&v| cube.verts[v as usize])
                .collect();
            assert_eq!(new_bot_pts, orig_bot_pts);
            for f in &cube.faces {
                assert!(cube.face_normal(f).dot(cube.face_center(f)) > 0.0);
            }
            // Check circular arc curvature at segments == 4: vertices on the
            // beveled miter (x == y > 0.8, z > 0.8) lie at distance 0.2 from (0.8, 0.8, 0.8)
            // in the (x, z) cross-section.
            if segments == 4 {
                let mut arc_hits = 0usize;
                for &p in &cube.verts {
                    if p.x > 0.79 && p.y > 0.79 && p.z > 0.79 {
                        let r_xz = ((p.x - 0.8).powi(2) + (p.z - 0.8).powi(2)).sqrt();
                        assert!(
                            (r_xz - 0.2).abs() < 1e-4,
                            "expected circular radius 0.2 at {p:?}, got {r_xz}"
                        );
                        arc_hits += 1;
                    }
                }
                assert_eq!(arc_hits, 5);
            }
        }
    }

    #[test]
    fn bevel_all_ex_multi_segment_profiles_and_clamp_overlap() {
        let mut volumes = Vec::new();
        for profile in [0.0f32, 0.25, 0.5, 1.0] {
            let mut cube = cube_with_materials();
            bevel_all_ex(
                &mut cube,
                BevelParams {
                    width: 0.25,
                    segments: 4,
                    profile,
                    clamp_overlap: true,
                },
            );
            valid(&cube, true);
            assert_eq!(cube.face_materials.len(), cube.faces.len());
            for fi in 0..6 {
                assert_eq!(cube.face_material(fi), (fi % 3) as u16);
            }
            let vol = signed_volume(&cube);
            assert!(vol > 6.5 && vol <= 8.001, "profile {profile}: unexpected volume {vol}");
            volumes.push(vol);

            // At profile == 0.5, every vertex in the (+,+,+) octant corner
            // (x >= 0.75, y >= 0.75, z >= 0.75) lies on the sphere of radius
            // 0.25 centered at (0.75, 0.75, 0.75).
            if (profile - 0.5).abs() < 1e-6 {
                let center = Vec3::splat(0.75);
                let mut corner_pts = 0;
                for &p in &cube.verts {
                    if p.x >= 0.749 && p.y >= 0.749 && p.z >= 0.749 {
                        let r = p.distance(center);
                        assert!(
                            (r - 0.25).abs() < 0.005,
                            "corner vertex {p:?} off radius 0.25: {r}"
                        );
                        corner_pts += 1;
                    }
                }
                assert!(corner_pts >= 10, "expected full rounded corner patch, got {corner_pts}");
            }
        }
        // Concave < Flat < Circular < Sharp volumes!
        assert!(
            volumes[0] < volumes[1] && volumes[1] < volumes[2] && volumes[2] < volumes[3],
            "volumes should increase monotonically with profile: {volumes:?}"
        );

        // Odd segments (3) and even segments (2, 4) all produce closed manifolds.
        for segments in [1u32, 2, 3, 4] {
            let mut c = cube_with_materials();
            bevel_all_ex(
                &mut c,
                BevelParams {
                    width: 0.2,
                    segments,
                    profile: 0.5,
                    clamp_overlap: true,
                },
            );
            valid(&c, true);
            for f in &c.faces {
                assert!(c.face_normal(f).dot(c.face_center(f)) > 0.0);
            }
        }

        // Huge width with clamp_overlap=true must NEVER invert faces on a cube or tetrahedron.
        let mut huge_cube = cube_with_materials();
        bevel_all_ex(
            &mut huge_cube,
            BevelParams {
                width: 100.0,
                segments: 3,
                profile: 0.5,
                clamp_overlap: true,
            },
        );
        valid(&huge_cube, true);
        assert!(signed_volume(&huge_cube) > 3.0);
        for f in &huge_cube.faces {
            assert!(huge_cube.face_normal(f).dot(huge_cube.face_center(f)) > 0.0);
        }

        // Same for selective bevel at huge width.
        let mut huge_sel = cube_with_materials();
        let top_fi = top_face_index(&huge_sel);
        let tf = huge_sel.faces[top_fi].clone();
        let loop_es: Vec<(u32, u32)> = (0..4).map(|k| edge_key(tf[k], tf[(k + 1) % 4])).collect();
        bevel_edges(
            &mut huge_sel,
            &loop_es,
            BevelParams {
                width: 100.0,
                segments: 2,
                profile: 0.5,
                clamp_overlap: true,
            },
        );
        valid(&huge_sel, true);
        assert!(signed_volume(&huge_sel) > 5.0);
        for f in &huge_sel.faces {
            assert!(huge_sel.face_normal(f).dot(huge_sel.face_center(f)) > 0.0);
        }
    }

    #[test]
    fn bevel_edges_subdivided_cube_valence_four_patterns() {
        // Test k_sel = 1, 2 (opposite), 2 (adjacent L), 3 (T-junction) at valence-4 vertices!
        let sub = crate::primitives::cube(2.0).subdivide(false);
        let nb = neighbors(&sub);
        let v4 = (0..sub.verts.len() as u32)
            .find(|&v| nb.get(&v).is_some_and(|l| l.len() == 4))
            .expect("subdivided cube has valence-4 vertex");
        let adj = &nb[&v4];
        let ef = edge_faces(&sub);

        // 1 edge touching v4
        for segs in [1u32, 2, 3] {
            let mut m = sub.clone();
            assert_eq!(
                bevel_edges(
                    &mut m,
                    &[edge_key(v4, adj[0])],
                    BevelParams { width: 0.15, segments: segs, profile: 0.5, clamp_overlap: true }
                ),
                1
            );
            valid(&m, true);
        }

        // 2 opposite edges at v4 (straight loop segment)
        let f0 = &ef[&edge_key(v4, adj[0])];
        let opp = adj
            .iter()
            .copied()
            .find(|&u| u != adj[0] && !ef[&edge_key(v4, u)].iter().any(|fi| f0.contains(fi)))
            .unwrap();
        let adj_side = adj.iter().copied().find(|&u| u != adj[0] && u != opp).unwrap();
        let other_side = adj
            .iter()
            .copied()
            .find(|&u| u != adj[0] && u != opp && u != adj_side)
            .unwrap();

        for (label, sel) in [
            ("opposite-2", vec![edge_key(v4, adj[0]), edge_key(v4, opp)]),
            ("adjacent-2", vec![edge_key(v4, adj[0]), edge_key(v4, adj_side)]),
            ("t-junction-3", vec![edge_key(v4, adj[0]), edge_key(v4, adj_side), edge_key(v4, opp)]),
            ("cross-4", vec![edge_key(v4, adj[0]), edge_key(v4, adj_side), edge_key(v4, opp), edge_key(v4, other_side)]),
        ] {
            for segs in [1u32, 2, 3] {
                let mut m = sub.clone();
                let n = bevel_edges(
                    &mut m,
                    &sel,
                    BevelParams { width: 0.12, segments: segs, profile: 0.5, clamp_overlap: true },
                );
                assert_eq!(n, sel.len(), "{label} segs={segs}");
                valid(&m, true);
            }
        }
    }

    #[test]
    fn face_materials_survive_modeling_tools() {
        let mut m = cube_with_materials();
        let e = edge_key(m.faces[0][0], m.faces[0][1]);
        assert!(loop_cut(&mut m, e, 0.5) > 0);
        assert_eq!(m.face_materials.len(), m.faces.len());
        assert!(m.material_slot_count() == 3);
        valid(&m, true);

        assert!(knife_plane(&mut m, Vec3::new(0.17, 0.0, 0.0), Vec3::X, |_| true) > 0);
        assert_eq!(m.face_materials.len(), m.faces.len());
        valid(&m, true);

        let f0 = m.faces[0].clone();
        if f0.len() >= 4 {
            assert!(connect(&mut m, f0[0], f0[2]));
            assert_eq!(m.face_materials.len(), m.faces.len());
            assert_eq!(dissolve_edges(&mut m, &[edge_key(f0[0], f0[2])]), 1);
            assert_eq!(m.face_materials.len(), m.faces.len());
        }

        bevel_all(&mut m, 0.03);
        assert_eq!(m.face_materials.len(), m.faces.len());
        assert!(m.material_slot_count() == 3);
        valid(&m, true);
    }

    #[test]
    fn bevel_edges_open_mesh_and_tetrahedron_clamp_overlap() {
        // Open 2x2 grid: bevel one interior edge touching the open boundary.
        let mut grid = crate::primitives::grid(2, 2.0);
        grid.unwrap_box(None);
        grid.set_face_material(0, 1);
        grid.set_face_material(1, 2);
        let ef = edge_faces(&grid);
        let interior_edge = ef
            .iter()
            .find_map(|(&e, fl)| (fl.len() == 2).then_some(e))
            .unwrap();
        let n = bevel_edges(
            &mut grid,
            &[interior_edge],
            BevelParams {
                width: 0.15,
                segments: 2,
                profile: 0.5,
                clamp_overlap: true,
            },
        );
        assert_eq!(n, 1);
        valid(&grid, false);
        assert_eq!(grid.face_materials.len(), grid.faces.len());

        // Tetrahedron (all 60-degree triangles) with huge width & clamp_overlap:
        // must stay closed with outward normals and positive signed volume.
        let mut tet = Mesh::new(
            vec![
                Vec3::new(1.0, 1.0, 1.0),
                Vec3::new(1.0, -1.0, -1.0),
                Vec3::new(-1.0, 1.0, -1.0),
                Vec3::new(-1.0, -1.0, 1.0),
            ],
            vec![
                vec![0, 1, 2],
                vec![0, 3, 1],
                vec![0, 2, 3],
                vec![1, 3, 2],
            ],
        );
        assert!(signed_volume(&tet) > 2.5);
        tet.unwrap_smart(None);
        bevel_all_ex(
            &mut tet,
            BevelParams {
                width: 50.0,
                segments: 3,
                profile: 0.5,
                clamp_overlap: true,
            },
        );
        valid(&tet, true);
        assert!(signed_volume(&tet) > 0.5, "tet volume {}", signed_volume(&tet));
        for f in &tet.faces {
            assert!(tet.face_normal(f).dot(tet.face_center(f)) > 0.0);
        }
    }
}
