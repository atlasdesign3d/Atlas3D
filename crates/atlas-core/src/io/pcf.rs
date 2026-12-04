//! Source / Source Filmmaker particle files (`.pcf`).
//!
//! A .pcf is a binary DMX file (encodings 2 to 5): a string table, then
//! elements with typed attributes. Each particle system definition lists
//! emitters, initializers, operators and renderers; the common ones are
//! read here and turned into [`PcfFx`] numbers (lifetime, size, colors,
//! fades, speed, gravity, drag, pull, swirl...), which map onto
//! [`EmitterParams`](crate::particles::EmitterParams).
//!
//! The sprites (.vmt/.vtf) are not in the file, so each particle's look is
//! guessed from its material's name (glow, smoke, beam...), like Unity.
//! Units: Source inches become metres; Source is Z-up like the scene, so
//! only the scale changes.

use crate::particles::{EmitterParams, EmitShape, ParticleTex};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const INCH: f32 = 0.0254;

/// One particle system of a .pcf, ready for ATLAS (metres, Z-up, seconds).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PcfFx {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub material: String,
    #[serde(default = "default_tex")]
    pub tex: String,
    #[serde(default = "yes")]
    pub additive: bool,
    /// Drawn as stretched streaks.
    #[serde(default)]
    pub rope: bool,
    #[serde(default = "default_max")]
    pub max_particles: u32,
    /// Continuous emission per second (0 = none).
    #[serde(default)]
    pub rate: f32,
    /// Emission window, seconds (0 duration = forever).
    #[serde(default)]
    pub rate_start: f32,
    #[serde(default)]
    pub rate_duration: f32,
    /// Particles emitted at once.
    #[serde(default)]
    pub burst: u32,
    #[serde(default)]
    pub burst_time: f32,
    /// Child delay, seconds.
    #[serde(default)]
    pub delay: f32,
    #[serde(default = "one")]
    pub life_min: f32,
    #[serde(default = "one")]
    pub life_max: f32,
    /// Diameter in metres.
    #[serde(default = "default_size")]
    pub size_min: f32,
    #[serde(default = "default_size")]
    pub size_max: f32,
    #[serde(default = "one")]
    pub size_start: f32,
    #[serde(default = "one")]
    pub size_end: f32,
    #[serde(default = "one")]
    pub size_end_time: f32,
    #[serde(default = "white")]
    pub color1: [f32; 4],
    #[serde(default = "white")]
    pub color2: [f32; 4],
    #[serde(default = "white")]
    pub color_fade: [f32; 4],
    #[serde(default)]
    pub has_color_fade: bool,
    #[serde(default)]
    pub color_fade_start: f32,
    #[serde(default = "one")]
    pub color_fade_end: f32,
    /// Fractions of the lifetime.
    #[serde(default)]
    pub fade_in: f32,
    #[serde(default)]
    pub fade_out: f32,
    /// Spawn sphere distance, metres.
    #[serde(default)]
    pub spawn_min: f32,
    #[serde(default)]
    pub spawn_max: f32,
    /// Outward speed, m/s.
    #[serde(default)]
    pub speed_min: f32,
    #[serde(default)]
    pub speed_max: f32,
    /// Speeds fly outward from the spawn sphere (else random directions).
    #[serde(default)]
    pub radial: bool,
    /// Extra velocity, m/s.
    #[serde(default)]
    pub vel_min: [f32; 3],
    #[serde(default)]
    pub vel_max: [f32; 3],
    /// Gravity, m/s/s.
    #[serde(default)]
    pub gravity: [f32; 3],
    /// Drag, 1/s.
    #[serde(default)]
    pub drag: f32,
    /// Pull toward the center, m/s/s.
    #[serde(default)]
    pub pull: f32,
    /// Swirl around the up axis, radians/s.
    #[serde(default)]
    pub twist: f32,
    /// Random force, m/s/s.
    #[serde(default)]
    pub noise: f32,
    #[serde(default)]
    pub random_rotation: bool,
    /// Degrees per second.
    #[serde(default)]
    pub spin_min: f32,
    #[serde(default)]
    pub spin_max: f32,
    /// Locked to its control point (simulated in emitter space).
    #[serde(default)]
    pub local: bool,
    /// A refraction effect: drawn very faint.
    #[serde(default)]
    pub distortion: bool,
    /// Stops emitting by itself.
    #[serde(default)]
    pub one_shot: bool,
}

fn default_tex() -> String {
    "dot".to_string()
}
fn default_max() -> u32 {
    1000
}
fn default_size() -> f32 {
    0.25
}
fn one() -> f32 {
    1.0
}
fn white() -> [f32; 4] {
    [1.0, 1.0, 1.0, 1.0]
}
fn yes() -> bool {
    true
}

impl Default for PcfFx {
    fn default() -> Self {
        Self {
            name: String::new(),
            material: String::new(),
            tex: default_tex(),
            additive: true,
            rope: false,
            max_particles: default_max(),
            rate: 0.0,
            rate_start: 0.0,
            rate_duration: 0.0,
            burst: 0,
            burst_time: 0.0,
            delay: 0.0,
            life_min: 1.0,
            life_max: 1.0,
            size_min: default_size(),
            size_max: default_size(),
            size_start: 1.0,
            size_end: 1.0,
            size_end_time: 1.0,
            color1: white(),
            color2: white(),
            color_fade: white(),
            has_color_fade: false,
            color_fade_start: 0.0,
            color_fade_end: 1.0,
            fade_in: 0.0,
            fade_out: 0.0,
            spawn_min: 0.0,
            spawn_max: 0.0,
            speed_min: 0.0,
            speed_max: 0.0,
            radial: false,
            vel_min: [0.0; 3],
            vel_max: [0.0; 3],
            gravity: [0.0; 3],
            drag: 0.0,
            pull: 0.0,
            twist: 0.0,
            noise: 0.0,
            random_rotation: false,
            spin_min: 0.0,
            spin_max: 0.0,
            local: false,
            distortion: false,
            one_shot: false,
        }
    }
}

