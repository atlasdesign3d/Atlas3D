//! 2D drawing in 3D space (the idea of Blender's Grease Pencil, written
//! from scratch): strokes live in an object's local space, grouped in
//! layers, and each layer holds one drawing per key frame. A drawing stays
//! on screen until the layer's next key, like traditional 2D animation.

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

fn yes() -> bool {
    true
}
fn one() -> f32 {
    1.0
}

/// One sample of a stroke (object space).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PencilPoint {
    pub pos: Vec3,
    /// Pen pressure 0..1 (1 with a mouse): scales the line width.
    #[serde(default = "one")]
    pub pressure: f32,
}

impl PencilPoint {
    pub fn new(pos: Vec3, pressure: f32) -> Self {
        Self { pos, pressure: pressure.clamp(0.0, 1.0) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub points: Vec<PencilPoint>,
    /// Line colour (linear RGBA). Alpha 0 hides the line (fill only).
    pub color: [f32; 4],
    /// Line radius in object units at full pressure.
    pub width: f32,
    /// Area colour for closed shapes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<[f32; 4]>,
    /// Joins the last point back to the first.
    #[serde(default)]
    pub cyclic: bool,
}

impl Stroke {
    pub fn new(color: [f32; 4], width: f32) -> Self {
        Self { points: Vec::new(), color, width, fill: None, cyclic: false }
    }

    /// Line radius at point `i`.
    pub fn radius(&self, i: usize) -> f32 {
        self.width * self.points.get(i).map_or(1.0, |p| 0.15 + 0.85 * p.pressure)
    }

    /// Triangles of the filled area (indices into `points`), or empty when
    /// the shape has no area. Works on any planar-ish outline, concave too.
    pub fn fill_triangles(&self) -> Vec<[usize; 3]> {
        let pts: Vec<Vec3> = self.points.iter().map(|p| p.pos).collect();
        triangulate(&pts)
    }
}

/// The strokes of one key frame.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PencilFrame {
    pub frame: i32,
    pub strokes: Vec<Stroke>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PencilLayer {
    pub name: String,
    #[serde(default = "yes")]
    pub visible: bool,
    /// Locked layers cannot be drawn on or erased.
    #[serde(default)]
    pub locked: bool,
    #[serde(default = "one")]
    pub opacity: f32,
    /// Key frames, sorted by `frame`.
    #[serde(default)]
    pub frames: Vec<PencilFrame>,
}

impl PencilLayer {
    pub fn new(name: &str) -> Self {
        Self { name: name.into(), visible: true, locked: false, opacity: 1.0, frames: Vec::new() }
    }

    /// The key shown at `frame`: the last one at or before it.
    pub fn key_index_at(&self, frame: f32) -> Option<usize> {
        let f = frame.floor() as i32;
        self.frames.iter().rposition(|k| k.frame <= f)
    }

    pub fn drawing_at(&self, frame: f32) -> Option<&PencilFrame> {
        self.key_index_at(frame).map(|i| &self.frames[i])
    }

    /// The key to draw into at `frame`, created when missing. A new key
    /// starts blank (a new drawing), or with a copy of the drawing shown
    /// so far when `additive`. With no keys yet, the first one is made at
    /// `frame`.
    pub fn key_for_drawing(&mut self, frame: f32, additive: bool) -> &mut PencilFrame {
        let f = frame.floor() as i32;
        let idx = match self.frames.binary_search_by_key(&f, |k| k.frame) {
            Ok(i) => i,
            Err(i) => {
                let strokes = if additive { self.drawing_at(frame).map(|k| k.strokes.clone()).unwrap_or_default() } else { Vec::new() };
                self.frames.insert(i, PencilFrame { frame: f, strokes });
                i
            }
        };
        &mut self.frames[idx]
    }

    /// Key frames before and after the one shown at `frame` (nearest first),
    /// for onion skinning.
    pub fn neighbours(&self, frame: f32, before: usize, after: usize) -> (Vec<usize>, Vec<usize>) {
        let cur = self.key_index_at(frame);
        let prev: Vec<usize> = match cur {
            Some(c) => (0..c).rev().take(before).collect(),
            None => Vec::new(),
        };
        let start = cur.map_or(0, |c| c + 1);
        let next: Vec<usize> = (start..self.frames.len()).take(after).collect();
        (prev, next)
    }

    /// Moves a key to another frame (no-op if that frame already has one).
    pub fn move_key(&mut self, from: i32, to: i32) -> bool {
        if from == to || self.frames.iter().any(|k| k.frame == to) {
            return false;
        }
        let Some(k) = self.frames.iter_mut().find(|k| k.frame == from) else { return false };
        k.frame = to;
        self.frames.sort_by_key(|k| k.frame);
        true
    }
}

/// Onion skinning: neighbouring drawings shown faintly while animating.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OnionSkin {
    pub enabled: bool,
    pub before: u8,
    pub after: u8,
    pub before_color: [f32; 3],
    pub after_color: [f32; 3],
    pub opacity: f32,
}

impl Default for OnionSkin {
    fn default() -> Self {
        Self { enabled: false, before: 1, after: 1, before_color: [1.0, 0.35, 0.3], after_color: [0.3, 0.85, 0.4], opacity: 0.35 }
    }
}

/// A drawing object: layers of strokes over time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pencil {
    pub layers: Vec<PencilLayer>,
    #[serde(default)]
    pub active_layer: usize,
    #[serde(default)]
    pub onion: OnionSkin,
}

