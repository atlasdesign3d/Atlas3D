//! 3D Text objects: extruded meshes from a small bundled font (titles,
//! labels, credits). A rough port of the Unity version (`AtlasApp.Text3D.cs`,
//! which stacked flat UI layers); here the text is real geometry so it
//! renders, exports and takes modifiers like any mesh.
//!
//! The outlines come from `ttf-parser` (a zero-dependency parser: the only
//! new crate this feature needs) reading a 16 KB DejaVu Sans Bold subset
//! (see `assets/`). Glyph contours are flattened, holes are bridged into
//! their outer contour, and the result is ear-clipped and extruded.
//! Characters missing from the font are skipped; complex scripts are not
//! shaped (no ligatures or right-to-left layout).

use crate::mesh::{fast_map_with_capacity, FastHashMap, Mesh};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextData {
    /// May hold several lines (`\n`).
    #[serde(default = "default_text")]
    pub text: String,
    /// Height of one em in meters (cap height is about 0.7 of this).
    #[serde(default = "default_size")]
    pub size: f32,
    /// Extrusion depth in meters (0 = flat).
    #[serde(default = "default_depth")]
    pub depth: f32,
}

fn default_text() -> String {
    "Text".into()
}
fn default_size() -> f32 {
    1.0
}
fn default_depth() -> f32 {
    0.2
}

impl Default for TextData {
    fn default() -> Self {
        Self { text: default_text(), size: default_size(), depth: default_depth() }
    }
}

const FONT: &[u8] = include_bytes!("../assets/dejavu-sans-bold-subset.ttf");
/// Never build more than this many characters (a DoS-ish paste still hurts).
const MAX_CHARS: usize = 512;

fn face() -> &'static ttf_parser::Face<'static> {
    static F: OnceLock<ttf_parser::Face<'static>> = OnceLock::new();
    F.get_or_init(|| ttf_parser::Face::parse(FONT, 0).expect("bundled font parses"))
}

