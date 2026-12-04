//! Extra Edit Mode tools: spin/screw, rip, separate, slide, shrink/fatten,
//! flatten, vertex smoothing, seams and sharp edges, proportional editing
//! falloffs and vertex groups. Pure geometry, no GUI.

use crate::mesh::{ekey, fast_map_with_capacity, fast_set_with_capacity, FastHashMap, FastHashSet, Mesh};
use glam::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// ------------------------------------------------------------------
// Proportional editing
// ------------------------------------------------------------------

/// Falloff curves for Proportional Editing (Blender's 'O' key).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PropFalloff {
    #[default]
    Smooth,
    Linear,
    Sharp,
    Constant,
}

impl PropFalloff {
    pub const ALL: [PropFalloff; 4] = [PropFalloff::Smooth, PropFalloff::Linear, PropFalloff::Sharp, PropFalloff::Constant];

    pub fn name(self) -> &'static str {
        match self {
            Self::Smooth => "Smooth",
            Self::Linear => "Linear",
            Self::Sharp => "Sharp",
            Self::Constant => "Constant",
        }
    }

    /// Weight in [0, 1] for a vertex at `distance` from the selection.
    pub fn weight(self, distance: f32, radius: f32) -> f32 {
        if radius <= 1e-6 {
            return 0.0;
        }
        let t = (distance / radius).clamp(0.0, 1.0);
        match self {
            Self::Smooth => {
                let u = 1.0 - t;
                u * u * (3.0 - 2.0 * u)
            }
            Self::Linear => 1.0 - t,
            Self::Sharp => (1.0 - t) * (1.0 - t),
            Self::Constant => {
                if t < 1.0 {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }
}

/// Influence of a selection on the *other* vertices: every unselected vertex
/// closer than `radius` to a selected one, with its falloff weight.
/// `pos` are the positions measured in (usually world) space.
pub fn proportional_weights(pos: &[Vec3], sel: &HashSet<u32>, radius: f32, falloff: PropFalloff) -> Vec<(u32, f32)> {
    if sel.is_empty() || radius <= 1e-6 {
        return Vec::new();
    }
    let inv_cell = 1.0 / radius;
    let r2 = radius * radius;
    let key = |p: Vec3| ((p.x * inv_cell).floor() as i32, (p.y * inv_cell).floor() as i32, (p.z * inv_cell).floor() as i32);
    let mut grid: FastHashMap<(i32, i32, i32), Vec<Vec3>> = fast_map_with_capacity(sel.len());
    let mut is_sel = vec![false; pos.len()];
    for &s in sel {
        let idx = s as usize;
        if let Some(&p) = pos.get(idx) {
            is_sel[idx] = true;
            grid.entry(key(p)).or_default().push(p);
        }
    }
    let mut out = Vec::new();
    for (i, &p) in pos.iter().enumerate() {
        if is_sel[i] {
            continue;
        }
        let k = key(p);
        let mut best_sq = r2;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(list) = grid.get(&(k.0 + dx, k.1 + dy, k.2 + dz)) {
                        for &q in list {
                            let d2 = q.distance_squared(p);
                            if d2 < best_sq {
                                best_sq = d2;
                            }
                        }
                    }
                }
            }
        }
        if best_sq < r2 {
            let w = falloff.weight(best_sq.sqrt(), radius);
            if w > 1e-4 {
                out.push((i as u32, w));
            }
        }
    }
    out
}

// ------------------------------------------------------------------
// Vertex groups
// ------------------------------------------------------------------

/// A named vertex group with per-vertex weights in (0, 1].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VertexGroup {
    pub name: String,
    #[serde(default)]
    pub weights: BTreeMap<u32, f32>,
}

impl VertexGroup {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), weights: BTreeMap::new() }
    }

    pub fn weight(&self, vert: u32) -> f32 {
        self.weights.get(&vert).copied().unwrap_or(0.0)
    }

    /// A weight of 0 removes the vertex from the group.
    pub fn set_weight(&mut self, vert: u32, weight: f32) {
        let w = weight.clamp(0.0, 1.0);
        if w > 0.0 {
            self.weights.insert(vert, w);
        } else {
            self.weights.remove(&vert);
        }
    }

    pub fn remove_vertex(&mut self, vert: u32) {
        self.weights.remove(&vert);
    }

    /// `remap[old] = new`, `u32::MAX` meaning the vertex was deleted.
    fn remap(&mut self, remap: &[u32]) {
        let old = std::mem::take(&mut self.weights);
        for (v, w) in old {
            if let Some(&n) = remap.get(v as usize) {
                if n != u32::MAX {
                    self.weights.insert(n, w);
                }
            }
        }
    }
}

impl Mesh {
    /// Keep seams, sharp edges and group weights valid after vertices were
    /// removed (`remap[old] = new`, `u32::MAX` = deleted).
    pub(crate) fn remap_marks(&mut self, remap: &[u32]) {
        let map = |set: &BTreeSet<(u32, u32)>| -> BTreeSet<(u32, u32)> {
            set.iter()
                .filter_map(|&(a, b)| {
                    let (na, nb) = (*remap.get(a as usize)?, *remap.get(b as usize)?);
                    (na != u32::MAX && nb != u32::MAX).then(|| ekey(na, nb))
                })
                .collect()
        };
        if !self.seams.is_empty() {
            self.seams = map(&self.seams);
        }
        if !self.sharp_edges.is_empty() {
            self.sharp_edges = map(&self.sharp_edges);
        }
        for g in &mut self.vertex_groups {
            g.remap(remap);
        }
    }

    /// New vertex group; the name is made unique. Returns its index.
    pub fn add_vertex_group(&mut self, name: &str) -> usize {
        let base = if name.trim().is_empty() { "Group" } else { name.trim() };
        let mut unique = base.to_string();
        let mut n = 1;
        while self.vertex_groups.iter().any(|g| g.name == unique) {
            unique = format!("{base}.{n:03}");
            n += 1;
        }
        self.vertex_groups.push(VertexGroup::new(unique));
        self.vertex_groups.len() - 1
    }

