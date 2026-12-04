//! Parametric shapes with post-creation editable geometry.
//!
//! Port of Unity's `ShapeGen.cs` and `AtlasApp.Geometry.cs`:
//! spheres (lathe, ico, cube-sphere), cylinders, cones, capsules, pyramids,
//! tori, planes, and cubes (with R-Cube rounding).
//! Supports radial deformation (ribs/grooves), twist, holes (checker grid),
//! lathe profile generation, and quads/triangles topology.

use crate::mesh::{fast_map_with_capacity, FastHashMap, Mesh};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShapeKind {
    Sphere,
    Cylinder,
    Cone,
    Capsule,
    Pyramid,
    Torus,
    Plane,
    Cube,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 8] = [
        ShapeKind::Sphere,
        ShapeKind::Cylinder,
        ShapeKind::Cone,
        ShapeKind::Capsule,
        ShapeKind::Pyramid,
        ShapeKind::Torus,
        ShapeKind::Plane,
        ShapeKind::Cube,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ShapeKind::Sphere => "Sphere",
            ShapeKind::Cylinder => "Cylinder",
            ShapeKind::Cone => "Cone",
            ShapeKind::Capsule => "Capsule",
            ShapeKind::Pyramid => "Pyramid",
            ShapeKind::Torus => "Torus",
            ShapeKind::Plane => "Plane",
            ShapeKind::Cube => "Cube",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            ShapeKind::Sphere => "⚪",
            ShapeKind::Cylinder => "▮",
            ShapeKind::Cone => "▲",
            ShapeKind::Capsule => "💊",
            ShapeKind::Pyramid => "△",
            ShapeKind::Torus => "◎",
            ShapeKind::Plane => "▱",
            ShapeKind::Cube => "⬛",
        }
    }

    pub fn default_seg(self) -> u32 {
        match self {
            ShapeKind::Cone => 40,
            ShapeKind::Torus => 48,
            ShapeKind::Pyramid => 4,
            ShapeKind::Plane => 10,
            ShapeKind::Cube => 1,
            _ => 24,
        }
    }

    pub fn default_rings(self) -> u32 {
        match self {
            ShapeKind::Sphere => 16,
            ShapeKind::Capsule => 8,
            ShapeKind::Torus => 20,
            ShapeKind::Plane => 10,
            ShapeKind::Cube => 1,
            _ => 1,
        }
    }

    pub fn has_rings(self) -> bool {
        self != ShapeKind::Cube
    }

    pub fn has_height(self) -> bool {
        matches!(self, ShapeKind::Cylinder | ShapeKind::Cone | ShapeKind::Pyramid | ShapeKind::Capsule)
    }

    pub fn has_top(self) -> bool {
        matches!(self, ShapeKind::Cylinder | ShapeKind::Cone | ShapeKind::Pyramid)
    }

    pub fn has_rcube(self) -> bool {
        matches!(self, ShapeKind::Sphere | ShapeKind::Cube)
    }

    pub fn default_height(self) -> f32 {
        match self {
            ShapeKind::Cylinder | ShapeKind::Capsule => 2.0,
            ShapeKind::Cone | ShapeKind::Pyramid => 1.0,
            _ => 0.0,
        }
    }
}

fn yes() -> bool {
    true
}

fn default_radius() -> f32 {
    1.0
}

fn default_waves() -> u32 {
    6
}

fn default_axis() -> usize {
    2 // Z-up by default in Atlas 3D
}

fn default_round() -> f32 {
    0.15
}

fn default_neg_one() -> f32 {
    -1.0
}

