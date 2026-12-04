//! Node graphs: material nodes (texture, mix, color ramp, coordinates, noise,
//! Principled -> output) and basic geometry nodes (primitives, transform,
//! distribute points on faces, instance on points, join).
//!
//! A graph is plain data (nodes, links, frames). A material graph can be
//! evaluated per UV on the CPU ([`NodeGraph::sample_material`]), baked to
//! textures ([`NodeGraph::bake`]) or compiled to a GLSL function
//! ([`NodeGraph::to_glsl`]). A geometry graph runs as a non-destructive
//! modifier ([`NodeGraph::eval_geometry`]).

use crate::mesh::Mesh;
use crate::primitives::Primitive;
use glam::{Mat4, Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Domain {
    Material,
    Geometry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SockTy {
    Float,
    Vector,
    Color,
    Shader,
    Geometry,
}

impl SockTy {
    /// Socket color in the editor (RGB).
    pub fn color(self) -> [u8; 3] {
        match self {
            SockTy::Float => [160, 160, 160],
            SockTy::Vector => [110, 110, 230],
            SockTy::Color => [230, 200, 60],
            SockTy::Shader => [90, 210, 120],
            SockTy::Geometry => [40, 200, 190],
        }
    }
    fn compatible(a: SockTy, b: SockTy) -> bool {
        let num = |t| matches!(t, SockTy::Float | SockTy::Vector | SockTy::Color);
        a == b || (num(a) && num(b))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NodeKind {
    // material
    TexCoord,
    Fresnel,
    Noise,
    Voronoi,
    Texture,
    Mix,
    ColorRamp,
    Math,
    Mapping,
    VectorMath,
    Bump,
    Value,
    Rgb,
    MacroInputs,
    Remap,
    Principled,
    MaterialOutput,
    // geometry
    GroupInput,
    GroupOutput,
    PrimitiveNode,
    SubdivideGeo,
    SetShadeSmooth,
    MergeByDistance,
    Transform,
    DistributePoints,
    InstanceOnPoints,
    Join,
}

#[derive(Clone, Copy, Debug)]
pub struct SockDef {
    pub name: &'static str,
    pub ty: SockTy,
    pub default: [f32; 4],
}

const fn sd(name: &'static str, ty: SockTy, d: [f32; 4]) -> SockDef {
    SockDef { name, ty, default: d }
}
const G: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

impl NodeKind {
    pub const MATERIAL: [NodeKind; 17] = [
        NodeKind::TexCoord,
        NodeKind::Fresnel,
        NodeKind::Value,
        NodeKind::Rgb,
        NodeKind::MacroInputs,
        NodeKind::Noise,
        NodeKind::Voronoi,
        NodeKind::Texture,
        NodeKind::Mix,
        NodeKind::ColorRamp,
        NodeKind::Math,
        NodeKind::Remap,
        NodeKind::Mapping,
        NodeKind::VectorMath,
        NodeKind::Bump,
        NodeKind::Principled,
        NodeKind::MaterialOutput,
    ];
    pub const GEOMETRY: [NodeKind; 10] = [
        NodeKind::GroupInput,
        NodeKind::GroupOutput,
        NodeKind::PrimitiveNode,
        NodeKind::SubdivideGeo,
        NodeKind::SetShadeSmooth,
        NodeKind::MergeByDistance,
        NodeKind::Transform,
        NodeKind::Join,
        NodeKind::DistributePoints,
        NodeKind::InstanceOnPoints,
    ];

    pub fn domain(self) -> Domain {
        if Self::MATERIAL.contains(&self) { Domain::Material } else { Domain::Geometry }
    }

    pub fn name(self) -> &'static str {
        match self {
            NodeKind::TexCoord => "Texture Coordinate",
            NodeKind::Fresnel => "Fresnel",
            NodeKind::Noise => "Noise Texture",
            NodeKind::Voronoi => "Voronoi Texture",
            NodeKind::Texture => "Pattern Texture",
            NodeKind::Mix => "Mix Color",
            NodeKind::ColorRamp => "Color Ramp",
            NodeKind::Math => "Math",
            NodeKind::Mapping => "Mapping",
            NodeKind::VectorMath => "Vector Math",
            NodeKind::Bump => "Bump",
            NodeKind::Value => "Value",
            NodeKind::Rgb => "RGB",
            NodeKind::MacroInputs => "Macro Inputs",
            NodeKind::Remap => "Remap",
            NodeKind::Principled => "Principled BSDF",
            NodeKind::MaterialOutput => "Material Output",
            NodeKind::GroupInput => "Group Input",
            NodeKind::GroupOutput => "Group Output",
            NodeKind::PrimitiveNode => "Primitive",
            NodeKind::SubdivideGeo => "Subdivide Mesh",
            NodeKind::SetShadeSmooth => "Set Shade Smooth",
            NodeKind::MergeByDistance => "Merge by Distance",
            NodeKind::Transform => "Transform Geometry",
            NodeKind::DistributePoints => "Distribute Points on Faces",
            NodeKind::InstanceOnPoints => "Instance on Points",
            NodeKind::Join => "Join Geometry",
        }
    }

    /// Menu group in the Add menu.
    pub fn category(self) -> &'static str {
        match self {
            NodeKind::TexCoord | NodeKind::Fresnel | NodeKind::Value | NodeKind::Rgb | NodeKind::MacroInputs => "Input",
            NodeKind::Noise | NodeKind::Voronoi | NodeKind::Texture => "Texture",
            NodeKind::Mix | NodeKind::ColorRamp => "Color",
            NodeKind::Math | NodeKind::Remap => "Converter",
            NodeKind::Mapping | NodeKind::VectorMath | NodeKind::Bump => "Vector",
            NodeKind::Principled | NodeKind::MaterialOutput => "Shader",
            NodeKind::GroupInput | NodeKind::GroupOutput => "Group",
            NodeKind::PrimitiveNode
            | NodeKind::SubdivideGeo
            | NodeKind::SetShadeSmooth
            | NodeKind::MergeByDistance => "Mesh",
            NodeKind::Transform | NodeKind::Join => "Geometry",
            NodeKind::DistributePoints | NodeKind::InstanceOnPoints => "Points",
        }
    }

    /// Names of the node's modes (a drop-down), empty if it has none.
    pub fn modes(self) -> &'static [&'static str] {
        match self {
            NodeKind::Texture => &["Checker", "Stripes", "Dots", "Gradient", "Bricks", "Waves"],
            NodeKind::Mix => &["Mix", "Add", "Multiply", "Subtract", "Screen", "Overlay"],
            NodeKind::Math => &[
                "Add",
                "Subtract",
                "Multiply",
                "Divide",
                "Power",
                "Sine",
                "Cosine",
                "Abs",
                "Min",
                "Max",
                "Smoothstep",
                "Clamp",
            ],
            NodeKind::VectorMath => &[
                "Add",
                "Subtract",
                "Multiply",
                "Scale",
                "Dot",
                "Length",
                "Normalize",
                "Distance",
            ],
            NodeKind::PrimitiveNode => &["Cube", "Sphere", "Cylinder", "Cone", "Torus", "Plane"],
            NodeKind::SubdivideGeo => &["Catmull-Clark", "Simple"],
            NodeKind::SetShadeSmooth => &["Smooth", "Flat"],
            NodeKind::Remap => &["Clamp", "Unclamped"],
            _ => &[],
        }
    }

    /// Value/RGB/MacroInputs nodes keep their values in fields, not in input sockets.
    pub fn field_only(self) -> bool {
        matches!(self, NodeKind::Value | NodeKind::Rgb | NodeKind::MacroInputs)
    }

    /// Every fixed text of the nodes (names, groups, modes, sockets) so the
    /// interface can be translated.
    pub fn texts() -> Vec<&'static str> {
        let mut v = vec![];
        for k in Self::MATERIAL.iter().chain(Self::GEOMETRY.iter()) {
            v.push(k.name());
            v.push(k.category());
            v.extend(k.modes());
            v.extend(k.input_defs().iter().map(|s| s.name));
            v.extend(k.output_defs().iter().map(|s| s.0));
        }
        v
    }

    pub fn input_defs(self) -> &'static [SockDef] {
        use SockTy::*;
        const EMPTY: &[SockDef] = &[];
        const FRESNEL: &[SockDef] = &[sd("IOR", Float, [1.45, 0.0, 0.0, 1.0])];
        const NOISE: &[SockDef] = &[
            sd("Vector", Vector, G),
            sd("Scale", Float, [5.0, 0.0, 0.0, 1.0]),
            sd("Detail", Float, [2.0, 0.0, 0.0, 1.0]),
        ];
        const VORONOI: &[SockDef] = &[
            sd("Vector", Vector, G),
            sd("Scale", Float, [5.0, 0.0, 0.0, 1.0]),
            sd("Randomness", Float, [1.0, 0.0, 0.0, 1.0]),
        ];
        const TEXTURE: &[SockDef] = &[
            sd("Vector", Vector, G),
            sd("Scale", Float, [5.0, 0.0, 0.0, 1.0]),
            sd("Color 1", Color, [0.05, 0.05, 0.05, 1.0]),
            sd("Color 2", Color, [0.95, 0.95, 0.95, 1.0]),
        ];
        const MIX: &[SockDef] = &[
            sd("Factor", Float, [0.5, 0.0, 0.0, 1.0]),
            sd("A", Color, [0.5, 0.5, 0.5, 1.0]),
            sd("B", Color, [0.5, 0.5, 0.5, 1.0]),
        ];
        const RAMP: &[SockDef] = &[sd("Factor", Float, [0.5, 0.0, 0.0, 1.0])];
        const MATH: &[SockDef] = &[
            sd("A", Float, [0.5, 0.0, 0.0, 1.0]),
            sd("B", Float, [1.0, 0.0, 0.0, 1.0]),
        ];
        const MAPPING: &[SockDef] = &[
            sd("Vector", Vector, G),
            sd("Location", Vector, G),
            sd("Rotation", Vector, G),
            sd("Scale", Vector, [1.0, 1.0, 1.0, 1.0]),
        ];
        const VEC_MATH: &[SockDef] = &[
            sd("A", Vector, G),
            sd("B", Vector, G),
            sd("Scale", Float, [1.0, 0.0, 0.0, 1.0]),
        ];
        const BUMP: &[SockDef] = &[
            sd("Strength", Float, [1.0, 0.0, 0.0, 1.0]),
            sd("Distance", Float, [1.0, 0.0, 0.0, 1.0]),
            sd("Height", Float, G),
        ];
        const VALUE: &[SockDef] = &[sd("Value", Float, [1.0, 0.0, 0.0, 1.0])];
        const RGB: &[SockDef] = &[sd("Color", Color, [0.8, 0.8, 0.8, 1.0])];
        const MACRO_IN: &[SockDef] = &[
            sd("Knob 0", Float, [0.5, 0.0, 0.0, 1.0]),
            sd("Knob 1", Float, [0.5, 0.0, 0.0, 1.0]),
            sd("Knob 2", Float, [0.5, 0.0, 0.0, 1.0]),
            sd("Knob 3", Float, [0.5, 0.0, 0.0, 1.0]),
        ];
        const REMAP: &[SockDef] = &[
            sd("Value", Float, [0.5, 0.0, 0.0, 1.0]),
            sd("From Min", Float, [0.0, 0.0, 0.0, 1.0]),
            sd("From Max", Float, [1.0, 0.0, 0.0, 1.0]),
            sd("To Min", Float, [0.0, 0.0, 0.0, 1.0]),
            sd("To Max", Float, [1.0, 0.0, 0.0, 1.0]),
            sd("Curve", Float, [1.0, 0.0, 0.0, 1.0]),
        ];
        const PRINCIPLED: &[SockDef] = &[
            sd("Base Color", Color, [0.8, 0.8, 0.8, 1.0]),
            sd("Metallic", Float, G),
            sd("Roughness", Float, [0.5, 0.0, 0.0, 1.0]),
            sd("Emission", Color, G),
            sd("Emission Strength", Float, [1.0, 0.0, 0.0, 1.0]),
            // Added later: files saved before have no values for these (defaults apply).
            sd("Transmission", Float, G),
            sd("IOR", Float, [1.5, 0.0, 0.0, 1.0]),
            sd("Subsurface", Float, G),
            sd("Clearcoat", Float, G),
            sd("Sheen", Float, G),
            sd("Specular", Float, [0.5, 0.0, 0.0, 1.0]),
            sd("Bump", Float, G),
        ];
        const MAT_OUT: &[SockDef] = &[sd("Surface", Shader, G)];
        const GRP_OUT: &[SockDef] = &[sd("Geometry", Geometry, G)];
        const PRIM: &[SockDef] = &[sd("Size", Float, [1.0, 0.0, 0.0, 1.0])];
        const SUBDIV: &[SockDef] = &[
            sd("Geometry", Geometry, G),
            sd("Levels", Float, [1.0, 0.0, 0.0, 1.0]),
        ];
        const SHADE_SMOOTH: &[SockDef] = &[sd("Geometry", Geometry, G)];
        const MERGE_DIST: &[SockDef] = &[
            sd("Geometry", Geometry, G),
            sd("Distance", Float, [0.001, 0.0, 0.0, 1.0]),
        ];
        const XFORM: &[SockDef] = &[
            sd("Geometry", Geometry, G),
            sd("Translation", Vector, G),
            sd("Rotation", Vector, G),
            sd("Scale", Vector, [1.0, 1.0, 1.0, 1.0]),
        ];
        const DIST: &[SockDef] = &[
            sd("Mesh", Geometry, G),
            sd("Density", Float, [10.0, 0.0, 0.0, 1.0]),
            sd("Seed", Float, G),
        ];
        const INST: &[SockDef] = &[
            sd("Points", Geometry, G),
            sd("Instance", Geometry, G),
            sd("Scale", Float, [0.2, 0.0, 0.0, 1.0]),
        ];
        const JOIN: &[SockDef] = &[
            sd("Geometry A", Geometry, G),
            sd("Geometry B", Geometry, G),
            sd("Geometry C", Geometry, G),
        ];
        match self {
            NodeKind::TexCoord | NodeKind::GroupInput => EMPTY,
            NodeKind::Fresnel => FRESNEL,
            NodeKind::Noise => NOISE,
            NodeKind::Voronoi => VORONOI,
            NodeKind::Texture => TEXTURE,
            NodeKind::Mix => MIX,
            NodeKind::ColorRamp => RAMP,
            NodeKind::Math => MATH,
            NodeKind::Mapping => MAPPING,
            NodeKind::VectorMath => VEC_MATH,
            NodeKind::Bump => BUMP,
            NodeKind::Value => VALUE,
            NodeKind::Rgb => RGB,
            NodeKind::MacroInputs => MACRO_IN,
            NodeKind::Remap => REMAP,
            NodeKind::Principled => PRINCIPLED,
            NodeKind::MaterialOutput => MAT_OUT,
            NodeKind::GroupOutput => GRP_OUT,
            NodeKind::PrimitiveNode => PRIM,
            NodeKind::SubdivideGeo => SUBDIV,
            NodeKind::SetShadeSmooth => SHADE_SMOOTH,
            NodeKind::MergeByDistance => MERGE_DIST,
            NodeKind::Transform => XFORM,
            NodeKind::DistributePoints => DIST,
            NodeKind::InstanceOnPoints => INST,
            NodeKind::Join => JOIN,
        }
    }

    pub fn output_defs(self) -> &'static [(&'static str, SockTy)] {
        use SockTy::*;
        const EMPTY: &[(&str, SockTy)] = &[];
        const UV: &[(&str, SockTy)] = &[("UV", Vector)];
        const FAC: &[(&str, SockTy)] = &[("Factor", Float)];
        const NOISE: &[(&str, SockTy)] = &[("Factor", Float), ("Color", Color)];
        const VORONOI: &[(&str, SockTy)] = &[("Distance", Float), ("Color", Color)];
        const TEX: &[(&str, SockTy)] = &[("Color", Color), ("Factor", Float)];
        const COL: &[(&str, SockTy)] = &[("Color", Color)];
        const VAL: &[(&str, SockTy)] = &[("Value", Float)];
        const MACRO_OUT: &[(&str, SockTy)] = &[
            ("Knob 0", Float),
            ("Knob 1", Float),
            ("Knob 2", Float),
            ("Knob 3", Float),
        ];
        const VEC: &[(&str, SockTy)] = &[("Vector", Vector)];
        const VEC_MATH: &[(&str, SockTy)] = &[("Vector", Vector), ("Value", Float)];
        const BUMP: &[(&str, SockTy)] = &[("Normal", Vector), ("Height", Float)];
        const BSDF: &[(&str, SockTy)] = &[("BSDF", Shader)];
        const GEO: &[(&str, SockTy)] = &[("Geometry", Geometry)];
        const PTS: &[(&str, SockTy)] = &[("Points", Geometry)];
        match self {
            NodeKind::TexCoord => UV,
            NodeKind::Fresnel => FAC,
            NodeKind::Noise => NOISE,
            NodeKind::Voronoi => VORONOI,
            NodeKind::Texture => TEX,
            NodeKind::Mix | NodeKind::ColorRamp | NodeKind::Rgb => COL,
            NodeKind::Math | NodeKind::Value | NodeKind::Remap => VAL,
            NodeKind::MacroInputs => MACRO_OUT,
            NodeKind::Mapping => VEC,
            NodeKind::VectorMath => VEC_MATH,
            NodeKind::Bump => BUMP,
            NodeKind::Principled => BSDF,
            NodeKind::MaterialOutput | NodeKind::GroupOutput => EMPTY,
            NodeKind::GroupInput
            | NodeKind::PrimitiveNode
            | NodeKind::SubdivideGeo
            | NodeKind::SetShadeSmooth
            | NodeKind::MergeByDistance
            | NodeKind::Transform
            | NodeKind::InstanceOnPoints
            | NodeKind::Join => GEO,
            NodeKind::DistributePoints => PTS,
        }
    }

    pub fn inputs(self) -> Vec<SockDef> {
        self.input_defs().to_vec()
    }

    pub fn outputs(self) -> Vec<(&'static str, SockTy)> {
        self.output_defs().to_vec()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: u32,
    pub kind: NodeKind,
    /// Position in the editor (top-left corner of the node).
    pub pos: [f32; 2],
    /// Drop-down choice (see [`NodeKind::modes`]).
    #[serde(default)]
    pub mode: u32,
    /// Value of every input while it has no link.
    pub values: Vec<[f32; 4]>,
    /// Color ramp stops (position, color), kept sorted.
    #[serde(default)]
    pub ramp: Vec<(f32, [f32; 4])>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub from: u32,
    pub from_sock: usize,
    pub to: u32,
    pub to_sock: usize,
}