    pub fn remove_vertex_group(&mut self, group: usize) {
        if group < self.vertex_groups.len() {
            self.vertex_groups.remove(group);
        }
    }

    /// Add the vertices to a group with `weight`.
    pub fn group_assign(&mut self, group: usize, sel: &HashSet<u32>, weight: f32) {
        let n = self.verts.len() as u32;
        if let Some(g) = self.vertex_groups.get_mut(group) {
            for &v in sel.iter().filter(|&&v| v < n) {
                g.set_weight(v, weight);
            }
        }
    }

    /// Take the vertices out of a group.
    pub fn group_remove(&mut self, group: usize, sel: &HashSet<u32>) {
        if let Some(g) = self.vertex_groups.get_mut(group) {
            for &v in sel {
                g.remove_vertex(v);
            }
        }
    }

    /// Vertices that belong to a group.
    pub fn group_members(&self, group: usize) -> HashSet<u32> {
        let n = self.verts.len() as u32;
        self.vertex_groups.get(group).map(|g| g.weights.keys().copied().filter(|&v| v < n).collect()).unwrap_or_default()
    }

    /// Edges whose two ends are selected.
    fn edges_between(&self, sel: &HashSet<u32>) -> Vec<(u32, u32)> {
        if sel.len() < 2 {
            return Vec::new();
        }
        let mut seen: FastHashSet<(u32, u32)> = fast_set_with_capacity(sel.len() * 2);
        let mut out = Vec::new();
        for f in &self.faces {
            let len = f.len();
            if len == 0 {
                continue;
            }
            for i in 0..len {
                let a = f[i];
                let b = f[if i + 1 < len { i + 1 } else { 0 }];
                if sel.contains(&a) && sel.contains(&b) {
                    let k = ekey(a, b);
                    if seen.insert(k) {
                        out.push(k);
                    }
                }
            }
        }
        out
    }

    /// Copy one vertex (position, mask, group weights). Returns the new index.
    fn dup_vertex(&mut self, v: u32) -> u32 {
        let nv = self.verts.len() as u32;
        self.verts.push(self.verts[v as usize]);
        if !self.sculpt_mask.is_empty() {
            let m = self.sculpt_mask.get(v as usize).copied().unwrap_or(0.0);
            self.sculpt_mask.resize(nv as usize, 0.0);
            self.sculpt_mask.push(m);
        }
        for g in &mut self.vertex_groups {
            let w = g.weight(v);
            if w > 0.0 {
                g.set_weight(nv, w);
            }
        }
        nv
    }
}

// ------------------------------------------------------------------
// Spin / Screw
// ------------------------------------------------------------------

/// Parameters for Spin and Screw around an axis through `center` (the 3D cursor).
#[derive(Clone, Debug)]
pub struct SpinParams {
    pub center: Vec3,
    pub axis: Vec3,
    pub steps: usize,
    pub angle_rad: f32,
    /// Distance travelled along the axis over the whole turn (0 = plain Spin).
    pub screw_pitch: f32,
    /// Join the last ring with the first one on a full turn.
    pub close: bool,
}

impl Default for SpinParams {
    fn default() -> Self {
        Self { center: Vec3::ZERO, axis: Vec3::Z, steps: 12, angle_rad: std::f32::consts::TAU, screw_pitch: 0.0, close: true }
    }
}

