//! Non-destructive modifier stack (Blender's Modifier Properties).

use crate::csg::{self, BooleanOp};
use crate::deform::{self, CastShape, Lattice, ShrinkMode};
use crate::mesh::{ekey, fast_map_with_capacity, FastHashMap, Mesh, MeshRef};
use crate::nodes::Domain;
use crate::scene::ObjId;
use glam::{Mat4, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

pub type ModTemplate = (&'static str, fn() -> ModKind);

pub type ResolveMesh<'a> = &'a dyn Fn(ObjId) -> Option<Mesh>;
pub type ResolveCurve<'a> = &'a dyn Fn(ObjId) -> Option<Vec<Vec3>>;

/// What a modifier may read from another object.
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
    /// Which subdivision levels to use and how many faces they may reach.
    pub quality: SubdivQuality,
}

/// Which levels of Subdivision Surface are evaluated: the view's own, or
/// the render's, and a face budget so a modest computer never freezes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubdivQuality {
    /// Use each modifier's render level instead of its view level.
    pub render: bool,
    /// The result never goes above about this many faces.
    pub max_faces: usize,
}

impl SubdivQuality {
    /// The editing view without a profile budget.
    pub const VIEW: Self = Self { render: false, max_faces: 400_000 };
    /// Renders and exports: render levels, a very high limit.
    pub const RENDER: Self = Self { render: true, max_faces: 4_000_000 };
    /// Making a modifier permanent: what the view shows, up to a big limit.
    pub const APPLY: Self = Self { render: false, max_faces: 2_000_000 };
}

/// Highest subdivision level.
pub const MAX_SUBDIV_LEVEL: u32 = 6;

/// How many levels of `levels` fit in `max_faces`: after the first level
/// every face is a quad, so each next level has four times as many.
pub fn limited_levels(m: &Mesh, levels: u32, max_faces: usize) -> u32 {
    limited_levels_for(m.faces.iter().map(Vec::len).sum(), levels, max_faces)
}

/// `limited_levels` from the number of face corners (the sum of the face
/// sizes), when the mesh itself is not at hand.
pub fn limited_levels_for(corners: usize, levels: u32, max_faces: usize) -> u32 {
    // Level 1 has one quad per face corner; each next level has four times more.
    let (mut faces, mut done) = (corners, 0);
    while done < levels.min(MAX_SUBDIV_LEVEL) {
        let next = if done == 0 { corners } else { faces.saturating_mul(4) };
        if next > max_faces {
            break;
        }
        faces = next;
        done += 1;
    }
    done
}