/// Parameters for parametric geometry creation and interactive editing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GeoParams {
    #[serde(default = "yes")]
    pub on: bool,
    pub kind: ShapeKind,
    #[serde(default)]
    pub seg: u32,
    #[serde(default)]
    pub rings: u32,
    #[serde(default = "default_radius")]
    pub radius: f32,
    #[serde(default)]
    pub deform: f32,
    #[serde(default = "default_waves")]
    pub waves: u32,
    #[serde(default)]
    pub sink: bool,
    #[serde(default = "default_axis")]
    pub axis: usize,
    #[serde(default = "yes")]
    pub mirror: bool,
    #[serde(default)]
    pub twist: f32,
    #[serde(default)]
    pub holes: bool,
    /// Topology: 0 = quads, 1 = triangles, 2 = R-Cube / round.
    #[serde(default)]
    pub topo: u32,
    #[serde(default = "default_round")]
    pub round: f32,
    #[serde(default)]
    pub height: f32,
    #[serde(default = "default_neg_one")]
    pub radius2: f32,
}

impl GeoParams {
    pub fn new(kind: ShapeKind) -> Self {
        Self {
            on: true,
            kind,
            seg: 0,
            rings: 0,
            radius: 1.0,
            deform: 0.0,
            waves: 6,
            sink: false,
            axis: 2,
            mirror: true,
            twist: 0.0,
            holes: false,
            topo: 0,
            round: 0.15,
            height: 0.0,
            radius2: -1.0,
        }
    }

    pub fn effective_seg(&self) -> u32 {
        if self.seg > 0 {
            self.seg
        } else {
            self.kind.default_seg()
        }
    }

    pub fn effective_rings(&self) -> u32 {
        if self.rings > 0 {
            self.rings
        } else {
            self.kind.default_rings()
        }
    }

    pub fn effective_radius(&self) -> f32 {
        0.5 * self.radius.clamp(0.02, 40.0)
    }

    pub fn effective_top(&self) -> f32 {
        if self.radius2 >= 0.0 {
            0.5 * self.radius2.clamp(0.0, 40.0)
        } else if self.kind == ShapeKind::Cylinder {
            self.effective_radius()
        } else {
            0.0
        }
    }

    pub fn effective_height(&self) -> f32 {
        if self.height > 0.0 {
            self.height.clamp(0.01, 100.0)
        } else {
            self.kind.default_height()
        }
    }

    pub fn build_mesh(&self) -> Mesh {
        build_mesh(self.kind, self)
    }
}

#[derive(Clone)]
struct Poly {
    p: Vec<Vec3>,
    uv: Vec<Vec2>,
    cell: usize,
}

/// Builds a `Mesh` from the given kind and parameters.
pub fn build_mesh(kind: ShapeKind, g: &GeoParams) -> Mesh {
    let polys = generate_polys(kind, g);
    let smooth = matches!(kind, ShapeKind::Sphere | ShapeKind::Capsule | ShapeKind::Torus)
        || (kind == ShapeKind::Cube && g.topo == 2);
    mesh_from_polys(polys, smooth)
}

fn generate_polys(kind: ShapeKind, g: &GeoParams) -> Vec<Poly> {
    let seg = g.effective_seg();
    let rings = g.effective_rings();
    let tri = g.topo == 1;
    let r = g.effective_radius();
    let r2 = g.effective_top();
    let h = g.effective_height();

    let mut polys = Vec::new();
    match kind {
        ShapeKind::Sphere => {
            if g.topo == 1 {
                ico_sphere_polys(&mut polys, (rings / 6).min(5));
            } else if g.topo == 2 {
                cube_shape(&mut polys, (seg / 4).max(1), 0.0, true);
            } else {
                lathe(&mut polys, &sphere_profile(rings.max(2)), seg.max(3), 0.0, false);
            }
        }
        ShapeKind::Cylinder => {
            lathe(&mut polys, &tube_profile(-h * 0.5, h * 0.5, r, r2, rings.max(1)), seg.max(3), 0.0, tri);
        }
        ShapeKind::Cone => {
            lathe(&mut polys, &tube_profile(-h * 0.5, h * 0.5, r, r2, rings.max(1)), seg.max(3), 0.0, tri);
        }
        ShapeKind::Pyramid => {
            let r_diag = r * std::f32::consts::SQRT_2;
            let r2_diag = r2 * std::f32::consts::SQRT_2;
            lathe(&mut polys, &tube_profile(-h * 0.5, h * 0.5, r_diag, r2_diag, rings.max(1)), seg.max(3), 45.0, tri);
        }
        ShapeKind::Capsule => {
            lathe(&mut polys, &capsule_profile(rings.max(1), r, h), seg.max(3), 0.0, tri);
        }
        ShapeKind::Torus => {
            torus_polys(&mut polys, seg.max(3), rings.max(3), r, (r * 0.34).clamp(0.01, 10.0), tri);
        }
        ShapeKind::Plane => {
            plane_grid(&mut polys, seg.max(1), rings.max(1), 2.0 * r, tri);
        }
        ShapeKind::Cube => {
            let round = if g.topo == 2 { g.round.clamp(0.01, 0.5) } else { 0.0 };
            cube_shape(&mut polys, seg.max(1), round, false);
            if tri {
                polys = split_quads(polys, true);
            }
        }
    }

    if g.holes {
        polys.retain(|poly| (poly.cell & 1) == 0);
    }

    deform(&mut polys, g, matches!(kind, ShapeKind::Sphere | ShapeKind::Cube));
    polys
}

