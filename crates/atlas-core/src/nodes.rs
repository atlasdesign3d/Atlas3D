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
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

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
    Noise,
    Texture,
    Mix,
    ColorRamp,
    Value,
    Rgb,
    Principled,
    MaterialOutput,
    // geometry
    GroupInput,
    GroupOutput,
    PrimitiveNode,
    Transform,
    DistributePoints,
    InstanceOnPoints,
    Join,
}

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
    pub const MATERIAL: [NodeKind; 9] = [
        NodeKind::TexCoord,
        NodeKind::Noise,
        NodeKind::Texture,
        NodeKind::Mix,
        NodeKind::ColorRamp,
        NodeKind::Value,
        NodeKind::Rgb,
        NodeKind::Principled,
        NodeKind::MaterialOutput,
    ];
    pub const GEOMETRY: [NodeKind; 7] = [
        NodeKind::GroupInput,
        NodeKind::GroupOutput,
        NodeKind::PrimitiveNode,
        NodeKind::Transform,
        NodeKind::DistributePoints,
        NodeKind::InstanceOnPoints,
        NodeKind::Join,
    ];

    pub fn domain(self) -> Domain {
        if Self::MATERIAL.contains(&self) { Domain::Material } else { Domain::Geometry }
    }

    pub fn name(self) -> &'static str {
        match self {
            NodeKind::TexCoord => "Texture Coordinate",
            NodeKind::Noise => "Noise Texture",
            NodeKind::Texture => "Pattern Texture",
            NodeKind::Mix => "Mix Color",
            NodeKind::ColorRamp => "Color Ramp",
            NodeKind::Value => "Value",
            NodeKind::Rgb => "RGB",
            NodeKind::Principled => "Principled BSDF",
            NodeKind::MaterialOutput => "Material Output",
            NodeKind::GroupInput => "Group Input",
            NodeKind::GroupOutput => "Group Output",
            NodeKind::PrimitiveNode => "Primitive",
            NodeKind::Transform => "Transform Geometry",
            NodeKind::DistributePoints => "Distribute Points on Faces",
            NodeKind::InstanceOnPoints => "Instance on Points",
            NodeKind::Join => "Join Geometry",
        }
    }

    /// Menu group in the Add menu.
    pub fn category(self) -> &'static str {
        match self {
            NodeKind::TexCoord | NodeKind::Value | NodeKind::Rgb => "Input",
            NodeKind::Noise | NodeKind::Texture => "Texture",
            NodeKind::Mix | NodeKind::ColorRamp => "Color",
            NodeKind::Principled | NodeKind::MaterialOutput => "Shader",
            NodeKind::GroupInput | NodeKind::GroupOutput => "Group",
            NodeKind::PrimitiveNode => "Mesh",
            NodeKind::Transform | NodeKind::Join => "Geometry",
            NodeKind::DistributePoints | NodeKind::InstanceOnPoints => "Points",
        }
    }

    /// Names of the node's modes (a drop-down), empty if it has none.
    pub fn modes(self) -> &'static [&'static str] {
        match self {
            NodeKind::Texture => &["Checker", "Stripes", "Dots", "Gradient", "Bricks", "Waves"],
            NodeKind::Mix => &["Mix", "Add", "Multiply", "Subtract", "Screen"],
            NodeKind::PrimitiveNode => &["Cube", "Sphere", "Cylinder", "Cone", "Torus", "Plane"],
            _ => &[],
        }
    }

    /// Value/RGB nodes keep their value in a field, not in a socket.
    pub fn field_only(self) -> bool {
        matches!(self, NodeKind::Value | NodeKind::Rgb)
    }

    /// Every fixed text of the nodes (names, groups, modes, sockets) so the
    /// interface can be translated.
    pub fn texts() -> Vec<&'static str> {
        let mut v = vec![];
        for k in Self::MATERIAL.iter().chain(Self::GEOMETRY.iter()) {
            v.push(k.name());
            v.push(k.category());
            v.extend(k.modes());
            v.extend(k.inputs().iter().map(|s| s.name));
            v.extend(k.outputs().iter().map(|s| s.0));
        }
        v
    }

    pub fn inputs(self) -> Vec<SockDef> {
        use SockTy::*;
        match self {
            NodeKind::TexCoord | NodeKind::GroupInput => vec![],
            NodeKind::Noise => vec![sd("Vector", Vector, G), sd("Scale", Float, [5.0, 0.0, 0.0, 1.0]), sd("Detail", Float, [2.0, 0.0, 0.0, 1.0])],
            NodeKind::Texture => vec![
                sd("Vector", Vector, G),
                sd("Scale", Float, [5.0, 0.0, 0.0, 1.0]),
                sd("Color 1", Color, [0.05, 0.05, 0.05, 1.0]),
                sd("Color 2", Color, [0.95, 0.95, 0.95, 1.0]),
            ],
            NodeKind::Mix => vec![sd("Factor", Float, [0.5, 0.0, 0.0, 1.0]), sd("A", Color, [0.5, 0.5, 0.5, 1.0]), sd("B", Color, [0.5, 0.5, 0.5, 1.0])],
            NodeKind::ColorRamp => vec![sd("Factor", Float, [0.5, 0.0, 0.0, 1.0])],
            NodeKind::Value => vec![sd("Value", Float, [1.0, 0.0, 0.0, 1.0])],
            NodeKind::Rgb => vec![sd("Color", Color, [0.8, 0.8, 0.8, 1.0])],
            NodeKind::Principled => vec![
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
            ],
            NodeKind::MaterialOutput => vec![sd("Surface", Shader, G)],
            NodeKind::GroupOutput => vec![sd("Geometry", Geometry, G)],
            NodeKind::PrimitiveNode => vec![sd("Size", Float, [1.0, 0.0, 0.0, 1.0])],
            NodeKind::Transform => vec![
                sd("Geometry", Geometry, G),
                sd("Translation", Vector, G),
                sd("Rotation", Vector, G),
                sd("Scale", Vector, [1.0, 1.0, 1.0, 1.0]),
            ],
            NodeKind::DistributePoints => vec![sd("Mesh", Geometry, G), sd("Density", Float, [10.0, 0.0, 0.0, 1.0]), sd("Seed", Float, G)],
            NodeKind::InstanceOnPoints => vec![sd("Points", Geometry, G), sd("Instance", Geometry, G), sd("Scale", Float, [0.2, 0.0, 0.0, 1.0])],
            NodeKind::Join => vec![sd("Geometry A", Geometry, G), sd("Geometry B", Geometry, G), sd("Geometry C", Geometry, G)],
        }
    }

    pub fn outputs(self) -> Vec<(&'static str, SockTy)> {
        use SockTy::*;
        match self {
            NodeKind::TexCoord => vec![("UV", Vector)],
            NodeKind::Noise => vec![("Factor", Float), ("Color", Color)],
            NodeKind::Texture => vec![("Color", Color), ("Factor", Float)],
            NodeKind::Mix | NodeKind::ColorRamp | NodeKind::Rgb => vec![("Color", Color)],
            NodeKind::Value => vec![("Value", Float)],
            NodeKind::Principled => vec![("BSDF", Shader)],
            NodeKind::MaterialOutput | NodeKind::GroupOutput => vec![],
            NodeKind::GroupInput => vec![("Geometry", Geometry)],
            NodeKind::PrimitiveNode | NodeKind::Transform | NodeKind::InstanceOnPoints | NodeKind::Join => vec![("Geometry", Geometry)],
            NodeKind::DistributePoints => vec![("Points", Geometry)],
        }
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
}