/// One top-level effect of the file (what you would pick in SFM): its name
/// and the indices of its systems in the loaded list.
#[derive(Clone, Debug, PartialEq)]
pub struct PcfGroup {
    pub name: String,
    pub indices: Vec<usize>,
}

/// Read a .pcf file: every particle system plus its top-level groups.
pub fn load_path(path: &std::path::Path) -> Result<(Vec<PcfFx>, Vec<PcfGroup>), String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    load_bytes(&data)
}

pub fn load_bytes(data: &[u8]) -> Result<(Vec<PcfFx>, Vec<PcfGroup>), String> {
    let els = parse_dmx(data)?;
    let mut defs: Vec<usize> = Vec::new();
    if let Some(root) = els.first() {
        if let Some(Value::Array(list)) = root.attrs.get("particleSystemDefinitions") {
            for o in list {
                if let Value::Elem(i) = o {
                    if *i < els.len() {
                        defs.push(*i);
                    }
                }
            }
        }
    }
    if defs.is_empty() {
        for (i, e) in els.iter().enumerate() {
            if e.etype == "DmeParticleSystemDefinition" {
                defs.push(i);
            }
        }
    }
    if defs.is_empty() {
        return Err("this .pcf has no particle systems".into());
    }
    // Systems that are someone's child are not shown on their own.
    let mut is_child = HashSet::new();
    for &d in &defs {
        for (c, _) in children(&els, &els[d]) {
            is_child.insert(c);
        }
    }
    let mut out = Vec::new();
    let mut groups = Vec::new();
    for &d in &defs {
        if is_child.contains(&d) {
            continue;
        }
        let mut idx = Vec::new();
        walk(&els, d, 0.0, 0, &mut out, &mut idx, &mut HashSet::new(), &mut HashSet::new());
        if !idx.is_empty() {
            groups.push(PcfGroup { name: els[d].name.clone(), indices: idx });
        }
    }
    if out.is_empty() {
        return Err("this .pcf emits no particles".into());
    }
    Ok((out, groups))
}

// ---------------------------------------------------------------- DMX binary

#[derive(Debug)]
struct El {
    etype: String,
    name: String,
    attrs: HashMap<String, Value>,
}

#[derive(Clone, Debug)]
enum Value {
    Elem(usize),
    Int(i32),
    Float(f32),
    Str(String),
    Color([f32; 4]),
    V3([f32; 3]),
    V4([f32; 4]),
    Array(Vec<Value>),
    Null,
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl Reader<'_> {
    fn need(&self, n: usize) -> Result<(), String> {
        if self.p + n > self.b.len() {
            return Err("the .pcf file is incomplete or damaged".into());
        }
        Ok(())
    }
    fn int(&mut self) -> Result<i32, String> {
        self.need(4)?;
        let v = i32::from_le_bytes(self.b[self.p..self.p + 4].try_into().unwrap());
        self.p += 4;
        Ok(v)
    }
    fn short(&mut self) -> Result<i16, String> {
        self.need(2)?;
        let v = i16::from_le_bytes(self.b[self.p..self.p + 2].try_into().unwrap());
        self.p += 2;
        Ok(v)
    }
    fn float(&mut self) -> Result<f32, String> {
        self.need(4)?;
        let v = f32::from_le_bytes(self.b[self.p..self.p + 4].try_into().unwrap());
        self.p += 4;
        Ok(v)
    }
    fn byte(&mut self) -> Result<u8, String> {
        self.need(1)?;
        let v = self.b[self.p];
        self.p += 1;
        Ok(v)
    }
    fn cstr(&mut self) -> Result<String, String> {
        let e = self.b[self.p..].iter().position(|&c| c == 0).ok_or("the .pcf file is incomplete or damaged")?;
        let s = String::from_utf8_lossy(&self.b[self.p..self.p + e]).into_owned();
        self.p += e + 1;
        Ok(s)
    }
    fn skip(&mut self, n: usize) -> Result<(), String> {
        self.need(n)?;
        self.p += n;
        Ok(())
    }
}