/// Characters in `text` the bundled font cannot draw.
pub fn missing_glyphs(text: &str) -> Vec<char> {
    let f = face();
    let mut out = Vec::new();
    for c in text.chars() {
        if c.is_control() || c == ' ' {
            continue;
        }
        if f.glyph_index(c).is_none() && !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Outline flattening: glyph contours as point lists in font units (y up).
// ---------------------------------------------------------------------------

type Pt = [f64; 2];

struct Contours {
    list: Vec<Vec<Pt>>,
}

impl ttf_parser::OutlineBuilder for Contours {
    fn move_to(&mut self, x: f32, y: f32) {
        self.list.push(vec![[x as f64, y as f64]]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        if let Some(c) = self.list.last_mut() {
            c.push([x as f64, y as f64]);
        }
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        if let Some(c) = self.list.last_mut() {
            let p0 = *c.last().unwrap();
            flatten_quad(p0, [x1 as f64, y1 as f64], [x as f64, y as f64], FLAT_TOL, c);
        }
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        if let Some(c) = self.list.last_mut() {
            let p0 = *c.last().unwrap();
            flatten_cubic(p0, [x1 as f64, y1 as f64], [x2 as f64, y2 as f64], [x as f64, y as f64], FLAT_TOL, c, 0);
        }
    }
    fn close(&mut self) {}
}

/// Curve subdivision tolerance in font units (~0.2 % of an em).
const FLAT_TOL: f64 = 4.0;

fn flatten_quad(p0: Pt, p1: Pt, p2: Pt, tol: f64, out: &mut Vec<Pt>) {
    let mx = (p0[0] + 2.0 * p1[0] + p2[0]) * 0.25;
    let my = (p0[1] + 2.0 * p1[1] + p2[1]) * 0.25;
    let dx = (p0[0] + p2[0]) * 0.5 - mx;
    let dy = (p0[1] + p2[1]) * 0.5 - my;
    if dx * dx + dy * dy <= tol * tol {
        out.push(p2);
    } else {
        let a = [(p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5];
        let b = [(p1[0] + p2[0]) * 0.5, (p1[1] + p2[1]) * 0.5];
        let m = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        flatten_quad(p0, a, m, tol, out);
        flatten_quad(m, b, p2, tol, out);
    }
}

fn flatten_cubic(p0: Pt, p1: Pt, p2: Pt, p3: Pt, tol: f64, out: &mut Vec<Pt>, depth: u8) {
    // Flat when both control points sit close to the chord.
    let ux = p3[0] - p0[0];
    let uy = p3[1] - p0[1];
    let len2 = ux * ux + uy * uy;
    let dist2 = |p: Pt| {
        if len2 < 1e-12 {
            (p[0] - p0[0]).powi(2) + (p[1] - p0[1]).powi(2)
        } else {
            let t = ((p[0] - p0[0]) * ux + (p[1] - p0[1]) * uy) / len2;
            let cx = p0[0] + ux * t - p[0];
            let cy = p0[1] + uy * t - p[1];
            cx * cx + cy * cy
        }
    };
    if depth >= 10 || (dist2(p1) <= tol * tol && dist2(p2) <= tol * tol) {
        out.push(p3);
    } else {
        let a = [(p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5];
        let b = [(p1[0] + p2[0]) * 0.5, (p1[1] + p2[1]) * 0.5];
        let c = [(p2[0] + p3[0]) * 0.5, (p2[1] + p3[1]) * 0.5];
        let d = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        let e = [(b[0] + c[0]) * 0.5, (b[1] + c[1]) * 0.5];
        let m = [(d[0] + e[0]) * 0.5, (d[1] + e[1]) * 0.5];
        flatten_cubic(p0, a, d, m, tol, out, depth + 1);
        flatten_cubic(m, e, c, p3, tol, out, depth + 1);
    }
}

// ---------------------------------------------------------------------------
// Polygon helpers (all in 2D, font units).
// ---------------------------------------------------------------------------

/// Signed area: positive for counter-clockwise.
fn area(poly: &[Pt]) -> f64 {
    let mut a = 0.0;
    for i in 0..poly.len() {
        let p = poly[i];
        let q = poly[(i + 1) % poly.len()];
        a += p[0] * q[1] - q[0] * p[1];
    }
    a * 0.5
}

/// Drop consecutive duplicates and a repeated closing point.
fn clean(poly: &[Pt]) -> Vec<Pt> {
    let mut out = Vec::with_capacity(poly.len());
    for &p in poly {
        let dup = out.last().is_some_and(|&q: &Pt| (p[0] - q[0]).abs() < 1e-6 && (p[1] - q[1]).abs() < 1e-6);
        if !dup {
            out.push(p);
        }
    }
    if out.len() > 1 {
        let (f, l) = (out[0], out[out.len() - 1]);
        if (f[0] - l[0]).abs() < 1e-6 && (f[1] - l[1]).abs() < 1e-6 {
            out.pop();
        }
    }
    out
}

fn point_in_poly(pt: Pt, poly: &[Pt]) -> bool {
    let mut inside = false;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if (a[1] > pt[1]) != (b[1] > pt[1]) {
            let x = a[0] + (pt[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if pt[0] < x {
                inside = !inside;
            }
        }
    }
    inside
}

fn orient2(a: Pt, b: Pt, c: Pt) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// Proper intersection of segments p1-p2 and p3-p4 (touching at endpoints
/// does not count).
fn seg_cross(p1: Pt, p2: Pt, p3: Pt, p4: Pt) -> bool {
    let d1 = orient2(p3, p4, p1);
    let d2 = orient2(p3, p4, p2);
    let d3 = orient2(p1, p2, p3);
    let d4 = orient2(p1, p2, p4);
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0)) && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

/// Is `p` on segment `a`-`b` (within a hair of font rounding)?
fn on_seg(a: Pt, b: Pt, p: Pt) -> bool {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = abx * abx + aby * aby;
    if len2 < 1e-12 {
        return (p[0] - a[0]).powi(2) + (p[1] - a[1]).powi(2) < 1e-6;
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len2).clamp(0.0, 1.0);
    let dx = a[0] + abx * t - p[0];
    let dy = a[1] + aby * t - p[1];
    dx * dx + dy * dy < 1e-6
}

/// A hole bridge `h`-`q` is valid when it touches no contour edge except
/// at its own endpoints (a bridge running along an edge, or through
/// another vertex, would splice a self-intersection).
fn bridge_ok(h: Pt, q: Pt, outer: &[Pt], hole: &[Pt]) -> bool {
    for poly in [outer, hole] {
        for i in 0..poly.len() {
            let (u, v) = (poly[i], poly[(i + 1) % poly.len()]);
            if seg_cross(h, q, u, v) {
                return false;
            }
            if u == h || v == h || u == q || v == q {
                continue; // incident edge: touches at the shared endpoint
            }
            if on_seg(h, q, u) || on_seg(h, q, v) || on_seg(u, v, h) || on_seg(u, v, q) {
                return false;
            }
        }
    }
    let mid = [(h[0] + q[0]) * 0.5, (h[1] + q[1]) * 0.5];
    point_in_poly(mid, outer) && !point_in_poly(mid, hole)
}

// ---------------------------------------------------------------------------
// Holes: classify contours by nesting depth, then splice each hole into its
// outer contour with a bridge between two mutually visible vertices.
// ---------------------------------------------------------------------------

/// Split contours into outers (even nesting depth, CCW) and holes (odd
/// depth, CW), each hole stored with its smallest containing outer.
fn classify(contours: Vec<Vec<Pt>>) -> Vec<(Vec<Pt>, Vec<Vec<Pt>>)> {
    let mut polys: Vec<Vec<Pt>> = contours.into_iter().map(|c| clean(&c)).filter(|c| c.len() >= 3 && area(c).abs() > 1e-3).collect();
    let n = polys.len();
    let mut depth = vec![0; n];
    for i in 0..n {
        for j in 0..n {
            if i != j && point_in_poly(polys[i][0], &polys[j]) {
                depth[i] += 1;
            }
        }
    }
    // Islands inside holes (e.g. the inner contour of "®") come out as
    // outers again thanks to the even/odd depth.
    let mut groups: Vec<(Vec<Pt>, Vec<Vec<Pt>>)> = Vec::new();
    let mut hole_of: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        if depth[i] % 2 == 0 {
            let mut p = std::mem::take(&mut polys[i]);
            if area(&p) < 0.0 {
                p.reverse();
            }
            groups.push((p, Vec::new()));
        }
    }
    for i in 0..n {
        if depth[i] % 2 == 1 {
            // Smallest containing outer.
            let mut best: Option<(usize, f64)> = None;
            for (g, (o, _)) in groups.iter().enumerate() {
                if point_in_poly(polys[i][0], o) {
                    let a = area(o).abs();
                    if best.is_none_or(|(_, ba)| a < ba) {
                        best = Some((g, a));
                    }
                }
            }
            if let Some((g, _)) = best {
                hole_of[i] = Some(g);
            }
        }
    }
    for i in 0..n {
        if let Some(g) = hole_of[i] {
            let mut h = std::mem::take(&mut polys[i]);
            if area(&h) > 0.0 {
                h.reverse();
            }
            groups[g].1.push(h);
        }
    }
    groups
}

/// Splice `hole` into `outer` (both simple, disjoint). Picks the hole's
/// rightmost vertex and the closest outer vertex it can see; if none is
/// visible the hole is dropped rather than breaking the mesh.
fn bridge_hole(outer: Vec<Pt>, hole: &[Pt]) -> Vec<Pt> {
    let mut hi = 0;
    for (i, &p) in hole.iter().enumerate() {
        if p[0] > hole[hi][0] {
            hi = i;
        }
    }
    let h = hole[hi];
    let mut best: Option<(usize, f64)> = None;
    for (i, &q) in outer.iter().enumerate() {
        let d = (q[0] - h[0]).powi(2) + (q[1] - h[1]).powi(2);
        if best.is_some_and(|(_, bd)| d >= bd) {
            continue;
        }
        if !bridge_ok(h, q, &outer, hole) {
            continue;
        }
        best = Some((i, d));
    }
    let Some((qi, _)) = best else { return outer };
    // Splice: outer[..=qi] + hole[hi..] + hole[..=hi] + outer[qi..].
    let mut out = Vec::with_capacity(outer.len() + hole.len() + 2);
    out.extend_from_slice(&outer[..=qi]);
    for k in 0..=hole.len() {
        out.push(hole[(hi + k) % hole.len()]);
    }
    out.extend_from_slice(&outer[qi..]);
    out
}

// ---------------------------------------------------------------------------
// Ear clipping for simple polygons (holes are bridged beforehand).
// ---------------------------------------------------------------------------

/// Strictly inside (boundary does not count: bridge splices leave
/// duplicated vertices exactly on ear edges, and those must not block).
fn point_in_tri(p: Pt, a: Pt, b: Pt, c: Pt) -> bool {
    let d1 = orient2(p, a, b);
    let d2 = orient2(p, b, c);
    let d3 = orient2(p, c, a);
    (d1 > 1e-9 && d2 > 1e-9 && d3 > 1e-9) || (d1 < -1e-9 && d2 < -1e-9 && d3 < -1e-9)
}

#[inline]
fn poly_bounds(poly: &[Pt]) -> [f64; 4] {
    let mut x0 = f64::MAX;
    let mut y0 = f64::MAX;
    let mut x1 = f64::MIN;
    let mut y1 = f64::MIN;
    for &p in poly {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    [x0, y0, x1, y1]
}

/// Is `(a, b, c)` a valid ear of the current polygon? The tip must be
/// convex, the triangle interior must hold no part of the boundary
/// (neither a crossing edge nor a vertex strictly inside; touches at
/// endpoints don't count so bridge duplicates never block), and the
/// triangle must lie in the material: bridge splices make the polygon
/// weakly simple, and a convex, boundary-free triangle can otherwise
/// fan across the void from the hole boundary.
fn ear_ok(
    tri: [Pt; 3],
    p: &[Pt],
    idx: &[usize],
    outer: &[Pt],
    holes: &[Vec<Pt>],
    hole_boxes: &[[f64; 4]],
) -> bool {
    let [a, b, c] = tri;
    if orient2(a, b, c) <= 0.0 {
        return false; // reflex: never an ear tip
    }
    let min_x = a[0].min(b[0]).min(c[0]);
    let max_x = a[0].max(b[0]).max(c[0]);
    let min_y = a[1].min(b[1]).min(c[1]);
    let max_y = a[1].max(b[1]).max(c[1]);
    let n = idx.len();
    for k in 0..n {
        let u = p[idx[k]];
        let v = p[idx[if k + 1 < n { k + 1 } else { 0 }]];
        // Fast AABB reject: skips 90%+ of edges with 4 comparisons.
        if u[0].max(v[0]) < min_x
            || u[0].min(v[0]) > max_x
            || u[1].max(v[1]) < min_y
            || u[1].min(v[1]) > max_y
        {
            continue;
        }
        if seg_cross(u, v, a, b) || seg_cross(u, v, b, c) || seg_cross(u, v, c, a) {
            return false;
        }
        if point_in_tri(u, a, b, c) {
            return false;
        }
    }
    let cx = (a[0] + b[0] + c[0]) / 3.0;
    let cy = (a[1] + b[1] + c[1]) / 3.0;
    if !point_in_poly([cx, cy], outer) {
        return false;
    }
    for (h, hb) in holes.iter().zip(hole_boxes) {
        if cx >= hb[0] && cx <= hb[2] && cy >= hb[1] && cy <= hb[3] && point_in_poly([cx, cy], h) {
            return false;
        }
    }
    true
}

/// Triangles of a simple polygon (CCW in, CCW out). `outer`/`holes`
/// are the pre-bridge contours the ear centroids are tested against.
/// Degenerate leftovers are dropped rather than looping forever.
fn earclip(poly: &[Pt], outer: &[Pt], holes: &[Vec<Pt>]) -> Vec<[usize; 3]> {
    // Cleaned working copy; `map` keeps the indices valid for `poly`
    // (cleaning and reversing must not shift them).
    let mut p = Vec::with_capacity(poly.len());
    let mut map = Vec::with_capacity(poly.len());
    for (i, &pt) in poly.iter().enumerate() {
        let dup = p.last().is_some_and(|&q: &Pt| (pt[0] - q[0]).abs() < 1e-9 && (pt[1] - q[1]).abs() < 1e-9);
        if !dup {
            p.push(pt);
            map.push(i);
        }
    }
    if p.len() > 1 {
        let (f, l) = (p[0], p[p.len() - 1]);
        if (f[0] - l[0]).abs() < 1e-9 && (f[1] - l[1]).abs() < 1e-9 {
            p.pop();
            map.pop();
        }
    }
    if p.len() < 3 {
        return Vec::new();
    }
    if area(&p) < 0.0 {
        p.reverse();
        map.reverse();
    }
    let hole_boxes: Vec<[f64; 4]> = holes.iter().map(|h| poly_bounds(h)).collect();
    let mut idx: Vec<usize> = (0..p.len()).collect();
    let mut tris = Vec::with_capacity(p.len().saturating_sub(2));
    // Backstop only (every pass removes a vertex or breaks): fixed up front,
    // since idx.len() shrinks as ears are cut.
    let limit = idx.len() * idx.len() + 10;
    let mut guard = 0;
    while idx.len() > 3 && guard < limit {
        guard += 1;
        let n = idx.len();
        // Flat vertices first (collinear runs also form while clipping):
        // dropping one is area-neutral.
        let mut flat = None;
        for i in 0..n {
            let prev = if i == 0 { n - 1 } else { i - 1 };
            let next = if i + 1 < n { i + 1 } else { 0 };
            let (a, b, c) = (p[idx[prev]], p[idx[i]], p[idx[next]]);
            let ab2 = (b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2);
            let bc2 = (c[0] - b[0]).powi(2) + (c[1] - b[1]).powi(2);
            if orient2(a, b, c).abs() <= 1e-9 * (ab2 + bc2).max(1.0) {
                flat = Some(i);
                break;
            }
        }
        if let Some(i) = flat {
            idx.remove(i);
            continue;
        }
        let mut cut = None;
        for i in 0..n {
            let prev = if i == 0 { n - 1 } else { i - 1 };
            let next = if i + 1 < n { i + 1 } else { 0 };
            let (a, b, c) = (p[idx[prev]], p[idx[i]], p[idx[next]]);
            if ear_ok([a, b, c], &p, &idx, outer, holes, &hole_boxes) {
                cut = Some(i);
                break;
            }
        }
        match cut {
            Some(i) => {
                let n = idx.len();
                let prev = if i == 0 { n - 1 } else { i - 1 };
                let next = if i + 1 < n { i + 1 } else { 0 };
                tris.push([map[idx[prev]], map[idx[i]], map[idx[next]]]);
                idx.remove(i);
            }
            None => break, // degenerate input: keep what we have
        }
    }
    if idx.len() == 3 {
        tris.push([map[idx[0]], map[idx[1]], map[idx[2]]]);
    }
    tris
}

// ---------------------------------------------------------------------------
// Mesh assembly. Glyph space (x right, y up) maps to X right, Z up, so the
// text stands facing the front view (-Y). Front cap at -depth/2, back cap
// at +depth/2, both CCW seen from the outside.
// ---------------------------------------------------------------------------

struct CachedPiece {
    /// Rings for wall extrusion: outer (CCW) followed by holes (CW), in glyph-local font units.
    rings: Vec<Vec<Pt>>,
    /// Triangulated cap vertices and triangle indices in glyph-local font units.
    merged: Vec<Pt>,
    tris: Vec<[usize; 3]>,
}

struct CachedGlyph {
    pieces: Vec<CachedPiece>,
    bounds: [f64; 4], // [x0, y0, x1, y1]
}

fn build_cached_glyph(f: &ttf_parser::Face<'static>, g: ttf_parser::GlyphId) -> Option<CachedGlyph> {
    let mut b = Contours { list: Vec::new() };
    f.outline_glyph(g, &mut b)?;
    let cs: Vec<Vec<Pt>> = b.list.into_iter().map(|c| clean(&c)).filter(|c| c.len() >= 3).collect();
    if cs.is_empty() {
        return None;
    }
    let mut x0 = f64::MAX;
    let mut y0 = f64::MAX;
    let mut x1 = f64::MIN;
    let mut y1 = f64::MIN;
    for c in &cs {
        for p in c {
            x0 = x0.min(p[0]);
            y0 = y0.min(p[1]);
            x1 = x1.max(p[0]);
            y1 = y1.max(p[1]);
        }
    }
    let mut pieces = Vec::new();
    for (outer, holes) in classify(cs) {
        let mut merged = outer.clone();
        for h in &holes {
            merged = bridge_hole(merged, h);
        }
        let tris: Vec<[usize; 3]> = earclip(&merged, &outer, &holes)
            .into_iter()
            .filter(|&[a, b, c]| orient2(merged[a], merged[b], merged[c]).abs() >= 1e-6)
            .collect();
        let mut rings = Vec::with_capacity(1 + holes.len());
        rings.push(outer);
        rings.extend(holes);
        pieces.push(CachedPiece { rings, merged, tris });
    }
    Some(CachedGlyph { pieces, bounds: [x0, y0, x1, y1] })
}

/// One placed glyph: its cache key plus the pen position.
struct Placed {
    gid: u16,
    ox: f64,
    oz: f64,
}

fn layout(text: &str) -> (Vec<Placed>, FastHashMap<u16, CachedGlyph>, f64, f64) {
    let f = face();
    let upm = f.units_per_em() as f64;
    let advance_y = (f.ascender() - f.descender() + f.line_gap()).max(1) as f64;
    let space_w = f.glyph_index(' ').and_then(|g| f.glyph_hor_advance(g)).unwrap_or(upm as u16) as f64;
    let mut cache: FastHashMap<u16, Option<CachedGlyph>> = fast_map_with_capacity(64);
    let mut glyphs = Vec::new();
    let mut y = 0.0;
    // First pass: place lines top to bottom, then center the block.
    let mut lines: Vec<Vec<Placed>> = Vec::new();
    for line in text.lines().take(128) {
        let mut row = Vec::new();
        let mut x = 0.0;
        for c in line.chars().take(MAX_CHARS) {
            if c == '\t' {
                x += space_w * 4.0;
                continue;
            }
            let Some(g) = f.glyph_index(c) else { continue };
            let w = f.glyph_hor_advance(g).unwrap_or(0) as f64;
            if !c.is_whitespace() {
                let entry = cache.entry(g.0).or_insert_with(|| build_cached_glyph(f, g));
                if entry.is_some() {
                    row.push(Placed { gid: g.0, ox: x, oz: y });
                }
            }
            x += w;
        }
        y -= advance_y;
        lines.push(row);
    }
    let mut ready: FastHashMap<u16, CachedGlyph> = fast_map_with_capacity(cache.len());
    for (k, v) in cache {
        if let Some(cg) = v {
            ready.insert(k, cg);
        }
    }
    // Horizontal centering per line from the cached ink bounds.
    let mut bounds: Option<[f64; 4]> = None;
    for row in lines.iter_mut() {
        let mut lo = f64::MAX;
        let mut hi = f64::MIN;
        for g in row.iter() {
            let gb = ready[&g.gid].bounds;
            lo = lo.min(g.ox + gb[0]);
            hi = hi.max(g.ox + gb[2]);
        }
        if lo <= hi {
            let shift = -(lo + hi) * 0.5;
            for g in row.iter_mut() {
                g.ox += shift;
            }
        }
        glyphs.append(row);
    }
    for g in &glyphs {
        let gb = ready[&g.gid].bounds;
        let (gx0, gy0, gx1, gy1) = (g.ox + gb[0], g.oz + gb[1], g.ox + gb[2], g.oz + gb[3]);
        bounds = Some(match bounds {
            Some([x0, y0, x1, y1]) => [x0.min(gx0), y0.min(gy0), x1.max(gx1), y1.max(gy1)],
            None => [gx0, gy0, gx1, gy1],
        });
    }
    let (cx, cy) = match bounds {
        Some([x0, y0, x1, y1]) => ((x0 + x1) * 0.5, (y0 + y1) * 0.5),
        None => (0.0, 0.0),
    };
    (glyphs, ready, cx, cy)
}

impl TextData {
    /// Clamped, renderable parameters.
    fn params(&self) -> (f32, f32) {
        (self.size.clamp(0.01, 100.0), self.depth.clamp(0.0, 100.0))
    }

    /// The extruded text mesh (flat shading: crisp caps).
    pub fn build_mesh(&self) -> Mesh {
        let mut m = Mesh { smooth: false, ..Default::default() };
        let (size, depth) = self.params();
        let (glyphs, cache, cx, cy) = layout(&self.text);
        if glyphs.is_empty() {
            return m;
        }
        let s = size as f64 / face().units_per_em() as f64;
        let inv_size = 1.0 / size;
        let d = depth as f64 * 0.5;
        let df = d as f32;
        // Position-deduplicated cap verts: bridge splices repeat vertices.
        let mut cap_idx: FastHashMap<[i64; 2], (u32, u32)> =
            fast_map_with_capacity(glyphs.len().saturating_mul(32));
        let mut cap_vert = |m: &mut Mesh, x: f64, y: f64, front: bool| -> u32 {
            let key = [(x * 1e6).round() as i64, (y * 1e6).round() as i64];
            let e = cap_idx.entry(key).or_insert_with(|| {
                let z = (s * (y - cy)) as f32;
                let x3 = (s * (x - cx)) as f32;
                let fi = m.verts.len() as u32;
                m.verts.push(glam::Vec3::new(x3, -df, z));
                let bi = m.verts.len() as u32;
                m.verts.push(glam::Vec3::new(x3, df, z));
                (fi, bi)
            });
            if front { e.0 } else { e.1 }
        };
        let cap_uv = |x: f64, y: f64| {
            glam::Vec2::new((s * (x - cx)) as f32 * inv_size, (s * (y - cy)) as f32 * inv_size)
        };
        let vd = 2.0 * df * inv_size;
        for g in &glyphs {
            let cg = &cache[&g.gid];
            for piece in &cg.pieces {
                for &[a, b, c] in &piece.tris {
                    let pa = [piece.merged[a][0] + g.ox, piece.merged[a][1] + g.oz];
                    let pb = [piece.merged[b][0] + g.ox, piece.merged[b][1] + g.oz];
                    let pc = [piece.merged[c][0] + g.ox, piece.merged[c][1] + g.oz];
                    let fa = cap_vert(&mut m, pa[0], pa[1], true);
                    let fb = cap_vert(&mut m, pb[0], pb[1], true);
                    let fc = cap_vert(&mut m, pc[0], pc[1], true);
                    // Cap UVs: the letter outline itself, one unit per text size.
                    let (ua, ub, uc) = (cap_uv(pa[0], pa[1]), cap_uv(pb[0], pb[1]), cap_uv(pc[0], pc[1]));
                    if fa != fb && fb != fc && fa != fc {
                        m.faces.push(vec![fa, fb, fc]);
                        m.uvs.push(vec![ua, ub, uc]);
                    }
                    if d > 0.0 {
                        let ba = cap_vert(&mut m, pa[0], pa[1], false);
                        let bb = cap_vert(&mut m, pb[0], pb[1], false);
                        let bc = cap_vert(&mut m, pc[0], pc[1], false);
                        if ba != bb && bb != bc && ba != bc {
                            m.faces.push(vec![ba, bc, bb]);
                            m.uvs.push(vec![ua, uc, ub]);
                        }
                    }
                }
                // Walls around every contour (outers CCW, holes CW).
                if d > 0.0 {
                    for ring in &piece.rings {
                        let rlen = ring.len();
                        let base = m.verts.len() as u32;
                        m.verts.reserve(rlen * 2);
                        m.faces.reserve(rlen);
                        m.uvs.reserve(rlen);
                        for q in ring {
                            let x3 = (s * (q[0] + g.ox - cx)) as f32;
                            let z3 = (s * (q[1] + g.oz - cy)) as f32;
                            m.verts.push(glam::Vec3::new(x3, -df, z3));
                            m.verts.push(glam::Vec3::new(x3, df, z3));
                        }
                        // Wall UVs: U runs along the outline, V across the depth.
                        let mut run = 0.0f32;
                        for i in 0..rlen {
                            let j = if i + 1 < rlen { i + 1 } else { 0 };
                            let i2 = base + 2 * i as u32;
                            let j2 = base + 2 * j as u32;
                            m.faces.push(vec![i2, i2 + 1, j2 + 1, j2]);
                            let (vi, vj) = (m.verts[i2 as usize], m.verts[j2 as usize]);
                            let next = run + vi.distance(vj) * inv_size;
                            m.uvs.push(vec![
                                glam::Vec2::new(run, 0.0),
                                glam::Vec2::new(run, vd),
                                glam::Vec2::new(next, vd),
                                glam::Vec2::new(next, 0.0),
                            ]);
                            run = next;
                        }
                    }
                }
            }
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(t: &str) -> TextData {
        TextData { text: t.into(), size: 1.0, depth: 0.2 }
    }

    /// Signed volume (positive when every face points outward).
    fn signed_volume(m: &Mesh) -> f32 {
        m.triangles()
            .map(|[a, b, c]| {
                let (a, b, c) = (m.verts[a as usize], m.verts[b as usize], m.verts[c as usize]);
                a.dot(b.cross(c)) / 6.0
            })
            .sum()
    }

    #[test]
    fn text_has_uvs() {
        for d in [data("Hola ¡8!"), TextData { depth: 0.0, ..data("ABC") }] {
            let m = d.build_mesh();
            assert!(!m.faces.is_empty());
            assert!(m.has_uvs());
            assert!(m.uvs.iter().flatten().all(|u| u.is_finite()));
        }
    }

    #[test]
    fn font_has_latin() {
        let f = face();
        for c in "AaÑñáé¿¡0123".chars() {
            assert!(f.glyph_index(c).is_some(), "missing {c}");
        }
        assert!(missing_glyphs("Hello, world! ¿Qué tal? 123").is_empty());
        assert_eq!(missing_glyphs("A∿B"), vec!['∿']);
    }

    #[test]
    fn earclip_matches_area() {
        // A square with a square hole: triangulated area = outer - hole.
        let outer = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let hole = vec![[3.0, 3.0], [3.0, 7.0], [7.0, 7.0], [7.0, 3.0]];
        let outer2 = outer.clone();
        let merged = bridge_hole(outer, &hole);
        let area_tri: f64 = earclip(&merged, &outer2, &[hole]).iter().map(|[a, b, c]| orient2(merged[*a], merged[*b], merged[*c]).abs() * 0.5).sum();
        assert!((area_tri - 84.0).abs() < 1e-6, "area {area_tri}");
    }

    #[test]
    fn glyphs_with_holes_triangulate() {
        // Area of the caps of one flat glyph = ink area (outer - holes).
        for g in ["A", "o", "B", "e", "g", "%", "8", "&", "Q"] {
            let t = TextData { text: g.into(), size: 1.0, depth: 0.0 };
            let m = t.build_mesh();
            assert!(!m.faces.is_empty(), "{g} has no faces");
            let (upm, f) = (face().units_per_em() as f64, face());
            let gid = f.glyph_index(g.chars().next().unwrap()).unwrap();
            let mut b = Contours { list: Vec::new() };
            f.outline_glyph(gid, &mut b);
            let mut ink = 0.0;
            for (o, hs) in classify(b.list) {
                ink += area(&o);
                for h in hs {
                    ink -= area(&h).abs();
                }
            }
            ink = ink / upm / upm; // em²
            let got: f32 = m.triangles().map(|[a, b, c]| (m.verts[b as usize] - m.verts[a as usize]).cross(m.verts[c as usize] - m.verts[a as usize]).length() * 0.5).sum();
            assert!((got as f64 - ink).abs() / ink < 0.02, "{g}: mesh area {got} vs ink {ink}");
        }
    }

    #[test]
    fn extruded_text_is_a_solid() {
        // Closed solids have positive volume ≈ ink area × depth.
        for g in ["Hello", "Ag", "o", "i", "B%8", "¿Qué?"] {
            let m = data(g).build_mesh();
            let v = signed_volume(&m);
            assert!(v > 0.0, "{g}: volume {v}");
        }
        let flat = TextData { depth: 0.0, ..data("Hi") }.build_mesh();
        let v = signed_volume(&data("Hi").build_mesh());
        let ink: f32 = flat.triangles().map(|[a, b, c]| (flat.verts[b as usize] - flat.verts[a as usize]).cross(flat.verts[c as usize] - flat.verts[a as usize]).length() * 0.5).sum();
        assert!((v - ink * 0.2).abs() / (ink * 0.2) < 0.05, "volume {v} vs ink×depth {}", ink * 0.2);
    }

    #[test]
    fn text_is_centered_and_upright() {
        let m = data("Hi").build_mesh();
        let (lo, hi) = m.bounds().unwrap();
        let c = (lo + hi) * 0.5;
        assert!(c.x.abs() < 0.05 && c.z.abs() < 0.15, "center {c:?}");
        assert!(hi.z - lo.z > 0.3, "cap height too small");
        assert!(hi.y - lo.y - 0.2 < 1e-4, "depth wrong: {}", hi.y - lo.y);
        // Multiline stacks downward.
        let m2 = data("A\nB").build_mesh();
        let (lo2, hi2) = m2.bounds().unwrap();
        assert!(hi2.z - lo2.z > hi.z - lo.z + 0.3, "lines overlap");
    }

    #[test]
    fn degenerate_text_is_empty() {
        assert!(data("").build_mesh().faces.is_empty());
        assert!(data("   ").build_mesh().faces.is_empty());
        assert!(data("∿∑").build_mesh().faces.is_empty());
        let mut t = data("ok");
        t.size = -3.0;
        t.depth = -1.0;
        assert!(!t.build_mesh().faces.is_empty());
    }

    #[test]
    fn long_text_is_bounded() {
        let t = data(&"Hello world. ".repeat(200));
        let m = t.build_mesh();
        assert!(m.tri_count() < 120_000, "{} tris", m.tri_count());
    }
}