/// A frame (comment box) around some nodes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub label: String,
    pub nodes: Vec<u32>,
    pub color: [u8; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeGraph {
    pub domain: Domain,
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    #[serde(default)]
    pub frames: Vec<Frame>,
    next_id: u32,
}

/// Result of evaluating a material graph at one point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MatSample {
    pub base: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emission: [f32; 3],
    pub emission_strength: f32,
    /// Principled layers: transmission, IOR, subsurface, clear coat, sheen, specular.
    pub layers: [f32; 6],
    /// Scalar bump/relief height (0 when unlinked).
    pub bump: f32,
}

type Val = [f32; 4];

#[inline]
fn uses_uv_default(kind: NodeKind, sock_name: &str) -> bool {
    sock_name == "Vector"
        && matches!(kind, NodeKind::Noise | NodeKind::Voronoi | NodeKind::Texture | NodeKind::Mapping)
}

fn conv(v: Val, from: SockTy, to: SockTy) -> Val {
    match (from, to) {
        (SockTy::Float, SockTy::Color | SockTy::Vector) => [v[0], v[0], v[0], 1.0],
        (SockTy::Color | SockTy::Vector, SockTy::Float) => [(v[0] + v[1] + v[2]) / 3.0, 0.0, 0.0, 1.0],
        _ => v,
    }
}

// ---------------------------------------------------------------- noise

const INV_24: f32 = 1.0 / 16777215.0;

#[inline]
fn hash3(x: i32, y: i32, z: i32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(374761393)
        .wrapping_add((y as u32).wrapping_mul(668265263))
        .wrapping_add((z as u32).wrapping_mul(2246822519));
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    h ^= h >> 16;
    (h & 0xffffff) as f32 * INV_24
}

#[inline]
fn vnoise(p: [f32; 3]) -> f32 {
    let f = [p[0].floor(), p[1].floor(), p[2].floor()];
    let i = [f[0] as i32, f[1] as i32, f[2] as i32];
    let tx = p[0] - f[0];
    let ty = p[1] - f[1];
    let tz = p[2] - f[2];
    let t = [tx * tx * (3.0 - 2.0 * tx), ty * ty * (3.0 - 2.0 * ty), tz * tz * (3.0 - 2.0 * tz)];
    let h = |dx, dy, dz| hash3(i[0] + dx, i[1] + dy, i[2] + dz);
    let l = |a: f32, b: f32, k: f32| a + (b - a) * k;
    let x00 = l(h(0, 0, 0), h(1, 0, 0), t[0]);
    let x10 = l(h(0, 1, 0), h(1, 1, 0), t[0]);
    let x01 = l(h(0, 0, 1), h(1, 0, 1), t[0]);
    let x11 = l(h(0, 1, 1), h(1, 1, 1), t[0]);
    l(l(x00, x10, t[1]), l(x01, x11, t[1]), t[2])
}

/// Fractal value noise in 0..1; `detail` is the number of extra octaves.
#[inline]
pub fn fbm(p: [f32; 3], detail: f32) -> f32 {
    let octaves = detail.clamp(0.0, 8.0).round() as i32 + 1;
    let (mut sum, mut amp, mut norm, mut q) = (0.0, 0.5, 0.0, p);
    for _ in 0..octaves {
        sum += amp * vnoise(q);
        norm += amp;
        amp *= 0.5;
        q = [q[0] * 2.0, q[1] * 2.0, q[2] * 2.0];
    }
    sum / norm
}

/// 2D Worley/Voronoi F1 cellular noise: returns `(distance, cell_color_rgb)`.
#[inline]
pub fn voronoi2(p: [f32; 2], randomness: f32) -> (f32, [f32; 3]) {
    let rand = randomness.clamp(0.0, 1.0);
    let fx = p[0].floor();
    let fy = p[1].floor();
    let ix = fx as i32;
    let iy = fy as i32;
    let lx = p[0] - fx;
    let ly = p[1] - fy;
    let mut min_d2 = 100.0f32;
    let mut best = (ix, iy);
    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = ix.wrapping_add(dx);
            let cy = iy.wrapping_add(dy);
            let ox = hash3(cx, cy, 11) * rand;
            let oy = hash3(cx, cy, 37) * rand;
            let rx = dx as f32 + ox - lx;
            let ry = dy as f32 + oy - ly;
            let d2 = rx * rx + ry * ry;
            if d2 < min_d2 {
                min_d2 = d2;
                best = (cx, cy);
            }
        }
    }
    let col = [hash3(best.0, best.1, 101), hash3(best.0, best.1, 211), hash3(best.0, best.1, 307)];
    (min_d2.sqrt(), col)
}