fn parse_dmx(b: &[u8]) -> Result<Vec<El>, String> {
    let nl = b.iter().position(|&c| c == b'\n').filter(|&i| i <= 200).ok_or("not a .pcf particle file")?;
    let header = String::from_utf8_lossy(&b[..nl]);
    let Some(at) = header.find("binary") else {
        return Err("this .pcf is saved as text; save it as binary from the particle editor".into());
    };
    let ver: u32 = header[at + 6..].trim_start().chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
    if !(2..=5).contains(&ver) {
        return Err(format!("unsupported .pcf version (binary {ver})"));
    }
    let mut r = Reader { b, p: nl + 1 };
    if r.p < b.len() && b[r.p] == 0 {
        r.p += 1;
    }
    let ns = if ver >= 4 { r.int()? } else { r.short()? as i32 };
    if !(0..=1_000_000).contains(&ns) {
        return Err("the .pcf file is damaged".into());
    }
    let mut strs = Vec::with_capacity(ns as usize);
    for _ in 0..ns {
        strs.push(r.cstr()?);
    }
    // Symbol: a string-table index (width depends on the version).
    let mut sym = |r: &mut Reader| -> Result<String, String> {
        let i = if ver >= 5 { r.int()? } else { r.short()? as i32 };
        Ok(if (0..strs.len() as i32).contains(&i) { strs[i as usize].clone() } else { String::new() })
    };
    let ne = r.int()?;
    if !(0..=1_000_000).contains(&ne) {
        return Err("the .pcf file is damaged".into());
    }
    let mut els = Vec::with_capacity(ne as usize);
    for _ in 0..ne {
        let etype = sym(&mut r)?;
        let name = if ver >= 4 { sym(&mut r)? } else { r.cstr()? };
        r.skip(16)?; // GUID
        els.push(El { etype, name, attrs: HashMap::new() });
    }
    for e in els.iter_mut() {
        let na = r.int()?;
        if !(0..=1_000_000).contains(&na) {
            return Err("the .pcf file is damaged".into());
        }
        e.attrs.reserve((na as usize).min(4096));
        for _ in 0..na {
            let an = sym(&mut r)?;
            let t = r.byte()?;
            e.attrs.insert(an, value(&mut r, t, ver, &mut sym, false)?);
        }
    }
    Ok(els)
}

type Sym<'x> = dyn FnMut(&mut Reader) -> Result<String, String> + 'x;

fn value(r: &mut Reader, t: u8, ver: u32, sym: &mut Sym, in_array: bool) -> Result<Value, String> {
    Ok(match t {
        // Element reference (or, with -2, a reference into another file).
        1 => {
            let i = r.int()?;
            if i == -2 {
                if ver >= 5 {
                    r.int()?;
                } else {
                    r.cstr()?;
                }
                Value::Null
            } else if i >= 0 {
                Value::Elem(i as usize)
            } else {
                Value::Null
            }
        }
        2 => Value::Int(r.int()?),
        3 => Value::Float(r.float()?),
        // Flags and 2D vectors: consumed but unused by the particle mapping.
        4 => {
            r.byte()?;
            Value::Null
        }
        5 => Value::Str(if ver >= 4 && !in_array { sym(r)? } else { r.cstr()? }),
        6 => {
            let n = r.int()?;
            if n < 0 {
                return Err("the .pcf file is damaged".into());
            }
            r.skip(n as usize)?;
            Value::Null
        }
        7 => Value::Float(r.int()? as f32 / 10000.0),
        8 => {
            r.need(4)?;
            let c = [r.b[r.p] as f32 / 255.0, r.b[r.p + 1] as f32 / 255.0, r.b[r.p + 2] as f32 / 255.0, r.b[r.p + 3] as f32 / 255.0];
            r.p += 4;
            Value::Color(c)
        }
        9 => {
            r.float()?;
            r.float()?;
            Value::Null
        }
        10 => Value::V3([r.float()?, r.float()?, r.float()?]),
        11 | 13 => Value::V4([r.float()?, r.float()?, r.float()?, r.float()?]),
        12 => Value::V3([r.float()?, r.float()?, r.float()?]),
        14 => {
            r.skip(64)?;
            Value::Null
        }
        15..=28 => {
            let n = r.int()?;
            if !(0..=10_000_000).contains(&n) {
                return Err("the .pcf file is damaged".into());
            }
            let mut list = Vec::with_capacity((n as usize).min(r.b.len().saturating_sub(r.p)));
            for _ in 0..n {
                list.push(value(r, t - 14, ver, sym, true)?);
            }
            Value::Array(list)
        }
        _ => return Err(format!("the .pcf file has an unknown datum ({t}) at byte {}", r.p)),
    })
}

// -------------------------------------------- particle systems -> ATLAS fx

