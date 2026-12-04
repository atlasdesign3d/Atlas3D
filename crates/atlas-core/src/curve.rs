//! Curve objects: a smooth tube through control points (cables, tails,
//! hoses, pipes, ropes...). Ported from the Unity version
//! (`AtlasApp.CurveObject.cs`).
//!
//! A curve is non-destructive: the tube mesh is regenerated from the
//! parameters below and then passed through the modifier stack like any
//! mesh. Faces are counter-clockwise seen from the outside, like the
//! rest of the app (the Unity version uses the opposite winding).

use crate::mesh::Mesh;
use glam::{FloatExt, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// How the tube passes through the control points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CurveKind {
    /// Smooth curve through every point. Named after the "Bezier Curve"
    /// preset (and Blender's smooth splines); implemented as a Catmull-Rom
    /// spline like the Unity version, since it passes exactly through the
    /// control points with no handles to manage.
    #[default]
    Bezier,
    /// Straight segments between the points.
    Poly,
}

/// The starting shapes in the Add menu (mirrors `Primitive`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CurvePreset {
    Bezier,
    Path,
    Circle,
}

impl CurvePreset {
    pub const ALL: [CurvePreset; 3] = [CurvePreset::Bezier, CurvePreset::Path, CurvePreset::Circle];

    /// English name (also the translation key).
    pub fn name(self) -> &'static str {
        match self {
            CurvePreset::Bezier => "Bezier Curve",
            CurvePreset::Path => "Path",
            CurvePreset::Circle => "Circle Curve",
        }
    }

    pub fn build(self) -> CurveData {
        match self {
            CurvePreset::Bezier => CurveData::bezier(),
            CurvePreset::Path => CurveData::path(),
            CurvePreset::Circle => CurveData::circle(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurveData {
    pub kind: CurveKind,
    /// Control points in object space (at least 2 to make a tube).
    #[serde(default = "default_points")]
    pub points: Vec<Vec3>,
    #[serde(default = "default_radius")]
    pub radius: f32,
    /// Vertices around the tube.
    #[serde(default = "default_sides")]
    pub sides: u32,
    #[serde(default)]
    pub closed: bool,
    /// Thin ends, like a tail or a strand of hair (open curves only).
    #[serde(default)]
    pub taper: bool,
    /// Tube segments between two control points.
    #[serde(default = "default_resolution")]
    pub resolution: u32,
}

fn default_points() -> Vec<Vec3> {
    CurveData::bezier().points
}
fn default_radius() -> f32 {
    0.05
}
fn default_sides() -> u32 {
    8
}
fn default_resolution() -> u32 {
    12
}

impl Default for CurveData {
    fn default() -> Self {
        Self::bezier()
    }
}

impl CurveData {
    /// S-shaped smooth curve (the Unity defaults).
    pub fn bezier() -> Self {
        Self {
            kind: CurveKind::Bezier,
            points: vec![
                Vec3::new(-1.0, 0.0, 0.0),
                Vec3::new(-0.35, 0.6, 0.2),
                Vec3::new(0.35, -0.2, -0.2),
                Vec3::new(1.0, 0.4, 0.0),
            ],
            radius: default_radius(),
            sides: default_sides(),
            closed: false,
            taper: false,
            resolution: default_resolution(),
        }
    }

    /// Straight path along X.
    pub fn path() -> Self {
        Self {
            kind: CurveKind::Poly,
            points: vec![Vec3::new(-2.0, 0.0, 0.0), Vec3::new(2.0, 0.0, 0.0)],
            ..Self::bezier()
        }
    }

    /// Closed ring of radius 1 in the ground plane.
    pub fn circle() -> Self {
        let n = 8;
        let points = (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * TAU;
                Vec3::new(a.cos(), a.sin(), 0.0)
            })
            .collect();
        Self { kind: CurveKind::Bezier, points, closed: true, ..Self::bezier() }
    }

    pub fn is_path(&self) -> bool {
        self.kind == CurveKind::Poly
    }
}

/// Point on the curve through `p`, segment `i`, `t` in 0..1.
/// Catmull-Rom like the Unity version, or linear for paths.
pub fn curve_at(p: &[Vec3], poly: bool, closed: bool, i: usize, t: f32) -> Vec3 {
    let n = p.len();
    if n == 0 {
        return Vec3::ZERO;
    }
    if n == 1 || poly {
        let a = p[i.min(n - 1)];
        let b = if closed { p[(i + 1) % n] } else { p[(i + 1).min(n - 1)] };
        return a.lerp(b, t);
    }
    let at = |k: isize| {
        if closed {
            p[k.rem_euclid(n as isize) as usize]
        } else {
            p[k.clamp(0, n as isize - 1) as usize]
        }
    };
    let (p0, p1, p2, p3) = (at(i as isize - 1), at(i as isize), at(i as isize + 1), at(i as isize + 2));
    let (t2, t3) = (t * t, t * t * t);
    0.5 * (2.0 * p1
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

impl CurveData {
    /// Points along the center of the tube (the guide drawn in Edit Mode).
    pub fn centerline(&self) -> Vec<Vec3> {
        let n = self.points.len();
        if n < 2 {
            return self.points.clone();
        }
        let per = self.resolution.clamp(1, 64) as usize;
        let spans = if self.closed { n } else { n - 1 };
        let poly = self.is_path();
        let mut out = Vec::with_capacity(spans * per + 1);
        for s in 0..spans {
            for k in 0..per {
                out.push(curve_at(&self.points, poly, self.closed, s, k as f32 / per as f32));
            }
        }
        out.push(if self.closed { out[0] } else { self.points[n - 1] });
        out
    }

    /// Insert a point on the curve after control point `at` (like the Unity
    /// version: on the curve itself when it falls between points, else
    /// continuing the last segment). Returns the new point index.
    pub fn insert_point(&mut self, at: usize) -> usize {
        let n = self.points.len();
        if n < 2 {
            while self.points.len() < 2 {
                self.points.push(Vec3::ZERO);
            }
            return self.points.len() - 1;
        }
        let at = at.min(n - 1);
        let poly = self.is_path();
        let (pos, np) = if at + 1 < n {
            (at + 1, curve_at(&self.points, poly, self.closed, at, 0.5))
        } else if self.closed {
            (n, curve_at(&self.points, poly, true, at, 0.5))
        } else {
            (n, self.points[n - 1] + (self.points[n - 1] - self.points[n - 2]))
        };
        self.points.insert(pos, np);
        pos
    }

    /// The tube along the curve (port of Unity's `BuildCurveMesh`, with
    /// counter-clockwise winding). Open ends get a lid.
    pub fn build_mesh(&self) -> Mesh {
        let mut m = Mesh { smooth: true, ..Default::default() };
        let n = self.points.len().min(512);
        if n < 2 {
            return m;
        }
        let pts = &self.points[..n];
        let sides = self.sides.clamp(3, 32) as usize;
        let radius = self.radius.max(0.0005);
        let spans = if self.closed { n } else { n - 1 };
        // Bound the output so a huge resolution cannot freeze the app.
        let mut per = self.resolution.clamp(1, 64) as usize;
        per = per.min((262_144 / (sides * spans)).max(1));
        let poly = self.is_path();
        let mut path = Vec::with_capacity(spans * per + 1);
        for s in 0..spans {
            for k in 0..per {
                path.push(curve_at(pts, poly, self.closed, s, k as f32 / per as f32));
            }
        }
        path.push(if self.closed { path[0] } else { pts[n - 1] });
        let rings = path.len();
        // Tangents (central differences).
        let mut tang = Vec::with_capacity(rings);
        for i in 0..rings {
            let (a, b) = if self.closed && (i == 0 || i == rings - 1) {
                (path[rings - 2], path[1])
            } else {
                (path[i.saturating_sub(1)], path[(i + 1).min(rings - 1)])
            };
            tang.push((b - a).normalize_or(Vec3::X));
        }
        // Parallel-transport frames (no sudden twists).
        let mut nrm = Vec::with_capacity(rings);
        let up = if tang[0].z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
        nrm.push(tang[0].cross(up).normalize_or(Vec3::Y));
        for i in 1..rings {
            let v = nrm[i - 1] - tang[i] * nrm[i - 1].dot(tang[i]);
            nrm.push(v.normalize_or(nrm[i - 1]));
        }
        // Precompute unit circle (cos, sin) once for all rings and lids.
        let inv_sides = 1.0 / sides as f32;
        let mut ring_cs = Vec::with_capacity(sides);
        for s in 0..sides {
            let (sn, cs) = (s as f32 * inv_sides * TAU).sin_cos();
            ring_cs.push((cs, sn));
        }
        let lid_verts = if self.closed { 0 } else { 2 };
        let lid_faces = if self.closed { 0 } else { 2 * sides };
        m.verts.reserve(rings * sides + lid_verts);
        m.faces.reserve((rings - 1) * sides + lid_faces);
        m.uvs.reserve((rings - 1) * sides + lid_faces);

        for (i, &c) in path.iter().enumerate() {
            let bi = tang[i].cross(nrm[i]);
            let mut r = radius;
            if self.taper && !self.closed {
                let u = (i as f32 / (rings - 1) as f32 * std::f32::consts::PI).sin() * 0.85 + 0.15;
                r *= 0.15f32.lerp(1.0, u);
            }
            let nr = nrm[i] * r;
            let br = bi * r;
            for &(cs, sn) in &ring_cs {
                m.verts.push(c + nr * cs + br * sn);
            }
        }
        // UVs: U goes around the tube (0..1), V along it in units of the
        // circumference, so a square texture keeps its proportions.
        let inv_circ = 1.0 / (TAU * radius);
        let mut along = vec![0.0f32; rings];
        for i in 1..rings {
            along[i] = along[i - 1] + path[i].distance(path[i - 1]) * inv_circ;
        }
        for i in 0..rings - 1 {
            let row0 = (i * sides) as u32;
            let row1 = ((i + 1) * sides) as u32;
            let (v0, v1) = (along[i], along[i + 1]);
            for s in 0..sides {
                let t = if s + 1 < sides { s + 1 } else { 0 };
                let su = s as u32;
                let tu = t as u32;
                m.faces.push(vec![row0 + su, row0 + tu, row1 + tu, row1 + su]);
                let (u0, u1) = (s as f32 * inv_sides, (s + 1) as f32 * inv_sides);
                m.uvs.push(vec![
                    Vec2::new(u0, v0),
                    Vec2::new(u1, v0),
                    Vec2::new(u1, v1),
                    Vec2::new(u0, v1),
                ]);
            }
        }
        if !self.closed {
            // Lids: fans over the shared ring verts.
            let mid = Vec2::splat(0.5);
            for (ring, flip) in [(0, true), (rings - 1, false)] {
                let c = path[ring];
                m.verts.push(c);
                let ci = m.verts.len() as u32 - 1;
                let disc = |k: usize| {
                    let (cs, sn) = ring_cs[k % sides];
                    Vec2::new(0.5 + 0.5 * cs, 0.5 + 0.5 * sn)
                };
                for s in 0..sides {
                    let next = if s + 1 < sides { s + 1 } else { 0 };
                    let (a, b) = ((ring * sides + s) as u32, (ring * sides + next) as u32);
                    if flip {
                        m.faces.push(vec![ci, b, a]);
                        m.uvs.push(vec![mid, disc(next), disc(s)]);
                    } else {
                        m.faces.push(vec![ci, a, b]);
                        m.uvs.push(vec![mid, disc(s), disc(next)]);
                    }
                }
            }
        }
        m
    }
}

/// Signed volume (positive when faces point outward).
#[cfg(test)]
fn signed_volume(m: &Mesh) -> f32 {
    m.triangles()
        .map(|[a, b, c]| {
            let (a, b, c) = (m.verts[a as usize], m.verts[b as usize], m.verts[c as usize]);
            a.dot(b.cross(c)) / 6.0
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tube_counts() {
        // Open tube: rings x sides quads + 2 lid fans.
        let c = CurveData { points: vec![Vec3::ZERO, Vec3::X, Vec3::X * 2.0], resolution: 4, sides: 6, ..CurveData::bezier() };
        let m = c.build_mesh();
        assert_eq!(m.verts.len(), 9 * 6 + 2);
        assert_eq!(m.faces.len(), 8 * 6 + 12);
        assert!(m.smooth);
    }

    #[test]
    fn tube_volume_positive() {
        // A closed ring and a capped open tube are solids: outward winding.
        let ring = CurveData::circle();
        assert!(signed_volume(&ring.build_mesh()) > 0.0);
        let open = CurveData::bezier();
        assert!(signed_volume(&open.build_mesh()) > 0.0);
    }

    #[test]
    fn catmull_rom_passes_through_points() {
        let c = CurveData::bezier();
        for (i, p) in c.points.iter().enumerate() {
            let last = i == c.points.len() - 1;
            let got = curve_at(&c.points, false, false, if last { i - 1 } else { i }, if last { 1.0 } else { 0.0 });
            assert!(got.distance(*p) < 1e-5, "span {i} misses its point");
        }
    }

    #[test]
    fn poly_is_straight() {
        let p = CurveData::path();
        let mid = curve_at(&p.points, true, false, 0, 0.5);
        assert_eq!(mid, Vec3::ZERO);
        assert!(signed_volume(&p.build_mesh()) > 0.0);
    }

    #[test]
    fn taper_thins_the_ends() {
        let mut c = CurveData::path();
        c.taper = true;
        c.resolution = 8;
        let m = c.build_mesh();
        let first = m.verts[0].distance(c.points[0]);
        let mid_ring = m.verts.len() / 2 / c.sides as usize * c.sides as usize;
        let mid = m.verts[mid_ring].distance(Vec3::ZERO);
        assert!(first < mid * 0.5, "ends are not thinner: {first} vs {mid}");
    }

    #[test]
    fn insert_point_stays_on_curve() {
        let before = CurveData::bezier().centerline();
        let mut c = CurveData::bezier();
        let at = c.insert_point(1);
        assert_eq!(at, 2);
        assert_eq!(c.points.len(), 5);
        // The new point lies on the old curve.
        let np = c.points[2];
        let d = before.iter().map(|p| p.distance(np)).fold(f32::MAX, f32::min);
        assert!(d < 1e-4, "new point is off the curve by {d}");
        // Appending extends the last segment.
        let at = c.insert_point(99);
        assert_eq!(at, c.points.len() - 1);
    }

    #[test]
    fn degenerate_is_empty() {
        let mut c = CurveData::bezier();
        c.points.clear();
        assert!(c.build_mesh().faces.is_empty());
        c.points = vec![Vec3::ZERO];
        assert!(c.build_mesh().faces.is_empty());
    }

    #[test]
    fn huge_inputs_are_bounded() {
        let mut c = CurveData::circle();
        c.resolution = 10_000;
        c.sides = 10_000;
        let m = c.build_mesh();
        assert!(m.verts.len() < 300_000, "{} verts", m.verts.len());
    }

    #[test]
    fn tube_has_uvs() {
        for c in [CurveData::bezier(), CurveData::circle()] {
            let m = c.build_mesh();
            assert!(m.has_uvs());
            assert!(m.uvs.iter().flatten().all(|u| u.is_finite()));
        }
    }
}