/// Spin / Screw: sweeps the selected profile around the axis, adding one ring
/// of quads per step. Returns the selection after the operation (the last ring).
pub fn spin(mesh: &mut Mesh, sel: &HashSet<u32>, params: &SpinParams) -> HashSet<u32> {
    let steps = params.steps.clamp(1, 512);
    if sel.is_empty() {
        return sel.clone();
    }
    let axis = params.axis.normalize_or_zero();
    let axis = if axis == Vec3::ZERO { Vec3::Z } else { axis };
    let mut sorted: Vec<u32> = sel.iter().copied().filter(|&v| (v as usize) < mesh.verts.len()).collect();
    sorted.sort_unstable();

    // The profile: edges between selected vertices that are not interior to a
    // selected face region (those would only make hidden faces).
    let mut face_count: FastHashMap<(u32, u32), u32> = fast_map_with_capacity(sel.len() * 2);
    for f in &mesh.faces {
        if f.iter().all(|v| sel.contains(v)) {
            let n = f.len();
            for i in 0..n {
                let next = if i + 1 < n { f[i + 1] } else { f[0] };
                *face_count.entry(ekey(f[i], next)).or_default() += 1;
            }
        }
    }
    let mut profile: Vec<(u32, u32)> = mesh.edges_between(sel).into_iter().filter(|&(a, b)| face_count.get(&ekey(a, b)).copied().unwrap_or(0) < 2).collect();
    if profile.is_empty() && sorted.len() >= 2 {
        // Loose points: chain them in index order.
        profile = sorted.windows(2).map(|w| (w[0], w[1])).collect();
    }
    if profile.is_empty() {
        return sel.clone();
    }

    let full_turn = (params.angle_rad.abs() - std::f32::consts::TAU).abs() < 1e-3;
    let closed = params.close && full_turn && params.screw_pitch.abs() < 1e-4;
    let mut index_of: FastHashMap<u32, usize> = fast_map_with_capacity(sorted.len());
    for (i, &v) in sorted.iter().enumerate() {
        index_of.insert(v, i);
    }

    let new_rings = if closed { steps - 1 } else { steps };
    mesh.verts.reserve(new_rings * sorted.len());
    mesh.faces.reserve(steps * profile.len());
    let mut rings: Vec<Vec<u32>> = Vec::with_capacity(steps + 1);
    rings.push(sorted.clone());
    for s in 1..=steps {
        if s == steps && closed {
            rings.push(sorted.clone());
            break;
        }
        let t = s as f32 / steps as f32;
        let rot = Quat::from_axis_angle(axis, params.angle_rad * t);
        let lift = axis * (params.screw_pitch * t);
        let mut ring = Vec::with_capacity(sorted.len());
        for &orig in &sorted {
            let nv = mesh.dup_vertex(orig);
            mesh.verts[nv as usize] = params.center + rot * (mesh.verts[orig as usize] - params.center) + lift;
            ring.push(nv);
        }
        rings.push(ring);
    }

    let had_uvs = mesh.uvs.len() == mesh.faces.len() && !mesh.uvs.is_empty();
    let had_mats = mesh.has_face_materials();
    let mut edge_mat: FastHashMap<(u32, u32), u16> = if had_mats {
        fast_map_with_capacity(profile.len() * 2)
    } else {
        FastHashMap::default()
    };
    if had_mats {
        for (fi, f) in mesh.faces.iter().enumerate() {
            let n = f.len();
            if n == 0 {
                continue;
            }
            let mat = mesh.face_material(fi);
            let all_sel = f.iter().all(|v| sel.contains(v));
            for i in 0..n {
                let a = f[i];
                let b = f[if i + 1 < n { i + 1 } else { 0 }];
                if sel.contains(&a) && sel.contains(&b) {
                    let k = ekey(a, b);
                    if all_sel {
                        edge_mat.insert(k, mat);
                    } else {
                        edge_mat.entry(k).or_insert(mat);
                    }
                }
            }
        }
        if mesh.face_materials.len() < mesh.faces.len() {
            mesh.face_materials.resize(mesh.faces.len(), 0);
        }
        mesh.face_materials.reserve(steps * profile.len());
    }
    if had_uvs {
        mesh.uvs.reserve(steps * profile.len());
    }
    for s in 0..steps {
        let (cur, next) = (&rings[s], &rings[s + 1]);
        for &(a, b) in &profile {
            let (ia, ib) = (index_of[&a], index_of[&b]);
            mesh.faces.push(vec![cur[ia], cur[ib], next[ib], next[ia]]);
            if had_uvs {
                let (u0, u1) = (s as f32 / steps as f32, (s + 1) as f32 / steps as f32);
                mesh.uvs.push(vec![Vec2::new(u0, 0.0), Vec2::new(u0, 1.0), Vec2::new(u1, 1.0), Vec2::new(u1, 0.0)]);
            }
            if had_mats {
                mesh.face_materials.push(edge_mat.get(&ekey(a, b)).copied().unwrap_or(0));
            }
        }
    }
    if had_mats {
        mesh.compact_face_materials();
    }
    rings.last().map(|r| r.iter().copied().collect()).unwrap_or_default()
}

// ------------------------------------------------------------------
// Rip
// ------------------------------------------------------------------

/// Faces around vertex `v` in walking order. Returns the ordered faces and,
/// for each consecutive pair, the neighbour vertex of the edge they share
/// (`None` where the fan is broken). The last entry describes the wrap-around.
fn fan_order(faces: &[Vec<u32>], around: &[usize], v: u32) -> Vec<(usize, Option<u32>)> {
    // Neighbour vertices of v inside each face.
    let nb = |fi: usize| -> (u32, u32) {
        let f = &faces[fi];
        let k = f.iter().position(|&x| x == v).unwrap_or(0);
        (f[(k + f.len() - 1) % f.len()], f[(k + 1) % f.len()])
    };
    let mut by_vertex: HashMap<u32, Vec<usize>> = HashMap::new();
    for &fi in around {
        let (p, n) = nb(fi);
        by_vertex.entry(p).or_default().push(fi);
        by_vertex.entry(n).or_default().push(fi);
    }
    let mut seen: HashSet<usize> = HashSet::new();
    let mut out: Vec<(usize, Option<u32>)> = Vec::new();
    // Start fans at boundary faces first so open fans are walked end to end.
    let mut starts: Vec<usize> = around.to_vec();
    starts.sort_by_key(|&fi| {
        let (p, n) = nb(fi);
        let open = by_vertex[&p].len() < 2 || by_vertex[&n].len() < 2;
        (!open, fi)
    });
    for start in starts {
        if !seen.insert(start) {
            continue;
        }
        let mut cur = start;
        let mut came = {
            // Leave through the neighbour that connects to another face.
            let (p, n) = nb(cur);
            if by_vertex[&n].len() >= 2 { p } else { n }
        };
        loop {
            let (p, n) = nb(cur);
            let leave = if came == p { n } else { p };
            let next = by_vertex[&leave].iter().copied().find(|&g| g != cur && !seen.contains(&g));
            match next {
                Some(g) => {
                    out.push((cur, Some(leave)));
                    seen.insert(g);
                    came = leave;
                    cur = g;
                }
                None => {
                    // Closed fan: the last face also touches the first one.
                    let closing = by_vertex[&leave].iter().any(|&g| g == start && g != cur);
                    out.push((cur, closing.then_some(leave)));
                    break;
                }
            }
        }
    }
    out
}

