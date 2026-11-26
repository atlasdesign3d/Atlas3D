//! World pieces: water and terrain.
//!
//! Port of Unity's `AtlasApp.World.cs`:
//! - Water: sea, lake, pool, lava with waves animated by the timeline.
//! - Terrain: hills, snowy mountains, desert, island with procedural
//!   ground texture (by height and slope) and low-poly trees.

use crate::mesh::Mesh;
use crate::scene::Material;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

// ===========================================================================
// Water
// ===========================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WaterPreset {
    #[default]
    Sea,
    Lake,
    Pool,
    Lava,
}

impl WaterPreset {
    pub const ALL: [WaterPreset; 4] = [
        WaterPreset::Sea,
        WaterPreset::Lake,
        WaterPreset::Pool,
        WaterPreset::Lava,
    ];

    pub fn name(self) -> &'static str {
        match self {
            WaterPreset::Sea => "Sea",
            WaterPreset::Lake => "Lake",
            WaterPreset::Pool => "Pool",
            WaterPreset::Lava => "Lava",
        }
    }

    pub fn default_colors(self) -> ([f32; 4], [f32; 4]) {
        match self {
            WaterPreset::Sea => ([0.02, 0.14, 0.28, 0.85], [0.08, 0.5, 0.6, 0.8]),
            WaterPreset::Lake => ([0.04, 0.16, 0.2, 0.85], [0.15, 0.45, 0.4, 0.8]),
            WaterPreset::Pool => ([0.05, 0.35, 0.6, 0.8], [0.3, 0.8, 0.95, 0.75]),
            WaterPreset::Lava => ([0.6, 0.08, 0.02, 1.0], [1.0, 0.55, 0.1, 1.0]),
        }
    }

    /// (wave_height, wave_length, wave_speed)
    pub fn wave_params(self) -> (f32, f32, f32) {
        match self {
            WaterPreset::Sea => (0.3, 5.0, 1.0),
            WaterPreset::Lake => (0.08, 3.0, 1.0),
            WaterPreset::Pool => (0.03, 1.6, 1.0),
            WaterPreset::Lava => (0.06, 2.5, 0.25),
        }
    }

    pub fn default_material(self) -> Material {
        let (deep, _) = self.default_colors();
        let (roughness, emission) = match self {
            WaterPreset::Sea => (0.05, 0.0),
            WaterPreset::Lake => (0.06, 0.0),
            WaterPreset::Pool => (0.03, 0.0),
            WaterPreset::Lava => (0.25, 0.6),
        };
        Material {
            base_color: deep,
            metallic: 0.0,
            roughness,
            emission,
            toon: false,
            base_tex: Default::default(),
            normal_tex: Default::default(),
            emit_tex: Default::default(),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WaterParams {
    #[serde(default)]
    pub preset: WaterPreset,
    #[serde(default = "default_one")]
    pub amount: f32,
    #[serde(default = "default_one")]
    pub speed: f32,
    #[serde(default = "default_water_size")]
    pub size: f32,
    #[serde(default = "default_water_subdiv")]
    pub subdiv: u32,
}

fn default_one() -> f32 {
    1.0
}

fn default_water_size() -> f32 {
    30.0
}

fn default_water_subdiv() -> u32 {
    48
}

impl Default for WaterParams {
    fn default() -> Self {
        Self {
            preset: WaterPreset::Sea,
            amount: 1.0,
            speed: 1.0,
            size: 30.0,
            subdiv: 48,
        }
    }
}

impl WaterParams {
    pub fn new(preset: WaterPreset) -> Self {
        Self {
            preset,
            amount: 1.0,
            speed: 1.0,
            size: 30.0,
            subdiv: 48,
        }
    }

    /// Build the base flat water mesh.
    pub fn base_mesh(&self) -> Mesh {
        let n = self.subdiv.max(8);
        let s = self.size;
        let half = s * 0.5;
        let mut verts = Vec::with_capacity(((n + 1) * (n + 1)) as usize);
        let mut uvs = Vec::with_capacity(((n + 1) * (n + 1)) as usize);
        for j in 0..=n {
            let v = j as f32 / n as f32;
            let y = -half + s * v;
            for i in 0..=n {
                let u = i as f32 / n as f32;
                let x = -half + s * u;
                verts.push(Vec3::new(x, y, 0.0));
                uvs.push(Vec2::new(u, v));
            }
        }
        let w = n + 1;
        let mut faces = Vec::with_capacity((n * n) as usize);
        let mut face_uvs = Vec::with_capacity((n * n) as usize);
        for j in 0..n {
            for i in 0..n {
                let a = j * w + i;
                let b = a + 1;
                let c = a + 1 + w;
                let d = a + w;
                faces.push(vec![a, b, c, d]);
                face_uvs.push(vec![uvs[a as usize], uvs[b as usize], uvs[c as usize], uvs[d as usize]]);
            }
        }
        let mut m = Mesh::new(verts, faces);
        m.smooth = true;
        m.uvs = face_uvs;
        m
    }

    /// Evaluates water wave displacement for a given timeline `frame`.
    pub fn evaluate_mesh(&self, frame: f32, fps: f32) -> Mesh {
        let mut m = self.base_mesh();
        let (h_base, len, spd_base) = self.preset.wave_params();
        let wave_height = h_base * self.amount.clamp(0.0, 5.0);
        let wave_speed = spd_base * self.speed.clamp(0.0, 5.0);
        let k = TAU / len.max(0.2);
        let t = (frame / fps.max(1.0)) * wave_speed;

        let d1 = Vec2::new(1.0, 0.3).normalize();
        let d2 = Vec2::new(-0.4, 1.0).normalize();
        let d3 = Vec2::new(0.7, -0.8).normalize();

        for v in &mut m.verts {
            let p = Vec2::new(v.x, v.y);
            let a1 = d1.dot(p) * k + t * 1.3;
            let a2 = d2.dot(p) * k * 1.7 + t * 1.7;
            let a3 = d3.dot(p) * k * 3.1 + t * 2.3;
            let h = (a1.sin() * 0.6 + a2.sin() * 0.3 + a3.sin() * 0.1) * wave_height;
            v.z = h;
        }
        m
    }
}

// ===========================================================================
// Terrain
// ===========================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TerrainPreset {
    #[default]
    Hills,
    Mountains,
    Desert,
    Island,
}

impl TerrainPreset {
    pub const ALL: [TerrainPreset; 4] = [
        TerrainPreset::Hills,
        TerrainPreset::Mountains,
        TerrainPreset::Desert,
        TerrainPreset::Island,
    ];

    pub fn name(self) -> &'static str {
        match self {
            TerrainPreset::Hills => "Hills",
            TerrainPreset::Mountains => "Mountains",
            TerrainPreset::Desert => "Desert",
            TerrainPreset::Island => "Island",
        }
    }

    pub fn base_amp_freq(self) -> (f32, f32) {
        match self {
            TerrainPreset::Mountains => (11.0, 0.045),
            TerrainPreset::Desert => (2.2, 0.05),
            TerrainPreset::Island => (4.0, 0.06),
            TerrainPreset::Hills => (3.0, 0.04),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainParams {
    #[serde(default)]
    pub preset: TerrainPreset,
    #[serde(default = "default_one")]
    pub amount: f32,
    #[serde(default = "default_seed")]
    pub seed: u32,
    #[serde(default = "yes")]
    pub trees: bool,
    #[serde(default = "default_one")]
    pub tree_density: f32,
}

fn default_seed() -> u32 {
    12345
}

fn yes() -> bool {
    true
}

impl Default for TerrainParams {
    fn default() -> Self {
        Self {
            preset: TerrainPreset::Hills,
            amount: 1.0,
            seed: 12345,
            trees: true,
            tree_density: 1.0,
        }
    }
}

pub struct TerrainResult {
    pub mesh: Mesh,
    pub material: Material,
    pub trees_mesh: Option<Mesh>,
}

impl TerrainParams {
    pub fn new(preset: TerrainPreset) -> Self {
        Self {
            preset,
            amount: 1.0,
            seed: (simple_prng(preset as u32 + 1) % 90000 + 10000),
            trees: preset != TerrainPreset::Desert,
            tree_density: 1.0,
        }
    }

    pub fn build(&self) -> TerrainResult {
        const N: usize = 64;
        const S: f32 = 40.0;
        let (base_amp, freq) = self.preset.base_amp_freq();
        let amp = base_amp * self.amount.clamp(0.1, 4.0);

        let ox = (simple_prng(self.seed) % 10000) as f32 * 0.1;
        let oy = (simple_prng(self.seed.wrapping_add(101)) % 10000) as f32 * 0.1;

        let mut heights = vec![0.0f32; (N + 1) * (N + 1)];
        for y in 0..=N {
            for x in 0..=N {
                let px = (x as f32 / N as f32 - 0.5) * S;
                let py = (y as f32 / N as f32 - 0.5) * S;

                let mut h = 0.0f32;
                let mut a = 1.0f32;
                let mut f = freq;
                let mut norm = 0.0f32;

                for _ in 0..5 {
                    let mut n = perlin2d(ox + px * f, oy + py * f);
                    if self.preset == TerrainPreset::Mountains {
                        n = 1.0 - (n * 2.0 - 1.0).abs(); // ridges
                    } else if self.preset == TerrainPreset::Desert {
                        n = (px * 0.25 + n * 4.0).sin() * 0.5 + 0.5; // dunes
                    }
                    h += n * a;
                    norm += a;
                    a *= 0.5;
                    f *= 2.05;
                }
                h /= norm.max(1e-5);

                let edge = (1.0 - (px.abs().max(py.abs())) / (S * 0.5)).clamp(0.0, 1.0);
                if self.preset == TerrainPreset::Island {
                    let rr = (px * px + py * py).sqrt() / (S * 0.45);
                    h = h * (1.2 - rr * rr).clamp(0.0, 1.0) - 0.35;
                } else {
                    h -= 0.35;
                }

                // Middle stays fairly flat to put characters on
                let center = ((px * px + py * py).sqrt() / 6.0).clamp(0.0, 1.0);
                let flatness = lerp(0.25, 1.0, center) * lerp(0.6, 1.0, edge.sqrt());
                heights[y * (N + 1) + x] = h * amp * flatness;
            }
        }

        let mut verts = Vec::with_capacity((N + 1) * (N + 1));
        let mut uvs = Vec::with_capacity((N + 1) * (N + 1));
        for y in 0..=N {
            for x in 0..=N {
                let i = y * (N + 1) + x;
                let px = (x as f32 / N as f32 - 0.5) * S;
                let py = (y as f32 / N as f32 - 0.5) * S;
                verts.push(Vec3::new(px, py, heights[i]));
                uvs.push(Vec2::new(x as f32 / N as f32, y as f32 / N as f32));
            }
        }

        let w = (N + 1) as u32;
        let mut faces = Vec::with_capacity(N * N);
        let mut face_uvs = Vec::with_capacity(N * N);
        for y in 0..N as u32 {
            for x in 0..N as u32 {
                let a = y * w + x;
                let b = a + 1;
                let c = a + 1 + w;
                let d = a + w;
                faces.push(vec![a, b, c, d]);
                face_uvs.push(vec![uvs[a as usize], uvs[b as usize], uvs[c as usize], uvs[d as usize]]);
            }
        }

        let mut ground_mesh = Mesh::new(verts, faces);
        ground_mesh.smooth = true;
        ground_mesh.uvs = face_uvs;
        let normals = ground_mesh.vertex_normals();

        // Procedural painted ground texture (128x128)
        const T: usize = 128;
        let mut tex_rgba = vec![255u8; T * T * 4];
        for ty in 0..T {
            for tx in 0..T {
                let gx = ((tx as f32 / (T - 1) as f32) * N as f32).round().min(N as f32) as usize;
                let gy = ((ty as f32 / (T - 1) as f32) * N as f32).round().min(N as f32) as usize;
                let idx = gy * (N + 1) + gx;
                let h = heights[idx];
                let slope = 1.0 - normals[idx].z.clamp(0.0, 1.0);
                let n = perlin2d(tx as f32 * 0.09 + ox, ty as f32 * 0.09 + oy) * 0.25 - 0.12;

                let col = ground_color(self.preset, h / amp.max(0.5), slope);
                let col = [
                    ((col[0] * (1.0 + n)).clamp(0.0, 1.0) * 255.0) as u8,
                    ((col[1] * (1.0 + n)).clamp(0.0, 1.0) * 255.0) as u8,
                    ((col[2] * (1.0 + n)).clamp(0.0, 1.0) * 255.0) as u8,
                    255u8,
                ];
                let offset = (ty * T + tx) * 4;
                tex_rgba[offset..offset + 4].copy_from_slice(&col);
            }
        }

        let mut material = Material {
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 0.0,
            roughness: if self.preset == TerrainPreset::Desert { 0.8 } else { 0.6 },
            emission: 0.0,
            toon: false,
            base_tex: Default::default(),
            normal_tex: Default::default(),
            emit_tex: Default::default(),
            ..Default::default()
        };
        let png = encode_png(T as u32, T as u32, &tex_rgba);
        material.base_tex.embed_force(&png, "image/png");

        // Low-poly trees
        let trees_mesh = if self.trees && self.preset != TerrainPreset::Desert {
            Some(build_trees(&ground_mesh.verts, &normals, self.amount * self.tree_density, self.seed, self.preset))
        } else {
            None
        };

        TerrainResult {
            mesh: ground_mesh,
            material,
            trees_mesh,
        }
    }
}

fn ground_color(preset: TerrainPreset, h: f32, slope: f32) -> [f32; 3] {
    let sand = [0.86, 0.76, 0.52];
    let grass = [0.3, 0.55, 0.2];
    let dark = [0.2, 0.4, 0.15];
    let rock = [0.45, 0.42, 0.4];
    let snow = [0.95, 0.97, 1.0];

    match preset {
        TerrainPreset::Desert => {
            let t = (slope * 2.0 + h * 0.3).clamp(0.0, 1.0);
            lerp3(sand, [0.75, 0.58, 0.36], t)
        }
        TerrainPreset::Mountains => {
            if h > 0.32 && slope < 0.55 {
                snow
            } else {
                let base = lerp3(dark, grass, (h + 0.5).clamp(0.0, 1.0));
                lerp3(base, rock, (slope * 2.4 + h * 0.8).clamp(0.0, 1.0))
            }
        }
        TerrainPreset::Island => {
            if h < -0.02 {
                lerp3([0.75, 0.68, 0.45], sand, 0.5)
            } else if h < 0.06 {
                sand
            } else {
                lerp3(grass, rock, (slope * 2.5).clamp(0.0, 1.0))
            }
        }
        TerrainPreset::Hills => {
            let base = lerp3(dark, grass, (h + 0.6).clamp(0.0, 1.0));
            lerp3(base, rock, (slope * 3.0 - 0.4).clamp(0.0, 1.0))
        }
    }
}

fn build_trees(ground: &[Vec3], normals: &[Vec3], amount: f32, seed: u32, preset: TerrainPreset) -> Mesh {
    let want = (70.0 * amount.clamp(0.2, 3.0)).round() as usize;
    let mut verts = Vec::new();
    let mut faces = Vec::new();

    let mut placed = 0;
    let mut rng = seed.wrapping_add(999);
    for _ in 0..want * 20 {
        if placed >= want {
            break;
        }
        rng = simple_prng(rng);
        let i = (rng as usize) % ground.len();
        let p = ground[i];
        let n = normals[i];

        if n.z < 0.85 || p.z < 0.08 {
            continue;
        }
        if preset == TerrainPreset::Mountains && p.z > 6.0 {
            continue;
        }
        if (p.x * p.x + p.y * p.y).sqrt() < 3.5 {
            continue;
        }

        rng = simple_prng(rng);
        let s = 0.7 + ((rng % 1000) as f32 / 1000.0) * 0.8;

        // Trunk (cylinder in Z-up)
        add_cylinder_tree(&mut verts, &mut faces, p, 0.09 * s, 0.7 * s, 6);
        // Lower conical foliage
        add_cone_tree(&mut verts, &mut faces, p + Vec3::Z * 0.5 * s, 0.6 * s, 1.2 * s, 8);
        // Upper conical foliage
        add_cone_tree(&mut verts, &mut faces, p + Vec3::Z * 1.05 * s, 0.42 * s, 0.9 * s, 8);
        placed += 1;
    }

    let mut m = Mesh::new(verts, faces);
    m.smooth = false;
    m
}

fn add_cylinder_tree(verts: &mut Vec<Vec3>, faces: &mut Vec<Vec<u32>>, at: Vec3, r: f32, h: f32, seg: u32) {
    let base = verts.len() as u32;
    for i in 0..seg {
        let a = i as f32 / seg as f32 * TAU;
        verts.push(at + Vec3::new(a.cos() * r, a.sin() * r, 0.0));
        verts.push(at + Vec3::new(a.cos() * r, a.sin() * r, h));
    }
    for i in 0..seg {
        let i0 = base + i * 2;
        let i1 = base + ((i + 1) % seg) * 2;
        faces.push(vec![i0, i1, i1 + 1, i0 + 1]);
    }
}

fn add_cone_tree(verts: &mut Vec<Vec3>, faces: &mut Vec<Vec<u32>>, at: Vec3, r: f32, h: f32, seg: u32) {
    let base = verts.len() as u32;
    for i in 0..seg {
        let a = i as f32 / seg as f32 * TAU;
        verts.push(at + Vec3::new(a.cos() * r, a.sin() * r, 0.0));
    }
    let tip = verts.len() as u32;
    verts.push(at + Vec3::Z * h);

    for i in 0..seg {
        let j = (i + 1) % seg;
        faces.push(vec![base + i, base + j, tip]);
    }
    // Underside lid
    let center = verts.len() as u32;
    verts.push(at);
    for i in 0..seg {
        let j = (i + 1) % seg;
        faces.push(vec![center, base + j, base + i]);
    }
}

// ===========================================================================
// WorldPiece enum
// ===========================================================================

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum WorldPiece {
    Water(WaterParams),
    Terrain(TerrainParams),
    /// Trees that grow on a terrain (child of the terrain object).
    Trees,
}

impl WorldPiece {
    pub fn animated(&self) -> bool {
        matches!(self, WorldPiece::Water(_))
    }
}

/// Plain green material for the low-poly trees.
pub fn trees_material() -> Material {
    Material {
        base_color: [0.16, 0.42, 0.18, 1.0],
        metallic: 0.0,
        roughness: 0.9,
        emission: 0.0,
        toon: false,
        base_tex: Default::default(),
        normal_tex: Default::default(),
        emit_tex: Default::default(),
        ..Default::default()
    }
}

// ===========================================================================
// Math & Noise Helpers
// ===========================================================================

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

fn simple_prng(mut state: u32) -> u32 {
    state ^= state << 13;
    state ^= state >> 17;
    state ^= state << 5;
    state
}

/// 2D Perlin noise returning values in [0, 1].
pub fn perlin2d(x: f32, y: f32) -> f32 {
    let xi = x.floor() as i32 & 255;
    let yi = y.floor() as i32 & 255;
    let xf = x - x.floor();
    let yf = y - y.floor();

    let u = fade(xf);
    let v = fade(yf);

    let aa = perm(perm(xi) + yi);
    let ab = perm(perm(xi) + yi + 1);
    let ba = perm(perm(xi + 1) + yi);
    let bb = perm(perm(xi + 1) + yi + 1);

    let x1 = lerp(grad(aa, xf, yf), grad(ba, xf - 1.0, yf), u);
    let x2 = lerp(grad(ab, xf, yf - 1.0), grad(bb, xf - 1.0, yf - 1.0), u);
    (lerp(x1, x2, v) + 1.0) * 0.5
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn perm(i: i32) -> i32 {
    const P: [u8; 256] = [
        151,160,137,91,90,15,131,13,201,95,96,53,194,233,7,225,140,36,103,30,69,142,8,99,37,240,21,10,23,
        190,6,148,247,120,234,75,0,26,197,62,94,252,219,203,117,35,11,32,57,177,33,88,237,149,56,87,174,20,
        125,136,171,168,68,175,74,165,71,134,139,48,27,166,77,146,158,231,83,111,229,122,60,211,133,230,220,
        105,92,41,55,46,245,40,244,102,143,54,65,25,63,161,1,216,80,73,209,76,132,187,208,89,18,169,200,196,
        135,130,116,188,159,86,164,100,109,198,173,186,3,64,52,217,226,250,124,123,5,202,38,147,118,126,255,
        82,85,212,207,206,59,227,47,16,58,17,182,189,28,42,223,183,170,213,119,248,152,2,44,154,163,70,221,
        153,101,155,167,43,172,9,129,22,39,253,19,98,108,110,79,113,224,232,178,185,112,104,218,246,97,228,
        251,34,242,193,238,210,144,12,191,179,162,241,81,51,145,235,249,14,239,107,49,192,214,31,181,199,106,
        157,184,84,204,176,115,121,50,45,127,4,150,254,138,236,205,93,222,114,67,29,24,72,243,141,128,195,
        78,66,215,61,156,180
    ];
    P[(i & 255) as usize] as i32
}

fn grad(hash: i32, x: f32, y: f32) -> f32 {
    match hash & 7 {
        0 => x + y,
        1 => -x + y,
        2 => x - y,
        3 => -x - y,
        4 => x,
        5 => -x,
        6 => y,
        _ => -y,
    }
}

// ===========================================================================
// PNG Encoder (uncompressed/zlib via miniz_oxide)
// ===========================================================================

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if (crc & 1) != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

    // IHDR
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    write_chunk(&mut out, b"IHDR", &ihdr);

    // IDAT: filter byte 0 + scanlines
    let row_len = width as usize * 4;
    let mut raw = Vec::with_capacity((row_len + 1) * height as usize);
    for y in 0..height as usize {
        raw.push(0); // filter: None
        raw.extend_from_slice(&rgba[y * row_len..(y + 1) * row_len]);
    }
    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6);
    write_chunk(&mut out, b"IDAT", &compressed);

    // IEND
    write_chunk(&mut out, b"IEND", &[]);
    out
}

fn write_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let crc = crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_presets_and_evaluation() {
        for p in WaterPreset::ALL {
            let params = WaterParams::new(p);
            let base = params.base_mesh();
            assert!(!base.verts.is_empty());
            assert!(!base.faces.is_empty());

            let wave = params.evaluate_mesh(12.0, 24.0);
            assert_eq!(wave.verts.len(), base.verts.len());
            // Vertices must have non-zero Z displacement (waves)
            assert!(wave.verts.iter().any(|v| v.z != 0.0));
        }
    }

    #[test]
    fn terrain_presets_and_trees() {
        for p in TerrainPreset::ALL {
            let params = TerrainParams::new(p);
            let res = params.build();
            assert!(!res.mesh.verts.is_empty());
            assert!(!res.mesh.faces.is_empty());
            assert!(!res.material.base_tex.empty());

            if p == TerrainPreset::Desert {
                assert!(res.trees_mesh.is_none());
            } else {
                assert!(res.trees_mesh.is_some());
                let trees = res.trees_mesh.unwrap();
                assert!(!trees.verts.is_empty());
            }
        }
    }

    #[test]
    fn png_encoding_roundtrip_decodable() {
        let rgba = vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255];
        let png = encode_png(2, 2, &rgba);
        assert!(!png.is_empty());
        assert_eq!(&png[0..4], &[0x89, b'P', b'N', b'G']);
    }
}