// ---------------------------------------------------------------------------
// Profiles and builders (Z-up coordinate system)

fn sphere_profile(rings: u32) -> Vec<Vec3> {
    let mut prof = Vec::with_capacity(rings as usize + 1);
    for j in 0..=rings {
        let t = j as f32 / rings as f32;
        let a = PI * t;
        prof.push(Vec3::new(a.sin() * 0.5, -a.cos() * 0.5, t));
    }
    prof
}

fn tube_profile(z0: f32, z1: f32, r0: f32, r1: f32, rings: u32) -> Vec<Vec3> {
    let mut prof = Vec::with_capacity(rings as usize + 3);
    prof.push(Vec3::new(0.0, z0, 0.0));
    for j in 0..=rings {
        let t = j as f32 / rings as f32;
        let r = r0 + (r1 - r0) * t;
        let z = z0 + (z1 - z0) * t;
        prof.push(Vec3::new(r, z, 0.1 + 0.8 * t));
    }
    if r1 > 0.0 {
        prof.push(Vec3::new(0.0, z1, 1.0));
    }
    prof
}

fn capsule_profile(rings: u32, r: f32, h: f32) -> Vec<Vec3> {
    let mut prof = Vec::new();
    let hr = rings.max(2);
    let c = (h * 0.5 - r).max(0.0);
    for j in 0..=hr {
        let a = PI * 0.5 * (j as f32 / hr as f32);
        prof.push(Vec3::new(a.sin() * r, -c - a.cos() * r, 0.25 * (j as f32 / hr as f32)));
    }
    let start_top = if c > 1e-5 { 0 } else { 1 };
    for j in start_top..=hr {
        let a = PI * 0.5 * (j as f32 / hr as f32);
        prof.push(Vec3::new(a.cos() * r, c + a.sin() * r, 0.75 + 0.25 * (j as f32 / hr as f32)));
    }
    prof
}

#[inline]
fn ring_point(prof: Vec3, t: f32, a0: f32) -> Vec3 {
    let (s, c) = (a0 + t * TAU).sin_cos();
    Vec3::new(c * prof.x, s * prof.x, prof.y)
}