/// Schlick dielectric Fresnel reflectance in `0..=1` for index of refraction
/// `ior` and clamped `N·V` cosine `ndotv`.
#[inline]
pub fn fresnel_schlick(ior: f32, ndotv: f32) -> f32 {
    let eta = if ior.is_finite() { ior.max(1e-4) } else { 1.45 };
    if (eta - 1.0).abs() < 1e-5 {
        return 0.0;
    }
    let r0 = (1.0 - eta) / (1.0 + eta);
    let f0 = r0 * r0;
    let c = (1.0 - ndotv.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let c2 = c * c;
    (f0 + (1.0 - f0) * c2 * c2 * c).clamp(0.0, 1.0)
}

/// Affine 2D/3D coordinate mapping: scale -> XYZ Euler rotation (degrees) -> translate.
#[inline]
fn mapping_transform(v: [f32; 3], loc: [f32; 3], rot_deg: [f32; 3], scale: [f32; 3]) -> [f32; 3] {
    let mut x = v[0] * scale[0];
    let mut y = v[1] * scale[1];
    let mut z = v[2] * scale[2];
    const DEG2RAD: f32 = std::f32::consts::PI / 180.0;
    let (sx, cx) = (rot_deg[0] * DEG2RAD).sin_cos();
    let (y1, z1) = (y * cx - z * sx, y * sx + z * cx);
    y = y1;
    z = z1;
    let (sy, cy) = (rot_deg[1] * DEG2RAD).sin_cos();
    let (x2, z2) = (x * cy + z * sy, -x * sy + z * cy);
    x = x2;
    z = z2;
    let (sz, cz) = (rot_deg[2] * DEG2RAD).sin_cos();
    let (x3, y3) = (x * cz - y * sz, x * sz + y * cz);
    [x3 + loc[0], y3 + loc[1], z + loc[2]]
}

#[inline]
fn eval_math(mode: u32, a: f32, b: f32) -> f32 {
    let r = match mode {
        0 => a + b,
        1 => a - b,
        2 => a * b,
        3 => {
            if b.abs() > 1e-6 {
                a / b
            } else {
                0.0
            }
        }
        4 => {
            if a > 0.0 {
                a.powf(b)
            } else if b == 0.0 {
                1.0
            } else {
                0.0
            }
        }
        5 => a.sin(),
        6 => a.cos(),
        7 => a.abs(),
        8 => a.min(b),
        9 => a.max(b),
        10 => {
            let t = (a / b.max(1e-6)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        }
        11 => a.clamp(0.0, b.max(0.0)),
        _ => a + b,
    };
    if r.is_finite() { r } else { 0.0 }
}

/// Remap `val` from `[in_min, in_max]` into `[out_min, out_max]` with power `curve`
/// and optional clamping of the normalized `0..=1` factor.
#[inline]
pub fn eval_remap(
    val: f32,
    in_min: f32,
    in_max: f32,
    out_min: f32,
    out_max: f32,
    curve: f32,
    clamp: bool,
) -> f32 {
    let span = in_max - in_min;
    let mut t = if span.abs() > 1e-6 { (val - in_min) / span } else { 0.0 };
    if clamp {
        t = t.clamp(0.0, 1.0);
    }
    let c = curve.max(0.01);
    let shaped = if t >= 0.0 { t.powf(c) } else { -(-t).powf(c) };
    let r = out_min + (out_max - out_min) * shaped;
    if r.is_finite() { r } else { out_min }
}

#[inline]
fn eval_vec_math(mode: u32, a: [f32; 3], b: [f32; 3], scale: f32) -> ([f32; 3], f32) {
    match mode {
        0 => ([a[0] + b[0], a[1] + b[1], a[2] + b[2]], 0.0),
        1 => ([a[0] - b[0], a[1] - b[1], a[2] - b[2]], 0.0),
        2 => ([a[0] * b[0], a[1] * b[1], a[2] * b[2]], 0.0),
        3 => ([a[0] * scale, a[1] * scale, a[2] * scale], 0.0),
        4 => ([0.0; 3], a[0] * b[0] + a[1] * b[1] + a[2] * b[2]),
        5 => ([0.0; 3], (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()),
        6 => {
            let len = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            if len > 1e-6 {
                ([a[0] / len, a[1] / len, a[2] / len], 0.0)
            } else {
                ([0.0; 3], 0.0)
            }
        }
        7 => {
            let (dx, dy, dz) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
            ([0.0; 3], (dx * dx + dy * dy + dz * dz).sqrt())
        }
        _ => ([a[0] + b[0], a[1] + b[1], a[2] + b[2]], 0.0),
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
fn fract(x: f32) -> f32 {
    x - x.floor()
}

/// Pattern factor (0..1) at scaled coordinates `(x, y)`.
fn pattern_fac(mode: u32, x: f32, y: f32) -> f32 {
    match mode {
        0 => ((x.floor() as i32 + y.floor() as i32) & 1) as f32,
        1 => (fract(x) >= 0.5) as i32 as f32,
        2 => {
            let d = ((fract(x) - 0.5).powi(2) + (fract(y) - 0.5).powi(2)).sqrt();
            1.0 - smoothstep(0.28, 0.32, d)
        }
        3 => fract(x),
        4 => {
            let bx = fract(x + 0.5 * ((y.floor() as i32 & 1) as f32));
            let by = fract(y);
            (bx >= 0.05 && by >= 0.1) as i32 as f32
        }
        _ => 0.5 + 0.5 * ((x + y) * std::f32::consts::TAU).sin(),
    }
}

fn blend(mode: u32, a: Val, b: Val) -> Val {
    let mut o = [0.0, 0.0, 0.0, 1.0];
    for i in 0..3 {
        o[i] = match mode {
            1 => a[i] + b[i],
            2 => a[i] * b[i],
            3 => a[i] - b[i],
            4 => 1.0 - (1.0 - a[i]) * (1.0 - b[i]),
            5 => {
                if a[i] < 0.5 {
                    2.0 * a[i] * b[i]
                } else {
                    1.0 - 2.0 * (1.0 - a[i]) * (1.0 - b[i])
                }
            }
            _ => b[i],
        };
    }
    o
}

fn ramp_color(stops: &[(f32, [f32; 4])], f: f32) -> Val {
    let Some(first) = stops.first() else { return [f, f, f, 1.0] };
    let mut c = first.1;
    for w in stops.windows(2) {
        if f >= w[0].0 {
            let t = ((f - w[0].0) / (w[1].0 - w[0].0).max(1e-6)).clamp(0.0, 1.0);
            for (k, ck) in c.iter_mut().enumerate() {
                *ck = w[0].1[k] + (w[1].1[k] - w[0].1[k]) * t;
            }
        }
    }
    c
}

// ---------------------------------------------------------------- graph

impl NodeGraph {
    pub fn new(domain: Domain) -> Self {
        Self { domain, nodes: vec![], links: vec![], frames: vec![], next_id: 1 }
    }

    /// Material graph that matches a plain material: Principled -> Output.
    pub fn default_material() -> Self {
        let mut g = Self::new(Domain::Material);
        let p = g.add_node(NodeKind::Principled, [0.0, 0.0]).unwrap();
        let o = g.add_node(NodeKind::MaterialOutput, [260.0, 20.0]).unwrap();
        g.connect(p, 0, o, 0).unwrap();
        g
    }

    /// Geometry graph that passes the mesh through: Input -> Output.
    pub fn default_geometry() -> Self {
        let mut g = Self::new(Domain::Geometry);
        let i = g.add_node(NodeKind::GroupInput, [0.0, 0.0]).unwrap();
        let o = g.add_node(NodeKind::GroupOutput, [260.0, 0.0]).unwrap();
        g.connect(i, 0, o, 0).unwrap();
        g
    }

    pub fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }
    pub fn node_mut(&mut self, id: u32) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    pub fn add_node(&mut self, kind: NodeKind, pos: [f32; 2]) -> Option<u32> {
        if kind.domain() != self.domain {
            return None;
        }
        // One output / input node per graph.
        if matches!(kind, NodeKind::MaterialOutput | NodeKind::GroupOutput | NodeKind::GroupInput)
            && self.nodes.iter().any(|n| n.kind == kind)
        {
            return None;
        }
        let id = self.next_id;
        self.next_id += 1;
        let ramp = if kind == NodeKind::ColorRamp {
            vec![(0.0, [0.0, 0.0, 0.0, 1.0]), (1.0, [1.0, 1.0, 1.0, 1.0])]
        } else {
            vec![]
        };
        self.nodes.push(Node { id, kind, pos, mode: 0, values: kind.input_defs().iter().map(|s| s.default).collect(), ramp });
        Some(id)
    }

    pub fn remove_node(&mut self, id: u32) {
        self.nodes.retain(|n| n.id != id);
        self.links.retain(|l| l.from != id && l.to != id);
        for f in &mut self.frames {
            f.nodes.retain(|n| *n != id);
        }
        self.frames.retain(|f| !f.nodes.is_empty());
    }

    /// Copy a node (no links), a little offset. Output/input nodes are unique.
    pub fn duplicate_node(&mut self, id: u32) -> Option<u32> {
        let n = self.node(id)?.clone();
        let new = self.add_node(n.kind, [n.pos[0] + 30.0, n.pos[1] + 30.0])?;
        let m = self.node_mut(new)?;
        m.mode = n.mode;
        m.values = n.values;
        m.ramp = n.ramp;
        Some(new)
    }

    /// Put the nodes in a new frame (a node is in one frame at most).
    pub fn add_frame(&mut self, nodes: &[u32], label: &str) {
        let nodes: Vec<u32> = nodes.iter().copied().filter(|n| self.node(*n).is_some()).collect();
        if nodes.is_empty() {
            return;
        }
        for f in &mut self.frames {
            f.nodes.retain(|n| !nodes.contains(n));
        }
        self.frames.retain(|f| !f.nodes.is_empty());
        self.frames.push(Frame { label: label.to_string(), nodes, color: [90, 90, 110] });
    }

    pub fn socket_ty(&self, node: u32, input: bool, sock: usize) -> Option<SockTy> {
        let k = self.node(node)?.kind;
        if input {
            k.input_defs().get(sock).map(|s| s.ty)
        } else {
            k.output_defs().get(sock).map(|s| s.1)
        }
    }

    /// Is `target` reachable from `start` following links downstream?
    fn reaches(&self, start: u32, target: u32) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![start];
        while let Some(n) = stack.pop() {
            if n == target {
                return true;
            }
            if seen.insert(n) {
                stack.extend(self.links.iter().filter(|l| l.from == n).map(|l| l.to));
            }
        }
        false
    }

    /// Can this output be linked to that input?
    pub fn can_connect(&self, from: u32, from_sock: usize, to: u32, to_sock: usize) -> Result<(), &'static str> {
        let (Some(a), Some(b)) = (self.socket_ty(from, false, from_sock), self.socket_ty(to, true, to_sock)) else {
            return Err("No such socket");
        };
        if from == to {
            return Err("Cannot link a node to itself");
        }
        if self.node(to).is_some_and(|n| n.kind.field_only()) {
            return Err("This node has no input sockets");
        }
        if !SockTy::compatible(a, b) {
            return Err("These sockets have different types");
        }
        if self.reaches(to, from) {
            return Err("This link would make a loop");
        }
        Ok(())
    }

    /// Link an output to an input (replaces what was linked to that input).
    pub fn connect(&mut self, from: u32, from_sock: usize, to: u32, to_sock: usize) -> Result<(), &'static str> {
        self.can_connect(from, from_sock, to, to_sock)?;
        self.links.retain(|l| !(l.to == to && l.to_sock == to_sock));
        self.links.push(Link { from, from_sock, to, to_sock });
        Ok(())
    }

    pub fn disconnect_input(&mut self, to: u32, to_sock: usize) -> Option<Link> {
        let i = self.links.iter().position(|l| l.to == to && l.to_sock == to_sock)?;
        Some(self.links.remove(i))
    }

    pub fn is_linked(&self, to: u32, to_sock: usize) -> bool {
        self.link_into(to, to_sock).is_some()
    }

    fn link_into(&self, to: u32, to_sock: usize) -> Option<Link> {
        self.links.iter().find(|l| l.to == to && l.to_sock == to_sock).copied()
    }

    // ------------------------------------------------------- material

    fn input_val(&self, n: &Node, i: usize, uv: [f32; 2], depth: usize) -> Val {
        let def = n.kind.input_defs();
        match self.link_into(n.id, i) {
            Some(l) if depth < 64 => {
                let from_ty = self.socket_ty(l.from, false, l.from_sock).unwrap_or(SockTy::Float);
                conv(self.output_val(l.from, l.from_sock, uv, depth + 1), from_ty, def[i].ty)
            }
            _ => {
                // Unlinked coordinates default to the UV.
                if uses_uv_default(n.kind, def[i].name) {
                    [uv[0], uv[1], 0.0, 1.0]
                } else {
                    n.values.get(i).copied().unwrap_or(def[i].default)
                }
            }
        }
    }

    fn output_val(&self, id: u32, sock: usize, uv: [f32; 2], depth: usize) -> Val {
        let Some(n) = self.node(id) else { return G };
        let inp = |i| self.input_val(n, i, uv, depth);
        match n.kind {
            NodeKind::TexCoord => [uv[0], uv[1], 0.0, 1.0],
            NodeKind::Fresnel => {
                let f = fresnel_schlick(inp(0)[0], 0.5);
                [f, f, f, 1.0]
            }
            NodeKind::Noise => {
                let (v, s, d) = (inp(0), inp(1)[0], inp(2)[0]);
                let f = fbm([v[0] * s, v[1] * s, v[2] * s], d);
                if sock == 0 {
                    [f, f, f, 1.0]
                } else {
                    let g = |o: f32| fbm([v[0] * s + o, v[1] * s + o * 0.7, v[2] * s + o * 1.3], d);
                    [f, g(17.3), g(41.9), 1.0]
                }
            }
            NodeKind::Voronoi => {
                let (v, s, r) = (inp(0), inp(1)[0], inp(2)[0]);
                let (d, col) = voronoi2([v[0] * s, v[1] * s], r);
                if sock == 0 {
                    [d, d, d, 1.0]
                } else {
                    [col[0], col[1], col[2], 1.0]
                }
            }
            NodeKind::Texture => {
                let (v, s, a, b) = (inp(0), inp(1)[0], inp(2), inp(3));
                let f = pattern_fac(n.mode, v[0] * s, v[1] * s);
                if sock == 1 {
                    [f, f, f, 1.0]
                } else {
                    let m = |k: usize| a[k] + (b[k] - a[k]) * f;
                    [m(0), m(1), m(2), 1.0]
                }
            }
            NodeKind::Mix => {
                let (f, a, b) = (inp(0)[0].clamp(0.0, 1.0), inp(1), inp(2));
                let r = blend(n.mode, a, b);
                let m = |k: usize| a[k] + (r[k] - a[k]) * f;
                [m(0), m(1), m(2), 1.0]
            }
            NodeKind::ColorRamp => ramp_color(&n.ramp, inp(0)[0]),
            NodeKind::Math => {
                let r = eval_math(n.mode, inp(0)[0], inp(1)[0]);
                [r, r, r, 1.0]
            }
            NodeKind::Mapping => {
                let (v, loc, rot, scale) = (inp(0), inp(1), inp(2), inp(3));
                let p = mapping_transform(
                    [v[0], v[1], v[2]],
                    [loc[0], loc[1], loc[2]],
                    [rot[0], rot[1], rot[2]],
                    [scale[0], scale[1], scale[2]],
                );
                [p[0], p[1], p[2], 1.0]
            }
            NodeKind::VectorMath => {
                let (a, b, s) = (inp(0), inp(1), inp(2)[0]);
                let (vec, val) = eval_vec_math(n.mode, [a[0], a[1], a[2]], [b[0], b[1], b[2]], s);
                if sock == 1 {
                    [val, val, val, 1.0]
                } else {
                    [vec[0], vec[1], vec[2], 1.0]
                }
            }
            NodeKind::Bump => {
                let strength = inp(0)[0].clamp(0.0, 1.0);
                let distance = inp(1)[0];
                let height = inp(2)[0];
                let h = height * strength * distance;
                let h = if h.is_finite() { h } else { 0.0 };
                [h, h, h, 1.0]
            }
            NodeKind::Value => {
                let v = inp(0)[0];
                [v, v, v, 1.0]
            }
            NodeKind::Rgb => inp(0),
            NodeKind::MacroInputs => {
                let k = sock.min(3);
                let v = inp(k);
                [v[0], v[1], v[2], 1.0]
            }
            NodeKind::Remap => {
                let r = eval_remap(
                    inp(0)[0],
                    inp(1)[0],
                    inp(2)[0],
                    inp(3)[0],
                    inp(4)[0],
                    inp(5)[0],
                    n.mode == 0,
                );
                [r, r, r, 1.0]
            }
            _ => G,
        }
    }

    /// Evaluate the material at a UV. `None` when the graph has no
    /// Principled node connected to the output.
    pub fn sample_material(&self, uv: [f32; 2]) -> Option<MatSample> {
        let p = self.principled()?;
        let inp = |i| self.input_val(p, i, uv, 0);
        let e = inp(3);
        let bump = inp(11)[0];
        Some(MatSample {
            base: inp(0),
            metallic: inp(1)[0].clamp(0.0, 1.0),
            roughness: inp(2)[0].clamp(0.0, 1.0),
            emission: [e[0], e[1], e[2]],
            emission_strength: inp(4)[0].max(0.0),
            layers: [
                inp(5)[0].clamp(0.0, 1.0),
                inp(6)[0].clamp(1.0, 3.0),
                inp(7)[0].clamp(0.0, 1.0),
                inp(8)[0].clamp(0.0, 1.0),
                inp(9)[0].clamp(0.0, 1.0),
                inp(10)[0].clamp(0.0, 1.0),
            ],
            bump: if bump.is_finite() { bump } else { 0.0 },
        })
    }

    /// The Principled node connected to the material output.
    pub fn principled(&self) -> Option<&Node> {
        let out = self.nodes.iter().find(|n| n.kind == NodeKind::MaterialOutput)?;
        let l = self.link_into(out.id, 0)?;
        self.node(l.from).filter(|n| n.kind == NodeKind::Principled)
    }

    /// Bake the graph into RGBA8 images of `size` x `size`: base color and
    /// emission color. Also returns the average metallic/roughness/emission
    /// strength to store in the plain material.
    pub fn bake(&self, size: u32) -> Option<Baked> {
        self.bake_internal(size, false).map(|p| p.baked)
    }

    /// Bake the graph into base/emission RGBA8 textures plus optional spatially
    /// varying grayscale RGBA8 PBR maps (`roughness_map`, `metallic_map`,
    /// `bump_map`) whenever those Principled inputs are linked and vary over UV.
    pub fn bake_pbr(&self, size: u32) -> Option<BakedPbr> {
        self.bake_internal(size, true)
    }

    fn bake_internal(&self, size: u32, want_pbr_maps: bool) -> Option<BakedPbr> {
        let p = self.principled()?;
        let compiled = CompiledMaterial::compile(self)?;
        let size = size.clamp(2, 1024);
        let side = size as usize;
        let n = side * side;
        let b8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;

        // Fast path: pure constant material (no UV-dependent ops at all).
        if !compiled.uses_uv {
            let mut regs = vec![G; compiled.ops.len()];
            let s = compiled.eval([0.5, 0.5], &mut regs);
            let bpx = [b8(s.base[0]), b8(s.base[1]), b8(s.base[2]), b8(s.base[3])];
            let mut base = vec![0u8; n * 4];
            for px in base.as_chunks_mut::<4>().0 {
                *px = bpx;
            }
            let any_emit = s.emission.iter().any(|c| *c > 0.0);
            let emission = if any_emit {
                let epx = [b8(s.emission[0]), b8(s.emission[1]), b8(s.emission[2]), 255];
                let mut emit = vec![0u8; n * 4];
                for px in emit.as_chunks_mut::<4>().0 {
                    *px = epx;
                }
                Some(emit)
            } else {
                None
            };
            return Some(BakedPbr {
                baked: Baked {
                    size,
                    base,
                    emission,
                    metallic: s.metallic,
                    roughness: s.roughness,
                    emission_strength: if any_emit { s.emission_strength } else { 0.0 },
                    layers: s.layers,
                },
                roughness_map: None,
                metallic_map: None,
                bump_map: None,
            });
        }

        let need_emit_buf = !compiled.emit_const_zero;
        let need_metal_map =
            want_pbr_maps && self.is_linked(p.id, 1) && src_varying(compiled.inputs[1], &compiled.varying);
        let need_rough_map =
            want_pbr_maps && self.is_linked(p.id, 2) && src_varying(compiled.inputs[2], &compiled.varying);
        let need_bump_map =
            want_pbr_maps && self.is_linked(p.id, 11) && src_varying(compiled.inputs[11], &compiled.varying);

        let mut base = vec![0u8; n * 4];
        let mut emit = if need_emit_buf { vec![0u8; n * 4] } else { Vec::new() };
        let mut rough_buf = if need_rough_map { vec![0u8; n * 4] } else { Vec::new() };
        let mut metal_buf = if need_metal_map { vec![0u8; n * 4] } else { Vec::new() };
        let mut bump_buf = if need_bump_map { vec![0u8; n * 4] } else { Vec::new() };
        let inv_size = 1.0 / size as f32;
        let n_regs = compiled.ops.len();

        #[derive(Default)]
        struct ChunkAcc {
            met: f64,
            rough: f64,
            stren: f64,
            layers: [f64; 6],
            any_emit: bool,
        }

        struct BakeSlices<'a> {
            base: &'a mut [u8],
            emit: Option<&'a mut [u8]>,
            rough: Option<&'a mut [u8]>,
            metal: Option<&'a mut [u8]>,
            bump: Option<&'a mut [u8]>,
        }

        let eval_rows = |y0: usize, mut slices: BakeSlices<'_>| -> ChunkAcc {
            let rows = slices.base.len() / (side * 4);
            let mut regs = vec![G; n_regs];
            let mut acc = ChunkAcc::default();
            for dy in 0..rows {
                let y = y0 + dy;
                let v = 1.0 - (y as f32 + 0.5) * inv_size;
                let row_start = dy * side * 4;
                let row_end = (dy + 1) * side * 4;
                let brow = &mut slices.base[row_start..row_end];
                let mut erow = slices.emit.as_deref_mut().map(|e| &mut e[row_start..row_end]);
                let mut rrow = slices.rough.as_deref_mut().map(|r| &mut r[row_start..row_end]);
                let mut mrow = slices.metal.as_deref_mut().map(|m| &mut m[row_start..row_end]);
                let mut hrow = slices.bump.as_deref_mut().map(|h| &mut h[row_start..row_end]);
                for x in 0..side {
                    let u = (x as f32 + 0.5) * inv_size;
                    let s = compiled.eval([u, v], &mut regs);
                    let o = x * 4;
                    brow[o] = b8(s.base[0]);
                    brow[o + 1] = b8(s.base[1]);
                    brow[o + 2] = b8(s.base[2]);
                    brow[o + 3] = b8(s.base[3]);
                    if let Some(er) = erow.as_deref_mut() {
                        er[o] = b8(s.emission[0]);
                        er[o + 1] = b8(s.emission[1]);
                        er[o + 2] = b8(s.emission[2]);
                        er[o + 3] = 255;
                        acc.any_emit |= s.emission[0] > 0.0 || s.emission[1] > 0.0 || s.emission[2] > 0.0;
                    }
                    if let Some(rr) = rrow.as_deref_mut() {
                        let g = b8(s.roughness);
                        rr[o] = g;
                        rr[o + 1] = g;
                        rr[o + 2] = g;
                        rr[o + 3] = 255;
                    }
                    if let Some(mr) = mrow.as_deref_mut() {
                        let g = b8(s.metallic);
                        mr[o] = g;
                        mr[o + 1] = g;
                        mr[o + 2] = g;
                        mr[o + 3] = 255;
                    }
                    if let Some(hr) = hrow.as_deref_mut() {
                        let g = b8(s.bump);
                        hr[o] = g;
                        hr[o + 1] = g;
                        hr[o + 2] = g;
                        hr[o + 3] = 255;
                    }
                    acc.met += s.metallic as f64;
                    acc.rough += s.roughness as f64;
                    acc.stren += s.emission_strength as f64;
                    for (dst, &val) in acc.layers.iter_mut().zip(&s.layers) {
                        *dst += val as f64;
                    }
                }
            }
            acc
        };

        let acc = if side >= 64 {
            let threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(2).min(8).min(side);
            let chunk_rows = side.div_ceil(threads);
            let mut results: Vec<ChunkAcc> = Vec::with_capacity(threads);
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(threads);
                let mut b_rem = base.as_mut_slice();
                let mut e_rem = need_emit_buf.then_some(emit.as_mut_slice());
                let mut r_rem = need_rough_map.then_some(rough_buf.as_mut_slice());
                let mut m_rem = need_metal_map.then_some(metal_buf.as_mut_slice());
                let mut h_rem = need_bump_map.then_some(bump_buf.as_mut_slice());
                let mut y = 0usize;
                while y < side {
                    let rows = chunk_rows.min(side - y);
                    let chunk_bytes = rows * side * 4;
                    let (b_cur, b_rest) = b_rem.split_at_mut(chunk_bytes);
                    b_rem = b_rest;
                    fn split_opt<'a>(opt: &mut Option<&'a mut [u8]>, n: usize) -> Option<&'a mut [u8]> {
                        let slice = opt.take()?;
                        let (c, rest) = slice.split_at_mut(n);
                        *opt = Some(rest);
                        Some(c)
                    }
                    let slices = BakeSlices {
                        base: b_cur,
                        emit: split_opt(&mut e_rem, chunk_bytes),
                        rough: split_opt(&mut r_rem, chunk_bytes),
                        metal: split_opt(&mut m_rem, chunk_bytes),
                        bump: split_opt(&mut h_rem, chunk_bytes),
                    };
                    let y0 = y;
                    handles.push(scope.spawn(move || eval_rows(y0, slices)));
                    y += rows;
                }
                for h in handles {
                    results.push(h.join().unwrap());
                }
            });
            let mut total = ChunkAcc::default();
            for r in results {
                total.met += r.met;
                total.rough += r.rough;
                total.stren += r.stren;
                total.any_emit |= r.any_emit;
                for (dst, &src) in total.layers.iter_mut().zip(&r.layers) {
                    *dst += src;
                }
            }
            total
        } else {
            let slices = BakeSlices {
                base: base.as_mut_slice(),
                emit: need_emit_buf.then_some(emit.as_mut_slice()),
                rough: need_rough_map.then_some(rough_buf.as_mut_slice()),
                metal: need_metal_map.then_some(metal_buf.as_mut_slice()),
                bump: need_bump_map.then_some(bump_buf.as_mut_slice()),
            };
            eval_rows(0, slices)
        };

        let k = n as f64;
        Some(BakedPbr {
            baked: Baked {
                size,
                base,
                emission: acc.any_emit.then_some(emit),
                metallic: (acc.met / k) as f32,
                roughness: (acc.rough / k) as f32,
                emission_strength: if acc.any_emit { (acc.stren / k) as f32 } else { 0.0 },
                layers: acc.layers.map(|v| (v / k) as f32),
            },
            roughness_map: need_rough_map.then_some(rough_buf),
            metallic_map: need_metal_map.then_some(metal_buf),
            bump_map: need_bump_map.then_some(bump_buf),
        })
    }

    // ----------------------------------------------------------- GLSL

    /// GLSL (330 / ES 300 compatible) source: helpers plus
    /// `void atlas_material(vec2 uv, out vec4 base, out float metallic,
    /// out float roughness, out vec3 emission)`. `None` if there is no
    /// Principled node connected to the output.
    pub fn to_glsl(&self) -> Option<String> {
        let p = self.principled()?;
        let mut c = Glsl::new(self, false);
        let args: Vec<String> = (0..5).map(|i| c.input(p, i)).collect();
        let mut s = String::from(GLSL_PRELUDE);
        if c.uses_fx_knobs {
            s.push_str("uniform vec4 u_fx_knobs[4];\n");
        }
        s.push_str("void atlas_material(vec2 uv, out vec4 base, out float metallic, out float roughness, out vec3 emission) {\n");
        for l in &c.lines {
            s.push_str("    ");
            s.push_str(l);
            s.push('\n');
        }
        s.push_str(&format!(
            "    base = {};\n    metallic = clamp(({}).x, 0.0, 1.0);\n    roughness = clamp(({}).x, 0.0, 1.0);\n    emission = ({}).rgb * max(({}).x, 0.0);\n}}\n",
            args[0], args[1], args[2], args[3], args[4]
        ));
        Some(s)
    }

    /// Full spatially-varying PBR GLSL (330 core / ES 300 compatible) compiler
    /// with deterministic cache hash, view-dependent `Fresnel(N, V)`, all 11
    /// Principled inputs, and optional scalar `bump_height`.
    pub fn to_glsl_pbr(&self) -> Option<GlslMaterial> {
        let p = self.principled()?;
        let mut c = Glsl::new(self, true);
        let args: Vec<String> = (0..12).map(|i| c.input(p, i)).collect();
        let uses_bump = c.uses_bump || self.is_linked(p.id, 11);
        let uses_view_normal = c.uses_view_normal;
        let uses_fx_knobs = c.uses_fx_knobs;
        let mut source = String::from(GLSL_PRELUDE);
        if uses_fx_knobs {
            source.push_str("uniform vec4 u_fx_knobs[4];\n");
        }
        source.push_str(
            "void atlas_material_pbr(vec2 uv, vec3 world_pos, vec3 N, vec3 V, out vec4 base, out float metallic, out float roughness, out vec3 emission, out float transmission, out float ior, out float subsurface, out float clearcoat, out float sheen, out float specular, out float bump_height) {\n",
        );
        for l in &c.lines {
            source.push_str("    ");
            source.push_str(l);
            source.push('\n');
        }
        source.push_str(&format!(
            "    base = {};\n    metallic = clamp(({}).x, 0.0, 1.0);\n    roughness = clamp(({}).x, 0.0, 1.0);\n    emission = ({}).rgb * max(({}).x, 0.0);\n    transmission = clamp(({}).x, 0.0, 1.0);\n    ior = clamp(({}).x, 1.0, 3.0);\n    subsurface = clamp(({}).x, 0.0, 1.0);\n    clearcoat = clamp(({}).x, 0.0, 1.0);\n    sheen = clamp(({}).x, 0.0, 1.0);\n    specular = clamp(({}).x, 0.0, 1.0);\n    bump_height = ({}).x;\n}}\n",
            args[0], args[1], args[2], args[3], args[4], args[5], args[6], args[7], args[8], args[9], args[10], args[11]
        ));
        let mut hash = fnv1a_64(source.as_bytes());
        hash ^= (u64::from(uses_fx_knobs) << 2) | (u64::from(uses_view_normal) << 1) | u64::from(uses_bump);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
        Some(GlslMaterial { source, hash, uses_view_normal, uses_bump, uses_fx_knobs })
    }

    // ------------------------------------------------------- geometry

    /// Run a geometry graph on `input`. A graph without a connected output
    /// returns the input unchanged.
    pub fn eval_geometry(&self, input: &Mesh) -> Mesh {
        let Some(out) = self.nodes.iter().find(|n| n.kind == NodeKind::GroupOutput) else { return input.clone() };
        match self.link_into(out.id, 0) {
            Some(l) => self.geo_out(l.from, input, 0),
            None => input.clone(),
        }
    }

    fn geo_in(&self, n: &Node, i: usize, input: &Mesh, depth: usize) -> Mesh {
        match self.link_into(n.id, i) {
            Some(l) if depth < 64 => self.geo_out(l.from, input, depth + 1),
            _ => Mesh::default(),
        }
    }

    fn num(&self, n: &Node, i: usize) -> [f32; 4] {
        // Numeric inputs of geometry nodes are fields (a link to a material
        // value is not possible across domains).
        n.values.get(i).copied().unwrap_or_else(|| n.kind.input_defs()[i].default)
    }

    fn geo_out(&self, id: u32, input: &Mesh, depth: usize) -> Mesh {
        let Some(n) = self.node(id) else { return Mesh::default() };
        match n.kind {
            NodeKind::GroupInput => input.clone(),
            NodeKind::PrimitiveNode => {
                let prim = [Primitive::Cube, Primitive::UvSphere, Primitive::Cylinder, Primitive::Cone, Primitive::Torus, Primitive::Plane]
                    [(n.mode as usize).min(5)];
                let mut m = prim.build();
                let s = self.num(n, 0)[0];
                m.transform(Mat4::from_scale(Vec3::splat(s)));
                m
            }
            NodeKind::SubdivideGeo => {
                let mut m = self.geo_in(n, 0, input, depth);
                let raw = self.num(n, 1)[0];
                let wanted = if raw.is_finite() { raw.round().clamp(0.0, 4.0) as u32 } else { 0 };
                let lv = crate::modifiers::limited_levels(&m, wanted, MAX_FACES);
                let smooth = n.mode == 0;
                for _ in 0..lv {
                    m = m.subdivide(smooth);
                }
                m
            }
            NodeKind::SetShadeSmooth => {
                let mut m = self.geo_in(n, 0, input, depth);
                m.smooth = n.mode == 0;
                m
            }
            NodeKind::MergeByDistance => {
                let mut m = self.geo_in(n, 0, input, depth);
                let raw = self.num(n, 1)[0];
                if raw.is_finite() && raw >= 0.0 {
                    m.merge_by_distance(raw);
                }
                m
            }
            NodeKind::Transform => {
                let mut m = self.geo_in(n, 0, input, depth);
                let t = self.num(n, 1);
                let r = self.num(n, 2);
                let s = self.num(n, 3);
                let rot = Quat::from_euler(glam::EulerRot::XYZ, r[0].to_radians(), r[1].to_radians(), r[2].to_radians());
                m.transform(Mat4::from_scale_rotation_translation(Vec3::new(s[0], s[1], s[2]), rot, Vec3::new(t[0], t[1], t[2])));
                m
            }
            NodeKind::DistributePoints => {
                let m = self.geo_in(n, 0, input, depth);
                distribute_points(&m, self.num(n, 1)[0], self.num(n, 2)[0] as u32)
            }
            NodeKind::InstanceOnPoints => {
                let pts = self.geo_in(n, 0, input, depth);
                let inst = self.geo_in(n, 1, input, depth);
                instance_on_points(&pts, &inst, self.num(n, 2)[0])
            }
            NodeKind::Join => {
                let mut m = Mesh::default();
                for i in 0..3 {
                    m.append(&self.geo_in(n, i, input, depth));
                }
                m
            }
            _ => Mesh::default(),
        }
    }
}