impl EvalCtx<'_> {
    pub fn none() -> EvalCtx<'static> {
        EvalCtx { world: Mat4::IDENTITY, target: &|_| None, quality: SubdivQuality::VIEW }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Modifier {
    pub kind: ModKind,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

fn default_bevel_segments() -> u32 {
    1
}

fn default_bevel_profile() -> f32 {
    0.5
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ModKind {
    Subdivision {
        /// Levels shown in the editing view.
        levels: u32,
        /// Levels for renders and exports; `None` = same as the view.
        #[serde(default)]
        render_levels: Option<u32>,
    },
    Mirror {
        axis: [bool; 3],
        merge: bool,
    },
    Array {
        count: u32,
        offset: Vec3,
    },
    Solidify {
        thickness: f32,
    },
    Smooth {
        factor: f32,
        iterations: u32,
    },
    Displace {
        strength: f32,
        scale: f32,
        seed: u32,
    },
    Wave {
        height: f32,
        width: f32,
        speed: f32,
    },
    Twist {
        angle_deg: f32,
    },
    Bend {
        axis: usize,
        angle_deg: f32,
    },
    Taper {
        axis: usize,
        factor: f32,
    },
    Weld {
        distance: f32,
    },
    Decimate {
        ratio: f32,
    },
    Boolean {
        #[serde(default)]
        target: Option<ObjId>,
        #[serde(default)]
        op: BooleanOp,
    },
    Curve {
        #[serde(default)]
        target: Option<ObjId>,
        #[serde(default)]
        axis: usize,
    },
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
    Bevel {
        width: f32,
        #[serde(default = "default_bevel_segments")]
        segments: u32,
        #[serde(default = "default_bevel_profile")]
        profile: f32,
    },
    /// Geometry node graph (non-destructive).
    Nodes { graph: Box<crate::nodes::NodeGraph> },
}

impl ModKind {
    /// The object this modifier reads, if any.
    pub fn target(&self) -> Option<ObjId> {
        match self {
            ModKind::Lattice { target, .. }
            | ModKind::Shrinkwrap { target, .. }
            | ModKind::Hook { target, .. }
            | ModKind::Boolean { target, .. }
            | ModKind::Curve { target, .. } => *target,
            _ => None,
        }
    }

    pub fn target_mut(&mut self) -> Option<&mut Option<ObjId>> {
        match self {
            ModKind::Lattice { target, .. }
            | ModKind::Shrinkwrap { target, .. }
            | ModKind::Hook { target, .. }
            | ModKind::Boolean { target, .. }
            | ModKind::Curve { target, .. } => Some(target),
            _ => None,
        }
    }

    pub const TEMPLATES: [ModTemplate; 24] = [
        ("Subdivision Surface", || ModKind::Subdivision { levels: 1, render_levels: None }),
        ("Mirror", || ModKind::Mirror { axis: [true, false, false], merge: true }),
        ("Array", || ModKind::Array { count: 3, offset: Vec3::new(2.2, 0.0, 0.0) }),
        ("Solidify", || ModKind::Solidify { thickness: 0.1 }),
        ("Smooth", || ModKind::Smooth { factor: 0.5, iterations: 2 }),
        ("Displace", || ModKind::Displace { strength: 0.2, scale: 1.5, seed: 1 }),
        ("Wave", || ModKind::Wave { height: 0.25, width: 1.5, speed: 0.25 }),
        ("Twist", || ModKind::Twist { angle_deg: 90.0 }),
        ("Bend", || ModKind::Bend { axis: 0, angle_deg: 90.0 }),
        ("Taper", || ModKind::Taper { axis: 2, factor: -0.5 }),
        ("Weld", || ModKind::Weld { distance: 0.01 }),
        ("Decimate", || ModKind::Decimate { ratio: 0.5 }),
        ("Boolean", || ModKind::Boolean { target: None, op: BooleanOp::Difference }),
        ("Curve", || ModKind::Curve { target: None, axis: 0 }),
        ("Triangulate", || ModKind::Triangulate),
        ("Lattice", || ModKind::Lattice { target: None, strength: 1.0 }),
        ("Shrinkwrap", || ModKind::Shrinkwrap { target: None, mode: ShrinkMode::Nearest, offset: 0.0 }),
        ("Hook", || ModKind::Hook { target: None, rest: None, radius: 0.0, strength: 1.0 }),
        ("Cast", || ModKind::Cast { shape: CastShape::Sphere, factor: 1.0, radius: 0.0 }),
        ("Screw", || ModKind::Screw { angle_deg: 360.0, offset: 0.0, steps: 16, iterations: 1 }),
        ("Wireframe", || ModKind::Wireframe { thickness: 0.05, depth: 0.0 }),
        ("Skin", || ModKind::Skin { radius: 0.1 }),
        ("Bevel", || ModKind::Bevel { width: 0.1, segments: 1, profile: 0.5 }),
        ("Geometry Nodes", || ModKind::Nodes { graph: Box::new(crate::nodes::NodeGraph::default_geometry()) }),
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
            ModKind::Bend { .. } => "Bend",
            ModKind::Taper { .. } => "Taper",
            ModKind::Weld { .. } => "Weld",
            ModKind::Decimate { .. } => "Decimate",
            ModKind::Boolean { .. } => "Boolean",
            ModKind::Curve { .. } => "Curve",
            ModKind::Triangulate => "Triangulate",
            ModKind::Lattice { .. } => "Lattice",
            ModKind::Shrinkwrap { .. } => "Shrinkwrap",
            ModKind::Hook { .. } => "Hook",
            ModKind::Cast { .. } => "Cast",
            ModKind::Screw { .. } => "Screw",
            ModKind::Wireframe { .. } => "Wireframe",
            ModKind::Skin { .. } => "Skin",
            ModKind::Bevel { .. } => "Bevel",
            ModKind::Nodes { .. } => "Geometry Nodes",
        }
    }

    /// Changes over time (needs re-evaluation every frame).
    pub fn animated(&self) -> bool {
        matches!(self, ModKind::Wave { speed, .. } if *speed != 0.0)
    }

    /// Zero-allocation deterministic hash of this modifier kind and all its
    /// evaluation-relevant parameters (using `f32::to_bits()`).
    pub fn hash_state<H: Hasher>(&self, h: &mut H) {
        match self {
            ModKind::Subdivision { levels, render_levels } => {
                0u8.hash(h);
                levels.hash(h);
                render_levels.hash(h);
            }
            ModKind::Mirror { axis, merge } => {
                1u8.hash(h);
                axis.hash(h);
                merge.hash(h);
            }
            ModKind::Array { count, offset } => {
                2u8.hash(h);
                count.hash(h);
                hash_vec3(h, *offset);
            }
            ModKind::Solidify { thickness } => {
                3u8.hash(h);
                hash_f32(h, *thickness);
            }
            ModKind::Smooth { factor, iterations } => {
                4u8.hash(h);
                hash_f32(h, *factor);
                iterations.hash(h);
            }
            ModKind::Displace { strength, scale, seed } => {
                5u8.hash(h);
                hash_f32(h, *strength);
                hash_f32(h, *scale);
                seed.hash(h);
            }
            ModKind::Wave { height, width, speed } => {
                6u8.hash(h);
                hash_f32(h, *height);
                hash_f32(h, *width);
                hash_f32(h, *speed);
            }
            ModKind::Twist { angle_deg } => {
                7u8.hash(h);
                hash_f32(h, *angle_deg);
            }
            ModKind::Bend { axis, angle_deg } => {
                8u8.hash(h);
                axis.hash(h);
                hash_f32(h, *angle_deg);
            }
            ModKind::Taper { axis, factor } => {
                9u8.hash(h);
                axis.hash(h);
                hash_f32(h, *factor);
            }
            ModKind::Weld { distance } => {
                10u8.hash(h);
                hash_f32(h, *distance);
            }
            ModKind::Decimate { ratio } => {
                11u8.hash(h);
                hash_f32(h, *ratio);
            }
            ModKind::Boolean { target, op } => {
                12u8.hash(h);
                target.hash(h);
                let op_tag: u8 = match op {
                    BooleanOp::Union => 0,
                    BooleanOp::Difference => 1,
                    BooleanOp::Intersection => 2,
                };
                op_tag.hash(h);
            }
            ModKind::Curve { target, axis } => {
                13u8.hash(h);
                target.hash(h);
                axis.hash(h);
            }
            ModKind::Triangulate => {
                14u8.hash(h);
            }
            ModKind::Lattice { target, strength } => {
                15u8.hash(h);
                target.hash(h);
                hash_f32(h, *strength);
            }
            ModKind::Shrinkwrap { target, mode, offset } => {
                16u8.hash(h);
                target.hash(h);
                let mode_tag: u8 = match mode {
                    ShrinkMode::Nearest => 0,
                    ShrinkMode::Project => 1,
                };
                mode_tag.hash(h);
                hash_f32(h, *offset);
            }
            ModKind::Hook { target, rest, radius, strength } => {
                17u8.hash(h);
                target.hash(h);
                match rest {
                    Some(m) => {
                        1u8.hash(h);
                        hash_mat4(h, *m);
                    }
                    None => 0u8.hash(h),
                }
                hash_f32(h, *radius);
                hash_f32(h, *strength);
            }
            ModKind::Cast { shape, factor, radius } => {
                18u8.hash(h);
                let shape_tag: u8 = match shape {
                    CastShape::Sphere => 0,
                    CastShape::Cylinder => 1,
                    CastShape::Cube => 2,
                };
                shape_tag.hash(h);
                hash_f32(h, *factor);
                hash_f32(h, *radius);
            }
            ModKind::Screw { angle_deg, offset, steps, iterations } => {
                19u8.hash(h);
                hash_f32(h, *angle_deg);
                hash_f32(h, *offset);
                steps.hash(h);
                iterations.hash(h);
            }
            ModKind::Wireframe { thickness, depth } => {
                20u8.hash(h);
                hash_f32(h, *thickness);
                hash_f32(h, *depth);
            }
            ModKind::Skin { radius } => {
                21u8.hash(h);
                hash_f32(h, *radius);
            }
            ModKind::Bevel { width, segments, profile } => {
                22u8.hash(h);
                hash_f32(h, *width);
                segments.hash(h);
                hash_f32(h, *profile);
            }
            ModKind::Nodes { graph } => {
                23u8.hash(h);
                let dom_tag: u8 = match graph.domain {
                    Domain::Material => 0,
                    Domain::Geometry => 1,
                };
                dom_tag.hash(h);
                graph.nodes.len().hash(h);
                for node in &graph.nodes {
                    node.id.hash(h);
                    node.kind.hash(h);
                    node.mode.hash(h);
                    node.values.len().hash(h);
                    for v in &node.values {
                        for c in v {
                            hash_f32(h, *c);
                        }
                    }
                    node.ramp.len().hash(h);
                    for (pos, col) in &node.ramp {
                        hash_f32(h, *pos);
                        for c in col {
                            hash_f32(h, *c);
                        }
                    }
                }
                graph.links.len().hash(h);
                for link in &graph.links {
                    link.from.hash(h);
                    link.from_sock.hash(h);
                    link.to.hash(h);
                    link.to_sock.hash(h);
                }
            }
        }
    }
}

impl Modifier {
    /// Zero-allocation deterministic hash of this modifier's enabled state and
    /// all evaluation parameters (using `f32::to_bits()`).
    pub fn hash_state<H: Hasher>(&self, h: &mut H) {
        self.enabled.hash(h);
        self.kind.hash_state(h);
    }
}

#[inline]
fn hash_f32<H: Hasher>(h: &mut H, v: f32) {
    h.write_u32(v.to_bits());
}

#[inline]
fn hash_vec3<H: Hasher>(h: &mut H, v: Vec3) {
    h.write_u32(v.x.to_bits());
    h.write_u32(v.y.to_bits());
    h.write_u32(v.z.to_bits());
}

#[inline]
fn hash_mat4<H: Hasher>(h: &mut H, m: Mat4) {
    for c in m.to_cols_array() {
        h.write_u32(c.to_bits());
    }
}

/// Evaluate the stack. `frame` drives time-based modifiers.
pub fn evaluate(base: &Mesh, mods: &[Modifier], frame: f32) -> Mesh {
    evaluate_with(base, mods, frame, &|_| None, &|_| None, &EvalCtx::none())
}

/// Evaluate the stack with resolver callbacks for target objects (Boolean mesh, Curve).
/// `ctx` carries world matrices and lattice data for the deform modifiers.
pub fn evaluate_with(
    base: &Mesh,
    mods: &[Modifier],
    frame: f32,
    resolve_mesh: ResolveMesh,
    resolve_curve: ResolveCurve,
    ctx: &EvalCtx,
) -> Mesh {
    let mut m = base.clone();
    for md in mods.iter().filter(|m| m.enabled) {
        m = apply_with(&m, &md.kind, frame, resolve_mesh, resolve_curve, ctx);
    }
    m
}

pub fn apply(m: &Mesh, kind: &ModKind, frame: f32) -> Mesh {
    apply_with(m, kind, frame, &|_| None, &|_| None, &EvalCtx::none())
}

pub fn apply_with(
    m: &Mesh,
    kind: &ModKind,
    frame: f32,
    resolve_mesh: ResolveMesh,
    resolve_curve: ResolveCurve,
    ctx: &EvalCtx,
) -> Mesh {
    match *kind {
        ModKind::Subdivision { levels, render_levels } => {
            let wanted = if ctx.quality.render { render_levels.unwrap_or(levels) } else { levels };
            // The face budget keeps the app responsive on modest computers.
            let lv = limited_levels(m, wanted, ctx.quality.max_faces);
            let mut out = if lv == 0 {
                m.clone()
            } else {
                let mut cur = m.subdivide(true);
                for _ in 1..lv {
                    cur = cur.subdivide(true);
                }
                cur
            };
            out.smooth = true;
            out
        }
        ModKind::Mirror { axis, merge } => {
            let mut out: Option<Mesh> = None;
            for (i, &on) in axis.iter().enumerate() {
                if on {
                    out = Some(mirror(out.as_ref().unwrap_or(m), i, merge));
                }
            }
            out.unwrap_or_else(|| m.clone())
        }
        ModKind::Array { count, offset } => {
            let count = count.clamp(1, 1000) as usize;
            let nv = m.verts.len();
            let nf = m.faces.len();
            let has_uv = !m.uvs.is_empty();
            let has_fm = m.has_face_materials();
            let mut verts = Vec::with_capacity(nv.saturating_mul(count));
            let mut faces = Vec::with_capacity(nf.saturating_mul(count));
            let mut uvs = if has_uv { Vec::with_capacity(nf.saturating_mul(count)) } else { Vec::new() };
            let mut face_materials =
                if has_fm { Vec::with_capacity(nf.saturating_mul(count)) } else { Vec::new() };
            for i in 0..count {
                let base = verts.len() as u32;
                let shift = offset * i as f32;
                verts.extend(m.verts.iter().map(|&v| v + shift));
                for f in &m.faces {
                    faces.push(f.iter().map(|&idx| idx + base).collect());
                }
                if has_uv {
                    for (fi, f) in m.faces.iter().enumerate() {
                        if let Some(u) = m.uvs.get(fi).filter(|u| u.len() == f.len()) {
                            uvs.push(u.clone());
                        } else {
                            uvs.push(m.face_uvs(fi));
                        }
                    }
                }
                if has_fm {
                    for fi in 0..nf {
                        face_materials.push(m.face_material(fi));
                    }
                }
            }
            let mut out = Mesh { verts, faces, smooth: m.smooth, uvs, face_materials, ..Default::default() };
            out.compact_face_materials();
            out
        }
        ModKind::Solidify { thickness } => solidify(m, thickness),
        ModKind::Smooth { factor, iterations } => smooth(m, factor, iterations),
        ModKind::Displace { strength, scale, seed } => {
            let mut out = m.clone();
            if strength == 0.0 {
                return out;
            }
            let n = m.vertex_normals();
            for (v, nrm) in out.verts.iter_mut().zip(n) {
                *v += nrm * noise3(*v * scale, seed) * strength;
            }
            out
        }
        ModKind::Wave { height, width, speed } => {
            let mut out = m.clone();
            let t = frame * speed;
            let inv_w = std::f32::consts::TAU / width.max(0.01);
            for v in &mut out.verts {
                let d = (v.x * v.x + v.y * v.y).sqrt();
                v.z += height * (d * inv_w - t).sin();
            }
            out
        }
        ModKind::Twist { angle_deg } => {
            let mut out = m.clone();
            if let Some((lo, hi)) = m.bounds() {
                let h = (hi.z - lo.z).max(1e-6);
                let scale = angle_deg.to_radians() / h;
                for v in &mut out.verts {
                    let a = scale * (v.z - lo.z);
                    let (s, c) = a.sin_cos();
                    *v = Vec3::new(v.x * c - v.y * s, v.x * s + v.y * c, v.z);
                }
            }
            out
        }
        ModKind::Bend { axis, angle_deg } => bend(m, axis, angle_deg),
        ModKind::Taper { axis, factor } => taper(m, axis, factor),
        ModKind::Weld { distance } => weld(m, distance),
        ModKind::Decimate { ratio } => crate::decimate::decimate(m, ratio),
        ModKind::Boolean { target, op } => {
            if let Some(target_id) = target {
                if let Some(other) = resolve_mesh(target_id) {
                    if let Ok(res) = csg::boolean(m, &other, op) {
                        return res;
                    }
                }
            }
            m.clone()
        }
        ModKind::Curve { target, axis } => {
            let pts = target.and_then(resolve_curve);
            curve_deform(m, pts.as_deref(), axis)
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
        ModKind::Bevel { width, segments, profile } => deform::bevel_ex(
            m,
            deform::BevelParams {
                width,
                segments: segments.clamp(1, 8),
                profile: profile.clamp(0.0, 1.0),
                ..Default::default()
            },
        ),
        ModKind::Nodes { ref graph } => graph.eval_geometry(m),
        ModKind::Triangulate => {
            let tc = m.tri_count();
            let mut faces = Vec::with_capacity(tc);
            let has_uv = !m.uvs.is_empty();
            let has_fm = m.has_face_materials();
            let mut uvs = if has_uv { Vec::with_capacity(tc) } else { Vec::new() };
            let mut face_materials = if has_fm { Vec::with_capacity(tc) } else { Vec::new() };
            for (fi, f) in m.faces.iter().enumerate() {
                if f.len() < 3 {
                    continue;
                }
                let mat = if has_fm { m.face_material(fi) } else { 0 };
                let u_slice = if has_uv {
                    m.uvs.get(fi).filter(|u| u.len() == f.len()).map(Vec::as_slice)
                } else {
                    None
                };
                m.for_each_face_tri(f, |[i0, i1, i2]| {
                    faces.push(vec![f[i0], f[i1], f[i2]]);
                    if has_uv {
                        if let Some(u) = u_slice {
                            uvs.push(vec![u[i0], u[i1], u[i2]]);
                        } else {
                            uvs.push(vec![m.uv_corner(fi, i0), m.uv_corner(fi, i1), m.uv_corner(fi, i2)]);
                        }
                    }
                    if has_fm {
                        face_materials.push(mat);
                    }
                });
            }
            // Vertices keep their indices: groups, seams, masks and colours stay valid.
            let mut out = Mesh {
                verts: m.verts.clone(),
                faces,
                smooth: m.smooth,
                uvs,
                sculpt_mask: m.sculpt_mask.clone(),
                seams: m.seams.clone(),
                sharp_edges: m.sharp_edges.clone(),
                vertex_groups: m.vertex_groups.clone(),
                vcolors: m.vcolors.clone(),
                face_materials,
                rev: crate::mesh::MeshRev::next(),
            };
            out.compact_face_materials();
            out
        }
    }
}

pub fn bend(m: &Mesh, axis: usize, angle_deg: f32) -> Mesh {
    if angle_deg.abs() < 0.01 {
        return m.clone();
    }
    let Some((mn, mx)) = m.bounds() else {
        return m.clone();
    };
    let axis = axis.min(2);
    let up = (axis + 1) % 3;
    let lo = mn[axis];
    let hi = mx[axis];
    let len = (hi - lo).max(1e-5);
    let mid = (lo + hi) * 0.5;
    let total = angle_deg.to_radians();
    let r = len / total;
    let inv_r = total / len;
    let mut out = m.clone();
    for v in &mut out.verts {
        let s = v[axis] - mid;
        let h = v[up];
        let (sin_p, cos_p) = (s * inv_r).sin_cos();
        let rh = r - h;
        v[axis] = mid + rh * sin_p;
        v[up] = r - rh * cos_p;
    }
    out
}

pub fn taper(m: &Mesh, axis: usize, factor: f32) -> Mesh {
    let Some((mn, mx)) = m.bounds() else {
        return m.clone();
    };
    let axis = axis.min(2);
    let a1 = (axis + 1) % 3;
    let a2 = (axis + 2) % 3;
    let lo = mn[axis];
    let hi = mx[axis];
    let inv_len = 1.0 / (hi - lo).max(1e-5);
    let mut out = m.clone();
    for v in &mut out.verts {
        let t = (v[axis] - lo) * inv_len;
        let s = (1.0 + factor * t).max(0.0);
        v[a1] *= s;
        v[a2] *= s;
    }
    out
}

pub fn weld(m: &Mesh, dist: f32) -> Mesh {
    let mut out = m.clone();
    out.merge_by_distance(dist.max(1e-6));
    out
}

fn catmull_rom(pts: &[Vec3], t: f32) -> Vec3 {
    if pts.is_empty() {
        return Vec3::ZERO;
    }
    if pts.len() == 1 {
        return pts[0];
    }
    let n = pts.len();
    let num_spans = n - 1;
    let clamped_t = t.clamp(0.0, 1.0);
    let span_f = clamped_t * num_spans as f32;
    let span_idx = (span_f.floor() as usize).min(num_spans - 1);
    let u = span_f - span_idx as f32;

    let p0 = if span_idx > 0 { pts[span_idx - 1] } else { pts[0] };
    let p1 = pts[span_idx];
    let p2 = pts[span_idx + 1];
    let p3 = if span_idx + 2 < n { pts[span_idx + 2] } else { pts[n - 1] };

    let u2 = u * u;
    let u3 = u2 * u;
    0.5 * (2.0 * p1
        + (-p0 + p2) * u
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * u2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * u3)
}

pub fn curve_deform(m: &Mesh, custom_pts: Option<&[Vec3]>, axis: usize) -> Mesh {
    let default_curve = [
        Vec3::new(-1.0, 0.0, 0.0),
        Vec3::new(-0.35, 0.6, 0.2),
        Vec3::new(0.35, -0.2, -0.2),
        Vec3::new(1.0, 0.4, 0.0),
    ];
    let pts = match custom_pts {
        Some(p) if p.len() >= 2 => p,
        _ => &default_curve,
    };

    let Some((mn, mx)) = m.bounds() else {
        return m.clone();
    };
    let axis = axis.min(2);
    let lo = mn[axis];
    let hi = mx[axis];
    let len = (hi - lo).max(1e-5);

    const SAMPLES: usize = 64;
    let mut path = Vec::with_capacity(SAMPLES + 1);
    for i in 0..=SAMPLES {
        let t = i as f32 / SAMPLES as f32;
        path.push(catmull_rom(pts, t));
    }

    let mut tangs = Vec::with_capacity(path.len());
    for i in 0..path.len() {
        let prev = if i > 0 { path[i - 1] } else { path[0] };
        let next = if i + 1 < path.len() { path[i + 1] } else { path[path.len() - 1] };
        tangs.push((next - prev).normalize_or(Vec3::X));
    }

    let mut nrms = Vec::with_capacity(path.len());
    let up = if tangs[0].z.abs() < 0.9 { Vec3::Z } else { Vec3::Y };
    nrms.push(tangs[0].cross(up).normalize_or(Vec3::Y));
    for i in 1..path.len() {
        let v = nrms[i - 1] - tangs[i] * nrms[i - 1].dot(tangs[i]);
        nrms.push(v.normalize_or(nrms[i - 1]));
    }

    let mut binorms = Vec::with_capacity(path.len());
    for i in 0..path.len() {
        binorms.push(tangs[i].cross(nrms[i]).normalize_or(Vec3::Z));
    }

    let u_axis = (axis + 1) % 3;
    let w_axis = (axis + 2) % 3;

    let inv_len = 1.0 / len;
    let samples_f = SAMPLES as f32;
    let mut out = m.clone();
    for v in &mut out.verts {
        let t = ((v[axis] - lo) * inv_len).clamp(0.0, 1.0);
        let sample_f = t * samples_f;
        let idx = (sample_f.floor() as usize).min(SAMPLES);
        let frac = sample_f - idx as f32;
        let next_idx = (idx + 1).min(SAMPLES);

        let p = path[idx].lerp(path[next_idx], frac);
        let n = nrms[idx].lerp(nrms[next_idx], frac).normalize_or(nrms[idx]);
        let b = binorms[idx].lerp(binorms[next_idx], frac).normalize_or(binorms[idx]);

        let du = v[u_axis];
        let dw = v[w_axis];

        *v = p + n * du + b * dw;
    }
    out
}

fn mirror(m: &Mesh, axis: usize, merge: bool) -> Mesh {
    let eps = 1e-4;
    let n = m.verts.len() as u32;
    let has_uv = !m.uvs.is_empty();
    let has_fm = m.has_face_materials();
    let mut out = m.clone();
    out.verts.reserve(m.verts.len());
    out.faces.reserve(m.faces.len());
    if has_uv {
        out.uvs.reserve(m.faces.len());
    }
    if has_fm {
        out.face_materials.resize(m.faces.len(), 0);
        out.face_materials.reserve(m.faces.len());
    }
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
        let nf: Vec<u32> = f.iter().rev().map(|&i| remap[i as usize]).collect();
        out.faces.push(nf);
        if has_uv {
            let u: Vec<Vec2> = if let Some(src) = m.uvs.get(fi).filter(|u| u.len() == f.len()) {
                src.iter().rev().copied().collect()
            } else {
                let mut u = m.face_uvs(fi);
                u.reverse();
                u
            };
            out.push_face_uv(u);
        }
        if has_fm {
            out.face_materials.push(m.face_material(fi));
        }
    }
    out.compact_face_materials();
    out
}

fn solidify(m: &Mesh, t: f32) -> Mesh {
    let normals = m.vertex_normals();
    let n = m.verts.len() as u32;
    let has_uv = !m.uvs.is_empty();
    let has_fm = m.has_face_materials();
    let mut out = m.clone();
    out.verts.reserve(m.verts.len());
    out.faces.reserve(m.faces.len());
    if has_uv {
        out.uvs.reserve(m.faces.len());
    }
    if has_fm {
        out.face_materials.resize(m.faces.len(), 0);
        out.face_materials.reserve(m.faces.len());
    }
    for (v, nrm) in m.verts.iter().zip(&normals) {
        out.verts.push(*v - *nrm * t);
    }
    for (fi, f) in m.faces.iter().enumerate() {
        out.faces.push(f.iter().rev().map(|&i| i + n).collect());
        if has_uv {
            let u: Vec<Vec2> = if let Some(src) = m.uvs.get(fi).filter(|u| u.len() == f.len()) {
                src.iter().rev().copied().collect()
            } else {
                let mut u = m.face_uvs(fi);
                u.reverse();
                u
            };
            out.push_face_uv(u);
        }
        if has_fm {
            out.face_materials.push(m.face_material(fi));
        }
    }
    // Rim on open edges.
    struct RimEdge {
        count: u32,
        face: u32,
        corner: u32,
        verts: [u32; 2],
    }
    let est_edges = m.faces.len().saturating_mul(2).max(m.verts.len());
    let mut count: FastHashMap<(u32, u32), RimEdge> = fast_map_with_capacity(est_edges);
    for (fi, f) in m.faces.iter().enumerate() {
        let len = f.len();
        for i in 0..len {
            let (a, b) = (f[i], f[if i + 1 < len { i + 1 } else { 0 }]);
            let entry = count.entry(ekey(a, b)).or_insert(RimEdge {
                count: 0,
                face: fi as u32,
                corner: i as u32,
                verts: [a, b],
            });
            entry.count += 1;
        }
    }
    for (_, rim) in count {
        if rim.count == 1 {
            let [a, b] = rim.verts;
            out.faces.push(vec![b, a, a + n, b + n]);
            if has_uv {
                let f_len = m.faces[rim.face as usize].len();
                let k_idx = rim.corner as usize;
                let k_next = if k_idx + 1 < f_len { k_idx + 1 } else { 0 };
                let u0 = m.uv_corner(rim.face as usize, k_idx);
                let u1 = m.uv_corner(rim.face as usize, k_next);
                out.push_face_uv(vec![u1, u0, u0, u1]);
            }
            if has_fm {
                out.face_materials.push(m.face_material(rim.face as usize));
            }
        }
    }
    out.compact_face_materials();
    out
}

fn smooth(m: &Mesh, factor: f32, iterations: u32) -> Mesh {
    let iters = iterations.min(50);
    let fac = factor.clamp(0.0, 1.0);
    let mut out = m.clone();
    if iters == 0 || m.verts.is_empty() {
        return out;
    }
    let nv = m.verts.len();
    let edges = m.edges();
    // Build flat CSR adjacency: zero per-vertex Vec heap allocations.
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
    let mut cur = out.verts;
    let mut next = vec![Vec3::ZERO; nv];
    for _ in 0..iters {
        for i in 0..nv {
            let start = offsets[i] as usize;
            let end = offsets[i + 1] as usize;
            if start == end {
                next[i] = cur[i];
                continue;
            }
            let mut sum = Vec3::ZERO;
            for &j in &adj[start..end] {
                sum += cur[j as usize];
            }
            let avg = sum / (end - start) as f32;
            next[i] = cur[i].lerp(avg, fac);
        }
        std::mem::swap(&mut cur, &mut next);
    }
    out.verts = cur;
    out
}

#[inline]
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
#[inline]
pub fn noise3(p: Vec3, seed: u32) -> f32 {
    let f = p.floor();
    let t = p - f;
    let s = t * t * (Vec3::splat(3.0) - 2.0 * t);
    let (x, y, z) = (f.x as i32, f.y as i32, f.z as i32); // saturating casts (NaN -> 0)
    let x1 = x.wrapping_add(1);
    let y1 = y.wrapping_add(1);
    let z1 = z.wrapping_add(1);
    let c000 = hash(x, y, z, seed);
    let c100 = hash(x1, y, z, seed);
    let c010 = hash(x, y1, z, seed);
    let c110 = hash(x1, y1, z, seed);
    let c001 = hash(x, y, z1, seed);
    let c101 = hash(x1, y, z1, seed);
    let c011 = hash(x, y1, z1, seed);
    let c111 = hash(x1, y1, z1, seed);
    let c00 = c000 + (c100 - c000) * s.x;
    let c10 = c010 + (c110 - c010) * s.x;
    let c01 = c001 + (c101 - c001) * s.x;
    let c11 = c011 + (c111 - c011) * s.x;
    let c0 = c00 + (c10 - c00) * s.y;
    let c1 = c01 + (c11 - c01) * s.y;
    c0 + (c1 - c0) * s.z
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

    #[test]
    fn bend_bends_along_axis() {
        let c = primitives::cube(2.0);
        let r = apply(&c, &ModKind::Bend { axis: 0, angle_deg: 90.0 }, 0.0);
        assert_eq!(r.verts.len(), c.verts.len());
        // Bending turns vertices around the arc
        assert_ne!(r.verts, c.verts);
    }

    #[test]
    fn taper_thins_one_end() {
        let c = primitives::cube(2.0);
        let r = apply(&c, &ModKind::Taper { axis: 2, factor: -0.5 }, 0.0);
        let top_z = r.bounds().unwrap().1.z;
        let bot_z = r.bounds().unwrap().0.z;
        let top_x_span = r.verts.iter().filter(|v| (v.z - top_z).abs() < 1e-3).map(|v| v.x).fold(0.0f32, |acc, x| acc.max(x.abs()));
        let bot_x_span = r.verts.iter().filter(|v| (v.z - bot_z).abs() < 1e-3).map(|v| v.x).fold(0.0f32, |acc, x| acc.max(x.abs()));
        assert!(top_x_span < bot_x_span);
    }

    #[test]
    fn weld_merges_close_vertices() {
        let mut c1 = primitives::cube(1.0);
        let c2 = primitives::cube(1.0);
        c1.append(&c2);
        assert_eq!(c1.verts.len(), 16);
        let r = apply(&c1, &ModKind::Weld { distance: 0.01 }, 0.0);
        assert_eq!(r.verts.len(), 8);
    }

    #[test]
    fn decimate_reduces_mesh() {
        let s = primitives::uv_sphere(16, 16, 1.0);
        let initial_tris = s.tri_count();
        let r = apply(&s, &ModKind::Decimate { ratio: 0.5 }, 0.0);
        assert!(r.tri_count() < initial_tris);
    }

    #[test]
    fn boolean_modifier_applies_via_resolver() {
        let a = primitives::cube(2.0);
        let mut b = primitives::cube(1.0);
        b.transform(glam::Mat4::from_translation(Vec3::new(0.0, 0.0, 0.0)));
        let b_id = 42;

        let res = evaluate_with(
            &a,
            &[Modifier {
                kind: ModKind::Boolean {
                    target: Some(b_id),
                    op: BooleanOp::Difference,
                },
                enabled: true,
            }],
            0.0,
            &|id| if id == b_id { Some(b.clone()) } else { None },
            &|_| None,
            &EvalCtx::none(),
        );
        assert!(res.faces.len() > 6);
    }

    #[test]
    fn curve_modifier_deforms() {
        let c = primitives::cube(1.0);
        let r = apply(&c, &ModKind::Curve { target: None, axis: 0 }, 0.0);
        assert_eq!(r.verts.len(), c.verts.len());
        assert_ne!(r.verts, c.verts);
    }
}

#[cfg(test)]
mod subsurf_tests {
    use super::*;
    use crate::primitives;

    fn subdiv(levels: u32, render_levels: Option<u32>) -> ModKind {
        ModKind::Subdivision { levels, render_levels }
    }

    #[test]
    fn view_and_render_levels_differ() {
        let cube = primitives::cube(2.0);
        let k = subdiv(1, Some(3));
        let view = apply_with(&cube, &k, 0.0, &|_| None, &|_| None, &EvalCtx::none());
        let ctx = EvalCtx { quality: SubdivQuality::RENDER, ..EvalCtx::none() };
        let render = apply_with(&cube, &k, 0.0, &|_| None, &|_| None, &ctx);
        assert_eq!(view.faces.len(), 6 * 4);
        assert_eq!(render.faces.len(), 6 * 4 * 4 * 4);
        // Without a render level the view's level is used.
        let same = apply_with(&cube, &subdiv(2, None), 0.0, &|_| None, &|_| None, &ctx);
        assert_eq!(same.faces.len(), 6 * 16);
    }

    #[test]
    fn face_budget_limits_levels() {
        let cube = primitives::cube(2.0);
        assert_eq!(limited_levels(&cube, 4, 1_000_000), 4);
        // 6 * 4^3 = 384 faces fit in 400, level 4 (1536) does not.
        assert_eq!(limited_levels(&cube, 4, 400), 3);
        assert_eq!(limited_levels(&cube, 4, 5), 0);
        let ctx = EvalCtx { quality: SubdivQuality { render: false, max_faces: 100 }, ..EvalCtx::none() };
        let out = apply_with(&cube, &subdiv(5, None), 0.0, &|_| None, &|_| None, &ctx);
        assert_eq!(out.faces.len(), 96);
        assert!(limited_levels(&Mesh::default(), 3, 10) <= MAX_SUBDIV_LEVEL);
    }

    #[test]
    fn old_files_without_render_levels_load() {
        let m: Modifier = serde_json::from_str(r#"{"kind":{"Subdivision":{"levels":2}},"enabled":true}"#).unwrap();
        assert_eq!(m.kind, subdiv(2, None));
        let back: Modifier = serde_json::from_str(&serde_json::to_string(&Modifier { kind: subdiv(1, Some(4)), enabled: true }).unwrap()).unwrap();
        assert_eq!(back.kind, subdiv(1, Some(4)));
    }

    #[test]
    fn keeps_uv_seams_marks_groups_and_volume() {
        let mut cube = primitives::cube(2.0);
        cube.unwrap_box(None);
        let had_uvs = cube.has_uvs();
        assert!(had_uvs);
        cube.vertex_groups.push(crate::mesh_ops::VertexGroup::new("g"));
        cube.vertex_groups[0].weights.insert(0, 1.0);
        let e = (0u32, cube.faces[0].iter().copied().find(|&v| v != 0).unwrap());
        let key = (e.0.min(e.1), e.0.max(e.1));
        cube.seams.insert(key);
        cube.sharp_edges.insert(key);
        let s = cube.subdivide(true);
        assert_eq!(s.uvs.len(), s.faces.len());
        for (f, u) in s.faces.iter().zip(&s.uvs) {
            assert_eq!(f.len(), u.len());
        }
        assert_eq!(s.seams.len(), 2);
        assert_eq!(s.sharp_edges.len(), 2);
        assert!(s.seams.iter().all(|&(a, b)| a < s.verts.len() as u32 && b < s.verts.len() as u32));
        assert_eq!(s.vertex_groups.len(), 1);
        assert_eq!(s.vertex_groups[0].weights[&0], 1.0);
        assert!(s.vertex_groups[0].weights.len() > 1, "new points inherit weight");
        assert!(s.vertex_groups[0].weights.values().all(|w| (0.0..=1.0).contains(w)));
    }

    #[test]
    fn uv_seam_edge_points_do_not_blend_across_the_seam() {
        // Two quads sharing an edge but with disconnected UV islands.
        let mut m = Mesh {
            verts: vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y, Vec3::new(2.0, 0.0, 0.0), Vec3::new(2.0, 1.0, 0.0)],
            faces: vec![vec![0, 1, 2, 3], vec![1, 4, 5, 2]],
            ..Default::default()
        };
        use glam::Vec2;
        m.uvs = vec![
            vec![Vec2::new(0.0, 0.0), Vec2::new(0.4, 0.0), Vec2::new(0.4, 1.0), Vec2::new(0.0, 1.0)],
            vec![Vec2::new(0.6, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.6, 1.0)],
        ];
        let s = m.subdivide(true);
        // Every UV stays inside its own island: x in [0, 0.4] or [0.6, 1].
        for u in s.uvs.iter().flatten() {
            assert!(u.x <= 0.4 + 1e-6 || u.x >= 0.6 - 1e-6, "UV {u:?} crossed the seam gap");
        }
    }

    #[test]
    fn sharp_edge_stays_crisp_and_smooth_edge_rounds() {
        let flat = |sharp: bool| {
            let mut c = primitives::cube(2.0);
            if sharp {
                let es: Vec<(u32, u32)> = c.faces.iter().flat_map(|f| (0..f.len()).map(move |i| (f[i].min(f[(i + 1) % f.len()]), f[i].max(f[(i + 1) % f.len()])))).collect();
                c.sharp_edges.extend(es);
            }
            c.subdivide(true)
        };
        let (soft, hard) = (flat(false), flat(true));
        // All edges sharp: the eight corners do not move at all.
        assert!(hard.verts[..8].iter().zip(&primitives::cube(2.0).verts).all(|(a, b)| a.distance(*b) < 1e-6));
        assert!(soft.verts[0].length() < hard.verts[0].length() - 0.1);
    }

    #[test]
    fn limit_surface_is_smooth_and_closed() {
        // Catmull-Clark of a closed manifold stays closed: V - E + F = 2.
        let mut m = primitives::cube(2.0);
        for _ in 0..3 {
            m = m.subdivide(true);
            let mut edges = std::collections::HashSet::new();
            for f in &m.faces {
                for i in 0..f.len() {
                    edges.insert((f[i].min(f[(i + 1) % f.len()]), f[i].max(f[(i + 1) % f.len()])));
                }
            }
            assert_eq!(m.verts.len() as i64 - edges.len() as i64 + m.faces.len() as i64, 2);
        }
        // Converges to the known cube limit radius (about 0.6 of the corner distance... bounded sphere-like).
        let r: Vec<f32> = m.verts.iter().map(|v| v.length()).collect();
        let (lo, hi) = (r.iter().cloned().fold(f32::MAX, f32::min), r.iter().cloned().fold(0.0, f32::max));
        assert!(hi / lo < 1.35, "ratio {}", hi / lo);
    }

    #[test]
    fn modifier_hash_state_deterministic_and_sensitive_to_all_params() {
        use std::collections::hash_map::DefaultHasher;
        let hash_mod = |m: &Modifier| -> u64 {
            let mut h = DefaultHasher::new();
            m.hash_state(&mut h);
            h.finish()
        };

        // Every template variant hashes deterministically and distinctly from other variants.
        let mut seen = std::collections::HashSet::new();
        for (_, make) in ModKind::TEMPLATES {
            let m = Modifier { kind: make(), enabled: true };
            let h1 = hash_mod(&m);
            let h2 = hash_mod(&m);
            assert_eq!(h1, h2);
            assert!(seen.insert(h1), "duplicate hash for template {}", m.kind.name());
            // Toggling `enabled` changes the hash.
            let disabled = Modifier { kind: m.kind.clone(), enabled: false };
            assert_ne!(h1, hash_mod(&disabled));
        }

        // Parameter mutations across representative modifier kinds.
        let cases: Vec<(ModKind, ModKind)> = vec![
            (
                ModKind::Subdivision { levels: 1, render_levels: None },
                ModKind::Subdivision { levels: 2, render_levels: None },
            ),
            (
                ModKind::Subdivision { levels: 1, render_levels: None },
                ModKind::Subdivision { levels: 1, render_levels: Some(3) },
            ),
            (
                ModKind::Mirror { axis: [true, false, false], merge: true },
                ModKind::Mirror { axis: [true, true, false], merge: true },
            ),
            (
                ModKind::Array { count: 3, offset: Vec3::X },
                ModKind::Array { count: 3, offset: Vec3::new(1.5, 0.0, 0.0) },
            ),
            (
                ModKind::Boolean { target: Some(1), op: BooleanOp::Union },
                ModKind::Boolean { target: Some(1), op: BooleanOp::Difference },
            ),
            (
                ModKind::Shrinkwrap { target: Some(2), mode: ShrinkMode::Nearest, offset: 0.0 },
                ModKind::Shrinkwrap { target: Some(2), mode: ShrinkMode::Project, offset: 0.0 },
            ),
            (
                ModKind::Hook { target: Some(3), rest: None, radius: 1.0, strength: 0.5 },
                ModKind::Hook { target: Some(3), rest: Some(Mat4::IDENTITY), radius: 1.0, strength: 0.5 },
            ),
            (
                ModKind::Cast { shape: CastShape::Sphere, factor: 0.5, radius: 1.0 },
                ModKind::Cast { shape: CastShape::Cube, factor: 0.5, radius: 1.0 },
            ),
            (
                ModKind::Bevel { width: 0.1, segments: 1, profile: 0.5 },
                ModKind::Bevel { width: 0.25, segments: 1, profile: 0.5 },
            ),
            (
                ModKind::Bevel { width: 0.1, segments: 1, profile: 0.5 },
                ModKind::Bevel { width: 0.1, segments: 3, profile: 0.5 },
            ),
            (
                ModKind::Bevel { width: 0.1, segments: 2, profile: 0.5 },
                ModKind::Bevel { width: 0.1, segments: 2, profile: 0.25 },
            ),
        ];
        for (a, b) in cases {
            let ha = hash_mod(&Modifier { kind: a.clone(), enabled: true });
            let hb = hash_mod(&Modifier { kind: b.clone(), enabled: true });
            assert_ne!(ha, hb, "expected distinct hashes for {a:?} vs {b:?}");
        }

        // Geometry Nodes graph changes update the hash.
        let mut g1 = crate::nodes::NodeGraph::default_geometry();
        let g2 = g1.clone();
        assert_eq!(
            hash_mod(&Modifier { kind: ModKind::Nodes { graph: Box::new(g1.clone()) }, enabled: true }),
            hash_mod(&Modifier { kind: ModKind::Nodes { graph: Box::new(g2) }, enabled: true })
        );
        g1.add_node(crate::nodes::NodeKind::Transform, [10.0, 20.0]);
        assert_ne!(
            hash_mod(&Modifier { kind: ModKind::Nodes { graph: Box::new(g1) }, enabled: true }),
            hash_mod(&Modifier { kind: ModKind::Nodes { graph: Box::new(crate::nodes::NodeGraph::default_geometry()) }, enabled: true })
        );
    }

    #[test]
    fn bevel_legacy_json_deserializes_with_default_segments_and_profile() {
        let kind: ModKind = serde_json::from_str(r#"{"Bevel":{"width":0.1}}"#).unwrap();
        assert_eq!(kind, ModKind::Bevel { width: 0.1, segments: 1, profile: 0.5 });
    }

    #[test]
    fn bevel_multi_segment_increases_geometry_and_changes_hash() {
        use std::collections::hash_map::DefaultHasher;
        let cube = crate::primitives::cube(2.0);
        let k1 = ModKind::Bevel { width: 0.15, segments: 1, profile: 0.5 };
        let k3 = ModKind::Bevel { width: 0.15, segments: 3, profile: 0.5 };
        let k3_concave = ModKind::Bevel { width: 0.15, segments: 3, profile: 0.15 };
        let m1 = apply(&cube, &k1, 0.0);
        let m3 = apply(&cube, &k3, 0.0);
        assert!(m3.faces.len() > m1.faces.len(), "segments=3 ({}) should exceed segments=1 ({})", m3.faces.len(), m1.faces.len());
        assert!(m3.verts.len() > m1.verts.len(), "segments=3 verts ({}) should exceed segments=1 ({})", m3.verts.len(), m1.verts.len());

        let hash_k = |k: &ModKind| {
            let mut h = DefaultHasher::new();
            k.hash_state(&mut h);
            h.finish()
        };
        assert_ne!(hash_k(&k1), hash_k(&k3));
        assert_ne!(hash_k(&k3), hash_k(&k3_concave));
    }
}