impl Default for Pencil {
    fn default() -> Self {
        Self { layers: vec![PencilLayer::new("Lines")], active_layer: 0, onion: OnionSkin::default() }
    }
}

impl Pencil {
    pub fn active_layer_mut(&mut self) -> Option<&mut PencilLayer> {
        self.active_layer = self.active_layer.min(self.layers.len().saturating_sub(1));
        self.layers.get_mut(self.active_layer)
    }

    /// Adds a layer above the active one and makes it active.
    pub fn add_layer(&mut self, name: &str) -> usize {
        let mut n = name.to_string();
        let mut k = 1;
        while self.layers.iter().any(|l| l.name == n) {
            n = format!("{name}.{k:03}");
            k += 1;
        }
        let at = (self.active_layer + 1).min(self.layers.len());
        self.layers.insert(at, PencilLayer::new(&n));
        self.active_layer = at;
        at
    }

    pub fn remove_layer(&mut self, i: usize) {
        if i < self.layers.len() && self.layers.len() > 1 {
            self.layers.remove(i);
            self.active_layer = self.active_layer.min(self.layers.len() - 1);
        }
    }

    /// Strokes visible at `frame`, bottom layer first: (layer, stroke).
    pub fn visible_strokes(&self, frame: f32) -> impl Iterator<Item = (usize, &Stroke)> {
        self.layers.iter().enumerate().filter(|(_, l)| l.visible).flat_map(move |(li, l)| l.drawing_at(frame).into_iter().flat_map(move |k| k.strokes.iter().map(move |s| (li, s))))
    }

    /// All key frame numbers, sorted and unique (for the timeline).
    pub fn key_frames(&self) -> Vec<i32> {
        let mut v: Vec<i32> = self.layers.iter().flat_map(|l| l.frames.iter().map(|k| k.frame)).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Bounding box of every stroke point (object space).
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let mut it = self.layers.iter().flat_map(|l| l.frames.iter()).flat_map(|k| k.strokes.iter()).flat_map(|s| s.points.iter().map(|p| p.pos));
        let first = it.next()?;
        Some(it.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p))))
    }

    pub fn stroke_count(&self) -> usize {
        self.layers.iter().flat_map(|l| l.frames.iter()).map(|k| k.strokes.len()).sum()
    }
}