fn lathe(polys: &mut Vec<Poly>, prof: &[Vec3], seg: u32, start_deg: f32, tri: bool) {
    let a0 = start_deg.to_radians();
    let inv_seg = 1.0 / seg as f32;
    let seg_u = seg as usize;
    // Precompute unit circle (cos, sin) for unshifted and half-shifted rings.
    let mut cs0 = Vec::with_capacity(seg_u + 1);
    let mut cs1 = Vec::with_capacity(seg_u + 1);
    for i in 0..=seg {
        let (s0, c0) = (a0 + i as f32 * inv_seg * TAU).sin_cos();
        cs0.push((c0, s0));
        if tri {
            let (s1, c1) = (a0 + (i as f32 + 0.5) * inv_seg * TAU).sin_cos();
            cs1.push((c1, s1));
        }
    }
    polys.reserve((prof.len().saturating_sub(1)) * seg_u * if tri { 2 } else { 1 });

    for j in 0..prof.len() - 1 {
        let p0 = prof[j];
        let p1 = prof[j + 1];
        let shift0 = tri && (j & 1) == 1;
        let shift1 = tri && ((j + 1) & 1) == 1;
        let o0 = if shift0 { 0.5 } else { 0.0 };
        let o1 = if shift1 { 0.5 } else { 0.0 };
        let bottom = p0.x < 1e-6;
        let top = p1.x < 1e-6;
        if bottom && top {
            continue;
        }

        let flat = (p0.y - p1.y).abs() < 1e-6;
        if flat && (bottom || top) {
            let mut ring = Vec::with_capacity(seg_u);
            let mut ru = Vec::with_capacity(seg_u);
            let rp = if bottom { p1 } else { p0 };
            let ro = if bottom { o1 } else { o0 };
            let rr = rp.x.max(1e-5);
            let inv_2rr = 1.0 / (2.0 * rr);
            for k in 0..seg {
                // If bottom lid (normal -Z), order clockwise: seg - 1 - k.
                let q = if bottom { seg - 1 - k } else { k };
                let p = ring_point(rp, (q as f32 + ro) * inv_seg, a0);
                ru.push(Vec2::new(0.5 + p.x * inv_2rr, 0.5 + p.y * inv_2rr));
                ring.push(p);
            }
            polys.push(Poly { p: ring, uv: ru, cell: 0 });
            continue;
        }

        let r0_cs = if shift0 { &cs1 } else { &cs0 };
        let r1_cs = if shift1 { &cs1 } else { &cs0 };

        for i in 0..seg {
            let iu = i as usize;
            let u_a = (i as f32 + o0) * inv_seg;
            let u_b = (i as f32 + 1.0 + o0) * inv_seg;
            let u_c = (i as f32 + 1.0 + o1) * inv_seg;
            let u_d = (i as f32 + o1) * inv_seg;

            let (ca, sa) = r0_cs[iu];
            let (cb, sb) = r0_cs[iu + 1];
            let (cc, sc) = r1_cs[iu + 1];
            let (cd, sd) = r1_cs[iu];
            let pt_a = Vec3::new(ca * p0.x, sa * p0.x, p0.y);
            let pt_b = Vec3::new(cb * p0.x, sb * p0.x, p0.y);
            let pt_c = Vec3::new(cc * p1.x, sc * p1.x, p1.y);
            let pt_d = Vec3::new(cd * p1.x, sd * p1.x, p1.y);

            let uv_a = Vec2::new(u_a, p0.z);
            let uv_b = Vec2::new(u_b, p0.z);
            let uv_c = Vec2::new(u_c, p1.z);
            let uv_d = Vec2::new(u_d, p1.z);
            let cell = (i + j as u32) as usize;

            if bottom {
                polys.push(Poly { p: vec![pt_a, pt_c, pt_d], uv: vec![uv_a, uv_c, uv_d], cell });
            } else if top {
                polys.push(Poly { p: vec![pt_a, pt_b, pt_c], uv: vec![uv_a, uv_b, uv_c], cell });
            } else if tri {
                if shift0 {
                    polys.push(Poly { p: vec![pt_a, pt_b, pt_c], uv: vec![uv_a, uv_b, uv_c], cell });
                    polys.push(Poly { p: vec![pt_a, pt_c, pt_d], uv: vec![uv_a, uv_c, uv_d], cell: cell + 1 });
                } else {
                    polys.push(Poly { p: vec![pt_a, pt_b, pt_d], uv: vec![uv_a, uv_b, uv_d], cell });
                    polys.push(Poly { p: vec![pt_b, pt_c, pt_d], uv: vec![uv_b, uv_c, uv_d], cell: cell + 1 });
                }
            } else {
                polys.push(Poly { p: vec![pt_a, pt_b, pt_c, pt_d], uv: vec![uv_a, uv_b, uv_c, uv_d], cell });
            }
        }
    }
}

