//! Local-space weight dabs, heatmap colors, and batch weight operators.
use crate::{
    mesh::{Mesh, MeshBvh},
    rig::Skin,
};
use glam::Vec3;

/// Smooth 5-stop weight heatmap gradient:
/// blue (0.0) -> cyan (0.25) -> green (0.50) -> yellow (0.75) -> red (1.0).
pub fn heatmap_color(w: f32) -> [f32; 4] {
    let w = if w.is_finite() { w.clamp(0.0, 1.0) } else { 0.0 };
    if w <= 0.25 {
        let t = w * 4.0;
        [0.0, t, 1.0, 1.0]
    } else if w <= 0.5 {
        let t = (w - 0.25) * 4.0;
        [0.0, 1.0, 1.0 - t, 1.0]
    } else if w <= 0.75 {
        let t = (w - 0.5) * 4.0;
        [t, 1.0, 0.0, 1.0]
    } else {
        let t = (w - 0.75) * 4.0;
        [1.0, 1.0 - t, 0.0, 1.0]
    }
}

/// True when `name` carries a conventional left-side token.
pub fn is_left_bone(name: &str) -> bool {
    [".L", "_L", ".l", "_l"].iter().any(|s| name.ends_with(s))
        || name.contains("Left")
        || name.contains("left")
}

