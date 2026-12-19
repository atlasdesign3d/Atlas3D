//! Undo / redo. Every step is a whole-scene snapshot whose meshes are shared
//! (`Arc`), so a snapshot only copies what changed.
//!
//! Sculpt, vertex paint, mask and weight strokes change a few numbers of one
//! big mesh, but copy-on-write still duplicates the whole mesh (faces, UVs,
//! groups...). A step recorded with [`History::push_change`] keeps only the
//! old values that differ from the state right after it (a [`MeshPatch`]),
//! like a reverse diff. Undo rebuilds the exact old mesh (bit for bit) from
//! the current mesh, which must be that "after" state: a fingerprint of it
//! is checked first, and on a mismatch the step is refused rather than
//! guessed. Any other change keeps the full snapshot, as before.

use crate::mesh::{Mesh, MeshRef};
use crate::mesh_ops::VertexGroup;
use crate::scene::{ObjId, ObjKind, Scene};
use glam::Vec3;
use std::collections::{HashMap, HashSet, VecDeque};

/// Old values of one per-vertex array: only the changed entries, or the
/// whole array when most of it changed or its length changed.
#[derive(Clone, Debug)]
enum Values<T> {
    Same,
    Sparse(Vec<(u32, T)>),
    Whole(Vec<T>),
}

impl<T: Copy + Bits> Values<T> {
    /// Old values (`old`) relative to the newer array `new`.
    fn diff(old: &[T], new: &[T]) -> Self {
        if old.len() != new.len() {
            return Self::Whole(old.to_vec());
        }
        let changed: Vec<(u32, T)> =
            old.iter().zip(new).enumerate().filter(|(_, (a, b))| !a.same_bits(b)).map(|(i, (a, _))| (i as u32, *a)).collect();
        if changed.is_empty() {
            Self::Same
        } else if changed.len() * 4 > old.len() * 3 {
            Self::Whole(old.to_vec())
        } else {
            Self::Sparse(changed)
        }
    }

    fn apply(&self, dst: &mut Vec<T>) {
        match self {
            Self::Same => {}
            Self::Sparse(v) => {
                for (i, x) in v {
                    dst[*i as usize] = *x;
                }
            }
            Self::Whole(v) => *dst = v.clone(),
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Same => 0,
            Self::Sparse(v) => v.len() * std::mem::size_of::<(u32, T)>(),
            Self::Whole(v) => v.len() * std::mem::size_of::<T>(),
        }
    }
}

/// Exact comparison (bit pattern) so NaN and -0.0 round-trip unchanged.
trait Bits {
    fn same_bits(&self, o: &Self) -> bool;
}
impl Bits for f32 {
    fn same_bits(&self, o: &Self) -> bool {
        self.to_bits() == o.to_bits()
    }
}
impl Bits for Vec3 {
    fn same_bits(&self, o: &Self) -> bool {
        self.x.same_bits(&o.x) && self.y.same_bits(&o.y) && self.z.same_bits(&o.z)
    }
}
impl Bits for [f32; 4] {
    fn same_bits(&self, o: &Self) -> bool {
        self.iter().zip(o).all(|(a, b)| a.same_bits(b))
    }
}

/// How to rebuild an old mesh from the (shared) newer mesh.
#[derive(Clone, Debug)]
struct MeshPatch {
    /// Objects that used the old mesh (several for linked duplicates):
    /// they share the rebuilt mesh again.
    objs: Vec<ObjId>,
    /// Fingerprint of the newer mesh the old values apply to.
    base: u64,
    verts: Values<Vec3>,
    vcolors: Values<[f32; 4]>,
    mask: Values<f32>,
    groups: Option<Vec<VertexGroup>>,
}

