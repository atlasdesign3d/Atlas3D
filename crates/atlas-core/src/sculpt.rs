//! Sculpt mode brushes. Everything runs in mesh-local space; the app
//! converts the stroke (raycast hit, brush radius, grab motion) from world
//! space before calling [`Mesh::sculpt_dab`].

use crate::mesh::{ekey, fast_map_with_capacity, FastHashMap, Mesh};
use glam::Vec3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brush {
    Draw,
    Smooth,
    Grab,
    Inflate,
    Flatten,
    Mask,
    ClayStrips,
    Pinch,
    Crease,
    SnakeHook,
    Layer,
    Scrape,
    Stamp,
}

impl Brush {
    pub const ALL: [Brush; 13] = [Brush::Draw, Brush::Smooth, Brush::Grab, Brush::Inflate, Brush::Flatten, Brush::Mask, Brush::ClayStrips, Brush::Pinch, Brush::Crease, Brush::SnakeHook, Brush::Layer, Brush::Scrape, Brush::Stamp];

    /// English name (also the translation key).
    pub fn name(self) -> &'static str {
        match self {
            Brush::Draw => "Draw",
            Brush::Smooth => "Smooth",
            Brush::Grab => "Grab",
            Brush::Inflate => "Inflate",
            Brush::Flatten => "Flatten",
            Brush::ClayStrips => "Clay Strips",
            Brush::Pinch => "Pinch",
            Brush::Crease => "Crease",
            Brush::SnakeHook => "Snake Hook",
            Brush::Layer => "Layer",
            Brush::Scrape => "Scrape",
            Brush::Stamp => "Alpha Stamp",
            Brush::Mask => "Mask",
        }
    }

    /// English tooltip (also the translation key).
    pub fn tip(self) -> &'static str {
        match self {
            Brush::Draw => "Push the surface out (Shift: carve in)",
            Brush::Smooth => "Relax the surface (Shift: sharpen)",
            Brush::Grab => "Drag the surface with the pointer",
            Brush::Inflate => "Swell along each vertex normal (Shift: shrink)",
            Brush::Flatten => "Flatten toward the hit plane (Shift: raise)",
            Brush::ClayStrips => "Clay Strips",
            Brush::Pinch => "Pinch",
            Brush::Crease => "Crease",
            Brush::SnakeHook => "Snake Hook",
            Brush::Layer => "Layer",
            Brush::Scrape => "Scrape",
            Brush::Stamp => "Alpha Stamp",
            Brush::Mask => "Paint protection from other brushes (Shift: erase)",
        }
    }
}

/// One brush stamp in mesh-local space.
#[derive(Clone, Debug)]
pub struct Dab {
    pub center: Vec3,
    /// Surface normal at the hit (grab/smooth ignore it).
    pub normal: Vec3,
    pub radius: f32,
    /// 0..1, scaled by the falloff and the inverse mask.
    pub strength: f32,
    /// Grab only: local-space motion since the previous dab.
    pub delta: Vec3,
    /// Shift held: carve instead of draw, sharpen instead of smooth, and so on.
    pub invert: bool,
}

