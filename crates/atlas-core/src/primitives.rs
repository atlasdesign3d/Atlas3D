//! Built-in shapes (Add menu). Sizes follow Blender's defaults.

use crate::mesh::{fast_map_with_capacity, Mesh};
use crate::shapegen::GeoParams;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Primitive {
    Cube,
    Plane,
    Grid,
    Circle,
    UvSphere,
    IcoSphere,
    Cylinder,
    Cone,
    Torus,
    Capsule,
    Pyramid,
}

impl Primitive {
    pub const ALL: [Primitive; 11] = [
        Primitive::Cube,
        Primitive::Plane,
        Primitive::Grid,
        Primitive::Circle,
        Primitive::UvSphere,
        Primitive::IcoSphere,
        Primitive::Cylinder,
        Primitive::Cone,
        Primitive::Torus,
        Primitive::Capsule,
        Primitive::Pyramid,
    ];

    /// English name (also the translation key).
    pub fn name(self) -> &'static str {
        match self {
            Primitive::Cube => "Cube",
            Primitive::Plane => "Plane",
            Primitive::Grid => "Grid",
            Primitive::Circle => "Circle",
            Primitive::UvSphere => "UV Sphere",
            Primitive::IcoSphere => "Ico Sphere",
            Primitive::Cylinder => "Cylinder",
            Primitive::Cone => "Cone",
            Primitive::Torus => "Torus",
            Primitive::Capsule => "Capsule",
            Primitive::Pyramid => "Pyramid",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Primitive::Cube => "⬛",
            Primitive::Plane => "▱",
            Primitive::Grid => "▦",
            Primitive::Circle => "◯",
            Primitive::UvSphere | Primitive::IcoSphere => "⚪",
            Primitive::Cylinder => "▮",
            Primitive::Cone => "▲",
            Primitive::Torus => "◎",
            Primitive::Capsule => "💊",
            Primitive::Pyramid => "△",
        }
    }

    /// Editable parameters ("Geometry" panel) for the shapes that have them.
    /// Their mesh has the same size as [`Primitive::build`].
    pub fn geo(self) -> Option<GeoParams> {
        use crate::shapegen::ShapeKind as K;
        let (kind, seg, rings, height) = match self {
            Primitive::Cube => (K::Cube, 1, 1, 0.0),
            Primitive::Plane => (K::Plane, 1, 1, 0.0),
            Primitive::UvSphere | Primitive::IcoSphere => (K::Sphere, 32, if self == Primitive::UvSphere { 16 } else { 12 }, 0.0),
            Primitive::Cylinder => (K::Cylinder, 32, 1, 2.0),
            Primitive::Cone => (K::Cone, 32, 1, 2.0),
            Primitive::Torus => (K::Torus, 48, 12, 0.0),
            Primitive::Capsule => (K::Capsule, 32, 8, 2.0),
            Primitive::Pyramid => (K::Pyramid, 4, 1, 2.0),
            Primitive::Grid | Primitive::Circle => return None,
        };
        let mut g = GeoParams::new(kind);
        g.seg = seg;
        g.rings = rings;
        g.height = height;
        g.radius = 2.0;
        if self == Primitive::IcoSphere {
            g.topo = 1;
        }
        Some(g)
    }

    pub fn build(self) -> Mesh {
        let mut m = match self {
            Primitive::Cube => cube(2.0),
            Primitive::Plane => plane(2.0),
            Primitive::Grid => grid(10, 2.0),
            Primitive::Circle => circle(32, 1.0),
            Primitive::UvSphere => uv_sphere(32, 16, 1.0),
            Primitive::IcoSphere => ico_sphere(2, 1.0),
            Primitive::Cylinder => cylinder(32, 1.0, 2.0),
            Primitive::Cone => cone(32, 1.0, 2.0),
            Primitive::Torus => torus(48, 12, 1.0, 0.25),
            Primitive::Capsule => capsule(32, 8, 1.0, 2.0),
            Primitive::Pyramid => pyramid(4, 1.0, 2.0),
        };
        m.smooth = matches!(self, Primitive::UvSphere | Primitive::IcoSphere | Primitive::Torus | Primitive::Capsule);
        m
    }
}