impl MeshPatch {
    /// `None` when the meshes differ in anything but positions, colors,
    /// mask or vertex groups (topology, UVs, seams...): keep the full copy.
    fn new(objs: Vec<ObjId>, o: &Mesh, new: &Mesh) -> Option<Self> {
        if o.verts.len() != new.verts.len()
            || o.smooth != new.smooth
            || o.faces != new.faces
            || o.uvs != new.uvs
            || o.seams != new.seams
            || o.sharp_edges != new.sharp_edges
            || o.face_materials != new.face_materials
        {
            return None;
        }
        Some(Self {
            objs,
            base: fingerprint(new),
            verts: Values::diff(&o.verts, &new.verts),
            vcolors: Values::diff(&o.vcolors, &new.vcolors),
            mask: Values::diff(&o.sculpt_mask, &new.sculpt_mask),
            groups: (o.vertex_groups != new.vertex_groups).then(|| o.vertex_groups.clone()),
        })
    }

    fn rebuild(&self, newer: &Mesh) -> Mesh {
        let mut m = newer.clone();
        self.verts.apply(&mut m.verts);
        self.vcolors.apply(&mut m.vcolors);
        self.mask.apply(&mut m.sculpt_mask);
        if let Some(g) = &self.groups {
            m.vertex_groups = g.clone();
        }
        m
    }

    fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.objs.len() * 8
            + self.verts.bytes()
            + self.vcolors.bytes()
            + self.mask.bytes()
            + self.groups.as_ref().map_or(0, |g| g.iter().map(group_bytes).sum())
    }
}

/// Content hash of the whole mesh (exact bits), checked before a patch is
/// applied so it can never land on a different mesh.
fn fingerprint(m: &Mesh) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (m.verts.len(), m.vcolors.len(), m.sculpt_mask.len(), m.vertex_groups.len(), m.smooth).hash(&mut h);
    (&m.faces, &m.seams, &m.sharp_edges, &m.face_materials).hash(&mut h);
    for f in &m.uvs {
        f.len().hash(&mut h);
        for uv in f {
            uv.to_array().map(f32::to_bits).hash(&mut h);
        }
    }
    for v in &m.verts {
        v.to_array().map(f32::to_bits).hash(&mut h);
    }
    for c in &m.vcolors {
        c.map(f32::to_bits).hash(&mut h);
    }
    for x in &m.sculpt_mask {
        x.to_bits().hash(&mut h);
    }
    for g in &m.vertex_groups {
        g.name.hash(&mut h);
        for (i, w) in &g.weights {
            (i, w.to_bits()).hash(&mut h);
        }
    }
    h.finish()
}

fn group_bytes(g: &VertexGroup) -> usize {
    g.name.len() + g.weights.len() * 2 * std::mem::size_of::<(u32, f32)>()
}

/// Approximate heap size of a mesh (what a full copy costs).
pub fn mesh_bytes(m: &Mesh) -> usize {
    use std::mem::size_of;
    m.verts.len() * size_of::<Vec3>()
        + m.faces.iter().map(|f| size_of::<Vec<u32>>() + f.len() * 4).sum::<usize>()
        + m.uvs.iter().map(|f| size_of::<Vec<glam::Vec2>>() + f.len() * 8).sum::<usize>()
        + m.sculpt_mask.len() * 4
        + (m.seams.len() + m.sharp_edges.len()) * 2 * size_of::<(u32, u32)>()
        + m.vertex_groups.iter().map(group_bytes).sum::<usize>()
        + m.vcolors.len() * 16
        + m.face_materials.len() * 2
}

/// One history step: a snapshot plus the patches that turn its shared
/// meshes back into the meshes it really had.
struct Step {
    scene: Scene,
    patches: Vec<MeshPatch>,
    label: String,
}

impl Step {
    fn full(scene: Scene, label: String) -> Self {
        Self { scene, patches: Vec::new(), label }
    }

