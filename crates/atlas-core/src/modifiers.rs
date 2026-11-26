//! Non-destructive modifier stack (Blender's Modifier Properties).

use crate::deform::{self, CastShape, Lattice, ShrinkMode};
use crate::mesh::{Mesh, MeshRef};
use crate::scene::ObjId;
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub type ModTemplate = (&'static str, fn() -> ModKind);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Modifier {
    pub kind: ModKind,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ModKind {
    Subdivision { levels: u32 },
    Mirror { axis: [bool; 3], merge: bool },
    Array { count: u32, offset: Vec3 },
    Solidify { thickness: f32 },
    Smooth { factor: f32, iterations: u32 },
    Displace { strength: f32, scale: f32, seed: u32 },
    Wave { height: f32, width: f32, speed: f32 },
    Twist { angle_deg: f32 },
    Triangulate,
    /// Deform by a lattice object.
    Lattice { target: Option<ObjId>, strength: f32 },
    /// Stick onto another mesh.
    Shrinkwrap { target: Option<ObjId>, mode: ShrinkMode, offset: f32 },
    /// An empty (or any object) pulls the vertices near it.
    Hook {
        target: Option<ObjId>,
        /// Target matrix when the hook was set (`None` = current one).
        rest: Option<Mat4>,
        radius: f32,
        strength: f32,
    },
    Cast { shape: CastShape, factor: f32, radius: f32 },
    Screw { angle_deg: f32, offset: f32, steps: u32, iterations: u32 },
    Wireframe { thickness: f32, depth: f32 },
    Skin { radius: f32 },
    Bevel { width: f32 },
}

/// What a modifier needs to know about another object.
#[derive(Clone, Debug)]
pub struct Target {
    pub world: Mat4,
    pub mesh: Option<MeshRef>,
    pub lattice: Option<Lattice>,
}

/// Scene access for modifiers that use other objects.
pub struct EvalCtx<'a> {
    /// World matrix of the object being evaluated.
    pub world: Mat4,
    pub target: &'a dyn Fn(ObjId) -> Option<Target>,
}

impl EvalCtx<'_> {
    pub fn none() -> EvalCtx<'static> {
        EvalCtx { world: Mat4::IDENTITY, target: &|_| None }
    }
}

impl ModKind {
    /// The object this modifier reads, if any.
    pub fn target(&self) -> Option<ObjId> {
        match self {
            ModKind::Lattice { target, .. } | ModKind::Shrinkwrap { target, .. } | ModKind::Hook { target, .. } => *target,
            _ => None,
        }
    }

    pub fn target_mut(&mut self) -> Option<&mut Option<ObjId>> {
        match self {
            ModKind::Lattice { target, .. } | ModKind::Shrinkwrap { target, .. } | ModKind::Hook { target, .. } => Some(target),
            _ => None,
        }
    }

    pub const TEMPLATES: [ModTemplate; 17] = [
        ("Subdivision Surface", || ModKind::Subdivision { levels: 1 }),
        ("Mirror", || ModKind::Mirror { axis: [true, false, false], merge: true }),
        ("Array", || ModKind::Array { count: 3, offset: Vec3::new(2.2, 0.0, 0.0) }),
        ("Solidify", || ModKind::Solidify { thickness: 0.1 }),
        ("Smooth", || ModKind::Smooth { factor: 0.5, iterations: 2 }),
        ("Displace", || ModKind::Displace { strength: 0.2, scale: 1.5, seed: 1 }),
        ("Wave", || ModKind::Wave { height: 0.25, width: 1.5, speed: 0.25 }),
        ("Twist", || ModKind::Twist { angle_deg: 90.0 }),
        ("Triangulate", || ModKind::Triangulate),
        ("Lattice", || ModKind::Lattice { target: None, strength: 1.0 }),
        ("Shrinkwrap", || ModKind::Shrinkwrap { target: None, mode: ShrinkMode::Nearest, offset: 0.0 }),
        ("Hook", || ModKind::Hook { target: None, rest: None, radius: 0.0, strength: 1.0 }),
        ("Cast", || ModKind::Cast { shape: CastShape::Sphere, factor: 1.0, radius: 0.0 }),
        ("Screw", || ModKind::Screw { angle_deg: 360.0, offset: 0.0, steps: 16, iterations: 1 }),
        ("Wireframe", || ModKind::Wireframe { thickness: 0.05, depth: 0.0 }),
        ("Skin", || ModKind::Skin { radius: 0.1 }),
        ("Bevel", || ModKind::Bevel { width: 0.1 }),
    ];