fn torus_polys(polys: &mut Vec<Poly>, seg: u32, rings: u32, major_r: f32, minor_r: f32, tri: bool) {
    let inv_seg = 1.0 / seg as f32;
    let inv_rings = 1.0 / rings as f32;
    let mut u_cs = Vec::with_capacity(seg as usize + 1);
    for i in 0..=seg {
        let (s, c) = (i as f32 * inv_seg * TAU).sin_cos();
        u_cs.push((c, s));
    }
    let mut v_dz = Vec::with_capacity(rings as usize + 1);
    for j in 0..=rings {
        let (s, c) = (j as f32 * inv_rings * TAU).sin_cos();
        v_dz.push((major_r + minor_r * c, minor_r * s));
    }
    polys.reserve((rings * seg) as usize * if tri { 2 } else { 1 });

    for j in 0..rings {
        let ju = j as usize;
        let v0 = j as f32 * inv_rings;
        let v1 = (j + 1) as f32 * inv_rings;
        let (d0, z0) = v_dz[ju];
        let (d1, z1) = v_dz[ju + 1];
        for i in 0..seg {
            let iu = i as usize;
            let u0 = i as f32 * inv_seg;
            let u1 = (i + 1) as f32 * inv_seg;
            let (c0, s0) = u_cs[iu];
            let (c1, s1) = u_cs[iu + 1];

            let a = Vec3::new(c0 * d0, s0 * d0, z0);
            let b = Vec3::new(c1 * d0, s1 * d0, z0);
            let c = Vec3::new(c1 * d1, s1 * d1, z1);
            let d = Vec3::new(c0 * d1, s0 * d1, z1);

            let ua = Vec2::new(u0, v0);
            let ub = Vec2::new(u1, v0);
            let uc = Vec2::new(u1, v1);
            let ud = Vec2::new(u0, v1);
            let cell = (i + j) as usize;
            let flip = ((i + j) & 1) == 1;

            grid4(polys, cell, [a, b, c, d], [ua, ub, uc, ud], tri, flip);
        }
    }
}

fn plane_grid(polys: &mut Vec<Poly>, nx: u32, ny: u32, size: f32, tri: bool) {
    let half = size * 0.5;
    for j in 0..ny {
        for i in 0..nx {
            let x0 = -half + size * (i as f32 / nx as f32);
            let x1 = -half + size * ((i + 1) as f32 / nx as f32);
            let y0 = -half + size * (j as f32 / ny as f32);
            let y1 = -half + size * ((j + 1) as f32 / ny as f32);

            let a = Vec3::new(x0, y0, 0.0);
            let b = Vec3::new(x1, y0, 0.0);
            let c = Vec3::new(x1, y1, 0.0);
            let d = Vec3::new(x0, y1, 0.0);

            let ua = Vec2::new(i as f32 / nx as f32, j as f32 / ny as f32);
            let ub = Vec2::new((i + 1) as f32 / nx as f32, j as f32 / ny as f32);
            let uc = Vec2::new((i + 1) as f32 / nx as f32, (j + 1) as f32 / ny as f32);
            let ud = Vec2::new(i as f32 / nx as f32, (j + 1) as f32 / ny as f32);
            let cell = (i + j) as usize;
            let flip = ((i + j) & 1) == 1;

            grid4(polys, cell, [a, b, c, d], [ua, ub, uc, ud], tri, flip);
        }
    }
}