/// Rip (Blender 'V'): opens a tear at the selected vertices. Vertices whose
/// edges are also selected are cut along that path; a lone vertex is split in
/// half. Returns the duplicated vertices (empty when nothing could be torn).
pub fn rip(mesh: &mut Mesh, sel: &HashSet<u32>) -> HashSet<u32> {
    let snapshot = mesh.faces.clone();
    let mut around: HashMap<u32, Vec<usize>> = HashMap::new();
    for (fi, f) in snapshot.iter().enumerate() {
        for &v in f {
            if sel.contains(&v) {
                around.entry(v).or_default().push(fi);
            }
        }
    }
    let mut order: Vec<u32> = around.keys().copied().collect();
    order.sort_unstable();
    let mut created = HashSet::new();
    for v in order {
        let list = &around[&v];
        if list.len() < 2 {
            continue;
        }
        let fan = fan_order(&snapshot, list, v);
        // Walk the fan; a new segment starts after every cut edge or break.
        let is_cut = |link: Option<u32>| link.is_none_or(|x| sel.contains(&x));
        let mut groups: Vec<Vec<usize>> = vec![Vec::new()];
        for (i, &(fi, link)) in fan.iter().enumerate() {
            groups.last_mut().unwrap().push(fi);
            let last = i + 1 == fan.len();
            if !last && is_cut(link) {
                groups.push(Vec::new());
            }
        }
        // A closed fan whose wrap edge is not cut merges the end with the start.
        if groups.len() > 1 && fan.last().is_some_and(|&(_, l)| l.is_some_and(|x| !sel.contains(&x))) {
            let tail = groups.pop().unwrap();
            groups[0].splice(0..0, tail);
        }
        if groups.len() < 2 {
            // Nothing selected around it: split the fan in two halves.
            let all = groups.pop().unwrap_or_default();
            if all.len() < 2 {
                continue;
            }
            let half = all.len() / 2;
            groups = vec![all[half..].to_vec(), all[..half].to_vec()];
        }
        // The first group keeps the original vertex, the others get a copy each.
        for g in groups.iter().skip(1) {
            let nv = mesh.dup_vertex(v);
            for &fi in g {
                for c in mesh.faces[fi].iter_mut() {
                    if *c == v {
                        *c = nv;
                    }
                }
            }
            created.insert(nv);
        }
    }
    created
}

// ------------------------------------------------------------------
// Separate
// ------------------------------------------------------------------

/// Copy the listed faces into a new mesh (keeps UVs, mask, colors, groups, marks, face materials).
fn extract_faces(mesh: &Mesh, faces: &[usize]) -> Mesh {
    let mut map = vec![u32::MAX; mesh.verts.len()];
    let mut old_to_new: Vec<(u32, u32)> = Vec::new();
    let has_uvs = mesh.uvs.len() == mesh.faces.len() && !mesh.uvs.is_empty();
    let has_mask = mesh.sculpt_mask.len() == mesh.verts.len();
    let has_vcolors = mesh.vcolors.len() == mesh.verts.len();
    let has_mats = mesh.has_face_materials();
    let mut out = Mesh {
        faces: Vec::with_capacity(faces.len()),
        uvs: if has_uvs { Vec::with_capacity(faces.len()) } else { Vec::new() },
        face_materials: if has_mats { Vec::with_capacity(faces.len()) } else { Vec::new() },
        smooth: mesh.smooth,
        ..Default::default()
    };
    for &fi in faces {
        let nf: Vec<u32> = mesh.faces[fi]
            .iter()
            .map(|&v| {
                let slot = &mut map[v as usize];
                if *slot == u32::MAX {
                    let nv = out.verts.len() as u32;
                    out.verts.push(mesh.verts[v as usize]);
                    if has_mask {
                        out.sculpt_mask.push(mesh.sculpt_mask[v as usize]);
                    }
                    if has_vcolors {
                        out.vcolors.push(mesh.vcolors[v as usize]);
                    }
                    *slot = nv;
                    old_to_new.push((v, nv));
                    nv
                } else {
                    *slot
                }
            })
            .collect();
        out.faces.push(nf);
        if has_uvs {
            out.uvs.push(mesh.uvs[fi].clone());
        }
        if has_mats {
            out.face_materials.push(mesh.face_material(fi));
        }
    }
    if has_mats {
        out.compact_face_materials();
    }
    for &(a, b) in &mesh.seams {
        let (x, y) = (map.get(a as usize).copied().unwrap_or(u32::MAX), map.get(b as usize).copied().unwrap_or(u32::MAX));
        if x != u32::MAX && y != u32::MAX {
            out.seams.insert(ekey(x, y));
        }
    }
    for &(a, b) in &mesh.sharp_edges {
        let (x, y) = (map.get(a as usize).copied().unwrap_or(u32::MAX), map.get(b as usize).copied().unwrap_or(u32::MAX));
        if x != u32::MAX && y != u32::MAX {
            out.sharp_edges.insert(ekey(x, y));
        }
    }
    for g in &mesh.vertex_groups {
        let mut ng = VertexGroup::new(&g.name);
        for &(old, new) in &old_to_new {
            ng.set_weight(new, g.weight(old));
        }
        out.vertex_groups.push(ng);
    }
    out
}

/// Remove the listed faces (and the vertices only they used).
fn drop_faces(mesh: &mut Mesh, faces: &FastHashSet<usize>) {
    let orig_nf = mesh.faces.len();
    let has_uvs = mesh.uvs.len() == orig_nf && !mesh.uvs.is_empty();
    let has_mats = mesh.has_face_materials();
    let mut fi = 0;
    mesh.faces.retain(|_| {
        let keep = !faces.contains(&fi);
        fi += 1;
        keep
    });
    if has_uvs {
        let mut fi = 0;
        mesh.uvs.retain(|_| {
            let keep = !faces.contains(&fi);
            fi += 1;
            keep
        });
    }
    if has_mats {
        if mesh.face_materials.len() < orig_nf {
            mesh.face_materials.resize(orig_nf, 0);
        }
        let mut fi = 0;
        mesh.face_materials.retain(|_| {
            let keep = !faces.contains(&fi);
            fi += 1;
            keep
        });
        mesh.compact_face_materials();
    }
    mesh.remove_loose();
}

/// Separate (Blender 'P' > Selection): moves the selected faces to a new mesh.
/// `None` when no face is selected or when it would take the whole mesh.
pub fn separate_selection(mesh: &mut Mesh, sel: &HashSet<u32>) -> Option<Mesh> {
    let faces = mesh.selected_faces(sel);
    if faces.is_empty() || faces.len() == mesh.faces.len() {
        return None;
    }
    let part = extract_faces(mesh, &faces);
    let mut gone = fast_set_with_capacity(faces.len());
    gone.extend(faces);
    drop_faces(mesh, &gone);
    Some(part)
}

