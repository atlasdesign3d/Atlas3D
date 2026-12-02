//! Modeling tools: bevel, loop cut, knife, connect, dissolve, bridge, hole filling,
//! edge loops and edge rings. Ported from ATLAS 3D (Unity).

use crate::mesh::{ekey, fast_map_with_capacity, fast_set_with_capacity, FastHashMap, FastHashSet, Mesh};
use glam::{Vec2, Vec3};
use std::collections::{HashMap, HashSet};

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
        mesh.faces[i] = p1;
        mesh.faces.push(p2);
        if has_uv {
            mesh.uvs[i] = u1;
            mesh.uvs.push(u2);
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

/// Bevels every edge of the mesh (corners included).
pub fn bevel_all(mesh: &mut Mesh, width: f32) {
    if mesh.faces.is_empty() || mesh.verts.is_empty() || width <= 1e-7 {
        return;
    }
    let nf = mesh.faces.len();
    let nv = mesh.verts.len();
    let total_corners: usize = mesh.faces.iter().map(Vec::len).sum();
    let ef = edge_faces_fast(mesh);
    let mut nverts = Vec::with_capacity(total_corners);
    let mut nfaces = Vec::with_capacity(nf + ef.len() + nv);
    let has_uv = !mesh.uvs.is_empty() && mesh.uvs.len() == nf;
    let mut nuvs = if has_uv { Vec::with_capacity(nf + ef.len() + nv) } else { Vec::new() };

    // Face corners pulled inwards along their two edges; corner (fi, k) is `face_start[fi] + k`.
    let mut face_start: Vec<u32> = Vec::with_capacity(nf);
    for i in 0..nf {
        let f = &mesh.faces[i];
        let n = f.len();
        let start = nverts.len() as u32;
        face_start.push(start);
        let mut u_row = if has_uv { vec![Vec2::ZERO; n] } else { Vec::new() };
        for k in 0..n {
            let prev = if k == 0 { n - 1 } else { k - 1 };
            let next = if k + 1 < n { k + 1 } else { 0 };
            let v = mesh.verts[f[k] as usize];
            let a = mesh.verts[f[prev] as usize];
            let b = mesh.verts[f[next] as usize];
            let da = a - v;
            let db = b - v;
            let la = da.length();
            let lb = db.length();
            let w = width.min(la * 0.45).min(lb * 0.45);
            let p = v
                + if la > 1e-7 { da * (w / la) } else { Vec3::ZERO }
                + if lb > 1e-7 { db * (w / lb) } else { Vec3::ZERO };
            nverts.push(p);

            if has_uv {
                let ua = mesh.uvs[i][prev];
                let ub = mesh.uvs[i][next];
                let uv0 = mesh.uvs[i][k];
                u_row[k] = uv0
                    + if la > 1e-7 { (ua - uv0) * (w / la) } else { Vec2::ZERO }
                    + if lb > 1e-7 { (ub - uv0) * (w / lb) } else { Vec2::ZERO };
            }
        }
        nfaces.push((start..start + n as u32).collect());
        if has_uv {
            nuvs.push(u_row);
        }
    }

    // Edge strips between adjacent faces of each edge.
    for (&(a, b), fl) in &ef {
        if fl.len() != 2 {
            continue;
        }
        let f1 = fl[0];
        let f2 = fl[1];
        let Some(a1) = corner_of(&mesh.faces[f1], a) else {
            continue;
        };
        let Some(b1) = corner_of(&mesh.faces[f1], b) else {
            continue;
        };
        let Some(a2) = corner_of(&mesh.faces[f2], a) else {
            continue;
        };
        let Some(b2) = corner_of(&mesh.faces[f2], b) else {
            continue;
        };

        let f1_len = mesh.faces[f1].len();
        let f1ab = mesh.faces[f1][(a1 + 1) % f1_len] == b;
        let s1 = face_start[f1];
        let s2 = face_start[f2];
        let q = if f1ab {
            vec![s1 + b1 as u32, s1 + a1 as u32, s2 + a2 as u32, s2 + b2 as u32]
        } else {
            vec![s1 + a1 as u32, s1 + b1 as u32, s2 + b2 as u32, s2 + a2 as u32]
        };
        nfaces.push(q);
        if has_uv {
            nuvs.push(vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(1.0, 1.0),
                Vec2::new(0.0, 1.0),
            ]);
        }
    }

    // Precompute face normals once for corner-face orientation checks.
    let face_normals: Vec<Vec3> = mesh.faces.iter().map(|f| mesh.face_normal(f)).collect();

    // Corner faces: the face corners around each vertex, in order (CSR layout).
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
    let mut vfaces = vec![0usize; offsets[nv] as usize];
    for (i, f) in mesh.faces.iter().enumerate() {
        for &v in f {
            if (v as usize) < nv {
                let p = cursor[v as usize] as usize;
                vfaces[p] = i;
                cursor[v as usize] += 1;
            }
        }
    }

    for v in 0..nv {
        let fl = &vfaces[offsets[v] as usize..offsets[v + 1] as usize];
        if fl.len() < 3 {
            continue;
        }
        let mut ring_corners = Vec::with_capacity(fl.len());
        let mut cur = fl[0];
        let mut closed = false;
        let v_u32 = v as u32;
        for _guard in 0..(fl.len() + 1) {
            let Some(c_k) = corner_of(&mesh.faces[cur], v_u32) else {
                break;
            };
            ring_corners.push(face_start[cur] + c_k as u32);
            let f = &mesh.faces[cur];
            let flen = f.len();
            let prev_v = f[if c_k == 0 { flen - 1 } else { c_k - 1 }];
            let Some(sh) = ef.get(&edge_key(v_u32, prev_v)) else {
                break;
            };
            if sh.len() != 2 {
                break;
            }
            let nxt = if sh[0] == cur { sh[1] } else { sh[0] };
            if nxt == fl[0] {
                closed = true;
                break;
            }
            cur = nxt;
        }
        if !closed || ring_corners.len() < 3 {
            continue;
        }

        let mut rf = ring_corners;
        let mut ru = Vec::new();
        if has_uv {
            let n = rf.len() as f32;
            ru.reserve(rf.len());
            for k in 0..rf.len() {
                let ang = k as f32 * std::f32::consts::TAU / n;
                let (s, c) = ang.sin_cos();
                ru.push(Vec2::new(0.5 + 0.5 * c, 0.5 + 0.5 * s));
            }
        }

        let mut want = Vec3::ZERO;
        for &fi in fl {
            want += face_normals[fi];
        }

        // Newell normal on rf
        let mut nrm = Vec3::ZERO;
        let rlen = rf.len();
        let mut p1 = nverts[rf[rlen - 1] as usize];
        for &idx in &rf {
            let p2 = nverts[idx as usize];
            nrm.x += (p1.y - p2.y) * (p1.z + p2.z);
            nrm.y += (p1.z - p2.z) * (p1.x + p2.x);
            nrm.z += (p1.x - p2.x) * (p1.y + p2.y);
            p1 = p2;
        }
        if nrm.dot(want) < 0.0 {
            rf.reverse();
            if has_uv {
                ru.reverse();
            }
        }
        nfaces.push(rf);
        if has_uv {
            nuvs.push(ru);
        }
    }

    mesh.verts = nverts;
    mesh.faces = nfaces;
    mesh.uvs = nuvs;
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
}