fn cube_shape(polys: &mut Vec<Poly>, n: u32, round: f32, sphere: bool) {
    // 6 faces of the cube with outwards normals in Z-up:
    // +X, -X, +Y, -Y, +Z, -Z
    let normals = [
        Vec3::X, Vec3::NEG_X,
        Vec3::Y, Vec3::NEG_Y,
        Vec3::Z, Vec3::NEG_Z,
    ];
    let u_axes = [
        Vec3::Y, Vec3::NEG_Y,
        Vec3::NEG_X, Vec3::X,
        Vec3::X, Vec3::X,
    ];

    for f in 0..6 {
        let n_vec = normals[f];
        let u_vec = u_axes[f];
        let v_vec = n_vec.cross(u_vec);

        let pt = |s: f32, t: f32| -> Vec3 {
            let mut p = n_vec * 0.5 + u_vec * (s - 0.5) + v_vec * (t - 0.5);
            if sphere {
                return p.normalize() * 0.5;
            }
            if round > 0.0 {
                let k = (0.5 - round).max(0.0);
                let inner = Vec3::new(p.x.clamp(-k, k), p.y.clamp(-k, k), p.z.clamp(-k, k));
                let d = p - inner;
                if d.length_squared() > 1e-12 {
                    p = inner + d.normalize() * round;
                }
            }
            p
        };

        let m = if round > 0.0 { n.max(8) } else { n };
        for j in 0..m {
            for i in 0..m {
                let s0 = i as f32 / m as f32;
                let s1 = (i + 1) as f32 / m as f32;
                let t0 = j as f32 / m as f32;
                let t1 = (j + 1) as f32 / m as f32;

                let p0 = pt(s0, t0);
                let p1 = pt(s1, t0);
                let p2 = pt(s1, t1);
                let p3 = pt(s0, t1);

                polys.push(Poly {
                    p: vec![p0, p1, p2, p3],
                    uv: vec![Vec2::new(s0, t0), Vec2::new(s1, t0), Vec2::new(s1, t1), Vec2::new(s0, t1)],
                    cell: (i + j + f as u32) as usize,
                });
            }
        }
    }
}

fn ico_sphere_polys(polys: &mut Vec<Poly>, level: u32) {
    let t = (1.0 + 5f32.sqrt()) / 2.0;
    let v: Vec<Vec3> = [
        (-1., t, 0.), (1., t, 0.), (-1., -t, 0.), (1., -t, 0.),
        (0., -1., t), (0., 1., t), (0., -1., -t), (0., 1., -t),
        (t, 0., -1.), (t, 0., 1.), (-t, 0., -1.), (-t, 0., 1.),
    ]
    .iter()
    .map(|&(x, y, z)| Vec3::new(x, y, z).normalize() * 0.5)
    .collect();

    let idx: [usize; 60] = [
        0, 11, 5, 0, 5, 1, 0, 1, 7, 0, 7, 10, 0, 10, 11,
        1, 5, 9, 5, 11, 4, 11, 10, 2, 10, 7, 6, 7, 1, 8,
        3, 9, 4, 3, 4, 2, 3, 2, 6, 3, 6, 8, 3, 8, 9,
        4, 9, 5, 2, 4, 11, 6, 2, 10, 8, 6, 7, 9, 8, 1,
    ];

    let mut tris: Vec<[Vec3; 3]> = Vec::with_capacity(20);
    for i in (0..idx.len()).step_by(3) {
        tris.push([v[idx[i]], v[idx[i + 1]], v[idx[i + 2]]]);
    }

    for _ in 0..level.min(5) {
        let mut next = Vec::with_capacity(tris.len() * 4);
        for tr in tris {
            let a = ((tr[0] + tr[1]) * 0.5).normalize() * 0.5;
            let b = ((tr[1] + tr[2]) * 0.5).normalize() * 0.5;
            let c = ((tr[2] + tr[0]) * 0.5).normalize() * 0.5;
            next.push([tr[0], a, c]);
            next.push([a, tr[1], b]);
            next.push([c, b, tr[2]]);
            next.push([a, b, c]);
        }
        tris = next;
    }

    for (i, tr) in tris.into_iter().enumerate() {
        let mut uv = Vec::with_capacity(3);
        for p in &tr {
            let u = 0.5 + p.y.atan2(p.x) / TAU;
            let v = 0.5 + (p.z * 2.0).clamp(-1.0, 1.0).asin() / PI;
            uv.push(Vec2::new(u, v));
        }
        // Seam fix
        let mx = uv[0].x.max(uv[1].x.max(uv[2].x));
        for u in &mut uv {
            if mx - u.x > 0.5 {
                u.x += 1.0;
            }
        }
        polys.push(Poly { p: tr.to_vec(), uv, cell: i });
    }
}