/// Face groups that share vertices ("loose parts"), biggest index order first.
pub fn loose_parts(mesh: &Mesh) -> Vec<Vec<usize>> {
    let n = mesh.verts.len();
    let mut parent: Vec<u32> = (0..n as u32).collect();
    fn find(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            p[x as usize] = p[p[x as usize] as usize];
            x = p[x as usize];
        }
        x
    }
    for f in &mesh.faces {
        if f.len() < 2 {
            continue;
        }
        let r0 = find(&mut parent, f[0]);
        for &v in &f[1..] {
            let b = find(&mut parent, v);
            if r0 != b {
                parent[b as usize] = r0;
            }
        }
    }
    let mut parts: Vec<Vec<usize>> = Vec::new();
    let mut index = vec![usize::MAX; n];
    for (fi, f) in mesh.faces.iter().enumerate() {
        if f.is_empty() {
            continue;
        }
        let root = find(&mut parent, f[0]) as usize;
        let i = if index[root] == usize::MAX {
            let id = parts.len();
            parts.push(Vec::new());
            index[root] = id;
            id
        } else {
            index[root]
        };
        parts[i].push(fi);
    }
    parts
}

/// Separate by loose parts: the first part stays in `mesh`, the others are
/// returned as new meshes. Empty when the mesh is a single piece.
pub fn separate_loose_parts(mesh: &mut Mesh) -> Vec<Mesh> {
    let parts = loose_parts(mesh);
    if parts.len() < 2 {
        return Vec::new();
    }
    let out: Vec<Mesh> = parts[1..].iter().map(|p| extract_faces(mesh, p)).collect();
    let mut gone = fast_set_with_capacity(parts[1..].iter().map(Vec::len).sum());
    gone.extend(parts[1..].iter().flatten().copied());
    drop_faces(mesh, &gone);
    out
}

/// Separate by material slot (Blender 'P' > By Material): returns one
/// `(slot, submesh)` per material slot actually used by `mesh`, ordered by
/// ascending slot index. Each returned submesh has `face_materials` cleared
/// because all of its faces belong to `slot`.
pub fn separate_by_material(mesh: &Mesh) -> Vec<(u16, Mesh)> {
    if mesh.faces.is_empty() {
        return Vec::new();
    }
    let mut groups: BTreeMap<u16, Vec<usize>> = BTreeMap::new();
    for fi in 0..mesh.faces.len() {
        groups.entry(mesh.face_material(fi)).or_default().push(fi);
    }
    groups
        .into_iter()
        .map(|(slot, faces)| {
            let mut part = extract_faces(mesh, &faces);
            part.face_materials.clear();
            (slot, part)
        })
        .collect()
}

// ------------------------------------------------------------------
// Slide, shrink/fatten, flatten, smooth
// ------------------------------------------------------------------

/// Slide (Blender 'G G'): moves each selected vertex along an edge.
/// `factor` > 0 goes toward one neighbour, < 0 toward the opposite one.
pub fn slide_vertices(mesh: &mut Mesh, sel: &HashSet<u32>, factor: f32) {
    let f = factor.clamp(-1.0, 1.0);
    if sel.is_empty() || f.abs() < 1e-6 {
        return;
    }
    let mut nb: FastHashMap<u32, Vec<u32>> = fast_map_with_capacity(sel.len());
    for face in &mesh.faces {
        let len = face.len();
        if len == 0 {
            continue;
        }
        for i in 0..len {
            let a = face[i];
            let b = face[if i + 1 < len { i + 1 } else { 0 }];
            if sel.contains(&a) {
                let list = nb.entry(a).or_default();
                if !list.contains(&b) {
                    list.push(b);
                }
            }
            if sel.contains(&b) {
                let list = nb.entry(b).or_default();
                if !list.contains(&a) {
                    list.push(a);
                }
            }
        }
    }
    let start = mesh.verts.clone();
    for &v in sel {
        let Some(list) = nb.get_mut(&v) else { continue };
        list.sort_unstable();
        // Prefer edges leaving the selection (slides a selected loop sideways).
        let outside: Vec<u32> = list.iter().copied().filter(|n| !sel.contains(n)).collect();
        let cand: &[u32] = if outside.is_empty() { list } else { &outside };
        let p = start[v as usize];
        let a = cand[0];
        let da = (start[a as usize] - p).normalize_or_zero();
        let b = cand.iter().copied().skip(1).min_by(|&x, &y| {
            let dx = (start[x as usize] - p).normalize_or_zero().dot(da);
            let dy = (start[y as usize] - p).normalize_or_zero().dot(da);
            dx.total_cmp(&dy)
        });
        let target = if f >= 0.0 { Some(a) } else { b };
        if let Some(t) = target {
            mesh.verts[v as usize] = p + (start[t as usize] - p) * f.abs();
        }
    }
}

/// Shrink/Fatten (Blender Alt+S): moves vertices along their normals.
pub fn shrink_fatten(mesh: &mut Mesh, sel: &HashSet<u32>, amount: f32) {
    if sel.is_empty() || amount.abs() < 1e-7 {
        return;
    }
    let normals = mesh.vertex_normals();
    for &v in sel {
        if let (Some(p), Some(n)) = (mesh.verts.get_mut(v as usize), normals.get(v as usize)) {
            *p += *n * amount;
        }
    }
}

/// Axis used by "Flatten" (scale to zero).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignAxis {
    X,
    Y,
    Z,
}

/// Scale to zero along an axis: puts all selected vertices at their average
/// coordinate so they line up in a plane.
pub fn align_to_axis(mesh: &mut Mesh, sel: &HashSet<u32>, axis: AlignAxis) {
    let i = axis as usize;
    let ids: Vec<usize> = sel.iter().map(|&v| v as usize).filter(|&v| v < mesh.verts.len()).collect();
    if ids.is_empty() {
        return;
    }
    let mean = ids.iter().map(|&v| mesh.verts[v][i]).sum::<f32>() / ids.len() as f32;
    for v in ids {
        mesh.verts[v][i] = mean;
    }
}