/// True when `name` carries a conventional right-side token.
pub fn is_right_bone(name: &str) -> bool {
    [".R", "_R", ".r", "_r"].iter().any(|s| name.ends_with(s))
        || name.contains("Right")
        || name.contains("right")
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Brush {
    #[default]
    Add,
    Subtract,
    Smooth,
    Set,
}

#[derive(Clone, Debug)]
pub struct Dab {
    pub center: Vec3,
    pub radius: f32,
    pub strength: f32,
    pub value: f32,
    pub brush: Brush,
    pub normalize: bool,
    pub mirror: bool,
}

/// Only conventional side tokens are exchanged; central bones keep their name.
pub fn mirrored_bone(name: &str) -> String {
    for (a, b) in [(".L", ".R"), ("_L", "_R"), (".l", ".r"), ("_l", "_r")] {
        if let Some(stem) = name.strip_suffix(a) {
            return format!("{stem}{b}");
        }
        if let Some(stem) = name.strip_suffix(b) {
            return format!("{stem}{a}");
        }
    }
    for (a, b) in [("Left", "Right"), ("left", "right")] {
        if name.contains(a) {
            return name.replacen(a, b, 1);
        }
        if name.contains(b) {
            return name.replacen(b, a, 1);
        }
    }
    name.into()
}

impl Skin {
    pub fn paint_dab(
        &mut self,
        mesh: &Mesh,
        bone: &str,
        dab: &Dab,
        visible: &[bool],
        bones: &[String],
    ) {
        if !dab.radius.is_finite() || dab.radius <= 0.0 || !dab.strength.is_finite() {
            return;
        }
        let nverts = mesh.verts.len();
        let r_sq = dab.radius * dab.radius;
        let inv_r = 1.0 / dab.radius;
        let strength = dab.strength.clamp(0., 1.);
        let set_val = dab.value.clamp(0., 1.);

        // Collect vertices hit by the brush first; bail early if none.
        let mut hits: Vec<(usize, f32)> = Vec::new();
        for (v, p) in mesh.verts.iter().enumerate() {
            if !visible.get(v).copied().unwrap_or(false) {
                continue;
            }
            let d2 = p.distance_squared(dab.center);
            if d2 >= r_sq {
                continue;
            }
            let falloff = 1.0 - d2.sqrt() * inv_r;
            hits.push((v, strength * falloff * falloff));
        }
        if hits.is_empty() {
            return;
        }

        // Only compute adjacency for hit vertices when using the Smooth brush.
        let smooth_nb: Vec<Vec<u32>> = if dab.brush == Brush::Smooth {
            let mut slot = vec![u32::MAX; nverts];
            for (k, &(v, _)) in hits.iter().enumerate() {
                slot[v] = k as u32;
            }
            let mut nb = vec![Vec::new(); hits.len()];
            for f in &mesh.faces {
                let n = f.len();
                for k in 0..n {
                    let a = f[k];
                    let b = f[(k + 1) % n];
                    if let Some(&sa) = slot.get(a as usize) {
                        if sa != u32::MAX {
                            let list = &mut nb[sa as usize];
                            if !list.contains(&b) {
                                list.push(b);
                            }
                        }
                    }
                    if let Some(&sb) = slot.get(b as usize) {
                        if sb != u32::MAX {
                            let list = &mut nb[sb as usize];
                            if !list.contains(&a) {
                                list.push(a);
                            }
                        }
                    }
                }
            }
            nb
        } else {
            Vec::new()
        };

        let other_bone = if dab.mirror {
            let other = mirrored_bone(bone);
            if bones.contains(&other) {
                Some(other)
            } else {
                None
            }
        } else {
            None
        };

        // Pre-filter mirror candidates to vertices within the mirrored brush sphere.
        let tolerance = (dab.radius * 0.001).max(1e-5);
        let tol_sq = tolerance * tolerance;
        let mirror_cands: Vec<(usize, Vec3)> = if other_bone.is_some() {
            let ref_center = Vec3::new(-dab.center.x, dab.center.y, dab.center.z);
            let bound_sq = (dab.radius + tolerance) * (dab.radius + tolerance);
            let mut cands: Vec<(usize, Vec3)> = mesh
                .verts
                .iter()
                .enumerate()
                .filter(|(_, q)| q.distance_squared(ref_center) <= bound_sq)
                .map(|(idx, &q)| (idx, q))
                .collect();
            if cands.len() > 32 {
                cands.sort_unstable_by(|a, b| a.1.x.total_cmp(&b.1.x));
            }
            cands
        } else {
            Vec::new()
        };

        let old_col: &[f32] = self.weights.get(bone).map(Vec::as_slice).unwrap_or(&[]);
        let mut direct_edits: Vec<(usize, f32)> = Vec::with_capacity(hits.len());
        let mut mirror_edits: Vec<(usize, f32)> = Vec::new();
        for (k, &(v, amount)) in hits.iter().enumerate() {
            let w = old_col.get(v).copied().unwrap_or(0.0);
            let target = match dab.brush {
                Brush::Add => w + amount,
                Brush::Subtract => w - amount,
                Brush::Set => w + (set_val - w) * amount,
                Brush::Smooth => {
                    let ns = &smooth_nb[k];
                    let mean = if ns.is_empty() {
                        w
                    } else {
                        ns.iter()
                            .map(|&n| old_col.get(n as usize).copied().unwrap_or(0.0))
                            .sum::<f32>()
                            / ns.len() as f32
                    };
                    w + (mean - w) * amount
                }
            }
            .clamp(0., 1.);
            direct_edits.push((v, target));
            if other_bone.is_some() && !mirror_cands.is_empty() {
                let p = mesh.verts[v];
                let reflected = Vec3::new(-p.x, p.y, p.z);
                let slice = if mirror_cands.len() > 32 {
                    let lo = mirror_cands.partition_point(|(_, q)| q.x < reflected.x - tolerance);
                    let hi = mirror_cands.partition_point(|(_, q)| q.x <= reflected.x + tolerance);
                    &mirror_cands[lo..hi]
                } else {
                    &mirror_cands[..]
                };
                let mut best: Option<(usize, f32)> = None;
                for &(idx, q) in slice {
                    let d2 = q.distance_squared(reflected);
                    if d2 <= tol_sq {
                        match best {
                            None => best = Some((idx, d2)),
                            Some((best_idx, best_d2))
                                if d2 < best_d2 || (d2 == best_d2 && idx < best_idx) =>
                            {
                                best = Some((idx, d2));
                            }
                            _ => {}
                        }
                    }
                }
                if let Some((mv, _)) = best {
                    if mv != v {
                        mirror_edits.push((mv, target));
                    }
                }
            }
        }

        // Deduplicate mirror edits keeping first occurrence (matching `entry.or_insert`).
        if !mirror_edits.is_empty() {
            let mut seen = std::collections::HashSet::with_capacity(mirror_edits.len());
            mirror_edits.retain(|(mv, _)| seen.insert(*mv));
        }

        // Handle same-bone mirroring (e.g. central bone): direct edits overwrite mirror edits.
        if let Some(ref other) = other_bone {
            if other == bone {
                if !mirror_edits.is_empty() {
                    let direct_set: std::collections::HashSet<usize> =
                        direct_edits.iter().map(|&(v, _)| v).collect();
                    for (mv, val) in mirror_edits.drain(..) {
                        if !direct_set.contains(&mv) {
                            direct_edits.push((mv, val));
                        }
                    }
                    direct_edits.sort_unstable_by_key(|&(v, _)| v);
                }
            } else if !mirror_edits.is_empty() {
                mirror_edits.sort_unstable_by_key(|&(v, _)| v);
            }
        }

        // Apply edits in the exact lexicographic `(bone_name, vertex_index)` order.
        let apply_column = |skin: &mut Skin, col_name: &str, edits: &[(usize, f32)]| {
            if edits.is_empty() {
                return;
            }
            if dab.normalize {
                skin.weights.entry(col_name.to_string()).or_default();
                for w in skin.weights.values_mut() {
                    if w.len() != nverts {
                        w.resize(nverts, 0.0);
                    }
                }
                for &(v, value) in edits {
                    let others: f32 = skin
                        .weights
                        .iter()
                        .filter(|(n, _)| n.as_str() != col_name)
                        .map(|(_, w)| w[v])
                        .sum();
                    let normalized = if others <= 1e-6 && value > 0.0 { 1.0 } else { value }.clamp(0.0, 1.0);
                    for (n, w) in skin.weights.iter_mut() {
                        if n.as_str() == col_name {
                            w[v] = normalized;
                        } else if others > 1e-6 {
                            w[v] = w[v] / others * (1.0 - normalized);
                        }
                    }
                }
            } else {
                let col = skin
                    .weights
                    .entry(col_name.to_string())
                    .or_insert_with(|| vec![0.0; nverts]);
                if col.len() != nverts {
                    col.resize(nverts, 0.0);
                }
                for &(v, value) in edits {
                    col[v] = value;
                }
            }
        };

        match other_bone {
            Some(ref other) if other != bone && !mirror_edits.is_empty() => {
                if bone <= other.as_str() {
                    apply_column(self, bone, &direct_edits);
                    apply_column(self, other, &mirror_edits);
                } else {
                    apply_column(self, other, &mirror_edits);
                    apply_column(self, bone, &direct_edits);
                }
            }
            _ => apply_column(self, bone, &direct_edits),
        }
    }

    /// BVH-accelerated weight dab: queries only faces inside the brush sphere
    /// via `MeshBvh::query_sphere_faces`, evaluating `is_visible(v)` only for
    /// candidate vertices instead of scanning the entire mesh.
    pub fn paint_dab_bvh(
        &mut self,
        mesh: &Mesh,
        bvh: &MeshBvh,
        bone: &str,
        dab: &Dab,
        is_visible: impl Fn(usize) -> bool,
        bones: &[String],
    ) {
        if !dab.radius.is_finite() || dab.radius <= 0.0 || !dab.strength.is_finite() {
            return;
        }
        let nverts = mesh.verts.len();
        if nverts == 0 {
            return;
        }
        let mut faces_buf = Vec::new();
        bvh.query_sphere_faces(dab.center, dab.radius, &mut faces_buf);
        if faces_buf.is_empty() {
            return;
        }
        let r_sq = dab.radius * dab.radius;
        let inv_r = 1.0 / dab.radius;
        let strength = dab.strength.clamp(0.0, 1.0);
        let set_val = dab.value.clamp(0.0, 1.0);

        // Deduplicate vertices from hit faces while checking radius & visibility.
        let mut seen = vec![false; nverts];
        let mut hits: Vec<(usize, f32)> = Vec::new();
        for &fi in &faces_buf {
            let Some(f) = mesh.faces.get(fi) else { continue };
            for &vi_u32 in f {
                let v = vi_u32 as usize;
                if v >= nverts || seen[v] {
                    continue;
                }
                seen[v] = true;
                let d2 = mesh.verts[v].distance_squared(dab.center);
                if d2 >= r_sq {
                    continue;
                }
                if !is_visible(v) {
                    continue;
                }
                let falloff = 1.0 - d2.sqrt() * inv_r;
                hits.push((v, strength * falloff * falloff));
            }
        }
        if hits.is_empty() {
            return;
        }
        hits.sort_unstable_by_key(|&(v, _)| v);

        let smooth_nb: Vec<Vec<u32>> = if dab.brush == Brush::Smooth {
            let mut slot = vec![u32::MAX; nverts];
            for (k, &(v, _)) in hits.iter().enumerate() {
                slot[v] = k as u32;
            }
            let mut nb = vec![Vec::new(); hits.len()];
            for f in &mesh.faces {
                let n = f.len();
                for k in 0..n {
                    let a = f[k];
                    let b = f[(k + 1) % n];
                    if let Some(&sa) = slot.get(a as usize) {
                        if sa != u32::MAX && !nb[sa as usize].contains(&b) {
                            nb[sa as usize].push(b);
                        }
                    }
                    if let Some(&sb) = slot.get(b as usize) {
                        if sb != u32::MAX && !nb[sb as usize].contains(&a) {
                            nb[sb as usize].push(a);
                        }
                    }
                }
            }
            nb
        } else {
            Vec::new()
        };

        let other_bone = if dab.mirror {
            let other = mirrored_bone(bone);
            if bones.contains(&other) {
                Some(other)
            } else {
                None
            }
        } else {
            None
        };

        let tolerance = (dab.radius * 0.001).max(1e-5);
        let tol_sq = tolerance * tolerance;
        let mirror_cands: Vec<(usize, Vec3)> = if other_bone.is_some() {
            let ref_center = Vec3::new(-dab.center.x, dab.center.y, dab.center.z);
            let mut mfaces = Vec::new();
            bvh.query_sphere_faces(ref_center, dab.radius + tolerance, &mut mfaces);
            let mut mseen = vec![false; nverts];
            let mut cands = Vec::new();
            let bound_sq = (dab.radius + tolerance) * (dab.radius + tolerance);
            for &fi in &mfaces {
                let Some(f) = mesh.faces.get(fi) else { continue };
                for &vi_u32 in f {
                    let v = vi_u32 as usize;
                    if v < nverts && !mseen[v] {
                        mseen[v] = true;
                        let q = mesh.verts[v];
                        if q.distance_squared(ref_center) <= bound_sq {
                            cands.push((v, q));
                        }
                    }
                }
            }
            if cands.len() > 32 {
                cands.sort_unstable_by(|a, b| a.1.x.total_cmp(&b.1.x));
            }
            cands
        } else {
            Vec::new()
        };

        let old_col: &[f32] = self.weights.get(bone).map(Vec::as_slice).unwrap_or(&[]);
        let mut direct_edits: Vec<(usize, f32)> = Vec::with_capacity(hits.len());
        let mut mirror_edits: Vec<(usize, f32)> = Vec::new();
        for (k, &(v, amount)) in hits.iter().enumerate() {
            let w = old_col.get(v).copied().unwrap_or(0.0);
            let target = match dab.brush {
                Brush::Add => w + amount,
                Brush::Subtract => w - amount,
                Brush::Set => w + (set_val - w) * amount,
                Brush::Smooth => {
                    let ns = &smooth_nb[k];
                    let mean = if ns.is_empty() {
                        w
                    } else {
                        ns.iter()
                            .map(|&n| old_col.get(n as usize).copied().unwrap_or(0.0))
                            .sum::<f32>()
                            / ns.len() as f32
                    };
                    w + (mean - w) * amount
                }
            }
            .clamp(0.0, 1.0);
            direct_edits.push((v, target));
            if other_bone.is_some() && !mirror_cands.is_empty() {
                let p = mesh.verts[v];
                let reflected = Vec3::new(-p.x, p.y, p.z);
                let slice = if mirror_cands.len() > 32 {
                    let lo = mirror_cands.partition_point(|(_, q)| q.x < reflected.x - tolerance);
                    let hi = mirror_cands.partition_point(|(_, q)| q.x <= reflected.x + tolerance);
                    &mirror_cands[lo..hi]
                } else {
                    &mirror_cands[..]
                };
                let mut best: Option<(usize, f32)> = None;
                for &(idx, q) in slice {
                    let d2 = q.distance_squared(reflected);
                    if d2 <= tol_sq {
                        match best {
                            None => best = Some((idx, d2)),
                            Some((best_idx, best_d2))
                                if d2 < best_d2 || (d2 == best_d2 && idx < best_idx) =>
                            {
                                best = Some((idx, d2));
                            }
                            _ => {}
                        }
                    }
                }
                if let Some((mv, _)) = best {
                    if mv != v {
                        mirror_edits.push((mv, target));
                    }
                }
            }
        }

        if !mirror_edits.is_empty() {
            let mut seen_m = std::collections::HashSet::with_capacity(mirror_edits.len());
            mirror_edits.retain(|(mv, _)| seen_m.insert(*mv));
        }
        if let Some(ref other) = other_bone {
            if other == bone {
                if !mirror_edits.is_empty() {
                    let direct_set: std::collections::HashSet<usize> =
                        direct_edits.iter().map(|&(v, _)| v).collect();
                    for (mv, val) in mirror_edits.drain(..) {
                        if !direct_set.contains(&mv) {
                            direct_edits.push((mv, val));
                        }
                    }
                    direct_edits.sort_unstable_by_key(|&(v, _)| v);
                }
            } else if !mirror_edits.is_empty() {
                mirror_edits.sort_unstable_by_key(|&(v, _)| v);
            }
        }

        let apply_column = |skin: &mut Skin, col_name: &str, edits: &[(usize, f32)]| {
            if edits.is_empty() {
                return;
            }
            if dab.normalize {
                skin.weights.entry(col_name.to_string()).or_default();
                for w in skin.weights.values_mut() {
                    if w.len() != nverts {
                        w.resize(nverts, 0.0);
                    }
                }
                for &(v, value) in edits {
                    let others: f32 = skin
                        .weights
                        .iter()
                        .filter(|(n, _)| n.as_str() != col_name)
                        .map(|(_, w)| w[v])
                        .sum();
                    let normalized =
                        if others <= 1e-6 && value > 0.0 { 1.0 } else { value }.clamp(0.0, 1.0);
                    for (n, w) in skin.weights.iter_mut() {
                        if n.as_str() == col_name {
                            w[v] = normalized;
                        } else if others > 1e-6 {
                            w[v] = w[v] / others * (1.0 - normalized);
                        }
                    }
                }
            } else {
                let col = skin
                    .weights
                    .entry(col_name.to_string())
                    .or_insert_with(|| vec![0.0; nverts]);
                if col.len() != nverts {
                    col.resize(nverts, 0.0);
                }
                for &(v, value) in edits {
                    col[v] = value;
                }
            }
        };

        match other_bone {
            Some(ref other) if other != bone && !mirror_edits.is_empty() => {
                if bone <= other.as_str() {
                    apply_column(self, bone, &direct_edits);
                    apply_column(self, other, &mirror_edits);
                } else {
                    apply_column(self, other, &mirror_edits);
                    apply_column(self, bone, &direct_edits);
                }
            }
            _ => apply_column(self, bone, &direct_edits),
        }
    }

    /// Normalize every vertex row so all non-zero rows sum to 1.0.
    pub fn normalize_all(&mut self, nverts: usize) {
        for w in self.weights.values_mut() {
            if w.len() != nverts {
                w.resize(nverts, 0.0);
            }
            for x in w.iter_mut() {
                if !x.is_finite() || *x < 0.0 {
                    *x = 0.0;
                }
            }
        }
        self.normalize(nverts);
    }

    /// Keep at most the top `max_bones` influences per vertex (standard game-engine
    /// GPU skinning limit is 4) and renormalize each vertex row to sum to 1.0.
    pub fn limit_influences(&mut self, nverts: usize, max_bones: usize) {
        if self.weights.is_empty() || nverts == 0 {
            return;
        }
        let max_bones = max_bones.max(1);
        let keys: Vec<String> = self.weights.keys().cloned().collect();
        for w in self.weights.values_mut() {
            if w.len() != nverts {
                w.resize(nverts, 0.0);
            }
            for x in w.iter_mut() {
                if !x.is_finite() || *x < 0.0 {
                    *x = 0.0;
                }
            }
        }
        let mut row: Vec<(usize, f32)> = Vec::with_capacity(keys.len());
        for v in 0..nverts {
            row.clear();
            for (ci, k) in keys.iter().enumerate() {
                let w = self.weights[k][v];
                if w > 0.0 {
                    row.push((ci, w));
                }
            }
            if row.len() > max_bones {
                row.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                for &(ci, _) in &row[max_bones..] {
                    self.weights.get_mut(&keys[ci]).unwrap()[v] = 0.0;
                }
                row.truncate(max_bones);
            }
            let sum: f32 = row.iter().map(|(_, w)| *w).sum();
            if sum > 1e-6 {
                let inv = 1.0 / sum;
                for &(ci, w) in &row {
                    self.weights.get_mut(&keys[ci]).unwrap()[v] = (w * inv).clamp(0.0, 1.0);
                }
            }
        }
    }

    /// Laplacian smooth the active bone's weights across 1-ring mesh neighbors.
    pub fn smooth_bone_weights(
        &mut self,
        mesh: &Mesh,
        bone: &str,
        factor: f32,
        iterations: usize,
        normalize: bool,
    ) {
        let nverts = mesh.verts.len();
        if nverts == 0 || iterations == 0 {
            return;
        }
        let Some(existing) = self.weights.get(bone) else {
            return;
        };
        let factor = factor.clamp(0.0, 1.0);
        if factor <= 0.0 {
            return;
        }

        // Build 1-ring neighbor lists from mesh faces.
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); nverts];
        for f in &mesh.faces {
            let n = f.len();
            if n < 2 {
                continue;
            }
            for k in 0..n {
                let a = f[k] as usize;
                let b = f[(k + 1) % n] as usize;
                if a < nverts && b < nverts && a != b {
                    if !adj[a].contains(&b) {
                        adj[a].push(b);
                    }
                    if !adj[b].contains(&a) {
                        adj[b].push(a);
                    }
                }
            }
        }

        let mut cur = existing.clone();
        cur.resize(nverts, 0.0);
        let mut next = vec![0.0f32; nverts];
        for _ in 0..iterations {
            for v in 0..nverts {
                let ns = &adj[v];
                if ns.is_empty() {
                    next[v] = cur[v];
                } else {
                    let mean = ns.iter().map(|&u| cur[u]).sum::<f32>() / ns.len() as f32;
                    next[v] = (cur[v] + (mean - cur[v]) * factor).clamp(0.0, 1.0);
                }
            }
            std::mem::swap(&mut cur, &mut next);
        }

        if let Some(col) = self.weights.get_mut(bone) {
            *col = cur;
        }
        if normalize {
            self.normalize_all(nverts);
        }
    }

    /// Mirror weights cleanly across `X = 0` between `.L`/`.R` or `Left`/`Right` bone pairs.
    /// When `bone` is `Some(b)`, mirrors `b` onto its counterpart `mirrored_bone(b)` (or
    /// symmetrizes central bones). When `bone` is `None`, mirrors all left-side bones to
    /// right-side bones (and vice-versa if only the right bone exists) across the whole skin.
    pub fn mirror_weights_x(
        &mut self,
        mesh: &Mesh,
        bone: Option<&str>,
        bones: &[String],
        normalize: bool,
    ) -> usize {
        let nverts = mesh.verts.len();
        if nverts == 0 {
            return 0;
        }
        // Build sorted-by-X vertex index for O(V log V) mirrored vertex lookup.
        let mut sorted: Vec<(usize, Vec3)> = mesh
            .verts
            .iter()
            .enumerate()
            .map(|(i, &p)| (i, p))
            .collect();
        sorted.sort_unstable_by(|a, b| a.1.x.total_cmp(&b.1.x));

        let scale = mesh
            .bounds()
            .map(|(lo, hi)| (hi - lo).length())
            .unwrap_or(1.0)
            .max(1e-3);
        let tol = (scale * 0.005).max(1e-4);
        let tol_sq = tol * tol;

        let mut mirror_map: Vec<Option<usize>> = vec![None; nverts];
        for (v, &p) in mesh.verts.iter().enumerate() {
            let target = Vec3::new(-p.x, p.y, p.z);
            let lo = sorted.partition_point(|(_, q)| q.x < target.x - tol);
            let hi = sorted.partition_point(|(_, q)| q.x <= target.x + tol);
            let mut best: Option<(usize, f32)> = None;
            for &(idx, q) in &sorted[lo..hi] {
                let d2 = q.distance_squared(target);
                if d2 <= tol_sq
                    && best.is_none_or(|(bi, bd)| d2 < bd || (d2 == bd && idx < bi))
                {
                    best = Some((idx, d2));
                }
            }
            mirror_map[v] = best.map(|(idx, _)| idx);
        }

        let pairs: Vec<(String, String)> = if let Some(b) = bone {
            let other = mirrored_bone(b);
            if other == b || bones.is_empty() || bones.contains(&other) {
                vec![(b.to_string(), other)]
            } else {
                Vec::new()
            }
        } else {
            let mut list = Vec::new();
            let existing_keys: Vec<String> = self.weights.keys().cloned().collect();
            let mut visited = std::collections::HashSet::new();
            for name in &existing_keys {
                if !visited.insert(name.clone()) {
                    continue;
                }
                let other = mirrored_bone(name);
                if other == *name {
                    list.push((name.clone(), other));
                } else if (is_left_bone(name)
                    || (is_right_bone(name) && !self.weights.contains_key(&other)))
                    && (bones.is_empty() || bones.contains(&other))
                {
                    visited.insert(other.clone());
                    list.push((name.clone(), other));
                }
            }
            list
        };

        let mut mirrored_bones = 0usize;
        for (src_name, dst_name) in pairs {
            let Some(src) = self.weights.get(&src_name).cloned() else {
                continue;
            };
            let mut dst = vec![0.0f32; nverts];
            if src_name == dst_name {
                // Central bone: mirror +X side onto -X side (keep centerline).
                for (v, &p) in mesh.verts.iter().enumerate() {
                    if p.x >= -1e-5 {
                        let w = src.get(v).copied().unwrap_or(0.0);
                        dst[v] = w;
                        if let Some(mv) = mirror_map[v] {
                            dst[mv] = w;
                        }
                    }
                }
            } else {
                for (v, &mv_opt) in mirror_map.iter().enumerate() {
                    let w = src.get(v).copied().unwrap_or(0.0);
                    if let Some(mv) = mv_opt {
                        dst[mv] = w;
                    }
                }
            }
            self.weights.insert(dst_name, dst);
            mirrored_bones += 1;
        }

        if normalize && mirrored_bones > 0 {
            self.normalize_all(nverts);
        }
        mirrored_bones
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn mesh() -> Mesh {
        Mesh {
            verts: vec![Vec3::new(-1., 0., 0.), Vec3::new(1., 0., 0.), Vec3::ZERO],
            faces: vec![vec![0, 1, 2]],
            ..Default::default()
        }
    }
    fn dab(brush: Brush) -> Dab {
        Dab {
            center: Vec3::new(-1., 0., 0.),
            radius: 0.5,
            strength: 1.,
            value: 0.25,
            brush,
            normalize: false,
            mirror: false,
        }
    }
    #[test]
    fn brushes_and_geometry_name_mirror() {
        let mesh = mesh();
        let mut skin = Skin::default();
        let mut d = dab(Brush::Set);
        d.mirror = true;
        skin.paint_dab(
            &mesh,
            "Arm.L",
            &d,
            &[true, false, false],
            &["Arm.L".into(), "Arm.R".into()],
        );
        assert_eq!(skin.weight("Arm.L", 0), 0.25);
        assert_eq!(skin.weight("Arm.R", 1), 0.25);
        d.mirror = false;
        d.brush = Brush::Add;
        d.strength = 0.5;
        skin.paint_dab(&mesh, "Arm.L", &d, &[true; 3], &[]);
        assert_eq!(skin.weight("Arm.L", 0), 0.75);
        d.brush = Brush::Subtract;
        skin.paint_dab(&mesh, "Arm.L", &d, &[true; 3], &[]);
        assert_eq!(skin.weight("Arm.L", 0), 0.25);
        d.brush = Brush::Smooth;
        d.strength = 1.;
        skin.paint_dab(&mesh, "Arm.L", &d, &[true; 3], &[]);
        assert_eq!(skin.weight("Arm.L", 0), 0.);
        assert_eq!(mirrored_bone("mix:LeftEye"), "mix:RightEye");
    }
    #[test]
    fn normalized_zero_rows_and_occlusion() {
        let mesh = mesh();
        let mut skin = Skin::default();
        skin.weights.insert("A".into(), vec![0.5, 0., 0.]);
        skin.weights.insert("B".into(), vec![0.5, 0., 0.]);
        let mut d = dab(Brush::Set);
        d.normalize = true;
        skin.paint_dab(&mesh, "A", &d, &[true; 3], &[]);
        assert_eq!(skin.weight("A", 0), 0.25);
        assert_eq!(skin.weight("B", 0), 0.75);
        assert_eq!(skin.weight("A", 1) + skin.weight("B", 1), 0.);
        let before = skin.clone();
        skin.paint_dab(&mesh, "A", &d, &[false; 3], &[]);
        assert_eq!(skin, before);
        d.center = Vec3::ZERO;
        skin.paint_dab(&mesh, "A", &d, &[true; 3], &[]);
        assert_eq!(skin.weight("A", 2), 1.);
        d.brush = Brush::Subtract;
        skin.paint_dab(&mesh, "A", &d, &[true; 3], &[]);
        assert_eq!(skin.weight("A", 2), 0.);
    }
    #[test]
    fn painting_undo_restores_weights() {
        use crate::{
            history::History,
            scene::{ObjKind, Object, Scene},
        };
        let mut scene = Scene::default();
        let mut object = Object::new(0, "Mesh", ObjKind::Mesh(crate::mesh::MeshRef::new(mesh())));
        object.skin = Some(Skin::default());
        let id = scene.add(object);
        let before = scene.clone();
        let mut history = History::default();
        scene.get_mut(id).unwrap().skin.as_mut().unwrap().paint_dab(
            &mesh(),
            "A",
            &dab(Brush::Add),
            &[true; 3],
            &[],
        );
        history.push(before.clone(), "Paint");
        let (restored, _) = history.undo(&scene).unwrap();
        assert_eq!(restored, before);
    }

    #[test]
    fn heatmap_color_gradient_stops() {
        assert_eq!(heatmap_color(0.0), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(heatmap_color(0.25), [0.0, 1.0, 1.0, 1.0]);
        assert_eq!(heatmap_color(0.5), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(heatmap_color(0.75), [1.0, 1.0, 0.0, 1.0]);
        assert_eq!(heatmap_color(1.0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(heatmap_color(-2.0), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(heatmap_color(5.0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(heatmap_color(f32::NAN), [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn normalize_all_and_limit_4_bones() {
        let mut skin = Skin::default();
        skin.weights.insert("B0".into(), vec![0.8, 0.0]);
        skin.weights.insert("B1".into(), vec![0.6, 0.0]);
        skin.weights.insert("B2".into(), vec![0.4, 0.0]);
        skin.weights.insert("B3".into(), vec![0.3, 0.0]);
        skin.weights.insert("B4".into(), vec![0.2, 0.0]);
        skin.weights.insert("B5".into(), vec![0.1, 0.0]);

        skin.normalize_all(2);
        let sum0: f32 = skin.weights.values().map(|col| col[0]).sum();
        assert!((sum0 - 1.0).abs() < 1e-5, "sum0={sum0}");
        let sum1: f32 = skin.weights.values().map(|col| col[1]).sum();
        assert_eq!(sum1, 0.0);

        skin.limit_influences(2, 4);
        let nonzero = skin.weights.values().filter(|col| col[0] > 0.0).count();
        assert_eq!(nonzero, 4);
        assert_eq!(skin.weight("B4", 0), 0.0);
        assert_eq!(skin.weight("B5", 0), 0.0);
        let sum_limited: f32 = skin.weights.values().map(|col| col[0]).sum();
        assert!((sum_limited - 1.0).abs() < 1e-5, "sum_limited={sum_limited}");
    }

    #[test]
    fn smooth_and_mirror_x_lr_pairs() {
        let m = Mesh {
            verts: vec![
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(-1.0, 0.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
            ],
            faces: vec![vec![0, 1, 2]],
            ..Default::default()
        };
        let mut skin = Skin::default();
        skin.weights.insert("Arm.L".into(), vec![1.0, 0.0, 0.0]);
        skin.weights.insert("Arm.R".into(), vec![0.0, 0.0, 0.0]);
        skin.weights.insert("Spine".into(), vec![0.0, 0.0, 1.0]);

        let bones = vec!["Arm.L".into(), "Arm.R".into(), "Spine".into()];
        let count = skin.mirror_weights_x(&m, Some("Arm.L"), &bones, false);
        assert_eq!(count, 1);
        assert_eq!(skin.weight("Arm.R", 1), 1.0);
        assert_eq!(skin.weight("Arm.R", 0), 0.0);

        // Smooth Arm.L across triangle neighbors: vertex 0 (1.0) averages with 1 (0.0) & 2 (0.0).
        skin.smooth_bone_weights(&m, "Arm.L", 0.5, 1, false);
        assert!((skin.weight("Arm.L", 0) - 0.5).abs() < 1e-5);
        assert!(skin.weight("Arm.L", 2) > 0.0);
    }

    #[test]
    fn paint_dab_bvh_paints_nearby_vertices() {
        let m = mesh();
        let bvh = MeshBvh::build(&m);
        let mut skin = Skin::default();
        let mut d = dab(Brush::Set);
        d.mirror = true;
        skin.paint_dab_bvh(
            &m,
            &bvh,
            "Arm.L",
            &d,
            |v| v == 0,
            &["Arm.L".into(), "Arm.R".into()],
        );
        assert_eq!(skin.weight("Arm.L", 0), 0.25);
        assert_eq!(skin.weight("Arm.R", 1), 0.25);
    }
}