fn grid4(polys: &mut Vec<Poly>, cell: usize, q: [Vec3; 4], uv: [Vec2; 4], tri: bool, flip: bool) {
    let [a, b, c, d] = q;
    let [ua, ub, uc, ud] = uv;
    if !tri {
        polys.push(Poly { p: vec![a, b, c, d], uv: vec![ua, ub, uc, ud], cell });
        return;
    }
    if flip {
        polys.push(Poly { p: vec![a, b, c], uv: vec![ua, ub, uc], cell });
        polys.push(Poly { p: vec![a, c, d], uv: vec![ua, uc, ud], cell: cell + 1 });
    } else {
        polys.push(Poly { p: vec![a, b, d], uv: vec![ua, ub, ud], cell });
        polys.push(Poly { p: vec![b, c, d], uv: vec![ub, uc, ud], cell: cell + 1 });
    }
}

fn split_quads(polys: Vec<Poly>, alternate: bool) -> Vec<Poly> {
    let mut out = Vec::with_capacity(polys.len() * 2);
    for f in polys {
        if f.p.len() != 4 {
            out.push(f);
            continue;
        }
        let flip = alternate && (f.cell & 1) == 1;
        grid4(&mut out, f.cell, [f.p[0], f.p[1], f.p[2], f.p[3]], [f.uv[0], f.uv[1], f.uv[2], f.uv[3]], true, flip);
    }
    out
}

// ---------------------------------------------------------------------------
// Radial deformation, twist and scale

fn deform(polys: &mut [Poly], g: &GeoParams, uniform: bool) {
    let amount = g.deform.clamp(0.0, 1.0) * 0.6 * (if g.sink { -1.0 } else { 1.0 });
    let twist = g.twist.to_radians();
    let size = if uniform { g.radius.clamp(0.02, 40.0) } else { 1.0 };

    if amount == 0.0 && twist == 0.0 {
        if size != 1.0 {
            for f in polys.iter_mut() {
                for p in &mut f.p {
                    *p *= size;
                }
            }
        }
        return;
    }

    let ax = g.axis.min(2);
    let a1 = (ax + 1) % 3;
    let a2 = (ax + 2) % 3;

    let mut lo = f32::MAX;
    let mut hi = f32::MIN;
    for f in polys.iter() {
        for p in &f.p {
            let val = p[ax];
            lo = lo.min(val);
            hi = hi.max(val);
        }
    }
    let inv_span = 1.0 / (hi - lo).max(1e-5);
    let waves = g.waves.clamp(1, 64) as f32;

    for f in polys.iter_mut() {
        for p in &mut f.p {
            let p_ax = p[ax];
            let mut x = p[a1];
            let mut y = p[a2];

            let h = (p_ax - lo) * inv_span; // 0 bottom .. 1 top
            if amount != 0.0 {
                let ang = y.atan2(x);
                let w = if g.mirror { 1.0 } else { h };
                let s = 1.0 + amount * w * (0.5 + 0.5 * (waves * ang).cos());
                x *= s;
                y *= s;
            }
            if twist != 0.0 {
                let t = twist * (h - 0.5);
                let (sn, c) = t.sin_cos();
                let nx = x * c - y * sn;
                let ny = x * sn + y * c;
                x = nx;
                y = ny;
            }

            p[a1] = x;
            p[a2] = y;
            *p *= size;
        }
    }
}

// ---------------------------------------------------------------------------
// Mesh assembly & vertex welding

#[inline]
fn snap_key(v: Vec3) -> (i32, i32, i32) {
    (
        (v.x * 1e4).round() as i32,
        (v.y * 1e4).round() as i32,
        (v.z * 1e4).round() as i32,
    )
}

