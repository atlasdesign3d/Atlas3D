//! Built-in shapes (Add menu). Sizes follow Blender's defaults.

use crate::mesh::Mesh;
use glam::Vec3;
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
}

impl Primitive {
    pub const ALL: [Primitive; 9] = [
        Primitive::Cube,
        Primitive::Plane,
        Primitive::Grid,
        Primitive::Circle,
        Primitive::UvSphere,
        Primitive::IcoSphere,
        Primitive::Cylinder,
        Primitive::Cone,
        Primitive::Torus,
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
        }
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
        };
        m.smooth = matches!(self, Primitive::UvSphere | Primitive::IcoSphere | Primitive::Torus);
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
    Mesh::new(verts, faces)
}

pub fn plane(size: f32) -> Mesh {
    grid(1, size)
}

pub fn grid(n: u32, size: f32) -> Mesh {
    let n = n.max(1);
    let mut verts = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            verts.push(Vec3::new(
                (i as f32 / n as f32 - 0.5) * size,
                (j as f32 / n as f32 - 0.5) * size,
                0.0,
            ));
        }
    }
    let mut faces = Vec::new();
    let w = n + 1;
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            faces.push(vec![a, a + 1, a + 1 + w, a + w]);
        }
    }
    Mesh::new(verts, faces)
}

pub fn circle(n: u32, r: f32) -> Mesh {
    let n = n.max(3);
    let verts = (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * TAU;
            Vec3::new(a.cos() * r, a.sin() * r, 0.0)
        })
        .collect();
    Mesh::new(verts, vec![(0..n).collect()])
}

pub fn uv_sphere(seg: u32, rings: u32, r: f32) -> Mesh {
    let (seg, rings) = (seg.max(3), rings.max(2));
    let mut verts = vec![Vec3::new(0.0, 0.0, r)];
    for j in 1..rings {
        let t = j as f32 / rings as f32 * PI;
        for i in 0..seg {
            let a = i as f32 / seg as f32 * TAU;
            verts.push(Vec3::new(t.sin() * a.cos() * r, t.sin() * a.sin() * r, t.cos() * r));
        }
    }
    verts.push(Vec3::new(0.0, 0.0, -r));
    let bottom = verts.len() as u32 - 1;
    let ring = |j: u32, i: u32| 1 + j * seg + i % seg;
    let mut faces = Vec::new();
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
    Mesh::new(verts, faces)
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
        let mut cache = std::collections::HashMap::new();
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
    for v in &mut verts {
        *v *= r;
    }
    // Make Z the pole axis like Blender.
    for v in &mut verts {
        *v = Vec3::new(v.x, -v.z, v.y);
    }
    Mesh::new(verts, tris.into_iter().map(|t| t.to_vec()).collect())
}

pub fn cylinder(n: u32, r: f32, depth: f32) -> Mesh {
    let n = n.max(3);
    let h = depth * 0.5;
    let mut verts = Vec::new();
    for z in [-h, h] {
        for i in 0..n {
            let a = i as f32 / n as f32 * TAU;
            verts.push(Vec3::new(a.cos() * r, a.sin() * r, z));
        }
    }
    let mut faces = vec![(0..n).rev().collect::<Vec<_>>(), (n..2 * n).collect()];
    for i in 0..n {
        let j = (i + 1) % n;
        faces.push(vec![i, j, n + j, n + i]);
    }
    Mesh::new(verts, faces)
}

pub fn cone(n: u32, r: f32, depth: f32) -> Mesh {
    let n = n.max(3);
    let h = depth * 0.5;
    let mut verts: Vec<Vec3> = (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * TAU;
            Vec3::new(a.cos() * r, a.sin() * r, -h)
        })
        .collect();
    verts.push(Vec3::new(0.0, 0.0, h));
    let mut faces = vec![(0..n).rev().collect::<Vec<_>>()];
    for i in 0..n {
        faces.push(vec![i, (i + 1) % n, n]);
    }
    Mesh::new(verts, faces)
}

pub fn torus(major_seg: u32, minor_seg: u32, major_r: f32, minor_r: f32) -> Mesh {
    let (ms, ns) = (major_seg.max(3), minor_seg.max(3));
    let mut verts = Vec::new();
    for i in 0..ms {
        let a = i as f32 / ms as f32 * TAU;
        for j in 0..ns {
            let b = j as f32 / ns as f32 * TAU;
            let d = major_r + minor_r * b.cos();
            verts.push(Vec3::new(d * a.cos(), d * a.sin(), minor_r * b.sin()));
        }
    }
    let idx = |i: u32, j: u32| (i % ms) * ns + (j % ns);
    let mut faces = Vec::new();
    for i in 0..ms {
        for j in 0..ns {
            faces.push(vec![idx(i, j), idx(i + 1, j), idx(i + 1, j + 1), idx(i, j + 1)]);
        }
    }
    Mesh::new(verts, faces)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every primitive must be closed-ish and have outward faces: the signed
    /// volume of closed shapes is positive.
    #[test]
    fn outward_winding() {
        for p in [Primitive::Cube, Primitive::UvSphere, Primitive::IcoSphere, Primitive::Cylinder, Primitive::Cone, Primitive::Torus] {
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