/// Smooth Vertices: relax the selected vertices toward their neighbours.
pub fn smooth_vertices(mesh: &mut Mesh, sel: &HashSet<u32>, factor: f32, iterations: usize) {
    let factor = factor.clamp(0.0, 1.0);
    let nv = mesh.verts.len();
    if sel.is_empty() || factor <= 0.0 || iterations == 0 || nv == 0 {
        return;
    }
    let mut sel_ids: Vec<usize> = sel.iter().map(|&v| v as usize).filter(|&v| v < nv).collect();
    if sel_ids.is_empty() {
        return;
    }
    sel_ids.sort_unstable();
    let mut sel_slot = vec![u32::MAX; nv];
    for (k, &vi) in sel_ids.iter().enumerate() {
        sel_slot[vi] = k as u32;
    }
    let mut adj: Vec<Vec<u32>> = vec![Vec::new(); sel_ids.len()];
    for face in &mesh.faces {
        let len = face.len();
        if len == 0 {
            continue;
        }
        for k in 0..len {
            let a = face[k];
            let b = face[if k + 1 < len { k + 1 } else { 0 }];
            let sa = sel_slot[a as usize];
            if sa != u32::MAX {
                let list = &mut adj[sa as usize];
                if !list.contains(&b) {
                    list.push(b);
                }
            }
            let sb = sel_slot[b as usize];
            if sb != u32::MAX {
                let list = &mut adj[sb as usize];
                if !list.contains(&a) {
                    list.push(a);
                }
            }
        }
    }
    let mut updated = Vec::with_capacity(sel_ids.len());
    for _ in 0..iterations.min(50) {
        updated.clear();
        for (&vi, list) in sel_ids.iter().zip(&adj) {
            if list.is_empty() {
                updated.push(mesh.verts[vi]);
                continue;
            }
            let mut sum = Vec3::ZERO;
            for &j in list {
                sum += mesh.verts[j as usize];
            }
            let avg = sum / list.len() as f32;
            updated.push(mesh.verts[vi].lerp(avg, factor));
        }
        for (&vi, &p) in sel_ids.iter().zip(&updated) {
            mesh.verts[vi] = p;
        }
    }
}

// ------------------------------------------------------------------
// Seams and sharp edges
// ------------------------------------------------------------------

/// Mark (or clear) UV seams on the edges between selected vertices.
pub fn set_seams(mesh: &mut Mesh, sel: &HashSet<u32>, on: bool) -> usize {
    let edges = mesh.edges_between(sel);
    for &(a, b) in &edges {
        if on {
            mesh.seams.insert((a, b));
        } else {
            mesh.seams.remove(&(a, b));
        }
    }
    edges.len()
}