pub fn cube(size: f32) -> Mesh {
    let h = size * 0.5;
    let v = |x: f32, y: f32, z: f32| Vec3::new(x * h, y * h, z * h);
    let verts = vec![
        v(-1., -1., -1.),
        v(1., -1., -1.),
        v(1., 1., -1.),
        v(-1., 1., -1.),
        v(-1., -1., 1.),
        v(1., -1., 1.),
        v(1., 1., 1.),
        v(-1., 1., 1.),
    ];
    let faces = vec![
        vec![0, 3, 2, 1], // bottom
        vec![4, 5, 6, 7], // top
        vec![0, 1, 5, 4], // front (-Y)
        vec![1, 2, 6, 5], // right (+X)
        vec![2, 3, 7, 6], // back (+Y)
        vec![3, 0, 4, 7], // left (-X)
    ];
    let mut m = Mesh::new(verts, faces);
    m.uvs = vec![vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.0, 1.0)]; 6];
    m
}

pub fn plane(size: f32) -> Mesh {
    grid(1, size)
}

pub fn grid(n: u32, size: f32) -> Mesh {
    let n = n.max(1);
    let side = (n + 1) as usize;
    let mut verts = Vec::with_capacity(side * side);
    let inv_n = 1.0 / n as f32;
    for j in 0..=n {
        let y = (j as f32 * inv_n - 0.5) * size;
        for i in 0..=n {
            verts.push(Vec3::new((i as f32 * inv_n - 0.5) * size, y, 0.0));
        }
    }
    let mut faces = Vec::with_capacity((n * n) as usize);
    let w = n + 1;
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            faces.push(vec![a, a + 1, a + 1 + w, a + w]);
        }
    }
    let mut m = Mesh::new(verts, faces);
    m.unwrap_planar(None, 2);
    m
}

pub fn circle(n: u32, r: f32) -> Mesh {
    let n = n.max(3);
    let step = TAU / n as f32;
    let verts = (0..n)
        .map(|i| {
            let (s, c) = (i as f32 * step).sin_cos();
            Vec3::new(c * r, s * r, 0.0)
        })
        .collect();
    let mut m = Mesh::new(verts, vec![(0..n).collect()]);
    m.unwrap_planar(None, 2);
    m
}

pub fn uv_sphere(seg: u32, rings: u32, r: f32) -> Mesh {
    let (seg, rings) = (seg.max(3), rings.max(2));
    let seg_u = seg as usize;
    let rings_u = rings as usize;
    let inv_seg = 1.0 / seg as f32;
    let inv_rings = 1.0 / rings as f32;

    let mut az = Vec::with_capacity(seg_u);
    for i in 0..seg {
        let (sa, ca) = (i as f32 * inv_seg * TAU).sin_cos();
        az.push((ca, sa));
    }

    let mut verts = Vec::with_capacity(2 + (rings_u - 1) * seg_u);
    verts.push(Vec3::new(0.0, 0.0, r));
    for j in 1..rings {
        let (st, ct) = (j as f32 * inv_rings * PI).sin_cos();
        let sr = st * r;
        let z = ct * r;
        for &(ca, sa) in &az {
            verts.push(Vec3::new(sr * ca, sr * sa, z));
        }
    }
    verts.push(Vec3::new(0.0, 0.0, -r));
    let bottom = verts.len() as u32 - 1;
    let ring = |j: u32, i: u32| 1 + j * seg + i % seg;
    let total_faces = rings_u * seg_u;
    let mut faces = Vec::with_capacity(total_faces);
    for i in 0..seg {
        faces.push(vec![0, ring(0, i), ring(0, i + 1)]);
    }
    for j in 0..rings - 2 {
        for i in 0..seg {
            faces.push(vec![ring(j, i), ring(j + 1, i), ring(j + 1, i + 1), ring(j, i + 1)]);
        }
    }
    for i in 0..seg {
        faces.push(vec![bottom, ring(rings - 2, i + 1), ring(rings - 2, i)]);
    }
    let mut m = Mesh::new(verts, faces);
    // Equirectangular UVs (seam handled per corner), V = 1 at the top pole.
    let v_of = |j: u32| 1.0 - (j + 1) as f32 * inv_rings;
    let mut uvs = Vec::with_capacity(total_faces);
    let half_step = 0.5 * inv_seg;
    let v0_top = v_of(0);
    for i in 0..seg {
        let f = i as f32 * inv_seg;
        uvs.push(vec![Vec2::new(f + half_step, 1.0), Vec2::new(f, v0_top), Vec2::new(f + inv_seg, v0_top)]);
    }
    for j in 0..rings - 2 {
        let (v0, v1) = (v_of(j), v_of(j + 1));
        for i in 0..seg {
            let (u0, u1) = (i as f32 * inv_seg, (i + 1) as f32 * inv_seg);
            uvs.push(vec![Vec2::new(u0, v0), Vec2::new(u0, v1), Vec2::new(u1, v1), Vec2::new(u1, v0)]);
        }
    }
    let v_bot = v_of(rings - 2);
    for i in 0..seg {
        let f = i as f32 * inv_seg;
        uvs.push(vec![Vec2::new(f + half_step, 0.0), Vec2::new(f + inv_seg, v_bot), Vec2::new(f, v_bot)]);
    }
    m.uvs = uvs;
    m
}