fn mesh_from_polys(polys: Vec<Poly>, smooth: bool) -> Mesh {
    let mut verts = Vec::with_capacity(polys.len().saturating_mul(2));
    let mut faces = Vec::with_capacity(polys.len());
    let mut uvs = Vec::with_capacity(polys.len());
    let mut weld: FastHashMap<(i32, i32, i32), u32> = fast_map_with_capacity(polys.len().saturating_mul(2));

    for poly in &polys {
        let mut clean_idx = Vec::with_capacity(poly.p.len());
        let mut clean_uv = Vec::with_capacity(poly.p.len());

        for (k, &pt) in poly.p.iter().enumerate() {
            let key = snap_key(pt);
            let idx = *weld.entry(key).or_insert_with(|| {
                verts.push(pt);
                (verts.len() - 1) as u32
            });
            if clean_idx.last().copied() != Some(idx) {
                clean_idx.push(idx);
                clean_uv.push(if k < poly.uv.len() { poly.uv[k] } else { Vec2::ZERO });
            }
        }
        if clean_idx.len() > 1 && clean_idx.first() == clean_idx.last() {
            clean_idx.pop();
            clean_uv.pop();
        }

        if clean_idx.len() >= 3 {
            faces.push(clean_idx);
            uvs.push(clean_uv);
        }
    }

    let mut mesh = Mesh::new(verts, faces);
    mesh.smooth = smooth;
    mesh.uvs = uvs;
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_parametric_shapes_build() {
        for kind in ShapeKind::ALL {
            let mut g = GeoParams::new(kind);
            let m = g.build_mesh();
            assert!(!m.verts.is_empty(), "{:?} verts empty", kind);
            assert!(!m.faces.is_empty(), "{:?} faces empty", kind);
            assert_eq!(m.faces.len(), m.uvs.len(), "{:?} uvs mismatch", kind);

            // Triangles test
            g.topo = 1;
            let m_tri = g.build_mesh();
            assert!(!m_tri.faces.is_empty(), "{:?} tri faces empty", kind);
        }
    }

    #[test]
    fn rcube_and_icoshere() {
        let mut g = GeoParams::new(ShapeKind::Cube);
        g.topo = 2;
        g.round = 0.2;
        let m = g.build_mesh();
        assert!(m.verts.len() > 8, "R-Cube must have rounded subdivision");

        let mut g_sphere = GeoParams::new(ShapeKind::Sphere);
        g_sphere.topo = 1;
        let m_ico = g_sphere.build_mesh();
        assert!(m_ico.faces.iter().all(|f| f.len() == 3), "IcoSphere must be all triangles");
    }

    #[test]
    fn deformation_twist_and_holes() {
        let mut g = GeoParams::new(ShapeKind::Cylinder);
        g.deform = 0.5;
        g.waves = 8;
        g.twist = 90.0;
        let m = g.build_mesh();
        assert!(!m.verts.is_empty());

        let mut g_holes = g.clone();
        g_holes.holes = true;
        let m_holes = g_holes.build_mesh();
        assert!(m_holes.faces.len() < m.faces.len(), "Holes must drop faces");
    }

    #[test]
    fn outward_volume_positive() {
        for kind in [ShapeKind::Sphere, ShapeKind::Cylinder, ShapeKind::Cone, ShapeKind::Capsule, ShapeKind::Pyramid, ShapeKind::Torus, ShapeKind::Cube] {
            let g = GeoParams::new(kind);
            let m = g.build_mesh();
            let vol: f32 = m
                .triangles()
                .map(|[a, b, c]| {
                    let (a, b, c) = (m.verts[a as usize], m.verts[b as usize], m.verts[c as usize]);
                    a.dot(b.cross(c)) / 6.0
                })
                .sum();
            assert!(vol > 0.0, "{:?} must have positive signed volume (got {vol})", kind);
        }
    }
}