    pub fn name(&self) -> &'static str {
        match self {
            ModKind::Subdivision { .. } => "Subdivision Surface",
            ModKind::Mirror { .. } => "Mirror",
            ModKind::Array { .. } => "Array",
            ModKind::Solidify { .. } => "Solidify",
            ModKind::Smooth { .. } => "Smooth",
            ModKind::Displace { .. } => "Displace",
            ModKind::Wave { .. } => "Wave",
            ModKind::Twist { .. } => "Twist",
            ModKind::Triangulate => "Triangulate",
            ModKind::Lattice { .. } => "Lattice",
            ModKind::Shrinkwrap { .. } => "Shrinkwrap",
            ModKind::Hook { .. } => "Hook",
            ModKind::Cast { .. } => "Cast",
            ModKind::Screw { .. } => "Screw",
            ModKind::Wireframe { .. } => "Wireframe",
            ModKind::Skin { .. } => "Skin",
            ModKind::Bevel { .. } => "Bevel",
        }
    }

    /// Changes over time (needs re-evaluation every frame).
    pub fn animated(&self) -> bool {
        matches!(self, ModKind::Wave { speed, .. } if *speed != 0.0)
    }
}

/// Evaluate the stack. `frame` drives time-based modifiers.
pub fn evaluate(base: &Mesh, mods: &[Modifier], frame: f32) -> Mesh {
    evaluate_with(base, mods, frame, &EvalCtx::none())
}

pub fn evaluate_with(base: &Mesh, mods: &[Modifier], frame: f32, ctx: &EvalCtx) -> Mesh {
    let mut m = base.clone();
    for md in mods.iter().filter(|m| m.enabled) {
        m = apply_with(&m, &md.kind, frame, ctx);
    }
    m
}

pub fn apply(m: &Mesh, kind: &ModKind, frame: f32) -> Mesh {
    apply_with(m, kind, frame, &EvalCtx::none())
}

pub fn apply_with(m: &Mesh, kind: &ModKind, frame: f32, ctx: &EvalCtx) -> Mesh {
    match *kind {
        ModKind::Subdivision { levels } => {
            let mut out = m.clone();
            // Cap to keep the app responsive on phones.
            for _ in 0..levels.min(4) {
                if out.faces.len() > 400_000 {
                    break;
                }
                out = out.subdivide(true);
            }
            out.smooth = true;
            out
        }
        ModKind::Mirror { axis, merge } => {
            let mut out = m.clone();
            for (i, on) in axis.iter().enumerate() {
                if *on {
                    out = mirror(&out, i, merge);
                }
            }
            out
        }
        ModKind::Array { count, offset } => {
            let mut out = Mesh { smooth: m.smooth, ..Default::default() };
            for i in 0..count.clamp(1, 1000) {
                let mut c = m.clone();
                for v in &mut c.verts {
                    *v += offset * i as f32;
                }
                out.append(&c);
            }
            out
        }
        ModKind::Solidify { thickness } => solidify(m, thickness),
        ModKind::Smooth { factor, iterations } => smooth(m, factor, iterations),
        ModKind::Displace { strength, scale, seed } => {
            let n = m.vertex_normals();
            let mut out = m.clone();
            for (v, nrm) in out.verts.iter_mut().zip(n) {
                *v += nrm * noise3(*v * scale, seed) * strength;
            }
            out
        }
        ModKind::Wave { height, width, speed } => {
            let mut out = m.clone();
            let t = frame * speed;
            for v in &mut out.verts {
                let d = (v.x * v.x + v.y * v.y).sqrt();
                v.z += height * (d / width.max(0.01) * std::f32::consts::TAU - t).sin();
            }
            out
        }
        ModKind::Twist { angle_deg } => {
            let mut out = m.clone();
            if let Some((lo, hi)) = m.bounds() {
                let h = (hi.z - lo.z).max(1e-6);
                for v in &mut out.verts {
                    let a = angle_deg.to_radians() * (v.z - lo.z) / h;
                    let (s, c) = a.sin_cos();
                    *v = Vec3::new(v.x * c - v.y * s, v.x * s + v.y * c, v.z);
                }
            }
            out
        }
        ModKind::Triangulate => {
            let faces: Vec<Vec<u32>> = m.triangles().map(|t| t.to_vec()).collect();
            let uvs = if m.uvs.is_empty() {
                Vec::new()
            } else {
                m.faces
                    .iter()
                    .enumerate()
                    .flat_map(|(fi, f)| {
                        (1..f.len().saturating_sub(1)).map(move |i| vec![m.uv_corner(fi, 0), m.uv_corner(fi, i), m.uv_corner(fi, i + 1)])
                    })
                    .collect()
            };
            Mesh { verts: m.verts.clone(), faces, smooth: m.smooth, uvs, sculpt_mask: m.sculpt_mask.clone() }
        }
        ModKind::Lattice { target, strength } => match target.and_then(|t| (ctx.target)(t)) {
            Some(Target { lattice: Some(l), world, .. }) => deform::lattice_deform(m, ctx.world, &l, world, strength),
            _ => m.clone(),
        },
        ModKind::Shrinkwrap { target, mode, offset } => match target.and_then(|t| (ctx.target)(t)) {
            Some(Target { mesh: Some(t), world, .. }) => deform::shrinkwrap(m, ctx.world, t.get(), world, mode, offset),
            _ => m.clone(),
        },
        ModKind::Hook { target, rest, radius, strength } => match target.and_then(|t| (ctx.target)(t)) {
            Some(t) => deform::hook(m, ctx.world, t.world, rest.unwrap_or(t.world), radius, strength),
            None => m.clone(),
        },
        ModKind::Cast { shape, factor, radius } => deform::cast(m, shape, factor, radius),
        ModKind::Screw { angle_deg, offset, steps, iterations } => deform::screw(m, angle_deg, offset, steps, iterations),
        ModKind::Wireframe { thickness, depth } => deform::wireframe(m, thickness, depth),
        ModKind::Skin { radius } => deform::skin(m, radius),
        ModKind::Bevel { width } => deform::bevel(m, width),
    }
}