fn children(els: &[El], def: &El) -> Vec<(usize, f32)> {
    let mut out = Vec::new();
    let Some(Value::Array(ch)) = def.attrs.get("children") else { return out };
    for o in ch {
        let Value::Elem(i) = o else { continue };
        if *i >= els.len() {
            continue;
        }
        if els[*i].etype == "DmeParticleSystemDefinition" {
            out.push((*i, 0.0));
        } else if let Some(Value::Elem(c)) = els[*i].attrs.get("child") {
            if *c < els.len() {
                out.push((*c, fnum(els[*i].attrs.get("delay"), 0.0)));
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn walk(
    els: &[El],
    d: usize,
    delay: f32,
    depth: u32,
    out: &mut Vec<PcfFx>,
    idx: &mut Vec<usize>,
    path: &mut HashSet<usize>,
    done: &mut HashSet<usize>,
) {
    if depth > 12 || path.contains(&d) || out.len() >= 48 {
        return;
    }
    path.insert(d);
    // The same system used several times (at other control points in SFM)
    // would sit on top of itself here: once is enough.
    if done.insert(d) {
        if let Some(mut fx) = convert(els, &els[d]) {
            fx.delay = delay;
            idx.push(out.len());
            out.push(fx);
        }
    }
    for (c, extra) in children(els, &els[d]) {
        walk(els, c, delay + extra, depth + 1, out, idx, path, done);
    }
    path.remove(&d);
}

fn ops<'a>(els: &'a [El], def: &'a El, list: &str) -> Vec<&'a El> {
    let mut out = Vec::new();
    let Some(Value::Array(l)) = def.attrs.get(list) else { return out };
    for o in l {
        if let Value::Elem(i) = o {
            if let Some(e) = els.get(*i) {
                out.push(e);
            }
        }
    }
    out
}

fn fnum(v: Option<&Value>, def: f32) -> f32 {
    match v {
        Some(Value::Float(f)) => *f,
        Some(Value::Int(i)) => *i as f32,
        _ => def,
    }
}

fn v3(v: Option<&Value>, def: [f32; 3]) -> [f32; 3] {
    match v {
        Some(Value::V3(a)) => *a,
        Some(Value::V4(a)) => [a[0], a[1], a[2]],
        _ => def,
    }
}

fn col(v: Option<&Value>, def: [f32; 4]) -> [f32; 4] {
    match v {
        Some(Value::Color(c)) | Some(Value::V4(c)) => *c,
        _ => def,
    }
}

fn fname(e: &El) -> &str {
    match e.attrs.get("functionName") {
        Some(Value::Str(s)) => s,
        _ => "",
    }
}

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

/// Like Unity's `Math.Sign`: -1, 0 or 1.
fn sign(v: f32) -> i8 {
    if v > 0.0 {
        1
    } else if v < 0.0 {
        -1
    } else {
        0
    }
}

/// Source (inches, Z-up) -> scene (metres, Z-up).
fn to_scene(v: [f32; 3]) -> [f32; 3] {
    [v[0] * INCH, v[1] * INCH, v[2] * INCH]
}

fn convert(els: &[El], def: &El) -> Option<PcfFx> {
    let emitters = ops(els, def, "emitters");
    if emitters.is_empty() {
        return None;
    }
    // Without a renderer it only guides other systems: nothing to see.
    let renderers = ops(els, def, "renderers");
    if renderers.is_empty() {
        return None;
    }
    let mut fx = PcfFx { name: def.name.clone(), ..Default::default() };
    fx.material = match def.attrs.get("material") {
        Some(Value::Str(s)) => s.clone(),
        _ => String::new(),
    };
    fx.max_particles = fnum(def.attrs.get("max_particles"), 1000.0).clamp(1.0, 5000.0) as u32;
    let base_radius = fnum(def.attrs.get("radius"), 5.0);
    fx.size_min = base_radius * 2.0 * INCH;
    fx.size_max = fx.size_min;
    let base_col = col(def.attrs.get("color"), white());
    fx.color1 = base_col;
    fx.color2 = base_col;
    let (mut alpha_min, mut alpha_max) = (1.0, 1.0);
    let mut has_life = false;

    for e in emitters {
        match fname(e) {
            "emit_continuously" => {
                fx.rate += fnum(e.attrs.get("emission_rate"), 100.0);
                fx.rate_start = fnum(e.attrs.get("emission_start_time"), 0.0);
                fx.rate_duration = fnum(e.attrs.get("emission_duration"), 0.0);
            }
            "emit noise" => {
                fx.rate += (fnum(e.attrs.get("emission minimum"), 0.0) + fnum(e.attrs.get("emission maximum"), 100.0)) * 0.5;
            }
            "emit_instantaneously" => {
                fx.burst += fnum(e.attrs.get("num_to_emit"), 100.0).max(0.0) as u32;
                fx.burst_time = fnum(e.attrs.get("emission_start_time"), 0.0);
            }
            _ => {
                fx.rate += 20.0;
            }
        }
    }
    fx.one_shot = fx.rate <= 0.0 || fx.rate_duration > 0.0;

    for e in ops(els, def, "initializers") {
        match fname(e) {
            "Lifetime Random" => {
                let (a, b) = (fnum(e.attrs.get("lifetime_min"), 0.0), fnum(e.attrs.get("lifetime_max"), 0.0));
                fx.life_min = a.min(b);
                fx.life_max = a.max(b);
                has_life = true;
            }
            "Radius Random" => {
                let (a, b) = (fnum(e.attrs.get("radius_min"), 1.0), fnum(e.attrs.get("radius_max"), 1.0));
                fx.size_min = a.min(b) * 2.0 * INCH;
                fx.size_max = a.max(b) * 2.0 * INCH;
            }
            "Color Random" => {
                fx.color1 = col(e.attrs.get("color1"), white());
                fx.color2 = col(e.attrs.get("color2"), white());
            }
            "Alpha Random" => {
                let (a, b) = (fnum(e.attrs.get("alpha_min"), 255.0) / 255.0, fnum(e.attrs.get("alpha_max"), 255.0) / 255.0);
                alpha_min = a.min(b);
                alpha_max = a.max(b);
            }
            "Position Within Sphere Random" => {
                let (a, b) = (fnum(e.attrs.get("distance_min"), 0.0), fnum(e.attrs.get("distance_max"), 0.0));
                fx.spawn_min = a.min(b) * INCH;
                fx.spawn_max = a.max(b) * INCH;
                let (s0, s1) = (fnum(e.attrs.get("speed_min"), 0.0), fnum(e.attrs.get("speed_max"), 0.0));
                fx.speed_min = s0.min(s1) * INCH;
                fx.speed_max = s0.max(s1) * INCH;
                if fx.speed_max > 0.0 {
                    fx.radial = true;
                }
                add_vel(&mut fx, e.attrs.get("speed_in_local_coordinate_system_min"), e.attrs.get("speed_in_local_coordinate_system_max"));
            }
            "Velocity Random" => {
                add_vel(&mut fx, e.attrs.get("speed_in_local_coordinate_system_min"), e.attrs.get("speed_in_local_coordinate_system_max"));
                let (s0, s1) = (fnum(e.attrs.get("random_speed_min"), 0.0), fnum(e.attrs.get("random_speed_max"), 0.0));
                fx.speed_min += s0.min(s1) * INCH;
                fx.speed_max += s0.max(s1) * INCH;
                if s0.max(s1) > 0.0 {
                    fx.radial = true;
                }
            }
            "Position Modify Offset Random" => {
                let (a, b) = (v3(e.attrs.get("offset min"), [0.0; 3]), v3(e.attrs.get("offset max"), [0.0; 3]));
                let mut spread = 0.0f32;
                for (x, y) in a.iter().zip(b.iter()) {
                    spread = spread.max((y - x).abs() * 0.5);
                }
                fx.spawn_max = fx.spawn_max.max(spread * INCH);
            }
            "Rotation Random" => {
                fx.random_rotation = true;
            }
            "Rotation Speed Random" => {
                let (a, b) = (fnum(e.attrs.get("rotation_speed_random_min"), 0.0), fnum(e.attrs.get("rotation_speed_random_max"), 360.0));
                fx.spin_min = a.min(b);
                fx.spin_max = a.max(b);
            }
            _ => {}
        }
    }
    fx.color1[3] *= alpha_min;
    fx.color2[3] *= alpha_max;
    if !has_life {
        fx.life_min = 0.8;
        fx.life_max = 1.2;
    }
    fx.life_max = fx.life_max.clamp(0.05, 30.0);
    fx.life_min = fx.life_min.clamp(0.05, fx.life_max);

    for e in ops(els, def, "operators") {
        match fname(e) {
            "Movement Basic" => {
                fx.gravity = to_scene(v3(e.attrs.get("gravity"), [0.0; 3]));
                // Source's drag takes this share of the speed away each 1/30 s.
                let dr = fnum(e.attrs.get("drag"), 0.0).clamp(0.0, 0.99);
                fx.drag = if dr > 0.0 { -(1.0 - dr).ln() * 30.0 } else { 0.0 };
            }
            "Movement Lock to Control Point" => {
                fx.local = true;
            }
            "Radius Scale" => {
                fx.size_start = fnum(e.attrs.get("radius_start_scale"), 1.0);
                fx.size_end = fnum(e.attrs.get("radius_end_scale"), 1.0);
                fx.size_end_time = clamp01(fnum(e.attrs.get("end_time"), 1.0));
                if fx.size_end_time < 0.02 {
                    fx.size_end_time = 1.0;
                }
            }
            "Color Fade" => {
                fx.color_fade = col(e.attrs.get("color_fade"), white());
                fx.color_fade_start = clamp01(fnum(e.attrs.get("fade_start_time"), 0.0));
                fx.color_fade_end = clamp01(fnum(e.attrs.get("fade_end_time"), 1.0));
                if fx.color_fade_end <= fx.color_fade_start {
                    fx.color_fade_end = (fx.color_fade_start + 0.01).min(1.0);
                }
                fx.has_color_fade = true;
            }
            "Alpha Fade In Random" => {
                fx.fade_in = clamp01((fnum(e.attrs.get("fade in time min"), 0.25) + fnum(e.attrs.get("fade in time max"), 0.25)) * 0.5);
            }
            "Alpha Fade Out Random" => {
                fx.fade_out = clamp01((fnum(e.attrs.get("fade out time min"), 0.25) + fnum(e.attrs.get("fade out time max"), 0.25)) * 0.5);
            }
            "Alpha Fade and Decay" => {
                let fi = fnum(e.attrs.get("end_fade_in_time"), 0.5) - fnum(e.attrs.get("start_fade_in_time"), 0.0);
                let fo = fnum(e.attrs.get("end_fade_out_time"), 1.0) - fnum(e.attrs.get("start_fade_out_time"), 0.5);
                fx.fade_in = clamp01(fi);
                fx.fade_out = clamp01(fo);
            }
            "Pull towards control point" => {
                fx.pull += fnum(e.attrs.get("amount of force"), 100.0) * INCH;
            }
            "twist around axis" => {
                fx.twist += fnum(e.attrs.get("amount of force"), 100.0) / 100.0;
            }
            "random force" => {
                let (a, b) = (v3(e.attrs.get("min force"), [0.0; 3]), v3(e.attrs.get("max force"), [0.0; 3]));
                let mut mag = 0.0f32;
                for (x, y) in a.iter().zip(b.iter()) {
                    mag = mag.max((y - x).abs() * 0.5);
                }
                fx.noise = fx.noise.max(mag * INCH * 0.15);
                // A force that only pushes one way acts like extra gravity.
                for (k, (x, y)) in a.iter().zip(b.iter()).enumerate() {
                    if *x != 0.0 && sign(*x) == sign(*y) {
                        let mut g = [0.0; 3];
                        g[k] = (x + y) * 0.5;
                        let gu = to_scene(g);
                        for (dst, src) in fx.gravity.iter_mut().zip(gu.iter()) {
                            *dst += src;
                        }
                    }
                }
            }
            "Rotation Spin Roll" => {
                let s = fnum(e.attrs.get("spin_rate_degrees"), 0.0);
                fx.spin_min += s;
                fx.spin_max += s;
            }
            _ => {}
        }
    }
    if fx.fade_in + fx.fade_out > 1.0 {
        let k = 1.0 / (fx.fade_in + fx.fade_out);
        fx.fade_in *= k;
        fx.fade_out *= k;
    }

    for e in renderers {
        match fname(e) {
            "render_rope" | "render_sprite_trail" => fx.rope = true,
            _ => {}
        }
    }
    guess_look(&mut fx);
    Some(fx)
}

fn add_vel(fx: &mut PcfFx, min: Option<&Value>, max: Option<&Value>) {
    let (a, b) = (to_scene(v3(min, [0.0; 3])), to_scene(v3(max, [0.0; 3])));
    for k in 0..3 {
        fx.vel_min[k] += a[k].min(b[k]);
        fx.vel_max[k] += a[k].max(b[k]);
    }
}

fn has(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| s.contains(w))
}

/// No sprite comes with the file: pick the closest sprite by the
/// material's name.
fn guess_look(fx: &mut PcfFx) {
    let m = (fx.material.clone() + " " + fx.name.as_str()).to_lowercase().replace('\\', "/");
    let smoke = has(&m, &["smoke", "dust", "sand", "cloud", "fog", "steam", "leftover", "puff", "dirt", "debris", "mist", "vapor"]);
    fx.distortion = has(&m, &["distort", "refract", "warp", "heatwave", "heat_haze", "anomaly"]);
    if fx.rope || has(&m, &["beam", "laser", "trail", "streak", "tracer", "rope"]) {
        fx.tex = "streak".to_string();
        fx.rope = true;
    } else if smoke {
        fx.tex = "puff".to_string();
    } else if has(&m, &["circle", "ring", "swirl", "shockwave", "wave", "portal", "vortex"]) {
        fx.tex = "ring".to_string();
    } else if has(&m, &["electric", "lightning", "spark", "blazing", "zap", "flare", "star", "shine"]) {
        fx.tex = "star".to_string();
    } else if m.contains("bubble") {
        fx.tex = "bubble".to_string();
    } else {
        fx.tex = "dot".to_string();
    }
    fx.additive = !smoke || has(&m, &["_add", "additive", "glow", "fire", "flame", "ember"]);
    if fx.distortion {
        fx.tex = "puff".to_string();
        fx.additive = true;
        fx.color1[3] *= 0.12;
        fx.color2[3] *= 0.12;
    }
}

// ------------------------------------------------------------------ mapping

impl PcfFx {
    /// Map onto emitter parameters (what Unity's `ConfigurePcf` did).
    pub fn to_params(&self) -> EmitterParams {
        let mut p = EmitterParams { rate: self.rate.max(0.0), ..Default::default() };
        p.rate_start = self.rate_start.max(0.0);
        p.rate_duration = self.rate_duration.max(0.0);
        p.burst = self.burst;
        p.burst_time = self.burst_time.max(0.0);
        p.one_shot = self.one_shot;
        p.delay = self.delay.max(0.0);
        p.life_min = self.life_min;
        p.life_max = self.life_max;
        p.speed_min = self.speed_min.max(0.0);
        p.speed_max = self.speed_max.max(0.0);
        p.spread_deg = 180.0;
        p.radial = self.radial;
        p.vel_min = self.vel_min;
        p.vel_max = self.vel_max;
        p.gravity = glam::Vec3::from(self.gravity);
        p.drag = self.drag.max(0.0);
        p.pull = self.pull.max(0.0);
        p.twist = self.twist.clamp(0.0, 8.0);
        p.noise = self.noise.max(0.0);
        p.size_min = self.size_min.max(0.001);
        p.size_max = self.size_max.max(0.001);
        p.size_start = self.size_start;
        p.size_end = self.size_end;
        p.size_end_time = self.size_end_time.clamp(0.02, 1.0);
        p.color1 = self.color1;
        p.color2 = self.color2;
        p.color_fade = self.color_fade;
        p.has_color_fade = self.has_color_fade;
        p.fade_start = self.color_fade_start;
        p.fade_end = self.color_fade_end;
        p.fade_in = self.fade_in;
        p.fade_out = self.fade_out;
        p.spin_min = self.spin_min.to_radians();
        p.spin_max = self.spin_max.to_radians();
        p.random_rotation = self.random_rotation;
        p.local = self.local;
        p.additive = self.additive;
        p.tex = ParticleTex::from_id(&self.tex);
        p.stretch = if self.rope { 2.0 } else { 0.0 };
        p.shape = EmitShape::Sphere { min_r: self.spawn_min.max(0.0), max_r: self.spawn_max.max(0.0001) };
        p.max_particles = self.max_particles.clamp(1, 5000);
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A minimal DMX binary writer: one particle system with an emitter, two
    // initializers, one operator and one renderer.
    #[derive(Debug)]
    enum BV {
        Elem(usize),
        Int(i32),
        Float(f32),
        Str(String),
        Color([f32; 4]),
        V3([f32; 3]),
        Arr(u8, Vec<BV>),
    }

    struct TEl {
        typ: String,
        name: String,
        attrs: Vec<(String, BV)>,
    }

    struct Build {
        ver: u32,
        els: Vec<TEl>,
    }

    impl Build {
        fn test_file() -> Self {
            let op = |f: &str, attrs: Vec<(&str, BV)>| TEl {
                typ: "op".to_string(),
                name: String::new(),
                attrs: std::iter::once(("functionName".to_string(), BV::Str(f.to_string())))
                    .chain(attrs.into_iter().map(|(k, v)| (k.to_string(), v)))
                    .collect(),
            };
            Self {
                ver: 4,
                els: vec![
                    TEl {
                        typ: "root".to_string(),
                        name: String::new(),
                        attrs: vec![("particleSystemDefinitions".to_string(), BV::Arr(1, vec![BV::Elem(1)]))],
                    },
                    TEl {
                        typ: "DmeParticleSystemDefinition".to_string(),
                        name: "test_smoke".to_string(),
                        attrs: vec![
                            ("material".to_string(), BV::Str("particles/smoke".to_string())),
                            ("max_particles".to_string(), BV::Int(500)),
                            ("radius".to_string(), BV::Float(8.0)),
                            ("color".to_string(), BV::Color([1.0, 1.0, 1.0, 1.0])),
                            ("emitters".to_string(), BV::Arr(1, vec![BV::Elem(2)])),
                            ("initializers".to_string(), BV::Arr(1, vec![BV::Elem(3), BV::Elem(4)])),
                            ("operators".to_string(), BV::Arr(1, vec![BV::Elem(5)])),
                            ("renderers".to_string(), BV::Arr(1, vec![BV::Elem(6)])),
                        ],
                    },
                    op("emit_continuously", vec![("emission_rate", BV::Float(30.0))]),
                    op("Lifetime Random", vec![("lifetime_min", BV::Float(1.0)), ("lifetime_max", BV::Float(2.0))]),
                    op("Radius Random", vec![("radius_min", BV::Float(4.0)), ("radius_max", BV::Float(8.0))]),
                    op(
                        "Movement Basic",
                        vec![("gravity", BV::V3([0.0, 0.0, -100.0])), ("drag", BV::Float(0.1))],
                    ),
                    op("render_sprite", vec![]),
                ],
            }
        }

        fn bytes(&self) -> Vec<u8> {
            // String table in first-use order.
            let mut strs: Vec<String> = Vec::new();
            let mut idx = |s: &str| {
                if let Some(i) = strs.iter().position(|x| x == s) {
                    i
                } else {
                    strs.push(s.to_string());
                    strs.len() - 1
                }
            };
            for e in &self.els {
                idx(&e.typ);
                if self.ver >= 4 {
                    idx(&e.name);
                }
                for (k, v) in &e.attrs {
                    idx(k);
                    fn walk(bv: &BV, idx: &mut dyn FnMut(&str) -> usize) {
                        match bv {
                            BV::Str(s) => {
                                idx(s);
                            }
                            BV::Arr(_, l) => l.iter().for_each(|x| walk(x, idx)),
                            _ => {}
                        }
                    }
                    walk(v, &mut idx);
                }
            }
            let mut out = format!("<!-- dmx encoding binary {} format pcf 1 -->\n", self.ver).into_bytes();
            if self.ver >= 4 {
                out.extend((strs.len() as i32).to_le_bytes());
            } else {
                out.extend((strs.len() as i16).to_le_bytes());
            }
            for s in &strs {
                out.extend(s.as_bytes());
                out.push(0);
            }
            let sym = |out: &mut Vec<u8>, s: &str| {
                let i = strs.iter().position(|x| x == s).unwrap();
                if self.ver >= 5 {
                    out.extend((i as i32).to_le_bytes());
                } else {
                    out.extend((i as i16).to_le_bytes());
                }
            };
            out.extend((self.els.len() as i32).to_le_bytes());
            for e in &self.els {
                sym(&mut out, &e.typ);
                if self.ver >= 4 {
                    sym(&mut out, &e.name);
                } else {
                    out.extend(e.name.as_bytes());
                    out.push(0);
                }
                out.extend([0u8; 16]); // GUID
            }
            for e in &self.els {
                out.extend((e.attrs.len() as i32).to_le_bytes());
                for (k, v) in &e.attrs {
                    sym(&mut out, k);
                    self.write_bv(&mut out, &strs, v, false, true);
                }
            }
            out
        }

        fn write_bv(&self, out: &mut Vec<u8>, strs: &[String], v: &BV, in_array: bool, tag: bool) {
            let sym = |out: &mut Vec<u8>, s: &str| {
                let i = strs.iter().position(|x| x == s).unwrap();
                if self.ver >= 5 {
                    out.extend((i as i32).to_le_bytes());
                } else {
                    out.extend((i as i16).to_le_bytes());
                }
            };
            // Array elements have no type tag: the array header sets it.
            let t = |out: &mut Vec<u8>, b: u8| {
                if tag {
                    out.push(b);
                }
            };
            match v {
                BV::Elem(i) => {
                    t(out, 1);
                    out.extend((*i as i32).to_le_bytes());
                }
                BV::Int(i) => {
                    t(out, 2);
                    out.extend(i.to_le_bytes());
                }
                BV::Float(f) => {
                    t(out, 3);
                    out.extend(f.to_le_bytes());
                }
                BV::Str(s) => {
                    t(out, 5);
                    if self.ver >= 4 && !in_array {
                        sym(out, s);
                    } else {
                        out.extend(s.as_bytes());
                        out.push(0);
                    }
                }
                BV::Color(c) => {
                    t(out, 8);
                    for x in c {
                        out.push((x.clamp(0.0, 1.0) * 255.0) as u8);
                    }
                }
                BV::V3(v) => {
                    t(out, 10);
                    for x in v {
                        out.extend(x.to_le_bytes());
                    }
                }
                BV::Arr(base, l) => {
                    t(out, base + 14);
                    out.extend((l.len() as i32).to_le_bytes());
                    for x in l {
                        self.write_bv(out, strs, x, true, false);
                    }
                }
            }
        }
    }

    fn check(fx: &PcfFx) {
        assert_eq!(fx.name, "test_smoke");
        assert_eq!(fx.rate, 30.0);
        assert!((fx.life_min - 1.0).abs() < 1e-6 && (fx.life_max - 2.0).abs() < 1e-6);
        assert!((fx.size_min - 8.0 * INCH).abs() < 1e-6, "size_min = {}", fx.size_min);
        assert!((fx.size_max - 16.0 * INCH).abs() < 1e-6, "size_max = {}", fx.size_max);
        assert!((fx.gravity[2] - -100.0 * INCH).abs() < 1e-6, "gravity = {:?}", fx.gravity);
        assert!((fx.drag - -(1.0 - 0.1f32).ln() * 30.0).abs() < 1e-4, "drag = {}", fx.drag);
        assert_eq!(fx.max_particles, 500);
        // Material says smoke: puff sprite, not additive.
        assert_eq!(fx.tex, "puff");
        assert!(!fx.additive);
        assert!(!fx.one_shot);
    }

    #[test]
    fn parses_binary_v2_v4_v5() {
        for ver in [2u32, 4, 5] {
            let mut b = Build::test_file();
            b.ver = ver;
            let (list, groups) = load_bytes(&b.bytes()).unwrap();
            assert_eq!(list.len(), 1, "v{ver}");
            assert_eq!(groups.len(), 1, "v{ver}");
            assert_eq!(groups[0].name, "test_smoke");
            assert_eq!(groups[0].indices, vec![0]);
            check(&list[0]);
        }
    }

    #[test]
    fn maps_to_emitter_params() {
        let b = Build::test_file();
        let (list, _) = load_bytes(&b.bytes()).unwrap();
        let p = list[0].to_params();
        assert_eq!(p.rate, 30.0);
        assert_eq!(p.tex, ParticleTex::Puff);
        assert!(!p.additive);
        assert!((p.gravity.z - -2.54).abs() < 1e-6);
        assert!(matches!(p.shape, EmitShape::Sphere { .. }));
        // It simulates: smoke rises... here it falls (test gravity).
        let s = crate::particles::state_at(&p, 1, glam::Mat4::IDENTITY, 1.0, 1.0);
        assert!(!s.live.is_empty());
    }

    #[test]
    fn rejects_garbage() {
        assert!(load_bytes(b"").is_err());
        assert!(load_bytes(b"garbage without a newline, but long enough to pass the first check.............................\nrest").is_err());
        // Text DMX (no "binary" marker).
        let text = b"<!-- dmx encoding text 1 format pcf 1 -->\n\"root\"\n{\n}\n";
        assert!(load_bytes(text).unwrap_err().contains("text"));
        // Unknown binary version.
        let mut b = Build::test_file();
        b.ver = 9;
        assert!(load_bytes(&b.bytes()).unwrap_err().contains("not a .pcf") || load_bytes(&b.bytes()).unwrap_err().contains("version"));
        // Truncated file.
        let mut full = Build::test_file().bytes();
        full.truncate(full.len() / 2);
        assert!(load_bytes(&full).is_err());
        // Valid DMX but no particle systems.
        let empty = Build { ver: 4, els: vec![TEl { typ: "root".to_string(), name: String::new(), attrs: vec![] }] };
        assert!(load_bytes(&empty.bytes()).unwrap_err().contains("no particle systems"));
    }

    #[test]
    fn one_way_force_matches_unity_sign_rule() {
        // Same nonzero sign on both bounds: the average becomes gravity.
        // Straddling zero, or touching it, leaves gravity alone.
        for (min, max, biased) in [
            ([50.0, 0.0, 0.0], [150.0, 0.0, 0.0], true),
            ([-50.0, 0.0, 0.0], [50.0, 0.0, 0.0], false),
            ([-100.0, 0.0, 0.0], [0.0, 0.0, 0.0], false),
        ] {
            let mut b = Build::test_file();
            let at = b.els.len();
            b.els.push(TEl {
                typ: "op".to_string(),
                name: String::new(),
                attrs: vec![
                    ("functionName".to_string(), BV::Str("random force".to_string())),
                    ("min force".to_string(), BV::V3(min)),
                    ("max force".to_string(), BV::V3(max)),
                ],
            });
            let ops = b.els[1].attrs.iter_mut().find(|(k, _)| k == "operators").unwrap();
            if let BV::Arr(_, l) = &mut ops.1 {
                l.push(BV::Elem(at));
            }
            let (list, _) = load_bytes(&b.bytes()).unwrap();
            // The test file's Movement Basic already sets gravity z.
            let biased_now = list[0].gravity[0].abs() > 1e-6;
            assert_eq!(biased_now, biased, "min={min:?} max={max:?}");
            if biased {
                assert!((list[0].gravity[0] - 100.0 * INCH).abs() < 1e-6);
                assert!(list[0].noise > 0.0);
            }
        }
    }

    #[test]
    fn child_systems_join_their_group() {
        let mut b = Build::test_file();
        // A child definition referenced by the top one.
        b.els.push(TEl {
            typ: "DmeParticleSystemDefinition".to_string(),
            name: "child".to_string(),
            attrs: vec![
                ("emitters".to_string(), BV::Arr(1, vec![BV::Elem(2)])),
                ("renderers".to_string(), BV::Arr(1, vec![BV::Elem(6)])),
            ],
        });
        let child_idx = b.els.len() - 1;
        b.els[1].attrs.push(("children".to_string(), BV::Arr(1, vec![BV::Elem(child_idx)])));
        let (list, groups) = load_bytes(&b.bytes()).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].indices.len(), 2);
        assert_eq!(list[1].name, "child");
    }
}