    /// `scene` with every lightly edited mesh replaced by `neighbor`'s mesh
    /// plus a patch. `neighbor` is the state next to it in time.
    fn compact(mut scene: Scene, neighbor: &Scene, label: String) -> Self {
        // Objects per old mesh (linked duplicates share one).
        let mut users: HashMap<usize, Vec<ObjId>> = HashMap::new();
        for o in &scene.objects {
            if let Some(m) = o.mesh_ref() {
                users.entry(m.ptr()).or_default().push(o.id);
            }
        }
        let mut patches = Vec::new();
        let mut patched = HashSet::new();
        for objs in users.into_values() {
            let old = scene.get(objs[0]).and_then(|o| o.mesh_ref()).expect("listed above");
            // Every user must have moved to the same newer mesh, otherwise
            // sharing would change on undo: keep the full copy.
            let newer: Vec<&MeshRef> = objs.iter().filter_map(|id| neighbor.get(*id).and_then(|o| o.mesh_ref())).collect();
            let Some(first) = newer.first() else { continue };
            if newer.len() != objs.len() || first.ptr() == old.ptr() || newer.iter().any(|n| n.ptr() != first.ptr()) {
                continue;
            }
            if let Some(p) = MeshPatch::new(objs.clone(), old.get(), first.get()) {
                patched.extend(objs);
                patches.push(p);
            }
        }
        // The old meshes are no longer kept: the patch rebuilds them.
        if !patches.is_empty() {
            let empty = MeshRef::default();
            for o in &mut scene.objects {
                if let (true, ObjKind::Mesh(m)) = (patched.contains(&o.id), &mut o.kind) {
                    *m = empty.clone();
                }
            }
        }
        Self { scene, patches, label }
    }

    /// The exact scene this step stands for. `current` must be the state
    /// right after it; `None` (nothing changed) if its meshes do not match.
    fn rebuild(&self, current: &Scene) -> Option<Scene> {
        let mut out = self.scene.clone();
        for p in &self.patches {
            let newer = current.get(p.objs[0]).and_then(|o| o.mesh_ref())?;
            if fingerprint(newer.get()) != p.base {
                return None;
            }
            let rebuilt = MeshRef::new(p.rebuild(newer.get()));
            for id in &p.objs {
                if let Some(ObjKind::Mesh(m)) = out.get_mut(*id).map(|o| &mut o.kind) {
                    *m = rebuilt.clone();
                }
            }
        }
        Some(out)
    }

    fn patch_bytes(&self) -> usize {
        self.patches.iter().map(MeshPatch::bytes).sum()
    }
}

pub struct History {
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self { undo: VecDeque::new(), redo: Vec::new(), limit: 64 }
    }
}