fn mirror(m: &Mesh, axis: usize, merge: bool) -> Mesh {
    let eps = 1e-4;
    let n = m.verts.len() as u32;
    let mut out = m.clone();
    let mut remap = Vec::with_capacity(m.verts.len());
    let mut next = n;
    for (i, v) in m.verts.iter().enumerate() {
        if merge && v[axis].abs() < eps {
            remap.push(i as u32);
        } else {
            let mut p = *v;
            p[axis] = -p[axis];
            out.verts.push(p);
            remap.push(next);
            next += 1;
        }
    }
    for (fi, f) in m.faces.iter().enumerate() {
        let mut nf: Vec<u32> = f.iter().map(|&i| remap[i as usize]).collect();
        nf.reverse();
        out.faces.push(nf);
        let mut u = m.face_uvs(fi);
        u.reverse();
        out.push_face_uv(u);
    }
    out
}

fn solidify(m: &Mesh, t: f32) -> Mesh {
    let normals = m.vertex_normals();
    let n = m.verts.len() as u32;
    let mut out = m.clone();
    for (v, nrm) in m.verts.iter().zip(&normals) {
        out.verts.push(*v - *nrm * t);
    }
    for (fi, f) in m.faces.iter().enumerate() {
        out.faces.push(f.iter().rev().map(|i| i + n).collect());
        let mut u = m.face_uvs(fi);
        u.reverse();
        out.push_face_uv(u);
    }
    // Rim on open edges.
    let mut count: HashMap<(u32, u32), (u32, [u32; 2])> = HashMap::new();
    for f in &m.faces {
        for i in 0..f.len() {
            let (a, b) = (f[i], f[(i + 1) % f.len()]);
            count.entry((a.min(b), a.max(b))).or_insert((0, [a, b])).0 += 1;
        }
    }
    let edge_uv = m.ordered_edge_uvs(&(0..m.faces.len()).collect::<Vec<_>>());
    for (_, (c, [a, b])) in count {
        if c == 1 {
            out.faces.push(vec![b, a, a + n, b + n]);
            let w = edge_uv.get(&(a, b)).copied().unwrap_or((glam::Vec2::ZERO, glam::Vec2::ZERO));
            out.push_face_uv(vec![w.1, w.0, w.0, w.1]);
        }
    }
    out
}

fn smooth(m: &Mesh, factor: f32, iterations: u32) -> Mesh {
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); m.verts.len()];
    for [a, b] in m.edges() {
        nb[a as usize].push(b);
        nb[b as usize].push(a);
    }
    let mut out = m.clone();
    for _ in 0..iterations.min(50) {
        let prev = out.verts.clone();
        for (i, v) in out.verts.iter_mut().enumerate() {
            if nb[i].is_empty() {
                continue;
            }
            let avg = nb[i].iter().map(|&j| prev[j as usize]).sum::<Vec3>() / nb[i].len() as f32;
            *v = prev[i].lerp(avg, factor.clamp(0.0, 1.0));
        }
    }
    out
}

fn hash(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6b343)
        ^ (y as u32).wrapping_mul(0xd8163841)
        ^ (z as u32).wrapping_mul(0xcb1ab31f)
        ^ seed.wrapping_mul(0x9e3779b9);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1e995);
    h ^= h >> 15;
    (h & 0xffff) as f32 / 32767.5 - 1.0
}

/// Smooth value noise in [-1, 1].
pub fn noise3(p: Vec3, seed: u32) -> f32 {
    let f = p.floor();
    let t = p - f;
    let s = t * t * (Vec3::splat(3.0) - 2.0 * t);
    let (x, y, z) = (f.x as i32, f.y as i32, f.z as i32);
    let mut acc = 0.0;
    for dz in 0..2 {
        for dy in 0..2 {
            for dx in 0..2 {
                let w = (if dx == 1 { s.x } else { 1.0 - s.x })
                    * (if dy == 1 { s.y } else { 1.0 - s.y })
                    * (if dz == 1 { s.z } else { 1.0 - s.z });
                acc += w * hash(x + dx, y + dy, z + dz, seed);
            }
        }
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    #[test]
    fn mirror_merges_center() {
        let p = primitives::grid(2, 2.0); // has verts on x = 0
        let r = apply(&p, &ModKind::Mirror { axis: [true, false, false], merge: true }, 0.0);
        assert_eq!(r.faces.len(), 8);
        assert_eq!(r.verts.len(), 9 + 6);
    }

    #[test]
    fn array_counts() {
        let c = primitives::cube(1.0);
        let r = apply(&c, &ModKind::Array { count: 4, offset: Vec3::X }, 0.0);
        assert_eq!(r.faces.len(), 24);
    }
}