/// Grayscale heightmap alpha image (row-major `0..=255`) for [`Brush::Stamp`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SculptAlpha {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl SculptAlpha {
    /// Bilinear sample at normalized UV coordinates `(u, v)` in `[0, 1]`,
    /// returning a value in `[0.0, 1.0]`. Returns `0.0` on empty/malformed data.
    #[inline]
    pub fn sample(&self, u: f32, v: f32) -> f32 {
        if self.width == 0 || self.height == 0 || !u.is_finite() || !v.is_finite() {
            return 0.0;
        }
        let w = self.width as usize;
        let h = self.height as usize;
        let Some(expected) = w.checked_mul(h) else {
            return 0.0;
        };
        if self.data.len() < expected {
            return 0.0;
        }
        let fx = u.clamp(0.0, 1.0) * (self.width - 1) as f32;
        let fy = v.clamp(0.0, 1.0) * (self.height - 1) as f32;
        let x0 = (fx.floor() as usize).min(w - 1);
        let y0 = (fy.floor() as usize).min(h - 1);
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let s00 = self.data[y0 * w + x0] as f32;
        let s10 = self.data[y0 * w + x1] as f32;
        let s01 = self.data[y1 * w + x0] as f32;
        let s11 = self.data[y1 * w + x1] as f32;
        let top = s00 + (s10 - s00) * tx;
        let bot = s01 + (s11 - s01) * tx;
        ((top + (bot - top) * ty) * (1.0 / 255.0)).clamp(0.0, 1.0)
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Smooth sculpted concentric/beveled medallion alpha in `[0, 1]`, evaluated
/// in normalized tangent-plane coordinates `(du, dv)`.
#[inline]
fn default_stamp_alpha(du: f32, dv: f32) -> f32 {
    let rho = (du * du + dv * dv).sqrt().clamp(0.0, 1.0);
    let outer = smoothstep(1.0, 0.72, rho);
    let center = smoothstep(0.48, 0.20, rho);
    let ring = smoothstep(0.16, 0.04, (rho - 0.62).abs());
    (outer * (0.35 + 0.65 * center.max(ring * 0.85))).clamp(0.0, 1.0)
}

#[inline]
fn grid_cell_of(p: Vec3, inv_cell: f32) -> (i32, i32, i32) {
    let quant = |x: f32| {
        let v = (x * inv_cell).floor();
        if v.is_finite() {
            v.clamp(-2_000_000_000.0, 2_000_000_000.0) as i32
        } else {
            0
        }
    };
    (quant(p.x), quant(p.y), quant(p.z))
}

fn auto_cell_size(verts: &[Vec3]) -> f32 {
    let Some(&first) = verts.first() else {
        return 0.25;
    };
    let (mut lo, mut hi) = (first, first);
    for &v in &verts[1..] {
        if v.is_finite() {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    let span = (hi - lo).max_element().max(1e-3);
    let target = span / (verts.len() as f32).cbrt().max(1.0) * 2.0;
    target.clamp(0.02, 10.0)
}

/// Uniform spatial hash grid over `mesh.verts` (with intrusive doubly-linked
/// cell lists and lazy CSR vertex-to-face adjacency) so interactive sculpt
/// dabs touch only brush-local $O(k)$ geometry instead of scanning the full mesh.
#[derive(Clone, Debug)]
pub struct SculptIndex {
    cell_size: f32,
    inv_cell: f32,
    positions: Vec<Vec3>,
    vert_cell: Vec<(i32, i32, i32)>,
    cells: FastHashMap<(i32, i32, i32), u32>,
    prev: Vec<u32>,
    next: Vec<u32>,
    // Lazy CSR vertex -> incident face indices for O(k) Inflate & Smooth.
    face_count: usize,
    vf_offsets: Vec<u32>,
    vf_faces: Vec<u32>,
    // Reusable scratch buffers for zero-allocation interactive dabs.
    scratch_cand: Vec<usize>,
    scratch_hits: Vec<(usize, f32)>,
}

impl SculptIndex {
    /// Build a spatial index for `mesh`. When `cell_size <= 0.0` (or non-finite),
    /// an automatic cell size is derived from the mesh bounds and density.
    pub fn build(mesh: &Mesh, cell_size: f32) -> Self {
        Self::from_verts(&mesh.verts, cell_size)
    }

    /// Build a spatial index directly from vertex positions.
    pub fn from_verts(verts: &[Vec3], cell_size: f32) -> Self {
        let cell_size = if cell_size.is_finite() && cell_size > 1e-5 {
            cell_size
        } else {
            auto_cell_size(verts)
        };
        let inv_cell = 1.0 / cell_size;
        let nv = verts.len();
        let mut cells: FastHashMap<(i32, i32, i32), u32> = fast_map_with_capacity((nv / 4).max(16));
        let mut prev = vec![u32::MAX; nv];
        let mut next = vec![u32::MAX; nv];
        let mut vert_cell = Vec::with_capacity(nv);
        for (i, &p) in verts.iter().enumerate() {
            let c = grid_cell_of(p, inv_cell);
            vert_cell.push(c);
            let old_head = cells.insert(c, i as u32).unwrap_or(u32::MAX);
            next[i] = old_head;
            if old_head != u32::MAX {
                prev[old_head as usize] = i as u32;
            }
        }
        Self {
            cell_size,
            inv_cell,
            positions: verts.to_vec(),
            vert_cell,
            cells,
            prev,
            next,
            face_count: 0,
            vf_offsets: Vec::new(),
            vf_faces: Vec::new(),
            scratch_cand: Vec::new(),
            scratch_hits: Vec::new(),
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.positions.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    #[inline]
    pub fn cell_size(&self) -> f32 {
        self.cell_size
    }

    fn ensure_face_adj(&mut self, mesh: &Mesh) {
        let nv = mesh.verts.len();
        let nf = mesh.faces.len();
        if !self.vf_offsets.is_empty() && self.vf_offsets.len() == nv + 1 && self.face_count == nf {
            return;
        }
        self.vf_offsets.clear();
        self.vf_offsets.resize(nv + 1, 0);
        let mut total = 0usize;
        for f in &mesh.faces {
            for &vi in f {
                if (vi as usize) < nv {
                    self.vf_offsets[vi as usize + 1] += 1;
                    total += 1;
                }
            }
        }
        for i in 0..nv {
            self.vf_offsets[i + 1] += self.vf_offsets[i];
        }
        let mut cursor = self.vf_offsets[..nv].to_vec();
        self.vf_faces.clear();
        self.vf_faces.resize(total, 0);
        for (fi, f) in mesh.faces.iter().enumerate() {
            let fi32 = fi as u32;
            for &vi in f {
                let u = vi as usize;
                if u < nv {
                    let pos = cursor[u] as usize;
                    self.vf_faces[pos] = fi32;
                    cursor[u] += 1;
                }
            }
        }
        self.face_count = nf;
    }

    /// Incrementally update moved vertex indices in $O(|\text{touched}|)$.
    /// If `verts.len()` changed (e.g. dynamic topology refinement), rebuilds cleanly.
    pub fn update_vertices(&mut self, verts: &[Vec3], touched: &[usize]) {
        if verts.len() != self.positions.len() {
            *self = Self::from_verts(verts, self.cell_size);
            return;
        }
        let inv_cell = self.inv_cell;
        for &vi in touched {
            if vi >= self.positions.len() {
                continue;
            }
            let new_pos = verts[vi];
            self.positions[vi] = new_pos;
            let new_cell = grid_cell_of(new_pos, inv_cell);
            let old_cell = self.vert_cell[vi];
            if new_cell == old_cell {
                continue;
            }
            // Unlink `vi` from `old_cell` in O(1).
            let prev_v = self.prev[vi];
            let next_v = self.next[vi];
            if prev_v != u32::MAX {
                self.next[prev_v as usize] = next_v;
            } else if next_v != u32::MAX {
                self.cells.insert(old_cell, next_v);
            } else {
                self.cells.remove(&old_cell);
            }
            if next_v != u32::MAX {
                self.prev[next_v as usize] = prev_v;
            }
            // Prepend `vi` to `new_cell` in O(1).
            let old_head = self.cells.insert(new_cell, vi as u32).unwrap_or(u32::MAX);
            self.prev[vi] = u32::MAX;
            self.next[vi] = old_head;
            if old_head != u32::MAX {
                self.prev[old_head as usize] = vi as u32;
            }
            self.vert_cell[vi] = new_cell;
        }
    }

    /// Populate `out` (cleared first) with all vertex indices within `radius` of `center`.
    pub fn query_sphere(&self, center: Vec3, radius: f32, out: &mut Vec<usize>) {
        out.clear();
        if self.positions.is_empty() || !center.is_finite() || !radius.is_finite() || radius < 0.0 {
            return;
        }
        let r2 = radius * radius;
        let pad = Vec3::splat(radius * (1.0 + 1e-5) + 1e-6);
        let lo = grid_cell_of(center - pad, self.inv_cell);
        let hi = grid_cell_of(center + pad, self.inv_cell);
        let dx = (hi.0 as i64 - lo.0 as i64 + 1).max(0) as u128;
        let dy = (hi.1 as i64 - lo.1 as i64 + 1).max(0) as u128;
        let dz = (hi.2 as i64 - lo.2 as i64 + 1).max(0) as u128;
        let total_cells = dx.saturating_mul(dy).saturating_mul(dz);

        // Guard against oversized queries where brute scan is cheaper than probing empty cells.
        if total_cells > self.positions.len() as u128 && total_cells > 512 {
            for (i, &p) in self.positions.iter().enumerate() {
                if p.distance_squared(center) <= r2 {
                    out.push(i);
                }
            }
            return;
        }

        for cz in lo.2..=hi.2 {
            for cy in lo.1..=hi.1 {
                for cx in lo.0..=hi.0 {
                    if let Some(&head) = self.cells.get(&(cx, cy, cz)) {
                        let mut cur = head;
                        while cur != u32::MAX {
                            let vi = cur as usize;
                            if self.positions[vi].distance_squared(center) <= r2 {
                                out.push(vi);
                            }
                            cur = self.next[vi];
                        }
                    }
                }
            }
        }
    }
}

/// Smooth cosine falloff: 1 at the center, 0 at the rim.
fn falloff(d: f32, r: f32) -> f32 {
    if d >= r || r <= 0.0 {
        0.0
    } else {
        let t = d / r;
        0.5 + 0.5 * (t * std::f32::consts::PI).cos()
    }
}

impl Mesh {
    /// Mask value of one vertex (missing data reads as 0, never panics).
    pub fn mask_at(&self, v: usize) -> f32 {
        self.sculpt_mask.get(v).copied().unwrap_or(0.0).clamp(0.0, 1.0)
    }

    /// Make the mask cover every vertex (keeps already painted values).
    pub fn ensure_mask(&mut self) {
        self.sculpt_mask.resize(self.verts.len(), 0.0);
    }

    pub fn mask_clear(&mut self) {
        self.sculpt_mask.clear();
    }

    pub fn mask_invert(&mut self) {
        self.ensure_mask();
        for m in &mut self.sculpt_mask {
            *m = 1.0 - *m;
        }
    }

    /// Smooth the mask: each vertex becomes the average of itself and its
    /// edge neighbours, `passes` times (softens hard mask borders).
    pub fn mask_smooth(&mut self, passes: u32) {
        self.ensure_mask();
        let nv = self.verts.len();
        if nv == 0 {
            return;
        }
        let edges = self.edges();
        let mut offsets = vec![0u32; nv + 1];
        for &[a, b] in &edges {
            offsets[a as usize + 1] += 1;
            offsets[b as usize + 1] += 1;
        }
        for i in 0..nv {
            offsets[i + 1] += offsets[i];
        }
        let mut cursor = offsets[..nv].to_vec();
        let mut adj = vec![0u32; edges.len() * 2];
        for &[a, b] in &edges {
            let pa = cursor[a as usize] as usize;
            adj[pa] = b;
            cursor[a as usize] += 1;
            let pb = cursor[b as usize] as usize;
            adj[pb] = a;
            cursor[b as usize] += 1;
        }
        let mut cur = std::mem::take(&mut self.sculpt_mask);
        let mut next = vec![0.0f32; nv];
        for _ in 0..passes.max(1) {
            for i in 0..nv {
                let start = offsets[i] as usize;
                let end = offsets[i + 1] as usize;
                if start == end {
                    next[i] = cur[i];
                    continue;
                }
                let mut sum = cur[i];
                for &j in &adj[start..end] {
                    sum += cur[j as usize];
                }
                next[i] = (sum / (end - start + 1) as f32).clamp(0.0, 1.0);
            }
            std::mem::swap(&mut cur, &mut next);
        }
        self.sculpt_mask = cur;
    }

    pub fn mask_any(&self) -> bool {
        self.sculpt_mask.iter().any(|&m| m > 0.01)
    }

    /// Drop mask values of removed verts (parallel to `compact`).
    pub(crate) fn compact_mask(&mut self, keep: &[bool]) {
        if self.sculpt_mask.is_empty() {
            return;
        }
        if self.sculpt_mask.len() != keep.len() {
            self.sculpt_mask.clear(); // inconsistent: drop rather than misalign
            return;
        }
        let mut nm = Vec::new();
        for (on, m) in keep.iter().zip(self.sculpt_mask.iter()) {
            if *on {
                nm.push(*m);
            }
        }
        self.sculpt_mask = nm;
    }

    /// Repair layer lengths after loading (never fails, never panics).
    pub fn fix_layers(&mut self) {
        self.fix_uvs();
        if !self.sculpt_mask.is_empty() && self.sculpt_mask.len() != self.verts.len() {
            self.sculpt_mask.clear();
        }
        if !self.vcolors.is_empty() && self.vcolors.len() != self.verts.len() {
            self.vcolors.clear();
        }
    }

    /// Apply one brush stamp, optionally mirrored on X (local space).
    pub fn sculpt_dab(&mut self, brush: Brush, dab: &Dab, mirror_x: bool) {
        self.apply_dab(brush, dab);
        if mirror_x {
            let mut m = dab.clone();
            m.center.x = -m.center.x;
            m.normal.x = -m.normal.x;
            m.delta.x = -m.delta.x;
            self.apply_dab(brush, &m);
        }
    }

    /// All combinations of local-axis reflections; stamps on a symmetry plane
    /// are applied once, so the center does not receive twice the strength.
    pub fn sculpt_dab_axes(&mut self, brush: Brush, dab: &Dab, axes: [bool; 3], curve: Falloff) {
        self.apply_dab_axes_inner(brush, dab, axes, curve, None);
    }

    /// Apply one brush stamp with an optional custom [`SculptAlpha`] heightmap
    /// (used by [`Brush::Stamp`]; falls back to a smooth concentric beveled
    /// profile when `alpha` is `None`). Returns `true` if any vertex was affected.
    pub fn sculpt_dab_with_alpha(
        &mut self,
        dab: &Dab,
        brush: Brush,
        curve: Falloff,
        alpha: Option<&SculptAlpha>,
    ) -> bool {
        self.apply_dab_axes_inner(brush, dab, [false; 3], curve, alpha)
    }

    /// Spatial-grid-accelerated sculpt dab with symmetry: queries only
    /// brush-local vertices via `index` in $O(k)$ and incrementally updates
    /// moved vertices. Returns `true` if any vertex was affected.
    pub fn sculpt_dab_indexed(
        &mut self,
        dab: &Dab,
        brush: Brush,
        curve: Falloff,
        sym: [bool; 3],
        index: &mut SculptIndex,
    ) -> bool {
        self.sculpt_dab_indexed_with_alpha(dab, brush, curve, sym, None, index)
    }

    /// Spatial-grid-accelerated sculpt dab with symmetry and an optional custom
    /// [`SculptAlpha`] heightmap. Returns `true` if any vertex was affected.
    pub fn sculpt_dab_indexed_with_alpha(
        &mut self,
        dab: &Dab,
        brush: Brush,
        curve: Falloff,
        sym: [bool; 3],
        alpha: Option<&SculptAlpha>,
        index: &mut SculptIndex,
    ) -> bool {
        if dab.radius <= 0.0 || dab.strength <= 0.0 || self.verts.is_empty() {
            return false;
        }
        if index.positions.len() != self.verts.len() {
            *index = SculptIndex::build(self, index.cell_size);
        }
        if matches!(brush, Brush::Inflate | Brush::Smooth) {
            index.ensure_face_adj(self);
        }
        let dabs = collect_symmetry_dabs(dab, sym);
        let r2 = dab.radius * dab.radius;
        let is_mask = brush == Brush::Mask;
        let has_mask = !is_mask && !self.sculpt_mask.is_empty();
        let mut cand = std::mem::take(&mut index.scratch_cand);
        let mut flat_hits = std::mem::take(&mut index.scratch_hits);
        flat_hits.clear();
        let mut ranges = [(0usize, 0usize); 8];

        // Precompute hit weights from pre-stroke positions so mirrored dabs
        // stay perfectly symmetric without cloning `self.verts`.
        for (m, d) in dabs.as_slice().iter().enumerate() {
            let start = flat_hits.len();
            index.query_sphere(d.center, d.radius, &mut cand);
            for &i in &cand {
                let v = self.verts[i];
                let d2 = v.distance_squared(d.center);
                if d2 >= r2 {
                    continue;
                }
                let unmasked = if has_mask { 1.0 - self.mask_at(i) } else { 1.0 };
                if unmasked <= 0.0 {
                    continue;
                }
                let f = if curve == Falloff::Constant { 1.0 } else { curve.weight(d2.sqrt(), d.radius) };
                let w = f * d.strength * unmasked;
                if w > 0.0 {
                    flat_hits.push((i, w));
                }
            }
            ranges[m] = (start, flat_hits.len());
        }

        let any_hit = !flat_hits.is_empty();
        if any_hit {
            for (m, d) in dabs.as_slice().iter().enumerate() {
                let (start, end) = ranges[m];
                if start < end {
                    self.apply_dab_hits(brush, d, &flat_hits[start..end], alpha, Some(index));
                }
            }
            if !is_mask {
                cand.clear();
                cand.extend(flat_hits.iter().map(|&(i, _)| i));
                index.update_vertices(&self.verts, &cand);
            }
        }
        index.scratch_cand = cand;
        index.scratch_hits = flat_hits;
        any_hit
    }

    fn apply_dab(&mut self, brush: Brush, dab: &Dab) {
        self.apply_dab_axes_inner(brush, dab, [false; 3], Falloff::Smooth, None);
    }

    fn apply_dab_axes_inner(
        &mut self,
        brush: Brush,
        dab: &Dab,
        axes: [bool; 3],
        curve: Falloff,
        alpha: Option<&SculptAlpha>,
    ) -> bool {
        if dab.radius <= 0.0 || dab.strength <= 0.0 || self.verts.is_empty() {
            return false;
        }
        let dabs = collect_symmetry_dabs(dab, axes);
        let dabs_slice = dabs.as_slice();
        let r = dab.radius;
        let r2 = r * r;
        let is_mask = brush == Brush::Mask;
        let has_mask = !is_mask && !self.sculpt_mask.is_empty();

        // Union AABB of all mirrored dabs rejects far vertices in one pass
        // without cloning `self.verts`.
        let r_vec = Vec3::splat(r);
        let mut lo = dabs_slice[0].center - r_vec;
        let mut hi = dabs_slice[0].center + r_vec;
        for d in &dabs_slice[1..] {
            lo = lo.min(d.center - r_vec);
            hi = hi.max(d.center + r_vec);
        }

        let mut per_dab_hits: [Vec<(usize, f32)>; 8] = Default::default();
        let mut total_hits = 0usize;
        for (i, &v) in self.verts.iter().enumerate() {
            if v.x < lo.x || v.x > hi.x || v.y < lo.y || v.y > hi.y || v.z < lo.z || v.z > hi.z {
                continue;
            }
            let unmasked = if has_mask { 1.0 - self.mask_at(i) } else { 1.0 };
            if unmasked <= 0.0 {
                continue;
            }
            for (m, d) in dabs_slice.iter().enumerate() {
                let d2 = v.distance_squared(d.center);
                if d2 >= r2 {
                    continue;
                }
                let f = if curve == Falloff::Constant { 1.0 } else { curve.weight(d2.sqrt(), d.radius) };
                let w = f * d.strength * unmasked;
                if w > 0.0 {
                    per_dab_hits[m].push((i, w));
                    total_hits += 1;
                }
            }
        }

        if total_hits == 0 {
            return false;
        }
        for (d, hits) in dabs_slice.iter().zip(&per_dab_hits) {
            if !hits.is_empty() {
                self.apply_dab_hits(brush, d, hits, alpha, None);
            }
        }
        true
    }

    fn apply_dab_hits(
        &mut self,
        brush: Brush,
        dab: &Dab,
        hits: &[(usize, f32)],
        alpha: Option<&SculptAlpha>,
        index: Option<&SculptIndex>,
    ) {
        if brush == Brush::Mask {
            self.ensure_mask();
            for &(i, w) in hits {
                let m = &mut self.sculpt_mask[i];
                *m = (*m + if dab.invert { -w } else { w }).clamp(0.0, 1.0);
            }
            return;
        }
        let n = dab.normal.normalize_or(Vec3::Z);
        let s = if dab.invert { -1.0 } else { 1.0 };
        match brush {
            Brush::Draw => {
                let step = n * (dab.radius * s);
                for &(i, w) in hits {
                    self.verts[i] += step * w;
                }
            }
            Brush::Inflate => {
                let scale = dab.radius * s;
                if let Some(idx) = index.filter(|ix| ix.vf_offsets.len() == self.verts.len() + 1) {
                    // O(k): read only faces incident to hit vertices via CSR adjacency.
                    let mut vn = Vec::with_capacity(hits.len());
                    for &(vi, _) in hits {
                        let start = idx.vf_offsets[vi] as usize;
                        let end = idx.vf_offsets[vi + 1] as usize;
                        let mut sum = Vec3::ZERO;
                        for &fi in &idx.vf_faces[start..end] {
                            sum += self.face_normal(&self.faces[fi as usize]);
                        }
                        vn.push(sum.normalize_or(Vec3::Z));
                    }
                    for (&(i, w), nrm) in hits.iter().zip(vn) {
                        self.verts[i] += nrm * (scale * w);
                    }
                } else {
                    // Compute vertex normals ONLY for vertices under the brush.
                    let mut hit_slot = vec![u32::MAX; self.verts.len()];
                    for (k, &(vi, _)) in hits.iter().enumerate() {
                        hit_slot[vi] = k as u32;
                    }
                    let mut vn = vec![Vec3::ZERO; hits.len()];
                    for f in &self.faces {
                        if !f.iter().any(|&vi| hit_slot[vi as usize] != u32::MAX) {
                            continue;
                        }
                        let fnrm = self.face_normal(f);
                        for &vi in f {
                            let slot = hit_slot[vi as usize];
                            if slot != u32::MAX {
                                vn[slot as usize] += fnrm;
                            }
                        }
                    }
                    for (&(i, w), nrm) in hits.iter().zip(vn) {
                        self.verts[i] += nrm.normalize_or(Vec3::Z) * (scale * w);
                    }
                }
            }
            Brush::Grab => {
                let delta = dab.delta * s;
                for &(i, w) in hits {
                    self.verts[i] += delta * w;
                }
            }
            Brush::SnakeHook => {
                let delta = dab.delta * s;
                let delta_len = delta.length();
                if delta_len > 1e-8 {
                    let pull_dir = delta / delta_len;
                    let inv_r = 1.0 / dab.radius;
                    let move_ratio = (delta_len * inv_r).min(1.0);
                    for &(i, w) in hits {
                        let rel = self.verts[i] - dab.center;
                        let r_norm = (rel.length() * inv_r).clamp(0.0, 1.0);
                        // Elastic exponential radial falloff keeps the tip responsive
                        // while anchoring the flanks into a tapered horn/tendril.
                        let exp_falloff = (-2.5 * r_norm * r_norm).exp();
                        let pull = delta * (w * exp_falloff);
                        // Subtle radial pinch/taper perpendicular to `dab.delta`.
                        let perp = rel - pull_dir * rel.dot(pull_dir);
                        let taper = (move_ratio * 0.35 * w * (0.25 + 0.75 * exp_falloff)).clamp(0.0, 0.45);
                        self.verts[i] += pull - perp * taper;
                    }
                }
            }
            Brush::Flatten => {
                for &(i, w) in hits {
                    let d = (self.verts[i] - dab.center).dot(n);
                    self.verts[i] -= n * (d * w.clamp(0.0, 1.0) * s);
                }
            }
            Brush::Smooth => {
                if let Some(idx) = index.filter(|ix| ix.vf_offsets.len() == self.verts.len() + 1) {
                    // O(k): inspect only faces incident to hit vertices via CSR adjacency.
                    let mut updated = Vec::with_capacity(hits.len());
                    let mut nb: Vec<u32> = Vec::with_capacity(16);
                    for &(vi, w) in hits {
                        nb.clear();
                        let start = idx.vf_offsets[vi] as usize;
                        let end = idx.vf_offsets[vi + 1] as usize;
                        let vi32 = vi as u32;
                        for &fi in &idx.vf_faces[start..end] {
                            let f = &self.faces[fi as usize];
                            let len = f.len();
                            if len == 0 {
                                continue;
                            }
                            for k in 0..len {
                                let a = f[k];
                                let b = f[if k + 1 < len { k + 1 } else { 0 }];
                                if a == vi32 && !nb.contains(&b) {
                                    nb.push(b);
                                }
                                if b == vi32 && !nb.contains(&a) {
                                    nb.push(a);
                                }
                            }
                        }
                        if nb.is_empty() {
                            updated.push(self.verts[vi]);
                            continue;
                        }
                        let mut sum = Vec3::ZERO;
                        for &j in &nb {
                            sum += self.verts[j as usize];
                        }
                        let avg = sum / nb.len() as f32;
                        let k = w.clamp(0.0, 1.0) * s;
                        updated.push(self.verts[vi].lerp(avg, k));
                    }
                    for (&(i, _), p) in hits.iter().zip(updated) {
                        self.verts[i] = p;
                    }
                } else {
                    // Build neighbours ONLY for vertices under the brush (avoids full-mesh edges() & clone()).
                    let mut hit_slot = vec![u32::MAX; self.verts.len()];
                    for (k, &(vi, _)) in hits.iter().enumerate() {
                        hit_slot[vi] = k as u32;
                    }
                    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); hits.len()];
                    for f in &self.faces {
                        let len = f.len();
                        if len == 0 {
                            continue;
                        }
                        for k in 0..len {
                            let a = f[k];
                            let b = f[if k + 1 < len { k + 1 } else { 0 }];
                            let sa = hit_slot[a as usize];
                            if sa != u32::MAX {
                                let list = &mut nb[sa as usize];
                                if !list.contains(&b) {
                                    list.push(b);
                                }
                            }
                            let sb = hit_slot[b as usize];
                            if sb != u32::MAX {
                                let list = &mut nb[sb as usize];
                                if !list.contains(&a) {
                                    list.push(a);
                                }
                            }
                        }
                    }
                    let mut updated = Vec::with_capacity(hits.len());
                    for (&(i, w), list) in hits.iter().zip(&nb) {
                        if list.is_empty() {
                            updated.push(self.verts[i]);
                            continue;
                        }
                        let mut sum = Vec3::ZERO;
                        for &j in list {
                            sum += self.verts[j as usize];
                        }
                        let avg = sum / list.len() as f32;
                        let k = w.clamp(0.0, 1.0) * s;
                        // Invert sharpens (pushes away from the average).
                        updated.push(self.verts[i].lerp(avg, k));
                    }
                    for (&(i, _), p) in hits.iter().zip(updated) {
                        self.verts[i] = p;
                    }
                }
            }
            Brush::ClayStrips | Brush::Layer | Brush::Scrape | Brush::Stamp => {
                let tangent = n.any_orthonormal_vector();
                let bitangent = n.cross(tangent);
                let inv_r = 1.0 / dab.radius;
                let target = match brush {
                    Brush::Scrape => 0.0,
                    Brush::Layer => dab.radius * 0.1 * s,
                    Brush::ClayStrips => dab.radius * 0.15 * s,
                    _ => dab.radius * 0.2 * s,
                };
                for &(i, w) in hits {
                    let rel = self.verts[i] - dab.center;
                    let height = rel.dot(n);
                    let mask = if brush == Brush::Stamp {
                        let du = rel.dot(tangent) * inv_r;
                        let dv = rel.dot(bitangent) * inv_r;
                        match alpha {
                            Some(img) => img.sample(0.5 + 0.5 * du, 0.5 + 0.5 * dv),
                            None => default_stamp_alpha(du, dv),
                        }
                    } else {
                        1.0
                    };
                    if brush != Brush::Scrape || height * s > 0.0 {
                        self.verts[i] += n * ((target - height) * w.clamp(0.0, 1.0) * mask);
                    }
                }
            }
            Brush::Pinch | Brush::Crease => {
                for &(i, w) in hits {
                    let rel = dab.center - self.verts[i];
                    self.verts[i] += (rel - n * rel.dot(n)) * w * s * 0.5;
                    if brush == Brush::Crease {
                        self.verts[i] -= n * dab.radius * w * s * 0.2;
                    }
                }
            }
            Brush::Mask => unreachable!(),
        }
    }
}

struct SymDabs {
    buf: [Dab; 8],
    len: usize,
}

impl SymDabs {
    #[inline]
    fn as_slice(&self) -> &[Dab] {
        &self.buf[..self.len]
    }
}

fn collect_symmetry_dabs(dab: &Dab, axes: [bool; 3]) -> SymDabs {
    let mut buf = std::array::from_fn(|_| dab.clone());
    if !axes[0] && !axes[1] && !axes[2] {
        return SymDabs { buf, len: 1 };
    }
    let mut len = 0usize;
    for bits in 0..8 {
        if (0..3).any(|a| bits & (1 << a) != 0 && !axes[a]) {
            continue;
        }
        let sign = Vec3::new(
            if bits & 1 == 0 { 1.0 } else { -1.0 },
            if bits & 2 == 0 { 1.0 } else { -1.0 },
            if bits & 4 == 0 { 1.0 } else { -1.0 },
        );
        let center = dab.center * sign;
        if buf[..len].iter().any(|prev| prev.center.distance_squared(center) < 1e-12) {
            continue;
        }
        let d = &mut buf[len];
        d.center = center;
        d.normal = dab.normal * sign;
        d.delta = dab.delta * sign;
        len += 1;
    }
    SymDabs { buf, len }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    fn dab(center: Vec3) -> Dab {
        Dab { center, normal: Vec3::Z, radius: 2.0, strength: 0.5, delta: Vec3::ZERO, invert: false }
    }

    #[test]
    fn mask_smooth_softens_border_and_keeps_range() {
        let mut m = primitives::grid(4, 2.0);
        m.ensure_mask();
        m.sculpt_mask[0] = 1.0;
        let total: f32 = m.sculpt_mask.iter().sum();
        m.mask_smooth(1);
        assert!(m.sculpt_mask[0] < 1.0 && m.sculpt_mask[0] > 0.0);
        assert!(m.sculpt_mask.iter().filter(|&&v| v > 0.0).count() > 1, "spreads to neighbours");
        assert!(m.sculpt_mask.iter().all(|&v| (0.0..=1.0).contains(&v)));
        assert!(total > 0.0);
        let mut empty = primitives::grid(4, 2.0);
        empty.mask_smooth(2); // no mask yet: stays all zero, never panics
        assert!(!empty.mask_any());
    }

    #[test]
    fn draw_pushes_along_normal() {
        let mut m = primitives::grid(4, 2.0);
        m.sculpt_dab(Brush::Draw, &dab(Vec3::ZERO), false);
        assert!(m.verts.iter().all(|v| v.z >= -1e-6));
        assert!(m.verts.iter().any(|v| v.z > 0.05), "center must rise");
        let mut c = primitives::grid(4, 2.0);
        let mut carve = dab(Vec3::ZERO);
        carve.invert = true;
        c.sculpt_dab(Brush::Draw, &carve, false);
        assert!(c.verts.iter().any(|v| v.z < -0.05), "inverted draw must carve");
    }

    #[test]
    fn smooth_relaxes_a_spike() {
        let mut m = primitives::grid(4, 2.0);
        m.verts[12] = Vec3::new(0.0, 0.0, 2.0);
        m.sculpt_dab(Brush::Smooth, &dab(Vec3::new(0.0, 0.0, 2.0)), false);
        assert!(m.verts[12].z < 2.0 && m.verts[12].z > 0.5, "spike must shrink, got {}", m.verts[12].z);
    }

    #[test]
    fn grab_follows_delta() {
        let mut m = primitives::grid(4, 2.0);
        let mut d = dab(Vec3::ZERO);
        d.delta = Vec3::new(1.0, 0.0, 0.0);
        m.sculpt_dab(Brush::Grab, &d, false);
        assert!(m.verts.iter().any(|v| v.x > 0.2));
        assert!(m.verts.iter().all(|v| v.z.abs() < 1e-6));
    }

    #[test]
    fn inflate_and_flatten() {
        let mut m = primitives::grid(4, 2.0);
        m.sculpt_dab(Brush::Inflate, &dab(Vec3::ZERO), false);
        assert!(m.verts.iter().any(|v| v.z > 0.05));
        let mut f = primitives::grid(4, 2.0);
        f.verts[12] = Vec3::new(0.0, 0.0, 1.0);
        let mut d = dab(Vec3::ZERO);
        d.strength = 1.0;
        d.radius = 3.0;
        f.sculpt_dab(Brush::Flatten, &d, false);
        assert!(f.verts[12].z < 0.5, "flatten must pull toward the plane, got {}", f.verts[12].z);
    }

    #[test]
    fn mask_blocks_and_paints() {
        let mut m = primitives::grid(4, 2.0);
        let mut paint = dab(Vec3::ZERO);
        paint.strength = 1.0;
        m.sculpt_dab(Brush::Mask, &paint, false);
        assert!(m.mask_any());
        let painted: Vec<Vec3> = m.verts.clone();
        m.sculpt_dab(Brush::Draw, &dab(Vec3::ZERO), false);
        // Fully masked center verts must not move.
        for (i, (a, b)) in painted.iter().zip(&m.verts).enumerate() {
            if m.mask_at(i) > 0.99 {
                assert_eq!(a, b);
            }
        }
        assert!(m.verts.iter().zip(&painted).any(|(a, b)| a != b), "unmasked rim must move");
        m.mask_invert();
        assert!(m.mask_at(0) > 0.5, "corner was unmasked, must be masked now");
        m.mask_clear();
        assert!(!m.mask_any());
    }

    #[test]
    fn mirror_x_duplicates_the_stroke() {
        let mut m = primitives::grid(8, 4.0);
        let mut d = dab(Vec3::new(1.0, 0.0, 0.0));
        d.radius = 0.6;
        m.sculpt_dab(Brush::Draw, &d, true);
        let left = m.verts.iter().filter(|v| v.x < -0.5 && v.z > 0.01).count();
        let right = m.verts.iter().filter(|v| v.x > 0.5 && v.z > 0.01).count();
        assert!(left > 0 && right > 0, "both sides must rise ({left} / {right})");
    }
}

/// Brush curve presets, evaluated in normalized radius coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Falloff { #[default] Smooth, Linear, Sharp, Constant }
impl Falloff {
    pub fn weight(self, d: f32, r: f32) -> f32 {
        if r <= 0.0 || d >= r { return 0.0; }
        let t = 1.0-d/r;
        match self { Self::Smooth => falloff(d,r), Self::Linear => t, Self::Sharp => t*t, Self::Constant => 1.0 }
    }
}

impl Mesh {
    /// Conforming local refinement: split long edges under the brush, then
    /// insert the same midpoint in every incident face (no cracks/T-junctions).
    pub fn sculpt_refine(&mut self, centers: &[Vec3], radius: f32, detail: f32) {
        if self.verts.len() > 100_000 || detail <= 0.0 || radius <= 0.0 || centers.is_empty() {
            return;
        }
        let detail2 = detail * detail;
        let r2 = radius * radius;
        let mut splits: FastHashMap<(u32, u32), u32> = fast_map_with_capacity(64);
        self.ensure_mask();
        let verts = &mut self.verts;
        let mask = &mut self.sculpt_mask;
        for f in &self.faces {
            let len = f.len();
            if len == 0 {
                continue;
            }
            for k in 0..len {
                let a = f[k];
                let b = f[if k + 1 < len { k + 1 } else { 0 }];
                let p = verts[a as usize];
                let q = verts[b as usize];
                if p.distance_squared(q) <= detail2 {
                    continue;
                }
                let mid = (p + q) * 0.5;
                if !centers.iter().any(|c| mid.distance_squared(*c) < r2) {
                    continue;
                }
                let key = ekey(a, b);
                splits.entry(key).or_insert_with(|| {
                    let i = verts.len() as u32;
                    verts.push(mid);
                    let ma = mask.get(a as usize).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                    let mb = mask.get(b as usize).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                    mask.push((ma + mb) * 0.5);
                    i
                });
            }
        }
        if splits.is_empty() {
            return;
        }
        let old_faces = std::mem::take(&mut self.faces);
        let mut faces = Vec::with_capacity(old_faces.len() + splits.len() * 4);
        let mut ring = Vec::with_capacity(16);
        for face in old_faces {
            let len = face.len();
            let mut changed = false;
            for k in 0..len {
                let a = face[k];
                let b = face[if k + 1 < len { k + 1 } else { 0 }];
                if splits.contains_key(&ekey(a, b)) {
                    changed = true;
                    break;
                }
            }
            if !changed {
                faces.push(face);
                continue;
            }
            ring.clear();
            for k in 0..len {
                let a = face[k];
                let b = face[if k + 1 < len { k + 1 } else { 0 }];
                ring.push(a);
                if let Some(&mid) = splits.get(&ekey(a, b)) {
                    ring.push(mid);
                }
            }
            let rn = ring.len();
            let mut c_sum = Vec3::ZERO;
            let mut m_sum = 0.0f32;
            for &i in &ring {
                c_sum += self.verts[i as usize];
                m_sum += self.mask_at(i as usize);
            }
            let inv = 1.0 / rn as f32;
            let id = self.verts.len() as u32;
            self.verts.push(c_sum * inv);
            self.sculpt_mask.push(m_sum * inv);
            for k in 0..rn {
                let next = if k + 1 < rn { k + 1 } else { 0 };
                faces.push(vec![ring[k], ring[next], id]);
            }
        }
        self.faces = faces;
        self.uvs.clear();
    }
}

#[cfg(test)]
mod advanced_tests {
    use super::*;
    use crate::primitives;
    fn stamp(center: Vec3) -> Dab {
        Dab { center, normal: Vec3::Z, radius: 0.8, strength: 0.5, delta: Vec3::X*0.3, invert: false }
    }
    #[test]
    fn symmetry_all_axes_and_center_not_doubled() {
        let mut mesh = primitives::grid(16,4.0);
        mesh.sculpt_dab_axes(Brush::Draw,&stamp(Vec3::new(0.5,0.5,0.0)),[true,true,false],Falloff::Smooth);
        for v in &mesh.verts {
            let other = mesh.verts.iter().find(|p| (p.x+v.x).abs()<1e-5 && (p.y+v.y).abs()<1e-5).unwrap();
            assert!((other.z-v.z).abs()<1e-5);
        }
        let mut a = primitives::grid(8,2.0); let mut b = a.clone();
        a.sculpt_dab_axes(Brush::Draw,&stamp(Vec3::ZERO),[true,true,true],Falloff::Smooth);
        b.sculpt_dab_axes(Brush::Draw,&stamp(Vec3::ZERO),[false;3],Falloff::Smooth);
        assert_eq!(a,b);
    }
    #[test]
    fn brushes_respect_mask_and_falloff() {
        for brush in Brush::ALL {
            let mut mesh = primitives::grid(8,2.0);
            let before = mesh.verts.clone();
            mesh.sculpt_mask = vec![1.0;mesh.verts.len()];
            mesh.sculpt_dab_axes(brush,&stamp(Vec3::ZERO),[false;3],Falloff::Sharp);
            assert_eq!(before,mesh.verts,"{brush:?}");
        }
        for curve in [Falloff::Smooth,Falloff::Sharp,Falloff::Linear,Falloff::Constant] {
            assert_eq!(curve.weight(0.0,1.0),1.0); assert_eq!(curve.weight(1.0,1.0),0.0);
        }
    }
    #[test]
    fn refinement_is_local_conforming_and_preserves_mask() {
        let mut mesh = primitives::grid(8,4.0);
        mesh.sculpt_mask = vec![0.7;mesh.verts.len()];
        let original = mesh.clone();
        mesh.sculpt_refine(&[Vec3::ZERO],0.7,0.2);
        assert!(mesh.verts.len()>original.verts.len());
        assert!(mesh.faces.iter().any(|f| original.faces.contains(f)));
        assert!(mesh.sculpt_mask.iter().all(|m| (*m-0.7).abs()<1e-5));
        // Every midpoint on an original edge must occur in both incident faces.
        let edges = mesh.edges();
        for [a,b] in edges {
            let mid = (mesh.verts[a as usize]+mesh.verts[b as usize])*0.5;
            assert!(!mesh.verts.iter().any(|p| p.distance(mid)<1e-5));
        }
    }
    #[test]
    fn smooth_and_inflate_only_touch_brush_region() {
        let mut sphere = primitives::uv_sphere(24, 16, 1.0);
        let before = sphere.verts.clone();
        let d = Dab {
            center: Vec3::new(0.0, 0.0, 1.0),
            normal: Vec3::Z,
            radius: 0.45,
            strength: 0.6,
            delta: Vec3::ZERO,
            invert: false,
        };
        sphere.sculpt_dab(Brush::Inflate, &d, false);
        for (a, b) in sphere.verts.iter().zip(&before) {
            if b.distance(d.center) >= d.radius {
                assert_eq!(a, b, "vertex outside radius moved on Inflate");
            }
        }
        assert!(sphere.verts[0].z > before[0].z + 0.05);

        let before2 = sphere.verts.clone();
        sphere.sculpt_dab(Brush::Smooth, &d, false);
        for (a, b) in sphere.verts.iter().zip(&before2) {
            if b.distance(d.center) >= d.radius {
                assert_eq!(a, b, "vertex outside radius moved on Smooth");
            }
        }
        assert!(sphere.verts[0].z < before2[0].z);
    }

    #[test]
    fn sculpt_dab_indexed_matches_sculpt_dab_axes_across_all_brushes_and_symmetry() {
        let base_mesh = primitives::grid(16, 4.0);
        for brush in Brush::ALL {
            for sym in [[false, false, false], [true, false, false], [true, true, false]] {
                let mut a = base_mesh.clone();
                // Pre-sculpt a mild bump so Flatten/Smooth/Scrape all do real work.
                let seed = Dab {
                    center: Vec3::new(0.3, 0.2, 0.0),
                    normal: Vec3::Z,
                    radius: 1.0,
                    strength: 0.4,
                    delta: Vec3::ZERO,
                    invert: false,
                };
                a.sculpt_dab_axes(Brush::Draw, &seed, [false; 3], Falloff::Smooth);
                let mut b = a.clone();

                let mut index = SculptIndex::build(&b, 0.25);
                // Multi-dab stroke that pushes vertices across grid cell boundaries.
                for step in 0..4 {
                    let c = Vec3::new(0.25 + step as f32 * 0.18, 0.15 + step as f32 * 0.12, 0.0);
                    let d = Dab {
                        center: c,
                        normal: Vec3::Z,
                        radius: 0.75,
                        strength: 0.55,
                        delta: Vec3::new(0.15, -0.08, 0.35),
                        invert: false,
                    };
                    a.sculpt_dab_axes(brush, &d, sym, Falloff::Smooth);
                    let hit = b.sculpt_dab_indexed(&d, brush, Falloff::Smooth, sym, &mut index);
                    assert!(hit, "expected hit for {brush:?} sym={sym:?} step={step}");
                }
                assert_eq!(a.verts.len(), b.verts.len());
                for (i, (va, vb)) in a.verts.iter().zip(&b.verts).enumerate() {
                    assert!(
                        va.distance(*vb) < 1e-5,
                        "mismatch for {brush:?} sym={sym:?} vert {i}: axes={va:?} indexed={vb:?}"
                    );
                }
                assert_eq!(a.sculpt_mask.len(), b.sculpt_mask.len());
                for (i, (ma, mb)) in a.sculpt_mask.iter().zip(&b.sculpt_mask).enumerate() {
                    assert!((ma - mb).abs() < 1e-5, "mask mismatch vert {i}: {ma} vs {mb}");
                }
            }
        }

        // Far-away dab returns false without touching vertices.
        let mut m = primitives::grid(8, 2.0);
        let mut idx = SculptIndex::build(&m, 0.5);
        let far = Dab {
            center: Vec3::new(100.0, 0.0, 0.0),
            normal: Vec3::Z,
            radius: 0.5,
            strength: 1.0,
            delta: Vec3::Z,
            invert: false,
        };
        assert!(!m.sculpt_dab_indexed(&far, Brush::Draw, Falloff::Smooth, [false; 3], &mut idx));
    }

    #[test]
    fn snake_hook_pulls_tapered_tendril_distinct_from_grab() {
        let base = primitives::grid(20, 4.0);
        let mut grab_mesh = base.clone();
        let mut hook_mesh = base.clone();
        let d = Dab {
            center: Vec3::ZERO,
            normal: Vec3::Z,
            radius: 1.5,
            strength: 0.8,
            delta: Vec3::new(0.0, 0.0, 0.9),
            invert: false,
        };
        grab_mesh.sculpt_dab(Brush::Grab, &d, false);
        hook_mesh.sculpt_dab(Brush::SnakeHook, &d, false);

        // Center vertex (0,0,0) exists on an even grid (index 210 = 10*21 + 10).
        let center_idx = base
            .verts
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a.length_squared().total_cmp(&b.length_squared()))
            .unwrap()
            .0;
        assert!(base.verts[center_idx].length() < 1e-5);

        // Tip tracks delta strongly just like Grab.
        assert!((hook_mesh.verts[center_idx].z - grab_mesh.verts[center_idx].z).abs() < 1e-5);
        assert!(hook_mesh.verts[center_idx].z > 0.6);

        // Mid-radius flank vertex: SnakeHook has sharper exponential Z falloff AND
        // pinches radially inward toward the pull axis, whereas Grab does neither.
        let flank_idx = base
            .verts
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                a.distance_squared(Vec3::new(0.8, 0.0, 0.0))
                    .total_cmp(&b.distance_squared(Vec3::new(0.8, 0.0, 0.0)))
            })
            .unwrap()
            .0;
        let orig_r = base.verts[flank_idx].truncate().length();
        let grab_r = grab_mesh.verts[flank_idx].truncate().length();
        let hook_r = hook_mesh.verts[flank_idx].truncate().length();
        assert!((grab_r - orig_r).abs() < 1e-5, "Grab must not move laterally");
        assert!(
            hook_r < orig_r - 0.02,
            "SnakeHook must taper flank inward (orig={orig_r}, hook={hook_r})"
        );
        assert!(
            hook_mesh.verts[flank_idx].z < grab_mesh.verts[flank_idx].z - 0.05,
            "SnakeHook must have sharper exponential radial falloff than Grab (hook.z={}, grab.z={})",
            hook_mesh.verts[flank_idx].z,
            grab_mesh.verts[flank_idx].z
        );
    }

    #[test]
    fn sculpt_alpha_bilinear_sampling_and_custom_stamp() {
        // 2x2 horizontal gradient: left=0, right=255.
        let grad = SculptAlpha { width: 2, height: 2, data: vec![0, 255, 0, 255] };
        assert!((grad.sample(0.0, 0.5) - 0.0).abs() < 1e-6);
        assert!((grad.sample(1.0, 0.5) - 1.0).abs() < 1e-6);
        assert!((grad.sample(0.5, 0.5) - 0.5).abs() < 1e-6);
        assert!((grad.sample(0.25, 0.25) - 0.25).abs() < 1e-6);

        // Edge cases: 1x1 and malformed/empty data.
        let one = SculptAlpha { width: 1, height: 1, data: vec![128] };
        assert!((one.sample(0.5, 0.5) - 128.0 / 255.0).abs() < 1e-6);
        let empty = SculptAlpha { width: 0, height: 0, data: Vec::new() };
        assert_eq!(empty.sample(0.5, 0.5), 0.0);
        let short = SculptAlpha { width: 4, height: 4, data: vec![255; 3] };
        assert_eq!(short.sample(0.5, 0.5), 0.0);

        // Custom split alpha: u < 0.5 is black (0), u >= 0.5 is white (255).
        let w = 16u32;
        let h = 16u32;
        let mut data = vec![0u8; (w * h) as usize];
        for y in 0..h {
            for x in (w / 2)..w {
                data[(y * w + x) as usize] = 255;
            }
        }
        let split_alpha = SculptAlpha { width: w, height: h, data };

        let mut m = primitives::grid(20, 4.0);
        let d = Dab {
            center: Vec3::ZERO,
            normal: Vec3::Z,
            radius: 1.6,
            strength: 1.0,
            delta: Vec3::ZERO,
            invert: false,
        };
        let tangent = Vec3::Z.any_orthonormal_vector();
        assert!(m.sculpt_dab_with_alpha(&d, Brush::Stamp, Falloff::Constant, Some(&split_alpha)));

        let mut white_raised = 0usize;
        let mut black_checked = 0usize;
        for v in &m.verts {
            let r = v.truncate().length();
            if r >= d.radius - 0.05 {
                continue;
            }
            let du = v.dot(tangent) / d.radius;
            if du > 0.25 {
                assert!(v.z > 0.2, "white side must rise, got z={} at {v:?}", v.z);
                white_raised += 1;
            } else if du < -0.25 {
                assert!(v.z.abs() < 1e-5, "black side must stay flat, got z={} at {v:?}", v.z);
                black_checked += 1;
            }
        }
        assert!(white_raised > 5 && black_checked > 5);

        // Default Stamp fallback (alpha = None) must be radially symmetric & smooth.
        let mut def = primitives::grid(20, 4.0);
        assert!(def.sculpt_dab_with_alpha(&d, Brush::Stamp, Falloff::Smooth, None));
        let mut sym_pairs = 0usize;
        for v in &def.verts {
            if v.truncate().length() < d.radius * 0.9 {
                // 90-degree rotated point in XY has identical radius -> identical height.
                if let Some(rot) = def
                    .verts
                    .iter()
                    .find(|p| (p.x + v.y).abs() < 1e-4 && (p.y - v.x).abs() < 1e-4)
                {
                    assert!(
                        (v.z - rot.z).abs() < 1e-5,
                        "default stamp must be radially symmetric: {v:?} vs {rot:?}"
                    );
                    sym_pairs += 1;
                }
            }
        }
        assert!(sym_pairs > 20);
    }

    #[test]
    fn sculpt_index_benchmark_and_update_across_cells() {
        // Dense grid: 81x81 = 6,561 vertices.
        let base = primitives::grid(80, 10.0);
        let mut m_scan = base.clone();
        let mut m_idx = base;
        let mut index = SculptIndex::build(&m_idx, 0.45);

        let dabs: Vec<Dab> = (0..80)
            .map(|i| {
                let t = i as f32 / 80.0;
                Dab {
                    center: Vec3::new(-3.0 + t * 6.0, (t * 6.0).sin() * 2.0, 0.0),
                    normal: Vec3::Z,
                    radius: 0.45,
                    strength: 0.35,
                    delta: Vec3::ZERO,
                    invert: false,
                }
            })
            .collect();

        let t_scan = std::time::Instant::now();
        for d in &dabs {
            m_scan.sculpt_dab_axes(Brush::Draw, d, [true, false, false], Falloff::Smooth);
        }
        let scan_elapsed = t_scan.elapsed();

        let t_idx = std::time::Instant::now();
        for d in &dabs {
            m_idx.sculpt_dab_indexed(d, Brush::Draw, Falloff::Smooth, [true, false, false], &mut index);
        }
        let idx_elapsed = t_idx.elapsed();

        for (va, vb) in m_scan.verts.iter().zip(&m_idx.verts) {
            assert!(va.distance(*vb) < 1e-5);
        }
        let speedup = scan_elapsed.as_secs_f64() / idx_elapsed.as_secs_f64().max(1e-9);
        eprintln!(
            "[bench SculptIndex ({} verts, {} symmetric dabs)] scan={:?}, indexed={:?}, speedup={:.1}x",
            m_idx.verts.len(),
            dabs.len(),
            scan_elapsed,
            idx_elapsed,
            speedup
        );
        // Shared CI runners time too noisily for a speed ratio (0.67x-1.1x
        // seen there for the same code): the results above are checked
        // everywhere, the speed only on a developer machine.
        let on_ci = std::env::var_os("CI").is_some();
        assert!(
            on_ci || speedup > 1.5,
            "expected SculptIndex to beat full-mesh scan (got {:.2}x: scan={:?}, indexed={:?})",
            speedup,
            scan_elapsed,
            idx_elapsed
        );
    }
}