/// Mark (or clear) sharp edges on the edges between selected vertices.
pub fn set_sharp(mesh: &mut Mesh, sel: &HashSet<u32>, on: bool) -> usize {
    let edges = mesh.edges_between(sel);
    for &(a, b) in &edges {
        if on {
            mesh.sharp_edges.insert((a, b));
        } else {
            mesh.sharp_edges.remove(&(a, b));
        }
    }
    edges.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    fn set(v: &[u32]) -> HashSet<u32> {
        v.iter().copied().collect()
    }

    #[test]
    fn spin_full_turn_closes_the_ring() {
        let mut m = Mesh::new(vec![Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 1.0)], Vec::new());
        let out = spin(&mut m, &set(&[0, 1]), &SpinParams { steps: 4, ..Default::default() });
        assert_eq!(m.faces.len(), 4);
        assert_eq!(m.verts.len(), 2 + 3 * 2); // last ring reuses the first
        assert_eq!(out, set(&[0, 1]));
        // Every ring vertex stays at radius 1.
        assert!(m.verts.iter().all(|v| (v.truncate().length() - 1.0).abs() < 1e-4));
    }

    #[test]
    fn spin_partial_turn_is_open() {
        let mut m = Mesh::new(vec![Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 1.0)], Vec::new());
        let p = SpinParams { steps: 3, angle_rad: std::f32::consts::FRAC_PI_2, ..Default::default() };
        let out = spin(&mut m, &set(&[0, 1]), &p);
        assert_eq!(m.faces.len(), 3);
        assert_eq!(m.verts.len(), 2 + 3 * 2);
        let last = m.verts[*out.iter().min().unwrap() as usize];
        assert!((last - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-4);
    }

    #[test]
    fn screw_rises_along_axis() {
        let mut m = Mesh::new(vec![Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 1.0)], Vec::new());
        let p = SpinParams { steps: 4, screw_pitch: 2.0, ..Default::default() };
        spin(&mut m, &set(&[0, 1]), &p);
        let top = m.verts.iter().map(|v| v.z).fold(f32::MIN, f32::max);
        assert!((top - 3.0).abs() < 1e-4);
        assert_eq!(m.verts.len(), 2 + 4 * 2); // not closed
    }

    #[test]
    fn spin_skips_interior_edges_of_selected_faces() {
        let mut m = primitives::plane(2.0);
        let all: HashSet<u32> = (0..4).collect();
        spin(&mut m, &all, &SpinParams { center: Vec3::new(5.0, 0.0, 0.0), steps: 4, ..Default::default() });
        // 4 boundary edges x 4 steps, no diagonal.
        assert_eq!(m.faces.len(), 1 + 4 * 4);
    }

    #[test]
    fn rip_tears_a_grid_vertex() {
        let mut m = primitives::grid(2, 2.0); // 3x3 verts, centre vertex 4
        let faces_before = m.faces.len();
        let new = rip(&mut m, &set(&[4]));
        assert_eq!(new.len(), 1);
        assert_eq!(m.verts.len(), 10);
        assert_eq!(m.faces.len(), faces_before);
        // The two vertices now share no face.
        let nv = *new.iter().next().unwrap();
        assert!(m.faces.iter().all(|f| !(f.contains(&4) && f.contains(&nv))));
        // Each copy keeps a contiguous half of the fan.
        let on_old = m.faces.iter().filter(|f| f.contains(&4)).count();
        let on_new = m.faces.iter().filter(|f| f.contains(&nv)).count();
        assert_eq!((on_old, on_new), (2, 2));
    }

    #[test]
    fn rip_along_selected_path_opens_the_seam() {
        let mut m = primitives::grid(2, 2.0);
        // Row y=middle: vertices 3,4,5 form a line through the centre.
        let line = set(&[3, 4, 5]);
        let new = rip(&mut m, &line);
        assert!(!new.is_empty());
        assert_eq!(m.faces.len(), 4);
        // A tear across the whole grid cuts it into two loose pieces.
        assert_eq!(loose_parts(&m).len(), 2);
    }

    #[test]
    fn separate_selection_moves_faces() {
        let mut m = primitives::cube(2.0);
        // Select the 4 vertices of the top face.
        let top: HashSet<u32> = m.faces.iter().find(|f| f.iter().all(|&v| m.verts[v as usize].z > 0.0)).unwrap().iter().copied().collect();
        let part = separate_selection(&mut m, &top).unwrap();
        assert_eq!(part.faces.len(), 1);
        assert_eq!(part.verts.len(), 4);
        assert_eq!(m.faces.len(), 5);
        assert!(m.verts.len() <= 8);
        // Taking everything is refused.
        let mut whole = primitives::cube(1.0);
        let all: HashSet<u32> = (0..whole.verts.len() as u32).collect();
        assert!(separate_selection(&mut whole, &all).is_none());
    }

    #[test]
    fn separate_loose_parts_splits_two_cubes() {
        let mut m = primitives::cube(1.0);
        let mut b = primitives::cube(1.0);
        b.transform(glam::Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0)));
        m.append(&b);
        let parts = separate_loose_parts(&mut m);
        assert_eq!(parts.len(), 1);
        assert_eq!(m.faces.len(), 6);
        assert_eq!(parts[0].faces.len(), 6);
        assert!(parts[0].verts.iter().all(|v| v.x > 3.0));
        // A single piece is left alone.
        assert!(separate_loose_parts(&mut m).is_empty());
    }

    #[test]
    fn separate_keeps_groups_and_marks() {
        let mut m = primitives::cube(1.0);
        let mut b = primitives::cube(1.0);
        b.transform(glam::Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0)));
        m.append(&b);
        let g = m.add_vertex_group("Arm");
        m.group_assign(g, &(8..16).collect(), 0.5);
        let e = m.edges().into_iter().find(|e| e[0] >= 8).unwrap();
        set_seams(&mut m, &set(&[e[0], e[1]]), true);
        let parts = separate_loose_parts(&mut m);
        assert_eq!(parts[0].vertex_groups[0].weights.len(), 8);
        assert_eq!(parts[0].seams.len(), 1);
        assert!(m.seams.is_empty());
        assert!(m.vertex_groups[0].weights.is_empty());
    }

    #[test]
    fn slide_moves_along_edge() {
        let mut m = primitives::grid(2, 2.0);
        let before = m.verts[4];
        slide_vertices(&mut m, &set(&[4]), 0.5);
        let moved = m.verts[4] - before;
        assert!((moved.length() - 0.5).abs() < 1e-4); // half of a 1.0 edge
        assert!(moved.x.abs() < 1e-4 || moved.y.abs() < 1e-4); // along an axis edge
        // Negative goes the other way (opposite neighbour).
        let mut n = primitives::grid(2, 2.0);
        slide_vertices(&mut n, &set(&[4]), -0.5);
        let back = n.verts[4] - before;
        assert!((back + moved).length() < 1e-4);
    }

    #[test]
    fn slide_loop_moves_sideways() {
        let mut m = primitives::grid(2, 2.0);
        let row = set(&[3, 4, 5]);
        let ys: Vec<f32> = row.iter().map(|&v| m.verts[v as usize].y).collect();
        slide_vertices(&mut m, &row, 0.5);
        for (&v, y0) in row.iter().zip(ys) {
            assert!((m.verts[v as usize].y - y0).abs() > 0.4, "vertex {v} did not leave the row");
        }
    }

    #[test]
    fn shrink_fatten_moves_outwards() {
        let mut m = primitives::cube(2.0);
        let all: HashSet<u32> = (0..8).collect();
        let r0 = m.verts[0].length();
        shrink_fatten(&mut m, &all, 0.5);
        assert!(m.verts[0].length() > r0);
        shrink_fatten(&mut m, &all, -1.0);
        assert!(m.verts[0].length() < r0);
    }

    #[test]
    fn flatten_aligns_axis() {
        let mut m = primitives::cube(2.0);
        let all: HashSet<u32> = (0..8).collect();
        align_to_axis(&mut m, &all, AlignAxis::Z);
        assert!(m.verts.iter().all(|v| v.z.abs() < 1e-5));
        assert!(m.verts.iter().any(|v| v.x.abs() > 0.5));
    }

    #[test]
    fn smooth_vertices_relaxes_spike() {
        let mut m = primitives::grid(2, 2.0);
        m.verts[4].z = 10.0;
        smooth_vertices(&mut m, &set(&[4]), 0.5, 3);
        assert!(m.verts[4].z < 10.0 && m.verts[4].z >= 0.0);
    }

    #[test]
    fn seams_and_sharp_mark_and_clear() {
        let mut m = primitives::cube(1.0);
        let e = m.edges()[0];
        let two = set(&[e[0], e[1]]);
        assert_eq!(set_seams(&mut m, &two, true), 1);
        assert_eq!(set_sharp(&mut m, &two, true), 1);
        assert!(m.seams.contains(&ekey(e[0], e[1])));
        set_seams(&mut m, &two, false);
        assert!(m.seams.is_empty() && m.sharp_edges.len() == 1);
    }

    #[test]
    fn marks_survive_vertex_deletion() {
        let mut m = primitives::cube(1.0);
        let g = m.add_vertex_group("G");
        m.group_assign(g, &set(&[6, 7]), 1.0);
        m.delete_verts(&set(&[0]));
        assert_eq!(m.vertex_groups[0].weights.len(), 2);
        assert!(m.vertex_groups[0].weights.keys().all(|&v| (v as usize) < m.verts.len()));
    }

    #[test]
    fn vertex_group_crud() {
        let mut m = primitives::cube(1.0);
        let a = m.add_vertex_group("Group");
        let b = m.add_vertex_group("Group");
        assert_ne!(m.vertex_groups[a].name, m.vertex_groups[b].name);
        m.group_assign(a, &set(&[1, 2, 3]), 0.75);
        assert_eq!(m.vertex_groups[a].weight(2), 0.75);
        assert_eq!(m.group_members(a), set(&[1, 2, 3]));
        m.group_remove(a, &set(&[2]));
        assert_eq!(m.group_members(a), set(&[1, 3]));
        m.group_assign(a, &set(&[99]), 1.0); // out of range ignored
        assert_eq!(m.group_members(a).len(), 2);
        m.remove_vertex_group(b);
        assert_eq!(m.vertex_groups.len(), 1);
    }

    #[test]
    fn old_files_load_without_new_fields() {
        let m: Mesh = serde_json::from_str(r#"{"verts":[[0,0,0]],"faces":[]}"#).unwrap();
        assert!(m.vertex_groups.is_empty() && m.seams.is_empty());
        let mut g = primitives::cube(1.0);
        let i = g.add_vertex_group("A");
        g.group_assign(i, &set(&[1]), 0.5);
        g.seams.insert((0, 1));
        let back: Mesh = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
        assert_eq!(back, g);
    }

    #[test]
    fn prop_falloff_curves() {
        for f in PropFalloff::ALL {
            assert!((f.weight(0.0, 2.0) - 1.0).abs() < 1e-4);
            assert_eq!(f.weight(2.0, 2.0), 0.0);
            assert_eq!(f.weight(3.0, 2.0), 0.0);
            assert!(f.weight(1.0, 2.0) > 0.0);
        }
        assert!(PropFalloff::Sharp.weight(1.0, 2.0) < PropFalloff::Linear.weight(1.0, 2.0));
        assert!(PropFalloff::Smooth.weight(1.0, 2.0) > PropFalloff::Linear.weight(1.0, 2.0) - 1e-6);
    }

    #[test]
    fn proportional_weights_fall_with_distance() {
        let m = primitives::grid(4, 4.0);
        let sel = set(&[12]); // centre of the 5x5 grid
        let w = proportional_weights(&m.verts, &sel, 1.5, PropFalloff::Linear);
        let get = |v: u32| w.iter().find(|&&(i, _)| i == v).map(|&(_, w)| w).unwrap_or(0.0);
        assert!(get(13) > get(14)); // next to it vs. two away
        assert_eq!(get(0), 0.0); // far corner
        assert!(w.iter().all(|&(i, _)| i != 12)); // selected ones excluded
    }

    #[test]
    fn separate_selection_and_loose_parts_preserve_face_materials() {
        let mut m = primitives::cube(1.0);
        m.assign_material_to_faces(&[0, 1], 1);
        m.assign_material_to_faces(&[2], 2);
        let mut b = primitives::cube(1.0);
        b.transform(glam::Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0)));
        b.assign_material_to_faces(&[0, 1, 2], 3);
        let old_nf = m.faces.len();
        m.append(&b);
        m.append_face_materials(&b, old_nf, 0);

        let parts = separate_loose_parts(&mut m);
        assert_eq!(parts.len(), 1);
        assert_eq!(m.faces.len(), 6);
        assert_eq!(m.face_materials, vec![1, 1, 2, 0, 0, 0]);
        assert_eq!(parts[0].faces.len(), 6);
        assert_eq!(parts[0].face_materials, vec![3, 3, 3, 0, 0, 0]);

        // Separate face 2 (slot 2) from `m`.
        let sel: HashSet<u32> = m.faces[2].iter().copied().collect();
        let extracted = separate_selection(&mut m, &sel).unwrap();
        assert_eq!(extracted.faces.len(), 1);
        assert_eq!(extracted.face_materials, vec![2]);
        assert_eq!(m.faces.len(), 5);
        assert_eq!(m.face_materials, vec![1, 1, 0, 0, 0]);
    }

    #[test]
    fn spin_preserves_face_materials() {
        let mut m = primitives::plane(2.0);
        m.set_face_material(0, 2);
        let all: HashSet<u32> = (0..4).collect();
        spin(&mut m, &all, &SpinParams { center: Vec3::new(5.0, 0.0, 0.0), steps: 4, ..Default::default() });
        assert_eq!(m.faces.len(), 1 + 4 * 4);
        assert_eq!(m.face_materials.len(), m.faces.len());
        assert!(m.face_materials.iter().all(|&s| s == 2));
    }

    #[test]
    fn separate_by_material_splits_cleanly() {
        let mut m = primitives::cube(2.0);
        m.assign_material_to_faces(&[0, 5], 2);
        m.assign_material_to_faces(&[1, 3], 1);
        let parts = separate_by_material(&m);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].0, 0);
        assert_eq!(parts[0].1.faces.len(), 2);
        assert!(!parts[0].1.has_face_materials());
        assert!(parts[0].1.has_uvs());
        assert_eq!(parts[1].0, 1);
        assert_eq!(parts[1].1.faces.len(), 2);
        assert!(!parts[1].1.has_face_materials());
        assert_eq!(parts[2].0, 2);
        assert_eq!(parts[2].1.faces.len(), 2);
        assert!(!parts[2].1.has_face_materials());

        // Single-material mesh returns one entry for slot 0.
        let single = primitives::cube(1.0);
        let s_parts = separate_by_material(&single);
        assert_eq!(s_parts.len(), 1);
        assert_eq!(s_parts[0].0, 0);
        assert_eq!(s_parts[0].1.faces.len(), 6);

        assert!(separate_by_material(&Mesh::default()).is_empty());
    }
}