type Val = [f32; 4];

fn conv(v: Val, from: SockTy, to: SockTy) -> Val {
    match (from, to) {
        (SockTy::Float, SockTy::Color | SockTy::Vector) => [v[0], v[0], v[0], 1.0],
        (SockTy::Color | SockTy::Vector, SockTy::Float) => [(v[0] + v[1] + v[2]) / 3.0, 0.0, 0.0, 1.0],
        _ => v,
    }
}

// ---------------------------------------------------------------- noise

fn hash3(x: i32, y: i32, z: i32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(374761393)
        .wrapping_add((y as u32).wrapping_mul(668265263))
        .wrapping_add((z as u32).wrapping_mul(2246822519));
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    h ^= h >> 16;
    (h & 0xffffff) as f32 / 16777215.0
}

fn vnoise(p: [f32; 3]) -> f32 {
    let f = p.map(|v| v.floor());
    let i = f.map(|v| v as i32);
    let t = [p[0] - f[0], p[1] - f[1], p[2] - f[2]].map(|t| t * t * (3.0 - 2.0 * t));
    let h = |dx, dy, dz| hash3(i[0] + dx, i[1] + dy, i[2] + dz);
    let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let x00 = l(h(0, 0, 0), h(1, 0, 0), t[0]);
    let x10 = l(h(0, 1, 0), h(1, 1, 0), t[0]);
    let x01 = l(h(0, 0, 1), h(1, 0, 1), t[0]);
    let x11 = l(h(0, 1, 1), h(1, 1, 1), t[0]);
    l(l(x00, x10, t[1]), l(x01, x11, t[1]), t[2])
}