impl History {
    pub fn with_limit(limit: usize) -> Self {
        Self { limit: limit.max(1), ..Default::default() }
    }

    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit.max(1);
        while self.undo.len() > self.limit {
            self.undo.pop_front();
        }
    }

    fn push_step(&mut self, step: Step) {
        self.undo.push_back(step);
        if self.undo.len() > self.limit {
            self.undo.pop_front();
        }
        self.redo.clear();
    }

    /// Record the state *before* a change (full snapshot).
    pub fn push(&mut self, before: Scene, label: impl Into<String>) {
        self.push_step(Step::full(before, label.into()));
    }

    /// Record the state *before* a change that produced `after`. Meshes
    /// that only changed positions, colors, mask or weights are kept as the
    /// old values that differ instead of a full copy.
    pub fn push_change(&mut self, before: Scene, after: &Scene, label: impl Into<String>) {
        self.push_step(Step::compact(before, after, label.into()));
    }

    /// Go back one step. `current` must be the state the last step led to
    /// (commit pending edits first); otherwise nothing happens.
    pub fn undo(&mut self, current: &Scene) -> Option<(Scene, String)> {
        let s = self.undo.back()?.rebuild(current)?;
        let l = self.undo.pop_back()?.label;
        self.redo.push(Step::compact(current.clone(), &s, l.clone()));
        Some((s, l))
    }

    pub fn redo(&mut self, current: &Scene) -> Option<(Scene, String)> {
        let s = self.redo.last()?.rebuild(current)?;
        let l = self.redo.pop()?.label;
        self.undo.push_back(Step::compact(current.clone(), &s, l.clone()));
        Some((s, l))
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn labels(&self) -> impl Iterator<Item = &str> {
        self.undo.iter().map(|s| s.label.as_str())
    }
    /// Steps that were undone and can be redone, the next one first.
    pub fn redo_labels(&self) -> impl Iterator<Item = &str> {
        self.redo.iter().rev().map(|s| s.label.as_str())
    }
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Approximate memory the history keeps alive beyond the `live` scene:
    /// every mesh only the history references (counted once) plus the
    /// stored old values. Other scene data is small and not counted.
    pub fn mesh_memory(&self, live: &Scene) -> usize {
        let live_ptrs: HashSet<usize> = live.objects.iter().filter_map(|o| o.mesh_ref()).map(MeshRef::ptr).collect();
        let mut seen = HashSet::new();
        let mut bytes = 0;
        for st in self.undo.iter().chain(&self.redo) {
            bytes += st.patch_bytes();
            for m in st.scene.objects.iter().filter_map(|o| o.mesh_ref()) {
                if !live_ptrs.contains(&m.ptr()) && seen.insert(m.ptr()) {
                    bytes += mesh_bytes(m.get());
                }
            }
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Object;

    #[test]
    fn undo_redo() {
        let mut h = History::default();
        let a = Scene::startup();
        let mut b = a.clone();
        b.frame_end = 50;
        h.push(a.clone(), "edit");
        let (back, _) = h.undo(&b).unwrap();
        assert_eq!(back, a);
        let (fwd, _) = h.redo(&back).unwrap();
        assert_eq!(fwd, b);
    }

    #[test]
    fn labels_list_both_sides() {
        let mut h = History::default();
        let mut s = Scene::startup();
        for l in ["one", "two", "three"] {
            h.push(s.clone(), l);
            s.frame_end += 1;
        }
        assert_eq!(h.labels().collect::<Vec<_>>(), ["one", "two", "three"]);
        let (s2, _) = h.undo(&s).unwrap();
        let (_s3, _) = h.undo(&s2).unwrap();
        assert_eq!(h.labels().collect::<Vec<_>>(), ["one"]);
        // The step undone last is the next one to redo.
        assert_eq!(h.redo_labels().collect::<Vec<_>>(), ["two", "three"]);
    }

    /// A dense grid: `n*n` vertices, quads, UVs and one vertex group.
    fn grid(n: u32) -> Mesh {
        let mut verts = Vec::new();
        for y in 0..n {
            for x in 0..n {
                verts.push(Vec3::new(x as f32, y as f32, 0.0));
            }
        }
        let mut faces = Vec::new();
        let mut uvs = Vec::new();
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let i = y * n + x;
                faces.push(vec![i, i + 1, i + n + 1, i + n]);
                uvs.push(vec![glam::Vec2::ZERO; 4]);
            }
        }
        let mut m = Mesh::new(verts, faces);
        m.uvs = uvs;
        let mut g = VertexGroup::new("Spine");
        g.weights.insert(0, 1.0);
        m.vertex_groups.push(g);
        m
    }

    fn scene_with(m: Mesh) -> (Scene, ObjId) {
        let mut s = Scene::default();
        let id = s.add(Object::new(0, "Body", ObjKind::Mesh(MeshRef::new(m))));
        (s, id)
    }

    /// Deterministic "brush dab": moves vertices `[start, start + count)`.
    fn dab(s: &mut Scene, id: ObjId, start: usize, count: usize, k: f32) {
        let m = s.get_mut(id).unwrap().mesh_mut().unwrap();
        let n = m.verts.len();
        for i in start..(start + count).min(n) {
            m.verts[i].z += 0.01 * k + (i as f32 * 0.37).sin() * 1e-3;
        }
    }

    /// Run `strokes` sculpt strokes, recording each one like the app does.
    fn sculpt(h: &mut History, s: &mut Scene, id: ObjId, strokes: usize, per: usize, compact: bool) -> Vec<Scene> {
        let mut states = vec![s.clone()];
        for k in 0..strokes {
            let before = s.clone();
            dab(s, id, (k * 997) % s.get(id).unwrap().mesh().unwrap().verts.len(), per, k as f32);
            if compact {
                h.push_change(before, s, "Sculpt");
            } else {
                h.push(before, "Sculpt");
            }
            states.push(s.clone());
        }
        states
    }

    #[test]
    fn compact_sculpt_steps_undo_and_redo_bit_for_bit() {
        let (mut s, id) = scene_with(grid(60));
        let mut h = History::default();
        let states = sculpt(&mut h, &mut s, id, 20, 150, true);
        // Walk all the way back and forward again: each state is exact.
        let mut cur = s.clone();
        for want in states.iter().rev().skip(1) {
            cur = h.undo(&cur).unwrap().0;
            assert_eq!(&cur, want);
            let (a, b) = (&cur.get(id).unwrap().mesh().unwrap().verts, &want.get(id).unwrap().mesh().unwrap().verts);
            assert!(a.iter().zip(b.iter()).all(|(p, q)| p.to_array().map(f32::to_bits) == q.to_array().map(f32::to_bits)));
        }
        assert!(!h.can_undo());
        for want in states.iter().skip(1) {
            cur = h.redo(&cur).unwrap().0;
            assert_eq!(&cur, want);
        }
        assert!(!h.can_redo());
    }

    #[test]
    fn compact_history_keeps_far_less_than_full_copies() {
        let (mut s1, id1) = scene_with(grid(120));
        let mut s2 = s1.clone();
        let (mut full, mut compact) = (History::default(), History::default());
        sculpt(&mut full, &mut s1, id1, 30, 300, false);
        sculpt(&mut compact, &mut s2, id1, 30, 300, true);
        let (a, b) = (full.mesh_memory(&s1), compact.mesh_memory(&s2));
        // 30 full copies vs 30 sparse patches of 300 vertices.
        assert!(b * 20 < a, "full {a} B, compact {b} B");
    }

    #[test]
    fn topology_changes_keep_the_full_snapshot() {
        let (mut s, id) = scene_with(grid(10));
        let before = s.clone();
        s.get_mut(id).unwrap().mesh_mut().unwrap().faces.pop();
        let mut h = History::default();
        h.push_change(before.clone(), &s, "Delete");
        assert!(h.undo.back().unwrap().patches.is_empty());
        assert_eq!(h.undo(&s).unwrap().0, before);
    }

    #[test]
    fn vertex_paint_mask_and_weights_round_trip() {
        let (mut s, id) = scene_with(grid(20));
        let states = {
            let mut v = vec![s.clone()];
            let mut h = History::default();
            // Colors appear (empty -> full), then change sparsely.
            for step in 0..3 {
                let before = s.clone();
                let m = s.get_mut(id).unwrap().mesh_mut().unwrap();
                let n = m.verts.len();
                if m.vcolors.is_empty() {
                    m.vcolors = vec![[1.0; 4]; n];
                }
                m.vcolors[step * 7] = [0.2, 0.3, 0.4, 1.0];
                m.sculpt_mask = vec![0.0; n];
                m.sculpt_mask[step] = 1.0;
                m.vertex_groups[0].weights.insert(step as u32 + 1, 0.5);
                h.push_change(before, &s, "Paint");
                v.push(s.clone());
            }
            let mut cur = s.clone();
            for want in v.iter().rev().skip(1) {
                cur = h.undo(&cur).unwrap().0;
                assert_eq!(&cur, want);
            }
            v
        };
        assert_eq!(states.len(), 4);
    }

    #[test]
    fn linked_duplicates_stay_linked_after_undo() {
        let (mut s, id) = scene_with(grid(10));
        let dup = s.add(Object::new(0, "Copy", ObjKind::Mesh(MeshRef::new(Mesh::default()))));
        let shared = s.get(id).unwrap().mesh_ref().unwrap().clone();
        if let ObjKind::Mesh(m) = &mut s.get_mut(dup).unwrap().kind {
            *m = shared;
        }
        let before = s.clone();
        // Sculpt the original, then the copy follows (like sync_linked_meshes).
        dab(&mut s, id, 0, 20, 1.0);
        let new = s.get(id).unwrap().mesh_ref().unwrap().clone();
        if let ObjKind::Mesh(m) = &mut s.get_mut(dup).unwrap().kind {
            *m = new;
        }
        let mut h = History::default();
        h.push_change(before.clone(), &s, "Sculpt");
        assert_eq!(h.undo.back().unwrap().patches.len(), 1);
        let back = h.undo(&s).unwrap().0;
        assert_eq!(back, before);
        let (a, b) = (back.get(id).unwrap().mesh_ref().unwrap(), back.get(dup).unwrap().mesh_ref().unwrap());
        assert_eq!(a.ptr(), b.ptr(), "linked duplicate must share the restored mesh");
    }

    #[test]
    fn a_patch_never_lands_on_a_different_mesh() {
        let (mut s, id) = scene_with(grid(10));
        let before = s.clone();
        dab(&mut s, id, 0, 5, 1.0);
        let mut h = History::default();
        h.push_change(before.clone(), &s, "Sculpt");
        // An edit that was not recorded: the step is refused, not guessed.
        let mut other = s.clone();
        dab(&mut other, id, 50, 5, 2.0);
        assert!(h.undo(&other).is_none());
        assert!(h.can_undo(), "the refused step stays available");
        assert_eq!(h.undo(&s).unwrap().0, before);
    }

    #[test]
    fn mixed_full_and_compact_steps() {
        let (mut s, id) = scene_with(grid(12));
        let mut h = History::default();
        let mut states = vec![s.clone()];
        for k in 0..6 {
            let before = s.clone();
            if k % 2 == 0 {
                dab(&mut s, id, k * 3, 4, k as f32);
            } else {
                s.frame_end += 1;
                s.get_mut(id).unwrap().mesh_mut().unwrap().faces.pop();
            }
            h.push_change(before, &s, "Edit");
            states.push(s.clone());
        }
        let mut cur = s.clone();
        for want in states.iter().rev().skip(1) {
            cur = h.undo(&cur).unwrap().0;
            assert_eq!(&cur, want);
        }
        // Redo two, then a new edit drops the rest of the redo list.
        cur = h.redo(&cur).unwrap().0;
        cur = h.redo(&cur).unwrap().0;
        assert_eq!(cur, states[2]);
        let before = cur.clone();
        dab(&mut cur, id, 0, 3, 9.0);
        h.push_change(before, &cur, "Sculpt");
        assert!(!h.can_redo());
        assert_eq!(h.undo(&cur).unwrap().0, states[2]);
    }

    /// Old (full snapshots) vs new (patches): memory, time and precision.
    /// `cargo test -p atlas-core --release history_benchmark -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn history_benchmark() {
        use std::time::Instant;
        for (n, strokes, per) in [(320u32, 64usize, 2_000usize), (320, 64, 20_000), (708, 64, 5_000)] {
            let (mut s, id) = scene_with(grid(n));
            let verts = s.get(id).unwrap().mesh().unwrap().verts.len();
            let mut line = format!("{verts} vertices, {strokes} strokes x {per} vertices:");
            for compact in [false, true] {
                let mut sc = s.clone();
                let mut h = History::default();
                let t = Instant::now();
                let states = sculpt(&mut h, &mut sc, id, strokes, per, compact);
                let push_ms = t.elapsed().as_secs_f64() * 1e3 / strokes as f64;
                let mem = h.mesh_memory(&sc);
                let t = Instant::now();
                let mut cur = sc.clone();
                let mut exact = true;
                for want in states.iter().rev().skip(1) {
                    cur = h.undo(&cur).unwrap().0;
                    exact &= &cur == want;
                }
                let undo_ms = t.elapsed().as_secs_f64() * 1e3 / strokes as f64;
                line += &format!(
                    "\n  {}: memory {:.1} MB, record {:.2} ms/step, undo {:.2} ms/step, exact {exact}",
                    if compact { "patches" } else { "full   " },
                    mem as f64 / 1e6,
                    push_ms,
                    undo_ms
                );
            }
            s.frame_end += 0;
            println!("{line}");
        }
    }
}