#[derive(Clone, Copy)]
enum OpSrc {
    Const(Val),
    /// `conv_mode`: 0 = raw `[u, v, 0, 1]`, 2 = vec->float `[(u+v)/3, 0, 0, 1]`.
    Uv(u8),
    /// `conv_mode`: 0 = raw, 1 = float->vec, 2 = vec->float.
    Reg { slot: usize, conv_mode: u8 },
}

#[inline]
fn src_varying(src: OpSrc, varying: &[bool]) -> bool {
    match src {
        OpSrc::Const(_) => false,
        OpSrc::Uv(_) => true,
        OpSrc::Reg { slot, .. } => varying[slot],
    }
}

enum MatOp {
    Fresnel { ior: OpSrc },
    NoiseFac { vec: OpSrc, scale: OpSrc, detail: OpSrc },
    NoiseColor { vec: OpSrc, scale: OpSrc, detail: OpSrc, fac_reg: Option<usize> },
    VoronoiDist { vec: OpSrc, scale: OpSrc, rand: OpSrc },
    VoronoiColor { vec: OpSrc, scale: OpSrc, rand: OpSrc },
    TextureColor { mode: u32, vec: OpSrc, scale: OpSrc, col_a: OpSrc, col_b: OpSrc },
    TextureFac { mode: u32, vec: OpSrc, scale: OpSrc },
    Mix { mode: u32, fac: OpSrc, a: OpSrc, b: OpSrc },
    ColorRamp { fac: OpSrc, stops: Vec<(f32, [f32; 4])> },
    Math { mode: u32, a: OpSrc, b: OpSrc },
    Mapping { vec: OpSrc, loc: OpSrc, rot: OpSrc, scale: OpSrc },
    VectorMath { mode: u32, sock: usize, a: OpSrc, b: OpSrc, scale: OpSrc },
    Bump { strength: OpSrc, distance: OpSrc, height: OpSrc },
    Value { v: OpSrc },
    Rgb { v: OpSrc },
    MacroInput { v: OpSrc },
    Remap {
        val: OpSrc,
        in_min: OpSrc,
        in_max: OpSrc,
        out_min: OpSrc,
        out_max: OpSrc,
        curve: OpSrc,
        clamp: bool,
    },
}

struct CompiledMaterial {
    ops: Vec<MatOp>,
    varying: Vec<bool>,
    inputs: [OpSrc; 12],
    uses_uv: bool,
    emit_const_zero: bool,
}

#[inline]
fn conv_mode(from: SockTy, to: SockTy) -> u8 {
    match (from, to) {
        (SockTy::Float, SockTy::Color | SockTy::Vector) => 1,
        (SockTy::Color | SockTy::Vector, SockTy::Float) => 2,
        _ => 0,
    }
}

#[inline]
fn apply_conv(v: Val, mode: u8) -> Val {
    match mode {
        1 => [v[0], v[0], v[0], 1.0],
        2 => [(v[0] + v[1] + v[2]) * (1.0 / 3.0), 0.0, 0.0, 1.0],
        _ => v,
    }
}

#[inline]
fn eval_src(src: OpSrc, uv: [f32; 2], regs: &[Val]) -> Val {
    match src {
        OpSrc::Const(v) => v,
        OpSrc::Uv(mode) => {
            if mode == 2 {
                [(uv[0] + uv[1]) * (1.0 / 3.0), 0.0, 0.0, 1.0]
            } else {
                [uv[0], uv[1], 0.0, 1.0]
            }
        }
        OpSrc::Reg { slot, conv_mode } => apply_conv(regs[slot], conv_mode),
    }
}

impl CompiledMaterial {
    fn compile(g: &NodeGraph) -> Option<Self> {
        let p = g.principled()?;
        struct Compiler<'a> {
            g: &'a NodeGraph,
            ops: Vec<MatOp>,
            varying: Vec<bool>,
            cache: HashMap<(u32, usize), usize>,
            visiting: HashSet<(u32, usize)>,
            uses_uv: bool,
        }
        impl<'a> Compiler<'a> {
            fn input(&mut self, n: &Node, i: usize, depth: usize) -> OpSrc {
                let def = n.kind.input_defs();
                if let Some(l) = self.g.link_into(n.id, i) {
                    if depth < 64 {
                        let from_ty = self.g.socket_ty(l.from, false, l.from_sock).unwrap_or(SockTy::Float);
                        let cm = conv_mode(from_ty, def[i].ty);
                        if let Some(src_node) = self.g.node(l.from) {
                            if src_node.kind == NodeKind::TexCoord {
                                self.uses_uv = true;
                                return OpSrc::Uv(cm);
                            }
                        }
                        return match self.output(l.from, l.from_sock, depth + 1) {
                            Some(slot) => OpSrc::Reg { slot, conv_mode: cm },
                            None => OpSrc::Const(apply_conv(G, cm)),
                        };
                    }
                }
                if uses_uv_default(n.kind, def[i].name) {
                    self.uses_uv = true;
                    OpSrc::Uv(0)
                } else {
                    OpSrc::Const(n.values.get(i).copied().unwrap_or(def[i].default))
                }
            }

            fn output(&mut self, id: u32, sock: usize, depth: usize) -> Option<usize> {
                if let Some(&slot) = self.cache.get(&(id, sock)) {
                    return Some(slot);
                }
                let n = self.g.node(id)?;
                if !self.visiting.insert((id, sock)) {
                    return None;
                }
                let (op, is_var) = match n.kind {
                    NodeKind::Fresnel => {
                        let ior = self.input(n, 0, depth);
                        let v = src_varying(ior, &self.varying);
                        (MatOp::Fresnel { ior }, v)
                    }
                    NodeKind::Noise => {
                        let vec = self.input(n, 0, depth);
                        let scale = self.input(n, 1, depth);
                        let detail = self.input(n, 2, depth);
                        let v = src_varying(vec, &self.varying)
                            || src_varying(scale, &self.varying)
                            || src_varying(detail, &self.varying);
                        let op = if sock == 0 {
                            MatOp::NoiseFac { vec, scale, detail }
                        } else {
                            let fac_reg = self.cache.get(&(id, 0)).copied();
                            MatOp::NoiseColor { vec, scale, detail, fac_reg }
                        };
                        (op, v)
                    }
                    NodeKind::Voronoi => {
                        let vec = self.input(n, 0, depth);
                        let scale = self.input(n, 1, depth);
                        let rand = self.input(n, 2, depth);
                        let v = src_varying(vec, &self.varying)
                            || src_varying(scale, &self.varying)
                            || src_varying(rand, &self.varying);
                        let op = if sock == 0 {
                            MatOp::VoronoiDist { vec, scale, rand }
                        } else {
                            MatOp::VoronoiColor { vec, scale, rand }
                        };
                        (op, v)
                    }
                    NodeKind::Texture => {
                        let vec = self.input(n, 0, depth);
                        let scale = self.input(n, 1, depth);
                        if sock == 1 {
                            let v = src_varying(vec, &self.varying) || src_varying(scale, &self.varying);
                            (MatOp::TextureFac { mode: n.mode, vec, scale }, v)
                        } else {
                            let col_a = self.input(n, 2, depth);
                            let col_b = self.input(n, 3, depth);
                            let v = src_varying(vec, &self.varying)
                                || src_varying(scale, &self.varying)
                                || src_varying(col_a, &self.varying)
                                || src_varying(col_b, &self.varying);
                            (MatOp::TextureColor { mode: n.mode, vec, scale, col_a, col_b }, v)
                        }
                    }
                    NodeKind::Mix => {
                        let fac = self.input(n, 0, depth);
                        let a = self.input(n, 1, depth);
                        let b = self.input(n, 2, depth);
                        let v = src_varying(fac, &self.varying)
                            || src_varying(a, &self.varying)
                            || src_varying(b, &self.varying);
                        (MatOp::Mix { mode: n.mode, fac, a, b }, v)
                    }
                    NodeKind::ColorRamp => {
                        let fac = self.input(n, 0, depth);
                        let v = src_varying(fac, &self.varying);
                        (MatOp::ColorRamp { fac, stops: n.ramp.clone() }, v)
                    }
                    NodeKind::Math => {
                        let a = self.input(n, 0, depth);
                        let b = self.input(n, 1, depth);
                        let v = src_varying(a, &self.varying) || src_varying(b, &self.varying);
                        (MatOp::Math { mode: n.mode, a, b }, v)
                    }
                    NodeKind::Mapping => {
                        let vec = self.input(n, 0, depth);
                        let loc = self.input(n, 1, depth);
                        let rot = self.input(n, 2, depth);
                        let scale = self.input(n, 3, depth);
                        let v = src_varying(vec, &self.varying)
                            || src_varying(loc, &self.varying)
                            || src_varying(rot, &self.varying)
                            || src_varying(scale, &self.varying);
                        (MatOp::Mapping { vec, loc, rot, scale }, v)
                    }
                    NodeKind::VectorMath => {
                        let a = self.input(n, 0, depth);
                        let b = self.input(n, 1, depth);
                        let scale = self.input(n, 2, depth);
                        let v = src_varying(a, &self.varying)
                            || src_varying(b, &self.varying)
                            || src_varying(scale, &self.varying);
                        (MatOp::VectorMath { mode: n.mode, sock, a, b, scale }, v)
                    }
                    NodeKind::Bump => {
                        let strength = self.input(n, 0, depth);
                        let distance = self.input(n, 1, depth);
                        let height = self.input(n, 2, depth);
                        let v = src_varying(strength, &self.varying)
                            || src_varying(distance, &self.varying)
                            || src_varying(height, &self.varying);
                        (MatOp::Bump { strength, distance, height }, v)
                    }
                    NodeKind::Value => {
                        let v = self.input(n, 0, depth);
                        let is_v = src_varying(v, &self.varying);
                        (MatOp::Value { v }, is_v)
                    }
                    NodeKind::Rgb => {
                        let v = self.input(n, 0, depth);
                        let is_v = src_varying(v, &self.varying);
                        (MatOp::Rgb { v }, is_v)
                    }
                    NodeKind::MacroInputs => {
                        let k = sock.min(3);
                        let v = self.input(n, k, depth);
                        let is_v = src_varying(v, &self.varying);
                        (MatOp::MacroInput { v }, is_v)
                    }
                    NodeKind::Remap => {
                        let val = self.input(n, 0, depth);
                        let in_min = self.input(n, 1, depth);
                        let in_max = self.input(n, 2, depth);
                        let out_min = self.input(n, 3, depth);
                        let out_max = self.input(n, 4, depth);
                        let curve = self.input(n, 5, depth);
                        let is_v = src_varying(val, &self.varying)
                            || src_varying(in_min, &self.varying)
                            || src_varying(in_max, &self.varying)
                            || src_varying(out_min, &self.varying)
                            || src_varying(out_max, &self.varying)
                            || src_varying(curve, &self.varying);
                        (MatOp::Remap { val, in_min, in_max, out_min, out_max, curve, clamp: n.mode == 0 }, is_v)
                    }
                    _ => {
                        self.visiting.remove(&(id, sock));
                        return None;
                    }
                };
                self.visiting.remove(&(id, sock));
                let slot = self.ops.len();
                self.ops.push(op);
                self.varying.push(is_var);
                self.cache.insert((id, sock), slot);
                Some(slot)
            }
        }
        let mut c = Compiler {
            g,
            ops: Vec::new(),
            varying: Vec::new(),
            cache: HashMap::new(),
            visiting: HashSet::new(),
            uses_uv: false,
        };
        let mut inputs = [OpSrc::Const(G); 12];
        for (i, slot) in inputs.iter_mut().enumerate() {
            *slot = c.input(p, i, 0);
        }
        let emit_const_zero = matches!(inputs[3], OpSrc::Const(e) if e[0] <= 0.0 && e[1] <= 0.0 && e[2] <= 0.0);
        Some(Self { ops: c.ops, varying: c.varying, inputs, uses_uv: c.uses_uv, emit_const_zero })
    }

    #[inline]
    fn eval(&self, uv: [f32; 2], regs: &mut [Val]) -> MatSample {
        for (slot, op) in self.ops.iter().enumerate() {
            regs[slot] = match op {
                MatOp::Fresnel { ior } => {
                    let f = fresnel_schlick(eval_src(*ior, uv, regs)[0], 0.5);
                    [f, f, f, 1.0]
                }
                MatOp::NoiseFac { vec, scale, detail } => {
                    let v = eval_src(*vec, uv, regs);
                    let s = eval_src(*scale, uv, regs)[0];
                    let d = eval_src(*detail, uv, regs)[0];
                    let f = fbm([v[0] * s, v[1] * s, v[2] * s], d);
                    [f, f, f, 1.0]
                }
                MatOp::NoiseColor { vec, scale, detail, fac_reg } => {
                    let v = eval_src(*vec, uv, regs);
                    let s = eval_src(*scale, uv, regs)[0];
                    let d = eval_src(*detail, uv, regs)[0];
                    let (vx, vy, vz) = (v[0] * s, v[1] * s, v[2] * s);
                    let f = match fac_reg {
                        Some(r) => regs[*r][0],
                        None => fbm([vx, vy, vz], d),
                    };
                    let g1 = fbm([vx + 17.3, vy + 17.3 * 0.7, vz + 17.3 * 1.3], d);
                    let g2 = fbm([vx + 41.9, vy + 41.9 * 0.7, vz + 41.9 * 1.3], d);
                    [f, g1, g2, 1.0]
                }
                MatOp::VoronoiDist { vec, scale, rand } => {
                    let v = eval_src(*vec, uv, regs);
                    let s = eval_src(*scale, uv, regs)[0];
                    let r = eval_src(*rand, uv, regs)[0];
                    let (d, _) = voronoi2([v[0] * s, v[1] * s], r);
                    [d, d, d, 1.0]
                }
                MatOp::VoronoiColor { vec, scale, rand } => {
                    let v = eval_src(*vec, uv, regs);
                    let s = eval_src(*scale, uv, regs)[0];
                    let r = eval_src(*rand, uv, regs)[0];
                    let (_, col) = voronoi2([v[0] * s, v[1] * s], r);
                    [col[0], col[1], col[2], 1.0]
                }
                MatOp::TextureFac { mode, vec, scale } => {
                    let v = eval_src(*vec, uv, regs);
                    let s = eval_src(*scale, uv, regs)[0];
                    let f = pattern_fac(*mode, v[0] * s, v[1] * s);
                    [f, f, f, 1.0]
                }
                MatOp::TextureColor { mode, vec, scale, col_a, col_b } => {
                    let v = eval_src(*vec, uv, regs);
                    let s = eval_src(*scale, uv, regs)[0];
                    let a = eval_src(*col_a, uv, regs);
                    let b = eval_src(*col_b, uv, regs);
                    let f = pattern_fac(*mode, v[0] * s, v[1] * s);
                    [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f, 1.0]
                }
                MatOp::Mix { mode, fac, a, b } => {
                    let f = eval_src(*fac, uv, regs)[0].clamp(0.0, 1.0);
                    let av = eval_src(*a, uv, regs);
                    let bv = eval_src(*b, uv, regs);
                    let r = blend(*mode, av, bv);
                    [av[0] + (r[0] - av[0]) * f, av[1] + (r[1] - av[1]) * f, av[2] + (r[2] - av[2]) * f, 1.0]
                }
                MatOp::ColorRamp { fac, stops } => ramp_color(stops, eval_src(*fac, uv, regs)[0]),
                MatOp::Math { mode, a, b } => {
                    let r = eval_math(*mode, eval_src(*a, uv, regs)[0], eval_src(*b, uv, regs)[0]);
                    [r, r, r, 1.0]
                }
                MatOp::Mapping { vec, loc, rot, scale } => {
                    let v = eval_src(*vec, uv, regs);
                    let l = eval_src(*loc, uv, regs);
                    let r = eval_src(*rot, uv, regs);
                    let s = eval_src(*scale, uv, regs);
                    let p = mapping_transform(
                        [v[0], v[1], v[2]],
                        [l[0], l[1], l[2]],
                        [r[0], r[1], r[2]],
                        [s[0], s[1], s[2]],
                    );
                    [p[0], p[1], p[2], 1.0]
                }
                MatOp::VectorMath { mode, sock, a, b, scale } => {
                    let av = eval_src(*a, uv, regs);
                    let bv = eval_src(*b, uv, regs);
                    let s = eval_src(*scale, uv, regs)[0];
                    let (vec, val) = eval_vec_math(*mode, [av[0], av[1], av[2]], [bv[0], bv[1], bv[2]], s);
                    if *sock == 1 {
                        [val, val, val, 1.0]
                    } else {
                        [vec[0], vec[1], vec[2], 1.0]
                    }
                }
                MatOp::Bump { strength, distance, height } => {
                    let st = eval_src(*strength, uv, regs)[0].clamp(0.0, 1.0);
                    let dist = eval_src(*distance, uv, regs)[0];
                    let h = eval_src(*height, uv, regs)[0] * st * dist;
                    let h = if h.is_finite() { h } else { 0.0 };
                    [h, h, h, 1.0]
                }
                MatOp::Value { v } => {
                    let x = eval_src(*v, uv, regs)[0];
                    [x, x, x, 1.0]
                }
                MatOp::Rgb { v } => eval_src(*v, uv, regs),
                MatOp::MacroInput { v } => {
                    let x = eval_src(*v, uv, regs)[0];
                    [x, x, x, 1.0]
                }
                MatOp::Remap { val, in_min, in_max, out_min, out_max, curve, clamp } => {
                    let r = eval_remap(
                        eval_src(*val, uv, regs)[0],
                        eval_src(*in_min, uv, regs)[0],
                        eval_src(*in_max, uv, regs)[0],
                        eval_src(*out_min, uv, regs)[0],
                        eval_src(*out_max, uv, regs)[0],
                        eval_src(*curve, uv, regs)[0],
                        *clamp,
                    );
                    [r, r, r, 1.0]
                }
            };
        }
        let e = eval_src(self.inputs[3], uv, regs);
        let bump = eval_src(self.inputs[11], uv, regs)[0];
        MatSample {
            base: eval_src(self.inputs[0], uv, regs),
            metallic: eval_src(self.inputs[1], uv, regs)[0].clamp(0.0, 1.0),
            roughness: eval_src(self.inputs[2], uv, regs)[0].clamp(0.0, 1.0),
            emission: [e[0], e[1], e[2]],
            emission_strength: eval_src(self.inputs[4], uv, regs)[0].max(0.0),
            layers: [
                eval_src(self.inputs[5], uv, regs)[0].clamp(0.0, 1.0),
                eval_src(self.inputs[6], uv, regs)[0].clamp(1.0, 3.0),
                eval_src(self.inputs[7], uv, regs)[0].clamp(0.0, 1.0),
                eval_src(self.inputs[8], uv, regs)[0].clamp(0.0, 1.0),
                eval_src(self.inputs[9], uv, regs)[0].clamp(0.0, 1.0),
                eval_src(self.inputs[10], uv, regs)[0].clamp(0.0, 1.0),
            ],
            bump: if bump.is_finite() { bump } else { 0.0 },
        }
    }
}