/// Fractal value noise in 0..1; `detail` is the number of extra octaves.
pub fn fbm(p: [f32; 3], detail: f32) -> f32 {
    let octaves = detail.clamp(0.0, 8.0).round() as i32 + 1;
    let (mut sum, mut amp, mut norm, mut q) = (0.0, 0.5, 0.0, p);
    for _ in 0..octaves {
        sum += amp * vnoise(q);
        norm += amp;
        amp *= 0.5;
        q = q.map(|v| v * 2.0);
    }
    sum / norm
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
        self.nodes.push(Node { id, kind, pos, mode: 0, values: kind.inputs().iter().map(|s| s.default).collect(), ramp });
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
            k.inputs().get(sock).map(|s| s.ty)
        } else {
            k.outputs().get(sock).map(|s| s.1)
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
        let def = n.kind.inputs();
        match self.link_into(n.id, i) {
            Some(l) if depth < 64 => {
                let from_ty = self.socket_ty(l.from, false, l.from_sock).unwrap_or(SockTy::Float);
                conv(self.output_val(l.from, l.from_sock, uv, depth + 1), from_ty, def[i].ty)
            }
            _ => {
                // Unlinked coordinates default to the UV.
                if def[i].name == "Vector" && matches!(n.kind, NodeKind::Noise | NodeKind::Texture) {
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
            NodeKind::Value => {
                let v = inp(0)[0];
                [v, v, v, 1.0]
            }
            NodeKind::Rgb => inp(0),
            _ => G,
        }
    }

    /// Evaluate the material at a UV. `None` when the graph has no
    /// Principled node connected to the output.
    pub fn sample_material(&self, uv: [f32; 2]) -> Option<MatSample> {
        let p = self.principled()?;
        let inp = |i| self.input_val(p, i, uv, 0);
        let e = inp(3);
        Some(MatSample {
            base: inp(0),
            metallic: inp(1)[0].clamp(0.0, 1.0),
            roughness: inp(2)[0].clamp(0.0, 1.0),
            emission: [e[0], e[1], e[2]],
            emission_strength: inp(4)[0].max(0.0),
            layers: [inp(5)[0].clamp(0.0, 1.0), inp(6)[0].clamp(1.0, 3.0), inp(7)[0].clamp(0.0, 1.0), inp(8)[0].clamp(0.0, 1.0), inp(9)[0].clamp(0.0, 1.0), inp(10)[0].clamp(0.0, 1.0)],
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
        self.principled()?;
        let size = size.clamp(2, 1024);
        let n = (size * size) as usize;
        let (mut base, mut emit) = (Vec::with_capacity(n * 4), Vec::with_capacity(n * 4));
        let (mut met, mut rough, mut stren) = (0.0, 0.0, 0.0);
        let mut layers = [0.0f32; 6];
        let mut any_emit = false;
        let b8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        for y in 0..size {
            for x in 0..size {
                let s = self.sample_material([(x as f32 + 0.5) / size as f32, 1.0 - (y as f32 + 0.5) / size as f32])?;
                base.extend_from_slice(&[b8(s.base[0]), b8(s.base[1]), b8(s.base[2]), b8(s.base[3])]);
                emit.extend_from_slice(&[b8(s.emission[0]), b8(s.emission[1]), b8(s.emission[2]), 255]);
                any_emit |= s.emission.iter().any(|c| *c > 0.0);
                met += s.metallic;
                rough += s.roughness;
                stren += s.emission_strength;
                for (a, v) in layers.iter_mut().zip(s.layers) {
                    *a += v;
                }
            }
        }
        let k = n as f32;
        Some(Baked {
            size,
            base,
            emission: any_emit.then_some(emit),
            metallic: met / k,
            roughness: rough / k,
            emission_strength: if any_emit { stren / k } else { 0.0 },
            layers: layers.map(|v| v / k),
        })
    }

    // ----------------------------------------------------------- GLSL

    /// GLSL (330 / ES 300 compatible) source: helpers plus
    /// `void atlas_material(vec2 uv, out vec4 base, out float metallic,
    /// out float roughness, out vec3 emission)`. `None` if there is no
    /// Principled node connected to the output.
    pub fn to_glsl(&self) -> Option<String> {
        let p = self.principled()?;
        let mut c = Glsl { g: self, lines: vec![], done: HashSet::new() };
        let args: Vec<String> = (0..5).map(|i| c.input(p, i)).collect();
        let mut s = String::from(GLSL_PRELUDE);
        s.push_str("void atlas_material(vec2 uv, out vec4 base, out float metallic, out float roughness, out vec3 emission) {\n");
        for l in &c.lines {
            s.push_str("    ");
            s.push_str(l);
            s.push('\n');
        }
        s.push_str(&format!(
            "    base = {};\n    metallic = clamp({}.x, 0.0, 1.0);\n    roughness = clamp({}.x, 0.0, 1.0);\n    emission = {}.rgb * max({}.x, 0.0);\n}}\n",
            args[0], args[1], args[2], args[3], args[4]
        ));
        Some(s)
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
        n.values.get(i).copied().unwrap_or_else(|| n.kind.inputs()[i].default)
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
    let mut out = Mesh::default();
    if inst.faces.is_empty() {
        return out;
    }
    for p in &points.verts {
        if out.faces.len() + inst.faces.len() > MAX_FACES {
            break;
        }
        let mut c = inst.clone();
        c.transform(Mat4::from_scale_rotation_translation(Vec3::splat(scale), Quat::IDENTITY, *p));
        out.append(&c);
    }
    out.smooth = inst.smooth;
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
    for (int k = 0; k < octaves; k++) {
        sum += amp * atlas_vnoise(p);
        norm += amp;
        amp *= 0.5;
        p *= 2.0;
    }
    return sum / norm;
}
";

fn glsl_f(v: f32) -> String {
    let v = if v.is_finite() { v } else { 0.0 };
    format!("{v:?}")
}
fn glsl_vec4(v: Val) -> String {
    format!("vec4({}, {}, {}, {})", glsl_f(v[0]), glsl_f(v[1]), glsl_f(v[2]), glsl_f(v[3]))
}

struct Glsl<'a> {
    g: &'a NodeGraph,
    lines: Vec<String>,
    done: HashSet<u32>,
}

impl Glsl<'_> {
    /// Expression (a `vec4`) for input `i` of node `n`.
    fn input(&mut self, n: &Node, i: usize) -> String {
        let def = n.kind.inputs();
        match self.g.link_into(n.id, i) {
            Some(l) if self.done.len() < 256 => {
                self.emit(l.from);
                let from = self.g.socket_ty(l.from, false, l.from_sock).unwrap_or(SockTy::Float);
                let e = format!("n{}_{}", l.from, l.from_sock);
                match (from, def[i].ty) {
                    (SockTy::Float, SockTy::Color | SockTy::Vector) => format!("vec4(vec3({e}.x), 1.0)"),
                    (SockTy::Color | SockTy::Vector, SockTy::Float) => format!("vec4(dot({e}.rgb, vec3(1.0 / 3.0)), 0.0, 0.0, 1.0)"),
                    _ => e,
                }
            }
            _ => {
                if def[i].name == "Vector" && matches!(n.kind, NodeKind::Noise | NodeKind::Texture) {
                    "vec4(uv, 0.0, 1.0)".into()
                } else {
                    glsl_vec4(n.values.get(i).copied().unwrap_or(def[i].default))
                }
            }
        }
    }

    fn emit(&mut self, id: u32) {
        if !self.done.insert(id) {
            return;
        }
        let Some(n) = self.g.node(id) else { return };
        let mut a = vec![];
        for i in 0..n.kind.inputs().len() {
            a.push(self.input(n, i));
        }
        let v = |k: usize| format!("n{id}_{k}");
        match n.kind {
            NodeKind::TexCoord => self.lines.push(format!("vec4 {} = vec4(uv, 0.0, 1.0);", v(0))),
            NodeKind::Noise => {
                let l = &mut self.lines;
                l.push(format!("vec4 n{id}_in = {};", a[0]));
                l.push(format!("float n{id}_s = ({}).x;", a[1]));
                l.push(format!("float n{id}_f = atlas_fbm(n{id}_in.xyz * n{id}_s, ({}).x);", a[2]));
                l.push(format!("vec4 {} = vec4(vec3(n{id}_f), 1.0);", v(0)));
                l.push(format!(
                    "vec4 {} = vec4(n{id}_f, atlas_fbm(n{id}_in.xyz * n{id}_s + vec3(17.3, 12.11, 22.49), ({}).x), atlas_fbm(n{id}_in.xyz * n{id}_s + vec3(41.9, 29.33, 54.47), ({}).x), 1.0);",
                    v(1), a[2], a[2]
                ));
            }
            NodeKind::Texture => {
                let l = &mut self.lines;
                l.push(format!("vec4 n{id}_in = {};", a[0]));
                l.push(format!("vec2 n{id}_p = n{id}_in.xy * ({}).x;", a[1]));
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
                let b = match n.mode {
                    1 => "(a + b)",
                    2 => "(a * b)",
                    3 => "(a - b)",
                    4 => "(1.0 - (1.0 - a) * (1.0 - b))",
                    _ => "b",
                };
                let l = &mut self.lines;
                l.push(format!("vec3 n{id}_a = ({}).rgb;", a[1]));
                l.push(format!("vec3 n{id}_b = ({}).rgb;", a[2]));
                let blended = b.replace('a', &format!("n{id}_a")).replace('b', &format!("n{id}_b"));
                l.push(format!(
                    "vec4 {} = vec4(mix(n{id}_a, {blended}, clamp(({}).x, 0.0, 1.0)), 1.0);",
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
            NodeKind::Value => self.lines.push(format!("vec4 {} = vec4(vec3(({}).x), 1.0);", v(0), a[0])),
            NodeKind::Rgb => self.lines.push(format!("vec4 {} = {};", v(0), a[0])),
            _ => {}
        }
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
}