/// Moves each inner point toward its neighbours' midpoint; keeps the ends.
pub fn smooth(points: &mut [PencilPoint], strength: f32, iterations: usize) {
    if points.len() < 3 {
        return;
    }
    for _ in 0..iterations {
        let prev: Vec<Vec3> = points.iter().map(|p| p.pos).collect();
        for i in 1..points.len() - 1 {
            let mid = (prev[i - 1] + prev[i + 1]) * 0.5;
            points[i].pos = prev[i].lerp(mid, strength);
        }
    }
}

/// Drops points that lie within `tolerance` of the line through their
/// neighbours (Ramer–Douglas–Peucker). Ends are always kept.
pub fn simplify(points: &[PencilPoint], tolerance: f32) -> Vec<PencilPoint> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0usize, points.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (pa, pb) = (points[a].pos, points[b].pos);
        let (mut far, mut dist) = (a, 0.0f32);
        for (i, p) in points.iter().enumerate().take(b).skip(a + 1) {
            // Pressure changes count too, so tapered ends survive.
            let d = dist_to_segment(p.pos, pa, pb) + (p.pressure - (points[a].pressure + points[b].pressure) * 0.5).abs() * tolerance;
            if d > dist {
                far = i;
                dist = d;
            }
        }
        if dist > tolerance {
            keep[far] = true;
            stack.push((a, far));
            stack.push((far, b));
        }
    }
    points.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