/// Result of [`NodeGraph::bake`].
pub struct Baked {
    pub size: u32,
    pub base: Vec<u8>,
    pub emission: Option<Vec<u8>>,
    pub metallic: f32,
    pub roughness: f32,
    pub emission_strength: f32,
    /// Average transmission, IOR, subsurface, clear coat, sheen, specular.
    pub layers: [f32; 6],
}

/// Result of [`NodeGraph::bake_pbr`]: standard [`Baked`] textures plus optional
/// spatially varying grayscale RGBA8 PBR maps (`size * size * 4` bytes each).
pub struct BakedPbr {
    pub baked: Baked,
    pub roughness_map: Option<Vec<u8>>,
    pub metallic_map: Option<Vec<u8>>,
    pub bump_map: Option<Vec<u8>>,
}

/// Compiled live GLSL PBR material from [`NodeGraph::to_glsl_pbr`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlslMaterial {
    pub source: String,
    pub hash: u64,
    pub uses_view_normal: bool,
    pub uses_bump: bool,
    pub uses_fx_knobs: bool,
}

/// Most points / faces the geometry nodes produce (keeps phones responsive).
pub const MAX_POINTS: usize = 20_000;
pub const MAX_FACES: usize = 400_000;

/// Random points on the faces, `density` per square unit, deterministic.
pub fn distribute_points(m: &Mesh, density: f32, seed: u32) -> Mesh {
    let mut out = Mesh::default();
    let mut rng = seed.wrapping_mul(2654435761).wrapping_add(12345);
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        (rng & 0xffffff) as f32 / 16777216.0
    };
    for [a, b, c] in m.triangles() {
        let (pa, pb, pc) = (m.verts[a as usize], m.verts[b as usize], m.verts[c as usize]);
        let want = (pb - pa).cross(pc - pa).length() * 0.5 * density.max(0.0);
        let mut k = want.floor() as usize;
        if next() < want - want.floor() {
            k += 1;
        }
        for _ in 0..k {
            if out.verts.len() >= MAX_POINTS {
                return out;
            }
            let (mut u, mut v) = (next(), next());
            if u + v > 1.0 {
                u = 1.0 - u;
                v = 1.0 - v;
            }
            out.verts.push(pa + (pb - pa) * u + (pc - pa) * v);
        }
    }
    out
}

/// Copy `inst` (scaled by `scale`) to every vertex of `points`.
pub fn instance_on_points(points: &Mesh, inst: &Mesh, scale: f32) -> Mesh {
    let mut out = Mesh { smooth: inst.smooth, ..Mesh::default() };
    if inst.faces.is_empty() || points.verts.is_empty() {
        return out;
    }
    let count = points.verts.len().min(MAX_FACES / inst.faces.len());
    if count == 0 {
        return out;
    }
    // Scale (and flip winding if negative scale) the template once.
    let mut tmpl = inst.clone();
    tmpl.transform(Mat4::from_scale(Vec3::splat(scale)));
    let has_uvs = !tmpl.uvs.is_empty();
    let tmpl_uvs: Vec<Vec<Vec2>> = if has_uvs {
        tmpl.faces
            .iter()
            .enumerate()
            .map(|(k, f)| {
                let mut u = tmpl.uvs.get(k).cloned().unwrap_or_default();
                u.resize(f.len(), Vec2::ZERO);
                u.truncate(f.len());
                u
            })
            .collect()
    } else {
        Vec::new()
    };

    out.verts.reserve(count * tmpl.verts.len());
    out.faces.reserve(count * tmpl.faces.len());
    if has_uvs {
        out.uvs.reserve(count * tmpl.faces.len());
    }
    for &p in &points.verts[..count] {
        let base = out.verts.len() as u32;
        for &v in &tmpl.verts {
            out.verts.push(v + p);
        }
        for f in &tmpl.faces {
            out.faces.push(f.iter().map(|&i| i + base).collect());
        }
        if has_uvs {
            for u in &tmpl_uvs {
                out.uvs.push(u.clone());
            }
        }
    }
    out
}

// ---------------------------------------------------------------- GLSL

const GLSL_PRELUDE: &str = "float atlas_hash(ivec3 p) {
    uint h = uint(p.x) * 374761393u + uint(p.y) * 668265263u + uint(p.z) * 2246822519u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    h ^= h >> 16u;
    return float(h & 16777215u) / 16777215.0;
}
float atlas_vnoise(vec3 p) {
    vec3 f = floor(p);
    ivec3 i = ivec3(f);
    vec3 t = p - f;
    t = t * t * (3.0 - 2.0 * t);
    float x00 = mix(atlas_hash(i), atlas_hash(i + ivec3(1, 0, 0)), t.x);
    float x10 = mix(atlas_hash(i + ivec3(0, 1, 0)), atlas_hash(i + ivec3(1, 1, 0)), t.x);
    float x01 = mix(atlas_hash(i + ivec3(0, 0, 1)), atlas_hash(i + ivec3(1, 0, 1)), t.x);
    float x11 = mix(atlas_hash(i + ivec3(0, 1, 1)), atlas_hash(i + ivec3(1, 1, 1)), t.x);
    return mix(mix(x00, x10, t.y), mix(x01, x11, t.y), t.z);
}
float atlas_fbm(vec3 p, float detail) {
    int octaves = int(floor(clamp(detail, 0.0, 8.0) + 0.5)) + 1;
    float sum = 0.0;
    float amp = 0.5;
    float norm = 0.0;
    for (int k = 0; k < 9; k++) {
        if (k >= octaves) break;
        sum += amp * atlas_vnoise(p);
        norm += amp;
        amp *= 0.5;
        p *= 2.0;
    }
    return sum / max(norm, 0.000001);
}
vec4 atlas_voronoi(vec2 p, float randomness) {
    float rand = clamp(randomness, 0.0, 1.0);
    vec2 fl = floor(p);
    ivec2 cell = ivec2(fl);
    vec2 fr = p - fl;
    float min_d2 = 100.0;
    ivec2 best = cell;
    for (int dy = -1; dy <= 1; dy++) {
        for (int dx = -1; dx <= 1; dx++) {
            ivec2 c = cell + ivec2(dx, dy);
            vec2 off = vec2(atlas_hash(ivec3(c, 11)), atlas_hash(ivec3(c, 37))) * rand;
            vec2 r = vec2(float(dx), float(dy)) + off - fr;
            float d2 = dot(r, r);
            if (d2 < min_d2) {
                min_d2 = d2;
                best = c;
            }
        }
    }
    vec3 col = vec3(
        atlas_hash(ivec3(best, 101)),
        atlas_hash(ivec3(best, 211)),
        atlas_hash(ivec3(best, 307))
    );
    return vec4(sqrt(min_d2), col);
}
vec3 atlas_mapping(vec3 v, vec3 loc, vec3 rot_deg, vec3 scale) {
    vec3 p = v * scale;
    vec3 r = rot_deg * 0.01745329252;
    float sx = sin(r.x);
    float cx = cos(r.x);
    p = vec3(p.x, p.y * cx - p.z * sx, p.y * sx + p.z * cx);
    float sy = sin(r.y);
    float cy = cos(r.y);
    p = vec3(p.x * cy + p.z * sy, p.y, -p.x * sy + p.z * cy);
    float sz = sin(r.z);
    float cz = cos(r.z);
    p = vec3(p.x * cz - p.y * sz, p.x * sz + p.y * cz, p.z);
    return p + loc;
}
vec3 atlas_overlay(vec3 a, vec3 b) {
    return mix(2.0 * a * b, vec3(1.0) - 2.0 * (vec3(1.0) - a) * (vec3(1.0) - b), step(vec3(0.5), a));
}
float atlas_pow(float a, float b) {
    return a > 0.0 ? pow(a, b) : (b == 0.0 ? 1.0 : 0.0);
}
float atlas_smoothstep(float a, float b) {
    float t = clamp(a / max(b, 0.000001), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}
vec3 atlas_safe_normalize(vec3 v) {
    float l = length(v);
    return l > 0.000001 ? v / l : vec3(0.0);
}
float atlas_fresnel(float ior, float ndotv) {
    float eta = max(ior, 0.0001);
    if (abs(eta - 1.0) < 0.00001) return 0.0;
    float r0 = (1.0 - eta) / (1.0 + eta);
    float f0 = r0 * r0;
    float c = clamp(1.0 - clamp(ndotv, 0.0, 1.0), 0.0, 1.0);
    float c2 = c * c;
    return clamp(f0 + (1.0 - f0) * c2 * c2 * c, 0.0, 1.0);
}
float atlas_remap(float v, float in_min, float in_max, float out_min, float out_max, float curve, float do_clamp) {
    float span = in_max - in_min;
    float t = abs(span) > 0.000001 ? (v - in_min) / span : 0.0;
    if (do_clamp > 0.5) t = clamp(t, 0.0, 1.0);
    float c = max(curve, 0.01);
    float shaped = t >= 0.0 ? pow(max(t, 0.0), c) : -pow(max(-t, 0.0), c);
    return out_min + (out_max - out_min) * shaped;
}
";

fn glsl_f(v: f32) -> String {
    let v = if v.is_finite() {
        if v == 0.0 { 0.0 } else { v }
    } else {
        0.0
    };
    let mut s = format!("{v:?}");
    if !s.contains('.') && !s.contains(['e', 'E']) {
        s.push_str(".0");
    }
    s
}
fn glsl_vec4(v: Val) -> String {
    format!("vec4({}, {}, {}, {})", glsl_f(v[0]), glsl_f(v[1]), glsl_f(v[2]), glsl_f(v[3]))
}

fn glsl_can_emit(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::TexCoord
            | NodeKind::Fresnel
            | NodeKind::Noise
            | NodeKind::Voronoi
            | NodeKind::Texture
            | NodeKind::Mix
            | NodeKind::ColorRamp
            | NodeKind::Math
            | NodeKind::Mapping
            | NodeKind::VectorMath
            | NodeKind::Bump
            | NodeKind::Value
            | NodeKind::Rgb
            | NodeKind::MacroInputs
            | NodeKind::Remap
    )
}

struct Glsl<'a> {
    g: &'a NodeGraph,
    lines: Vec<String>,
    done: HashSet<u32>,
    visiting: HashSet<u32>,
    has_view_normal: bool,
    uses_view_normal: bool,
    uses_bump: bool,
    uses_fx_knobs: bool,
}

impl<'a> Glsl<'a> {
    fn new(g: &'a NodeGraph, has_view_normal: bool) -> Self {
        Self {
            g,
            lines: Vec::new(),
            done: HashSet::new(),
            visiting: HashSet::new(),
            has_view_normal,
            uses_view_normal: false,
            uses_bump: false,
            uses_fx_knobs: false,
        }
    }

    /// Expression (a `vec4`) for input `i` of node `n`.
    fn input(&mut self, n: &Node, i: usize) -> String {
        let def = n.kind.input_defs();
        if let Some(l) = self.g.link_into(n.id, i) {
            if self.done.len() < 256
                && !self.visiting.contains(&l.from)
                && self.g.node(l.from).is_some_and(|src| glsl_can_emit(src.kind) && l.from_sock < src.kind.output_defs().len())
            {
                self.emit(l.from);
                if self.done.contains(&l.from) {
                    let from = self.g.socket_ty(l.from, false, l.from_sock).unwrap_or(SockTy::Float);
                    let e = format!("n{}_{}", l.from, l.from_sock);
                    return match (from, def[i].ty) {
                        (SockTy::Float, SockTy::Color | SockTy::Vector) => format!("vec4(vec3({e}.x), 1.0)"),
                        (SockTy::Color | SockTy::Vector, SockTy::Float) => {
                            format!("vec4(dot({e}.rgb, vec3(1.0 / 3.0)), 0.0, 0.0, 1.0)")
                        }
                        _ => e,
                    };
                }
            }
        }
        if uses_uv_default(n.kind, def[i].name) {
            "vec4(uv, 0.0, 1.0)".into()
        } else {
            glsl_vec4(n.values.get(i).copied().unwrap_or(def[i].default))
        }
    }