pub fn ico_sphere(subdiv: u32, r: f32) -> Mesh {
    let t = (1.0 + 5f32.sqrt()) / 2.0;
    let mut verts: Vec<Vec3> = [
        (-1., t, 0.),
        (1., t, 0.),
        (-1., -t, 0.),
        (1., -t, 0.),
        (0., -1., t),
        (0., 1., t),
        (0., -1., -t),
        (0., 1., -t),
        (t, 0., -1.),
        (t, 0., 1.),
        (-t, 0., -1.),
        (-t, 0., 1.),
    ]
    .iter()
    .map(|&(x, y, z)| Vec3::new(x, y, z).normalize())
    .collect();
    let mut tris: Vec<[u32; 3]> = vec![
        [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11],
        [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
        [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9],
        [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
    ];
    for _ in 0..subdiv.min(6) {
        let mut cache = fast_map_with_capacity(tris.len() * 3 / 2);
        verts.reserve(tris.len() * 3 / 2);
        let mut mid = |a: u32, b: u32, verts: &mut Vec<Vec3>| -> u32 {
            *cache.entry((a.min(b), a.max(b))).or_insert_with(|| {
                verts.push(((verts[a as usize] + verts[b as usize]) * 0.5).normalize());
                verts.len() as u32 - 1
            })
        };
        let mut next = Vec::with_capacity(tris.len() * 4);
        for [a, b, c] in tris {
            let ab = mid(a, b, &mut verts);
            let bc = mid(b, c, &mut verts);
            let ca = mid(c, a, &mut verts);
            next.extend([[a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]]);
        }
        tris = next;
    }
    // Scale and make Z the pole axis like Blender in one pass.
    for v in &mut verts {
        *v = Vec3::new(v.x * r, -v.z * r, v.y * r);
    }
    let mut m = Mesh::new(verts, tris.into_iter().map(|t| vec![t[0], t[1], t[2]]).collect());
    m.unwrap_smart(None);
    m
}

pub fn cylinder(n: u32, r: f32, depth: f32) -> Mesh {
    let n = n.max(3);
    let nu = n as usize;
    let h = depth * 0.5;
    let inv_n = 1.0 / n as f32;
    let mut ring_xy = Vec::with_capacity(nu);
    for i in 0..n {
        let (s, c) = (i as f32 * inv_n * TAU).sin_cos();
        ring_xy.push((c * r, s * r));
    }
    let mut verts = Vec::with_capacity(nu * 2);
    for z in [-h, h] {
        for &(x, y) in &ring_xy {
            verts.push(Vec3::new(x, y, z));
        }
    }
    let mut faces = Vec::with_capacity(nu + 2);
    faces.push((0..n).rev().collect::<Vec<_>>());
    faces.push((n..2 * n).collect());
    for i in 0..n {
        let j = if i + 1 < n { i + 1 } else { 0 };
        faces.push(vec![i, j, n + j, n + i]);
    }
    let mut m = Mesh::new(verts, faces);
    // Side unwrapped around, caps planar.
    let inv_2r = 1.0 / (2.0 * r);
    let cap = |p: Vec3| Vec2::new(p.x * inv_2r + 0.5, p.y * inv_2r + 0.5);
    m.uvs.reserve(nu + 2);
    m.uvs.push((0..n).rev().map(|i| cap(m.verts[i as usize])).collect());
    m.uvs.push((n..2 * n).map(|i| cap(m.verts[i as usize])).collect());
    for i in 0..n {
        let (u0, u1) = (i as f32 * inv_n, (i + 1) as f32 * inv_n);
        m.uvs.push(vec![Vec2::new(u0, 0.0), Vec2::new(u1, 0.0), Vec2::new(u1, 1.0), Vec2::new(u0, 1.0)]);
    }
    m
}

pub fn cone(n: u32, r: f32, depth: f32) -> Mesh {
    let n = n.max(3);
    let nu = n as usize;
    let h = depth * 0.5;
    let inv_n = 1.0 / n as f32;
    let mut verts = Vec::with_capacity(nu + 1);
    for i in 0..n {
        let (s, c) = (i as f32 * inv_n * TAU).sin_cos();
        verts.push(Vec3::new(c * r, s * r, -h));
    }
    verts.push(Vec3::new(0.0, 0.0, h));
    let mut faces = Vec::with_capacity(nu + 1);
    faces.push((0..n).rev().collect::<Vec<_>>());
    for i in 0..n {
        let j = if i + 1 < n { i + 1 } else { 0 };
        faces.push(vec![i, j, n]);
    }
    let mut m = Mesh::new(verts, faces);
    let inv_2r = 1.0 / (2.0 * r);
    let cap = |p: Vec3| Vec2::new(p.x * inv_2r + 0.5, p.y * inv_2r + 0.5);
    m.uvs.reserve(nu + 1);
    m.uvs.push((0..n).rev().map(|i| cap(m.verts[i as usize])).collect());
    for i in 0..n {
        let (u0, u1) = (i as f32 * inv_n, (i + 1) as f32 * inv_n);
        m.uvs.push(vec![Vec2::new(u0, 0.0), Vec2::new(u1, 0.0), Vec2::new((u0 + u1) * 0.5, 1.0)]);
    }
    m
}

pub fn torus(major_seg: u32, minor_seg: u32, major_r: f32, minor_r: f32) -> Mesh {
    let (ms, ns) = (major_seg.max(3), minor_seg.max(3));
    let (ms_u, ns_u) = (ms as usize, ns as usize);
    let inv_ms = 1.0 / ms as f32;
    let inv_ns = 1.0 / ns as f32;
    let mut minor = Vec::with_capacity(ns_u);
    for j in 0..ns {
        let (sb, cb) = (j as f32 * inv_ns * TAU).sin_cos();
        minor.push((major_r + minor_r * cb, minor_r * sb));
    }
    let mut verts = Vec::with_capacity(ms_u * ns_u);
    for i in 0..ms {
        let (sa, ca) = (i as f32 * inv_ms * TAU).sin_cos();
        for &(d, z) in &minor {
            verts.push(Vec3::new(d * ca, d * sa, z));
        }
    }
    let idx = |i: u32, j: u32| (i % ms) * ns + (j % ns);
    let mut faces = Vec::with_capacity(ms_u * ns_u);
    let mut uvs = Vec::with_capacity(ms_u * ns_u);
    for i in 0..ms {
        let (u0, u1) = (i as f32 * inv_ms, (i + 1) as f32 * inv_ms);
        for j in 0..ns {
            faces.push(vec![idx(i, j), idx(i + 1, j), idx(i + 1, j + 1), idx(i, j + 1)]);
            let (v0, v1) = (j as f32 * inv_ns, (j + 1) as f32 * inv_ns);
            uvs.push(vec![Vec2::new(u0, v0), Vec2::new(u1, v0), Vec2::new(u1, v1), Vec2::new(u0, v1)]);
        }
    }
    let mut m = Mesh::new(verts, faces);
    m.uvs = uvs;
    m
}

pub fn capsule(seg: u32, rings: u32, r: f32, depth: f32) -> Mesh {
    let mut g = crate::shapegen::GeoParams::new(crate::shapegen::ShapeKind::Capsule);
    g.seg = seg;
    g.rings = rings;
    g.radius = r * 2.0;
    g.height = depth;
    g.build_mesh()
}

pub fn pyramid(sides: u32, r: f32, depth: f32) -> Mesh {
    let mut g = crate::shapegen::GeoParams::new(crate::shapegen::ShapeKind::Pyramid);
    g.seg = sides;
    g.radius = r * 2.0;
    g.height = depth;
    g.build_mesh()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The editable version of each primitive has the same size as the classic one.
    #[test]
    fn geo_matches_classic_size() {
        for p in Primitive::ALL {
            let Some(g) = p.geo() else { continue };
            let (a, b) = (p.build().bounds().unwrap(), g.build_mesh().bounds().unwrap());
            let (da, db) = (a.1 - a.0, b.1 - b.0);
            assert!((da - db).abs().max_element() < 0.4, "{p:?}: {da:?} vs {db:?}");
        }
    }

    /// Every primitive must be closed-ish and have outward faces: the signed
    /// volume of closed shapes is positive.
    #[test]
    fn outward_winding() {
        for p in [
            Primitive::Cube,
            Primitive::UvSphere,
            Primitive::IcoSphere,
            Primitive::Cylinder,
            Primitive::Cone,
            Primitive::Torus,
            Primitive::Capsule,
            Primitive::Pyramid,
        ] {
            let m = p.build();
            let vol: f32 = m
                .triangles()
                .map(|[a, b, c]| {
                    let (a, b, c) = (m.verts[a as usize], m.verts[b as usize], m.verts[c as usize]);
                    a.dot(b.cross(c)) / 6.0
                })
                .sum();
            assert!(vol > 0.0, "{:?} has inverted faces ({vol})", p);
        }
    }
}