fn dist_to_segment(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let t = if ab.length_squared() > 1e-12 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

/// Removes the points for which `hit` is true, splitting strokes where a
/// gap opens. A closed stroke that is cut becomes open. Returns whether
/// anything changed.
pub fn erase_points(strokes: &mut Vec<Stroke>, hit: impl Fn(Vec3) -> bool) -> bool {
    let mut changed = false;
    let mut out = Vec::with_capacity(strokes.len());
    for s in strokes.drain(..) {
        let hits: Vec<bool> = s.points.iter().map(|p| hit(p.pos)).collect();
        if !hits.contains(&true) {
            out.push(s);
            continue;
        }
        changed = true;
        // Runs of surviving points.
        let mut runs: Vec<Vec<PencilPoint>> = Vec::new();
        let mut cur = Vec::new();
        for (p, h) in s.points.iter().zip(&hits) {
            if *h {
                if !cur.is_empty() {
                    runs.push(std::mem::take(&mut cur));
                }
            } else {
                cur.push(*p);
            }
        }
        if !cur.is_empty() {
            runs.push(cur);
        }
        // A cut closed loop: the last run continues into the first.
        if s.cyclic && runs.len() > 1 && !hits[0] && !hits[hits.len() - 1] {
            let first = runs.remove(0);
            runs.last_mut().unwrap().extend(first);
        }
        for r in runs.into_iter().filter(|r| r.len() > 1) {
            out.push(Stroke { points: r, cyclic: false, fill: None, ..s.clone() });
        }
    }
    *strokes = out;
    changed
}

/// Removes whole strokes that `hit` touches.
pub fn erase_strokes(strokes: &mut Vec<Stroke>, hit: impl Fn(Vec3) -> bool) -> bool {
    let n = strokes.len();
    strokes.retain(|s| !s.points.iter().any(|p| hit(p.pos)));
    strokes.len() != n
}

/// Ear-clipping triangulation of a closed outline in 3D (projected onto
/// its best-fit plane). Self-touching outlines still give a result.
pub fn triangulate(pts: &[Vec3]) -> Vec<[usize; 3]> {
    let n = pts.len();
    if n < 3 {
        return Vec::new();
    }
    // Newell normal: robust for concave outlines.
    let mut nrm = Vec3::ZERO;
    for i in 0..n {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        nrm += Vec3::new((a.y - b.y) * (a.z + b.z), (a.z - b.z) * (a.x + b.x), (a.x - b.x) * (a.y + b.y));
    }
    if nrm.length_squared() < 1e-14 {
        return Vec::new();
    }
    let nrm = nrm.normalize();
    let u = nrm.any_orthonormal_vector();
    let v = nrm.cross(u);
    let p2: Vec<Vec2> = pts.iter().map(|p| Vec2::new(p.dot(u), p.dot(v))).collect();
    // Counter-clockwise order in (u, v).
    let mut idx: Vec<usize> = (0..n).collect();
    let area: f32 = (0..n).map(|i| p2[i].perp_dot(p2[(i + 1) % n])).sum();
    if area < 0.0 {
        idx.reverse();
    }
    let mut tris = Vec::with_capacity(n - 2);
    let mut guard = 0;
    while idx.len() > 3 && guard < n * n {
        guard += 1;
        let m = idx.len();
        let mut clipped = false;
        for i in 0..m {
            let (ia, ib, ic) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (a, b, c) = (p2[ia], p2[ib], p2[ic]);
            if (b - a).perp_dot(c - b) <= 1e-12 {
                continue; // reflex or flat corner
            }
            let inside = idx.iter().any(|&j| j != ia && j != ib && j != ic && in_triangle(p2[j], a, b, c));
            if inside {
                continue;
            }
            tris.push([ia, ib, ic]);
            idx.remove(i);
            clipped = true;
            break;
        }
        if !clipped {
            // Degenerate (self-crossing) outline: fan the rest.
            for i in 1..idx.len() - 1 {
                tris.push([idx[0], idx[i], idx[i + 1]]);
            }
            idx.clear();
        }
    }
    if idx.len() == 3 {
        tris.push([idx[0], idx[1], idx[2]]);
    }
    tris
}

fn in_triangle(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> bool {
    let d1 = (b - a).perp_dot(p - a);
    let d2 = (c - b).perp_dot(p - b);
    let d3 = (a - c).perp_dot(p - c);
    d1 >= 0.0 && d2 >= 0.0 && d3 >= 0.0
}

/// Turns the strokes into a mesh: filled areas become faces and lines
/// become flat ribbons in the stroke's plane (for modelling or export).
pub fn to_mesh(strokes: &[&Stroke]) -> crate::mesh::Mesh {
    let mut m = crate::mesh::Mesh::default();
    for s in strokes {
        if s.points.len() < 2 {
            continue;
        }
        let pts: Vec<Vec3> = s.points.iter().map(|p| p.pos).collect();
        let normal = plane_normal(&pts);
        if s.fill.is_some() && s.points.len() >= 3 {
            let base = m.verts.len() as u32;
            m.verts.extend(&pts);
            for t in triangulate(&pts) {
                m.faces.push(t.iter().map(|&i| base + i as u32).collect());
            }
        }
        if s.color[3] <= 0.0 {
            continue;
        }
        let n = pts.len();
        let base = m.verts.len() as u32;
        for i in 0..n {
            let prev = pts[if i == 0 { if s.cyclic { n - 1 } else { 0 } } else { i - 1 }];
            let next = pts[if i + 1 == n { if s.cyclic { 0 } else { n - 1 } } else { i + 1 }];
            let dir = (next - prev).normalize_or_zero();
            let side = normal.cross(dir).normalize_or_zero() * s.radius(i);
            m.verts.push(pts[i] - side);
            m.verts.push(pts[i] + side);
        }
        let segs = if s.cyclic { n } else { n - 1 };
        for i in 0..segs {
            let j = (i + 1) % n;
            let (a, b, c, d) = (base + 2 * i as u32, base + 2 * i as u32 + 1, base + 2 * j as u32 + 1, base + 2 * j as u32);
            m.faces.push(vec![a, d, c, b]);
        }
    }
    m
}

/// Normal of the plane a stroke was drawn on (+Z-ish fallback for lines).
pub fn plane_normal(pts: &[Vec3]) -> Vec3 {
    let n = pts.len();
    let mut nrm = Vec3::ZERO;
    for i in 0..n {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        nrm += Vec3::new((a.y - b.y) * (a.z + b.z), (a.z - b.z) * (a.x + b.x), (a.x - b.x) * (a.y + b.y));
    }
    if nrm.length_squared() > 1e-10 {
        return nrm.normalize();
    }
    // A straight line: any normal perpendicular to it, preferring −Y (front view).
    let dir = (pts[n - 1] - pts[0]).normalize_or_zero();
    let pick = if dir.dot(Vec3::Y).abs() < 0.9 { Vec3::NEG_Y } else { Vec3::Z };
    (pick - dir * pick.dot(dir)).normalize_or(Vec3::Z)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(xs: &[f32]) -> Stroke {
        let mut s = Stroke::new([0.0, 0.0, 0.0, 1.0], 0.02);
        s.points = xs.iter().map(|&x| PencilPoint::new(Vec3::new(x, 0.0, 0.0), 1.0)).collect();
        s
    }

    #[test]
    fn a_drawing_holds_until_the_next_key() {
        let mut l = PencilLayer::new("L");
        l.key_for_drawing(1.0, false).strokes.push(line(&[0.0, 1.0]));
        l.key_for_drawing(10.0, false).strokes.push(line(&[2.0, 3.0]));
        assert!(l.drawing_at(0.0).is_none(), "nothing before the first key");
        assert_eq!(l.drawing_at(5.5).unwrap().frame, 1);
        assert_eq!(l.drawing_at(10.0).unwrap().frame, 10);
        assert_eq!(l.drawing_at(99.0).unwrap().frame, 10);
        assert_eq!(l.drawing_at(10.0).unwrap().strokes.len(), 1, "a new key starts blank");
    }

    #[test]
    fn additive_keys_copy_the_previous_drawing() {
        let mut l = PencilLayer::new("L");
        l.key_for_drawing(1.0, false).strokes.push(line(&[0.0, 1.0]));
        l.key_for_drawing(4.0, true).strokes.push(line(&[2.0, 3.0]));
        assert_eq!(l.drawing_at(4.0).unwrap().strokes.len(), 2);
        assert_eq!(l.drawing_at(1.0).unwrap().strokes.len(), 1);
        // Keys stay sorted when made out of order.
        l.key_for_drawing(2.0, false);
        let frames: Vec<i32> = l.frames.iter().map(|k| k.frame).collect();
        assert_eq!(frames, vec![1, 2, 4]);
    }

    #[test]
    fn onion_neighbours_are_nearest_first() {
        let mut l = PencilLayer::new("L");
        for f in [1.0, 5.0, 9.0, 13.0] {
            l.key_for_drawing(f, false);
        }
        let (prev, next) = l.neighbours(9.5, 2, 1);
        assert_eq!(prev, vec![1, 0]);
        assert_eq!(next, vec![3]);
    }

    #[test]
    fn simplify_keeps_corners_and_drops_straight_runs() {
        let pts: Vec<PencilPoint> = (0..=10).map(|i| PencilPoint::new(Vec3::new(i as f32 * 0.1, 0.0, 0.0), 1.0)).chain((1..=10).map(|i| PencilPoint::new(Vec3::new(1.0, 0.0, i as f32 * 0.1), 1.0))).collect();
        let s = simplify(&pts, 0.001);
        assert_eq!(s.len(), 3, "start, corner, end");
        assert!((s[1].pos - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-5);
    }

    #[test]
    fn smoothing_keeps_the_ends() {
        let mut pts: Vec<PencilPoint> = [0.0, 1.0, 0.0, 1.0, 0.0].iter().enumerate().map(|(i, &z)| PencilPoint::new(Vec3::new(i as f32, 0.0, z), 1.0)).collect();
        smooth(&mut pts, 0.5, 4);
        assert_eq!(pts[0].pos, Vec3::ZERO);
        assert_eq!(pts[4].pos, Vec3::new(4.0, 0.0, 0.0));
        assert!(pts[1].pos.z < 0.8 && pts[2].pos.z > 0.2, "zig-zag flattened");
    }

    #[test]
    fn erasing_the_middle_splits_a_stroke() {
        let mut v = vec![line(&[0.0, 1.0, 2.0, 3.0, 4.0])];
        assert!(erase_points(&mut v, |p| (p.x - 2.0).abs() < 0.1));
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].points.len(), 2);
        assert_eq!(v[1].points.len(), 2);
        // Erasing an end leaves one stroke; lone points vanish.
        let mut v = vec![line(&[0.0, 1.0, 2.0])];
        erase_points(&mut v, |p| p.x > 1.5 || p.x < 0.5);
        assert!(v.is_empty());
        let mut v = vec![line(&[0.0, 1.0]), line(&[5.0, 6.0])];
        assert!(erase_strokes(&mut v, |p| p.x > 5.5));
        assert_eq!(v.len(), 1);
    }

    #[test]
    fn cutting_a_closed_loop_leaves_one_open_stroke() {
        let mut s = line(&[0.0, 1.0, 2.0, 3.0]);
        s.cyclic = true;
        let mut v = vec![s];
        erase_points(&mut v, |p| (p.x - 2.0).abs() < 0.1);
        assert_eq!(v.len(), 1);
        let xs: Vec<f32> = v[0].points.iter().map(|p| p.pos.x).collect();
        assert_eq!(xs, vec![3.0, 0.0, 1.0]);
        assert!(!v[0].cyclic);
    }

    #[test]
    fn concave_shapes_fill_without_spilling() {
        // An L shape in the XZ plane (front view): area 3.
        let pts = [(0.0, 0.0), (2.0, 0.0), (2.0, 1.0), (1.0, 1.0), (1.0, 2.0), (0.0, 2.0)].map(|(x, z)| Vec3::new(x, 0.0, z));
        let tris = triangulate(&pts);
        assert_eq!(tris.len(), 4);
        let area: f32 = tris.iter().map(|t| (pts[t[1]] - pts[t[0]]).cross(pts[t[2]] - pts[t[0]]).length() * 0.5).sum();
        assert!((area - 3.0).abs() < 1e-4, "area {area}");
        // Clockwise input gives the same area.
        let mut rev = pts.to_vec();
        rev.reverse();
        let area: f32 = triangulate(&rev).iter().map(|t| (rev[t[1]] - rev[t[0]]).cross(rev[t[2]] - rev[t[0]]).length() * 0.5).sum();
        assert!((area - 3.0).abs() < 1e-4);
    }

    #[test]
    fn layers_get_unique_names_and_one_always_stays() {
        let mut p = Pencil::default();
        p.add_layer("Lines");
        assert_eq!(p.layers[1].name, "Lines.001");
        assert_eq!(p.active_layer, 1);
        p.remove_layer(0);
        p.remove_layer(0);
        assert_eq!(p.layers.len(), 1);
    }

    #[test]
    fn strokes_convert_to_a_mesh() {
        let mut s = line(&[0.0, 1.0, 2.0]);
        s.points[1].pos.z = 1.0;
        s.fill = Some([1.0; 4]);
        let m = to_mesh(&[&s]);
        assert_eq!(m.faces.len(), 1 + 2, "one fill triangle and two ribbon quads");
        assert_eq!(m.verts.len(), 3 + 6);
    }

    #[test]
    fn old_files_without_onion_settings_load() {
        let p: Pencil = serde_json::from_str(r#"{"layers":[{"name":"A","frames":[{"frame":1,"strokes":[{"points":[{"pos":[0,0,0]}],"color":[0,0,0,1],"width":0.1}]}]}]}"#).unwrap();
        assert!(p.layers[0].visible);
        assert_eq!(p.layers[0].frames[0].strokes[0].points[0].pressure, 1.0);
        assert_eq!(p.stroke_count(), 1);
    }
}