    fn emit(&mut self, id: u32) {
        if self.done.contains(&id) || !self.visiting.insert(id) {
            return;
        }
        let Some(n) = self.g.node(id) else {
            self.visiting.remove(&id);
            return;
        };
        if !glsl_can_emit(n.kind) {
            self.visiting.remove(&id);
            return;
        }
        let mut a = Vec::with_capacity(n.kind.input_defs().len());
        for i in 0..n.kind.input_defs().len() {
            a.push(self.input(n, i));
        }
        let v = |k: usize| format!("n{id}_{k}");
        match n.kind {
            NodeKind::TexCoord => self.lines.push(format!("vec4 {} = vec4(uv, 0.0, 1.0);", v(0))),
            NodeKind::Fresnel => {
                self.uses_view_normal = true;
                let ndotv = if self.has_view_normal {
                    "max(dot(atlas_safe_normalize(N), atlas_safe_normalize(V)), 0.0)"
                } else {
                    "0.5"
                };
                self.lines.push(format!("float n{id}_f = atlas_fresnel(({}).x, {ndotv});", a[0]));
                self.lines.push(format!("vec4 {} = vec4(vec3(n{id}_f), 1.0);", v(0)));
            }
            NodeKind::Noise => {
                let l = &mut self.lines;
                l.push(format!("vec3 n{id}_p = ({}).xyz * ({}).x;", a[0], a[1]));
                l.push(format!("float n{id}_d = ({}).x;", a[2]));
                l.push(format!("float n{id}_f = atlas_fbm(n{id}_p, n{id}_d);"));
                l.push(format!("vec4 {} = vec4(vec3(n{id}_f), 1.0);", v(0)));
                l.push(format!(
                    "vec4 {} = vec4(n{id}_f, atlas_fbm(n{id}_p + vec3(17.3, 12.11, 22.49), n{id}_d), atlas_fbm(n{id}_p + vec3(41.9, 29.33, 54.47), n{id}_d), 1.0);",
                    v(1)
                ));
            }
            NodeKind::Voronoi => {
                let l = &mut self.lines;
                l.push(format!("vec4 n{id}_v = atlas_voronoi(({}).xy * ({}).x, ({}).x);", a[0], a[1], a[2]));
                l.push(format!("vec4 {} = vec4(vec3(n{id}_v.x), 1.0);", v(0)));
                l.push(format!("vec4 {} = vec4(n{id}_v.yzw, 1.0);", v(1)));
            }
            NodeKind::Texture => {
                let l = &mut self.lines;
                l.push(format!("vec2 n{id}_p = ({}).xy * ({}).x;", a[0], a[1]));
                let fac = match n.mode {
                    0 => format!("float((int(floor(n{id}_p.x)) + int(floor(n{id}_p.y))) & 1)"),
                    1 => format!("(fract(n{id}_p.x) >= 0.5 ? 1.0 : 0.0)"),
                    2 => format!("(1.0 - smoothstep(0.28, 0.32, length(fract(n{id}_p) - vec2(0.5))))"),
                    3 => format!("fract(n{id}_p.x)"),
                    4 => format!(
                        "((fract(n{id}_p.x + 0.5 * float(int(floor(n{id}_p.y)) & 1)) >= 0.05 && fract(n{id}_p.y) >= 0.1) ? 1.0 : 0.0)"
                    ),
                    _ => format!("(0.5 + 0.5 * sin((n{id}_p.x + n{id}_p.y) * 6.28318530718))"),
                };
                l.push(format!("float n{id}_f = {fac};"));
                l.push(format!("vec4 {} = vec4(mix(({}).rgb, ({}).rgb, n{id}_f), 1.0);", v(0), a[2], a[3]));
                l.push(format!("vec4 {} = vec4(vec3(n{id}_f), 1.0);", v(1)));
            }
            NodeKind::Mix => {
                let na = format!("n{id}_a");
                let nb = format!("n{id}_b");
                let blended = match n.mode {
                    1 => format!("({na} + {nb})"),
                    2 => format!("({na} * {nb})"),
                    3 => format!("({na} - {nb})"),
                    4 => format!("(vec3(1.0) - (vec3(1.0) - {na}) * (vec3(1.0) - {nb}))"),
                    5 => format!("atlas_overlay({na}, {nb})"),
                    _ => nb.clone(),
                };
                let l = &mut self.lines;
                l.push(format!("vec3 {na} = ({}).rgb;", a[1]));
                l.push(format!("vec3 {nb} = ({}).rgb;", a[2]));
                l.push(format!(
                    "vec4 {} = vec4(mix({na}, {blended}, clamp(({}).x, 0.0, 1.0)), 1.0);",
                    v(0),
                    a[0]
                ));
            }
            NodeKind::ColorRamp => {
                let mut stops = n.ramp.clone();
                stops.sort_by(|x, y| x.0.total_cmp(&y.0));
                let l = &mut self.lines;
                l.push(format!("float n{id}_t = ({}).x;", a[0]));
                match stops.first() {
                    None => l.push(format!("vec4 {} = vec4(vec3(n{id}_t), 1.0);", v(0))),
                    Some(first) => {
                        l.push(format!("vec4 {} = {};", v(0), glsl_vec4(first.1)));
                        for w in stops.windows(2) {
                            l.push(format!(
                                "if (n{id}_t >= {}) {{ {} = mix({}, {}, clamp((n{id}_t - {}) / {}, 0.0, 1.0)); }}",
                                glsl_f(w[0].0),
                                v(0),
                                glsl_vec4(w[0].1),
                                glsl_vec4(w[1].1),
                                glsl_f(w[0].0),
                                glsl_f((w[1].0 - w[0].0).max(1e-6))
                            ));
                        }
                    }
                }
            }
            NodeKind::Math => {
                let l = &mut self.lines;
                l.push(format!("float n{id}_a = ({}).x;", a[0]));
                l.push(format!("float n{id}_b = ({}).x;", a[1]));
                let expr = match n.mode {
                    0 => format!("(n{id}_a + n{id}_b)"),
                    1 => format!("(n{id}_a - n{id}_b)"),
                    2 => format!("(n{id}_a * n{id}_b)"),
                    3 => format!("(abs(n{id}_b) > 0.000001 ? n{id}_a / n{id}_b : 0.0)"),
                    4 => format!("atlas_pow(n{id}_a, n{id}_b)"),
                    5 => format!("sin(n{id}_a)"),
                    6 => format!("cos(n{id}_a)"),
                    7 => format!("abs(n{id}_a)"),
                    8 => format!("min(n{id}_a, n{id}_b)"),
                    9 => format!("max(n{id}_a, n{id}_b)"),
                    10 => format!("atlas_smoothstep(n{id}_a, n{id}_b)"),
                    11 => format!("clamp(n{id}_a, 0.0, max(n{id}_b, 0.0))"),
                    _ => format!("(n{id}_a + n{id}_b)"),
                };
                l.push(format!("float n{id}_r = {expr};"));
                l.push(format!("vec4 {} = vec4(vec3(n{id}_r), 1.0);", v(0)));
            }
            NodeKind::Mapping => {
                self.lines.push(format!(
                    "vec4 {} = vec4(atlas_mapping(({}).xyz, ({}).xyz, ({}).xyz, ({}).xyz), 1.0);",
                    v(0),
                    a[0],
                    a[1],
                    a[2],
                    a[3]
                ));
            }
            NodeKind::VectorMath => {
                let l = &mut self.lines;
                l.push(format!("vec3 n{id}_a = ({}).xyz;", a[0]));
                l.push(format!("vec3 n{id}_b = ({}).xyz;", a[1]));
                l.push(format!("float n{id}_s = ({}).x;", a[2]));
                let (v_expr, f_expr) = match n.mode {
                    0 => (format!("(n{id}_a + n{id}_b)"), "0.0".to_string()),
                    1 => (format!("(n{id}_a - n{id}_b)"), "0.0".to_string()),
                    2 => (format!("(n{id}_a * n{id}_b)"), "0.0".to_string()),
                    3 => (format!("(n{id}_a * n{id}_s)"), "0.0".to_string()),
                    4 => ("vec3(0.0)".to_string(), format!("dot(n{id}_a, n{id}_b)")),
                    5 => ("vec3(0.0)".to_string(), format!("length(n{id}_a)")),
                    6 => (format!("atlas_safe_normalize(n{id}_a)"), "0.0".to_string()),
                    7 => ("vec3(0.0)".to_string(), format!("distance(n{id}_a, n{id}_b)")),
                    _ => (format!("(n{id}_a + n{id}_b)"), "0.0".to_string()),
                };
                l.push(format!("vec4 {} = vec4({v_expr}, 1.0);", v(0)));
                l.push(format!("vec4 {} = vec4(vec3({f_expr}), 1.0);", v(1)));
            }
            NodeKind::Bump => {
                self.uses_bump = true;
                let l = &mut self.lines;
                l.push(format!("float n{id}_h = ({}).x * clamp(({}).x, 0.0, 1.0) * ({}).x;", a[2], a[0], a[1]));
                l.push(format!("vec4 {} = vec4(vec3(n{id}_h), 1.0);", v(0)));
                l.push(format!("vec4 {} = vec4(vec3(n{id}_h), 1.0);", v(1)));
            }
            NodeKind::Value => self.lines.push(format!("vec4 {} = vec4(vec3(({}).x), 1.0);", v(0), a[0])),
            NodeKind::Rgb => self.lines.push(format!("vec4 {} = {};", v(0), a[0])),
            NodeKind::MacroInputs => {
                self.uses_fx_knobs = true;
                for k in 0..4 {
                    self.lines.push(format!(
                        "vec4 {} = vec4(u_fx_knobs[{k}].x, u_fx_knobs[{k}].y, u_fx_knobs[{k}].z, 1.0);",
                        v(k)
                    ));
                }
            }
            NodeKind::Remap => {
                let do_clamp = if n.mode == 0 { "1.0" } else { "0.0" };
                self.lines.push(format!(
                    "float n{id}_r = atlas_remap(({}).x, ({}).x, ({}).x, ({}).x, ({}).x, ({}).x, {do_clamp});",
                    a[0], a[1], a[2], a[3], a[4], a[5]
                ));
                self.lines.push(format!("vec4 {} = vec4(vec3(n{id}_r), 1.0);", v(0)));
            }
            _ => {}
        }
        self.visiting.remove(&id);
        self.done.insert(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mat_graph() -> (NodeGraph, u32, u32) {
        let mut g = NodeGraph::default_material();
        let p = g.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
        let t = g.add_node(NodeKind::Texture, [-200.0, 0.0]).unwrap();
        (g, p, t)
    }

    #[test]
    fn default_material_samples_the_plain_values() {
        let s = NodeGraph::default_material().sample_material([0.3, 0.3]).unwrap();
        assert_eq!(s.base, [0.8, 0.8, 0.8, 1.0]);
        assert_eq!(s.roughness, 0.5);
    }

    #[test]
    fn checker_drives_base_color() {
        let (mut g, p, t) = mat_graph();
        g.connect(t, 0, p, 0).unwrap();
        g.node_mut(t).unwrap().values[1] = [2.0, 0.0, 0.0, 1.0];
        let a = g.sample_material([0.25, 0.25]).unwrap().base;
        let b = g.sample_material([0.75, 0.25]).unwrap().base;
        assert_ne!(a, b);
        assert!((a[0] - 0.05).abs() < 1e-5 && (b[0] - 0.95).abs() < 1e-5);
    }

    #[test]
    fn links_are_checked() {
        let (mut g, p, t) = mat_graph();
        let o = g.nodes.iter().find(|n| n.kind == NodeKind::MaterialOutput).unwrap().id;
        // color into a shader socket: refused
        assert!(g.connect(t, 0, o, 0).is_err());
        // loop: mix -> ramp -> mix
        let m = g.add_node(NodeKind::Mix, [0.0, 0.0]).unwrap();
        let r = g.add_node(NodeKind::ColorRamp, [0.0, 0.0]).unwrap();
        g.connect(m, 0, r, 0).unwrap();
        assert!(g.connect(r, 0, m, 1).is_err());
        assert!(g.connect(m, 0, m, 1).is_err());
        // a new link to an input replaces the old one
        g.connect(t, 0, p, 0).unwrap();
        g.connect(r, 0, p, 0).unwrap();
        assert_eq!(g.links.iter().filter(|l| l.to == p && l.to_sock == 0).count(), 1);
        // geometry nodes cannot go in a material graph
        assert!(g.add_node(NodeKind::Join, [0.0, 0.0]).is_none());
        // value nodes have no input socket
        let v = g.add_node(NodeKind::Value, [0.0, 0.0]).unwrap();
        assert!(g.connect(t, 1, v, 0).is_err());
    }

    #[test]
    fn ramp_and_mix() {
        let stops = [(0.0, [0.0, 0.0, 0.0, 1.0]), (0.5, [1.0, 0.0, 0.0, 1.0]), (1.0, [1.0, 1.0, 1.0, 1.0])];
        assert_eq!(ramp_color(&stops, -1.0)[0], 0.0);
        assert_eq!(ramp_color(&stops, 0.25)[0], 0.5);
        assert_eq!(ramp_color(&stops, 0.75)[1], 0.5);
        assert_eq!(ramp_color(&stops, 3.0), [1.0; 4]);
        assert_eq!(blend(2, [0.5, 1.0, 0.0, 1.0], [0.5; 4])[0], 0.25);
    }

    #[test]
    fn noise_is_deterministic_and_in_range() {
        let a = fbm([1.3, 2.7, 0.1], 3.0);
        assert_eq!(a, fbm([1.3, 2.7, 0.1], 3.0));
        for i in 0..200 {
            let f = fbm([i as f32 * 0.37, i as f32 * 0.11, 0.5], 2.0);
            assert!((0.0..=1.0).contains(&f));
        }
    }

    #[test]
    fn bake_gives_textures() {
        let (mut g, p, t) = mat_graph();
        g.connect(t, 0, p, 0).unwrap();
        let b = g.bake(16).unwrap();
        assert_eq!(b.base.len(), 16 * 16 * 4);
        assert!(b.emission.is_none());
        g.node_mut(p).unwrap().values[3] = [1.0, 0.0, 0.0, 1.0];
        assert!(g.bake(8).unwrap().emission.is_some());
        // no principled -> output link: nothing to bake
        g.links.retain(|l| l.to_sock != 0 || l.from != p);
        assert!(g.bake(8).is_none() || g.to_glsl().is_none());
    }

    fn big_material() -> NodeGraph {
        let (mut g, p, t) = mat_graph();
        let n = g.add_node(NodeKind::Noise, [0.0, 0.0]).unwrap();
        let r = g.add_node(NodeKind::ColorRamp, [0.0, 0.0]).unwrap();
        let m = g.add_node(NodeKind::Mix, [0.0, 0.0]).unwrap();
        let tc = g.add_node(NodeKind::TexCoord, [0.0, 0.0]).unwrap();
        g.node_mut(r).unwrap().ramp.insert(1, (0.4, [0.9, 0.2, 0.1, 1.0]));
        g.connect(tc, 0, n, 0).unwrap();
        g.connect(n, 0, r, 0).unwrap();
        g.connect(r, 0, m, 1).unwrap();
        g.connect(t, 0, m, 2).unwrap();
        g.connect(n, 0, m, 0).unwrap();
        g.connect(m, 0, p, 0).unwrap();
        g.connect(n, 0, p, 2).unwrap();
        g
    }

    #[test]
    fn glsl_compiles_with_glslang() {
        let g = big_material();
        let src = g.to_glsl().unwrap();
        assert!(src.contains("atlas_material"));
        // Validate with glslang when it is installed.
        let Ok(dir) = std::env::temp_dir().canonicalize() else { return };
        let path = dir.join(format!("atlas_nodes_test_{}.frag", std::process::id()));
        let full = format!(
            "#version 330 core\nout vec4 o;\nin vec2 uv;\n{src}\nvoid main() {{ vec4 b; float m; float r; vec3 e; atlas_material(uv, b, m, r, e); o = b + vec4(e, m + r); }}\n"
        );
        std::fs::write(&path, full).unwrap();
        let Ok(out) = std::process::Command::new("glslangValidator").arg(&path).output() else {
            let _ = std::fs::remove_file(&path);
            return;
        };
        let _ = std::fs::remove_file(&path);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    }

    #[test]
    fn geometry_nodes_distribute_and_instance() {
        let mut g = NodeGraph::default_geometry();
        let inp = g.nodes.iter().find(|n| n.kind == NodeKind::GroupInput).unwrap().id;
        let out = g.nodes.iter().find(|n| n.kind == NodeKind::GroupOutput).unwrap().id;
        let plane = crate::primitives::plane(2.0);
        // pass-through
        assert_eq!(g.eval_geometry(&plane).verts.len(), plane.verts.len());
        let d = g.add_node(NodeKind::DistributePoints, [0.0, 0.0]).unwrap();
        let p = g.add_node(NodeKind::PrimitiveNode, [0.0, 0.0]).unwrap();
        let i = g.add_node(NodeKind::InstanceOnPoints, [0.0, 0.0]).unwrap();
        let j = g.add_node(NodeKind::Join, [0.0, 0.0]).unwrap();
        g.node_mut(d).unwrap().values[1] = [5.0, 0.0, 0.0, 1.0];
        g.connect(inp, 0, d, 0).unwrap();
        g.connect(d, 0, i, 0).unwrap();
        g.connect(p, 0, i, 1).unwrap();
        g.connect(inp, 0, j, 0).unwrap();
        g.connect(i, 0, j, 1).unwrap();
        g.connect(j, 0, out, 0).unwrap();
        let pts = distribute_points(&plane, 5.0, 0);
        assert!(!pts.verts.is_empty());
        assert!(pts.verts.iter().all(|v| v.x.abs() <= 1.001 && v.y.abs() <= 1.001));
        let r = g.eval_geometry(&plane);
        assert_eq!(r.faces.len(), plane.faces.len() + pts.verts.len() * 6);
        assert_eq!(r, g.eval_geometry(&plane));
    }

    #[test]
    fn transform_moves_geometry_and_frames_work() {
        let mut g = NodeGraph::default_geometry();
        let inp = g.nodes[0].id;
        let out = g.nodes[1].id;
        let t = g.add_node(NodeKind::Transform, [0.0, 0.0]).unwrap();
        g.node_mut(t).unwrap().values[1] = [0.0, 0.0, 3.0, 1.0];
        g.connect(inp, 0, t, 0).unwrap();
        g.connect(t, 0, out, 0).unwrap();
        let m = g.eval_geometry(&crate::primitives::cube(2.0));
        assert!(m.verts.iter().all(|v| v.z >= 1.99));
        g.add_frame(&[t, inp], "Mover");
        g.add_frame(&[t], "Otro");
        assert_eq!(g.frames.len(), 2);
        g.remove_node(t);
        assert_eq!(g.frames.len(), 1);
        assert!(g.add_node(NodeKind::GroupOutput, [0.0, 0.0]).is_none());
    }

    #[test]
    fn graph_roundtrips_through_json() {
        let g = big_material();
        let s = serde_json::to_string(&g).unwrap();
        let back: NodeGraph = serde_json::from_str(&s).unwrap();
        assert_eq!(g, back);
    }

    #[test]
    fn compiled_bake_matches_sample_material_and_negative_scale_instancing() {
        let g = big_material();
        let size = 64u32;
        let baked = g.bake(size).unwrap();
        let b8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let mut met = 0.0f64;
        let mut rough = 0.0f64;
        for y in 0..size {
            for x in 0..size {
                let s = g
                    .sample_material([(x as f32 + 0.5) / size as f32, 1.0 - (y as f32 + 0.5) / size as f32])
                    .unwrap();
                let o = ((y * size + x) * 4) as usize;
                assert_eq!(
                    &baked.base[o..o + 4],
                    &[b8(s.base[0]), b8(s.base[1]), b8(s.base[2]), b8(s.base[3])]
                );
                met += s.metallic as f64;
                rough += s.roughness as f64;
            }
        }
        let n = (size * size) as f64;
        assert!((baked.metallic - (met / n) as f32).abs() < 1e-6);
        assert!((baked.roughness - (rough / n) as f32).abs() < 1e-6);

        // Negative scale must flip face winding identically to Mesh::transform.
        let pts = Mesh::new(vec![Vec3::new(1.0, 2.0, 3.0), Vec3::new(-1.0, 0.0, 0.5)], vec![]);
        let cube = crate::primitives::cube(1.0);
        let inst = instance_on_points(&pts, &cube, -0.5);
        let mut expected = cube.clone();
        expected.transform(Mat4::from_scale_rotation_translation(Vec3::splat(-0.5), Quat::IDENTITY, pts.verts[0]));
        let mut expected2 = cube.clone();
        expected2.transform(Mat4::from_scale_rotation_translation(Vec3::splat(-0.5), Quat::IDENTITY, pts.verts[1]));
        expected.append(&expected2);
        assert_eq!(inst.verts, expected.verts);
        assert_eq!(inst.faces, expected.faces);
        assert_eq!(inst.uvs, expected.uvs);
    }

    #[test]
    fn math_node_all_modes_and_guards() {
        let mut g = NodeGraph::default_material();
        let p = g.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
        let m = g.add_node(NodeKind::Math, [0.0, 0.0]).unwrap();
        g.connect(m, 0, p, 0).unwrap();

        let eval = |g: &mut NodeGraph, mode: u32, a: f32, b: f32| -> f32 {
            let n = g.node_mut(m).unwrap();
            n.mode = mode;
            n.values[0] = [a, 0.0, 0.0, 1.0];
            n.values[1] = [b, 0.0, 0.0, 1.0];
            let s = g.sample_material([0.5, 0.5]).unwrap();
            let compiled = CompiledMaterial::compile(g).unwrap();
            let mut regs = vec![G; compiled.ops.len()];
            let cs = compiled.eval([0.5, 0.5], &mut regs);
            assert!((s.base[0] - cs.base[0]).abs() < 1e-6, "mode {mode} CPU vs compiled mismatch");
            s.base[0]
        };

        assert!((eval(&mut g, 0, 0.25, 0.5) - 0.75).abs() < 1e-6); // Add
        assert!((eval(&mut g, 1, 0.75, 0.25) - 0.5).abs() < 1e-6); // Subtract
        assert!((eval(&mut g, 2, 0.4, 2.0) - 0.8).abs() < 1e-6); // Multiply
        assert!((eval(&mut g, 3, 1.0, 4.0) - 0.25).abs() < 1e-6); // Divide
        assert_eq!(eval(&mut g, 3, 1.0, 0.0), 0.0); // Divide by zero guard
        assert!((eval(&mut g, 4, 2.0, 3.0) - 8.0).abs() < 1e-5); // Power
        assert_eq!(eval(&mut g, 4, -2.0, 0.5), 0.0); // Negative base power guard
        assert_eq!(eval(&mut g, 4, 0.0, 0.0), 1.0); // 0^0 = 1
        assert!((eval(&mut g, 5, std::f32::consts::FRAC_PI_2, 0.0) - 1.0).abs() < 1e-6); // Sine
        assert!((eval(&mut g, 6, 0.0, 0.0) - 1.0).abs() < 1e-6); // Cosine
        assert!((eval(&mut g, 7, -0.65, 0.0) - 0.65).abs() < 1e-6); // Abs
        assert!((eval(&mut g, 8, 0.3, 0.8) - 0.3).abs() < 1e-6); // Min
        assert!((eval(&mut g, 9, 0.3, 0.8) - 0.8).abs() < 1e-6); // Max
        assert!((eval(&mut g, 10, 0.5, 1.0) - 0.5).abs() < 1e-6); // Smoothstep mid
        assert!((eval(&mut g, 10, 0.25, 1.0) - 0.15625).abs() < 1e-6); // Smoothstep quarter
        assert_eq!(eval(&mut g, 10, 0.5, 0.0), 1.0); // Smoothstep zero-edge guard
        assert!((eval(&mut g, 11, 1.8, 1.0) - 1.0).abs() < 1e-6); // Clamp high
        assert_eq!(eval(&mut g, 11, -0.5, 1.0), 0.0); // Clamp low
        assert!((eval(&mut g, 11, 0.8, 0.5) - 0.5).abs() < 1e-6); // Clamp upper B
    }

    #[test]
    fn vector_math_node_all_modes_and_zero_normalize() {
        let mut g = NodeGraph::default_material();
        let p = g.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
        let vm = g.add_node(NodeKind::VectorMath, [0.0, 0.0]).unwrap();
        // Vector -> Base Color (sock 0), Value -> Roughness (sock 2)
        g.connect(vm, 0, p, 0).unwrap();
        g.connect(vm, 1, p, 2).unwrap();

        let eval = |g: &mut NodeGraph, mode: u32, a: [f32; 3], b: [f32; 3], scale: f32| -> ([f32; 3], f32) {
            let n = g.node_mut(vm).unwrap();
            n.mode = mode;
            n.values[0] = [a[0], a[1], a[2], 1.0];
            n.values[1] = [b[0], b[1], b[2], 1.0];
            n.values[2] = [scale, 0.0, 0.0, 1.0];
            let s = g.sample_material([0.5, 0.5]).unwrap();
            let compiled = CompiledMaterial::compile(g).unwrap();
            let mut regs = vec![G; compiled.ops.len()];
            let cs = compiled.eval([0.5, 0.5], &mut regs);
            assert_eq!(s.base, cs.base);
            assert_eq!(s.roughness, cs.roughness);
            ([s.base[0], s.base[1], s.base[2]], s.roughness)
        };

        let assert_v3 = |got: [f32; 3], want: [f32; 3]| {
            for k in 0..3 {
                assert!((got[k] - want[k]).abs() < 1e-5, "got {got:?}, want {want:?}");
            }
        };

        assert_v3(eval(&mut g, 0, [0.1, 0.2, 0.3], [0.4, 0.5, 0.6], 1.0).0, [0.5, 0.7, 0.9]);
        assert_v3(eval(&mut g, 1, [0.5, 0.6, 0.7], [0.1, 0.2, 0.3], 1.0).0, [0.4, 0.4, 0.4]);
        assert_v3(eval(&mut g, 2, [0.5, 0.2, 0.4], [0.5, 0.5, 0.5], 1.0).0, [0.25, 0.1, 0.2]);
        assert_v3(eval(&mut g, 3, [0.2, 0.3, 0.4], [0.0; 3], 2.0).0, [0.4, 0.6, 0.8]);
        assert!((eval(&mut g, 4, [0.5, 0.5, 0.0], [1.0, 0.5, 0.0], 1.0).1 - 0.75).abs() < 1e-6); // Dot
        assert!((eval(&mut g, 5, [0.3, 0.4, 0.0], [0.0; 3], 1.0).1 - 0.5).abs() < 1e-6); // Length
        let norm = eval(&mut g, 6, [3.0, 4.0, 0.0], [0.0; 3], 1.0).0;
        assert_v3(norm, [0.6, 0.8, 0.0]);
        // Zero normalize must not produce NaN.
        let znorm = eval(&mut g, 6, [0.0, 0.0, 0.0], [0.0; 3], 1.0).0;
        assert_eq!(znorm, [0.0, 0.0, 0.0]);
        assert!((eval(&mut g, 7, [0.1, 0.2, 0.0], [0.4, 0.6, 0.0], 1.0).1 - 0.5).abs() < 1e-6); // Distance
    }

    #[test]
    fn mapping_node_transforms_uv_coordinates() {
        let mut g = NodeGraph::default_material();
        let p = g.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
        let mp = g.add_node(NodeKind::Mapping, [0.0, 0.0]).unwrap();
        g.connect(mp, 0, p, 0).unwrap();

        // Identity transform passes UV straight through.
        let id = g.sample_material([0.25, 0.75]).unwrap().base;
        assert!((id[0] - 0.25).abs() < 1e-6 && (id[1] - 0.75).abs() < 1e-6 && id[2].abs() < 1e-6);

        // Scale (2, 1, 1) -> Rotate Z +90 deg -> Translate (0.5, 0.25, 0.0).
        // Input UV (0.2, 0.1, 0.0) -> scaled (0.4, 0.1, 0.0) -> rotZ 90 (-0.1, 0.4, 0.0) -> loc (0.4, 0.65, 0.0).
        {
            let n = g.node_mut(mp).unwrap();
            n.values[1] = [0.5, 0.25, 0.0, 1.0];
            n.values[2] = [0.0, 0.0, 90.0, 1.0];
            n.values[3] = [2.0, 1.0, 1.0, 1.0];
        }
        let s = g.sample_material([0.2, 0.1]).unwrap().base;
        assert!((s[0] - 0.4).abs() < 1e-5, "got {s:?}");
        assert!((s[1] - 0.65).abs() < 1e-5, "got {s:?}");
        assert!(s[2].abs() < 1e-5, "got {s:?}");
    }

    #[test]
    fn voronoi_node_is_deterministic_in_range_and_has_cell_colors() {
        let a = voronoi2([1.3, 2.7], 1.0);
        assert_eq!(a, voronoi2([1.3, 2.7], 1.0));
        // Randomness = 0 places feature points on integer lattice corners.
        let (d0, _) = voronoi2([3.0, 4.0], 0.0);
        assert!(d0 < 1e-6, "lattice center distance should be 0, got {d0}");
        let mut distinct_colors = HashSet::new();
        for i in 0..100 {
            let (d, col) = voronoi2([i as f32 * 0.37, i as f32 * 0.61], 1.0);
            assert!((0.0..=1.5).contains(&d), "voronoi dist out of range: {d}");
            for c in col {
                assert!((0.0..=1.0).contains(&c), "voronoi color out of range: {c}");
            }
            distinct_colors.insert((col[0].to_bits(), col[1].to_bits(), col[2].to_bits()));
        }
        assert!(distinct_colors.len() > 20, "voronoi cells should produce varied colors");

        // Through graph: Distance -> Roughness, Color -> Base Color.
        let mut g = NodeGraph::default_material();
        let p = g.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
        let v = g.add_node(NodeKind::Voronoi, [0.0, 0.0]).unwrap();
        g.connect(v, 0, p, 2).unwrap();
        g.connect(v, 1, p, 0).unwrap();
        let s1 = g.sample_material([0.13, 0.42]).unwrap();
        let s2 = g.sample_material([0.81, 0.19]).unwrap();
        assert_ne!(s1.base, s2.base);
        assert!((0.0..=1.0).contains(&s1.roughness));
    }

    #[test]
    fn fresnel_schlick_curve_and_node_eval() {
        // IOR = 1.0 means matching media -> 0 reflection everywhere.
        assert_eq!(fresnel_schlick(1.0, 1.0), 0.0);
        assert_eq!(fresnel_schlick(1.0, 0.0), 0.0);
        // Glass (IOR 1.5): F0 = 0.04 head-on, 1.0 at grazing, monotonic in between.
        let f_head = fresnel_schlick(1.5, 1.0);
        let f_mid = fresnel_schlick(1.5, 0.5);
        let f_low = fresnel_schlick(1.5, 0.15);
        let f_graze = fresnel_schlick(1.5, 0.0);
        assert!((f_head - 0.04).abs() < 1e-6);
        assert!((f_mid - 0.07).abs() < 1e-6);
        assert!(f_head < f_mid && f_mid < f_low && f_low < f_graze);
        assert!((f_graze - 1.0).abs() < 1e-6);
        // Higher IOR reflects more head-on.
        assert!(fresnel_schlick(2.4, 1.0) > f_head);

        // Node evaluation through graph.
        let mut g = NodeGraph::default_material();
        let p = g.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
        let fr = g.add_node(NodeKind::Fresnel, [0.0, 0.0]).unwrap();
        g.node_mut(fr).unwrap().values[0] = [1.5, 0.0, 0.0, 1.0];
        g.connect(fr, 0, p, 2).unwrap();
        let s = g.sample_material([0.5, 0.5]).unwrap();
        assert!((s.roughness - fresnel_schlick(1.5, 0.5)).abs() < 1e-6);
    }

    #[test]
    fn bump_node_and_mix_overlay_mode() {
        // Mix Overlay (mode 5): dark base -> 2*a*b, light base -> 1 - 2*(1-a)*(1-b).
        let ov = blend(5, [0.25, 0.75, 0.5, 1.0], [0.4, 0.8, 0.5, 1.0]);
        assert!((ov[0] - 0.2).abs() < 1e-6);
        assert!((ov[1] - 0.9).abs() < 1e-6);
        assert!((ov[2] - 0.5).abs() < 1e-6);

        // Bump feeds Principled Bump socket (11) -> MatSample::bump.
        let mut g = NodeGraph::default_material();
        let p = g.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
        let bump = g.add_node(NodeKind::Bump, [0.0, 0.0]).unwrap();
        {
            let b = g.node_mut(bump).unwrap();
            b.values[0] = [0.5, 0.0, 0.0, 1.0]; // Strength
            b.values[1] = [0.8, 0.0, 0.0, 1.0]; // Distance
            b.values[2] = [0.6, 0.0, 0.0, 1.0]; // Height
        }
        g.connect(bump, 0, p, 11).unwrap();
        let s = g.sample_material([0.5, 0.5]).unwrap();
        assert!((s.bump - 0.24).abs() < 1e-6, "expected 0.24, got {}", s.bump);
    }

    #[test]
    fn geometry_nodes_subdivide_shade_smooth_and_merge_by_distance() {
        let cube = crate::primitives::cube(2.0);

        // SubdivideGeo Catmull-Clark vs Simple + clamping.
        let mut g = NodeGraph::default_geometry();
        let inp = g.nodes[0].id;
        let out = g.nodes[1].id;
        let sub = g.add_node(NodeKind::SubdivideGeo, [0.0, 0.0]).unwrap();
        let ss = g.add_node(NodeKind::SetShadeSmooth, [120.0, 0.0]).unwrap();
        g.node_mut(sub).unwrap().values[1] = [2.0, 0.0, 0.0, 1.0]; // 2 levels -> 6 * 4 * 4 = 96 faces
        g.connect(inp, 0, sub, 0).unwrap();
        g.connect(sub, 0, ss, 0).unwrap();
        g.connect(ss, 0, out, 0).unwrap();

        let smooth_sub = g.eval_geometry(&cube);
        assert_eq!(smooth_sub.faces.len(), 96);
        assert!(smooth_sub.smooth);
        // Catmull-Clark shrinks cube corners toward a sphere.
        assert!(smooth_sub.verts[0].length() < cube.verts[0].length());

        // Switch to Simple subdivide (mode 1) and Flat shading (mode 1).
        g.node_mut(sub).unwrap().mode = 1;
        g.node_mut(sub).unwrap().values[1] = [1.0, 0.0, 0.0, 1.0];
        g.node_mut(ss).unwrap().mode = 1;
        let simple_flat = g.eval_geometry(&cube);
        assert_eq!(simple_flat.faces.len(), 24);
        assert!(!simple_flat.smooth);
        assert!((simple_flat.verts[0].length() - cube.verts[0].length()).abs() < 1e-5);

        // Levels > 4 are clamped safely to 4 (6 * 4^4 = 1536 faces).
        g.node_mut(sub).unwrap().values[1] = [99.0, 0.0, 0.0, 1.0];
        let capped = g.eval_geometry(&cube);
        assert_eq!(capped.faces.len(), 1536);

        // MergeByDistance welds coincident vertices from a joined mesh.
        let mut gm = NodeGraph::default_geometry();
        let gi = gm.nodes[0].id;
        let go = gm.nodes[1].id;
        let join = gm.add_node(NodeKind::Join, [0.0, 0.0]).unwrap();
        let merge = gm.add_node(NodeKind::MergeByDistance, [120.0, 0.0]).unwrap();
        gm.node_mut(merge).unwrap().values[1] = [0.01, 0.0, 0.0, 1.0];
        gm.connect(gi, 0, join, 0).unwrap();
        gm.connect(gi, 0, join, 1).unwrap();
        gm.connect(join, 0, merge, 0).unwrap();
        gm.connect(merge, 0, go, 0).unwrap();
        let merged = gm.eval_geometry(&cube);
        assert_eq!(merged.verts.len(), cube.verts.len(), "duplicate cube verts should weld back to 8");
    }

    #[test]
    fn bake_pbr_produces_spatial_maps_when_linked_and_none_when_constant() {
        // Default constant material: no spatial maps.
        let g0 = NodeGraph::default_material();
        let bp0 = g0.bake_pbr(8).unwrap();
        assert!(bp0.roughness_map.is_none());
        assert!(bp0.metallic_map.is_none());
        assert!(bp0.bump_map.is_none());

        // Constant Value node linked to Roughness: still constant -> None.
        let mut g1 = NodeGraph::default_material();
        let p1 = g1.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
        let val = g1.add_node(NodeKind::Value, [0.0, 0.0]).unwrap();
        g1.node_mut(val).unwrap().values[0] = [0.3, 0.0, 0.0, 1.0];
        g1.connect(val, 0, p1, 2).unwrap();
        let bp1 = g1.bake_pbr(8).unwrap();
        assert!(bp1.roughness_map.is_none());
        assert!((bp1.baked.roughness - 0.3).abs() < 1e-6);

        // Spatially varying Noise -> Roughness, Voronoi -> Metallic, Noise -> Bump -> Principled.Bump.
        let mut g2 = NodeGraph::default_material();
        let p2 = g2.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
        let noise = g2.add_node(NodeKind::Noise, [0.0, 0.0]).unwrap();
        let vor = g2.add_node(NodeKind::Voronoi, [0.0, 80.0]).unwrap();
        let bump = g2.add_node(NodeKind::Bump, [120.0, 160.0]).unwrap();
        g2.connect(noise, 0, p2, 2).unwrap(); // Roughness
        g2.connect(vor, 0, p2, 1).unwrap(); // Metallic
        g2.connect(noise, 0, bump, 2).unwrap(); // Bump Height
        g2.connect(bump, 0, p2, 11).unwrap(); // Principled Bump

        let size = 64u32; // exercises parallel chunked path too
        let bp2 = g2.bake_pbr(size).unwrap();
        let rmap = bp2.roughness_map.as_ref().expect("roughness_map should exist");
        let mmap = bp2.metallic_map.as_ref().expect("metallic_map should exist");
        let bmap = bp2.bump_map.as_ref().expect("bump_map should exist");
        let expected_len = (size * size * 4) as usize;
        assert_eq!(rmap.len(), expected_len);
        assert_eq!(mmap.len(), expected_len);
        assert_eq!(bmap.len(), expected_len);

        let b8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let (mut r_lo, mut r_hi) = (255u8, 0u8);
        let (mut m_lo, mut m_hi) = (255u8, 0u8);
        let (mut h_lo, mut h_hi) = (255u8, 0u8);
        for y in 0..size {
            for x in 0..size {
                let s = g2
                    .sample_material([(x as f32 + 0.5) / size as f32, 1.0 - (y as f32 + 0.5) / size as f32])
                    .unwrap();
                let o = ((y * size + x) * 4) as usize;
                let rv = b8(s.roughness);
                let mv = b8(s.metallic);
                let hv = b8(s.bump);
                assert_eq!(&rmap[o..o + 4], &[rv, rv, rv, 255]);
                assert_eq!(&mmap[o..o + 4], &[mv, mv, mv, 255]);
                assert_eq!(&bmap[o..o + 4], &[hv, hv, hv, 255]);
                r_lo = r_lo.min(rv);
                r_hi = r_hi.max(rv);
                m_lo = m_lo.min(mv);
                m_hi = m_hi.max(mv);
                h_lo = h_lo.min(hv);
                h_hi = h_hi.max(hv);
            }
        }
        assert!(r_hi > r_lo && m_hi > m_lo && h_hi > h_lo, "spatial maps must vary across UV");
    }

    fn all_nodes_material() -> (NodeGraph, u32, u32, u32, u32) {
        let mut g = NodeGraph::default_material();
        let p = g.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
        let tc = g.add_node(NodeKind::TexCoord, [-600.0, 0.0]).unwrap();
        let map = g.add_node(NodeKind::Mapping, [-480.0, 0.0]).unwrap();
        let noise = g.add_node(NodeKind::Noise, [-340.0, -80.0]).unwrap();
        let vor = g.add_node(NodeKind::Voronoi, [-340.0, 80.0]).unwrap();
        let tex = g.add_node(NodeKind::Texture, [-340.0, 220.0]).unwrap();
        let ramp = g.add_node(NodeKind::ColorRamp, [-200.0, -80.0]).unwrap();
        let mix = g.add_node(NodeKind::Mix, [-80.0, 0.0]).unwrap();
        let math = g.add_node(NodeKind::Math, [-200.0, 120.0]).unwrap();
        let vm = g.add_node(NodeKind::VectorMath, [-200.0, 240.0]).unwrap();
        let fresnel = g.add_node(NodeKind::Fresnel, [-200.0, 360.0]).unwrap();
        let bump = g.add_node(NodeKind::Bump, [-80.0, 320.0]).unwrap();
        let rgb = g.add_node(NodeKind::Rgb, [-200.0, 460.0]).unwrap();
        let val = g.add_node(NodeKind::Value, [-200.0, 540.0]).unwrap();

        g.node_mut(map).unwrap().values[2] = [0.0, 0.0, 45.0, 1.0];
        g.node_mut(mix).unwrap().mode = 5; // Overlay
        g.node_mut(math).unwrap().mode = 10; // Smoothstep
        g.node_mut(vm).unwrap().mode = 6; // Normalize
        g.node_mut(tex).unwrap().mode = 5; // Waves
        g.node_mut(rgb).unwrap().values[0] = [0.2, 0.4, 0.9, 1.0];
        g.node_mut(val).unwrap().values[0] = [1.5, 0.0, 0.0, 1.0];

        // Shared DAG fan-out: tc -> map -> (noise, vor, tex, vm)
        g.connect(tc, 0, map, 0).unwrap();
        g.connect(map, 0, noise, 0).unwrap();
        g.connect(map, 0, vor, 0).unwrap();
        g.connect(map, 0, tex, 0).unwrap();
        g.connect(map, 0, vm, 0).unwrap();
        // Shared noise fans out to ramp, mix factor, math, and bump.
        g.connect(noise, 0, ramp, 0).unwrap();
        g.connect(noise, 0, mix, 0).unwrap();
        g.connect(ramp, 0, mix, 1).unwrap();
        g.connect(vor, 1, mix, 2).unwrap();
        g.connect(mix, 0, p, 0).unwrap(); // Base Color
        g.connect(vor, 0, p, 1).unwrap(); // Metallic
        g.connect(noise, 0, math, 0).unwrap();
        g.connect(math, 0, p, 2).unwrap(); // Roughness
        g.connect(rgb, 0, p, 3).unwrap(); // Emission
        g.connect(tex, 1, p, 4).unwrap(); // Emission Strength
        g.connect(fresnel, 0, p, 8).unwrap(); // Clearcoat driven by Fresnel(N, V)
        g.connect(val, 0, p, 6).unwrap(); // IOR
        g.connect(vm, 1, p, 9).unwrap(); // Sheen
        g.connect(noise, 0, bump, 2).unwrap();
        g.connect(bump, 0, p, 11).unwrap(); // Bump

        (g, p, map, noise, fresnel)
    }

    fn assert_balanced_glsl(src: &str) {
        let (mut braces, mut parens) = (0i32, 0i32);
        for ch in src.chars() {
            match ch {
                '{' => braces += 1,
                '}' => {
                    braces -= 1;
                    assert!(braces >= 0, "unbalanced closing brace in GLSL");
                }
                '(' => parens += 1,
                ')' => {
                    parens -= 1;
                    assert!(parens >= 0, "unbalanced closing paren in GLSL");
                }
                _ => {}
            }
        }
        assert_eq!(braces, 0, "unbalanced braces in GLSL");
        assert_eq!(parens, 0, "unbalanced parens in GLSL");
        assert!(!src.contains("NaN") && !src.contains("inf") && !src.contains("Inf"), "non-finite literal in GLSL");
    }

    #[test]
    fn glsl_and_glsl_pbr_complex_dag_cse_validity_and_hash() {
        let (mut g, p, map, noise, _fresnel) = all_nodes_material();

        // Standard to_glsl()
        let glsl = g.to_glsl().expect("to_glsl");
        assert!(glsl.contains("void atlas_material(vec2 uv, out vec4 base, out float metallic, out float roughness, out vec3 emission)"));
        assert_balanced_glsl(&glsl);

        // Full PBR to_glsl_pbr()
        let pbr = g.to_glsl_pbr().expect("to_glsl_pbr");
        assert!(pbr.source.contains(
            "void atlas_material_pbr(vec2 uv, vec3 world_pos, vec3 N, vec3 V, out vec4 base, out float metallic, out float roughness, out vec3 emission, out float transmission, out float ior, out float subsurface, out float clearcoat, out float sheen, out float specular, out float bump_height)"
        ));
        assert_balanced_glsl(&pbr.source);
        assert!(pbr.uses_view_normal);
        assert!(pbr.uses_bump);

        // DAG CSE: each shared upstream node is emitted exactly once.
        assert_eq!(pbr.source.matches(&format!("vec4 n{map}_0 =")).count(), 1, "Mapping node must be emitted once");
        assert_eq!(pbr.source.matches(&format!("vec4 n{noise}_0 =")).count(), 1, "Noise node must be emitted once");

        // Deterministic hash: unchanged on repeat or moving visual node pos; changes on param/link edit.
        let pbr_repeat = g.to_glsl_pbr().unwrap();
        assert_eq!(pbr.hash, pbr_repeat.hash);
        g.node_mut(noise).unwrap().pos = [123.0, -456.0];
        assert_eq!(g.to_glsl_pbr().unwrap().hash, pbr.hash);
        g.node_mut(noise).unwrap().values[1] = [9.5, 0.0, 0.0, 1.0];
        let pbr_changed = g.to_glsl_pbr().unwrap();
        assert_ne!(pbr_changed.hash, pbr.hash);

        // Disconnecting Fresnel and Bump clears uses_view_normal and uses_bump.
        g.disconnect_input(p, 8);
        g.disconnect_input(p, 11);
        let pbr_plain = g.to_glsl_pbr().unwrap();
        assert!(!pbr_plain.uses_view_normal);
        assert!(!pbr_plain.uses_bump);

        // Every mode of Math, VectorMath, Mix, and Texture emits clean balanced GLSL with distinct hashes.
        for (kind, mode_count, out_sock, dst_sock) in [
            (NodeKind::Math, NodeKind::Math.modes().len(), 0, 2),
            (NodeKind::VectorMath, NodeKind::VectorMath.modes().len(), 0, 0),
            (NodeKind::Mix, NodeKind::Mix.modes().len(), 0, 0),
            (NodeKind::Texture, NodeKind::Texture.modes().len(), 0, 0),
        ] {
            let mut hashes = HashSet::new();
            for mode in 0..mode_count as u32 {
                let mut gm = NodeGraph::default_material();
                let pm = gm.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
                let nid = gm.add_node(kind, [0.0, 0.0]).unwrap();
                gm.node_mut(nid).unwrap().mode = mode;
                gm.connect(nid, out_sock, pm, dst_sock).unwrap();
                let compiled = gm.to_glsl_pbr().unwrap();
                assert_balanced_glsl(&compiled.source);
                hashes.insert(compiled.hash);
            }
            assert_eq!(hashes.len(), mode_count, "{kind:?} modes should produce distinct GLSL hashes");
        }

        // Validate both GL 3.30 core and GLES 3.00 with glslangValidator when installed.
        let Ok(dir) = std::env::temp_dir().canonicalize() else { return };
        for (tag, header) in [
            ("gl330", "#version 330 core\n"),
            ("gles300", "#version 300 es\nprecision highp float;\n"),
        ] {
            let path = dir.join(format!("atlas_nodes_pbr_{tag}_{}.frag", std::process::id()));
            let full = format!(
                "{header}out vec4 o;\nin vec2 uv;\nin vec3 wp;\nin vec3 vn;\nin vec3 vv;\n{}\nvoid main() {{\n    vec4 base; float met; float rgh; vec3 em; float tr; float ior; float sss; float cc; float sh; float sp; float bh;\n    atlas_material_pbr(uv, wp, vn, vv, base, met, rgh, em, tr, ior, sss, cc, sh, sp, bh);\n    o = base + vec4(em, met + rgh + tr + ior + sss + cc + sh + sp + bh);\n}}\n",
                pbr.source
            );
            std::fs::write(&path, full).unwrap();
            let Ok(out) = std::process::Command::new("glslangValidator").arg(&path).output() else {
                let _ = std::fs::remove_file(&path);
                return;
            };
            let _ = std::fs::remove_file(&path);
            assert!(out.status.success(), "{tag}: {}", String::from_utf8_lossy(&out.stdout));
        }
    }

    #[test]
    fn every_node_text_is_in_lang_txt() {
        let lang = include_str!("lang.txt");
        let mut keys: HashMap<&str, usize> = HashMap::new();
        for line in lang.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            if let Some((k, v)) = line.split_once('§') {
                assert!(!v.trim().is_empty(), "empty translation for `{k}`");
                *keys.entry(k).or_insert(0) += 1;
            }
        }
        let mut missing = Vec::new();
        let mut duplicated = Vec::new();
        for text in NodeKind::texts() {
            if !text.chars().any(|c| c.is_ascii_alphabetic()) || text.contains('{') {
                continue;
            }
            match keys.get(text).copied() {
                None => missing.push(text),
                Some(count) if count > 1 => duplicated.push(text),
                Some(_) => {}
            }
        }
        missing.sort();
        missing.dedup();
        duplicated.sort();
        duplicated.dedup();
        assert!(missing.is_empty(), "missing from crates/atlas-core/src/lang.txt: {missing:#?}");
        assert!(duplicated.is_empty(), "duplicate keys in crates/atlas-core/src/lang.txt: {duplicated:#?}");
    }

    #[test]
    fn macro_inputs_and_remap_cpu_and_glsl() {
        let mut g = NodeGraph::default_material();
        let p = g.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
        let mi = g.add_node(NodeKind::MacroInputs, [-420.0, 0.0]).unwrap();
        let rm = g.add_node(NodeKind::Remap, [-220.0, 0.0]).unwrap();

        // Knob 0 = 0.5 -> Remap [0, 1] -> [0.2, 1.0] with curve 2.0: 0.5^2 = 0.25 -> 0.4
        g.node_mut(mi).unwrap().values[0] = [0.5, 0.0, 0.0, 1.0];
        let rnode = g.node_mut(rm).unwrap();
        rnode.values[1] = [0.0, 0.0, 0.0, 1.0];
        rnode.values[2] = [1.0, 0.0, 0.0, 1.0];
        rnode.values[3] = [0.2, 0.0, 0.0, 1.0];
        rnode.values[4] = [1.0, 0.0, 0.0, 1.0];
        rnode.values[5] = [2.0, 0.0, 0.0, 1.0];

        g.connect(mi, 0, rm, 0).unwrap();
        g.connect(rm, 0, p, 2).unwrap(); // Roughness
        g.connect(mi, 1, p, 1).unwrap(); // Metallic
        g.node_mut(mi).unwrap().values[1] = [0.75, 0.0, 0.0, 1.0];

        let s = g.sample_material([0.5, 0.5]).unwrap();
        assert!((s.roughness - 0.4).abs() < 1e-5, "roughness={}", s.roughness);
        assert!((s.metallic - 0.75).abs() < 1e-5, "metallic={}", s.metallic);

        // Baked PBR matches CPU sample_material.
        let baked = g.bake_pbr(4).unwrap();
        assert!((baked.baked.roughness - 0.4).abs() < 1e-5);
        assert!((baked.baked.metallic - 0.75).abs() < 1e-5);

        // Unclamped remap mode (mode = 1) extrapolates beyond 1.0.
        assert!((eval_remap(1.5, 0.0, 1.0, 0.0, 10.0, 1.0, true) - 10.0).abs() < 1e-5);
        assert!((eval_remap(1.5, 0.0, 1.0, 0.0, 10.0, 1.0, false) - 15.0).abs() < 1e-5);

        // GLSL emits u_fx_knobs uniform and atlas_remap, and changing knob defaults does NOT change hash!
        let pbr1 = g.to_glsl_pbr().unwrap();
        assert!(pbr1.uses_fx_knobs);
        assert!(pbr1.source.contains("uniform vec4 u_fx_knobs[4];"));
        assert!(pbr1.source.contains("atlas_remap("));
        assert!(pbr1.source.contains("u_fx_knobs[0].x"));
        assert!(pbr1.source.contains("u_fx_knobs[1].x"));

        g.node_mut(mi).unwrap().values[0] = [0.9, 0.0, 0.0, 1.0];
        let pbr2 = g.to_glsl_pbr().unwrap();
        assert_eq!(pbr1.hash, pbr2.hash, "updating MacroInputs values must not trigger shader recompile");
    }
}
